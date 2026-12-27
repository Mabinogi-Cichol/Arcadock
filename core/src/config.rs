use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::net::{AddrParseError, SocketAddr};
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Parser, Default)]
pub struct CliArgs {
    #[arg(long, env = "ARCADOCK_CONFIG")]
    pub config: Option<PathBuf>,
    #[arg(long, env = "ARCADOCK_REPO_DIR")]
    pub repo_dir: Option<PathBuf>,
    #[arg(long, env = "ARCADOCK_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    #[arg(long, env = "ARCADOCK_LISTEN")]
    pub listen: Option<String>,
    #[arg(long, env = "ARCADOCK_ADMIN_TOKEN", hide_env_values = true)]
    pub admin_token: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Inspect a library from its TOML configuration without opening the database.
    Inspect {
        #[command(subcommand)]
        action: InspectAction,
    },
}

#[derive(Subcommand)]
pub enum InspectAction {
    /// Preview discovered games and their package components.
    Scan(InspectArgs),
    /// Preview scraper queries and optionally run provider searches.
    Scrape {
        #[command(flatten)]
        args: InspectArgs,
        #[arg(long)]
        online: bool,
    },
}

#[derive(Args)]
pub struct InspectArgs {
    #[arg(long)]
    pub config: PathBuf,
    #[arg(long)]
    pub library: String,
    /// Maximum number of entries to display or search online.
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
    #[arg(long)]
    pub use_standard_layout: bool,
}

pub fn load_inspect_library(args: &InspectArgs) -> Result<(AppConfig, LibraryConfig), String> {
    let config = load_from_cli(CliArgs {
        config: Some(args.config.clone()),
        ..CliArgs::default()
    })
    .map_err(|error| error.public_message())?;
    let mut library = config
        .seed_libraries()
        .map_err(|error| error.public_message())?
        .into_iter()
        .find(|library| library.id == args.library)
        .ok_or_else(|| format!("unknown library {:?} in TOML", args.library))?;
    if args.use_standard_layout {
        library.scan.use_standard_package_layout = true;
    }
    Ok((config, library))
}

#[cfg(test)]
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

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: Option<String>,
    data_dir: Option<PathBuf>,
    admin_token: Option<String>,
    libraries: Option<toml::Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryContentType {
    #[default]
    Pc,
    Rom,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LibraryConfig {
    pub id: String,
    pub slug: Option<String>,
    pub name: String,
    pub paths: Vec<PathBuf>,
    #[serde(default)]
    pub content_type: LibraryContentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default)]
    pub scan: ScanConfig,
    #[serde(default)]
    pub scraper: ScraperConfig,
}

impl LibraryConfig {
    pub fn slug(&self) -> &str {
        self.slug
            .as_deref()
            .filter(|slug| !slug.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn matches_key(&self, key: &str) -> bool {
        self.id == key || self.slug() == key
    }
}

pub const DEFAULT_METADATA_LANGUAGE: &str = "zh-Hans";
pub const DEFAULT_METADATA_FALLBACK_LANGUAGE: &str = "en";

const METADATA_LANGUAGES: &[(&str, &[&str])] = &[
    ("zh-Hans", &["schinese", "zh-cn"]),
    ("zh-Hant", &["tchinese", "zh-tw", "zh-hk"]),
    ("en", &["english"]),
    ("ja", &["japanese"]),
    ("ko", &["koreana", "korean"]),
    ("de", &["german"]),
    ("fr", &["french"]),
    ("es", &["spanish"]),
    ("es-419", &["latam"]),
    ("ru", &["russian"]),
    ("pt-BR", &["brazilian"]),
    ("pt", &["portuguese"]),
    ("it", &["italian"]),
    ("pl", &["polish"]),
    ("tr", &["turkish"]),
    ("nl", &["dutch"]),
    ("uk", &["ukrainian"]),
    ("th", &["thai"]),
    ("vi", &["vietnamese"]),
    ("id", &["indonesian"]),
];

pub(crate) fn metadata_languages() -> impl Iterator<Item = &'static str> {
    METADATA_LANGUAGES.iter().map(|&(language, _)| language)
}

pub fn normalize_language(value: &str) -> Option<&'static str> {
    let value = value.trim();
    METADATA_LANGUAGES.iter().find_map(|&(language, aliases)| {
        (language.eq_ignore_ascii_case(value)
            || aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(value)))
        .then_some(language)
    })
}

pub(crate) fn normalize_fallback_language(value: &str) -> Option<&'static str> {
    if value.is_empty() {
        Some("")
    } else {
        normalize_language(value)
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SystemSettings {
    pub metadata_language: String,
    pub metadata_fallback_language: String,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            metadata_language: DEFAULT_METADATA_LANGUAGE.into(),
            metadata_fallback_language: DEFAULT_METADATA_FALLBACK_LANGUAGE.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrapeMode {
    #[default]
    FillMissing,
    ReplaceAll,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScraperConfig {
    pub enabled: bool,
    pub providers: Vec<String>,
    pub default_mode: ScrapeMode,
    #[serde(deserialize_with = "deserialize_metadata_language")]
    pub language: Option<String>,
    #[serde(deserialize_with = "deserialize_metadata_language")]
    pub fallback_language: Option<String>,
}

fn deserialize_metadata_language<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?
        .map(|value| normalize_language(&value).map_or(value, str::to_owned)))
}

pub(crate) const DEFAULT_SCRAPER_PROVIDERS: &[&str] = &["steam", "vndb"];

impl Default for ScraperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            providers: DEFAULT_SCRAPER_PROVIDERS
                .iter()
                .map(|&id| id.into())
                .collect(),
            default_mode: ScrapeMode::FillMissing,
            language: None,
            fallback_language: None,
        }
    }
}

impl ScraperConfig {
    pub fn inherit_languages(&mut self, settings: SystemSettings) {
        self.language.get_or_insert(settings.metadata_language);
        self.fallback_language
            .get_or_insert(settings.metadata_fallback_language);
    }

    pub fn languages(&self) -> Vec<String> {
        let primary = self
            .language
            .as_deref()
            .unwrap_or(DEFAULT_METADATA_LANGUAGE);
        let primary = normalize_language(primary).unwrap_or(primary);
        let fallback = self
            .fallback_language
            .as_deref()
            .unwrap_or(DEFAULT_METADATA_FALLBACK_LANGUAGE);
        let mut languages = vec![primary.to_owned()];
        if let Some(fallback) = normalize_language(fallback).filter(|fallback| *fallback != primary)
        {
            languages.push(fallback.to_owned());
        }
        languages
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode {
    #[default]
    Auto,
    Flat,
    FixedDepth,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScanConfig {
    pub mode: ScanMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<u8>,
    pub max_depth: u8,
    #[serde(default = "default_include_archives")]
    pub include_archives: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_patterns: Vec<String>,
    pub use_standard_package_layout: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub component_subdirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub force_game_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub force_category_paths: Vec<String>,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            mode: ScanMode::Auto,
            depth: None,
            max_depth: 5,
            include_archives: true,
            exclude_patterns: Vec::new(),
            use_standard_package_layout: false,
            component_subdirs: Vec::new(),
            force_game_paths: Vec::new(),
            force_category_paths: Vec::new(),
        }
    }
}

fn default_include_archives() -> bool {
    true
}

fn dedup_library_paths(id: &str, paths: &mut Vec<PathBuf>) {
    let mut seen = HashSet::new();
    paths.retain(|path| {
        let unique = seen.insert(path.as_os_str().to_os_string());
        if !unique {
            tracing::warn!(library_id = %id, path = %path.display(), "duplicate library path");
        }
        unique
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    File(PathBuf),
    SingleRepo(PathBuf),
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub source: ConfigSource,
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    pub admin_token: Option<String>,
    library_seeds: Option<toml::Value>,
}

#[derive(Debug)]
pub enum ConfigError {
    MissingSource,
    ConflictingSource,
    CurrentDirectory(io::Error),
    ReadFile(PathBuf, io::Error),
    ParseFile(PathBuf, Option<usize>),
    InvalidListen(AddrParseError),
    MissingLibraries,
    InvalidLibraryId(String),
    DuplicateLibraryId(String),
    InvalidLibrarySlug(String),
    InvalidLibraryPlatform(String, String),
    EmptyLibraryName(String),
    EmptyLibraryPaths(String),
    BlankLibraryPath(String),
    InvalidScanConfig(String),
    InvalidScraperConfig(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSource => write!(f, "specify --config or --repo-dir"),
            Self::ConflictingSource => write!(f, "--config and --repo-dir are mutually exclusive"),
            Self::CurrentDirectory(error) => write!(f, "cannot get working directory: {error}"),
            Self::ReadFile(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Self::ParseFile(path, position) => {
                write!(f, "invalid TOML in {}", path.display())?;
                if let Some(position) = position {
                    write!(f, " at byte {position}")?;
                }
                Ok(())
            }
            Self::InvalidListen(error) => write!(f, "invalid listen address: {error}"),
            Self::MissingLibraries => write!(f, "at least one library is required"),
            Self::InvalidLibraryId(id) => write!(f, "invalid library ID {id:?}"),
            Self::DuplicateLibraryId(id) => write!(f, "duplicate library ID {id:?}"),
            Self::InvalidLibrarySlug(slug) => {
                write!(f, "invalid or conflicting library slug {slug:?}")
            }
            Self::InvalidLibraryPlatform(id, platform) => {
                write!(f, "library {id:?} has an invalid platform {platform:?}")
            }
            Self::EmptyLibraryName(id) => write!(f, "library {id:?} has a blank name"),
            Self::EmptyLibraryPaths(id) => write!(f, "library {id:?} has no paths"),
            Self::BlankLibraryPath(id) => write!(f, "library {id:?} has a blank path"),
            Self::InvalidScanConfig(message) | Self::InvalidScraperConfig(message) => {
                f.write_str(message)
            }
        }
    }
}

impl ConfigError {
    pub fn public_message(&self) -> String {
        self.to_string()
    }
}

impl Error for ConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CurrentDirectory(error) | Self::ReadFile(_, error) => Some(error),
            Self::InvalidListen(error) => Some(error),
            _ => None,
        }
    }
}

fn parse_listen(value: Option<&str>) -> Result<Option<SocketAddr>, AddrParseError> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.parse())
        .transpose()
}

fn path_is_blank(path: &Path) -> bool {
    path.as_os_str()
        .to_str()
        .is_some_and(|s| s.trim().is_empty())
}

pub fn load_from_cli(cli: CliArgs) -> Result<AppConfig, ConfigError> {
    let cwd = std::env::current_dir().map_err(ConfigError::CurrentDirectory)?;
    let config = cli.config.filter(|path| !path_is_blank(path));
    let repo_dir = cli.repo_dir.filter(|path| !path_is_blank(path));
    let (source, file, file_listen) = match (config, repo_dir) {
        (Some(config), None) => {
            let path = cwd.join(config);
            let (file, listen) = read_config_file(&path)?;
            (ConfigSource::File(path), file, listen)
        }
        (None, Some(repo_dir)) => {
            let path = cwd.join(repo_dir);
            (ConfigSource::SingleRepo(path), FileConfig::default(), None)
        }
        (Some(_), Some(_)) => return Err(ConfigError::ConflictingSource),
        (None, None) => return Err(ConfigError::MissingSource),
    };

    Ok(AppConfig {
        source,
        listen: parse_listen(cli.listen.as_deref())
            .map_err(ConfigError::InvalidListen)?
            .or(file_listen)
            .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 8080))),
        data_dir: cli
            .data_dir
            .filter(|path| !path_is_blank(path))
            .map(|path| cwd.join(path))
            .or(file.data_dir)
            .unwrap_or_else(|| cwd.join("data")),
        admin_token: cli
            .admin_token
            .filter(|token| !token.trim().is_empty())
            .or(file.admin_token),
        library_seeds: file.libraries,
    })
}

impl AppConfig {
    pub fn config_mode(&self) -> &'static str {
        match self.source {
            ConfigSource::File(_) => "file",
            ConfigSource::SingleRepo(_) => "single_repo",
        }
    }

    pub fn is_writable(&self) -> bool {
        matches!(self.source, ConfigSource::File(_))
    }

    pub(crate) fn resolve_library_path(&self, path: &Path) -> PathBuf {
        match &self.source {
            ConfigSource::File(config) => config_base(config).join(path),
            ConfigSource::SingleRepo(_) => path.to_path_buf(),
        }
    }

    pub fn seed_libraries(&self) -> Result<Vec<LibraryConfig>, ConfigError> {
        let mut libraries = match &self.source {
            ConfigSource::File(path) => decode_library_seeds(self.library_seeds.clone())
                .map_err(|_| ConfigError::ParseFile(path.clone(), None))?,
            ConfigSource::SingleRepo(path) => vec![single_library(path)],
        };
        self.prepare_libraries(&mut libraries)?;
        Ok(libraries)
    }

    pub fn prepare_libraries(&self, libraries: &mut [LibraryConfig]) -> Result<(), ConfigError> {
        validate_libraries(libraries)?;
        assign_library_slugs(libraries)?;
        for library in libraries {
            for path in &mut library.paths {
                *path = self.resolve_library_path(path);
            }
            dedup_library_paths(&library.id, &mut library.paths);
        }
        Ok(())
    }
}

pub(crate) fn single_library(path: &Path) -> LibraryConfig {
    LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "default".into(),
        name: "游戏库".into(),
        paths: vec![path.to_path_buf()],
        scan: ScanConfig::default(),
        scraper: ScraperConfig::default(),
    }
}

fn decode_library_seeds(value: Option<toml::Value>) -> Result<Vec<LibraryConfig>, toml::de::Error> {
    value.map_or_else(|| Ok(Vec::new()), toml::Value::try_into)
}

fn read_raw_config_file(path: &Path) -> Result<FileConfig, ConfigError> {
    let contents =
        fs::read_to_string(path).map_err(|error| ConfigError::ReadFile(path.into(), error))?;
    // TOML diagnostics can contain the source line with the admin token.
    toml::from_str(&contents)
        .map_err(|error| ConfigError::ParseFile(path.into(), error.span().map(|span| span.start)))
}

fn read_config_file(path: &Path) -> Result<(FileConfig, Option<SocketAddr>), ConfigError> {
    let mut file = read_raw_config_file(path)?;
    let listen = parse_listen(file.listen.as_deref()).map_err(ConfigError::InvalidListen)?;
    let base = config_base(path);
    file.data_dir = file
        .data_dir
        .filter(|path| !path_is_blank(path))
        .map(|path| base.join(path));
    file.admin_token = file.admin_token.filter(|token| !token.trim().is_empty());
    Ok((file, listen))
}

fn config_base(path: &Path) -> &Path {
    path.parent()
        .expect("absolute config file path has a parent")
}

pub(crate) fn valid_config_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    let alphanumeric = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    bytes.next().is_some_and(alphanumeric)
        && bytes.all(|b| alphanumeric(b) || matches!(b, b'_' | b'-'))
}

pub fn generate_library_slug(name: &str, id: &str, reserved: &HashSet<String>) -> String {
    let mut base = String::new();
    let mut separator = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if separator && !base.is_empty() {
                base.push('-');
            }
            base.push(ch);
            separator = false;
        } else {
            separator = true;
        }
    }
    if base.is_empty() {
        return id.to_owned();
    }
    if !crate::api::reserved_library_slug(&base) && (base == id || !reserved.contains(&base)) {
        return base;
    }
    (2..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|slug| slug == id || !reserved.contains(slug))
        .expect("finite set of reserved library keys")
}

pub fn assign_library_slugs(libraries: &mut [LibraryConfig]) -> Result<(), ConfigError> {
    let mut reserved: HashSet<_> = libraries.iter().map(|library| library.id.clone()).collect();
    for library in libraries.iter() {
        if let Some(slug) = library.slug.as_deref() {
            if (crate::api::reserved_library_slug(slug) && slug != library.id)
                || !slug.starts_with(char::is_alphanumeric)
                || !slug
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
                || (slug != library.id && !reserved.insert(slug.to_owned()))
            {
                return Err(ConfigError::InvalidLibrarySlug(slug.to_owned()));
            }
        }
    }
    for library in libraries
        .iter_mut()
        .filter(|library| library.slug.is_none())
    {
        let slug = generate_library_slug(&library.name, &library.id, &reserved);
        reserved.insert(slug.clone());
        library.slug = Some(slug);
    }
    Ok(())
}

fn validate_libraries(libraries: &mut [LibraryConfig]) -> Result<(), ConfigError> {
    if libraries.is_empty() {
        return Err(ConfigError::MissingLibraries);
    }
    let mut ids = HashSet::new();
    for library in libraries {
        if !valid_config_id(&library.id) {
            return Err(ConfigError::InvalidLibraryId(library.id.clone()));
        }
        if !ids.insert(&library.id) {
            return Err(ConfigError::DuplicateLibraryId(library.id.clone()));
        }
        if library.name.trim().is_empty() {
            return Err(ConfigError::EmptyLibraryName(library.id.clone()));
        }
        if library.paths.is_empty() {
            return Err(ConfigError::EmptyLibraryPaths(library.id.clone()));
        }
        if library.paths.iter().any(|path| path_is_blank(path)) {
            return Err(ConfigError::BlankLibraryPath(library.id.clone()));
        }
        normalize_library_platform(
            &library.id,
            &mut library.content_type,
            &mut library.platform,
        )?;
        validate_scan_config(&library.id, &mut library.scan)?;
        validate_scraper_config(&library.id, &mut library.scraper)?;
    }
    Ok(())
}

pub(crate) fn normalize_library_platform(
    library_id: &str,
    content_type: &mut LibraryContentType,
    platform: &mut Option<String>,
) -> Result<(), ConfigError> {
    *platform = platform
        .take()
        .map(|platform| platform.trim().to_ascii_lowercase())
        .filter(|platform| !platform.is_empty());
    match platform.as_deref() {
        Some("pc") => {
            *content_type = LibraryContentType::Pc;
            *platform = None;
        }
        Some(platform) if crate::catalog::valid_platform_id(platform) => {
            *content_type = LibraryContentType::Rom;
        }
        Some(platform) => {
            return Err(ConfigError::InvalidLibraryPlatform(
                library_id.into(),
                platform.into(),
            ));
        }
        None => {}
    }
    Ok(())
}

pub(crate) fn validate_scraper_config(
    library_id: &str,
    scraper: &mut ScraperConfig,
) -> Result<(), ConfigError> {
    let invalid = |message| {
        ConfigError::InvalidScraperConfig(format!("library {library_id:?} scraper: {message}"))
    };
    if scraper.providers.is_empty() {
        return Err(invalid("providers must not be empty".into()));
    }
    if let Some(id) = scraper.providers.iter().find(|id| !valid_config_id(id)) {
        return Err(invalid(format!("invalid provider ID {id:?}")));
    }
    if let Some(language) = &mut scraper.language {
        let value = language.trim();
        if value.is_empty() {
            return Err(invalid("language must not be blank".into()));
        }
        *language = normalize_language(value).unwrap_or(value).into();
    }
    if let Some(fallback) = &mut scraper.fallback_language {
        *fallback = normalize_fallback_language(fallback.trim())
            .ok_or_else(|| invalid("unsupported fallback_language".into()))?
            .into();
    }
    let mut seen = HashSet::new();
    scraper.providers.retain(|id| seen.insert(id.clone()));
    Ok(())
}

pub fn validate_scan_config(library_id: &str, scan: &mut ScanConfig) -> Result<(), ConfigError> {
    let invalid =
        |message| ConfigError::InvalidScanConfig(format!("library {library_id:?} scan: {message}"));
    if !(1..=10).contains(&scan.max_depth) {
        return Err(invalid("max_depth must be between 1 and 10".into()));
    }
    if scan.mode == ScanMode::FixedDepth
        && !scan.depth.is_some_and(|depth| (1..=10).contains(&depth))
    {
        return Err(invalid(
            "fixed_depth mode requires depth between 1 and 10".into(),
        ));
    }

    for (field, paths) in [
        ("force_game_paths", &mut scan.force_game_paths),
        ("force_category_paths", &mut scan.force_category_paths),
    ] {
        for path in paths.iter_mut() {
            let normalized = path.trim().replace('\\', "/");
            let has_drive_prefix = matches!(
                normalized.as_bytes(),
                [letter, b':', ..] if letter.is_ascii_alphabetic()
            );
            if normalized.is_empty()
                || normalized.starts_with('/')
                || has_drive_prefix
                || normalized.split('/').any(|part| part == "..")
            {
                return Err(invalid(format!(
                    "{field} entry {path:?} must be a nonempty relative path without '..' segments"
                )));
            }
            *path = normalized.trim_end_matches('/').into();
        }
        let mut seen = HashSet::new();
        paths.retain(|path| seen.insert(path.to_lowercase()));
    }

    for entries in [&mut scan.exclude_patterns, &mut scan.component_subdirs] {
        let mut seen = HashSet::new();
        entries.retain_mut(|entry| {
            let trimmed = entry.trim();
            if trimmed.is_empty() || !seen.insert(trimmed.to_lowercase()) {
                return false;
            }
            if trimmed.len() != entry.len() {
                *entry = trimmed.into();
            }
            true
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
            let mut libraries =
                [toml::from_str::<LibraryConfig>(&format!("{base}{extra}")).unwrap()];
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
}
