use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::net::{AddrParseError, SocketAddr};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

mod cli;
mod language;
mod validation;

#[allow(unused_imports)] // Preserve the config::InspectArgs path.
pub use cli::InspectArgs;
pub use cli::{load_inspect_library, CliArgs, Command, InspectAction};
pub(crate) use language::{metadata_languages, normalize_fallback_language};
pub use language::{
    normalize_language, DEFAULT_METADATA_FALLBACK_LANGUAGE, DEFAULT_METADATA_LANGUAGE,
};
pub use validation::{assign_library_slugs, generate_library_slug, validate_scan_config};
pub(crate) use validation::{normalize_library_platform, valid_config_id, validate_scraper_config};

use validation::{path_is_blank, validate_libraries};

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

#[cfg(test)]
mod tests;
