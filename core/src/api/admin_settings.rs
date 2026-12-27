use super::{json_response, ApiError, AppState};

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::response::Response;
use axum::Json;
use serde_json::json;

use crate::config::{self, normalize_fallback_language, normalize_language, SystemSettings};

pub(super) async fn health(State(state): State<AppState>) -> Response {
    json_response(json!({
        "status": "ok",
        "initialized": state.auth.is_initialized(),
    }))
}

pub(super) async fn admin_overview(State(state): State<AppState>) -> Response {
    let body = {
        let catalog = state.read_catalog();
        json!({
            "library_count": catalog.libraries.len(),
            "game_count": catalog.games.len(),
            "scanned_at": catalog.scanned_at,
            "etag": catalog.etag,
            "scan_errors": catalog.titled_scan_errors(&catalog.scan_errors),
            "config_mode": state.config.config_mode(),
            "config_writable": state.config.is_writable(),
            "data_dir": state.config.data_dir.to_string_lossy(),
            "legacy_token_configured": state.admin_digest.is_some(),
        })
    };
    json_response(body)
}

pub(super) async fn api_meta(State(state): State<AppState>) -> Response {
    let platforms: Vec<_> = crate::catalog::platforms()
        .iter()
        .map(|platform| {
            json!({
                "id": platform.id,
                "name": platform.name,
                "short_name": platform.short_name,
                "family": platform.family,
            })
        })
        .collect();
    json_response(json!({
        "languages": config::metadata_languages().collect::<Vec<_>>(),
        "platforms": platforms,
        "default_plugins": config::DEFAULT_SCRAPER_PROVIDERS,
        "plugins": state.scraper.plugin_capabilities(),
    }))
}

pub(super) async fn admin_get_settings(
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let settings = tokio::task::spawn_blocking(move || state.db.system_settings())
        .await
        .map_err(|_| ApiError::Internal)??;
    Ok(json_response(json!(settings)))
}

pub(super) async fn admin_update_settings(
    State(state): State<AppState>,
    payload: Result<Json<SystemSettings>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) =
        payload.map_err(|_| ApiError::BadRequest("invalid system settings payload"))?;
    let language = normalize_language(&request.metadata_language)
        .ok_or(ApiError::BadRequest("unsupported metadata_language"))?;
    let fallback = normalize_fallback_language(&request.metadata_fallback_language).ok_or(
        ApiError::BadRequest("unsupported metadata_fallback_language"),
    )?;
    tokio::task::spawn_blocking(move || {
        let settings = SystemSettings {
            metadata_language: language.into(),
            metadata_fallback_language: if fallback == language { "" } else { fallback }.into(),
        };
        state.db.set_system_settings(&settings)?;
        Ok(json_response(json!(settings)))
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

pub(super) async fn admin_session(State(state): State<AppState>) -> Response {
    json_response(json!({
        "authenticated": true,
        "config_mode": state.config.config_mode(),
        "config_writable": state.config.is_writable(),
        "data_dir": state.config.data_dir.to_string_lossy(),
    }))
}
