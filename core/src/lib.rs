mod api;
mod auth;
mod catalog;
mod config;
mod db;
mod distribution;
mod embed;
mod plugin;
mod util;

use std::collections::HashSet;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use axum::routing::any;
use axum::Router;
use clap::Parser;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;
use tracing_subscriber::EnvFilter;

pub use crate::api::AppState;
use crate::config::{Command, InspectAction};
use crate::db::DbError;
#[doc(hidden)]
pub use crate::{
    catalog::{
        compute_item_id, find_platform, infer_platform_from_dir, infer_platform_from_ext,
        normalize_path, platforms,
    },
    config::{
        load_from_cli, AppConfig, CliArgs, ConfigSource, LibraryConfig, LibraryContentType,
        ScanConfig, ScanMode, ScraperConfig,
    },
    db::Db,
};

pub fn build_app(state: AppState) -> Router {
    api::api_router(state)
        .route("/api", any(api::api_not_found))
        .route("/api/", any(api::api_not_found))
        .route("/api/{*rest}", any(api::api_not_found))
        .fallback_service(embed::web_router())
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
}

pub fn load_index(
    config: &AppConfig,
) -> Result<(Db, catalog::Catalog, Vec<String>), Box<dyn std::error::Error + Send + Sync>> {
    let db = Db::open(&config.data_dir.join("arcadock.db"))?;
    let now = util::format_utc(std::time::SystemTime::now());
    if !db.libraries_seeded()? {
        db.seed_libraries(&config.seed_libraries()?, &now)?;
    }
    if let ConfigSource::SingleRepo(path) = &config.source {
        match db.get_library("default")? {
            Some(mut library) if library.config.paths.as_slice() != [path.as_path()] => {
                library.config.paths = vec![path.clone()];
                db.update_library_config(&library.config, true, &now)?;
            }
            None => {
                let reserved: HashSet<_> = db
                    .list_libraries()?
                    .into_iter()
                    .flat_map(|library| [library.config.slug().to_owned(), library.config.id])
                    .collect();
                let mut library = config::single_library(path);
                library.slug = Some(config::generate_library_slug(
                    &library.name,
                    &library.id,
                    &reserved,
                ));
                db.insert_library(&library, &now)?;
            }
            Some(_) => {}
        }
    }
    let libraries = db.list_libraries()?;
    let pending = libraries
        .iter()
        .filter(|library| library.scan.last_scanned_at.is_none())
        .map(|library| library.config.id.clone())
        .collect();
    let catalog = catalog::from_storage(
        &libraries,
        db.list_games(None)?,
        db.list_scan_errors(None)?,
        &config.data_dir,
    );
    Ok((db, catalog, pending))
}

async fn inspect(action: InspectAction) -> Result<(), String> {
    let args = match &action {
        InspectAction::Scan(args) | InspectAction::Scrape { args, .. } => args,
    };
    let (config, library) = config::load_inspect_library(args)?;
    let output = match action {
        InspectAction::Scan(args) => catalog::inspect_scan(&library, args.limit),
        InspectAction::Scrape { args, online } => {
            plugin::inspect_scrape(&config.data_dir, &library, args.limit, online)
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &output).map_err(|error| error.to_string())?;
    writeln!(stdout).map_err(|error| error.to_string())?;
    Ok(())
}

pub async fn run() -> ExitCode {
    let mut cli = CliArgs::parse();
    if let Some(Command::Inspect { action }) = cli.command.take() {
        return match inspect(action).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("arcadock=info,tower_http=info")),
        )
        .init();

    let config = match config::load_from_cli(cli) {
        Ok(config) => Arc::new(config),
        Err(error) => {
            eprintln!("{}", error.public_message());
            return ExitCode::FAILURE;
        }
    };
    let index_config = config.clone();
    let (state, pending_scans) = match tokio::task::spawn_blocking(move || {
        let (db, catalog, pending_scans) = load_index(&index_config)?;
        AppState::new(index_config, catalog, db).map(|state| (state, pending_scans))
    })
    .await
    {
        Ok(Ok(index)) => index,
        Ok(Err(error)) => {
            eprintln!("failed to load application state: {error}");
            if matches!(error.downcast_ref::<DbError>(), Some(DbError::Open { .. })) {
                eprintln!("Back up or remove arcadock.db, then restart Arcadock to rebuild the index by scanning the libraries.");
            }
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("application state initialization task failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let library_count = state
        .catalog
        .read()
        .expect("catalog lock poisoned")
        .libraries
        .len();
    if config
        .admin_token
        .as_deref()
        .is_some_and(|token| !token.trim().is_empty())
    {
        tracing::warn!(
            "admin_token is deprecated; migrate to local admin accounts (bearer token remains temporarily active for headless automation)"
        );
    }
    state.scraper.initialize().await;
    let listener = match tokio::net::TcpListener::bind(config.listen).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(listen = %config.listen, %error, "cannot bind server");
            return ExitCode::FAILURE;
        }
    };
    tracing::info!(
        listen = %config.listen,
        data_dir = %config.data_dir.display(),
        config_mode = match config.source {
            ConfigSource::File(_) => "file",
            ConfigSource::SingleRepo(_) => "single_repo",
        },
        library_count,
        pending_scan_count = pending_scans.len(),
        admin_rescan_enabled = config.admin_token.is_some(),
        "Arcadock started"
    );
    state.spawn_library_scans(pending_scans);

    let app = build_app(state);
    if let Err(error) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    {
        tracing::error!(%error, "server failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("cannot install Ctrl+C handler");
    };

    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate =
            signal(SignalKind::terminate()).expect("cannot install SIGTERM handler");
        tokio::select! {
            () = ctrl_c => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
        let mut close = ctrl_close().expect("cannot install Ctrl+Close handler");
        let mut break_sig = ctrl_break().expect("cannot install Ctrl+Break handler");
        let mut shutdown = ctrl_shutdown().expect("cannot install Ctrl+Shutdown handler");
        tokio::select! {
            () = ctrl_c => {}
            _ = close.recv() => {}
            _ = break_sig.recv() => {}
            _ = shutdown.recv() => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    ctrl_c.await;

    tracing::info!("shutting down...");
}
