use clap::Parser;

use super::*;

const LIBRARY: &str = r#"
[[libraries]]
id = "pc-main"
name = "PC"
paths = ["games", "other", "games"]
"#;

fn write_config(dir: &tempfile::TempDir, contents: &str) -> PathBuf {
    let path = dir.path().join("arcadock.toml");
    fs::write(&path, contents).unwrap();
    path
}

#[test]
fn library_platform_defaults_and_normalizes() {
    let base = "id = 'games'\nname = 'Games'\npaths = ['roms']\n";
    for (extra, content_type, platform) in [
        ("", LibraryContentType::Pc, None),
        (
            "platform = ' Switch '",
            LibraryContentType::Rom,
            Some("switch"),
        ),
        (
            "content_type = 'rom'\nplatform = ' PC '",
            LibraryContentType::Pc,
            None,
        ),
        (
            "content_type = 'rom'\nplatform = '   '",
            LibraryContentType::Rom,
            None,
        ),
    ] {
        let mut libraries = [toml::from_str::<LibraryConfig>(&format!("{base}{extra}")).unwrap()];
        validate_libraries(&mut libraries).unwrap();
        assert_eq!(libraries[0].content_type, content_type);
        assert_eq!(libraries[0].platform.as_deref(), platform);
    }
    let mut invalid =
        [toml::from_str::<LibraryConfig>(&format!("{base}platform = ' Unknown '")).unwrap()];
    assert!(matches!(
        validate_libraries(&mut invalid),
        Err(ConfigError::InvalidLibraryPlatform(id, platform))
            if id == "games" && platform == "unknown"
    ));
}

fn load_file(path: PathBuf) -> Result<AppConfig, ConfigError> {
    let config = load_from_cli(CliArgs {
        config: Some(path),
        ..CliArgs::default()
    })?;
    config.seed_libraries()?;
    Ok(config)
}

#[test]
fn scraper_config_defaults_and_round_trips() {
    let file: FileConfig = toml::from_str(LIBRARY).unwrap();
    let libraries = decode_library_seeds(file.libraries.clone()).unwrap();
    let scraper = &libraries[0].scraper;
    assert!(scraper.enabled);
    assert_eq!(scraper.providers, ["steam", "vndb"]);
    assert_eq!(scraper.default_mode, ScrapeMode::FillMissing);
    assert_eq!(scraper.language, None);
    assert_eq!(scraper.languages(), ["zh-Hans", "en"]);

    let contents = format!(
        "{LIBRARY}\n[libraries.scraper]\nenabled = false\nproviders = [\"vndb\", \"steam\"]\n\
             default_mode = \"replace_all\"\nlanguage = \"japanese\""
    );
    let file: FileConfig = toml::from_str(&contents).unwrap();
    let libraries = decode_library_seeds(file.libraries.clone()).unwrap();
    let scraper = &libraries[0].scraper;
    assert!(!scraper.enabled);
    assert_eq!(scraper.default_mode, ScrapeMode::ReplaceAll);
    assert_eq!(scraper.providers, ["vndb", "steam"]);
    assert_eq!(scraper.language.as_deref(), Some("ja"));
    let serialized = toml::to_string(&file).unwrap();
    let round_trip: FileConfig = toml::from_str(&serialized).unwrap();
    assert_eq!(round_trip.libraries, file.libraries);
    assert!(toml::from_str::<ScraperConfig>("unknown = true").is_err());
}

#[test]
fn validates_and_normalizes_library_scraper_config() {
    let dir = tempfile::tempdir().unwrap();
    for setting in [
        "providers = []",
        "providers = [\"Steam\"]",
        "providers = [\"_steam\"]",
        "providers = [\"steam.com\"]",
        "language = \"  \"",
    ] {
        let path = write_config(&dir, &format!("{LIBRARY}\n[libraries.scraper]\n{setting}"));
        assert!(
            matches!(load_file(path), Err(ConfigError::InvalidScraperConfig(_))),
            "{setting}"
        );
    }
    let path = write_config(
            &dir,
            &format!(
                "{LIBRARY}\n[libraries.scraper]\nproviders = [\"vndb\", \"steam-1\", \"vndb\"]\nlanguage = \" english \""
            ),
        );
    let config = load_file(path).unwrap();
    let libraries = config.seed_libraries().unwrap();
    let scraper = &libraries[0].scraper;
    assert_eq!(scraper.providers, ["vndb", "steam-1"]);
    assert_eq!(scraper.language.as_deref(), Some("en"));
}

#[test]
fn normalizes_standard_and_legacy_metadata_languages() {
    for (standard, legacy) in [
        ("zh-Hans", "SCHINESE"),
        ("zh-Hans", "zh-cn"),
        ("zh-Hant", "tchinese"),
        ("zh-Hant", "zh-TW"),
        ("zh-Hant", "zh-hk"),
        ("en", "english"),
        ("ja", "japanese"),
        ("ko", "KOREANA"),
        ("ko", "korean"),
        ("de", "german"),
        ("fr", "french"),
        ("es", "spanish"),
        ("es-419", "latam"),
        ("ru", "russian"),
        ("pt-BR", "brazilian"),
        ("pt", "portuguese"),
        ("it", "italian"),
        ("pl", "polish"),
        ("tr", "turkish"),
        ("nl", "dutch"),
        ("uk", "ukrainian"),
        ("th", "thai"),
        ("vi", "vietnamese"),
        ("id", "indonesian"),
    ] {
        assert_eq!(
            normalize_language(&standard.to_ascii_lowercase()),
            Some(standard)
        );
        assert_eq!(normalize_language(legacy), Some(standard));
    }
    assert_eq!(normalize_language(""), None);
    assert_eq!(normalize_language("xx"), None);
}

#[test]
fn omitted_scan_config_uses_defaults() {
    let file: FileConfig = toml::from_str(LIBRARY).unwrap();
    let libraries = decode_library_seeds(file.libraries).unwrap();
    let scan = &libraries[0].scan;
    assert_eq!(scan.mode, ScanMode::Auto);
    assert_eq!(scan.max_depth, 5);
    assert!(!scan.use_standard_package_layout);
}

#[test]
fn complete_scan_config_round_trips() {
    let contents = format!(
        r#"{LIBRARY}
[libraries.scan]
mode = "fixed_depth"
depth = 2
max_depth = 8
exclude_patterns = ["_tools"]
use_standard_package_layout = true
component_subdirs = ["本体"]
force_game_paths = ["Action/Game"]
force_category_paths = ["Action"]
"#
    );
    let file: FileConfig = toml::from_str(&contents).unwrap();
    assert_eq!(
        decode_library_seeds(file.libraries.clone()).unwrap()[0].scan,
        ScanConfig {
            mode: ScanMode::FixedDepth,
            depth: Some(2),
            max_depth: 8,
            include_archives: true,
            exclude_patterns: vec!["_tools".into()],
            use_standard_package_layout: true,
            component_subdirs: vec!["本体".into()],
            force_game_paths: vec!["Action/Game".into()],
            force_category_paths: vec!["Action".into()],
        }
    );
    let serialized = toml::to_string_pretty(&file).unwrap();
    let reparsed: FileConfig = toml::from_str(&serialized).unwrap();
    assert_eq!(reparsed.libraries, file.libraries);
}

#[test]
fn rejects_invalid_scan_depths_when_loading() {
    let dir = tempfile::tempdir().unwrap();
    for settings in [
        "mode = 'fixed_depth'",
        "mode = 'fixed_depth'\ndepth = 0",
        "mode = 'fixed_depth'\ndepth = 11",
        "max_depth = 0",
        "max_depth = 11",
    ] {
        let contents = format!("{LIBRARY}[libraries.scan]\n{settings}");
        assert!(
            matches!(
                load_file(write_config(&dir, &contents)),
                Err(ConfigError::InvalidScanConfig(_))
            ),
            "{settings}"
        );
    }
}

#[test]
fn rejects_invalid_forced_paths_in_both_fields() {
    for field in ["force_game_paths", "force_category_paths"] {
        for path in [
            "  ",
            " /Game ",
            r"\Game",
            "C:/Game",
            r"c:\Game",
            "C:Game",
            r"\\server\share",
            "//server/share",
            r"Genre\..\Game",
            "../Game",
        ] {
            let contents = format!("{field} = ['{path}']");
            let mut scan = toml::from_str(&contents).unwrap();
            assert!(
                matches!(
                    validate_scan_config("pc-main", &mut scan),
                    Err(ConfigError::InvalidScanConfig(message)) if message.contains(field)
                ),
                "{field}: {path:?}"
            );
        }
    }
}

#[test]
fn include_archives_defaults_and_round_trips() {
    let default: ScanConfig = toml::from_str("").unwrap();
    assert!(default.include_archives);
    assert!(ScanConfig::default().include_archives);

    let disabled: ScanConfig = toml::from_str("include_archives = false").unwrap();
    assert!(!disabled.include_archives);
    let serialized = toml::to_string(&disabled).unwrap();
    assert!(serialized.contains("include_archives = false"));
    assert_eq!(toml::from_str::<ScanConfig>(&serialized).unwrap(), disabled);
}

#[test]
fn normalizes_and_deduplicates_scan_lists() {
    let mut scan: ScanConfig = toml::from_str(
        r#"
force_game_paths = [' Action\Game\ ', 'action/game/', 'RPG/Other']
force_category_paths = [' Action\Sub/ ', 'action/sub', 'RPG/']
exclude_patterns = [' _Tools ', '', '_tools', ' ', '**/Cache']
component_subdirs = [' DLC ', ' ', 'dlc', ' 原始资源 ', '']
"#,
    )
    .unwrap();
    validate_scan_config("pc-main", &mut scan).unwrap();
    assert_eq!(scan.force_game_paths, ["Action/Game", "RPG/Other"]);
    assert_eq!(scan.force_category_paths, ["Action/Sub", "RPG"]);
    assert_eq!(scan.exclude_patterns, ["_Tools", "**/Cache"]);
    assert_eq!(scan.component_subdirs, ["DLC", "原始资源"]);
}

#[test]
fn c1_loads_multiple_libraries_relative_to_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_config(
        &dir,
        &format!(
            r#"
listen = "127.0.0.1:9000"
data_dir = "app-data"
admin_token = "token"
{LIBRARY}
[[libraries]]
id = "2_indie"
name = "独立游戏"
paths = ["indie"]
"#
        ),
    );
    let config = load_file(path.clone()).unwrap();
    assert_eq!(config.source, ConfigSource::File(path));
    assert_eq!(config.data_dir, dir.path().join("app-data"));
    let libraries = config.seed_libraries().unwrap();
    assert_eq!(libraries.len(), 2);
    assert_eq!(
        libraries[0].paths,
        [dir.path().join("games"), dir.path().join("other")]
    );
    assert_eq!(libraries[1].id, "2_indie");
    assert_eq!(libraries[1].paths, [dir.path().join("indie")]);
    assert_eq!(config.listen, SocketAddr::from(([127, 0, 0, 1], 9000)));
    assert_eq!(config.admin_token.as_deref(), Some("token"));
}

#[test]
fn c2_cli_env_toml_and_defaults() {
    const CHILD: &str = "ARCADOCK_TEST_C2_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("config")).unwrap();
        fs::write(
                dir.path().join("config/arcadock.toml"),
                format!("listen = \"127.0.0.1:9001\"\ndata_dir = \"file-data\"\nadmin_token = \"file\"\n{LIBRARY}"),
            )
            .unwrap();
        for env_listen in ["127.0.0.1:9002", "   "] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "config::tests::c2_cli_env_toml_and_defaults"])
                .current_dir(dir.path())
                .env(CHILD, env_listen)
                .env("ARCADOCK_CONFIG", "config/arcadock.toml")
                .env("ARCADOCK_REPO_DIR", "   ")
                .env("ARCADOCK_DATA_DIR", "env-data")
                .env("ARCADOCK_LISTEN", env_listen)
                .env("ARCADOCK_ADMIN_TOKEN", "env")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    }

    let cwd = std::env::current_dir().unwrap();
    let env = load_from_cli(CliArgs::try_parse_from(["arcadock"]).unwrap()).unwrap();
    let port = if std::env::var(CHILD).unwrap().trim().is_empty() {
        9001
    } else {
        9002
    };
    assert_eq!(env.listen.port(), port);
    assert_eq!(env.data_dir, cwd.join("env-data"));
    assert_eq!(env.admin_token.as_deref(), Some("env"));
    assert_eq!(
        env.source,
        ConfigSource::File(cwd.join("config/arcadock.toml"))
    );

    let cli = CliArgs::try_parse_from([
        "arcadock",
        "--listen",
        "127.0.0.1:9003",
        "--data-dir",
        "cli-data",
        "--admin-token",
        "cli",
    ])
    .unwrap();
    let cli = load_from_cli(cli).unwrap();
    assert_eq!(cli.listen.port(), 9003);
    assert_eq!(cli.data_dir, cwd.join("cli-data"));
    assert_eq!(cli.admin_token.as_deref(), Some("cli"));

    let ConfigSource::File(path) = env.source else {
        panic!("expected a file configuration");
    };
    let file = load_file(path).unwrap();
    assert_eq!(file.listen.port(), 9001);
    assert_eq!(file.data_dir, cwd.join("config/file-data"));
    assert_eq!(file.admin_token.as_deref(), Some("file"));

    let defaults = load_from_cli(CliArgs {
        repo_dir: Some("games".into()),
        ..CliArgs::default()
    })
    .unwrap();
    assert_eq!(defaults.listen, SocketAddr::from(([0, 0, 0, 0], 8080)));
    assert_eq!(defaults.data_dir, cwd.join("data"));
    assert_eq!(defaults.admin_token, None);
}

#[test]
fn c3_shortcut_synthesizes_a_library() {
    let config = load_from_cli(CliArgs {
        repo_dir: Some("repo".into()),
        ..CliArgs::default()
    })
    .unwrap();
    let path = std::env::current_dir().unwrap().join("repo");
    assert_eq!(config.source, ConfigSource::SingleRepo(path.clone()));
    assert_eq!(
        config.seed_libraries().unwrap(),
        [LibraryConfig {
            content_type: Default::default(),
            platform: None,
            slug: Some("游戏库".into()),
            id: "default".into(),
            name: "游戏库".into(),
            paths: vec![path],
            scan: ScanConfig::default(),
            scraper: ScraperConfig::default(),
        }]
    );
}

#[test]
fn c4_source_is_required_and_exclusive() {
    assert!(matches!(
        load_from_cli(CliArgs::default()),
        Err(ConfigError::MissingSource)
    ));
    assert!(matches!(
        load_from_cli(CliArgs {
            config: Some("missing.toml".into()),
            repo_dir: Some("repo".into()),
            ..CliArgs::default()
        }),
        Err(ConfigError::ConflictingSource)
    ));
}

#[test]
fn c5_rejects_invalid_libraries_and_unknown_fields() {
    let dir = tempfile::tempdir().unwrap();
    let load = |contents: &str| load_file(write_config(&dir, contents));
    assert!(matches!(load(""), Err(ConfigError::MissingLibraries)));
    for id in ["", "PC", "a b", "a!", "-pc", "_pc", "游戏"] {
        let contents = LIBRARY.replace("pc-main", id);
        assert!(
            matches!(load(&contents), Err(ConfigError::InvalidLibraryId(value)) if value == id)
        );
    }
    assert!(matches!(
        load(&format!("{LIBRARY}{LIBRARY}")),
        Err(ConfigError::DuplicateLibraryId(_))
    ));
    assert!(matches!(
        load(&LIBRARY.replace("\"PC\"", "\"  \"")),
        Err(ConfigError::EmptyLibraryName(_))
    ));
    assert!(matches!(
        load(&LIBRARY.replace("\"games\", \"other\", \"games\"", "")),
        Err(ConfigError::EmptyLibraryPaths(_))
    ));
    assert!(matches!(
        load(&LIBRARY.replace("\"other\"", "\"  \"")),
        Err(ConfigError::BlankLibraryPath(_))
    ));
    for contents in [
        format!("extra = true\n{LIBRARY}"),
        format!("{LIBRARY}extra = true"),
    ] {
        assert!(matches!(load(&contents), Err(ConfigError::ParseFile(..))));
    }
}

#[test]
fn c6_blank_values_are_unset() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_config(
        &dir,
        &format!("admin_token = \"   \"\ndata_dir = \"   \"\nlisten = \"   \"\n{LIBRARY}"),
    );
    let config = load_from_cli(CliArgs {
        config: Some(path),
        repo_dir: Some("  ".into()),
        admin_token: Some(" \t".into()),
        data_dir: Some("  ".into()),
        listen: Some("  ".into()),
        command: None,
    })
    .unwrap();
    assert_eq!(config.admin_token, None);
    assert_eq!(config.listen, SocketAddr::from(([0, 0, 0, 0], 8080)));
    assert_eq!(
        config.data_dir,
        std::env::current_dir().unwrap().join("data")
    );
}

#[test]
fn parse_errors_do_not_display_admin_token() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_config(&dir, "admin_token = 'fixture-secret' junk");
    let error = read_raw_config_file(&path).err().unwrap();
    for message in [
        error.to_string(),
        error.public_message(),
        format!("{error:?}"),
    ] {
        assert!(!message.contains("fixture-secret"));
    }
}

#[test]
fn parses_read_only_inspect_arguments() {
    let cli = CliArgs::try_parse_from([
        "arcadock",
        "inspect",
        "scan",
        "--config",
        "test.toml",
        "--library",
        "gal",
        "--limit",
        "0",
        "--use-standard-layout",
    ])
    .unwrap();
    let Some(Command::Inspect {
        action: InspectAction::Scan(args),
    }) = cli.command
    else {
        panic!("expected inspect scan");
    };
    assert_eq!(args.config, Path::new("test.toml"));
    assert_eq!(args.library, "gal");
    assert_eq!(args.limit, 0);
    assert!(args.use_standard_layout);

    for online in [false, true] {
        let mut argv = vec![
            "arcadock",
            "inspect",
            "scrape",
            "--config",
            "test.toml",
            "--library",
            "gal",
        ];
        if online {
            argv.push("--online");
        }
        let Some(Command::Inspect {
            action:
                InspectAction::Scrape {
                    args,
                    online: parsed,
                },
        }) = CliArgs::try_parse_from(argv).unwrap().command
        else {
            panic!("expected inspect scrape");
        };
        assert_eq!(parsed, online);
        assert_eq!(args.limit, 20);
        assert!(!args.use_standard_layout);
    }
    assert!(CliArgs::try_parse_from(["arcadock", "inspect", "scan", "--library", "gal"]).is_err());
}
