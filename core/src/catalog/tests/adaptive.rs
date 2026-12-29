use super::*;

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
