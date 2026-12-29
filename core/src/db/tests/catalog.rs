use std::path::PathBuf;

use rusqlite::ErrorCode;

use crate::catalog::{LaunchConfig, ScanError, SourceKind, SteamConfig};
use crate::config::LibraryContentType;

use super::super::{Db, DbError};
use super::{game, library, open_db, scan_error, stats, CREATED, UPDATED};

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
