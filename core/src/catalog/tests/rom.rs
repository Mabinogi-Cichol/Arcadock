use super::*;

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
fn discovered_rom_and_archive_files_carry_their_enumerated_sizes() {
    use crate::catalog::discovery::discover_games;

    let temp = tempfile::tempdir().unwrap();
    let root = mkdir(temp.path(), "3DS");
    for (name, bytes) in [
        ("Game.zip", b"rom".as_slice()),
        ("Volumes.part1.rar", b"first".as_slice()),
        ("Volumes.part2.rar", b"second".as_slice()),
    ] {
        fs::write(root.join(name), bytes).unwrap();
    }
    let config = rom_library(&root);
    let mut discovered = BTreeMap::new();
    let result = discover_games(
        &config.paths,
        &config.scan,
        &config.id,
        config.content_type,
        config.platform.as_deref(),
        |game| {
            assert_eq!(game.id, compute_item_id(&config.id, &game.item.root_path));
            discovered.insert(
                game.item.source_kind == SourceKind::Rom,
                game.files
                    .into_iter()
                    .map(|file| file.size)
                    .collect::<Vec<_>>(),
            );
        },
    );
    assert!(result.errors.is_empty());
    assert_eq!(result.seen_ids.len(), 2);
    assert_eq!(discovered[&true], [Some(3)]);
    assert_eq!(discovered[&false], [Some(5), Some(6)]);
    let (_, games, errors) =
        scan_single_library_with_progress(&config, &temp.path().join("data"), |progress| {
            if progress.phase == ScanPhase::Scanning && progress.processed == 0 {
                // The measurement phase must use the size captured during discovery.
                fs::write(root.join("Game.zip"), b"larger rom").unwrap();
            }
        });
    assert!(errors.is_empty());
    let sizes: BTreeMap<_, _> = games
        .iter()
        .map(|game| (game.source_kind == SourceKind::Rom, game.size_bytes))
        .collect();
    assert_eq!(sizes, BTreeMap::from([(true, 3), (false, 11)]));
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
