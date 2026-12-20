mod api;
mod auth;
mod catalog;
mod config;
mod db;
mod distribution;
mod embed;
mod plugin;

use std::process::ExitCode;
use std::sync::Arc;

use axum::routing::any;
use axum::Router;
use clap::Parser;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;
use tracing_subscriber::EnvFilter;

use crate::api::AppState;
use crate::config::{CliArgs, ConfigSource};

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

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("arcadock=info,tower_http=info")),
        )
        .init();

    let config = match config::load_from_cli(CliArgs::parse()) {
        Ok(config) => Arc::new(config),
        Err(error) => {
            eprintln!("{}", error.public_message());
            return ExitCode::FAILURE;
        }
    };
    let auth = match auth::AuthStore::load(&config.data_dir) {
        Ok(store) => Arc::new(store),
        Err(error) => {
            eprintln!("failed to load auth store: {error}");
            return ExitCode::FAILURE;
        }
    };
    if config
        .admin_token
        .as_deref()
        .is_some_and(|token| !token.trim().is_empty())
    {
        tracing::warn!(
            "admin_token is deprecated; migrate to local admin accounts (bearer token remains temporarily active for headless automation)"
        );
    }
    let catalog = catalog::empty_from_config(&config.libraries, &config.data_dir);
    let state = AppState::new(config.clone(), catalog, auth);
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
        library_count = config.libraries.len(),
        admin_rescan_enabled = config.admin_token.is_some(),
        "Arcadock started (background initial scan queued)"
    );

    // Run initial library scans in the background so HTTP startup is never blocked by slow NAS paths.
    let initial_libs = config.libraries.clone();
    for lib in &initial_libs {
        state.start_scanning_library(&lib.id);
    }
    let scan_state = state.clone();
    tokio::spawn(async move {
        for lib in initial_libs {
            let id = lib.id.clone();
            tracing::info!(library_id = %id, name = %lib.name, "scanning library");
            let started = std::time::Instant::now();
            let scanned_at = catalog::format_utc(std::time::SystemTime::now());
            let data_dir = scan_state.config.data_dir.clone();
            let scan_lib = lib.clone();
            let result = tokio::task::spawn_blocking(move || {
                catalog::scan_single_library(&scan_lib, &data_dir)
            })
            .await;
            match result {
                Ok((snapshot, new_games, new_errors)) => {
                    let duration_ms =
                        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    let game_count = snapshot.game_count;
                    let error_count = snapshot.error_count;
                    let mut catalog = scan_state
                        .catalog
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if catalog.libraries.iter().any(|existing| existing.id == id) {
                        catalog.replace_library(
                            &id,
                            snapshot,
                            new_games,
                            new_errors,
                            scanned_at,
                            duration_ms,
                        );
                    }
                    drop(catalog);
                    scan_state.scrape_jobs.start_auto_scrape_if_needed(
                        &scan_state.scraper,
                        &id,
                        &lib.scraper,
                        true,
                    );
                    tracing::info!(
                        library_id = %id,
                        game_count,
                        error_count,
                        duration_ms,
                        "library scan finished"
                    );
                }
                Err(error) => {
                    tracing::error!(library_id = %id, %error, "library scan task failed");
                }
            }
            scan_state.finish_scanning_library(&id);
        }
    });

    let app = build_app(state);
    if let Err(error) = axum::serve(listener, app)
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
