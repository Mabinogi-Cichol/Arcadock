use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use super::{load_from_cli, AppConfig, LibraryConfig};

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
