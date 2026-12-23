use super::{
    admin_games::detect_image_ext, admin_libraries::LIBRARY_NOT_FOUND, catalog::library_cover_url,
    json_response, run_admin, ApiError, AppState,
};
use crate::catalog::meta_io::{
    atomic_write, cover_path, ignore_missing, library_cover_dir, library_data_dir,
    remove_library_cover_files, resolved_path,
};

use std::sync::PoisonError;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Value};

use crate::catalog::{self as game_catalog};

pub(super) async fn put_library_cover(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| LIBRARY_NOT_FOUND)?;
    let body = body.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::PayloadTooLarge
        } else {
            ApiError::InvalidImage
        }
    })?;
    let ext = detect_image_ext(&body)?;
    run_admin(state, move |state| {
        let id = state.library_id(&id)?;
        let lock = state.library_write_lock(&id);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let sources = state.read_catalog().source_paths.clone();
        let data_dir = &state.config.data_dir;
        let target =
            resolved_path(&library_data_dir(data_dir, &id)).map_err(|_| ApiError::Internal)?;
        for source in sources {
            let source = resolved_path(&source).map_err(|_| ApiError::Internal)?;
            if target.starts_with(&source) || source.starts_with(&target) {
                tracing::warn!(library_id = %id, "library cover directory overlaps a game source");
                return Err(ApiError::Internal);
            }
        }
        let dir = library_cover_dir(data_dir, &id, true).map_err(|error| {
            tracing::warn!(library_id = %id, %error, "library cover directory check failed");
            ApiError::Internal
        })?;
        atomic_write(&cover_path(&dir, ext), &body)
            .and_then(|()| remove_library_cover_files(&dir, Some(ext)))
            .map_err(|error| {
                tracing::warn!(library_id = %id, %error, "library cover write failed");
                ApiError::Internal
            })?;
        let (cover_path, cover_digest) = game_catalog::read_library_cover(data_dir, &id);
        let cover_url = {
            let mut catalog = state
                .catalog
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            catalog
                .reload_library_cover(&id, cover_path, cover_digest)
                .and_then(library_cover_url)
        };
        Ok(json_response(json!({ "cover_url": cover_url })))
    })
    .await
}

pub(super) async fn delete_library_cover(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| LIBRARY_NOT_FOUND)?;
    run_admin(state, move |state| {
        let id = state.library_id(&id)?;
        let lock = state.library_write_lock(&id);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let sources = state.read_catalog().source_paths.clone();
        let data_dir = &state.config.data_dir;
        let target =
            resolved_path(&library_data_dir(data_dir, &id)).map_err(|_| ApiError::Internal)?;
        for source in sources {
            let source = resolved_path(&source).map_err(|_| ApiError::Internal)?;
            if target.starts_with(&source) || source.starts_with(&target) {
                tracing::warn!(library_id = %id, "library cover directory overlaps a game source");
                return Err(ApiError::Internal);
            }
        }
        let result = library_cover_dir(data_dir, &id, false)
            .and_then(|dir| remove_library_cover_files(&dir, None));
        ignore_missing(result).map_err(|error| {
            tracing::warn!(library_id = %id, %error, "library cover delete failed");
            ApiError::Internal
        })?;
        let mut catalog = state
            .catalog
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        catalog.reload_library_cover(&id, None, [0; 32]);
        Ok(json_response(json!({ "cover_url": Value::Null })))
    })
    .await
}
