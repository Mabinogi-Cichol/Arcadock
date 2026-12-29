use super::*;

#[test]
fn archive_formats_and_direct_single_file_records() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let formats = [
        "zip", "7z", "rar", "tar", "tgz", "txz", "tzst", "tbz2", "tar.gz", "tar.xz", "tar.zst",
        "tar.bz2",
    ];
    for format in formats {
        let name = format!("Game.{}", format.to_ascii_uppercase());
        assert_eq!(archive_name(&name).unwrap().format(), format);
        write_fixture(root, &name, b"123");
    }
    for name in ["Game.gz", "Game.zip.notes", "Game.r1", "Game.z123"] {
        assert!(archive_name(name).is_none());
        write_fixture(root, name, b"x");
    }
    let lib = library("pc", &[root]);
    let result = preview(root, &lib.scan);
    assert_eq!(result.total_games, formats.len());
    for item in result.items {
        assert_eq!(item.source_kind, SourceKind::Archive);
        assert_eq!(item.folder_name, "Game");
        assert_eq!(item.matched_by, "archive_file");
        assert!(item.category_path.is_empty());
        assert_eq!(item.root_path, root.join(item.relative_path));
    }
    let (_, games, errors) = scan_single_library(&lib, &root.join("data"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(games.len(), formats.len());
    for game in games {
        assert_eq!(game.id, compute_item_id("pc", &game.root_path));
        assert_eq!(game.source_kind, SourceKind::Archive);
        assert_eq!(game.folder_name, "Game");
        assert_eq!((game.size_bytes, game.file_count), (3, 1));
        assert!(game.components.is_empty());
    }
}

#[test]
fn archive_volume_families_keep_separate_identity_and_sort_naturally() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let groups: &[(&str, &str, &[&str])] = &[
        (
            "Game",
            "rar",
            &["Game.part1.rar", "game.PART02.RAR", "Game.part10.rar"],
        ),
        ("Game", "7z", &["Game.7Z.002", "game.7z.010"]),
        ("Game", "zip", &["Game.zip.001", "Game.ZIP.002"]),
        ("Game", "rar", &["Game.rar", "Game.r00", "Game.R01"]),
        ("Game", "zip", &["Game.zip", "Game.z01", "Game.Z02"]),
        ("Orphan", "rar", &["Orphan.r00", "Orphan.r01"]),
        ("Orphan", "zip", &["Orphan.z01", "Orphan.z02"]),
        ("Incomplete", "rar", &["Incomplete.part3.rar"]),
    ];
    for (_, format, files) in groups {
        for (index, name) in files.iter().enumerate().rev() {
            assert_eq!(archive_name(name).unwrap().format(), *format, "{name}");
            write_fixture(root, name, &vec![0; index + 1]);
        }
    }
    write_fixture(root, "Game.7z", b"x");
    let lib = library("pc", &[root]);
    let result = preview(root, &lib.scan);
    let (_, games, errors) = scan_single_library(&lib, &root.join("data"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(result.total_games, groups.len() + 1);
    assert_eq!(games.len(), result.total_games);
    for (stem, _, files) in groups {
        let first = root.join(files[0]);
        let item = result
            .items
            .iter()
            .find(|item| item.root_path == first)
            .unwrap();
        assert_eq!(item.folder_name, *stem);
        assert_eq!(item.matched_by, "archive_volume");
        assert_eq!(item.relative_path, files[0]);
        let game = games.iter().find(|game| game.root_path == first).unwrap();
        assert_eq!(game.id, compute_item_id("pc", &first));
        assert_eq!(game.source_kind, SourceKind::Archive);
        assert_eq!(game.file_count, files.len() as u64);
        assert_eq!(game.size_bytes, (1..=game.file_count).sum::<u64>());
        assert_eq!(game.components.len(), files.len());
        for (index, (component, name)) in game.components.iter().zip(*files).enumerate() {
            assert_eq!(component.name, *name);
            assert_eq!(component.kind.as_deref(), Some("volume"));
            assert_eq!(component.root_path, root.join(name));
            assert_eq!(
                (component.size_bytes, component.file_count),
                (index as u64 + 1, 1)
            );
        }
    }
    let single = games
        .iter()
        .find(|game| game.root_path == root.join("Game.7z"))
        .unwrap();
    assert!(single.components.is_empty());
}

#[test]
fn wrapped_archive_records_preserve_directory_identity_and_inspect_scan() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for path in [
        "Direct.Tar.Gz",
        "Collection/Display Name/release.rar",
        "Collection/Display Name/.arcadock-game",
        "Collection/Display Name/readme.txt",
        "Collection/Display Name/cover.PNG",
        "Collection/Display Name/thumbs.db",
        "Collection/Display Name/.secret.exe",
        "Wrapped Split/set.7z.010",
        "Wrapped Split/set.7z.002",
        "Standard/archive/data.pak",
    ] {
        write_fixture(root, path, b"abc");
    }
    let mut lib = library("pc", &[root]);
    lib.scan = ScanConfig {
        force_game_paths: vec!["Collection/Display Name".into()],
        use_standard_package_layout: true,
        ..Default::default()
    };
    let result = preview(root, &lib.scan);
    let (_, games, errors) = scan_single_library(&lib, &root.join("data"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(games.len(), 4);
    for (relative, folder, matched_by, kind, files) in [
        (
            "Collection/Display Name",
            "Display Name",
            "wrapped_archive",
            "archive",
            &["release.rar"][..],
        ),
        (
            "Wrapped Split",
            "Wrapped Split",
            "wrapped_archive_volume",
            "volume",
            &["set.7z.002", "set.7z.010"][..],
        ),
    ] {
        let outer = root.join(relative);
        let item = result
            .items
            .iter()
            .find(|item| item.root_path == outer)
            .unwrap();
        assert_eq!(item.relative_path, relative);
        assert_eq!(item.folder_name, folder);
        assert_eq!(item.matched_by, matched_by);
        assert_eq!(item.source_kind, SourceKind::Archive);
        let game = games.iter().find(|game| game.root_path == outer).unwrap();
        assert_eq!(game.id, compute_item_id("pc", &outer));
        assert_eq!(game.folder_name, folder);
        assert_eq!(game.category_path, item.category_path);
        assert_eq!(game.source_kind, SourceKind::Archive);
        assert_eq!(game.file_count, files.len() as u64);
        assert_eq!(game.size_bytes, 3 * game.file_count);
        assert_eq!(game.components.len(), files.len());
        for (component, name) in game.components.iter().zip(files) {
            assert_eq!(component.name, *name);
            assert_eq!(component.kind.as_deref(), Some(kind));
            assert_eq!(component.root_path, outer.join(name));
            assert_eq!((component.size_bytes, component.file_count), (3, 1));
        }
    }
    for limit in [0, usize::MAX] {
        let report = inspect_scan(&lib, limit);
        assert_eq!(report["total"], 4);
        assert_eq!(report["scan_errors"], serde_json::json!([]));
        assert_eq!(
            report["component_counts"],
            serde_json::json!({"archive": 1})
        );
        if limit > 0 {
            let items = report["items"].as_array().unwrap();
            for (name, count) in [("Direct", 1), ("Display Name", 1), ("Wrapped Split", 2)] {
                let item = items
                    .iter()
                    .find(|item| item["folder_name"] == name)
                    .unwrap();
                assert_eq!(item["file_count"], count);
            }
        }
    }
}

#[test]
fn archive_discovery_respects_scan_modes_exclusions_and_directory_payloads() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for path in [
        "Root.zip",
        "Genre/Child/game.exe",
        "Genre/First.zip",
        "Genre/Excluded.rar",
        "Genre/tools.zip",
        "Only Archives/Same.zip",
        "Only Archives/Same.7z",
        "Forced/one.tgz",
        "Forced Game/Child/start.exe",
        "Forced Game/one.zip",
        "Mixed/release.rar",
        "Mixed/manual.pdf",
        "Mixed Exe/release.rar",
        "Mixed Exe/game.exe",
        "Engine/Game_Data/engine.bin",
        "Engine/release.7z",
        "Ignored/.arcadock-ignore",
        "Ignored/game.zip",
        "Legacy/package.zip",
    ] {
        write_fixture(root, path, b"x");
    }
    let mut config = ScanConfig {
        exclude_patterns: vec!["TOOLS.ZIP".into(), "genre\\excluded.rar".into()],
        force_category_paths: vec!["Forced".into()],
        force_game_paths: vec!["Forced Game".into()],
        ..Default::default()
    };
    let items = |config: &ScanConfig| {
        preview(root, config)
            .items
            .into_iter()
            .map(|item| (item.relative_path.clone(), item))
            .collect::<BTreeMap<_, _>>()
    };
    let auto = items(&config);
    assert_eq!(auto.len(), 11);
    for (path, category) in [
        ("Root.zip", None),
        ("Genre/First.zip", Some("Genre")),
        ("Only Archives/Same.zip", Some("Only Archives")),
        ("Only Archives/Same.7z", Some("Only Archives")),
        ("Forced/one.tgz", Some("Forced")),
    ] {
        assert_eq!(auto[path].source_kind, SourceKind::Archive);
        assert_eq!(
            auto[path].category_path,
            category.into_iter().collect::<Vec<_>>()
        );
    }
    for name in ["Mixed", "Mixed Exe", "Engine", "Forced Game", "Genre/Child"] {
        assert_eq!(auto[name].source_kind, SourceKind::Directory);
    }
    assert_eq!(auto["Legacy"].matched_by, "wrapped_archive");
    assert!(!auto.contains_key("Genre/tools.zip"));
    assert!(!auto.contains_key("Genre/Excluded.rar"));
    assert!(!auto.contains_key("Ignored/game.zip"));

    config.mode = ScanMode::Flat;
    let flat = items(&config);
    assert_eq!(flat.len(), 9);
    assert_eq!(flat["Root.zip"].source_kind, SourceKind::Archive);
    assert_eq!(flat["Genre"].source_kind, SourceKind::Directory);
    assert_eq!(flat["Legacy"].source_kind, SourceKind::Directory);

    config.mode = ScanMode::FixedDepth;
    config.depth = Some(1);
    assert_eq!(
        items(&config),
        flat.into_iter()
            .map(|(path, mut item)| {
                if item.source_kind == SourceKind::Directory {
                    item.matched_by = "fixed_depth:1".into();
                }
                (path, item)
            })
            .collect::<BTreeMap<_, _>>()
    );
    config.depth = Some(2);
    let fixed = items(&config);
    assert!(!fixed.contains_key("Root.zip"));
    assert!(!fixed.contains_key("Genre"));
    assert!(!fixed.contains_key("Ignored/game.zip"));
    assert!(!fixed.contains_key("Genre/tools.zip"));
    assert_eq!(fixed["Genre/Child"].source_kind, SourceKind::Directory);
    assert_eq!(fixed["Genre/First.zip"].source_kind, SourceKind::Archive);
    assert_eq!(fixed["Legacy/package.zip"].source_kind, SourceKind::Archive);

    config.mode = ScanMode::Auto;
    config.include_archives = false;
    let legacy = items(&config);
    assert!(legacy
        .values()
        .all(|item| item.source_kind == SourceKind::Directory));
    assert_eq!(legacy["Legacy"].matched_by, "file_ext:zip");
    assert_eq!(legacy["Genre"].matched_by, "file_ext:rar");
    assert!(!legacy.contains_key("Genre/Child"));
}
