use super::{
    admin_scan::scan_summary,
    catalog::{library_cover_url, library_preview_urls},
    json_response, run_admin, ApiError, AppState,
};

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::SystemTime;

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

use crate::catalog::{self as game_catalog, LibrarySnapshot};
use crate::config::{
    normalize_library_platform, validate_scan_config, ConfigError, LibraryConfig,
    LibraryContentType, ScanConfig, ScraperConfig,
};

use crate::util::{format_utc, hex_encode};

pub(super) async fn admin_libraries(State(state): State<AppState>) -> Result<Response, ApiError> {
    tokio::task::spawn_blocking(move || {
        let libraries: Vec<_> = state
            .db
            .list_libraries()?
            .into_iter()
            .map(|library| library.config)
            .collect();
        let snapshots = state.read_catalog().libraries.clone();
        Ok(json_response(json!({
            "config_mode": state.config.config_mode(),
            "config_writable": state.config.is_writable(),
            "libraries": library_rows(&state, &libraries, &snapshots),
        })))
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

pub(super) async fn admin_get_library(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(key) = path.map_err(|_| LIBRARY_NOT_FOUND)?;
    let id = state.library_id(&key)?;
    tokio::task::spawn_blocking(move || {
        let library = state.db.get_library(&id)?.ok_or(LIBRARY_NOT_FOUND)?;
        let snapshots = state.read_catalog().libraries.clone();
        let rows = library_rows(&state, &[library.config], &snapshots);
        Ok(json_response(json!({ "library": rows[0] })))
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

#[derive(Deserialize)]
pub(super) struct ScanPreviewRequest {
    paths: Vec<PathBuf>,
    #[serde(default)]
    scan: ScanConfig,
    #[serde(default)]
    content_type: LibraryContentType,
    platform: Option<String>,
}

pub(super) async fn scan_preview(
    State(state): State<AppState>,
    payload: Result<Json<ScanPreviewRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(ScanPreviewRequest {
        paths,
        mut scan,
        mut content_type,
        mut platform,
    }) = payload.map_err(|_| ApiError::BadRequest("invalid scan preview request"))?;
    if paths.is_empty()
        || paths
            .iter()
            .any(|path| path.to_string_lossy().trim().is_empty())
    {
        return Err(ApiError::BadRequest(
            "scan preview requires non-empty paths",
        ));
    }
    validate_scan_config("preview", &mut scan).map_err(library_save_error)?;
    normalize_library_platform("preview", &mut content_type, &mut platform)
        .map_err(library_save_error)?;
    let resolved_paths: Vec<_> = paths
        .iter()
        .map(|path| state.config.resolve_library_path(path))
        .collect();
    let preview = tokio::task::spawn_blocking(move || {
        game_catalog::preview_library_scan(
            &resolved_paths,
            &scan,
            content_type,
            platform.as_deref(),
            500,
        )
    })
    .await
    .map_err(|_| ApiError::Internal)?;
    let mut body = json!(preview);
    body["errors"] = json!(state.read_catalog().titled_scan_errors(&preview.errors));
    Ok(json_response(body))
}

fn library_rows(
    state: &AppState,
    libraries: &[LibraryConfig],
    snapshots: &[LibrarySnapshot],
) -> Vec<Value> {
    let snapshots: BTreeMap<_, _> = snapshots.iter().map(|lib| (&lib.id, lib)).collect();
    libraries
        .iter()
        .map(|library| {
            let snapshot = snapshots.get(&library.id);
            let paths: Vec<_> = library
                .paths
                .iter()
                .map(|path| {
                    let metadata = fs::metadata(path);
                    let is_dir = metadata.as_ref().is_ok_and(fs::Metadata::is_dir);
                    json!({
                        "raw": path.to_string_lossy(),
                        "resolved": path.to_string_lossy(),
                        "exists": metadata.is_ok(),
                        "is_dir": is_dir,
                        "readable": is_dir && fs::read_dir(path).is_ok(),
                    })
                })
                .collect();
            let mut obj = json!({
                "id": library.id,
                "slug": library.slug(),
                "name": library.name,
                "content_type": library.content_type,
                "game_count": snapshot.map_or(0, |lib| lib.game_count),
                "error_count": snapshot.map_or(0, |lib| lib.error_count),
                "total_size_bytes": snapshot.map_or(0, |lib| lib.total_size_bytes),
                "cover_url": snapshot.copied().and_then(library_cover_url),
                "preview_covers": snapshot.map_or_else(Vec::new, |lib| library_preview_urls(lib)),
                "scanning": state.is_library_scanning(&library.id),
                "paths": paths,
                "scan": library.scan,
                "scraper": library.scraper,
            });
            if let Some(platform) = &library.platform {
                obj["platform"] = json!(platform);
            }
            if let Some(progress) = state.library_scan_progress(&library.id) {
                obj["scan_progress"] = json!(progress);
            }
            obj
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateLibraryRequest {
    #[serde(default)]
    id: Option<String>,
    slug: Option<String>,
    name: String,
    paths: Vec<PathBuf>,
    #[serde(default)]
    content_type: LibraryContentType,
    platform: Option<String>,
    #[serde(default)]
    scan: ScanConfig,
    scraper: Option<ScraperConfig>,
}

fn generate_library_id(existing: &[LibraryConfig]) -> String {
    loop {
        let mut bytes = [0u8; 6];
        OsRng.fill_bytes(&mut bytes);
        let candidate = format!("lib_{}", hex_encode(&bytes));
        if existing.iter().all(|lib| !lib.matches_key(&candidate)) {
            return candidate;
        }
    }
}

enum LibraryChangeOp {
    Save(String),
    Remove(String),
}

pub(super) async fn create_library(
    State(state): State<AppState>,
    payload: Result<Json<CreateLibraryRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    change_libraries(state, StatusCode::CREATED, move |libraries| {
        let Json(request) = payload.map_err(|_| ApiError::InvalidLibrary)?;
        let id = match request
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(explicit) => explicit.to_owned(),
            None => generate_library_id(libraries),
        };
        if libraries.iter().any(|lib| lib.matches_key(&id)) {
            return Err(ApiError::LibraryExists);
        }
        libraries.push(LibraryConfig {
            content_type: request.content_type,
            platform: request.platform,
            slug: request.slug,
            id: id.clone(),
            name: request.name,
            paths: request.paths,
            scan: request.scan,
            scraper: request.scraper.unwrap_or_default(),
        });
        Ok(LibraryChangeOp::Save(id))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct LibraryUpdate {
    slug: Option<String>,
    name: String,
    paths: Vec<PathBuf>,
    content_type: Option<LibraryContentType>,
    #[serde(default, deserialize_with = "deserialize_platform_update")]
    platform: Option<Option<String>>,
    scan: Option<ScanConfig>,
    scraper: Option<ScraperConfig>,
}

fn deserialize_platform_update<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

pub(super) const LIBRARY_NOT_FOUND: ApiError = ApiError::NotFound("library not found");

pub(super) async fn update_library(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<LibraryUpdate>, JsonRejection>,
) -> Result<Response, ApiError> {
    change_libraries(state, StatusCode::OK, move |libraries| {
        let library = libraries
            .iter_mut()
            .find(|lib| lib.matches_key(&id))
            .ok_or(LIBRARY_NOT_FOUND)?;
        let Json(update) = payload.map_err(|_| ApiError::InvalidLibrary)?;
        if let Some(scraper) = update.scraper {
            library.scraper = scraper;
        }
        if let Some(content_type) = update.content_type {
            library.content_type = content_type;
            library.platform = None;
        }
        if let Some(platform) = update.platform {
            library.platform = platform;
        }
        library.slug = update.slug;
        library.name = update.name;
        library.paths = update.paths;
        if let Some(scan) = update.scan {
            library.scan = scan;
        }
        Ok(LibraryChangeOp::Save(library.id.clone()))
    })
    .await
}

pub(super) async fn delete_library(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    change_libraries(state, StatusCode::OK, move |libraries| {
        let index = libraries
            .iter()
            .position(|lib| lib.matches_key(&id))
            .ok_or(LIBRARY_NOT_FOUND)?;
        if libraries.len() == 1 {
            return Err(ApiError::LastLibraryForbidden);
        }
        Ok(LibraryChangeOp::Remove(libraries.remove(index).id))
    })
    .await
}

async fn change_libraries(
    state: AppState,
    status: StatusCode,
    change: impl FnOnce(&mut Vec<LibraryConfig>) -> Result<LibraryChangeOp, ApiError> + Send + 'static,
) -> Result<Response, ApiError> {
    run_admin(state, move |state| {
        let config = &state.config;
        if !config.is_writable() {
            return Err(ApiError::ConfigReadOnly);
        }
        let mut libraries: Vec<_> = state
            .db
            .list_libraries()?
            .into_iter()
            .map(|library| library.config)
            .collect();
        let op = change(&mut libraries)?;
        config
            .prepare_libraries(&mut libraries)
            .map_err(library_save_error)?;
        let source_paths = libraries
            .iter()
            .flat_map(|library| library.paths.iter().cloned())
            .collect();
        let id = match &op {
            LibraryChangeOp::Save(id) | LibraryChangeOp::Remove(id) => id,
        };
        let lock = state.library_write_lock(id);
        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let needs_scan = match op {
            LibraryChangeOp::Save(ref id) => {
                let target = libraries
                    .iter()
                    .find(|library| library.id == *id)
                    .expect("library to save");
                let now = format_utc(SystemTime::now());
                let needs_scan = if let Some(previous) = state.db.get_library(id)? {
                    let needs_scan = previous.config.paths != target.paths
                        || previous.config.scan != target.scan
                        || previous.config.content_type != target.content_type
                        || previous.config.platform != target.platform;
                    state.db.update_library_config(target, needs_scan, &now)?;
                    needs_scan
                } else {
                    state.db.insert_library(target, &now)?;
                    true
                };
                let snapshot = LibrarySnapshot::new(target, &config.data_dir);
                state
                    .catalog
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .configure_library(snapshot, source_paths, needs_scan);
                needs_scan
            }
            LibraryChangeOp::Remove(ref id) => {
                state.db.delete_library(id)?;
                state
                    .catalog
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove_library(id, source_paths);
                false
            }
        };
        if needs_scan {
            state.spawn_library_scans(vec![id.clone()]);
        }
        let (mut body, snapshots) = {
            let catalog = state.read_catalog();
            (scan_summary(&catalog), catalog.libraries.clone())
        };

        drop(guard);
        body["libraries"] = json!(library_rows(&state, &libraries, &snapshots));
        body["config_mode"] = json!(config.config_mode());
        body["config_writable"] = json!(config.is_writable());
        Ok((status, json_response(body)).into_response())
    })
    .await
}

pub(super) fn library_save_error(error: ConfigError) -> ApiError {
    match error {
        ConfigError::InvalidScanConfig(message) => ApiError::InvalidScanConfig(message),
        ConfigError::InvalidScraperConfig(message) => ApiError::InvalidScraperConfig(message),
        ConfigError::MissingLibraries
        | ConfigError::InvalidLibraryId(_)
        | ConfigError::DuplicateLibraryId(_)
        | ConfigError::InvalidLibrarySlug(_)
        | ConfigError::InvalidLibraryPlatform(..)
        | ConfigError::EmptyLibraryName(_)
        | ConfigError::EmptyLibraryPaths(_)
        | ConfigError::BlankLibraryPath(_) => ApiError::InvalidLibrary,
        _ => {
            tracing::warn!(%error, "library configuration save failed");
            ApiError::ConfigSaveFailed
        }
    }
}
