use rusqlite::types::Type;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::de::DeserializeOwned;

use crate::plugin::settings::{NetworkSettings, PluginSettingsEntry};

use super::{
    decode_json, encode_json, query_all, Db, DbError, StoredJob, StoredJobItem,
    StoredNetworkSettings, StoredPluginSettings,
};

pub const JOB_HISTORY_LIMIT: u32 = 100;

impl Db {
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
