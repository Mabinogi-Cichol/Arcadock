use std::path::PathBuf;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::catalog::{GameMetadataFields, ScanError, SourceKind, SteamMetadata};
use crate::config::{LibraryConfig, LibraryContentType};

use super::{
    decode_json, encode_json, invalid_text_value, query_all, Db, DbError, LibraryScanStats,
    StoredGame, StoredGameMetadata, StoredLibrary, LIBRARIES_SEEDED,
};

impl Db {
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
