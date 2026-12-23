use super::{admin_libraries::LIBRARY_NOT_FOUND, json_response, run_admin, ApiError, AppState};

use std::sync::PoisonError;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::catalog::Catalog;

pub(super) async fn rescan(State(state): State<AppState>) -> Result<Response, ApiError> {
    run_admin(state, move |state| {
        for library in state.db.list_libraries()? {
            let id = &library.config.id;
            if state.try_begin_scan(id) {
                let lock = state.library_write_lock(id);
                let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                let result = state.scan_and_scrape(id, Some(LibraryScanMode::Incremental));
                state.finish_scan(id);
                result?;
            }
        }
        Ok(json_response(scan_summary(&state.read_catalog())))
    })
    .await
}

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum LibraryScanMode {
    #[default]
    Incremental,
    FillMissing,
    ReplaceAll,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LibraryRescanRequest {
    #[serde(default)]
    mode: LibraryScanMode,
}

pub(super) async fn rescan_library(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let Path(key) = path.map_err(|_| LIBRARY_NOT_FOUND)?;
    let bytes = body.map_err(|_| ApiError::BadRequest("invalid rescan request"))?;
    let req = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        LibraryRescanRequest::default()
    } else {
        serde_json::from_slice::<LibraryRescanRequest>(&bytes)
            .map_err(|_| ApiError::BadRequest("invalid rescan request"))?
    };
    let id = state.library_id(&key)?;
    if !state.try_begin_scan(&id) {
        return Err(ApiError::Conflict("library is already scanning"));
    }
    state.spawn_scans(vec![id.clone()], Some(req.mode));
    Ok((
        StatusCode::ACCEPTED,
        json_response(json!({
            "accepted": true,
            "library_id": id,
            "mode": req.mode,
            "scanning": true,
            "scrape_job_id": null,
        })),
    )
        .into_response())
}

pub(super) fn scan_summary(catalog: &Catalog) -> Value {
    json!({
        "library_count": catalog.libraries.len(),
        "game_count": catalog.games.len(),
        "scanned_at": catalog.scanned_at,
        "duration_ms": catalog.duration_ms,
        "etag": catalog.etag,
        "scan_errors": catalog.titled_scan_errors(&catalog.scan_errors),
    })
}
