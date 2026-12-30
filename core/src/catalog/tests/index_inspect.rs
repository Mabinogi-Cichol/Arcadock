use super::*;

#[test]
fn scan_inspection_counts_components_and_suspects_past_the_display_limit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_fixture(root, "Vendor/011603/base/game.exe", b"game");
    write_fixture(root, "Vendor/Patch Game/archive/files.zip", b"archive");
    write_fixture(root, "Vendor/Extras/manual/guide.pdf", b"guide");
    let library = library("gal", &[root]);
    let config = LibraryConfig {
        scan: ScanConfig {
            mode: ScanMode::Auto,
            use_standard_package_layout: true,
            force_category_paths: vec!["Vendor".into()],
            ..Default::default()
        },
        ..library
    };
    let report = inspect_scan(&config, 1);
    assert_eq!(report["total"], 3);
    assert_eq!(report["truncated"], true);
    assert_eq!(
        report["component_counts"],
        serde_json::json!({"base": 1, "archive": 1, "manual": 1})
    );
    assert_eq!(report["suspect_counts"]["numeric"], 1);
    assert_eq!(report["suspect_counts"]["package_name"], 1);
    assert_eq!(report["items"][0]["folder_name"], "011603");
    assert_eq!(
        report["items"][0]["category_path"],
        serde_json::json!(["Vendor"])
    );
    assert_eq!(report["items"][0]["file_count"], 1);
    assert_eq!(report["items"][0]["components"][0]["kind"], "base");
    assert_eq!(report["scan_errors"], serde_json::json!([]));
}

#[test]
fn screenshots_are_rebuilt_from_disk_and_fingerprinted() {
    let temp = tempfile::tempdir().unwrap();
    let repo = mkdir(temp.path(), "repo");
    let root = mkdir(&repo, "Game");
    let data = temp.path().join("data");
    let dir = mkdir(&meta_dir(&data, "pc", &root), "assets/screenshots");
    for filename in [
        "10.webp",
        "02.JPG",
        "100.png",
        "01.gif",
        "11.avif",
        "12.jpeg",
        "07.ico",
        "extra.png",
        "1.0.png",
        "00.png",
    ] {
        fs::write(dir.join(filename), b"image").unwrap();
    }
    mkdir(&dir, "03.png");
    let initial = scan(&[library("pc", &[&repo])], &data);
    let game = &initial.games[0];
    let ids: Vec<_> = game
        .screenshots
        .iter()
        .map(|asset| asset.id.as_str())
        .collect();
    assert_eq!(ids, ["01", "02", "10", "11", "12", "100"]);
    assert!(game.assets.is_empty());

    let mut restored = from_storage(&[], vec![game.to_stored("")], Vec::new(), &data);
    assert_eq!(restored.games[0].screenshots, game.screenshots);
    assert_eq!(restored.games[0].asset_digest, game.asset_digest);
    let before = restored.etag.clone();
    fs::write(dir.join("10.webp"), b"longer image").unwrap();
    let mut game = restored.games[0].clone();
    read_game_meta(&mut game, &data, &mut Vec::new());
    restored.reload_game_meta(game, Vec::new());
    assert_ne!(restored.etag, before);
}

#[test]
fn platform_metadata_overrides_library_default_and_invalid_values_keep_scanning() {
    let temp = tempfile::tempdir().unwrap();
    let repo = mkdir(temp.path(), "repo");
    let root = mkdir(&repo, "Game");
    mkdir(&repo, "Other Game");
    let data = temp.path().join("data");
    let metadata = meta_dir(&data, "roms", &root).join("meta.json");
    let mut config = library("roms", &[&repo]);
    config.content_type = crate::config::LibraryContentType::Rom;
    config.platform = Some("switch".into());
    let libraries = [config];
    let id = compute_item_id("roms", &root);

    fs::write(&metadata, br#"{"schema_version":1,"title":"Game"}"#).unwrap();
    let mut catalog = scan(&libraries, &data);
    let initial_etag = catalog.etag.clone();
    assert_eq!(
        catalog.get_game(&id).unwrap().platform.as_deref(),
        Some("switch")
    );

    fs::write(
        &metadata,
        br#"{"schema_version":1,"title":"Game","platform":" Switch "}"#,
    )
    .unwrap();
    let mut game = catalog.get_game(&id).unwrap().clone();
    let mut errors = Vec::new();
    read_game_meta(&mut game, &data, &mut errors);
    assert_eq!(game.platform_override.as_deref(), Some("switch"));
    catalog.reload_game_meta(game, errors);
    assert_ne!(catalog.etag, initial_etag);
    assert_eq!(catalog.etag, scan(&libraries, &data).etag);

    fs::write(
        &metadata,
        br#"{"schema_version":1,"title":"Game","platform":" GBA "}"#,
    )
    .unwrap();
    let overridden = scan(&libraries, &data);
    let game = overridden.get_game(&id).unwrap();
    assert_eq!(game.inferred_platform.as_deref(), Some("switch"));
    assert_eq!(game.platform_override.as_deref(), Some("gba"));
    assert_eq!(game.platform.as_deref(), Some("gba"));
    let restored = from_storage(&[], vec![game.to_stored("")], Vec::new(), &data);
    assert_eq!(restored.get_game(&id).unwrap().platform, game.platform);

    fs::write(
        &metadata,
        br#"{"schema_version":1,"title":"Game","platform":"invalid"}"#,
    )
    .unwrap();
    let invalid = scan(&libraries, &data);
    let game = invalid.get_game(&id).unwrap();
    assert_eq!(game.title, "Game");
    assert_eq!(game.platform_override, None);
    assert_eq!(game.platform.as_deref(), Some("switch"));
    assert_eq!(invalid.games.len(), 2);
    assert_eq!(invalid.scan_errors.len(), 1);
    assert_eq!(invalid.scan_errors[0].item_id.as_deref(), Some(id.as_str()));
    assert!(invalid.scan_errors[0].reason.contains("invalid platform"));
}

#[test]
fn library_snapshot_computes_total_size_and_preview_cover_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let root = mkdir(tmp.path(), "repo");
    for (name, size, files) in [
        ("G1", 10, &["cover_p.png", "hero.png", "cover_wide.jpg"][..]),
        ("G2", 20, &["cover_p.png", "hero.webp"][..]),
        ("G3", 30, &["cover_p.jpg"][..]),
        ("G4", 40, &["cover_wide.png"][..]),
        ("G5", 50, &["cover_p.png"][..]),
        ("G6", 60, &[]),
    ] {
        let game = mkdir(&root, name);
        fs::write(game.join("data.bin"), vec![0u8; size]).unwrap();
        if !files.is_empty() {
            let assets = mkdir(&meta_dir(&data, "pc", &game), "assets");
            for file in files {
                fs::write(assets.join(file), b"img").unwrap();
            }
        }
    }
    let mut catalog = scan(&[library("pc", &[&root])], &data);
    let lib = &catalog.libraries[0];
    assert_eq!(lib.total_size_bytes, 210);
    assert_eq!(lib.cover_path, None);
    let expected_covers: Vec<_> = [
        ("G1", AssetSlot::CoverWide),
        ("G2", AssetSlot::Hero),
        ("G3", AssetSlot::CoverP),
        ("G4", AssetSlot::CoverWide),
    ]
    .into_iter()
    .map(|(name, slot)| (compute_item_id("pc", &root.join(name)), slot))
    .collect();
    assert_eq!(lib.preview_covers, expected_covers);

    // Reloading game meta updates preview_covers dynamically.
    let g1_id = compute_item_id("pc", &root.join("G1"));
    fs::remove_file(data.join("meta").join(&g1_id).join("assets/cover_wide.jpg")).unwrap();
    let mut g1 = catalog.get_game(&g1_id).unwrap().clone();
    let mut errs = Vec::new();
    read_game_meta(&mut g1, &data, &mut errs);
    catalog.reload_game_meta(g1, errs);
    assert_eq!(
        catalog.libraries[0].preview_covers[0],
        (g1_id, AssetSlot::Hero)
    );
}

#[test]
fn incremental_etag_matches_full_with_duplicate_errors_and_directory_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = mkdir(temp.path(), "repo");
    mkdir(&root, "Game");
    let mut catalog = scan(&[library("pc", &[&root])], &temp.path().join("data"));
    let original = catalog.etag.clone();
    let mut game = catalog.games[0].clone();
    let error = scan_error("pc", Some(&game.id), &game.root_path, "test error");

    catalog.reload_game_meta(game.clone(), vec![error.clone(), error]);
    let with_errors = catalog.etag.clone();
    assert_ne!(with_errors, original);
    catalog.recompute_etag();
    assert_eq!(catalog.etag, with_errors);
    catalog.reload_game_meta(game.clone(), Vec::new());
    assert_eq!(catalog.etag, original);

    game.root_path = root.join("Moved");
    catalog.reload_game_meta(game, Vec::new());
    let moved = catalog.etag.clone();
    assert_ne!(moved, original);
    catalog.recompute_etag();
    assert_eq!(catalog.etag, moved);
}

#[test]
fn reload_game_meta_timing_at_catalog_scale() {
    const SAMPLES: u32 = 30;
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let root = mkdir(temp.path(), "repo");
    mkdir(&root, "G0000");
    let sample = scan(&[library("pc", &[&root])], &data);
    let base = &sample.games[0];

    for count in [100, 1000] {
        let mut catalog = sample.clone();
        catalog.games = (0..count)
            .map(|index| {
                let mut game = base.clone();
                game.id = format!("game-{index:04}");
                game.folder_name = format!("G{index:04}");
                game.root_path = root.join(&game.folder_name);
                game.title.clone_from(&game.folder_name);
                game.sort_title.clone_from(&game.title);
                game
            })
            .collect();
        catalog.games_by_id = catalog
            .games
            .iter()
            .enumerate()
            .map(|(index, game)| (game.id.clone(), index))
            .collect();
        catalog.libraries[0].game_count = count;
        catalog.recompute_etag();

        let mut reload = Duration::ZERO;
        let mut full = Duration::ZERO;
        let mut full_catalog = catalog.clone();
        for n in 0..SAMPLES {
            let mut game = catalog.games[count / 2].clone();
            game.summary = Some(format!("Updated summary {n}"));
            let previous = catalog.etag.clone();
            let next = game.clone();
            let start = Instant::now();
            catalog.reload_game_meta(game, Vec::new());
            reload += start.elapsed();
            assert_ne!(catalog.etag, previous);
            assert_eq!(catalog.get_game(&next.id), Some(&next));

            full_catalog.games[count / 2] = next;
            let start = Instant::now();
            full_catalog.recompute_etag();
            full += start.elapsed();
            assert_eq!(catalog.etag, full_catalog.etag);
        }
        let current = catalog.etag.clone();
        catalog.reload_game_meta(catalog.games[count / 2].clone(), Vec::new());
        assert_eq!(catalog.etag, current);

        eprintln!(
            "{count} games ({SAMPLES} samples): reload_game_meta {:?}, full ETag {:?}, {:.1}x",
            reload / SAMPLES,
            full / SAMPLES,
            full.as_secs_f64() / reload.as_secs_f64()
        );
    }
}

#[test]
fn library_cover_read_and_single_library_replace_update_etag() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pc = mkdir(tmp.path(), "pc");
    let indie = mkdir(tmp.path(), "indie");
    mkdir(&pc, "Alpha");
    mkdir(&indie, "Beta");

    let mut catalog = scan(&[library("pc", &[&pc]), library("indie", &[&indie])], &data);
    let initial_etag = catalog.etag.clone();

    let lib_cover_dir = mkdir(&data.join("libraries"), "pc");
    let cover_path = lib_cover_dir.join("cover.png");
    fs::write(&cover_path, b"\x89PNG\r\n\x1a\ncover-v1").unwrap();
    let (found, digest_v1) = read_library_cover(&data, "pc");
    assert_eq!(found.as_deref(), Some(cover_path.as_path()));
    let snap = catalog
        .reload_library_cover("pc", found, digest_v1)
        .unwrap();
    assert_eq!(snap.cover_path.as_deref(), Some(cover_path.as_path()));
    assert_eq!(snap.cover_digest, digest_v1);
    let etag_v1 = catalog.etag.clone();
    assert_ne!(etag_v1, initial_etag);

    fs::write(&cover_path, b"\x89PNG\r\n\x1a\ncover-v2").unwrap();
    let (found2, digest_v2) = read_library_cover(&data, "pc");
    assert_ne!(digest_v1, digest_v2);
    let snap = catalog
        .reload_library_cover("pc", found2, digest_v2)
        .unwrap();
    assert_eq!(snap.cover_digest, digest_v2);
    assert_ne!(catalog.etag, etag_v1);

    // Single library scan + replace leaves the other library intact.
    let added = mkdir(&pc, "Gamma");
    fs::write(added.join("bin"), [1u8; 42]).unwrap();
    let (pc_snap, pc_games, pc_errors) = scan_single_library(&library("pc", &[&pc]), &data);
    assert_eq!(pc_snap.game_count, 2);
    assert_eq!(pc_snap.total_size_bytes, 42);
    catalog.replace_library(
        "pc",
        pc_snap,
        pc_games,
        pc_errors,
        "2026-12-20T00:00:00Z".into(),
        12,
    );
    assert_eq!(catalog.games.len(), 3);
    assert_eq!(catalog.libraries[0].game_count, 2);
    assert_eq!(catalog.libraries[1].game_count, 1);
    assert_eq!(catalog.duration_ms, 12);
    assert_eq!(catalog.scanned_at, "2026-12-20T00:00:00Z");
    for (i, game) in catalog.games.iter().enumerate() {
        assert_eq!(catalog.games_by_id[&game.id], i);
    }
}

#[test]
fn scan_single_library_with_progress_reports_discovery_and_measurement() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("lib");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    for name in ["Alpha", "Beta"] {
        let game = mkdir(&root, name);
        fs::write(game.join("run.exe"), [1u8; 8]).unwrap();
    }
    let mut updates = Vec::new();
    let (snap, _, _) =
        scan_single_library_with_progress(&library("pc", &[&root]), &data, |progress| {
            updates.push(progress);
        });
    assert_eq!(snap.game_count, 2);
    assert_eq!(updates[0], ScanProgress::default());
    let scanning = updates
        .iter()
        .position(|progress| progress.phase == ScanPhase::Scanning)
        .unwrap();
    assert_eq!(updates[scanning - 1].scanned_dirs, 3);
    assert_eq!(updates[scanning - 1].discovered_games, 2);
    assert_eq!(
        serde_json::to_value(updates[0].phase).unwrap(),
        "discovering"
    );
    assert_eq!(
        serde_json::to_value(updates[scanning].phase).unwrap(),
        "scanning"
    );
    assert_eq!(
        updates[scanning],
        ScanProgress {
            phase: ScanPhase::Scanning,
            scanned_dirs: 3,
            discovered_games: 2,
            total: 2,
            ..ScanProgress::default()
        }
    );
    assert!(updates[scanning..]
        .windows(2)
        .all(|pair| pair[0].processed < pair[1].processed));
    let finished = updates.last().unwrap();
    assert_eq!(finished.processed, finished.total);
    assert_eq!(finished.total, 2);
    assert!(finished.current_item.is_some());
}

#[test]
fn flat_rom_scan_reports_progress_while_emitting_games() {
    use crate::catalog::discovery::discover_games_with_options;
    use std::sync::atomic::AtomicBool;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    for name in ["Alpha.zip", "Beta.zip", "Gamma.zip"] {
        fs::write(root.join(name), b"rom").unwrap();
    }
    let mut updates = Vec::new();
    let mut emitted = 0;
    let result = discover_games_with_options(
        &[root],
        &ScanConfig {
            mode: ScanMode::Flat,
            include_archives: true,
            ..ScanConfig::default()
        },
        ("roms", LibraryContentType::Rom, Some("3ds")),
        &AtomicBool::new(false),
        |progress| updates.push(progress),
        |_| {
            emitted += 1;
            if emitted == 1 {
                std::thread::sleep(Duration::from_millis(120));
            }
        },
    )
    .unwrap();
    assert!(result.errors.is_empty());
    assert_eq!(updates[0], ScanProgress::default());
    let after_listing = updates
        .iter()
        .position(|update| update.scanned_dirs == 1)
        .unwrap();
    assert_eq!(updates[after_listing].discovered_games, 0);
    assert!(updates[after_listing + 1..].iter().any(|update| {
        update.scanned_dirs == 1
            && (1..3).contains(&update.discovered_games)
            && update.current_item.is_some()
    }));
    let finished = updates.last().unwrap();
    assert_eq!((finished.scanned_dirs, finished.discovered_games), (1, 3));
}

#[test]
fn unchanged_root_reuses_measurement_and_reloads_game_metadata() {
    use crate::catalog::discovery::discover_games;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicBool;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let game = mkdir(&root, "Game");
    let payload = mkdir(&game, "payload").join("game.exe");
    fs::write(&payload, b"old").unwrap();
    let data = temp.path().join("data");
    let library = library("pc", &[&root]);
    // Read the directory before capturing its timestamp in the parent's listing.
    // On Windows, listing the child can refresh the parent's cached entry.
    fs::read_dir(&game)
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    let enumerated_mtime = || {
        fs::read_dir(&root)
            .unwrap()
            .find_map(|entry| {
                let entry = entry.unwrap();
                (entry.path() == game).then(|| entry.metadata().unwrap().modified().unwrap())
            })
            .unwrap()
    };
    let mtime = enumerated_mtime();
    let mut discovered = Vec::new();
    discover_games(
        &library.paths,
        &library.scan,
        &library.id,
        library.content_type,
        None,
        |game| {
            discovered.push(game);
        },
    );
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].root_mtime, Some(mtime));
    let (_, games, errors) = scan_single_library(&library, &data);
    assert!(errors.is_empty());
    let first = &games[0];
    assert_eq!(first.root_mtime, Some(mtime));
    let mut previous = HashMap::from([(
        first.id.clone(),
        ReusableMeasurement::from_game(first).unwrap(),
    )]);
    fs::write(&payload, b"larger payload").unwrap();
    assert_eq!(Some(enumerated_mtime()), first.root_mtime);
    let meta = meta_dir(&data, &library.id, &game);
    fs::write(
        meta.join("meta.json"),
        r#"{"schema_version":1,"title":"Updated title"}"#,
    )
    .unwrap();

    let scan = |previous: &HashMap<String, ReusableMeasurement>| {
        scan_single_library_with_options(&library, &data, &AtomicBool::new(false), previous, |_| {})
            .unwrap()
            .1
            .remove(0)
    };
    let reused = scan(&previous);
    assert_eq!(reused.size_bytes, first.size_bytes);
    assert_eq!(reused.components, first.components);
    assert_eq!(reused.title, "Updated title");
    let mut outdated = first.clone();
    outdated.root_mtime = outdated
        .root_mtime
        .map(|mtime| mtime - Duration::from_secs(1));
    previous.insert(
        first.id.clone(),
        ReusableMeasurement::from_game(&outdated).unwrap(),
    );
    assert_eq!(scan(&previous).size_bytes, 14);
    assert_eq!(scan(&HashMap::new()).size_bytes, 14);
}
