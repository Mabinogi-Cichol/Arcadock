use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use crate::config::{generate_library_slug, normalize_language, SystemSettings};

use super::{decode_json, encode_json, query_all, DbError, SYSTEM_SETTINGS};

pub(super) const SCHEMA_VERSION: i32 = 3;
pub(super) const GAMES_PLATFORM_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_games_platform ON games(platform)";

pub(super) const SCHEMA: &str = r"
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

pub(super) fn migrate_v2(connection: &Connection) -> Result<(), DbError> {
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

pub(super) fn migrate_v3(connection: &Connection) -> Result<(), DbError> {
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

pub(super) fn initialize_system_settings(connection: &Connection) -> rusqlite::Result<()> {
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
