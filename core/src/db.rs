use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::types::Type;
use rusqlite::{params, Connection, OptionalExtension, Params, Row, TransactionBehavior};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::auth::{SessionRecord, UserRecord, UserRole};
use crate::catalog::{
    GameMetadataFields, LaunchConfig, ScanError, SourceKind, SteamConfig, SteamMetadata,
};
use crate::config::{
    generate_library_slug, normalize_language, LibraryConfig, LibraryContentType, SystemSettings,
};
use crate::plugin::settings::{NetworkSettings, PluginSettingsEntry};

const SCHEMA_VERSION: i32 = 3;
const GAMES_PLATFORM_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_games_platform ON games(platform)";
const SYSTEM_SETTINGS: &str = "system_settings";
const LIBRARIES_SEEDED: &str = "libraries_seeded";
pub const JOB_HISTORY_LIMIT: u32 = 100;

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS libraries (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    paths_json          TEXT NOT NULL,
    scan_config_json    TEXT NOT NULL,
    scraper_config_json TEXT NOT NULL,
    game_count          INTEGER NOT NULL DEFAULT 0,
    error_count         INTEGER NOT NULL DEFAULT 0,
    total_size_bytes    INTEGER NOT NULL DEFAULT 0,
    last_scanned_at     TEXT,
    last_duration_ms    INTEGER NOT NULL DEFAULT 0,
    updated_at          TEXT NOT NULL,
    content_type        TEXT NOT NULL DEFAULT 'pc',
    platform            TEXT
);

CREATE TABLE IF NOT EXISTS games (
    id                  TEXT PRIMARY KEY,
    library_id          TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    folder_name         TEXT NOT NULL,
    category_path_json  TEXT NOT NULL DEFAULT '[]',
    components_json     TEXT NOT NULL DEFAULT '[]',
    root_path           TEXT NOT NULL,
    source_kind         TEXT NOT NULL DEFAULT 'directory',
    has_metadata        INTEGER NOT NULL DEFAULT 0,
    title               TEXT NOT NULL,
    sort_title          TEXT NOT NULL,
    version             TEXT,
    summary             TEXT,
    size_bytes          INTEGER NOT NULL DEFAULT 0,
    file_count          INTEGER NOT NULL DEFAULT 0,
    launch_json         TEXT NOT NULL DEFAULT '{}',
    steam_json          TEXT NOT NULL DEFAULT '{}',
    external_ids_json   TEXT NOT NULL DEFAULT '{}',
    updated_at          TEXT NOT NULL,
    platform            TEXT,
    inferred_platform   TEXT
);
CREATE INDEX IF NOT EXISTS idx_games_library_id ON games(library_id);
CREATE INDEX IF NOT EXISTS idx_games_sort_title ON games(sort_title);

CREATE TABLE IF NOT EXISTS scan_errors (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    library_id          TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    item_id             TEXT,
    path                TEXT NOT NULL,
    reason              TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_scan_errors_library_id ON scan_errors(library_id);

CREATE TABLE IF NOT EXISTS users (
    id                  TEXT PRIMARY KEY,
    username            TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name        TEXT NOT NULL,
    role                TEXT NOT NULL,
    disabled            INTEGER NOT NULL DEFAULT 0,
    password_hash       TEXT NOT NULL,
    library_access_json TEXT NOT NULL,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id           TEXT PRIMARY KEY,
    token_hash   TEXT NOT NULL UNIQUE,
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    remember_me  INTEGER NOT NULL DEFAULT 0,
    user_agent   TEXT NOT NULL DEFAULT '',
    created_at   TEXT NOT NULL,
    last_used_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);

CREATE TABLE IF NOT EXISTS plugin_network_settings (
    id                   INTEGER PRIMARY KEY CHECK (id = 1),
    proxy_url            TEXT NOT NULL DEFAULT '',
    request_timeout_secs INTEGER NOT NULL DEFAULT 15,
    updated_at           TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS plugin_settings (
    plugin_id   TEXT PRIMARY KEY,
    enabled     INTEGER NOT NULL DEFAULT 1,
    values_json TEXT NOT NULL DEFAULT '{}',
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS jobs (
    id          TEXT PRIMARY KEY,
    job_type    TEXT NOT NULL,
    library_id  TEXT NOT NULL,
    status      TEXT NOT NULL,
    total       INTEGER NOT NULL DEFAULT 0,
    processed   INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_jobs_library_created ON jobs(library_id, created_at DESC);

CREATE TABLE IF NOT EXISTS job_items (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id        TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    item_id       TEXT NOT NULL,
    status        TEXT NOT NULL,
    warnings_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS idx_job_items_job_id ON job_items(job_id);

CREATE TABLE IF NOT EXISTS app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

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

#[derive(Debug, PartialEq, Eq)]
pub struct StoredLibrary {
    pub config: LibraryConfig,
    pub scan: LibraryScanStats,
    pub updated_at: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct LibraryScanStats {
    pub game_count: u64,
    pub error_count: u64,
    pub total_size_bytes: u64,
    pub last_scanned_at: Option<String>,
    pub last_duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGameComponent {
    pub name: String,
    pub kind: Option<String>,
    pub root_path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredGame {
    pub id: String,
    pub library_id: String,
    pub folder_name: String,
    pub category_path: Vec<String>,
    pub components: Vec<StoredGameComponent>,
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub inferred_platform: Option<String>,
    pub platform: Option<String>,
    pub size_bytes: u64,
    pub file_count: u64,
    pub metadata: StoredGameMetadata,
    pub updated_at: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct StoredGameMetadata {
    pub has_metadata: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_override: Option<String>,
    pub title: String,
    pub sort_title: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub launch: LaunchConfig,
    pub steam: SteamConfig,
    pub tags: Vec<String>,
    pub details: GameMetadataFields,
    pub external_ids: BTreeMap<String, String>,
}

// Keep the schema v2 JSON column readable by older versions.
#[derive(Deserialize, Serialize)]
struct GameMetadataJson {
    #[serde(flatten)]
    steam: SteamMetadata,
    #[serde(default)]
    details: GameMetadataFields,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform_override: Option<String>,
}

impl StoredGameMetadata {
    fn encode_steam_json(&self) -> rusqlite::Result<String> {
        encode_json(&GameMetadataJson {
            steam: SteamMetadata {
                config: self.steam.clone(),
                tags: self.tags.clone(),
            },
            details: self.details.clone(),
            platform_override: self.platform_override.clone(),
        })
    }
}

pub struct StoredNetworkSettings {
    pub settings: NetworkSettings,
    #[cfg(test)]
    pub updated_at: String,
}

pub struct StoredPluginSettings {
    pub plugin_id: String,
    pub settings: PluginSettingsEntry,
    #[cfg(test)]
    pub updated_at: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredJob {
    pub id: String,
    pub job_type: String,
    pub library_id: String,
    pub status: String,
    pub total: u64,
    pub processed: u64,
    pub created_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredJobItem {
    pub item_id: String,
    pub status: String,
    pub warnings: Vec<String>,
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

    pub fn seed_libraries(
        &self,
        libraries: &[LibraryConfig],
        updated_at: &str,
    ) -> Result<(), DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        for library in libraries {
            insert_library_row(&tx, library, updated_at)?;
        }
        tx.execute(
            "INSERT INTO app_meta (key, value) VALUES (?1, '1')",
            [LIBRARIES_SEEDED],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_libraries(&self) -> Result<Vec<StoredLibrary>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT * FROM libraries ORDER BY rowid",
            [],
            read_library,
        )
    }

    pub fn get_library(&self, id: &str) -> Result<Option<StoredLibrary>, DbError> {
        Ok(self
            .lock()?
            .query_row("SELECT * FROM libraries WHERE id = ?1", [id], read_library)
            .optional()?)
    }

    pub fn insert_library(&self, config: &LibraryConfig, updated_at: &str) -> Result<(), DbError> {
        insert_library_row(&*self.lock()?, config, updated_at)?;
        Ok(())
    }

    pub fn update_library_config(
        &self,
        config: &LibraryConfig,
        needs_scan: bool,
        updated_at: &str,
    ) -> Result<bool, DbError> {
        Ok(self.lock()?.execute(
            "UPDATE libraries SET name = ?2, paths_json = ?3, scan_config_json = ?4,
                 scraper_config_json = ?5, updated_at = ?6, slug = ?8, content_type = ?9, platform = ?10,
                 last_scanned_at = CASE WHEN ?7 THEN NULL ELSE last_scanned_at END,
                 last_duration_ms = CASE WHEN ?7 THEN 0 ELSE last_duration_ms END WHERE id = ?1",
            params![
                config.id,
                config.name,
                encode_json(&config.paths)?,
                encode_json(&config.scan)?,
                encode_json(&config.scraper)?,
                updated_at,
                needs_scan,
                config.slug,
                library_content_type(config.content_type),
                config.platform,
            ],
        )? != 0)
    }

    pub fn delete_library(&self, id: &str) -> Result<bool, DbError> {
        Ok(self
            .lock()?
            .execute("DELETE FROM libraries WHERE id = ?1", [id])?
            != 0)
    }

    pub fn list_games(&self, library_id: Option<&str>) -> Result<Vec<StoredGame>, DbError> {
        let connection = self.lock()?;
        match library_id {
            Some(id) => query_all(
                &connection,
                "SELECT * FROM games WHERE library_id = ?1 ORDER BY sort_title, id",
                [id],
                read_game,
            ),
            None => query_all(
                &connection,
                "SELECT * FROM games ORDER BY sort_title, id",
                [],
                read_game,
            ),
        }
    }

    pub fn list_scan_errors(&self, library_id: Option<&str>) -> Result<Vec<ScanError>, DbError> {
        let connection = self.lock()?;
        match library_id {
            Some(id) => query_all(
                &connection,
                "SELECT * FROM scan_errors WHERE library_id = ?1 ORDER BY id",
                [id],
                read_scan_error,
            ),
            None => query_all(
                &connection,
                "SELECT * FROM scan_errors ORDER BY id",
                [],
                read_scan_error,
            ),
        }
    }

    pub fn replace_library_scan(
        &self,
        library_id: &str,
        stats: &LibraryScanStats,
        games: &[StoredGame],
        errors: &[ScanError],
        updated_at: &str,
    ) -> Result<(), DbError> {
        if games.iter().any(|game| game.library_id != library_id)
            || errors.iter().any(|error| error.library_id != library_id)
        {
            return Err(DbError::ScanLibraryMismatch);
        }

        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE libraries SET game_count = ?2, error_count = ?3, total_size_bytes = ?4,
                 last_scanned_at = ?5, last_duration_ms = ?6, updated_at = ?7 WHERE id = ?1",
            params![
                library_id,
                stats.game_count,
                stats.error_count,
                stats.total_size_bytes,
                stats.last_scanned_at,
                stats.last_duration_ms,
                updated_at
            ],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        tx.execute("DELETE FROM games WHERE library_id = ?1", [library_id])?;
        tx.execute(
            "DELETE FROM scan_errors WHERE library_id = ?1",
            [library_id],
        )?;
        {
            let mut insert_game = tx.prepare(
                "INSERT INTO games (id, library_id, folder_name, category_path_json, components_json,
                     root_path, source_kind, has_metadata, title, sort_title, version, summary, size_bytes,
                     file_count, launch_json, steam_json, external_ids_json, updated_at, platform, inferred_platform)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            )?;
            for game in games {
                let metadata = &game.metadata;
                let source_kind = match game.source_kind {
                    SourceKind::Directory => "directory",
                    SourceKind::Archive => "archive",
                    SourceKind::Rom => "rom",
                };
                let root_path = game
                    .root_path
                    .to_str()
                    .ok_or_else(|| rusqlite::Error::InvalidPath(game.root_path.clone()))?;
                insert_game.execute(params![
                    game.id,
                    library_id,
                    game.folder_name,
                    encode_json(&game.category_path)?,
                    encode_json(&game.components)?,
                    root_path,
                    source_kind,
                    metadata.has_metadata,
                    metadata.title,
                    metadata.sort_title,
                    metadata.version,
                    metadata.summary,
                    game.size_bytes,
                    game.file_count,
                    encode_json(&metadata.launch)?,
                    metadata.encode_steam_json()?,
                    encode_json(&metadata.external_ids)?,
                    game.updated_at,
                    game.platform,
                    game.inferred_platform,
                ])?;
            }
        }
        insert_scan_errors(&tx, library_id, errors)?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_game_metadata(
        &self,
        library_id: &str,
        id: &str,
        metadata: &StoredGameMetadata,
        errors: &[ScanError],
        updated_at: &str,
    ) -> Result<(), DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        let changed = tx.execute(
            "UPDATE games SET has_metadata = ?2, title = ?3, sort_title = ?4, version = ?5, summary = ?6,
                 launch_json = ?7, steam_json = ?8, external_ids_json = ?9, updated_at = ?10,
                 platform = COALESCE(?12, inferred_platform)
             WHERE id = ?1 AND library_id = ?11",
            params![id, metadata.has_metadata, metadata.title, metadata.sort_title, metadata.version,
                metadata.summary, encode_json(&metadata.launch)?, metadata.encode_steam_json()?,
                encode_json(&metadata.external_ids)?, updated_at, library_id, metadata.platform_override],
        )?;
        if changed == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        let existing = query_all(
            &tx,
            "SELECT * FROM scan_errors WHERE library_id = ?1 AND item_id = ?2 ORDER BY path, reason",
            [library_id, id],
            read_scan_error,
        )?;
        let mut incoming: Vec<_> = errors.iter().collect();
        incoming.sort_unstable();
        if existing.iter().ne(incoming) {
            tx.execute(
                "DELETE FROM scan_errors WHERE library_id = ?1 AND item_id = ?2",
                [library_id, id],
            )?;
            insert_scan_errors(&tx, library_id, errors)?;
            tx.execute(
                "UPDATE libraries SET error_count = (SELECT COUNT(*) FROM scan_errors WHERE library_id = ?1)
                 WHERE id = ?1",
                [library_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

impl Db {
    pub fn list_users(&self) -> Result<Vec<UserRecord>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT * FROM users ORDER BY rowid",
            [],
            read_user,
        )
    }

    #[cfg(test)]
    pub fn get_user(&self, id: &str) -> Result<Option<UserRecord>, DbError> {
        Ok(self
            .lock()?
            .query_row("SELECT * FROM users WHERE id = ?1", [id], read_user)
            .optional()?)
    }

    #[cfg(test)]
    pub fn get_user_by_username(&self, username: &str) -> Result<Option<UserRecord>, DbError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT * FROM users WHERE username = ?1",
                [username],
                read_user,
            )
            .optional()?)
    }

    #[cfg(test)]
    pub fn upsert_user(&self, user: &UserRecord) -> Result<(), DbError> {
        upsert_user(&*self.lock()?, user)
    }

    #[cfg(test)]
    pub fn delete_user(&self, id: &str) -> Result<bool, DbError> {
        Ok(self
            .lock()?
            .execute("DELETE FROM users WHERE id = ?1", [id])?
            != 0)
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionRecord>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT * FROM sessions ORDER BY rowid",
            [],
            read_session,
        )
    }

    #[cfg(test)]
    pub fn get_session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<SessionRecord>, DbError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT * FROM sessions WHERE token_hash = ?1",
                [token_hash],
                read_session,
            )
            .optional()?)
    }

    #[cfg(test)]
    pub fn upsert_session(&self, session: &SessionRecord) -> Result<(), DbError> {
        upsert_session(&*self.lock()?, session)
    }

    pub fn update_session_last_used(&self, id: &str, last_used_at: &str) -> Result<bool, DbError> {
        Ok(self.lock()?.execute(
            "UPDATE sessions SET last_used_at = ? WHERE id = ?",
            [last_used_at, id],
        )? != 0)
    }

    #[cfg(test)]
    pub fn delete_session(&self, id: &str) -> Result<bool, DbError> {
        Ok(self
            .lock()?
            .execute("DELETE FROM sessions WHERE id = ?1", [id])?
            != 0)
    }

    pub fn save_auth(
        &self,
        users: Option<(&[UserRecord], &[UserRecord])>,
        sessions: Option<(&[SessionRecord], &[SessionRecord])>,
    ) -> Result<(), DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        if let Some((previous, next)) = users {
            sync_auth_rows(
                &tx,
                previous,
                next,
                |user| &user.id,
                upsert_user,
                "DELETE FROM users WHERE id = ?1",
            )?;
        }
        if let Some((previous, next)) = sessions {
            sync_auth_rows(
                &tx,
                previous,
                next,
                |session| &session.id,
                upsert_session,
                "DELETE FROM sessions WHERE id = ?1",
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get_plugin_network_settings(&self) -> Result<Option<StoredNetworkSettings>, DbError> {
        Ok(self.lock()?.query_row(
            "SELECT proxy_url, request_timeout_secs, updated_at FROM plugin_network_settings WHERE id = 1",
            [],
            |row| Ok(StoredNetworkSettings {
                settings: NetworkSettings { proxy_url: row.get(0)?, request_timeout_secs: row.get(1)? },
                #[cfg(test)]
                updated_at: row.get(2)?,
            }),
        ).optional()?)
    }

    pub fn upsert_plugin_network_settings(
        &self,
        settings: &NetworkSettings,
        updated_at: &str,
    ) -> Result<(), DbError> {
        self.lock()?.execute(
            "INSERT INTO plugin_network_settings (id, proxy_url, request_timeout_secs, updated_at)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET proxy_url = excluded.proxy_url,
                 request_timeout_secs = excluded.request_timeout_secs, updated_at = excluded.updated_at",
            params![settings.proxy_url, settings.request_timeout_secs, updated_at],
        )?;
        Ok(())
    }

    pub fn list_plugin_settings(&self) -> Result<Vec<StoredPluginSettings>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT * FROM plugin_settings ORDER BY plugin_id",
            [],
            read_plugin_settings,
        )
    }

    #[cfg(test)]
    pub fn get_plugin_settings(
        &self,
        plugin_id: &str,
    ) -> Result<Option<StoredPluginSettings>, DbError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT * FROM plugin_settings WHERE plugin_id = ?1",
                [plugin_id],
                read_plugin_settings,
            )
            .optional()?)
    }

    pub fn upsert_plugin_settings(
        &self,
        plugin_id: &str,
        settings: &PluginSettingsEntry,
        updated_at: &str,
    ) -> Result<(), DbError> {
        self.lock()?.execute(
            "INSERT INTO plugin_settings (plugin_id, enabled, values_json, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (plugin_id) DO UPDATE SET enabled = excluded.enabled,
                 values_json = excluded.values_json, updated_at = excluded.updated_at",
            params![plugin_id, settings.enabled, encode_json(&settings.values)?, updated_at],
        )?;
        Ok(())
    }

    pub fn create_job(&self, job: &StoredJob) -> Result<(), DbError> {
        self.lock()?.execute(
            "INSERT INTO jobs (id, job_type, library_id, status, total, processed, created_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![job.id, job.job_type, job.library_id, job.status, job.total, job.processed,
                job.created_at, job.finished_at],
        )?;
        Ok(())
    }

    pub fn update_job(
        &self,
        id: &str,
        status: &str,
        total: u64,
        processed: u64,
        finished_at: Option<&str>,
    ) -> Result<(), DbError> {
        update_job(&*self.lock()?, id, status, total, processed, finished_at)
    }

    pub fn record_job_item(&self, job_id: &str, item: &StoredJobItem) -> Result<(), DbError> {
        self.record_job_items(job_id, std::slice::from_ref(item))
    }

    pub(crate) fn record_job_items(
        &self,
        job_id: &str,
        items: &[StoredJobItem],
    ) -> Result<(), DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        insert_job_items(&tx, job_id, items)?;
        tx.execute(
            "UPDATE jobs SET processed = processed + ?2 WHERE id = ?1",
            params![job_id, items.len()],
        )?;
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub fn append_job_items(&self, job_id: &str, items: &[StoredJobItem]) -> Result<(), DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        insert_job_items(&tx, job_id, items)?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish_job(
        &self,
        id: &str,
        status: &str,
        total: u64,
        processed: u64,
        finished_at: &str,
    ) -> Result<Vec<String>, DbError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        update_job(&tx, id, status, total, processed, Some(finished_at))?;
        let pruned = prune_job_history(&tx)?;
        tx.commit()?;
        Ok(pruned)
    }

    #[cfg(test)]
    pub fn get_job(&self, id: &str) -> Result<Option<StoredJob>, DbError> {
        Ok(self
            .lock()?
            .query_row("SELECT * FROM jobs WHERE id = ?1", [id], read_job)
            .optional()?)
    }

    pub fn recent_jobs(
        &self,
        library_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<StoredJob>, DbError> {
        let connection = self.lock()?;
        match library_id {
            Some(id) => query_all(&connection,
                "SELECT * FROM jobs WHERE library_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
                params![id, limit], read_job),
            None => query_all(&connection,
                "SELECT * FROM jobs ORDER BY created_at DESC, rowid DESC LIMIT ?1",
                [limit], read_job),
        }
    }

    pub fn list_job_items(&self, job_id: &str) -> Result<Vec<StoredJobItem>, DbError> {
        query_all(
            &*self.lock()?,
            "SELECT item_id, status, warnings_json FROM job_items WHERE job_id = ?1 ORDER BY id",
            [job_id],
            |row| {
                Ok(StoredJobItem {
                    item_id: row.get(0)?,
                    status: row.get(1)?,
                    warnings: decode_json(row, 2)?,
                })
            },
        )
    }

    pub fn decode_job_status<T: DeserializeOwned>(status: &str) -> Result<T, DbError> {
        T::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(status))
            .map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)).into()
            })
    }

    pub fn fail_interrupted_jobs(&self, finished_at: &str) -> Result<usize, DbError> {
        Ok(self.lock()?.execute(
            "UPDATE jobs SET status = 'failed', finished_at = ?1 WHERE status IN ('queued', 'running')",
            [finished_at],
        )?)
    }

    pub fn prune_job_history(&self) -> Result<usize, DbError> {
        Ok(prune_job_history(&*self.lock()?)?.len())
    }
}

fn update_job(
    connection: &Connection,
    id: &str,
    status: &str,
    total: u64,
    processed: u64,
    finished_at: Option<&str>,
) -> Result<(), DbError> {
    let changed = connection.execute(
        "UPDATE jobs SET status = ?2, total = ?3, processed = ?4, finished_at = ?5 WHERE id = ?1",
        params![id, status, total, processed, finished_at],
    )?;
    if changed == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}

fn insert_job_items(
    connection: &Connection,
    job_id: &str,
    items: &[StoredJobItem],
) -> Result<(), DbError> {
    let mut insert = connection.prepare(
        "INSERT INTO job_items (job_id, item_id, status, warnings_json) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for item in items {
        insert.execute(params![
            job_id,
            item.item_id,
            item.status,
            encode_json(&item.warnings)?
        ])?;
    }
    Ok(())
}

fn prune_job_history(connection: &Connection) -> Result<Vec<String>, DbError> {
    query_all(
        connection,
        "DELETE FROM jobs WHERE id IN (
             SELECT id FROM jobs WHERE status IN ('completed', 'failed', 'cancelled')
             ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET ?1
         ) RETURNING id",
        [JOB_HISTORY_LIMIT],
        |row| row.get(0),
    )
}

fn sync_auth_rows<T: PartialEq>(
    connection: &Connection,
    previous: &[T],
    next: &[T],
    id: impl Fn(&T) -> &str,
    upsert: impl Fn(&Connection, &T) -> Result<(), DbError>,
    delete_sql: &str,
) -> Result<(), DbError> {
    let mut previous: HashMap<_, _> = previous.iter().map(|row| (id(row), row)).collect();
    for row in next {
        if previous.remove(id(row)) != Some(row) {
            upsert(connection, row)?;
        }
    }
    for id in previous.into_keys() {
        connection.execute(delete_sql, [id])?;
    }
    Ok(())
}

fn migrate_v2(connection: &Connection) -> Result<(), DbError> {
    let users = query_all(connection, "PRAGMA table_info(users)", [], |row| {
        row.get::<_, String>(1)
    })?;
    if !users.iter().any(|column| column == "preferences_json") {
        connection.execute(
            "ALTER TABLE users ADD COLUMN preferences_json TEXT NOT NULL DEFAULT '{}'",
            [],
        )?;
    }
    let libraries = query_all(connection, "PRAGMA table_info(libraries)", [], |row| {
        row.get::<_, String>(1)
    })?;
    if !libraries.iter().any(|column| column == "slug") {
        connection.execute("ALTER TABLE libraries ADD COLUMN slug TEXT", [])?;
    }
    let libraries = query_all(
        connection,
        "SELECT id, name, slug FROM libraries ORDER BY rowid",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    let mut reserved: HashSet<_> = libraries
        .iter()
        .flat_map(|(id, _, slug)| std::iter::once(id.clone()).chain(slug.iter().cloned()))
        .collect();
    for (id, name, slug) in libraries {
        if slug.is_none_or(|slug| slug.is_empty()) {
            let slug = generate_library_slug(&name, &id, &reserved);
            connection.execute(
                "UPDATE libraries SET slug = ?2 WHERE id = ?1",
                params![id, slug],
            )?;
            reserved.insert(slug);
        }
    }
    connection.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_libraries_slug ON libraries(slug)",
        [],
    )?;
    Ok(())
}

fn upsert_user(connection: &Connection, user: &UserRecord) -> Result<(), DbError> {
    let role = match user.role {
        UserRole::Admin => "admin",
        UserRole::User => "user",
    };
    connection.execute(
        "INSERT INTO users (id, username, display_name, role, disabled, password_hash,
             library_access_json, created_at, updated_at, preferences_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET username = excluded.username, display_name = excluded.display_name,
             role = excluded.role, disabled = excluded.disabled, password_hash = excluded.password_hash,
             library_access_json = excluded.library_access_json, updated_at = excluded.updated_at,
             preferences_json = excluded.preferences_json",
        params![user.id, user.username, user.display_name, role, user.disabled, user.password_hash,
            encode_json(&user.library_access)?, user.created_at, user.updated_at,
            encode_json(&user.preferences)?],
    )?;
    Ok(())
}

fn upsert_session(connection: &Connection, session: &SessionRecord) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO sessions (id, token_hash, user_id, remember_me, user_agent, created_at, last_used_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET token_hash = excluded.token_hash, user_id = excluded.user_id,
             remember_me = excluded.remember_me, user_agent = excluded.user_agent,
             last_used_at = excluded.last_used_at",
        params![session.id, session.token_hash, session.user_id, session.remember_me,
            session.user_agent, session.created_at, session.last_used_at],
    )?;
    Ok(())
}

fn migrate_v3(connection: &Connection) -> Result<(), DbError> {
    let libraries = query_all(connection, "PRAGMA table_info(libraries)", [], |row| {
        row.get::<_, String>(1)
    })?;
    if !libraries.iter().any(|column| column == "content_type") {
        connection.execute(
            "ALTER TABLE libraries ADD COLUMN content_type TEXT NOT NULL DEFAULT 'pc'",
            [],
        )?;
    }
    if !libraries.iter().any(|column| column == "platform") {
        connection.execute("ALTER TABLE libraries ADD COLUMN platform TEXT", [])?;
    }
    let games = query_all(connection, "PRAGMA table_info(games)", [], |row| {
        row.get::<_, String>(1)
    })?;
    if !games.iter().any(|column| column == "platform") {
        connection.execute("ALTER TABLE games ADD COLUMN platform TEXT", [])?;
    }
    if !games.iter().any(|column| column == "inferred_platform") {
        connection.execute("ALTER TABLE games ADD COLUMN inferred_platform TEXT", [])?;
    }
    connection.execute_batch(
        "UPDATE games SET inferred_platform = 'pc'
         WHERE inferred_platform IS NULL
           AND library_id IN (SELECT id FROM libraries WHERE content_type = 'pc');
         UPDATE games SET platform = COALESCE(platform, inferred_platform)
         WHERE platform IS NULL AND inferred_platform IS NOT NULL;",
    )?;
    connection.execute(GAMES_PLATFORM_INDEX, [])?;
    Ok(())
}

fn library_content_type(content_type: LibraryContentType) -> &'static str {
    match content_type {
        LibraryContentType::Pc => "pc",
        LibraryContentType::Rom => "rom",
    }
}

fn insert_library_row(
    connection: &Connection,
    config: &LibraryConfig,
    updated_at: &str,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO libraries (id, name, paths_json, scan_config_json, scraper_config_json, updated_at, slug, content_type, platform)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![config.id, config.name, encode_json(&config.paths)?, encode_json(&config.scan)?,
            encode_json(&config.scraper)?, updated_at, config.slug,
            library_content_type(config.content_type), config.platform],
    )?;
    Ok(())
}

fn insert_scan_errors(
    connection: &Connection,
    library_id: &str,
    errors: &[ScanError],
) -> rusqlite::Result<()> {
    let mut insert = connection.prepare(
        "INSERT INTO scan_errors (library_id, item_id, path, reason) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for error in errors {
        insert.execute(params![library_id, error.item_id, error.path, error.reason])?;
    }
    Ok(())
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

fn initialize_system_settings(connection: &Connection) -> rusqlite::Result<()> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_meta WHERE key = ?1)",
        [SYSTEM_SETTINGS],
        |row| row.get(0),
    )?;
    if exists {
        return Ok(());
    }

    // Read legacy language fields before AuthStore can rewrite preferences as theme-only.
    let legacy: Option<serde_json::Value> = connection
        .query_row(
            "SELECT preferences_json FROM users WHERE role = 'admin' AND disabled = 0
             ORDER BY rowid LIMIT 1",
            [],
            |row| decode_json(row, 0),
        )
        .optional()?;
    let mut settings = SystemSettings::default();
    if let Some(legacy) = legacy {
        if let Some(language) = legacy["metadata_language"]
            .as_str()
            .and_then(normalize_language)
        {
            settings.metadata_language = language.into();
        }
        match legacy["metadata_fallback_language"].as_str() {
            Some("") => settings.metadata_fallback_language.clear(),
            Some(value) => {
                if let Some(fallback) = normalize_language(value) {
                    settings.metadata_fallback_language = fallback.into();
                }
            }
            None => {}
        }
    }
    if settings.metadata_language == settings.metadata_fallback_language {
        settings.metadata_fallback_language.clear();
    }
    connection.execute(
        "INSERT INTO app_meta (key, value) VALUES (?1, ?2)",
        params![SYSTEM_SETTINGS, encode_json(&settings)?],
    )?;
    Ok(())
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

fn read_library(row: &Row<'_>) -> rusqlite::Result<StoredLibrary> {
    let content_type_index = row.as_ref().column_index("content_type")?;
    let content_type = match row.get::<_, String>(content_type_index)?.as_str() {
        "pc" => LibraryContentType::Pc,
        "rom" => LibraryContentType::Rom,
        value => {
            return Err(invalid_text_value(
                content_type_index,
                "content_type",
                value,
            ))
        }
    };
    Ok(StoredLibrary {
        config: LibraryConfig {
            content_type,
            platform: row.get("platform")?,
            id: row.get(0)?,
            name: row.get(1)?,
            paths: decode_json(row, 2)?,
            scan: decode_json(row, 3)?,
            scraper: decode_json(row, 4)?,
            slug: row.get("slug")?,
        },
        scan: LibraryScanStats {
            game_count: row.get(5)?,
            error_count: row.get(6)?,
            total_size_bytes: row.get(7)?,
            last_scanned_at: row.get(8)?,
            last_duration_ms: row.get(9)?,
        },
        updated_at: row.get(10)?,
    })
}

fn read_game(row: &Row<'_>) -> rusqlite::Result<StoredGame> {
    let source_kind = match row.get::<_, String>(6)?.as_str() {
        "directory" => SourceKind::Directory,
        "archive" => SourceKind::Archive,
        "rom" => SourceKind::Rom,
        value => return Err(invalid_text_value(6, "source_kind", value)),
    };
    let metadata: GameMetadataJson = decode_json(row, 15)?;
    Ok(StoredGame {
        id: row.get(0)?,
        library_id: row.get(1)?,
        folder_name: row.get(2)?,
        category_path: decode_json(row, 3)?,
        components: decode_json(row, 4)?,
        root_path: PathBuf::from(row.get::<_, String>(5)?),
        source_kind,
        inferred_platform: row.get("inferred_platform")?,
        platform: row.get("platform")?,
        size_bytes: row.get(12)?,
        file_count: row.get(13)?,
        metadata: StoredGameMetadata {
            platform_override: metadata.platform_override,
            has_metadata: row.get(7)?,
            title: row.get(8)?,
            sort_title: row.get(9)?,
            version: row.get(10)?,
            summary: row.get(11)?,
            launch: decode_json(row, 14)?,
            steam: metadata.steam.config,
            tags: metadata.steam.tags,
            details: metadata.details,
            external_ids: decode_json(row, 16)?,
        },
        updated_at: row.get(17)?,
    })
}

fn read_scan_error(row: &Row<'_>) -> rusqlite::Result<ScanError> {
    Ok(ScanError {
        library_id: row.get(1)?,
        item_id: row.get(2)?,
        path: row.get(3)?,
        reason: row.get(4)?,
    })
}

fn read_user(row: &Row<'_>) -> rusqlite::Result<UserRecord> {
    let role = match row.get::<_, String>(3)?.as_str() {
        "admin" => UserRole::Admin,
        "user" => UserRole::User,
        value => return Err(invalid_text_value(3, "role", value)),
    };
    Ok(UserRecord {
        id: row.get(0)?,
        username: row.get(1)?,
        display_name: row.get(2)?,
        role,
        disabled: row.get(4)?,
        password_hash: row.get(5)?,
        library_access: decode_json(row, 6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        preferences: decode_json(row, row.as_ref().column_index("preferences_json")?)?,
    })
}

fn read_session(row: &Row<'_>) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get(0)?,
        token_hash: row.get(1)?,
        user_id: row.get(2)?,
        remember_me: row.get(3)?,
        user_agent: row.get(4)?,
        created_at: row.get(5)?,
        last_used_at: row.get(6)?,
    })
}

fn read_plugin_settings(row: &Row<'_>) -> rusqlite::Result<StoredPluginSettings> {
    Ok(StoredPluginSettings {
        plugin_id: row.get(0)?,
        settings: PluginSettingsEntry {
            enabled: row.get(1)?,
            values: decode_json(row, 2)?,
        },
        #[cfg(test)]
        updated_at: row.get(3)?,
    })
}

fn read_job(row: &Row<'_>) -> rusqlite::Result<StoredJob> {
    Ok(StoredJob {
        id: row.get(0)?,
        job_type: row.get(1)?,
        library_id: row.get(2)?,
        status: row.get(3)?,
        total: row.get(4)?,
        processed: row.get(5)?,
        created_at: row.get(6)?,
        finished_at: row.get(7)?,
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
mod tests {
    use super::*;
    use crate::auth::LibraryAccess;
    use rusqlite::ErrorCode;
    use serde_json::json;
    use tempfile::TempDir;

    const CREATED: &str = "2026-12-21T01:00:00Z";
    const UPDATED: &str = "2026-12-21T02:00:00Z";

    fn open_db() -> (TempDir, Db) {
        let temp = tempfile::tempdir().unwrap();
        let db = Db::open(&temp.path().join("arcadock.db")).unwrap();
        (temp, db)
    }

    fn library(id: &str) -> LibraryConfig {
        LibraryConfig {
            content_type: Default::default(),
            platform: None,
            slug: None,
            id: id.into(),
            name: format!("Library {id}"),
            paths: vec![PathBuf::from("/nas/游戏")],
            scan: Default::default(),
            scraper: Default::default(),
        }
    }

    fn game(id: &str, library_id: &str) -> StoredGame {
        let root_path = PathBuf::from("/nas/游戏");
        StoredGame {
            id: id.into(),
            library_id: library_id.into(),
            folder_name: "游戏".into(),
            category_path: vec!["冒险".into()],
            components: vec![StoredGameComponent {
                name: "主体".into(),
                kind: Some("base".into()),
                root_path: root_path.join("主体"),
                size_bytes: 30,
                file_count: 3,
            }],
            root_path,
            source_kind: SourceKind::Directory,
            inferred_platform: Some("pc".into()),
            platform: Some("pc".into()),
            size_bytes: 50,
            file_count: 5,
            metadata: StoredGameMetadata {
                platform_override: None,
                has_metadata: true,
                title: "Game".into(),
                sort_title: "game".into(),
                version: Some("1.2".into()),
                summary: Some("Adventure".into()),
                launch: LaunchConfig {
                    exe: Some("Game.exe".into()),
                    args: "-windowed".into(),
                    working_dir: ".".into(),
                },
                tags: vec!["冒险".into()],
                details: GameMetadataFields::default(),
                steam: SteamConfig::default(),
                external_ids: BTreeMap::from([("steam".into(), "123456".into())]),
            },
            updated_at: CREATED.into(),
        }
    }

    fn scan_error(library_id: &str, item_id: Option<&str>) -> ScanError {
        ScanError {
            library_id: library_id.into(),
            item_id: item_id.map(str::to_owned),
            path: "/nas/游戏".into(),
            reason: "invalid metadata".into(),
        }
    }

    fn stats(games: &[StoredGame], errors: &[ScanError]) -> LibraryScanStats {
        LibraryScanStats {
            game_count: games.len() as u64,
            error_count: errors.len() as u64,
            total_size_bytes: games.iter().map(|game| game.size_bytes).sum(),
            last_scanned_at: Some(UPDATED.into()),
            last_duration_ms: 25,
        }
    }

    fn job(id: &str, library_id: &str, status: &str) -> StoredJob {
        StoredJob {
            id: id.into(),
            job_type: "scrape".into(),
            library_id: library_id.into(),
            status: status.into(),
            total: 2,
            processed: 0,
            created_at: CREATED.into(),
            finished_at: None,
        }
    }

    #[test]
    fn initializes_nested_database_and_reopens_idempotently() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data").join("arcadock.db");
        let db = Db::open(&path).unwrap();
        db.set_meta("key", "persistent").unwrap();
        drop(db);

        let db = Db::open(&path).unwrap();
        assert_eq!(db.get_meta("key").unwrap().as_deref(), Some("persistent"));
        let connection = db.lock().unwrap();
        let pragma_number = |pragma| {
            connection
                .pragma_query_value(None, pragma, |row| row.get::<_, i32>(0))
                .unwrap()
        };
        assert_eq!(pragma_number("user_version"), 3);
        assert_eq!(pragma_number("synchronous"), 1);
        assert_eq!(pragma_number("foreign_keys"), 1);
        assert_eq!(pragma_number("busy_timeout"), 5000);
        assert_eq!(
            connection
                .pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
                .unwrap(),
            "wal"
        );
        let names = query_all(
            &connection,
            "SELECT name FROM sqlite_schema
             WHERE type IN ('table', 'index') AND name NOT LIKE 'sqlite_%' ORDER BY name",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
        assert_eq!(
            names,
            [
                "app_meta",
                "games",
                "idx_games_library_id",
                "idx_games_platform",
                "idx_games_sort_title",
                "idx_job_items_job_id",
                "idx_jobs_library_created",
                "idx_libraries_slug",
                "idx_scan_errors_library_id",
                "idx_sessions_user_id",
                "job_items",
                "jobs",
                "libraries",
                "plugin_network_settings",
                "plugin_settings",
                "scan_errors",
                "sessions",
                "users"
            ]
        );
    }

    #[test]
    fn system_settings_migrate_only_the_first_enabled_admin() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("arcadock.db");
        drop(Db::open(&path).unwrap());
        let raw = Connection::open(&path).unwrap();
        raw.execute("DELETE FROM app_meta WHERE key = ?1", [SYSTEM_SETTINGS])
            .unwrap();

        for (id, role, disabled, preferences) in [
            ("member", "user", false, r#"{"metadata_language":"ko"}"#),
            ("disabled", "admin", true, r#"{"metadata_language":"ko"}"#),
            (
                "first",
                "admin",
                false,
                r#"{"metadata_language":"invalid","metadata_fallback_language":""}"#,
            ),
            (
                "later",
                "admin",
                false,
                r#"{"metadata_language":"ja","metadata_fallback_language":"ja"}"#,
            ),
        ] {
            raw.execute(
                "INSERT INTO users (id, username, display_name, role, disabled, password_hash,
                 library_access_json, created_at, updated_at, preferences_json)
                 VALUES (?1, ?1, ?1, ?2, ?3, 'hash', ?4, ?5, ?5, ?6)",
                params![
                    id,
                    role,
                    disabled,
                    encode_json(&LibraryAccess::all()).unwrap(),
                    CREATED,
                    preferences
                ],
            )
            .unwrap();
        }

        assert_eq!(
            Db::open(&path).unwrap().system_settings().unwrap(),
            SystemSettings {
                metadata_language: "zh-Hans".into(),
                metadata_fallback_language: String::new(),
            }
        );
    }

    #[test]
    fn migrates_existing_v1_users_sessions_and_library_slugs_idempotently() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("arcadock.db");
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        for (id, name) in [
            ("lib_1", "独立游戏"),
            ("lib_2", "PC / Indie"),
            ("lib_3", "PC -- Indie"),
            ("pc-indie", "Other"),
            ("lib_4", "!!!"),
            ("lib_5", "PC Indie"),
        ] {
            connection.execute(
                r#"INSERT INTO libraries (id, name, paths_json, scan_config_json, scraper_config_json, updated_at)
                   VALUES (?1, ?2, '["repo"]', '{}', '{"language":"schinese"}', ?3)"#,
                [id, name, CREATED],
            ).unwrap();
        }
        connection
            .execute(
                "INSERT INTO users VALUES ('u1', 'admin', 'Admin', 'admin', 0, 'hash', ?1, ?2, ?2)",
                params![encode_json(&LibraryAccess::all()).unwrap(), CREATED],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO sessions (id, token_hash, user_id, created_at, last_used_at)
             VALUES ('s1', 'token', 'u1', ?1, ?1)",
                [CREATED],
            )
            .unwrap();
        drop(connection);

        let expected = [
            "独立游戏",
            "pc-indie-2",
            "pc-indie-3",
            "other",
            "lib_4",
            "pc-indie-4",
        ];
        for attempt in 0..3 {
            let db = Db::open(&path).unwrap();
            let libraries = db.list_libraries().unwrap();
            assert_eq!(
                libraries
                    .iter()
                    .map(|library| library.config.slug())
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(libraries[0].config.scraper.languages(), ["zh-Hans", "en"]);
            assert_eq!(
                db.get_user("u1").unwrap().unwrap().preferences,
                Default::default()
            );
            assert_eq!(db.list_sessions().unwrap()[0].user_id, "u1");
            let connection = db.lock().unwrap();
            assert!(connection
                .execute(
                    "UPDATE libraries SET slug = '独立游戏' WHERE id = 'lib_2'",
                    []
                )
                .is_err());
            if attempt == 1 {
                // Exercise a v1 marker with both columns and the index already present.
                connection.pragma_update(None, "user_version", 1).unwrap();
            }
        }
    }

    #[test]
    fn migrates_v2_games_to_pc_without_rescanning() {
        let (temp, db) = open_db();
        let path = temp.path().join("arcadock.db");
        let games = [game("original", "lib")];
        db.insert_library(&library("lib"), CREATED).unwrap();
        db.replace_library_scan("lib", &stats(&games, &[]), &games, &[], UPDATED)
            .unwrap();
        db.lock()
            .unwrap()
            .execute_batch(
                "DROP INDEX idx_games_platform;
             ALTER TABLE games DROP COLUMN platform;
             ALTER TABLE games DROP COLUMN inferred_platform;
             ALTER TABLE libraries DROP COLUMN content_type;
             ALTER TABLE libraries DROP COLUMN platform;
             PRAGMA user_version = 2;",
            )
            .unwrap();
        drop(db);

        for attempt in 0..3 {
            let db = Db::open(&path).unwrap();
            let library = db.get_library("lib").unwrap().unwrap();
            assert_eq!(library.config.content_type, LibraryContentType::Pc);
            assert_eq!(library.config.platform, None);
            assert_eq!(library.scan, stats(&games, &[]));
            assert_eq!(db.list_games(None).unwrap(), games);
            let connection = db.lock().unwrap();
            let version: i32 = connection
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(version, 3);
            if attempt == 0 {
                connection.pragma_update(None, "user_version", 2).unwrap();
            }
        }
    }

    #[test]
    fn rom_platform_and_override_round_trip() {
        let (_temp, db) = open_db();
        let mut config = library("lib");
        config.content_type = LibraryContentType::Rom;
        config.platform = Some("switch".into());
        db.insert_library(&config, CREATED).unwrap();
        assert_eq!(db.get_library("lib").unwrap().unwrap().config, config);
        config.platform = Some("ps2".into());
        assert!(db.update_library_config(&config, true, UPDATED).unwrap());
        assert_eq!(db.get_library("lib").unwrap().unwrap().config, config);

        let mut rom = game("rom", "lib");
        rom.source_kind = SourceKind::Rom;
        rom.inferred_platform = config.platform;
        rom.platform.clone_from(&rom.inferred_platform);
        let mut games = [rom];
        db.replace_library_scan("lib", &stats(&games, &[]), &games, &[], UPDATED)
            .unwrap();
        assert_eq!(db.list_games(None).unwrap(), games);
        for platform_override in [Some("psx".to_owned()), None] {
            let rom = &mut games[0];
            rom.metadata.platform_override = platform_override;
            rom.platform = rom
                .metadata
                .platform_override
                .clone()
                .or_else(|| rom.inferred_platform.clone());
            rom.updated_at = UPDATED.into();
            db.update_game_metadata("lib", "rom", &rom.metadata, &[], UPDATED)
                .unwrap();
            assert_eq!(db.list_games(None).unwrap(), games);
        }
    }

    #[test]
    fn schema_initialization_rolls_back_on_error() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("arcadock.db");
        let original = Connection::open(&path).unwrap();
        original
            .execute_batch(
                "CREATE TABLE games (id TEXT PRIMARY KEY); INSERT INTO games VALUES ('original');",
            )
            .unwrap();
        assert!(matches!(Db::open(&path), Err(DbError::Open { .. })));
        assert_eq!(
            original
                .pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))
                .unwrap(),
            0
        );
        let tables = query_all(
            &original,
            "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
        assert_eq!(tables, ["games"]);
        assert_eq!(
            original
                .query_row("SELECT id FROM games", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "original"
        );
    }

    #[test]
    fn metadata_upserts_and_seed_marker_are_shared_and_persisted() {
        let (temp, db) = open_db();
        assert_eq!(db.get_meta("missing").unwrap(), None);
        assert!(!db.libraries_seeded().unwrap());
        db.set_meta("setting", "first").unwrap();
        db.clone().set_meta("setting", "second").unwrap();
        assert_eq!(db.get_meta("setting").unwrap().as_deref(), Some("second"));
        db.seed_libraries(&[], CREATED).unwrap();
        drop(db);

        let reopened = Db::open(&temp.path().join("arcadock.db")).unwrap();
        assert!(reopened.libraries_seeded().unwrap());
        assert_eq!(
            reopened.get_meta("libraries_seeded").unwrap().as_deref(),
            Some("1")
        );
    }

    #[test]
    fn schema_v2_steam_json_round_trips_legacy_tags() {
        let (_temp, db) = open_db();
        db.insert_library(&library("a"), CREATED).unwrap();
        let games = [game("game-a", "a")];
        db.replace_library_scan("a", &stats(&games, &[]), &games, &[], CREATED)
            .unwrap();
        let legacy = json!({
            "tags": ["冒险", " Deck ", "冒险"],
            "proton": {"tool": "GE", "env": {"LANG": "ja_JP.UTF-8"}, "launch_options": "%command%"},
        });
        db.lock()
            .unwrap()
            .execute("UPDATE games SET steam_json = ?1", [legacy.to_string()])
            .unwrap();

        let mut stored = db.list_games(Some("a")).unwrap().remove(0);
        assert_eq!(json!(stored.metadata.tags), legacy["tags"]);
        assert_eq!(json!(stored.metadata.steam.proton), legacy["proton"]);
        stored.metadata.details.original_title = Some("原題".into());
        db.update_game_metadata("a", "game-a", &stored.metadata, &[], UPDATED)
            .unwrap();
        assert_eq!(
            db.list_games(Some("a")).unwrap()[0].metadata,
            stored.metadata
        );
        let connection = db.lock().unwrap();
        let wire: String = connection
            .query_row("SELECT steam_json FROM games", [], |row| row.get(0))
            .unwrap();
        let wire: serde_json::Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(wire["tags"], legacy["tags"]);
        assert_eq!(wire["proton"], legacy["proton"]);
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn metadata_update_only_replaces_changed_item_errors() {
        let (_temp, db) = open_db();
        let (_reference_temp, reference) = open_db();
        let mut game = game("game-a", "a");
        let source_error = scan_error("a", None);
        let first = scan_error("a", Some("game-a"));
        let second = ScanError {
            reason: "missing asset".into(),
            ..first.clone()
        };
        for db in [&db, &reference] {
            db.insert_library(&library("a"), CREATED).unwrap();
            db.replace_library_scan(
                "a",
                &stats(
                    std::slice::from_ref(&game),
                    std::slice::from_ref(&source_error),
                ),
                std::slice::from_ref(&game),
                std::slice::from_ref(&source_error),
                CREATED,
            )
            .unwrap();
        }

        game.updated_at = UPDATED.into();
        for errors in [vec![first.clone()], vec![second.clone()], vec![]] {
            db.update_game_metadata("a", &game.id, &game.metadata, &errors, UPDATED)
                .unwrap();
            let all_errors = [vec![source_error.clone()], errors].concat();
            reference
                .replace_library_scan(
                    "a",
                    &stats(std::slice::from_ref(&game), &all_errors),
                    std::slice::from_ref(&game),
                    &all_errors,
                    UPDATED,
                )
                .unwrap();
            assert_eq!(
                db.list_scan_errors(Some("a")).unwrap(),
                reference.list_scan_errors(Some("a")).unwrap()
            );
            assert_eq!(
                db.list_games(Some("a")).unwrap(),
                reference.list_games(Some("a")).unwrap()
            );
            let stored = db.get_library("a").unwrap().unwrap();
            assert_eq!(
                stored.scan,
                reference.get_library("a").unwrap().unwrap().scan
            );
            assert_eq!(stored.updated_at, CREATED);
        }
        db.update_game_metadata(
            "a",
            &game.id,
            &game.metadata,
            &[first.clone(), second.clone()],
            UPDATED,
        )
        .unwrap();
        db.lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_delete BEFORE DELETE ON scan_errors
                 BEGIN SELECT RAISE(ABORT, 'unexpected error deletion'); END;
             CREATE TRIGGER reject_insert BEFORE INSERT ON scan_errors
                 BEGIN SELECT RAISE(ABORT, 'unexpected error insertion'); END;
             CREATE TRIGGER reject_count BEFORE UPDATE OF error_count ON libraries
                 BEGIN SELECT RAISE(ABORT, 'unexpected error recount'); END;",
            )
            .unwrap();
        db.update_game_metadata(
            "a",
            &game.id,
            &game.metadata,
            &[second.clone(), first.clone()],
            CREATED,
        )
        .unwrap();
        assert_eq!(
            db.list_scan_errors(Some("a")).unwrap(),
            [source_error, first, second]
        );
        assert_eq!(db.list_games(Some("a")).unwrap()[0].updated_at, CREATED);
        assert!(db
            .update_game_metadata("a", &game.id, &game.metadata, &[], UPDATED)
            .is_err());
        assert_eq!(db.list_games(Some("a")).unwrap()[0].updated_at, CREATED);
    }

    #[test]
    fn catalog_reads_replaces_updates_and_cascades_per_library() {
        let (_temp, db) = open_db();
        let mut library_a = library("a");
        let library_b = library("b");
        assert!(db.get_library("a").unwrap().is_none());
        db.insert_library(&library_a, CREATED).unwrap();
        db.insert_library(&library_b, CREATED).unwrap();
        assert_eq!(
            db.get_library("a").unwrap().unwrap().scan.last_scanned_at,
            None
        );

        let games_a = [game("game-a", "a")];
        let errors_a = [scan_error("a", Some("game-a"))];
        let games_b = [game("game-b", "b")];
        let errors_b = [scan_error("b", None)];
        let stats_a = stats(&games_a, &errors_a);
        db.replace_library_scan("a", &stats_a, &games_a, &errors_a, UPDATED)
            .unwrap();
        db.replace_library_scan(
            "b",
            &stats(&games_b, &errors_b),
            &games_b,
            &errors_b,
            UPDATED,
        )
        .unwrap();

        assert_eq!(db.list_games(Some("a")).unwrap(), games_a);
        assert_eq!(db.list_games(Some("b")).unwrap(), games_b);
        assert_eq!(db.list_games(None).unwrap().len(), 2);
        assert_eq!(db.list_scan_errors(Some("a")).unwrap(), errors_a);
        assert_eq!(db.list_scan_errors(None).unwrap().len(), 2);
        let stored = db.get_library("a").unwrap().unwrap();
        assert_eq!(stored.scan, stats_a);
        assert_eq!(stored.updated_at, UPDATED);
        assert_eq!(stored.config, library_a);

        library_a.scan.use_standard_package_layout = true;
        library_a.scraper.language = Some("en".into());
        library_a.paths.push(PathBuf::from("/nas/other"));
        assert!(db
            .update_library_config(&library_a, false, UPDATED)
            .unwrap());
        assert_eq!(db.list_libraries().unwrap()[0].config, library_a);
        assert_eq!(db.get_library("a").unwrap().unwrap().scan, stats_a);
        assert_eq!(db.list_games(Some("a")).unwrap(), games_a);

        let mut expected = game("game-a", "a");
        expected.metadata.has_metadata = false;
        expected.metadata.title = "Edited".into();
        expected.metadata.sort_title = "edited".into();
        expected.metadata.summary = None;
        expected.metadata.version = None;
        expected.metadata.launch = LaunchConfig::default();
        expected.metadata.steam = SteamConfig::default();
        expected.metadata.tags.clear();
        expected.metadata.external_ids.clear();
        expected.updated_at = UPDATED.into();
        db.update_game_metadata("a", "game-a", &expected.metadata, &[], UPDATED)
            .unwrap();
        assert_eq!(db.list_games(Some("a")).unwrap(), [expected]);

        let replacement = [game("new-a", "a")];
        db.replace_library_scan("a", &stats(&replacement, &[]), &replacement, &[], UPDATED)
            .unwrap();
        assert_eq!(db.list_games(Some("a")).unwrap(), replacement);
        assert!(db.list_scan_errors(Some("a")).unwrap().is_empty());
        assert_eq!(db.list_games(Some("b")).unwrap(), games_b);
        assert_eq!(db.list_scan_errors(Some("b")).unwrap(), errors_b);

        assert!(db.delete_library("b").unwrap());
        assert!(!db.delete_library("b").unwrap());
        assert!(db.get_library("b").unwrap().is_none());
        assert_eq!(db.list_games(None).unwrap(), replacement);
        assert!(db.list_scan_errors(None).unwrap().is_empty());
    }

    #[test]
    fn archive_source_kind_persists_across_reopen() {
        let (temp, db) = open_db();
        db.insert_library(&library("a"), CREATED).unwrap();
        let mut archive = game("archive", "a");
        archive.source_kind = SourceKind::Archive;
        let games = [archive];
        db.replace_library_scan("a", &stats(&games, &[]), &games, &[], UPDATED)
            .unwrap();
        drop(db);

        let db = Db::open(&temp.path().join("arcadock.db")).unwrap();
        assert_eq!(db.list_games(Some("a")).unwrap(), games);
    }

    #[test]
    fn failed_scan_replacement_rolls_back_library_stats_and_rows() {
        let (_temp, db) = open_db();
        db.insert_library(&library("a"), CREATED).unwrap();
        db.insert_library(&library("b"), CREATED).unwrap();
        let games_a = [game("original", "a")];
        let errors_a = [scan_error("a", Some("original"))];
        let games_b = [game("already-in-b", "b")];
        db.replace_library_scan(
            "a",
            &stats(&games_a, &errors_a),
            &games_a,
            &errors_a,
            CREATED,
        )
        .unwrap();
        db.replace_library_scan("b", &stats(&games_b, &[]), &games_b, &[], CREATED)
            .unwrap();
        let original = db.get_library("a").unwrap();

        let invalid = [
            game("first-insert-succeeds", "a"),
            game("already-in-b", "a"),
        ];
        let error = db
            .replace_library_scan("a", &stats(&invalid, &[]), &invalid, &[], UPDATED)
            .unwrap_err();
        assert!(matches!(error, DbError::Sql(ref error)
            if error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)));
        assert_eq!(db.get_library("a").unwrap(), original);
        assert_eq!(db.list_games(Some("a")).unwrap(), games_a);
        assert_eq!(db.list_games(Some("b")).unwrap(), games_b);
        assert_eq!(db.list_scan_errors(Some("a")).unwrap(), errors_a);

        assert!(matches!(
            db.replace_library_scan("a", &stats(&games_b, &[]), &games_b, &[], UPDATED),
            Err(DbError::ScanLibraryMismatch)
        ));
        assert!(db
            .replace_library_scan("missing", &stats(&[], &[]), &[], &[], UPDATED)
            .is_err());
    }

    #[test]
    fn users_and_sessions_upsert_lookup_update_and_cascade() {
        let (_temp, db) = open_db();
        let mut user = UserRecord {
            id: "user-1".into(),
            username: "Admin".into(),
            display_name: "管理员".into(),
            role: UserRole::Admin,
            disabled: false,
            password_hash: "fixture-password-hash".into(),
            library_access: LibraryAccess::all(),
            preferences: Default::default(),
            created_at: CREATED.into(),
            updated_at: CREATED.into(),
        };
        let mut session = SessionRecord {
            id: "session-1".into(),
            token_hash: "fixture-token-hash".into(),
            user_id: user.id.clone(),
            remember_me: false,
            user_agent: "fixture-client".into(),
            created_at: CREATED.into(),
            last_used_at: CREATED.into(),
        };

        assert!(db.upsert_session(&session).is_err());
        db.upsert_user(&user).unwrap();
        assert_eq!(
            db.get_user_by_username("aDMIN").unwrap().unwrap().id,
            user.id
        );
        let mut duplicate = user.clone();
        duplicate.id = "duplicate-user".into();
        duplicate.username = "admin".into();
        assert!(db.upsert_user(&duplicate).is_err());

        db.upsert_session(&session).unwrap();
        user.display_name = "普通用户".into();
        user.role = UserRole::User;
        user.disabled = true;
        user.updated_at = UPDATED.into();
        db.upsert_user(&user).unwrap();
        let stored = db.get_user(&user.id).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(stored).unwrap(),
            serde_json::to_value(&user).unwrap()
        );
        assert_eq!(db.list_users().unwrap().len(), 1);
        assert_eq!(db.list_sessions().unwrap().len(), 1);

        session.token_hash = "rotated-fixture-token-hash".into();
        session.remember_me = true;
        db.upsert_session(&session).unwrap();
        assert!(!db
            .update_session_last_used("missing-session", UPDATED)
            .unwrap());
        assert!(db.update_session_last_used(&session.id, UPDATED).unwrap());
        session.last_used_at = UPDATED.into();
        let stored = db
            .get_session_by_token_hash(&session.token_hash)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(stored).unwrap(),
            serde_json::to_value(&session).unwrap()
        );

        assert!(db.delete_session(&session.id).unwrap());
        assert!(!db.delete_session(&session.id).unwrap());
        assert!(db
            .get_session_by_token_hash(&session.token_hash)
            .unwrap()
            .is_none());
        db.upsert_session(&session).unwrap();
        assert!(db.delete_user(&user.id).unwrap());
        assert!(!db.delete_user(&user.id).unwrap());
        assert!(db.get_user(&user.id).unwrap().is_none());
        assert!(db.list_sessions().unwrap().is_empty());
    }

    #[test]
    fn plugin_network_and_plugin_settings_insert_and_update() {
        let (_temp, db) = open_db();
        assert!(db.get_plugin_network_settings().unwrap().is_none());
        assert!(db.get_plugin_settings("steam").unwrap().is_none());
        let mut network = NetworkSettings::default();
        db.upsert_plugin_network_settings(&network, CREATED)
            .unwrap();
        assert_eq!(
            db.get_plugin_network_settings()
                .unwrap()
                .unwrap()
                .settings
                .request_timeout_secs,
            15
        );
        network.proxy_url = "http://localhost:8080".into();
        network.request_timeout_secs = 25;
        db.upsert_plugin_network_settings(&network, UPDATED)
            .unwrap();
        let stored = db.get_plugin_network_settings().unwrap().unwrap();
        assert!(stored.settings == network);
        assert_eq!(stored.updated_at, UPDATED);

        let mut settings = PluginSettingsEntry::default();
        db.upsert_plugin_settings("steam", &settings, CREATED)
            .unwrap();
        db.upsert_plugin_settings("vndb", &settings, CREATED)
            .unwrap();
        assert!(
            db.get_plugin_settings("steam")
                .unwrap()
                .unwrap()
                .settings
                .enabled
        );
        settings.enabled = false;
        settings
            .values
            .insert("selection".into(), json!(["中文", 123, true]));
        db.upsert_plugin_settings("steam", &settings, UPDATED)
            .unwrap();
        let stored = db.get_plugin_settings("steam").unwrap().unwrap();
        assert_eq!(stored.plugin_id, "steam");
        assert!(stored.settings == settings);
        assert_eq!(stored.updated_at, UPDATED);
        let all = db.list_plugin_settings().unwrap();
        assert_eq!(all.len(), 2);
        assert!(all[1].settings.enabled);
    }

    #[test]
    fn jobs_and_items_persist_and_interrupted_jobs_are_failed() {
        let (temp, db) = open_db();
        let queued = job("queued", "a", "queued");
        let mut running = job("running", "a", "queued");
        let mut completed = job("completed", "b", "running");
        db.create_job(&queued).unwrap();
        db.create_job(&running).unwrap();
        db.create_job(&completed).unwrap();
        assert!(db.create_job(&queued).is_err());
        db.update_job(&running.id, "running", 5, 2, None).unwrap();
        running.status = "running".into();
        running.total = 5;
        running.processed = 2;
        db.update_job(&completed.id, "completed", 2, 2, Some(CREATED))
            .unwrap();
        completed.status = "completed".into();
        completed.processed = 2;
        completed.finished_at = Some(CREATED.into());
        assert_eq!(db.get_job(&running.id).unwrap(), Some(running));
        assert_eq!(db.recent_jobs(Some("a"), 1).unwrap()[0].id, "running");
        assert_eq!(db.recent_jobs(None, 1).unwrap()[0].id, "completed");

        let items = [
            StoredJobItem {
                item_id: "game-a".into(),
                status: "failed".into(),
                warnings: vec!["插件错误".into()],
            },
            StoredJobItem {
                item_id: "game-b".into(),
                status: "succeeded".into(),
                warnings: Vec::new(),
            },
        ];
        db.append_job_items("running", &items).unwrap();
        assert!(db.append_job_items("missing", &items).is_err());
        drop(db);

        let db = Db::open(&temp.path().join("arcadock.db")).unwrap();
        assert_eq!(db.list_job_items("running").unwrap(), items);
        assert_eq!(db.fail_interrupted_jobs(UPDATED).unwrap(), 2);
        assert_eq!(db.fail_interrupted_jobs(UPDATED).unwrap(), 0);
        assert_eq!(db.get_job("completed").unwrap(), Some(completed));
        for id in ["queued", "running"] {
            let failed = db.get_job(id).unwrap().unwrap();
            assert_eq!(failed.status, "failed");
            assert_eq!(failed.finished_at.as_deref(), Some(UPDATED));
        }
        assert_eq!(db.get_job("running").unwrap().unwrap().processed, 2);
    }

    #[test]
    fn job_pruning_retains_one_hundred_terminal_jobs_and_active_jobs() {
        let (_temp, db) = open_db();
        db.create_job(&job("queued", "a", "queued")).unwrap();
        db.create_job(&job("running", "b", "running")).unwrap();
        let statuses = ["completed", "failed", "cancelled"];
        for index in 0..103 {
            let status = statuses[index % statuses.len()];
            let mut entry = job(&format!("job-{index:03}"), "a", status);
            entry.created_at = format!("2026-12-21T01:{:02}:{:02}Z", index / 60, index % 60);
            entry.finished_at = Some(UPDATED.into());
            db.create_job(&entry).unwrap();
        }
        let items = [StoredJobItem {
            item_id: "game-a".into(),
            status: "succeeded".into(),
            warnings: Vec::new(),
        }];
        db.append_job_items("job-000", &items).unwrap();
        db.append_job_items("job-003", &items).unwrap();

        assert_eq!(db.prune_job_history().unwrap(), 3);
        assert_eq!(db.prune_job_history().unwrap(), 0);
        let history = db.recent_jobs(None, 200).unwrap();
        assert_eq!(history.len(), 102);
        assert_eq!(history[0].id, "job-102");
        assert_eq!(history[99].id, "job-003");
        assert!(db.get_job("job-002").unwrap().is_none());
        assert!(db.get_job("queued").unwrap().is_some());
        assert!(db.get_job("running").unwrap().is_some());
        assert!(db.list_job_items("job-000").unwrap().is_empty());
        assert_eq!(db.list_job_items("job-003").unwrap(), items);
    }

    #[test]
    fn corrupt_file_is_reported_and_preserved() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("arcadock.db");
        let original = b"broken database content".repeat(256);
        fs::write(&path, &original).unwrap();

        let error = Db::open(&path)
            .err()
            .expect("expected a damaged database error");
        assert!(
            matches!(
                &error,
                DbError::Open { path: reported, source }
                    if reported == &path
                        && source.downcast_ref::<rusqlite::Error>().is_some_and(|error|
                            error.sqlite_error_code() == Some(ErrorCode::NotADatabase))
            ),
            "{error}"
        );
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn unsupported_version_is_reported_without_rewriting_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("arcadock.db");
        let connection = Connection::open(&path).unwrap();
        connection.pragma_update(None, "user_version", 4).unwrap();
        drop(connection);
        let original = fs::read(&path).unwrap();

        let error = Db::open(&path)
            .err()
            .expect("expected an unsupported version error");
        assert!(error.to_string().contains("unsupported schema version 4"));
        assert_eq!(fs::read(path).unwrap(), original);
    }
}
