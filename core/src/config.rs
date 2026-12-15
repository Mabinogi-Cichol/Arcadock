use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::net::{AddrParseError, SocketAddr};
use std::path::{Path, PathBuf};

use clap::Parser;
use serde::{Deserialize, Deserializer};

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
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default, deserialize_with = "deserialize_listen")]
    listen: Option<SocketAddr>,
    data_dir: Option<PathBuf>,
    admin_token: Option<String>,
    #[serde(default)]
    libraries: Vec<LibraryConfig>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LibraryConfig {
    pub id: String,
    pub name: String,
    pub paths: Vec<PathBuf>,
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
    pub libraries: Vec<LibraryConfig>,
}

#[derive(Debug)]
pub enum ConfigError {
    MissingSource,
    ConflictingSource,
    CurrentDirectory(io::Error),
    ReadFile(PathBuf, io::Error),
    ParseFile(PathBuf, Box<toml::de::Error>),
    InvalidListen(AddrParseError),
    MissingLibraries,
    InvalidLibraryId(String),
    DuplicateLibraryId(String),
    EmptyLibraryName(String),
    EmptyLibraryPaths(String),
    BlankLibraryPath(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSource => write!(f, "specify --config or --repo-dir"),
            Self::ConflictingSource => write!(f, "--config and --repo-dir are mutually exclusive"),
            Self::CurrentDirectory(error) => write!(f, "cannot get working directory: {error}"),
            Self::ReadFile(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Self::ParseFile(path, error) => {
                write!(f, "invalid TOML in {}: {error}", path.display())
            }
            Self::InvalidListen(error) => write!(f, "invalid listen address: {error}"),
            Self::MissingLibraries => write!(f, "at least one library is required"),
            Self::InvalidLibraryId(id) => write!(f, "invalid library ID {id:?}"),
            Self::DuplicateLibraryId(id) => write!(f, "duplicate library ID {id:?}"),
            Self::EmptyLibraryName(id) => write!(f, "library {id:?} has a blank name"),
            Self::EmptyLibraryPaths(id) => write!(f, "library {id:?} has no paths"),
            Self::BlankLibraryPath(id) => write!(f, "library {id:?} has a blank path"),
        }
    }
}

impl ConfigError {
    pub fn public_message(&self) -> String {
        match self {
            // TOML diagnostics can include the original line, including an admin token.
            Self::ParseFile(path, error) => {
                let position = error
                    .span()
                    .map_or(String::new(), |span| format!(" at byte {}", span.start));
                format!("invalid TOML in {}{position}", path.display())
            }
            _ => self.to_string(),
        }
    }
}

impl Error for ConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CurrentDirectory(error) | Self::ReadFile(_, error) => Some(error),
            Self::ParseFile(_, error) => Some(error.as_ref()),
            Self::InvalidListen(error) => Some(error),
            _ => None,
        }
    }
}

fn deserialize_listen<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SocketAddr>, D::Error> {
    parse_listen(Option::<String>::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

fn parse_listen(value: Option<String>) -> Result<Option<SocketAddr>, AddrParseError> {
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
    let (source, file) = match (config, repo_dir) {
        (Some(config), None) => {
            let path = cwd.join(config);
            let file = read_config_file(&path)?;
            (ConfigSource::File(path), file)
        }
        (None, Some(repo_dir)) => {
            let path = cwd.join(repo_dir);
            let file = FileConfig {
                libraries: single_library(&path),
                ..FileConfig::default()
            };
            (ConfigSource::SingleRepo(path), file)
        }
        (Some(_), Some(_)) => return Err(ConfigError::ConflictingSource),
        (None, None) => return Err(ConfigError::MissingSource),
    };

    Ok(AppConfig {
        source,
        listen: parse_listen(cli.listen)
            .map_err(ConfigError::InvalidListen)?
            .or(file.listen)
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
        libraries: file.libraries,
    })
}

impl AppConfig {
    pub fn reload_libraries(&self) -> Result<Vec<LibraryConfig>, ConfigError> {
        match &self.source {
            ConfigSource::File(path) => Ok(read_config_file(path)?.libraries),
            ConfigSource::SingleRepo(path) => Ok(single_library(path)),
        }
    }
}

fn single_library(path: &Path) -> Vec<LibraryConfig> {
    vec![LibraryConfig {
        id: "default".into(),
        name: "游戏库".into(),
        paths: vec![path.to_path_buf()],
    }]
}

fn read_config_file(path: &Path) -> Result<FileConfig, ConfigError> {
    let contents =
        fs::read_to_string(path).map_err(|error| ConfigError::ReadFile(path.into(), error))?;
    let mut file: FileConfig = toml::from_str(&contents)
        .map_err(|error| ConfigError::ParseFile(path.into(), Box::new(error)))?;
    validate_libraries(&mut file.libraries)?;

    let base = path
        .parent()
        .expect("absolute config file path has a parent");
    for library in &mut file.libraries {
        for library_path in &mut library.paths {
            *library_path = base.join(&*library_path);
        }
    }
    file.data_dir = file
        .data_dir
        .filter(|path| !path_is_blank(path))
        .map(|path| base.join(path));
    file.admin_token = file.admin_token.filter(|token| !token.trim().is_empty());
    Ok(file)
}

fn validate_libraries(libraries: &mut [LibraryConfig]) -> Result<(), ConfigError> {
    if libraries.is_empty() {
        return Err(ConfigError::MissingLibraries);
    }
    let mut ids = HashSet::new();
    for library in libraries {
        let mut id = library.id.bytes();
        let is_alphanumeric = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        if !id.next().is_some_and(is_alphanumeric)
            || !id.all(|b| is_alphanumeric(b) || matches!(b, b'_' | b'-'))
        {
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
        let mut paths = HashSet::new();
        library.paths.retain(|path| {
            let unique = paths.insert(path.as_os_str().to_os_string());
            if !unique {
                tracing::warn!(library_id = %library.id, path = %path.display(), "duplicate library path");
            }
            unique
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

    fn load_file(path: PathBuf) -> Result<AppConfig, ConfigError> {
        load_from_cli(CliArgs {
            config: Some(path),
            ..CliArgs::default()
        })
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
        assert_eq!(config.libraries.len(), 2);
        assert_eq!(
            config.libraries[0].paths,
            [dir.path().join("games"), dir.path().join("other")]
        );
        assert_eq!(config.libraries[1].id, "2_indie");
        assert_eq!(config.libraries[1].paths, [dir.path().join("indie")]);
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
            config.libraries,
            [LibraryConfig {
                id: "default".into(),
                name: "游戏库".into(),
                paths: vec![path],
            }]
        );
        assert_eq!(config.reload_libraries().unwrap(), config.libraries);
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
    fn c7_reloads_libraries_and_reports_invalid_toml() {
        let dir = tempfile::tempdir().unwrap();
        let config = load_file(write_config(&dir, LIBRARY)).unwrap();
        write_config(
            &dir,
            &LIBRARY
                .replace("pc-main", "indie")
                .replace("games", "indie"),
        );
        let libraries = config.reload_libraries().unwrap();
        assert_eq!(libraries[0].id, "indie");
        assert_eq!(libraries[0].paths[0], dir.path().join("indie"));
        assert_eq!(config.libraries[0].id, "pc-main");
        write_config(&dir, "[[");
        assert!(matches!(
            config.reload_libraries(),
            Err(ConfigError::ParseFile(..))
        ));
    }
}
