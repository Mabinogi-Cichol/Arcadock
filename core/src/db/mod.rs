use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Params, Row, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};

use crate::config::SystemSettings;

mod auth;
mod catalog;
mod models;
mod plugins;
mod schema;

pub use models::{
    LibraryScanStats, StoredGame, StoredGameComponent, StoredGameMetadata, StoredJob,
    StoredJobItem, StoredLibrary, StoredNetworkSettings, StoredPluginSettings,
};
pub use plugins::JOB_HISTORY_LIMIT;

use schema::{
    initialize_system_settings, migrate_v2, migrate_v3, GAMES_PLATFORM_INDEX, SCHEMA,
    SCHEMA_VERSION,
};

const SYSTEM_SETTINGS: &str = "system_settings";
const LIBRARIES_SEEDED: &str = "libraries_seeded";

#[derive(Debug)]
pub enum DbError {
    Open {
        path: PathBuf,
        source: Box<dyn Error + Send + Sync>,
    },
    Sql(rusqlite::Error),
    LockPoisoned,
    ScanLibraryMismatch,
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => {
                write!(
                    f,
                    "cannot open SQLite database {}: {source}",
                    path.display()
                )
            }
            Self::Sql(error) => write!(f, "SQLite operation failed: {error}"),
            Self::LockPoisoned => f.write_str("SQLite connection mutex is poisoned"),
            Self::ScanLibraryMismatch => f.write_str("scan rows belong to a different library"),
        }
    }
}

impl Error for DbError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Open { source, .. } => Some(source.as_ref()),
            Self::Sql(error) => Some(error),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

#[derive(Clone)]
pub struct Db {
    connection: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let initialize = || -> Result<Connection, Box<dyn Error + Send + Sync>> {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                fs::create_dir_all(parent)?;
            }

            let mut connection = Connection::open(path)?;
            connection.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;")?;
            let version: i32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            if !(0..=SCHEMA_VERSION).contains(&version) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported schema version {version}, expected {SCHEMA_VERSION}"),
                )
                .into());
            }

            let mode: String =
                connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
            if mode != "wal" {
                return Err(io::Error::other(format!(
                    "could not enable WAL, journal mode is {mode}"
                ))
                .into());
            }
            connection.execute_batch("PRAGMA synchronous = NORMAL;")?;

            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(SCHEMA)?;
            if version < 2 {
                migrate_v2(&tx)?;
            }
            if version < 3 {
                migrate_v3(&tx)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            } else {
                tx.execute(GAMES_PLATFORM_INDEX, [])?;
            }
            initialize_system_settings(&tx)?;
            tx.commit()?;
            Ok(connection)
        };

        let connection = initialize().map_err(|source| DbError::Open {
            path: path.to_owned(),
            source,
        })?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, DbError> {
        self.connection.lock().map_err(|_| DbError::LockPoisoned)
    }

    fn get_meta(&self, key: &str) -> Result<Option<String>, DbError> {
        Ok(self
            .lock()?
            .query_row("SELECT value FROM app_meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn system_settings(&self) -> Result<SystemSettings, DbError> {
        Ok(self.lock()?.query_row(
            "SELECT value FROM app_meta WHERE key = ?1",
            [SYSTEM_SETTINGS],
            |row| decode_json(row, 0),
        )?)
    }

    pub fn set_system_settings(&self, settings: &SystemSettings) -> Result<(), DbError> {
        self.set_meta(SYSTEM_SETTINGS, &encode_json(settings)?)
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<(), DbError> {
        self.lock()?.execute(
            "INSERT INTO app_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn libraries_seeded(&self) -> Result<bool, DbError> {
        Ok(self.get_meta(LIBRARIES_SEEDED)?.as_deref() == Some("1"))
    }
}

fn query_all<T>(
    connection: &Connection,
    sql: &str,
    params: impl Params,
    read: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, DbError> {
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map(params, read)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn encode_json(value: &impl Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

fn decode_json<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let value: String = row.get(index)?;
    serde_json::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

fn invalid_text_value(index: usize, column: &str, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        Type::Text,
        Box::new(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid {column}: {value}"),
        )),
    )
}

#[cfg(test)]
mod tests;
