mod api;
mod catalog;
mod config;
mod distribution;
mod embed;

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
    let catalog = catalog::scan(&config.libraries, &config.data_dir);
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
        library_count = catalog.libraries.len(),
        game_count = catalog.games.len(),
        duration_ms = catalog.duration_ms,
        scan_error_count = catalog.scan_errors.len(),
        admin_rescan_enabled = config.admin_token.is_some(),
        "Arcadock started"
    );
    let app = build_app(AppState::new(config, catalog));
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
