use super::*;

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
fn joining_normalized_paths_preserves_file_and_directory_ids() {
    use crate::catalog::paths::{compute_item_id_from_normalized, join_normalized_path};

    let temp = tempfile::tempdir().unwrap();
    let parent = mkdir(temp.path(), "游戏库");
    let directory = mkdir(&parent, "MiXeD 游戏");
    let file = directory.join("TeSt.ZIP");
    fs::write(&file, b"rom").unwrap();
    let mut normalized = normalize_path(&parent);
    for path in [&directory, &file] {
        let name = path.file_name().unwrap().to_str().unwrap();
        let joined = join_normalized_path(&normalized, name);
        assert_eq!(
            join_normalized_path(&format!("{normalized}/"), name),
            joined
        );
        assert_eq!(joined, normalize_path(path));
        assert_eq!(
            compute_item_id_from_normalized("pc", &joined),
            compute_item_id("pc", path)
        );
        normalized = joined;
    }
    assert_eq!(join_normalized_path("/", "Game"), "/Game");
    assert_eq!(join_normalized_path("C:/", "Game"), "C:/Game");
    assert_eq!(
        join_normalized_path("//NAS/share", "Game"),
        "//NAS/share/Game"
    );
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
