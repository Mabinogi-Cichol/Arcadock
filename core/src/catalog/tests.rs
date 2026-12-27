use super::index::sort_games;
use super::scanner::scan_error;
use super::*;
use crate::config::{LibraryConfig, LibraryContentType, ScanConfig, ScanMode};
use crate::db::StoredLibrary;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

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

fn library(id: &str, paths: &[&Path]) -> LibraryConfig {
    LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: id.into(),
        name: format!("库 {id}"),
        paths: paths.iter().map(|path| path.to_path_buf()).collect(),
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..ScanConfig::default()
        },
        scraper: crate::config::ScraperConfig::default(),
    }
}

fn mkdir(parent: &Path, name: &str) -> PathBuf {
    let path = parent.join(name);
    fs::create_dir_all(&path).unwrap();
    path
}

fn meta_dir(data: &Path, library_id: &str, game: &Path) -> PathBuf {
    mkdir(&data.join("meta"), &compute_item_id(library_id, game))
}

fn write_fixture(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn preview(root: &Path, config: &ScanConfig) -> ScanPreviewResult {
    let result = preview_library_scan(
        &[root.to_path_buf()],
        config,
        LibraryContentType::Pc,
        None,
        usize::MAX,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    result
}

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

#[test]
fn adaptive_flat_and_fixed_depth() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_fixture(root, "Game/start.exe", b"x");
    for (mode, reason) in [(ScanMode::Flat, "flat"), (ScanMode::Auto, "file_ext:exe")] {
        let result = preview(
            root,
            &ScanConfig {
                mode,
                ..ScanConfig::default()
            },
        );
        assert_eq!(
            result.items,
            [ScanPreviewItem {
                source_kind: SourceKind::Directory,
                platform: Some("pc".into()),
                root_path: root.join("Game"),
                relative_path: "Game".into(),
                folder_name: "Game".into(),
                category_path: vec![],
                matched_by: reason.into(),
            }]
        );
    }

    write_fixture(root, "Genre/Game2/nested/start.exe", b"x");
    write_fixture(root, "HiddenGroup/Game3/start.exe", b"x");
    write_fixture(root, "HiddenGroup/.arcadock-ignore", b"");
    let config = ScanConfig {
        mode: ScanMode::FixedDepth,
        depth: Some(2),
        ..ScanConfig::default()
    };
    let result = preview(root, &config);
    assert_eq!(result.ignored_count, 1);
    assert_eq!(
        result.items,
        [ScanPreviewItem {
            source_kind: SourceKind::Directory,
            platform: Some("pc".into()),
            root_path: root.join("Genre/Game2"),
            relative_path: "Genre/Game2".into(),
            folder_name: "Game2".into(),
            category_path: vec!["Genre".into()],
            matched_by: "fixed_depth:2".into(),
        }]
    );
}

#[test]
fn adaptive_auto_mixed_layout_and_exclusions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for path in [
        "Standalone/game.exe",
        "PC/RPG/Title/image.iso",
        "PC/Other/release.rar",
        "PC/@eaDir/Discard/game.exe",
        "#Recycle/Discard/game.exe",
        "PC/SkipMe/Discard/game.exe",
        "Cache1/Discard/game.exe",
        "Cache12/game.exe",
        ".hidden/Discard/game.exe",
    ] {
        write_fixture(root, path, b"x");
    }
    let config = ScanConfig {
        exclude_patterns: vec!["pC/sk*me".into(), "CaChe?".into()],
        ..ScanConfig::default()
    };
    let result = preview(root, &config);
    assert_eq!(result.ignored_count, 5);
    assert_eq!(
        result
            .items
            .iter()
            .map(|item| item.relative_path.as_str())
            .collect::<Vec<_>>(),
        ["Cache12", "PC/Other", "PC/RPG/Title", "Standalone"]
    );
    assert_eq!(result.items[2].category_path, ["PC", "RPG"]);
}

#[test]
fn adaptive_auto_objective_signatures_and_payloads() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for path in [
        "Unity/Example_Data",
        "Unreal/Engine",
        "Unreal/Binaries",
        "PS3/PS3_GAME",
        "RpgMaker/www",
        "TwoDirs/bin",
        "TwoDirs/content",
        "ArchiveRuntime/x64",
        "ArchiveRuntime/Archive",
        "PCGroup/ActualGame",
    ] {
        mkdir(root, path);
    }
    for path in [
        "Exe/game.EXE",
        "Iso/image.iso",
        "Rom/game.nsp",
        "Rar/release.rar",
        "PCGroup/readme.txt",
        "PCGroup/cover.jpg",
        "PCGroup/ActualGame/data.bin",
        "DocsOnly/notes.txt",
        "DocsOnly/icon.jpg",
        "HiddenPayload/.secret.exe",
    ] {
        write_fixture(root, path, b"x");
    }
    let result = preview(root, &ScanConfig::default());
    let actual = result
        .items
        .iter()
        .map(|item| (item.relative_path.as_str(), item.matched_by.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        actual,
        BTreeMap::from([
            ("ArchiveRuntime", "engine_dir:x64"),
            ("Exe", "file_ext:exe"),
            ("Iso", "file_ext:iso"),
            ("PCGroup/ActualGame", "leaf_dir"),
            ("PS3", "engine_dir:ps3_game"),
            ("Rar", "wrapped_archive"),
            ("Rom", "file_ext:nsp"),
            ("RpgMaker", "engine_dir:www"),
            ("TwoDirs", "engine_dir:bin"),
            ("Unity", "engine_dir:example_data"),
            ("Unreal", "engine_dir:engine"),
        ])
    );
    assert_eq!(result.ignored_count, 2);
}

#[test]
fn adaptive_auto_preserves_categories_with_weak_game_signatures() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    mkdir(root, "WebTools/www");
    mkdir(root, "WrappedWebGame/www");
    mkdir(root, "WrappedWebGame/save");
    for path in [
        "ZipTools/tools.zip",
        "ZipTools/Actual Game/game.exe",
        "SevenZipTools/tools.7z",
        "SevenZipTools/Actual Game/game.exe",
        "WebTools/Actual Game/game.exe",
        "RPG/RPG Adventure/game.exe",
        "ZipGame/game.zip",
        "SevenZipGame/game.7z",
        "WrappedWebGame/game.exe",
    ] {
        write_fixture(root, path, b"x");
    }
    let result = preview(root, &ScanConfig::default());
    let actual = result
        .items
        .iter()
        .map(|item| {
            (
                item.relative_path.as_str(),
                item.category_path.as_slice(),
                item.matched_by.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [
            ("RPG/RPG Adventure", &["RPG".into()][..], "file_ext:exe"),
            ("SevenZipGame", &[], "wrapped_archive"),
            (
                "SevenZipTools/Actual Game",
                &["SevenZipTools".into()][..],
                "file_ext:exe"
            ),
            (
                "SevenZipTools/tools.7z",
                &["SevenZipTools".into()][..],
                "archive_file"
            ),
            (
                "WebTools/Actual Game",
                &["WebTools".into()][..],
                "file_ext:exe"
            ),
            ("WrappedWebGame", &[], "engine_dir:www"),
            ("ZipGame", &[], "wrapped_archive"),
            (
                "ZipTools/Actual Game",
                &["ZipTools".into()][..],
                "file_ext:exe"
            ),
            (
                "ZipTools/tools.zip",
                &["ZipTools".into()][..],
                "archive_file"
            ),
        ]
    );
}

#[test]
fn adaptive_component_layout_is_opt_in_and_measured_by_direct_subdirectory() {
    let temp = tempfile::tempdir().unwrap();
    let root = mkdir(temp.path(), "source");
    for (path, bytes) in [
        ("Patch/Readme.txt", &b""[..]),
        ("OST/Cover.jpg", &b""[..]),
        ("Vendor/Release/Hack/nested/a.bin", &b"abc"[..]),
        ("Vendor/Release/Hack/b.bin", &b"de"[..]),
        ("Vendor/Release/Base/a.bin", &b"fghi"[..]),
        ("Vendor/Release/extras/nested/Hack/a.bin", &b"j"[..]),
        ("裸足少女/プリンセスハートリンク/本体/game.exe", &b"123"[..]),
        (
            "裸足少女/プリンセスハートリンク/补丁/sub/patch.bin",
            &b"45"[..],
        ),
        (
            "裸足少女/プリンセスハートリンク/附加内容/cover.jpg",
            &b"6"[..],
        ),
    ] {
        write_fixture(&root, path, bytes);
    }
    mkdir(&root, "裸足少女/プリンセスハートリンク/原始资源");
    let default = preview(&root, &ScanConfig::default());
    assert!(default.items.iter().all(|item| {
        !["Patch", "OST", "Release", "プリンセスハートリンク"].contains(&item.folder_name.as_str())
    }));

    let mut lib = library("pc", &[&root]);
    lib.scan = ScanConfig {
        use_standard_package_layout: true,
        ..ScanConfig::default()
    };
    let data = temp.path().join("data");
    let standard = preview(&root, &lib.scan);
    assert!(standard
        .items
        .iter()
        .any(|item| item.relative_path == "Vendor/Release"
            && item.matched_by == "component_dir:base"));
    let (_, games, errors) = scan_single_library(&lib, &data);
    assert!(errors.is_empty());
    let game = games
        .iter()
        .find(|game| game.folder_name == "Release")
        .unwrap();
    assert_eq!(game.category_path, ["Vendor"]);
    assert_eq!((game.size_bytes, game.file_count), (10, 4));
    assert_eq!(
        game.components
            .iter()
            .map(|component| (
                component.name.as_str(),
                component.kind.as_deref(),
                component.size_bytes,
                component.file_count,
            ))
            .collect::<Vec<_>>(),
        [
            ("Base", Some("base"), 4, 1),
            ("Hack", Some("hack"), 5, 2),
            ("extras", Some("extras"), 1, 1),
        ]
    );
    assert_eq!(
        game.components[1].root_path,
        root.join("Vendor/Release/Hack")
    );

    lib.scan = ScanConfig {
        component_subdirs: ["本体", "补丁", "原始资源", "附加内容"]
            .map(String::from)
            .to_vec(),
        ..ScanConfig::default()
    };
    let custom = preview(&root, &lib.scan);
    assert!(custom.items.iter().any(|item| item.relative_path
        == "裸足少女/プリンセスハートリンク"
        && item.matched_by.starts_with("component_dir:")));
    let mut catalog = scan(&[lib], &data);
    let game = catalog
        .games
        .iter()
        .find(|game| game.folder_name == "プリンセスハートリンク")
        .unwrap();
    assert_eq!(game.category_path, ["裸足少女"]);
    assert_eq!(game.components.len(), 4);
    for (name, size, count) in [
        ("本体", 3, 1),
        ("补丁", 2, 1),
        ("原始资源", 0, 0),
        ("附加内容", 1, 1),
    ] {
        let component = game
            .components
            .iter()
            .find(|entry| entry.name == name)
            .unwrap();
        assert_eq!(
            (
                component.kind.as_deref(),
                component.size_bytes,
                component.file_count
            ),
            (None, size, count)
        );
        let serialized = serde_json::to_value(component).unwrap();
        assert!(serialized.get("root_path").is_none());
        assert!(serialized.get("kind").is_none());
    }
    let initial = catalog.etag.clone();
    let index = catalog
        .games
        .iter()
        .position(|entry| entry.folder_name == "プリンセスハートリンク")
        .unwrap();
    catalog.games[index].category_path.push("Changed".into());
    catalog.recompute_etag();
    assert_ne!(catalog.etag, initial);
    let category_etag = catalog.etag.clone();
    catalog.games[index].components[0].file_count += 1;
    catalog.recompute_etag();
    assert_ne!(catalog.etag, category_etag);
}

#[test]
fn adaptive_wrappers_markers_anchors_and_max_depth() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for path in [
        "Sekiro/Sekiro/sekiro.exe",
        "Clannad/Clannad_HD/game.exe",
        "Clannad/IgnoreMe/game.exe",
        "Clannad/IgnoreMe/.arcadock-ignore",
        "裸足少女/プリンセスハートリンク/launch.exe",
        "Ignore/.arcadock-ignore",
        "Ignore/.arcadock-game",
        "Ignore/Child/game.exe",
        "Mark/.arcadock-game",
        "Mark/Nested/game.exe",
        "Override/Both/.arcadock-game",
        "Category/launch.exe",
        "Category/Child/game.exe",
        "Depth/Inner/Bundle/deep.exe",
        "Stop/Inner/Bundle/deep.exe",
    ] {
        write_fixture(root, path, b"original");
    }
    fn files(root: &Path, dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut result = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                result.extend(files(root, &path));
            } else {
                result.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(path).unwrap(),
                );
            }
        }
        result
    }

    let before = files(root, root);
    let config = ScanConfig {
        max_depth: 2,
        force_game_paths: vec!["./OVERRIDE\\Both/".into(), "Ignore".into()],
        force_category_paths: vec!["Category".into(), "MARK".into(), "Stop/Inner".into()],
        ..ScanConfig::default()
    };
    let result = preview(root, &config);
    assert_eq!(result.ignored_count, 2);
    let actual = result
        .items
        .iter()
        .map(|item| (item.relative_path.as_str(), item.matched_by.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        actual,
        BTreeMap::from([
            ("Category/Child", "file_ext:exe"),
            ("Clannad", "wrapped_same_name"),
            ("Depth/Inner", "max_depth"),
            ("Mark", "marker_file"),
            ("Override/Both", "force_game_path"),
            ("Sekiro", "wrapped_same_name"),
            ("裸足少女/プリンセスハートリンク", "file_ext:exe"),
        ])
    );
    let mut lib = library("pc", &[root]);
    lib.scan = config;
    assert_eq!(
        scan_single_library(&lib, &root.join("absent-data")).1.len(),
        actual.len()
    );
    assert_eq!(files(root, root), before);
}

#[test]
fn adaptive_preview_matches_formal_scan_and_keeps_count_when_truncated() {
    let temp = tempfile::tempdir().unwrap();
    let root = mkdir(temp.path(), "source");
    let data = temp.path().join("data");
    let missing = temp.path().join("offline");
    write_fixture(&root, "Group/Game/game.nsp", b"x");
    write_fixture(&root, "Flat/game.exe", b"x");
    let game = root.join("Flat");
    fs::write(meta_dir(&data, "pc", &game).join("meta.json"), "{broken").unwrap();
    let alias = root.join("../source");
    let mut lib = library("pc", &[&root, &alias, &missing]);
    lib.scan = ScanConfig::default();
    let full = preview_library_scan(
        &lib.paths,
        &lib.scan,
        lib.content_type,
        lib.platform.as_deref(),
        10,
    );
    let (_, games, formal_errors) = scan_single_library(&lib, &data);
    assert_eq!(full.total_games, 2);
    assert_eq!(full.errors.len(), 1);
    assert_eq!(formal_errors.len(), 2);
    assert!(!full.truncated);
    for item in &full.items {
        assert!(games
            .iter()
            .any(|game| game.root_path == root.join(&item.relative_path)
                && game.folder_name == item.folder_name
                && game.category_path == item.category_path));
    }
    for limit in [0, 1, 2] {
        let limited = preview_library_scan(
            &lib.paths,
            &lib.scan,
            lib.content_type,
            lib.platform.as_deref(),
            limit,
        );
        assert_eq!(limited.total_games, full.total_games);
        assert_eq!(limited.items, full.items[..limit]);
        assert_eq!(limited.errors, full.errors);
        assert_eq!(limited.truncated, limit < full.total_games);
    }
}

#[test]
fn s1_scans_multiple_libraries_and_deduplicates_source_aliases() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let first = mkdir(tmp.path(), "first");
    let second = mkdir(tmp.path(), "second");
    let third = mkdir(tmp.path(), "third");
    mkdir(&first, "A");
    mkdir(&second, "B");
    mkdir(&third, "C");
    let alias = second.join("../first");
    let catalog = scan(
        &[
            library("pc", &[&first, &second, &alias]),
            library("indie", &[&third]),
        ],
        &data,
    );
    assert_eq!(catalog.games.len(), 3);
    assert_eq!(
        catalog.libraries,
        [
            LibrarySnapshot {
                content_type: Default::default(),
                platform: None,
                id: "pc".into(),
                slug: "pc".into(),
                name: "库 pc".into(),
                game_count: 2,
                path_count: 3,
                error_count: 0,
                total_size_bytes: 0,
                cover_path: None,
                cover_digest: [0; 32],
                preview_covers: Vec::new(),
            },
            LibrarySnapshot {
                content_type: Default::default(),
                platform: None,
                id: "indie".into(),
                slug: "indie".into(),
                name: "库 indie".into(),
                game_count: 1,
                path_count: 1,
                error_count: 0,
                total_size_bytes: 0,
                cover_path: None,
                cover_digest: [0; 32],
                preview_covers: Vec::new(),
            },
        ]
    );
}

#[test]
fn s2_preserves_distinct_instances_and_unicode_names() {
    let tmp = tempfile::tempdir().unwrap();
    let first = mkdir(tmp.path(), "first");
    let second = mkdir(tmp.path(), "second");
    let name = "游戏 名称 (v1)";
    let a = mkdir(&first, name);
    let b = mkdir(&second, name);
    let catalog = scan(
        &[
            library("pc", &[&first, &second]),
            library("other", &[&first]),
        ],
        &tmp.path().join("data"),
    );
    assert_eq!(catalog.games.len(), 3);
    for (library_id, game_path) in [
        ("pc", a.as_path()),
        ("pc", b.as_path()),
        ("other", a.as_path()),
    ] {
        let record = catalog
            .get_game(&compute_item_id(library_id, game_path))
            .unwrap();
        assert_eq!(record.library_id, library_id);
        assert_eq!(record.folder_name, name);
        assert_eq!(record.root_path, game_path);
    }
    assert!(catalog.get_game("missing").is_none());
}

#[test]
fn s3_item_id_is_stable_and_scoped_to_the_library() {
    let tmp = tempfile::tempdir().unwrap();
    let path = mkdir(tmp.path(), "Game");
    let id = compute_item_id("pc", &path);
    let bytes = Sha256::digest(format!("pc\0{}", normalize_path(&path)));
    let expected = format!(
        "{:016x}",
        u64::from_be_bytes(bytes[..8].try_into().unwrap())
    );
    assert_eq!(id, expected);
    assert_eq!(compute_item_id("pc", &tmp.path().join("./Game/")), id);
    assert_ne!(compute_item_id("other", &path), id);
    assert_eq!(
        compute_item_id("pc", Path::new(".")),
        compute_item_id("pc", &std::env::current_dir().unwrap())
    );
    assert_eq!(
        normalize_path(&tmp.path().join("absent/../absent-game/")),
        normalize_path(&tmp.path().join("absent-game"))
    );
    #[cfg(windows)]
    {
        assert_eq!(
            compute_item_id("pc", Path::new(&path.to_string_lossy().replace('\\', "/"))),
            id
        );
        assert_eq!(
            normalize_path(
                Path::new(r"c:\arcadock-not-present\..\")
                    .join("arcadock-not-present/")
                    .as_path()
            ),
            "C:/arcadock-not-present"
        );
    }
}

#[test]
fn s4_filters_hidden_items_and_top_level_files() {
    let tmp = tempfile::tempdir().unwrap();
    mkdir(tmp.path(), ".hidden");
    mkdir(tmp.path(), "Visible");
    fs::write(tmp.path().join("readme.txt"), "").unwrap();
    let catalog = scan(&[library("pc", &[tmp.path()])], &tmp.path().join("data"));
    assert_eq!(catalog.games.len(), 1);
    assert_eq!(catalog.games[0].folder_name, "Visible");
    assert!(catalog.scan_errors.is_empty());
}

#[test]
fn s5_reports_offline_sources_and_scans_remaining_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("missing");
    let file = tmp.path().join("file");
    fs::write(&file, "").unwrap();
    let source = mkdir(tmp.path(), "source");
    mkdir(&source, "Visible");
    let catalog = scan(
        &[library("pc", &[&missing, &file, &source])],
        &tmp.path().join("data"),
    );
    assert_eq!(catalog.games.len(), 1);
    assert_eq!(catalog.libraries[0].error_count, 2);
    for path in [&missing, &file] {
        assert!(catalog.scan_errors.iter().any(|error| {
            error.path == path.to_string_lossy()
                && error.library_id == "pc"
                && error.item_id.is_none()
                && !error.reason.is_empty()
        }));
    }
}

#[test]
fn s6_uses_folder_name_when_metadata_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = mkdir(tmp.path(), "repo");
    mkdir(&root, "Game (v2)");
    let data = tmp.path().join("data");
    let catalog = scan(&[library("pc", &[&root])], &data);
    let game = &catalog.games[0];
    assert!(!game.has_metadata);
    assert_eq!(game.title, "Game (v2)");
    assert_eq!(game.sort_title, game.title);
    assert_eq!(game.source_kind, SourceKind::Directory);
    assert_eq!(game.launch, LaunchConfig::default());
    assert_eq!(game.steam, SteamConfig::default());
    assert!(game.assets.is_empty());
    assert!(catalog.scan_errors.is_empty());
    assert!(!data.exists());
}

#[test]
fn s7_loads_v1_metadata_and_applies_title_fallbacks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = mkdir(tmp.path(), "repo");
    let data = tmp.path().join("data");
    let game = mkdir(&root, "Game");
    let path = meta_dir(&data, "pc", &game).join("meta.json");
    fs::write(
        &path,
        r#"{
            "schema_version": 1,
            "title": "  ",
            "version": "v1",
            "summary": "summary",
            "launch": {"exe":"bin/Game.exe", "args":"--test", "working_dir":"bin"},
            "steam": {"tags":[" Action ", "", "  ", "Deck"], "proton":{
                "tool":"proton_experimental", "env":{"LANG":"ja_JP.UTF-8"},
                "launch_options":"custom %command%"
            }},
            "external_ids": {"steam":"123"},
            "extension": true
        }"#,
    )
    .unwrap();
    let libraries = [library("pc", &[&root])];
    let catalog = scan(&libraries, &data);
    assert!(catalog.scan_errors.is_empty());
    let game = &catalog.games[0];
    assert!(game.has_metadata);
    assert_eq!(game.title, "Game");
    assert_eq!(game.sort_title, "Game");
    assert_eq!(game.version.as_deref(), Some("v1"));
    assert_eq!(game.summary.as_deref(), Some("summary"));
    assert_eq!(game.launch.exe.as_deref(), Some("bin/Game.exe"));
    assert_eq!(game.launch.args, "--test");
    assert_eq!(game.launch.working_dir, "bin");
    assert_eq!(game.tags, ["Action", "Deck"]);
    assert_eq!(
        game.steam.proton.tool.as_deref(),
        Some("proton_experimental")
    );
    assert_eq!(game.steam.proton.env["LANG"], "ja_JP.UTF-8");
    assert_eq!(game.steam.proton.launch_options, "custom %command%");
    assert_eq!(game.external_ids["steam"], "123");

    fs::write(
        path,
        r#"{"schema_version":1, "title":"Display", "sort_title":"  "}"#,
    )
    .unwrap();
    let catalog = scan(&libraries, &data);
    assert!(catalog.games[0].has_metadata);
    assert_eq!(catalog.games[0].sort_title, "Display");
}

#[test]
fn s8_reports_bad_metadata_but_keeps_games_and_assets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = mkdir(tmp.path(), "repo");
    let data = tmp.path().join("data");
    for (name, invalid_json) in [
        ("Corrupt", Some("{")),
        ("Version", Some(r#"{"schema_version":2,"title":"Ignored"}"#)),
        ("MissingVersion", Some(r#"{"title":"Ignored"}"#)),
        ("IOError", None),
    ] {
        let game = mkdir(&root, name);
        let metadata = meta_dir(&data, "pc", &game);
        if let Some(contents) = invalid_json {
            fs::write(metadata.join("meta.json"), contents).unwrap();
        } else {
            mkdir(&metadata, "meta.json");
        }
        fs::write(mkdir(&metadata, "assets").join("hero.png"), "").unwrap();
    }
    let catalog = scan(&[library("pc", &[&root])], &data);
    assert_eq!(catalog.games.len(), 4);
    assert_eq!(catalog.libraries[0].error_count, 4);
    for game in &catalog.games {
        assert!(!game.has_metadata);
        assert_eq!(game.title, game.folder_name);
        assert_eq!(game.sort_title, game.title);
        assert!(game.assets.contains_key(&AssetSlot::Hero));
        assert!(catalog.scan_errors.iter().any(|error| {
            error.library_id == "pc"
                && error.item_id.as_deref() == Some(game.id.as_str())
                && error.path.ends_with("meta.json")
                && !error.reason.is_empty()
        }));
    }
}

#[test]
fn s9_discovers_all_asset_slots_in_extension_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = mkdir(tmp.path(), "repo");
    let data = tmp.path().join("data");
    let game = mkdir(&root, "Game");
    let assets = mkdir(&meta_dir(&data, "pc", &game), "assets");
    for file in [
        "cover_p.png",
        "cover_p.webp",
        "cover_p.jpg",
        "cover_wide.webp",
        "cover_wide.jpg",
        "hero.jpg",
        "hero.jpeg",
        "logo.jpeg",
        "icon.png",
        "background.png",
    ] {
        fs::write(assets.join(file), "").unwrap();
    }
    mkdir(&assets, "logo.png");
    let catalog = scan(&[library("pc", &[&root])], &data);
    let slots = &catalog.games[0].assets;
    assert_eq!(slots.len(), AssetSlot::ALL.len());
    assert_eq!(AssetSlot::parse("background"), None);
    for (slot, ext) in AssetSlot::ALL
        .into_iter()
        .zip(["png", "webp", "jpg", "jpeg", "png"])
    {
        assert_eq!(AssetSlot::parse(slot.as_str()), Some(slot));
        assert_eq!(
            slots[&slot],
            assets.join(format!("{}.{ext}", slot.as_str()))
        );
    }
}

#[test]
fn s10_counts_regular_files_in_nested_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = mkdir(tmp.path(), "repo");
    let game = mkdir(&root, "Game");
    let leaf = mkdir(&game, "sub/deep");
    fs::write(game.join("file"), [1, 2]).unwrap();
    fs::write(leaf.join("file"), [3, 4, 5]).unwrap();
    fs::write(leaf.join(".empty"), []).unwrap();
    mkdir(&game, "empty-dir");
    let catalog = scan(&[library("pc", &[&root])], &tmp.path().join("data"));
    assert_eq!(catalog.games[0].file_count, 3);
    assert_eq!(catalog.games[0].size_bytes, 5);
    assert!(catalog.scan_errors.is_empty());
}

#[cfg(any(unix, windows))]
#[test]
fn s11_skips_symlinks_to_files_directories_and_cycles() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let tmp = tempfile::tempdir().unwrap();
    let root = mkdir(tmp.path(), "repo");
    let outside = mkdir(tmp.path(), "outside");
    let outside_file = outside.join("large");
    fs::write(&outside_file, [1; 100]).unwrap();
    let game = mkdir(&root, "Game");
    fs::write(game.join("real"), [1; 3]).unwrap();
    let data = tmp.path().join("data");
    let assets = mkdir(&meta_dir(&data, "pc", &game), "assets");
    for result in [
        symlink_dir(&outside, root.join("linked_game")),
        symlink_dir(&outside, game.join("linked_dir")),
        symlink_dir(&game, game.join("cycle")),
        symlink_file(&outside_file, game.join("linked_file")),
        symlink_file(&outside_file, root.join("linked_archive.zip")),
        symlink_file(&outside_file, assets.join("cover_p.png")),
    ] {
        if let Err(error) = result {
            // Windows requires Developer Mode or symlink privileges.
            if cfg!(windows)
                && (error.raw_os_error() == Some(1314)
                    || error.kind() == io::ErrorKind::PermissionDenied)
            {
                eprintln!("skipping symlink assertions: {error}");
                return;
            }
            panic!("could not create symlink: {error}");
        }
    }
    let catalog = scan(&[library("pc", &[&root])], &data);
    assert_eq!(catalog.games.len(), 1);
    assert_eq!(catalog.games[0].file_count, 1);
    assert_eq!(catalog.games[0].size_bytes, 3);
    assert!(catalog.games[0].assets.is_empty());
    assert!(catalog.scan_errors.is_empty());
}

#[test]
fn s12_sorts_games_and_hashes_content_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let root = mkdir(tmp.path(), "repo");
    let other = mkdir(tmp.path(), "other");
    let lower = mkdir(&root, "a");
    let capital = mkdir(&root, "A-capital");
    let another = mkdir(&root, "A-another");
    mkdir(&root, "B");
    let meta_path = meta_dir(&data, "pc", &capital).join("meta.json");
    let metadata = r#"{"schema_version":1,"sort_title":"A","summary":"old"}"#;
    fs::write(&meta_path, metadata).unwrap();
    fs::write(
        meta_dir(&data, "pc", &another).join("meta.json"),
        r#"{"schema_version":1,"sort_title":"A"}"#,
    )
    .unwrap();
    mkdir(&other, "A");
    let libraries = [library("pc", &[&root]), library("other", &[&other])];
    let initial = scan(&libraries, &data);
    assert_eq!(initial.etag, scan(&libraries, &data).etag);
    let hash = initial
        .etag
        .strip_prefix("\"catalog-5-")
        .unwrap()
        .strip_suffix('"')
        .unwrap();
    assert_eq!(hash.len(), 16);
    assert!(hash
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    assert_eq!(
        initial
            .games
            .iter()
            .map(|g| (g.sort_title.as_str(), g.library_id.as_str()))
            .collect::<Vec<_>>(),
        [
            ("A", "other"),
            ("A", "pc"),
            ("A", "pc"),
            ("a", "pc"),
            ("B", "pc")
        ]
    );
    assert!(initial.games[1].id < initial.games[2].id);
    assert_eq!(
        initial.get_game(&initial.games[3].id).unwrap().root_path,
        lower
    );

    fs::write(&meta_path, metadata.replace("old", "new")).unwrap();
    let edited = scan(&libraries, &data).etag;
    assert_ne!(edited, initial.etag);
    let cover = mkdir(&meta_dir(&data, "pc", &lower), "assets").join("cover_p.png");
    fs::write(&cover, [1]).unwrap();
    let added = scan(&libraries, &data).etag;
    assert_ne!(added, edited);
    let file = fs::OpenOptions::new().write(true).open(&cover).unwrap();
    let mtime = file.metadata().unwrap().modified().unwrap();
    file.set_modified(mtime + Duration::from_secs(2)).unwrap();
    drop(file);
    let modified = scan(&libraries, &data).etag;
    assert_ne!(modified, added);
    fs::write(cover, [1, 2]).unwrap();
    let resized = scan(&libraries, &data).etag;
    assert_ne!(resized, modified);
    mkdir(&root, "New");
    let more_games = scan(&libraries, &data).etag;
    assert_ne!(more_games, resized);
    let mut libraries = libraries;
    libraries[0].name.push('!');
    let renamed_library = scan(&libraries, &data).etag;
    assert_ne!(renamed_library, more_games);
    fs::write(meta_path, "{").unwrap();
    assert_ne!(scan(&libraries, &data).etag, renamed_library);

    assert_eq!(
        format_utc(UNIX_EPOCH + Duration::from_secs(1_797_293_700)),
        "2026-12-15T00:15:00Z"
    );
    assert_eq!(
        format_utc(UNIX_EPOCH + Duration::from_secs(951_782_400)),
        "2000-02-29T00:00:00Z"
    );
    assert_eq!(
        format_utc(UNIX_EPOCH - Duration::from_millis(1)),
        "1969-12-31T23:59:59Z"
    );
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
fn scan_single_library_with_progress_reports_start_and_each_item() {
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
    assert_eq!(updates.len(), 3);
    assert_eq!(
        updates[0],
        ScanProgress {
            processed: 0,
            total: 2,
            current_item: None,
        }
    );
    assert_eq!(updates[1].processed, 1);
    assert_eq!(updates[1].total, 2);
    assert!(updates[1].current_item.is_some());
    assert_eq!(updates[2].processed, 2);
    assert_eq!(updates[2].total, 2);
    assert!(updates[2].current_item.is_some());
}

pub fn empty_from_config(libraries: &[LibraryConfig], data_dir: &Path) -> Catalog {
    let libraries: Vec<_> = libraries
        .iter()
        .cloned()
        .map(|config| StoredLibrary {
            config,
            scan: crate::db::LibraryScanStats {
                game_count: 0,
                error_count: 0,
                total_size_bytes: 0,
                last_scanned_at: None,
                last_duration_ms: 0,
            },
            updated_at: String::new(),
        })
        .collect();
    from_storage(&libraries, Vec::new(), Vec::new(), data_dir)
}

pub fn scan(libraries: &[LibraryConfig], data_dir: &Path) -> Catalog {
    let started = Instant::now();
    let scanned_at = format_utc(SystemTime::now());
    let mut snapshots = Vec::with_capacity(libraries.len());
    let mut games = Vec::new();
    let mut scan_errors = Vec::new();
    for library in libraries {
        let (snapshot, lib_games, lib_errors) = scan_single_library(library, data_dir);
        snapshots.push(snapshot);
        games.extend(lib_games);
        scan_errors.extend(lib_errors);
    }
    sort_games(&mut games);
    scan_errors.sort_unstable();
    let games_by_id = games
        .iter()
        .enumerate()
        .map(|(index, game)| (game.id.clone(), index))
        .collect();
    let mut catalog = Catalog {
        libraries: snapshots,
        games,
        games_by_id,
        scanned_at,
        scan_times: BTreeMap::new(),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        etag: String::new(),
        game_fingerprint: [0; 32],
        index_fingerprint: [0; 32],
        error_fingerprint: 0,
        scan_errors,
        source_paths: libraries
            .iter()
            .flat_map(|library| library.paths.iter().cloned())
            .collect(),
    };
    catalog.recompute_etag();
    catalog
}

fn rom_library(root: &Path) -> LibraryConfig {
    let mut config = library("roms", &[root]);
    config.content_type = LibraryContentType::Rom;
    config.scan.mode = ScanMode::Auto;
    config.scan.include_archives = true;
    config
}

fn rom_preview(config: &LibraryConfig) -> ScanPreviewResult {
    let result = preview_library_scan(
        &config.paths,
        &config.scan,
        config.content_type,
        config.platform.as_deref(),
        usize::MAX,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    result
}

#[test]
fn rom_platform_precedence_and_pc_isolation() {
    let temp = tempfile::tempdir().unwrap();
    let root = mkdir(temp.path(), "ROMs");
    let source = mkdir(temp.path(), "PlayStation 2");
    for name in [
        "a.iso",
        "b.chd",
        "c.ZIP",
        "d.GBA",
        "PS1/Nintendo - Game Boy Advance/file.iso",
        "PS1/Nintendo - Game Boy Advance/second.chd",
        "Switch/Volumes.part1.rar",
        "Switch/Volumes.part2.rar",
        "Switch/Legacy.rar",
        "Switch/Legacy.r00",
        "Switch/Split.7z.001",
        "Switch/Split.7z.002",
        "Unpacked/PS3_GAME/PARAM.SFO",
        "Wii U/Dump/code/Game.rpx",
        "Wii U/Dump/content/data",
        "Wii U/Dump/meta/meta.xml",
        "Mixed/Rom.gba",
        "Mixed/PC.exe",
        "Nintendo/Drop.gba",
        "Nintendo/Keep.nes",
        "Nintendo/Skip.gba",
    ] {
        write_fixture(&root, name, b"x");
    }
    write_fixture(&source, "file.iso", b"x");
    write_fixture(&root, "Mega Drive.MD", &[0, 255]);
    let mut config = rom_library(&root);
    config.paths.push(source);
    config.scan.exclude_patterns = vec!["nintendo/drop.gba".into(), "skip.gba".into()];
    config.scan.force_category_paths.push("Nintendo".into());
    let preview = rom_preview(&config);
    let lookup = |name: &str| {
        preview
            .items
            .iter()
            .find(|item| item.relative_path == name)
            .unwrap()
    };
    for name in ["a.iso", "b.chd", "c.ZIP"] {
        assert_eq!(lookup(name).platform, None);
    }
    for (path, platform) in [
        ("d.GBA", "gba"),
        ("PS1/Nintendo - Game Boy Advance/file.iso", "gba"),
        ("file.iso", "ps2"),
        ("Unpacked", "ps3"),
        ("Wii U/Dump", "wiiu"),
        ("Mega Drive.MD", "megadrive"),
        ("Nintendo/Keep.nes", "nes"),
    ] {
        assert_eq!(lookup(path).platform.as_deref(), Some(platform), "{path}");
    }
    for name in [
        "Switch/Volumes.part1.rar",
        "Switch/Legacy.rar",
        "Switch/Split.7z.001",
    ] {
        assert_eq!(lookup(name).source_kind, SourceKind::Archive);
        assert_eq!(lookup(name).platform.as_deref(), Some("switch"));
    }
    assert_eq!(lookup("Mixed/Rom.gba").source_kind, SourceKind::Rom);
    assert_eq!(lookup("Unpacked").source_kind, SourceKind::Directory);
    assert_eq!(lookup("Wii U/Dump").source_kind, SourceKind::Directory);
    assert_eq!(lookup("c.ZIP").source_kind, SourceKind::Rom);
    assert!(!preview
        .items
        .iter()
        .any(|item| item.folder_name == "Drop" || item.folder_name == "Skip"));
    let report = inspect_scan(&config, 100);
    assert!(report["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["platform"] == "ps3"));
    config.platform = Some("nes".into());
    assert!(rom_preview(&config)
        .items
        .iter()
        .all(|item| item.platform.as_deref() == Some("nes")));

    config.content_type = LibraryContentType::Pc;
    let pc = rom_preview(&config);
    assert!(pc
        .items
        .iter()
        .all(|item| item.platform.as_deref() == Some("pc")));
    assert!(pc
        .items
        .iter()
        .any(|item| item.relative_path == "c.ZIP" && item.source_kind == SourceKind::Archive));
    assert!(pc
        .items
        .iter()
        .any(|item| item.relative_path == "Mixed" && item.source_kind == SourceKind::Directory));
    assert!(!pc.items.iter().any(|item| item.relative_path == "d.GBA"));
}

#[test]
fn rom_disc_descriptors_absorb_tracks_and_reject_cross_directory_references() {
    let temp = tempfile::tempdir().unwrap();
    let root = mkdir(temp.path(), "roms");
    write_fixture(temp.path(), "secret.bin", b"secret");
    for (name, bytes) in [
        ("CD.cue", &b"FILE \"audio one.bin\" BINARY\nFILE data.iso BINARY\nFILE \"../secret.bin\" BINARY\nFILE \"sub/secret.bin\" BINARY\nFILE \"sub\\secret.bin\" BINARY"[..]),
        ("audio one.bin", b"track"),
        ("data.iso", b"disc"),
        ("Legacy.cue", b"FILE \"missing.bin\" BINARY"),
        ("Legacy.bin", b"fallback"),
        ("Legacy (Track 9).bin", b"fallback"),
        ("Loose (Track 2).bin", b"orphan"),
        ("Loose TRACK3.bin", b"orphan"),
        ("Bare.bin", b"rom"),
        ("Dream.gdi", b"2\n1 0 4 2352 \"dream track.bin\" 0\n2 450 0 2352 dream.raw 0"),
        ("dream track.bin", b"track"),
        ("dream.raw", b"track"),
        ("Mdf.mds", b"descriptor"),
        ("Mdf.mdf", b"track"),
        ("Clone.ccd", b"descriptor"),
        ("Clone.img", b"track"),
        ("Clone.sub", b"track"),
    ] {
        write_fixture(&root, name, bytes);
    }
    let mut oversized = b"FILE \"Bare.bin\" BINARY\n".to_vec();
    oversized.resize(64 * 1024 + 1, b' ');
    write_fixture(&root, "Oversized.cue", &oversized);
    let (.., games, errors) = scan_single_library(&rom_library(&root), &temp.path().join("data"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(games.len(), 7);
    let find = |name| games.iter().find(|game| game.folder_name == name).unwrap();
    for name in ["CD", "Legacy", "Dream", "Mdf", "Clone"] {
        let game = find(name);
        assert_eq!(game.source_kind, SourceKind::Rom);
        assert_eq!(game.components[0].kind.as_deref(), Some("cue"));
        assert!(game.components[1..]
            .iter()
            .all(|part| part.kind.as_deref() == Some("track")));
        assert_eq!(
            game.size_bytes,
            game.components
                .iter()
                .map(|part| part.size_bytes)
                .sum::<u64>()
        );
        assert_eq!(game.file_count, if name == "Mdf" { 2 } else { 3 });
    }
    assert!(find("Bare").components.is_empty());
}

#[test]
fn rom_playlists_win_and_disc_markers_sort_naturally_within_region() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_fixture(
        root,
        "Playlist.m3u",
        b"#EXTM3U\nPlay (CD2).cue\nPlay (CD1).chd\nPlay (CD1).chd\n../Bad.iso",
    );
    write_fixture(root, "Play (CD2).cue", b"FILE playlist.bin BINARY");
    for name in [
        "playlist.bin",
        "Play (CD1).chd",
        "Resident Evil 2 (USA) (Disc 1) (Leon).chd",
        "Resident Evil 2 (USA) [Disc 2 of 4] (Claire).chd",
        "Resident Evil 2 (USA) (Disk 10).chd",
        "Resident Evil 2 (Japan) (Disc 1) (Leon).chd",
        "Resident Evil 2 (Japan) (Disc 2) (Claire).chd",
        "Floppy (Side B).chd",
        "Floppy (Side A).chd",
    ] {
        write_fixture(root, name, b"x");
    }
    let config = rom_library(root);
    let (_, games, errors) = scan_single_library(&config, &root.join("data"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(games.len(), 4);
    for game in &games {
        assert_eq!(game.id, compute_item_id(&config.id, &game.root_path));
    }
    let game = games.iter().find(|g| g.folder_name == "Playlist").unwrap();
    assert_eq!(game.root_path, root.join("Playlist.m3u"));
    assert_eq!(
        game.components
            .iter()
            .map(|c| c.kind.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["playlist", "cue", "track", "disc"]
    );
    let usa = games
        .iter()
        .find(|g| g.folder_name == "Resident Evil 2 (USA)")
        .unwrap();
    assert_eq!(
        usa.root_path,
        root.join("Resident Evil 2 (USA) (Disc 1) (Leon).chd")
    );
    assert!(usa.components[1].name.contains("[Disc 2 of 4]"));
    assert!(usa.components[2].name.contains("(Disk 10)"));
    assert_eq!(
        games
            .iter()
            .find(|g| g.folder_name == "Floppy")
            .unwrap()
            .root_path,
        root.join("Floppy (Side A).chd")
    );
}

#[test]
fn rom_wrappers_and_package_groups_preserve_outer_id_and_components() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in [
        "Wrapper/Cart.gba",
        "Wrapper/notes.txt",
        "Wrapper/notes.md",
        "Packages/First [0100123412340000] [v0].NSP",
        "Packages/Second [0100123412340800] [v65536].nsz",
        "Packages/Third [0100123412341001] [DLC].nsp",
        "Garden/Garden [Base].cia",
        "Garden/Garden Deluxe.cia",
        "Other/Main.pkg",
        "Other/Extra [DLC].pkg",
        "PS1/Group/Game (Disc 1).chd",
        "PS1/Group/Game (Disc 2).chd",
        "Forced/Game.nes",
        "Unrelated/One.nsp",
        "Unrelated/Two.nsp",
    ] {
        write_fixture(root, name, b"x");
    }
    let mut config = rom_library(root);
    config.scan.force_category_paths.push("Forced".into());
    let preview = rom_preview(&config);
    let (_, games, errors) = scan_single_library(&config, &root.join("data"));
    assert!(errors.is_empty(), "{errors:?}");
    let wrapper = games.iter().find(|g| g.folder_name == "Wrapper").unwrap();
    assert_eq!(wrapper.root_path, root.join("Wrapper"));
    assert_eq!(wrapper.id, compute_item_id(&config.id, &wrapper.root_path));
    assert_eq!(wrapper.file_count, 1);
    let stored = wrapper.to_stored("");
    assert_eq!(stored.components[0].kind.as_deref(), Some("rom"));
    assert_eq!(
        stored.components[0].root_path,
        root.join("Wrapper/Cart.gba")
    );
    fs::rename(root.join("Wrapper/Cart.gba"), root.join("Wrapper/New.gba")).unwrap();
    let (_, rescanned, _) = scan_single_library(&config, &root.join("data"));
    assert_eq!(
        rescanned
            .iter()
            .find(|g| g.folder_name == "Wrapper")
            .unwrap()
            .id,
        wrapper.id
    );
    let packages = games.iter().find(|g| g.folder_name == "Packages").unwrap();
    assert_eq!(packages.platform.as_deref(), Some("switch"));
    assert_eq!(
        packages
            .components
            .iter()
            .map(|c| c.kind.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["base", "update", "dlc"]
    );
    for (path, reason) in [
        ("Packages", "rom_package_group"),
        ("Garden", "rom_package_group"),
        ("Other", "rom_package_group"),
        ("Wrapper", "wrapped_rom"),
        ("PS1/Group", "wrapped_rom_multidisc"),
        ("Forced/Game.nes", "rom_file"),
        ("Unrelated/One.nsp", "rom_file"),
        ("Unrelated/Two.nsp", "rom_file"),
    ] {
        assert!(
            preview
                .items
                .iter()
                .any(|item| item.relative_path == path && item.matched_by == reason),
            "{path}"
        );
    }
}

#[test]
fn rom_scan_modes_and_archive_switch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in [
        "Root.nes",
        "Root.zip",
        "Root.7z",
        "Root.part1.rar",
        "Wrapper/Game.gba",
        "Category/Deep/Game.sfc",
        "Category/Flat.3ds",
    ] {
        write_fixture(root, name, b"x");
    }
    let mut config = rom_library(root);
    config.scan.include_archives = false;
    for (mode, expected) in [
        (
            ScanMode::Auto,
            vec!["Category/Deep", "Category/Flat.3ds", "Root.nes", "Wrapper"],
        ),
        (ScanMode::Flat, vec!["Category", "Root.nes", "Wrapper"]),
        (
            ScanMode::FixedDepth,
            vec!["Category/Deep", "Category/Flat.3ds", "Wrapper/Game.gba"],
        ),
    ] {
        config.scan.mode = mode;
        config.scan.depth = (mode == ScanMode::FixedDepth).then_some(2);
        let preview = rom_preview(&config);
        let mut paths: Vec<_> = preview
            .items
            .iter()
            .map(|item| item.relative_path.as_str())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, expected);
    }
}

#[test]
fn rom_single_game_platform_directories_stay_categories_and_keep_nested_wrappers() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = tempfile::tempdir().unwrap();
    write_fixture(
        root,
        "PS1/Final Fantasy VII (USA) (Disc 1).cue",
        b"FILE \"FF7_D1.bin\" BINARY\r\n  TRACK 01 MODE2/2352 INDEX 01 00:00:00\r\n",
    );
    write_fixture(root, "PS1/FF7_D1.bin", b"d1");
    write_fixture(
        root,
        "PS1/Final Fantasy VII (USA) (Disc 2).cue",
        b"FILE \"FF7_D2.bin\" BINARY\r\n  TRACK 01 MODE2/2352 INDEX 01 00:00:00\r\n",
    );
    write_fixture(root, "PS1/FF7_D2.bin", b"d2");
    write_fixture(root, "GBA/Minish Cap (USA).gba", b"gba");
    write_fixture(root, "PS2/Genesis/disc.iso", b"iso");

    let config = rom_library(root);
    let catalog = scan(&[config], data.path());
    assert_eq!(catalog.games.len(), 3);

    let ps1 = catalog
        .games
        .iter()
        .find(|game| game.platform.as_deref() == Some("psx"))
        .unwrap();
    assert_eq!(ps1.category_path, ["PS1"]);
    assert_eq!(ps1.folder_name, "Final Fantasy VII (USA)");
    assert_eq!(ps1.source_kind, SourceKind::Rom);

    let gba = catalog
        .games
        .iter()
        .find(|game| game.platform.as_deref() == Some("gba"))
        .unwrap();
    assert_eq!(gba.category_path, ["GBA"]);
    assert_eq!(gba.folder_name, "Minish Cap (USA)");
    assert_eq!(gba.source_kind, SourceKind::Rom);

    let ps2 = catalog
        .games
        .iter()
        .find(|game| game.platform.as_deref() == Some("ps2"))
        .unwrap();
    assert_eq!(ps2.category_path, ["PS2"]);
    assert_eq!(ps2.folder_name, "Genesis");
    assert_eq!(ps2.source_kind, SourceKind::Rom);
}
