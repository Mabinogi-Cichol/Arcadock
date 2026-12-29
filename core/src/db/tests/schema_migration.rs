use std::fs;

use rusqlite::{params, Connection, ErrorCode};
use serde_json::json;

use crate::auth::LibraryAccess;
use crate::config::{LibraryContentType, SystemSettings};

use super::super::{encode_json, query_all, schema::SCHEMA, Db, DbError, SYSTEM_SETTINGS};
use super::{game, library, open_db, stats, CREATED, UPDATED};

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
