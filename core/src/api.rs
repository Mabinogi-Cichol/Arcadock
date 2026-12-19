use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, JsonRejection, PathRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::catalog::{self, AssetSlot, Catalog, GameRecord, LibrarySnapshot, RawMetaFile};
use crate::config::{dedup_library_paths, AppConfig, ConfigError, LibraryConfig};
use crate::distribution::{self, ZipLimits};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub catalog: Arc<RwLock<Catalog>>,
    pub rescan_lock: Arc<Mutex<()>>,
    admin_digest: Option<[u8; 32]>,
}

impl AppState {
    pub fn new(config: Arc<AppConfig>, catalog: Catalog) -> Self {
        let admin_digest = config
            .admin_token
            .as_deref()
            .filter(|token| !token.trim().is_empty())
            .map(|token| Sha256::digest(token).into());
        Self {
            config,
            catalog: Arc::new(RwLock::new(catalog)),
            rescan_lock: Arc::new(Mutex::new(())),
            admin_digest,
        }
    }

    fn read_catalog(&self) -> RwLockReadGuard<'_, Catalog> {
        self.catalog.read().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/libraries", get(list_libraries))
        .route("/api/v1/health", get(health))
        .route("/api/v1/games", get(list_games))
        .route("/api/v1/games/{id}", get(get_game))
        .route("/api/v1/games/{id}/download", get(download_game))
        .route("/api/v1/games/{id}/assets/{slot}", get(get_asset))
        .merge(
            Router::new()
                .route("/api/v1/admin/rescan", post(rescan))
                .route("/api/v1/admin/session", get(admin_session))
                .route(
                    "/api/v1/admin/libraries",
                    get(admin_libraries).post(create_library),
                )
                .route(
                    "/api/v1/admin/libraries/{id}",
                    put(update_library).delete(delete_library),
                )
                .route("/api/v1/admin/fs/dirs", get(admin_dirs))
                .route("/api/v1/admin/games/{id}/executables", get(get_executables))
                .route("/api/v1/admin/games/{id}/meta", put(put_meta))
                .route(
                    "/api/v1/admin/games/{id}/assets/{slot}",
                    put(put_asset)
                        .layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES))
                        .delete(delete_asset),
                )
                .route_layer(middleware::from_fn_with_state(state.clone(), require_admin)),
        )
        .with_state(state)
}

pub(crate) enum ApiError {
    NotFound(&'static str),
    BadQuery,
    Internal,
    AdminDisabled,
    Unauthorized,
    ConfigReloadFailed(String),
    InvalidLibrary,
    LastLibraryForbidden,
    DirNotFound,
    ConfigReadOnly,
    LibraryExists,
    ConfigSaveFailed,
    InvalidMeta,
    InvalidImage,
    PayloadTooLarge,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::NotFound(message) => (StatusCode::NOT_FOUND, "NOT_FOUND", message),
            Self::BadQuery => (
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "invalid games query",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "internal server error",
            ),
            Self::AdminDisabled => (
                StatusCode::SERVICE_UNAVAILABLE,
                "ADMIN_DISABLED",
                "admin rescan is disabled",
            ),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "valid admin credentials are required",
            ),
            Self::ConfigReloadFailed(ref message) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "CONFIG_RELOAD_FAILED",
                message.as_str(),
            ),
            Self::InvalidLibrary => (
                StatusCode::BAD_REQUEST,
                "INVALID_LIBRARY",
                "invalid library ID, name or paths",
            ),
            Self::LastLibraryForbidden => (
                StatusCode::BAD_REQUEST,
                "LAST_LIBRARY_FORBIDDEN",
                "at least one library is required",
            ),
            Self::DirNotFound => (
                StatusCode::NOT_FOUND,
                "DIR_NOT_FOUND",
                "directory not found",
            ),
            Self::ConfigReadOnly => (
                StatusCode::CONFLICT,
                "CONFIG_READONLY",
                "library configuration is read-only",
            ),
            Self::LibraryExists => (
                StatusCode::CONFLICT,
                "LIBRARY_EXISTS",
                "library ID already exists",
            ),
            Self::ConfigSaveFailed => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "CONFIG_SAVE_FAILED",
                "could not save library configuration",
            ),
            Self::InvalidMeta => (
                StatusCode::BAD_REQUEST,
                "INVALID_META",
                "invalid game metadata",
            ),
            Self::InvalidImage => (
                StatusCode::BAD_REQUEST,
                "INVALID_IMAGE",
                "expected a PNG, JPEG or WebP image",
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "image exceeds 10 MiB",
            ),
        };
        let mut response = json_response(json!({"error": {"code": code, "message": message}}));
        *response.status_mut() = status;
        if matches!(self, Self::Unauthorized) {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"arcadock\""),
            );
        }
        response
    }
}

fn json_response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        Json(value),
    )
        .into_response()
}

async fn list_libraries(State(state): State<AppState>) -> Response {
    let body = json!({"libraries": state.read_catalog().libraries});
    json_response(body)
}

async fn health(State(state): State<AppState>) -> Response {
    let body = {
        let catalog = state.read_catalog();
        json!({
            "status": "ok",
            "admin_enabled": state.admin_digest.is_some(),
            "library_count": catalog.libraries.len(),
            "game_count": catalog.games.len(),
            "scanned_at": catalog.scanned_at,
            "etag": catalog.etag,
            "scan_errors": catalog.scan_errors,
        })
    };
    json_response(body)
}

#[derive(Deserialize)]
struct GamesQuery {
    library: Option<String>,
    q: Option<String>,
}

async fn list_games(
    State(state): State<AppState>,
    query: Result<Query<GamesQuery>, QueryRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::BadQuery)?;
    let library = query
        .library
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let (etag, body) = {
        let catalog = state.read_catalog();
        let etag = HeaderValue::from_str(&catalog.etag).map_err(|_| ApiError::Internal)?;
        let body = if etag_matches(&headers, &catalog.etag) {
            None
        } else {
            let games: Vec<_> = catalog
                .games
                .iter()
                .filter(|game| library.is_none_or(|library| game.library_id == library))
                .filter(|game| {
                    search.as_ref().is_none_or(|q| {
                        game.title.to_lowercase().contains(q)
                            || game.folder_name.to_lowercase().contains(q)
                            || game
                                .steam
                                .tags
                                .iter()
                                .any(|tag| tag.to_lowercase().contains(q))
                    })
                })
                .map(|game| {
                    json!({
                        "id": game.id,
                        "library_id": game.library_id,
                        "folder_name": game.folder_name,
                        "title": game.title,
                        "version": game.version,
                        "size_bytes": game.size_bytes,
                        "file_count": game.file_count,
                        "has_metadata": game.has_metadata,
                        "tags": game.steam.tags,
                        "assets": asset_urls(game),
                    })
                })
                .collect();
            Some(json!({"games": games}))
        };
        (etag, body)
    };

    let mut response = match body {
        Some(body) => json_response(body),
        None => StatusCode::NOT_MODIFIED.into_response(),
    };
    response.headers_mut().insert(header::ETAG, etag);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        // Commas can appear inside the quoted opaque tag.
        let mut quoted = false;
        value
            .as_bytes()
            .split(|&byte| {
                if byte == b'"' {
                    quoted = !quoted;
                }
                byte == b',' && !quoted
            })
            .any(|tag| {
                let tag = tag.trim_ascii();
                tag == b"*" || tag.strip_prefix(b"W/").unwrap_or(tag) == etag.as_bytes()
            })
    })
}

fn asset_urls(game: &GameRecord) -> BTreeMap<&'static str, String> {
    game.assets
        .keys()
        .map(|slot| {
            let name = slot.as_str();
            (name, format!("/api/v1/games/{}/assets/{name}", game.id))
        })
        .collect()
}

const GAME_NOT_FOUND: ApiError = ApiError::NotFound("game not found");
pub(crate) const ASSET_NOT_FOUND: ApiError = ApiError::NotFound("asset not found");
pub(crate) const DIRECTORY_NOT_FOUND: ApiError = ApiError::NotFound("game directory not found");

async fn get_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let body = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        game_details(game)
    };
    Ok(json_response(body))
}

fn game_details(game: &GameRecord) -> Value {
    json!({
        "id": game.id,
        "library_id": game.library_id,
        "folder_name": game.folder_name,
        "source_kind": game.source_kind,
        "has_metadata": game.has_metadata,
        "title": game.title,
        "sort_title": game.sort_title,
        "version": game.version,
        "summary": game.summary,
        "size_bytes": game.size_bytes,
        "file_count": game.file_count,
        "download_url": format!("/api/v1/games/{}/download", game.id),
        "launch": game.launch,
        "steam": game.steam,
        "external_ids": game.external_ids,
        "assets": asset_urls(game),
    })
}

async fn get_asset(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Path((id, slot)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let slot = AssetSlot::parse(&slot).ok_or(ASSET_NOT_FOUND)?;
    let path = state
        .read_catalog()
        .get_game(&id)
        .and_then(|game| game.assets.get(&slot).cloned())
        .ok_or(ASSET_NOT_FOUND)?;
    distribution::serve_asset(path, request).await
}

async fn download_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    download_with_limits(state, path, distribution::ZipLimits::STANDARD).await
}

async fn download_with_limits(
    state: AppState,
    path: Result<Path<String>, PathRejection>,
    limits: ZipLimits,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let (folder_name, root) = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        (game.folder_name.clone(), game.root_path.clone())
    };
    distribution::download(id, folder_name, root, limits).await
}

pub async fn api_not_found() -> ApiError {
    ApiError::NotFound("API route not found")
}

async fn require_admin(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let expected = state.admin_digest.ok_or(ApiError::AdminDisabled)?;
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .filter(|token| !token.is_empty())
        .ok_or(ApiError::Unauthorized)?;
    let actual = Sha256::digest(token);
    // Accumulate differences over the entire fixed-size digest.
    let mut difference = 0;
    for (left, right) in expected.into_iter().zip(actual) {
        difference = std::hint::black_box(difference | (left ^ right));
    }
    if difference != 0 {
        return Err(ApiError::Unauthorized);
    }
    Ok(next.run(request).await)
}

async fn run_admin<T: Send + 'static>(
    state: AppState,
    operation: impl FnOnce(AppState) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let guard: OwnedMutexGuard<()> = state.rescan_lock.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        // Keep serialization even if the HTTP request is cancelled during disk I/O.
        let _guard = guard;
        operation(state)
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

async fn rescan(State(state): State<AppState>) -> Result<Response, ApiError> {
    run_admin(state, |state| {
        let libraries = state.config.reload_libraries().map_err(|error| {
            let message = error.public_message();
            tracing::warn!(%message, "catalog configuration reload failed");
            ApiError::ConfigReloadFailed(message)
        })?;
        let catalog = catalog::scan(&libraries, &state.config.data_dir);
        let summary = scan_summary(&catalog);
        replace_catalog(&state, catalog);
        Ok(json_response(summary))
    })
    .await
}

fn scan_summary(catalog: &Catalog) -> Value {
    json!({
        "library_count": catalog.libraries.len(),
        "game_count": catalog.games.len(),
        "scanned_at": catalog.scanned_at,
        "duration_ms": catalog.duration_ms,
        "etag": catalog.etag,
        "scan_errors": catalog.scan_errors,
    })
}

fn replace_catalog(state: &AppState, catalog: Catalog) {
    let old = std::mem::replace(
        &mut *state
            .catalog
            .write()
            .unwrap_or_else(PoisonError::into_inner),
        catalog,
    );
    drop(old);
}

async fn admin_session(State(state): State<AppState>) -> Response {
    json_response(json!({
        "authenticated": true,
        "config_mode": state.config.config_mode(),
        "config_writable": state.config.is_writable(),
        "data_dir": state.config.data_dir.to_string_lossy(),
    }))
}

async fn admin_libraries(State(state): State<AppState>) -> Result<Response, ApiError> {
    run_admin(state, |state| {
        let libraries = state
            .config
            .read_raw_libraries()
            .map_err(|error| ApiError::ConfigReloadFailed(error.public_message()))?;
        let snapshots = state.read_catalog().libraries.clone();
        Ok(json_response(json!({
            "config_mode": state.config.config_mode(),
            "config_writable": state.config.is_writable(),
            "libraries": library_rows(&state.config, &libraries, &snapshots),
        })))
    })
    .await
}

fn library_rows(
    config: &AppConfig,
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
                .map(|raw| {
                    let resolved = config.resolve_library_path(raw);
                    let metadata = fs::metadata(&resolved);
                    let is_dir = metadata.as_ref().is_ok_and(fs::Metadata::is_dir);
                    json!({
                        "raw": raw.to_string_lossy(),
                        "resolved": resolved.to_string_lossy(),
                        "exists": metadata.is_ok(),
                        "is_dir": is_dir,
                        "readable": is_dir && fs::read_dir(&resolved).is_ok(),
                    })
                })
                .collect();
            json!({
                "id": library.id,
                "name": library.name,
                "game_count": snapshot.map_or(0, |lib| lib.game_count),
                "error_count": snapshot.map_or(0, |lib| lib.error_count),
                "paths": paths,
            })
        })
        .collect()
}

async fn create_library(
    State(state): State<AppState>,
    payload: Result<Json<LibraryConfig>, JsonRejection>,
) -> Result<Response, ApiError> {
    change_libraries(state, StatusCode::CREATED, move |libraries| {
        let Json(library) = payload.map_err(|_| ApiError::InvalidLibrary)?;
        if libraries.iter().any(|lib| lib.id == library.id) {
            return Err(ApiError::LibraryExists);
        }
        libraries.push(library);
        Ok(())
    })
    .await
}

#[derive(Deserialize)]
struct LibraryUpdate {
    name: String,
    paths: Vec<PathBuf>,
}

const LIBRARY_NOT_FOUND: ApiError = ApiError::NotFound("library not found");

async fn update_library(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<LibraryUpdate>, JsonRejection>,
) -> Result<Response, ApiError> {
    change_libraries(state, StatusCode::OK, move |libraries| {
        let library = libraries
            .iter_mut()
            .find(|lib| lib.id == id)
            .ok_or(LIBRARY_NOT_FOUND)?;
        let Json(update) = payload.map_err(|_| ApiError::InvalidLibrary)?;
        library.name = update.name;
        library.paths = update.paths;
        Ok(())
    })
    .await
}

async fn delete_library(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    change_libraries(state, StatusCode::OK, move |libraries| {
        let index = libraries
            .iter()
            .position(|lib| lib.id == id)
            .ok_or(LIBRARY_NOT_FOUND)?;
        if libraries.len() == 1 {
            return Err(ApiError::LastLibraryForbidden);
        }
        libraries.remove(index);
        Ok(())
    })
    .await
}

async fn change_libraries(
    state: AppState,
    status: StatusCode,
    change: impl FnOnce(&mut Vec<LibraryConfig>) -> Result<(), ApiError> + Send + 'static,
) -> Result<Response, ApiError> {
    run_admin(state, move |state| {
        let config = &state.config;
        if !config.is_writable() {
            return Err(ApiError::ConfigReadOnly);
        }
        let mut libraries = config.read_raw_libraries().map_err(library_save_error)?;
        change(&mut libraries)?;
        for library in &mut libraries {
            dedup_library_paths(&library.id, &mut library.paths);
        }
        let resolved = config
            .save_libraries(libraries.clone())
            .map_err(library_save_error)?;
        // The catalog lock is only needed for the swap, never for the scan or path probes.
        let catalog = catalog::scan(&resolved, &config.data_dir);
        let mut body = scan_summary(&catalog);
        let snapshots = catalog.libraries.clone();
        replace_catalog(&state, catalog);
        body["libraries"] = json!(library_rows(config, &libraries, &snapshots));
        body["config_mode"] = json!(config.config_mode());
        body["config_writable"] = json!(config.is_writable());
        Ok((status, json_response(body)).into_response())
    })
    .await
}

fn library_save_error(error: ConfigError) -> ApiError {
    match error {
        ConfigError::ReadOnly => ApiError::ConfigReadOnly,
        ConfigError::MissingLibraries
        | ConfigError::InvalidLibraryId(_)
        | ConfigError::DuplicateLibraryId(_)
        | ConfigError::EmptyLibraryName(_)
        | ConfigError::EmptyLibraryPaths(_)
        | ConfigError::BlankLibraryPath(_) => ApiError::InvalidLibrary,
        _ => {
            tracing::warn!(%error, "library configuration save failed");
            ApiError::ConfigSaveFailed
        }
    }
}

#[derive(Deserialize)]
struct DirsQuery {
    path: Option<String>,
}

async fn admin_dirs(Query(query): Query<DirsQuery>) -> Result<Response, ApiError> {
    tokio::task::spawn_blocking(move || browse_dirs(query.path.as_deref().unwrap_or_default()))
        .await
        .map_err(|_| ApiError::Internal)?
}

fn directory_entry(name: &str, path: &FsPath) -> Value {
    json!({
        "name": name,
        "path": path.to_string_lossy(),
        "readable": fs::read_dir(path).is_ok(),
    })
}

fn browse_dirs(path: &str) -> Result<Response, ApiError> {
    if path.is_empty() {
        #[cfg(unix)]
        let entries = vec![directory_entry("/", FsPath::new("/"))];
        #[cfg(windows)]
        let entries: Vec<_> = (b'A'..=b'Z')
            .filter_map(|letter| {
                let root = format!("{}:\\", char::from(letter));
                let path = FsPath::new(&root);
                path.is_dir().then(|| directory_entry(&root, path))
            })
            .collect();
        return Ok(json_response(json!({
            "current": null,
            "parent": null,
            "entries": entries,
        })));
    }

    let path = FsPath::new(path);
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(ApiError::DirNotFound),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(ApiError::DirNotFound);
        }
        Err(_) => return Err(ApiError::Internal),
    }
    let current = catalog::normalize_path(path);
    let path = FsPath::new(&current);
    let mut directories = Vec::new();
    for entry in fs::read_dir(path).map_err(|_| ApiError::Internal)? {
        let entry = entry.map_err(|_| ApiError::Internal)?;
        let file_type = entry.file_type().map_err(|_| ApiError::Internal)?;
        if file_type.is_dir() && !file_type.is_symlink() {
            directories.push(entry.file_name());
        }
    }
    directories.sort_unstable();
    let entries: Vec<_> = directories
        .iter()
        .take(500)
        .map(|name| directory_entry(&name.to_string_lossy(), &path.join(name)))
        .collect();
    Ok(json_response(json!({
        "current": current,
        "parent": path.parent().map(FsPath::to_string_lossy),
        "entries": entries,
    })))
}

async fn get_executables(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    run_admin(state, move |state| {
        let root = state
            .read_catalog()
            .get_game(&id)
            .ok_or(GAME_NOT_FOUND)?
            .root_path
            .clone();
        let executables = distribution::scan_executables(&root).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                DIRECTORY_NOT_FOUND
            } else {
                ApiError::Internal
            }
        })?;
        Ok(json_response(json!({"executables": executables})))
    })
    .await
}

async fn put_meta(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let Json(mut payload) = payload.map_err(|_| ApiError::InvalidMeta)?;
    payload
        .as_object_mut()
        .ok_or(ApiError::InvalidMeta)?
        .insert("schema_version".into(), json!(1));
    let metadata: RawMetaFile =
        serde_json::from_value(payload).map_err(|_| ApiError::InvalidMeta)?;
    if metadata
        .launch
        .exe
        .as_deref()
        .is_some_and(|exe| !relative_launch_path(exe))
        || !relative_launch_path(&metadata.launch.working_dir)
    {
        return Err(ApiError::InvalidMeta);
    }
    let content = serde_json::to_vec_pretty(&metadata).map_err(|_| ApiError::Internal)?;
    edit_game(
        state,
        id,
        move |data_dir, game| {
            let directory = game_data_dir(data_dir, game, true)?;
            atomic_write(&directory.join("meta.json"), &content)
        },
        game_details,
    )
    .await
}

fn relative_launch_path(path: &str) -> bool {
    !path.starts_with(['/', '\\'])
        && path.as_bytes().get(1) != Some(&b':')
        && !path.split(['/', '\\']).any(|segment| segment == "..")
}

const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

async fn put_asset(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let Path((id, slot)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let slot = AssetSlot::parse(&slot).ok_or(ASSET_NOT_FOUND)?;
    let body = body.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::PayloadTooLarge
        } else {
            ApiError::InvalidImage
        }
    })?;
    let ext = if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if body.starts_with(b"\xff\xd8\xff") {
        "jpg"
    } else if body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP") {
        "webp"
    } else {
        return Err(ApiError::InvalidImage);
    };
    edit_game(
        state,
        id,
        move |data_dir, game| {
            let assets = game_data_dir(data_dir, game, true)?.join("assets");
            check_directory(&assets, true)?;
            atomic_write(&assets.join(format!("{}.{ext}", slot.as_str())), &body)?;
            remove_slot_files(&assets, slot, Some(ext))
        },
        |game| json!({"assets": asset_urls(game)}),
    )
    .await
}

async fn delete_asset(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((id, slot)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let slot = AssetSlot::parse(&slot).ok_or(ASSET_NOT_FOUND)?;
    edit_game(
        state,
        id,
        move |data_dir, game| {
            let result = game_data_dir(data_dir, game, false).and_then(|directory| {
                let assets = directory.join("assets");
                check_directory(&assets, false)?;
                remove_slot_files(&assets, slot, None)
            });
            ignore_missing(result)
        },
        |game| json!({"assets": asset_urls(game)}),
    )
    .await
}

async fn edit_game(
    state: AppState,
    id: String,
    edit: impl FnOnce(&FsPath, &GameRecord) -> io::Result<()> + Send + 'static,
    response: impl FnOnce(&GameRecord) -> Value + Send + 'static,
) -> Result<Response, ApiError> {
    run_admin(state, move |state| {
        let (mut game, sources) = {
            let catalog = state.read_catalog();
            (
                catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?.clone(),
                catalog.source_paths.clone(),
            )
        };
        let data_dir = &state.config.data_dir;
        let target =
            resolved_path(&data_dir.join("meta").join(&game.id)).map_err(|_| ApiError::Internal)?;
        for source in sources {
            let source = resolved_path(&source).map_err(|_| ApiError::Internal)?;
            if target.starts_with(&source) || source.starts_with(&target) {
                tracing::warn!(item_id = %id, "game data directory overlaps a game source");
                return Err(ApiError::Internal);
            }
        }
        let result = edit(data_dir, &game);
        let mut errors = Vec::new();
        catalog::read_game_meta(&mut game, data_dir, &mut errors);
        let body = {
            let mut catalog = state
                .catalog
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let game = catalog.reload_game_meta(game, errors);
            response(game)
        };
        result.map_err(|error| {
            tracing::warn!(item_id = %id, %error, "game data edit failed");
            ApiError::Internal
        })?;
        Ok(json_response(body))
    })
    .await
}

// Resolve existing ancestors even if the management directory has yet to be created.
fn resolved_path(path: &FsPath) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        if let Ok(resolved) = ancestor.canonicalize() {
            let tail = absolute
                .strip_prefix(ancestor)
                .expect("ancestor is a prefix");
            return Ok(PathBuf::from(catalog::normalize_path(&resolved.join(tail))));
        }
    }
    Ok(PathBuf::from(catalog::normalize_path(&absolute)))
}

fn game_data_dir(data_dir: &FsPath, game: &GameRecord, create: bool) -> io::Result<PathBuf> {
    if create {
        fs::create_dir_all(data_dir)?;
    }
    let meta = data_dir.join("meta");
    check_directory(&meta, create)?;
    let directory = meta.join(&game.id);
    check_directory(&directory, create)?;
    Ok(directory)
}

fn check_directory(path: &FsPath, create: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::other("expected a regular game data directory")),
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => fs::create_dir(path),
        Err(error) => Err(error),
    }
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    result.or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(error)
        }
    })
}

fn atomic_write(path: &FsPath, content: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    ignore_missing(fs::remove_file(&tmp))?;
    let mut file = fs::File::create_new(&tmp)?;
    let written = file.write_all(content);
    drop(file);
    let result = written.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn remove_slot_files(assets: &FsPath, slot: AssetSlot, keep: Option<&str>) -> io::Result<()> {
    for ext in AssetSlot::EXTENSIONS {
        if Some(ext) != keep {
            ignore_missing(fs::remove_file(
                assets.join(format!("{}.{ext}", slot.as_str())),
            ))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use axum::body::Body;
    use std::io::{Cursor, Read};
    use std::path::PathBuf;
    use std::pin::Pin;
    use tower::ServiceExt;

    use crate::catalog::{compute_item_id, scan};
    use crate::config::LibraryConfig;
    use crate::distribution::CHUNK_SIZE;
    use axum::body::to_bytes;
    use tempfile::TempDir;
    use zip::{CompressionMethod, ZipArchive};

    const GAMES: &str = "/api/v1/games";
    const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

    struct Fixture {
        temp: TempDir,
        root: PathBuf,
        cover: PathBuf,
        id: String,
        state: AppState,
    }

    impl Fixture {
        fn new(folder_name: &str) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let pc = temp.path().join("pc");
            let root = mkdir(&pc, folder_name);
            let broken = mkdir(&pc, "Broken");
            let indie = mkdir(temp.path(), "indie");
            mkdir(&indie, "Ridge");
            let offline = temp.path().join("offline");
            let data = temp.path().join("data");

            let id = compute_item_id("pc", &root);
            let meta = mkdir(&data.join("meta"), &id);
            fs::write(
                meta.join("meta.json"),
                r#"{
                    "schema_version": 1,
                    "title": "Night Lake",
                    "sort_title": "A Lake",
                    "version": "1.0",
                    "summary": "A game",
                    "launch": {"exe": "bin/run.exe", "working_dir": "bin"},
                    "steam": {"tags": ["Deck Verified"], "proton": {"tool": "proton_experimental"}},
                    "external_ids": {"steam": "42"}
                }"#,
            )
            .unwrap();
            let cover = mkdir(&meta, "assets").join("cover_p.png");
            fs::write(&cover, IMAGE).unwrap();
            let broken_meta = mkdir(&data.join("meta"), &compute_item_id("pc", &broken));
            fs::write(broken_meta.join("meta.json"), b"{broken").unwrap();

            let catalog = scan(
                &[library("pc", &[pc, offline]), library("indie", &[indie])],
                &data,
            );
            let config = config::load_from_cli(config::CliArgs {
                repo_dir: Some(temp.path().join("pc")),
                data_dir: Some(data),
                ..Default::default()
            })
            .unwrap();
            let state = AppState::new(Arc::new(config), catalog);
            Self {
                temp,
                root,
                cover,
                id,
                state,
            }
        }

        fn router(&self) -> Router {
            api_router(self.state.clone())
        }

        fn url(&self, suffix: &str) -> String {
            format!("{GAMES}/{}{suffix}", self.id)
        }
    }

    fn mkdir(parent: &FsPath, name: &str) -> PathBuf {
        let path = parent.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn library(id: &str, paths: &[PathBuf]) -> LibraryConfig {
        LibraryConfig {
            id: id.into(),
            name: format!("库 {id}"),
            paths: paths.to_vec(),
        }
    }

    async fn get(router: Router, url: &str) -> Response {
        router
            .oneshot(Request::get(url).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn body_bytes(response: Response) -> Bytes {
        to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap()
    }

    async fn json_body(response: Response, status: StatusCode) -> Value {
        assert_eq!(response.status(), status);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        serde_json::from_slice(&body_bytes(response).await).unwrap()
    }

    async fn assert_not_found(response: Response) {
        let body = json_body(response, StatusCode::NOT_FOUND).await;
        let error = &body["error"];
        assert_eq!(error["code"], "NOT_FOUND");
        assert!(!error["message"].as_str().unwrap().is_empty());
        assert_eq!(error.as_object().unwrap().len(), 2);
        assert_eq!(body.as_object().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn r1_lists_libraries_in_config_order() {
        let fixture = Fixture::new("Moon Folder");
        let response = get(fixture.router(), "/api/v1/libraries").await;
        assert_eq!(
            json_body(response, StatusCode::OK).await,
            json!({"libraries": [
                {"id": "pc", "name": "库 pc", "game_count": 2, "path_count": 2, "error_count": 2},
                {"id": "indie", "name": "库 indie", "game_count": 1, "path_count": 1, "error_count": 0},
            ]})
        );
    }

    #[tokio::test]
    async fn r2_reports_scan_state_and_errors() {
        let fixture = Fixture::new("Moon Folder");
        let response = get(fixture.router(), "/api/v1/health").await;
        let body = json_body(response, StatusCode::OK).await;
        let catalog = fixture.state.read_catalog();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["library_count"], 2);
        assert_eq!(body["game_count"], 3);
        assert_eq!(body["scanned_at"], catalog.scanned_at);
        assert_eq!(body["etag"], catalog.etag);
        let errors = body["scan_errors"].as_array().unwrap();
        assert_eq!(errors.len(), 2);
        assert!(errors.iter().any(|e| e["library_id"] == "pc"
            && e["path"].as_str().unwrap().ends_with("offline")
            && e["item_id"].is_null()));
        assert!(errors.iter().any(|e| e["library_id"] == "pc"
            && e["path"].as_str().unwrap().ends_with("meta.json")
            && e["item_id"].is_string()));
        for error in errors {
            assert!(!error["reason"].as_str().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn r3_filters_games_and_only_exposes_public_fields() {
        let fixture = Fixture::new("Moon Folder");
        for (query, titles) in [
            ("", &["Night Lake", "Broken", "Ridge"][..]),
            ("?library=pc", &["Night Lake", "Broken"]),
            ("?library=%20indie%20", &["Ridge"]),
            ("?q=nIgHt", &["Night Lake"]),
            ("?q=moOn%20fOlD", &["Night Lake"]),
            ("?q=DECK%20vER", &["Night Lake"]),
            ("?library=pc&q=%20DECK%20", &["Night Lake"]),
            ("?library=indie&q=deck", &[]),
            ("?library=unknown", &[]),
            ("?library=%20&q=%20", &["Night Lake", "Broken", "Ridge"]),
        ] {
            let response = get(fixture.router(), &format!("{GAMES}{query}")).await;
            let body = json_body(response, StatusCode::OK).await;
            let games = body["games"].as_array().unwrap();
            let actual: Vec<_> = games
                .iter()
                .map(|game| game["title"].as_str().unwrap())
                .collect();
            assert_eq!(actual, titles, "{query}");
            if actual.first() == Some(&"Night Lake") {
                assert_eq!(
                    games[0],
                    json!({
                        "id": fixture.id, "library_id": "pc", "folder_name": "Moon Folder",
                        "title": "Night Lake", "version": "1.0", "size_bytes": 0, "file_count": 0,
                        "has_metadata": true, "tags": ["Deck Verified"],
                        "assets": {"cover_p": fixture.url("/assets/cover_p")},
                    })
                );
            }
        }
        let response = get(fixture.router(), &format!("{GAMES}?q=a&q=b")).await;
        assert_eq!(
            json_body(response, StatusCode::BAD_REQUEST).await["error"]["code"],
            "BAD_REQUEST"
        );
    }

    #[tokio::test]
    async fn r4_negotiates_etag_and_preserves_cache_headers() {
        let fixture = Fixture::new("Moon Folder");
        let initial = get(fixture.router(), GAMES).await;
        assert_eq!(initial.status(), StatusCode::OK);
        assert_eq!(initial.headers()[header::CACHE_CONTROL], "no-cache");
        let etag = initial.headers()[header::ETAG].to_str().unwrap();
        assert_eq!(etag, fixture.state.read_catalog().etag);

        for (values, status) in [
            (vec![etag.to_owned()], StatusCode::NOT_MODIFIED),
            (vec![format!("W/{etag}")], StatusCode::NOT_MODIFIED),
            (
                vec![format!("\"old,tag\", W/{etag}, \"older\"")],
                StatusCode::NOT_MODIFIED,
            ),
            (
                vec!["\"old\"".to_owned(), etag.to_owned()],
                StatusCode::NOT_MODIFIED,
            ),
            (vec!["*".to_owned()], StatusCode::NOT_MODIFIED),
            (vec!["W/\"*,old\"".to_owned()], StatusCode::OK),
        ] {
            let mut request = Request::get(format!("{GAMES}?library=indie"))
                .body(Body::empty())
                .unwrap();
            for value in values {
                request
                    .headers_mut()
                    .append(header::IF_NONE_MATCH, value.parse().unwrap());
            }
            let response = fixture.router().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status);
            assert_eq!(response.headers()[header::ETAG], etag);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
            if status == StatusCode::NOT_MODIFIED {
                assert!(body_bytes(response).await.is_empty());
            } else {
                assert_eq!(
                    json_body(response, status).await["games"][0]["title"],
                    "Ridge"
                );
            }
        }
    }

    #[tokio::test]
    async fn r5_returns_complete_game_detail_or_json_404() {
        let fixture = Fixture::new("Moon Folder");
        let response = get(fixture.router(), &fixture.url("")).await;
        assert_eq!(
            json_body(response, StatusCode::OK).await,
            json!({
                "id": fixture.id, "library_id": "pc", "folder_name": "Moon Folder",
                "source_kind": "directory", "has_metadata": true, "title": "Night Lake",
                "sort_title": "A Lake", "version": "1.0", "summary": "A game",
                "size_bytes": 0, "file_count": 0, "download_url": fixture.url("/download"),
                "launch": {"exe": "bin/run.exe", "args": "", "working_dir": "bin"},
                "steam": {
                    "tags": ["Deck Verified"],
                    "proton": {"tool": "proton_experimental", "env": {}, "launch_options": ""},
                },
                "external_ids": {"steam": "42"},
                "assets": {"cover_p": fixture.url("/assets/cover_p")},
            })
        );
        assert_not_found(get(fixture.router(), "/api/v1/games/missing").await).await;
    }

    #[tokio::test]
    async fn r6_serves_asset_bytes_and_range_with_cache_headers() {
        let fixture = Fixture::new("Moon Folder");
        let url = fixture.url("/assets/cover_p");
        let response = get(fixture.router(), &url).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH],
            IMAGE.len().to_string()
        );
        assert!(response.headers().contains_key(header::LAST_MODIFIED));
        assert_eq!(body_bytes(response).await.as_ref(), IMAGE);

        let request = Request::get(url)
            .header(header::RANGE, "bytes=0-3")
            .body(Body::empty())
            .unwrap();
        let response = fixture.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        assert_eq!(body_bytes(response).await.as_ref(), &IMAGE[..4]);
    }

    #[tokio::test]
    async fn r7_rejects_invalid_missing_and_non_file_assets() {
        let fixture = Fixture::new("Moon Folder");
        for url in [
            fixture.url("/assets/not_a_slot"),
            fixture.url("/assets/%FF"),
            fixture.url("/assets/hero"),
            "/api/v1/games/missing/assets/cover_p".to_owned(),
        ] {
            assert_not_found(get(fixture.router(), &url).await).await;
        }
        let url = fixture.url("/assets/cover_p");
        fs::remove_file(&fixture.cover).unwrap();
        assert_not_found(get(fixture.router(), &url).await).await;
        fs::create_dir(&fixture.cover).unwrap();
        assert_not_found(get(fixture.router(), &url).await).await;
    }

    fn assert_archive(bytes: &[u8], expected: &[(&str, &[u8])]) {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert_eq!(archive.len(), expected.len());
        for (index, &(name, content)) in expected.iter().enumerate() {
            let mut entry = archive.by_index(index).unwrap();
            assert_eq!(entry.name(), name);
            assert_eq!(entry.is_dir(), name.ends_with('/'));
            assert_eq!(entry.compression(), CompressionMethod::Stored);
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, content, "{name}");
        }
    }

    async fn archive_bytes(response: Response) -> Bytes {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/zip");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(!response.headers().contains_key(header::CONTENT_LENGTH));

        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) =
            std::future::poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
        {
            let chunk = frame.unwrap().into_data().unwrap();
            assert!(chunk.len() <= CHUNK_SIZE);
            bytes.extend_from_slice(&chunk);
        }
        Bytes::from(bytes)
    }

    #[tokio::test]
    async fn d1_streams_ordered_store_archive_with_nested_and_empty_directories() {
        let fixture = Fixture::new("月光 Game");
        let bin = mkdir(&fixture.root, "bin");
        let empty = mkdir(&fixture.root, "empty");
        mkdir(&empty, "nested");
        let large: Vec<_> = (0..CHUNK_SIZE * 2 + 117).map(|i| (i % 251) as u8).collect();
        fs::write(fixture.root.join("z-last.txt"), b"last").unwrap();
        fs::write(bin.join("数据.bin"), &large).unwrap();
        fs::write(bin.join("first.exe"), b"\x00\x80\xff").unwrap();
        fs::write(fixture.root.join("a-first.txt"), b"first").unwrap();
        fs::write(fixture.root.join("zero.dat"), b"").unwrap();

        let response = get(fixture.router(), &fixture.url("/download")).await;
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"___Game.zip\"; filename*=UTF-8''%E6%9C%88%E5%85%89%20Game.zip"
        );
        let bytes = archive_bytes(response).await;
        assert_archive(
            &bytes,
            &[
                ("a-first.txt", b"first"),
                ("bin/first.exe", b"\x00\x80\xff"),
                ("bin/数据.bin", &large),
                ("empty/nested/", b""),
                ("z-last.txt", b"last"),
                ("zero.dat", b""),
            ],
        );
        assert_eq!(&bytes[4..6], &20u16.to_le_bytes());
        assert_eq!(&bytes[6..8], &0x0808u16.to_le_bytes());
        let descriptor = 30 + "a-first.txt".len() + b"first".len();
        assert_eq!(
            &bytes[descriptor..descriptor + 4],
            &0x0807_4b50u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 16..descriptor + 20],
            &0x0403_4b50u32.to_le_bytes()
        );
    }

    #[tokio::test]
    async fn d2_streams_valid_empty_archive() {
        let fixture = Fixture::new("Empty");
        let response = get(fixture.router(), &fixture.url("/download")).await;
        let bytes = archive_bytes(response).await;
        assert_eq!(bytes.len(), 22);
        assert_archive(&bytes, &[]);
    }

    #[tokio::test]
    async fn d3_returns_json_404_for_missing_game_or_removed_directory() {
        let fixture = Fixture::new("Missing");
        assert_not_found(get(fixture.router(), "/api/v1/games/missing/download").await).await;
        fs::remove_dir(&fixture.root).unwrap();
        assert_not_found(get(fixture.router(), &fixture.url("/download")).await).await;
        fs::write(&fixture.root, b"replacement file").unwrap();
        assert_not_found(get(fixture.router(), &fixture.url("/download")).await).await;
    }

    #[tokio::test]
    async fn d4_skips_symlinks_and_rejects_symlink_root() {
        #[cfg(unix)]
        use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
        #[cfg(windows)]
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let fixture = Fixture::new("Links");
        let outside = mkdir(fixture.temp.path(), "outside");
        let secret = outside.join("secret.txt");
        fs::write(&secret, b"outside content").unwrap();
        fs::write(fixture.root.join("valid.txt"), b"inside content").unwrap();

        let links = [
            symlink_file(&secret, fixture.root.join("linked.txt")),
            symlink_dir(&outside, fixture.root.join("linked_dir")),
            symlink_dir(&fixture.root, fixture.root.join("cycle")),
        ];
        let mut skipped = false;
        for result in links {
            if let Err(error) = result {
                if cfg!(windows)
                    && (error.raw_os_error() == Some(1314)
                        || error.kind() == io::ErrorKind::PermissionDenied)
                {
                    eprintln!("skipping symlink assertions requiring Windows privileges: {error}");
                    skipped = true;
                } else {
                    panic!("could not create symlink: {error}");
                }
            }
        }
        let url = fixture.url("/download");
        let bytes = archive_bytes(get(fixture.router(), &url).await).await;
        assert_archive(&bytes, &[("valid.txt", b"inside content")]);
        if !skipped {
            let moved = fixture.temp.path().join("moved");
            fs::rename(&fixture.root, moved).unwrap();
            symlink_dir(&outside, &fixture.root).unwrap();
            assert_not_found(get(fixture.router(), &url).await).await;

            fs::remove_file(&fixture.cover).unwrap();
            symlink_file(&secret, &fixture.cover).unwrap();
            assert_not_found(get(fixture.router(), &fixture.url("/assets/cover_p")).await).await;
        }
    }

    #[tokio::test]
    async fn d5_streams_zip64_sizes_counts_and_offsets_with_low_thresholds() {
        use axum::extract::rejection::PathRejection;

        let fixture = Fixture::new("Zip64");
        let contents = [b'x'; 70];
        fs::write(fixture.root.join("a.bin"), contents).unwrap();
        mkdir(&fixture.root, "empty");
        fs::write(fixture.root.join("z.txt"), b"small").unwrap();

        let router = Router::new()
            .route(
                "/api/v1/games/{id}/download",
                axum::routing::get(
                    |State(state): State<AppState>, path: Result<Path<String>, PathRejection>| {
                        download_with_limits(
                            state,
                            path,
                            ZipLimits {
                                size: 64,
                                entries: 2,
                            },
                        )
                    },
                ),
            )
            .with_state(fixture.state.clone());
        let bytes = archive_bytes(get(router, &fixture.url("/download")).await).await;
        assert_archive(
            &bytes,
            &[("a.bin", &contents), ("empty/", b""), ("z.txt", b"small")],
        );

        let local_extra = 30 + "a.bin".len();
        assert_eq!(&bytes[4..6], &45u16.to_le_bytes());
        assert_eq!(&bytes[18..26], &[0xff; 8]);
        assert_eq!(&bytes[28..30], &20u16.to_le_bytes());
        assert_eq!(&bytes[local_extra..local_extra + 4], &[1, 0, 16, 0]);
        assert_eq!(&bytes[local_extra + 4..local_extra + 20], &[0; 16]);
        let descriptor = local_extra + 20 + contents.len();
        assert_eq!(
            &bytes[descriptor..descriptor + 4],
            &0x0807_4b50u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 4..descriptor + 8],
            &crc32fast::hash(&contents).to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 8..descriptor + 16],
            &70u64.to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 16..descriptor + 24],
            &70u64.to_le_bytes()
        );

        let eocd = bytes.len() - 22;
        let locator = eocd - 20;
        let zip64_eocd = locator - 56;
        assert_eq!(
            &bytes[zip64_eocd..zip64_eocd + 4],
            &0x0606_4b50u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[zip64_eocd + 32..zip64_eocd + 40],
            &3u64.to_le_bytes()
        );
        let cd_offset =
            u64::from_le_bytes(bytes[zip64_eocd + 48..locator].try_into().unwrap()) as usize;
        let second = cd_offset + 46 + "a.bin".len() + 20;
        assert_eq!(&bytes[second..second + 4], &0x0201_4b50u32.to_le_bytes());
        assert_eq!(&bytes[second + 42..second + 46], &[0xff; 4]);
        let offset_extra = second + 46 + "empty/".len();
        assert_eq!(&bytes[offset_extra..offset_extra + 4], &[1, 0, 8, 0]);
        assert_eq!(
            &bytes[offset_extra + 4..offset_extra + 12],
            &((descriptor + 24) as u64).to_le_bytes()
        );
        assert_eq!(&bytes[locator..locator + 4], &0x0706_4b50u32.to_le_bytes());
        assert_eq!(
            &bytes[locator + 8..locator + 16],
            &(zip64_eocd as u64).to_le_bytes()
        );
        assert_eq!(&bytes[eocd..eocd + 4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(&bytes[eocd + 8..eocd + 20], &[0xff; 12]);
    }

    #[tokio::test]
    async fn d6_encodes_special_download_names_and_pure_chinese_fallback() {
        let fixture = Fixture::new("Header Fixture");
        for (name, fallback, encoded) in [
            (
                "Game \"月\" 100%'",
                "Game_____100__",
                "Game%20%22%E6%9C%88%22%20100%25%27",
            ),
            ("中文", fixture.id.as_str(), "%E4%B8%AD%E6%96%87"),
        ] {
            // Windows forbids quotes in on-disk names. Inject the indexed display name.
            {
                let mut catalog = fixture.state.catalog.write().unwrap();
                let index = catalog.games_by_id[&fixture.id];
                catalog.games[index].folder_name = name.to_owned();
            }
            let response = get(fixture.router(), &fixture.url("/download")).await;
            assert_eq!(response.status(), StatusCode::OK);
            let disposition = response.headers()[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap();
            assert_eq!(
                disposition,
                format!("attachment; filename=\"{fallback}.zip\"; filename*=UTF-8''{encoded}.zip"),
            );
        }
    }
    const RESCAN: &str = "/api/v1/admin/rescan";
    const TOKEN: &str = "Bearer fixture-token";
    const SESSION: &str = "/api/v1/admin/session";
    const ADMIN_LIBRARIES: &str = "/api/v1/admin/libraries";
    const ADMIN_DIRS: &str = "/api/v1/admin/fs/dirs";

    struct AdminFixture {
        temp: TempDir,
        config_path: PathBuf,
        data: PathBuf,
        root: PathBuf,
        id: String,
    }

    impl AdminFixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = mkdir(temp.path(), "repo/original");
            let config_path = temp.path().join("arcadock.toml");
            let data = temp.path().join("data");
            let id = compute_item_id("local", &root);
            let fixture = Self {
                temp,
                config_path,
                data,
                root,
                id,
            };
            fixture.write_config("local");
            fixture
        }

        fn write_config(&self, library: &str) {
            fs::write(
                &self.config_path,
                format!("[[libraries]]\nid = {library:?}\nname = 'Games'\npaths = ['repo']\n",),
            )
            .unwrap();
        }

        fn router(&self, enabled: bool, single_repo: bool) -> Router {
            let config = config::load_from_cli(config::CliArgs {
                config: (!single_repo).then(|| self.config_path.clone()),
                repo_dir: single_repo.then(|| self.temp.path().join("repo")),
                data_dir: Some(self.data.clone()),
                admin_token: enabled.then(|| "fixture-token".into()),
                ..Default::default()
            })
            .unwrap();
            let catalog = scan(&config.libraries, &config.data_dir);
            crate::build_app(AppState::new(Arc::new(config), catalog))
        }

        fn edit_url(&self, suffix: &str) -> String {
            format!("/api/v1/admin/games/{}/{}", self.id, suffix)
        }

        fn public_url(&self, suffix: &str) -> String {
            format!("{GAMES}/{}{suffix}", self.id)
        }

        fn meta_dir(&self) -> PathBuf {
            self.data.join("meta").join(&self.id)
        }
    }

    async fn admin_request(
        router: Router,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: impl Into<Body>,
    ) -> Response {
        let mut request = Request::builder()
            .method(method)
            .uri(url)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, token);
        }
        router
            .oneshot(request.body(body.into()).unwrap())
            .await
            .unwrap()
    }

    async fn assert_error(response: Response, status: StatusCode, code: &str) {
        assert_eq!(json_body(response, status).await["error"]["code"], code);
    }

    #[tokio::test]
    async fn console_routes_require_admin_and_report_config_mode() {
        let fixture = AdminFixture::new();
        let disabled = fixture.router(false, false);
        let health = json_body(
            get(disabled.clone(), "/api/v1/health").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(health["admin_enabled"], false);
        assert_error(
            get(disabled, SESSION).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "ADMIN_DISABLED",
        )
        .await;

        let router = fixture.router(true, false);
        let health = json_body(get(router.clone(), "/api/v1/health").await, StatusCode::OK).await;
        assert_eq!(health["admin_enabled"], true);
        let library_url = format!("{ADMIN_LIBRARIES}/local");
        for (method, url) in [
            ("GET", SESSION),
            ("GET", ADMIN_LIBRARIES),
            ("POST", ADMIN_LIBRARIES),
            ("PUT", &library_url),
            ("DELETE", &library_url),
            ("GET", ADMIN_DIRS),
        ] {
            assert_error(
                admin_request(router.clone(), method, url, None, "").await,
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
            )
            .await;
        }

        for (router, mode, writable) in [
            (router, "file", true),
            (fixture.router(true, true), "single_repo", false),
        ] {
            let response = admin_request(router, "GET", SESSION, Some(TOKEN), "").await;
            assert_eq!(
                json_body(response, StatusCode::OK).await,
                json!({
                    "authenticated": true,
                    "config_mode": mode,
                    "config_writable": writable,
                    "data_dir": fixture.data.to_string_lossy(),
                })
            );
        }
    }

    #[tokio::test]
    async fn admin_libraries_combines_scan_counts_and_live_path_health() {
        let fixture = AdminFixture::new();
        fs::write(fixture.temp.path().join("file"), "fixture").unwrap();
        fs::write(
            &fixture.config_path,
            "[[libraries]]\nid = 'local'\nname = 'Games'\npaths = ['repo', 'offline', 'file']",
        )
        .unwrap();
        let response = admin_request(
            fixture.router(true, false),
            "GET",
            ADMIN_LIBRARIES,
            Some(TOKEN),
            "",
        )
        .await;
        let body = json_body(response, StatusCode::OK).await;
        assert_eq!(body["config_mode"], "file");
        assert_eq!(body["config_writable"], true);
        let library = &body["libraries"][0];
        assert_eq!(library["id"], "local");
        assert_eq!(library["name"], "Games");
        assert_eq!(library["game_count"], 1);
        assert_eq!(library["error_count"], 2);
        for (index, raw, exists, is_dir) in [
            (0, "repo", true, true),
            (1, "offline", false, false),
            (2, "file", true, false),
        ] {
            assert_eq!(
                library["paths"][index],
                json!({
                    "raw": raw,
                    "resolved": fixture.temp.path().join(raw).to_string_lossy(),
                    "exists": exists,
                    "is_dir": is_dir,
                    "readable": is_dir,
                })
            );
        }
    }

    #[tokio::test]
    async fn library_writes_persist_and_immediately_replace_the_public_catalog() {
        let fixture = AdminFixture::new();
        let added = mkdir(fixture.temp.path(), "second/added");
        let updated = mkdir(fixture.temp.path(), "third/updated");
        let added_id = compute_item_id("extra", &added);
        let updated_id = compute_item_id("extra", &updated);
        let meta = mkdir(&fixture.data.join("meta"), &updated_id).join("meta.json");
        fs::write(&meta, r#"{"schema_version":1,"title":"Retained metadata"}"#).unwrap();
        let router = fixture.router(true, false);
        let url = format!("{ADMIN_LIBRARIES}/extra");
        for (method, path, payload, status, library_count, game_id) in [
            (
                "POST",
                ADMIN_LIBRARIES,
                r#"{"id":"extra","name":"Added","paths":["second","second"]}"#,
                StatusCode::CREATED,
                2,
                Some(added_id.as_str()),
            ),
            (
                "PUT",
                &url,
                r#"{"name":"Updated","paths":["third"]}"#,
                StatusCode::OK,
                2,
                Some(updated_id.as_str()),
            ),
            ("DELETE", &url, "", StatusCode::OK, 1, None),
        ] {
            let response = admin_request(router.clone(), method, path, Some(TOKEN), payload).await;
            let body = json_body(response, status).await;
            assert_eq!(body["config_mode"], "file");
            assert_eq!(body["config_writable"], true);
            assert_eq!(body["library_count"], library_count);
            assert_eq!(body["game_count"], library_count);
            assert!(body["scanned_at"].as_str().unwrap().ends_with('Z'));
            assert!(body["duration_ms"].as_u64().is_some());
            assert_eq!(body["scan_errors"], json!([]));
            assert_eq!(body["libraries"].as_array().unwrap().len(), library_count);
            if method == "POST" {
                assert_eq!(body["libraries"][1]["name"], "Added");
                assert_eq!(body["libraries"][1]["paths"].as_array().unwrap().len(), 1);
                assert_eq!(body["libraries"][1]["paths"][0]["raw"], "second");
            } else if method == "PUT" {
                assert_eq!(body["libraries"][1]["id"], "extra");
                assert_eq!(body["libraries"][1]["name"], "Updated");
                assert_eq!(body["libraries"][1]["paths"][0]["raw"], "third");
            }
            let persisted = fixture.router(true, false);
            for instance in [router.clone(), persisted] {
                let response = get(instance, GAMES).await;
                let games = json_body(response, StatusCode::OK).await;
                let games = games["games"].as_array().unwrap();
                assert_eq!(games.len(), library_count);
                for id in [&added_id, &updated_id] {
                    assert_eq!(
                        games.iter().any(|game| game["id"] == id.as_str()),
                        game_id == Some(id.as_str()),
                    );
                }
            }
            let response = get(router.clone(), GAMES).await;
            assert_eq!(
                response.headers()[header::ETAG],
                body["etag"].as_str().unwrap()
            );
        }
        assert!(added.is_dir());
        assert!(updated.is_dir());
        assert!(meta.is_file());
    }

    #[tokio::test]
    async fn invalid_library_writes_leave_config_and_index_intact() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let before = fs::read(&fixture.config_path).unwrap();
        let etag = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        let local = format!("{ADMIN_LIBRARIES}/local");
        let missing = format!("{ADMIN_LIBRARIES}/missing");
        for (method, url, payload, status, code) in [
            (
                "POST",
                ADMIN_LIBRARIES,
                r#"{"id":"local","name":"","paths":[]}"#,
                StatusCode::CONFLICT,
                "LIBRARY_EXISTS",
            ),
            (
                "POST",
                ADMIN_LIBRARIES,
                r#"{"id":"Invalid","name":"Games","paths":["repo"]}"#,
                StatusCode::BAD_REQUEST,
                "INVALID_LIBRARY",
            ),
            (
                "POST",
                ADMIN_LIBRARIES,
                r#"{"id":"extra","name":"  ","paths":["repo"]}"#,
                StatusCode::BAD_REQUEST,
                "INVALID_LIBRARY",
            ),
            (
                "PUT",
                &local,
                r#"{"name":"Games","paths":["  "]}"#,
                StatusCode::BAD_REQUEST,
                "INVALID_LIBRARY",
            ),
            (
                "PUT",
                &local,
                r#"{"name":"Games","paths":[]}"#,
                StatusCode::BAD_REQUEST,
                "INVALID_LIBRARY",
            ),
            (
                "PUT",
                &missing,
                r#"{"name":"Games","paths":["repo"]}"#,
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
            ),
            ("DELETE", &missing, "", StatusCode::NOT_FOUND, "NOT_FOUND"),
            (
                "DELETE",
                &local,
                "",
                StatusCode::BAD_REQUEST,
                "LAST_LIBRARY_FORBIDDEN",
            ),
        ] {
            assert_error(
                admin_request(router.clone(), method, url, Some(TOKEN), payload).await,
                status,
                code,
            )
            .await;
        }
        assert_eq!(fs::read(&fixture.config_path).unwrap(), before);
        assert_eq!(get(router, GAMES).await.headers()[header::ETAG], etag);
    }

    #[tokio::test]
    async fn library_save_failure_preserves_index_and_redacts_config_contents() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let etag = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        let invalid = "admin_token = 'fixture-token' junk";
        fs::write(&fixture.config_path, invalid).unwrap();
        let response = admin_request(
            router.clone(),
            "POST",
            ADMIN_LIBRARIES,
            Some(TOKEN),
            r#"{"id":"extra","name":"Games","paths":["repo"]}"#,
        )
        .await;
        let body = json_body(response, StatusCode::INTERNAL_SERVER_ERROR).await;
        assert_eq!(body["error"]["code"], "CONFIG_SAVE_FAILED");
        assert!(!body.to_string().contains("fixture-token"));
        assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), invalid);
        assert_eq!(get(router, GAMES).await.headers()[header::ETAG], etag);
    }

    #[tokio::test]
    async fn single_repo_library_routes_are_read_only() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, true);
        let response = admin_request(router.clone(), "GET", ADMIN_LIBRARIES, Some(TOKEN), "").await;
        let body = json_body(response, StatusCode::OK).await;
        assert_eq!(body["config_mode"], "single_repo");
        assert_eq!(body["config_writable"], false);
        assert_eq!(body["libraries"][0]["id"], "default");
        assert_eq!(body["libraries"][0]["game_count"], 1);
        assert_eq!(
            body["libraries"][0]["paths"][0]["raw"],
            fixture.temp.path().join("repo").to_string_lossy().as_ref()
        );
        for (method, url) in [
            ("POST", ADMIN_LIBRARIES),
            ("PUT", "/api/v1/admin/libraries/default"),
            ("DELETE", "/api/v1/admin/libraries/default"),
        ] {
            assert_error(
                admin_request(router.clone(), method, url, Some(TOKEN), "").await,
                StatusCode::CONFLICT,
                "CONFIG_READONLY",
            )
            .await;
        }
    }

    async fn browse_as_admin(router: Router, path: &FsPath) -> Response {
        let encoded: String = path
            .to_str()
            .unwrap()
            .bytes()
            .map(|byte| format!("%{byte:02X}"))
            .collect();
        admin_request(
            router,
            "GET",
            &format!("{ADMIN_DIRS}?path={encoded}"),
            Some(TOKEN),
            "",
        )
        .await
    }

    #[tokio::test]
    async fn directory_browser_returns_roots_and_rejects_missing_or_file_paths() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let empty = format!("{ADMIN_DIRS}?path=");
        for url in [ADMIN_DIRS, &empty] {
            let response = admin_request(router.clone(), "GET", url, Some(TOKEN), "").await;
            let body = json_body(response, StatusCode::OK).await;
            assert_eq!(body["current"], Value::Null);
            assert_eq!(body["parent"], Value::Null);
            let roots = body["entries"].as_array().unwrap();
            #[cfg(unix)]
            assert_eq!(
                roots,
                &[json!({"name": "/", "path": "/", "readable": true})]
            );
            #[cfg(windows)]
            {
                let drive = fixture.temp.path().ancestors().last().unwrap();
                assert!(roots
                    .iter()
                    .any(|root| root["path"] == drive.to_string_lossy().as_ref()));
            }
        }
        for path in [
            fixture.temp.path().join("missing"),
            fixture.config_path.clone(),
            fixture.config_path.join("child"),
        ] {
            assert_error(
                browse_as_admin(router.clone(), &path).await,
                StatusCode::NOT_FOUND,
                "DIR_NOT_FOUND",
            )
            .await;
        }
    }

    #[tokio::test]
    async fn directory_browser_sorts_and_limits_regular_subdirectories() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink as symlink_dir;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_dir;

        let fixture = AdminFixture::new();
        let folder = mkdir(fixture.temp.path(), "browse here");
        for index in (0..502).rev() {
            mkdir(&folder, &format!("dir-{index:03}"));
        }
        fs::write(folder.join("a-file"), b"fixture").unwrap();
        let link = folder.join("a-link");
        if let Err(error) = symlink_dir(folder.join("dir-000"), &link) {
            assert!(
                cfg!(windows) && error.raw_os_error() == Some(1314),
                "{error}"
            );
            eprintln!("skipping directory symlink fixture: {error}");
        }
        let response = browse_as_admin(fixture.router(true, false), &folder).await;
        let body = json_body(response, StatusCode::OK).await;
        let current = catalog::normalize_path(&folder);
        assert_eq!(body["current"], current);
        assert_eq!(
            body["parent"],
            FsPath::new(&current)
                .parent()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        let entries = body["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 500);
        for (index, entry) in entries.iter().enumerate() {
            let name = format!("dir-{index:03}");
            assert_eq!(entry["name"], name);
            assert_eq!(
                entry["path"],
                FsPath::new(&current).join(name).to_string_lossy().as_ref()
            );
            assert_eq!(entry["readable"], true);
        }
    }

    #[tokio::test]
    async fn a1_admin_disabled() {
        let fixture = AdminFixture::new();
        assert_error(
            admin_request(
                fixture.router(false, false),
                "POST",
                RESCAN,
                Some(TOKEN),
                "",
            )
            .await,
            StatusCode::SERVICE_UNAVAILABLE,
            "ADMIN_DISABLED",
        )
        .await;
    }

    #[tokio::test]
    async fn a2_admin_rejects_missing_or_invalid_credentials() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        for token in [
            None,
            Some("Basic fixture-token"),
            Some("Bearer"),
            Some("Bearer wrong"),
        ] {
            let response = admin_request(router.clone(), "POST", RESCAN, token, "").await;
            assert_eq!(
                response.headers()[header::WWW_AUTHENTICATE],
                "Bearer realm=\"arcadock\""
            );
            assert_error(response, StatusCode::UNAUTHORIZED, "UNAUTHORIZED").await;
        }
    }

    #[tokio::test]
    async fn a3_rescan_reloads_config_and_replaces_catalog() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let before = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        mkdir(fixture.temp.path(), "repo/new");
        fixture.write_config("updated");
        let response = admin_request(
            router.clone(),
            "POST",
            RESCAN,
            Some("bEaReR   fixture-token"),
            "",
        )
        .await;
        let summary = json_body(response, StatusCode::OK).await;
        assert_eq!(summary["library_count"], 1);
        assert_eq!(summary["game_count"], 2);
        assert!(summary["scanned_at"].as_str().unwrap().ends_with('Z'));
        assert!(summary["duration_ms"].as_u64().is_some());
        assert_eq!(summary["scan_errors"], json!([]));
        let response = get(router, GAMES).await;
        assert_ne!(response.headers()[header::ETAG], before);
        assert_eq!(
            response.headers()[header::ETAG],
            summary["etag"].as_str().unwrap()
        );
        let games = json_body(response, StatusCode::OK).await;
        assert_eq!(games["games"][0]["title"], "new");
        assert_eq!(games["games"][1]["library_id"], "updated");
    }

    #[tokio::test]
    async fn a4_failed_rescan_preserves_old_index_and_hides_toml_source() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let original = get(router.clone(), GAMES).await;
        let etag = original.headers()[header::ETAG].clone();
        let original = body_bytes(original).await;
        fs::write(&fixture.config_path, "admin_token = 'fixture-token' junk").unwrap();

        let response = admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "").await;
        let error = json_body(response, StatusCode::INTERNAL_SERVER_ERROR).await;
        assert_eq!(error["error"]["code"], "CONFIG_RELOAD_FAILED");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("invalid TOML"));
        assert!(!message.contains("fixture-token"));
        let response = get(router, GAMES).await;
        assert_eq!(response.headers()[header::ETAG], etag);
        assert_eq!(body_bytes(response).await, original);
    }

    #[tokio::test]
    async fn a5_rescan_reloads_single_repo() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, true);
        mkdir(fixture.temp.path(), "repo/another");
        fs::remove_dir(&fixture.root).unwrap();
        let response = admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "").await;
        assert_eq!(json_body(response, StatusCode::OK).await["game_count"], 1);
        let games = json_body(get(router, GAMES).await, StatusCode::OK).await;
        assert_eq!(games["games"][0]["folder_name"], "another");
        assert_eq!(games["games"][0]["library_id"], "default");
    }

    #[tokio::test]
    async fn a6_unknown_api_routes_return_json_404() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        for path in ["/api", "/api/", "/api/v1/not-exists"] {
            assert_not_found(get(router.clone(), path).await).await;
            assert_not_found(admin_request(router.clone(), "POST", path, None, "").await).await;
        }
    }

    #[tokio::test]
    async fn m1_executables_are_authorized_sorted_and_limited() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink as symlink_file;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_file;

        let fixture = AdminFixture::new();
        let bin = mkdir(&fixture.root, "bin");
        for name in ["z.EXE", "a.cmd", "ignore.txt"] {
            fs::write(fixture.root.join(name), "").unwrap();
        }
        fs::write(bin.join("a.BAT"), "").unwrap();
        fs::write(mkdir(&bin, "sub").join("start.Sh"), "").unwrap();
        let outside = fixture.temp.path().join("outside.exe");
        fs::write(&outside, "").unwrap();
        if let Err(error) = symlink_file(outside, fixture.root.join("linked.exe")) {
            assert!(
                cfg!(windows)
                    && (error.raw_os_error() == Some(1314)
                        || error.kind() == io::ErrorKind::PermissionDenied),
                "{error}"
            );
            eprintln!("skipping executable symlink fixture requiring Windows privileges: {error}");
        }
        let url = fixture.edit_url("executables");
        let router = fixture.router(true, false);
        for token in [None, Some("Bearer wrong")] {
            assert_error(
                admin_request(router.clone(), "GET", &url, token, "").await,
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
            )
            .await;
        }
        assert_error(
            admin_request(fixture.router(false, false), "GET", &url, Some(TOKEN), "").await,
            StatusCode::SERVICE_UNAVAILABLE,
            "ADMIN_DISABLED",
        )
        .await;
        let response = admin_request(router.clone(), "GET", &url, Some(TOKEN), "").await;
        let json = json_body(response, StatusCode::OK).await;
        assert_eq!(
            json["executables"],
            json!([
                {"path": "a.cmd", "working_dir": ""},
                {"path": "z.EXE", "working_dir": ""},
                {"path": "bin/a.BAT", "working_dir": "bin"},
                {"path": "bin/sub/start.Sh", "working_dir": "bin/sub"},
            ])
        );
        for i in 0..100 {
            fs::write(bin.join(format!("candidate-{i:03}.exe")), "").unwrap();
        }
        let response = admin_request(router, "GET", &url, Some(TOKEN), "").await;
        let json = json_body(response, StatusCode::OK).await;
        let executables = json["executables"].as_array().unwrap();
        assert_eq!(executables.len(), 100);
        assert_eq!(executables[99]["path"], "bin/candidate-096.exe");
    }

    #[tokio::test]
    async fn m2_saves_meta_and_immediately_updates_detail_and_etag() {
        let fixture = AdminFixture::new();
        fs::write(fixture.root.join("launch.exe"), "source").unwrap();
        mkdir(fixture.temp.path(), "repo/also-installed");
        let router = fixture.router(true, false);
        let before = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        let response = admin_request(router.clone(), "PUT", &fixture.edit_url("meta"), Some(TOKEN),
            r#"{"schema_version":5,"title":"Updated","sort_title":"A Game","launch":{"exe":"launch.exe"}}"#,
        ).await;
        let updated = json_body(response, StatusCode::OK).await;
        assert_eq!(updated["title"], "Updated");
        assert_eq!(updated["launch"]["exe"], "launch.exe");
        assert_eq!(updated["file_count"], 1);
        let meta = fixture.meta_dir();
        let saved: Value =
            serde_json::from_slice(&fs::read(meta.join("meta.json")).unwrap()).unwrap();
        assert_eq!(saved["schema_version"], 1);
        assert!(!meta.join("meta.json.tmp").exists());
        assert_eq!(
            json_body(
                get(router.clone(), &fixture.public_url("")).await,
                StatusCode::OK
            )
            .await,
            updated
        );
        let response = get(router.clone(), GAMES).await;
        let updated_etag = response.headers()[header::ETAG].clone();
        assert_ne!(updated_etag, before);
        assert_eq!(
            json_body(response, StatusCode::OK).await["games"][0]["id"],
            fixture.id
        );
        let response = admin_request(router, "POST", RESCAN, Some(TOKEN), "").await;
        assert_eq!(
            json_body(response, StatusCode::OK).await["etag"],
            updated_etag.to_str().unwrap()
        );
        assert_eq!(
            fs::read(fixture.root.join("launch.exe")).unwrap(),
            b"source"
        );
        assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 1);

        let mut config = config::load_from_cli(config::CliArgs {
            config: Some(fixture.config_path.clone()),
            data_dir: Some(fixture.root.join("nested-data")),
            admin_token: Some("fixture-token".into()),
            ..Default::default()
        })
        .unwrap();
        config.libraries.clear();
        let catalog = scan(&config.libraries, &config.data_dir);
        let router = crate::build_app(AppState::new(Arc::new(config), catalog));
        let response = admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "").await;
        assert_eq!(response.status(), StatusCode::OK);
        let response =
            admin_request(router, "PUT", &fixture.edit_url("meta"), Some(TOKEN), "{}").await;
        assert_error(
            response,
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
        )
        .await;
        assert!(!fixture.root.join("nested-data").exists());
    }

    #[tokio::test]
    async fn m3_rejects_unsafe_launch_paths_before_writing() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        for launch in [
            json!({"exe": "../secret.exe"}),
            json!({"exe": "/etc/program.exe"}),
            json!({"working_dir": "bin\\..\\temp"}),
            json!({"working_dir": "C:\\Windows"}),
            json!({"working_dir": "\\\\host\\share"}),
            json!({"exe": "C:relative.exe"}),
        ] {
            let response = admin_request(
                router.clone(),
                "PUT",
                &fixture.edit_url("meta"),
                Some(TOKEN),
                json!({"launch": launch}).to_string(),
            )
            .await;
            assert_error(response, StatusCode::BAD_REQUEST, "INVALID_META").await;
        }
        assert!(!fixture.data.exists());
    }

    #[tokio::test]
    async fn m4_repairs_bad_meta_and_clears_game_scan_error() {
        let fixture = AdminFixture::new();
        let broken = mkdir(fixture.temp.path(), "repo/other-broken");
        let other_id = compute_item_id("local", &broken);
        let other_meta = mkdir(&fixture.data.join("meta"), &other_id);
        fs::write(other_meta.join("meta.json"), "{broken").unwrap();
        fs::create_dir_all(fixture.meta_dir()).unwrap();
        fs::write(fixture.meta_dir().join("meta.json"), "{broken").unwrap();
        let router = fixture.router(true, false);
        let health = "/api/v1/health";
        assert_eq!(
            json_body(get(router.clone(), health).await, StatusCode::OK).await["scan_errors"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let response = admin_request(
            router.clone(),
            "PUT",
            &fixture.edit_url("meta"),
            Some(TOKEN),
            r#"{"title":"Repaired"}"#,
        )
        .await;
        assert_eq!(
            json_body(response, StatusCode::OK).await["title"],
            "Repaired"
        );
        let body = json_body(get(router.clone(), health).await, StatusCode::OK).await;
        assert_eq!(body["scan_errors"].as_array().unwrap().len(), 1);
        assert_eq!(body["scan_errors"][0]["item_id"], other_id);
        let body = json_body(get(router, "/api/v1/libraries").await, StatusCode::OK).await;
        assert_eq!(body["libraries"][0]["error_count"], 1);
    }

    #[tokio::test]
    async fn m5_uploads_and_replaces_images_with_size_and_format_validation() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let url = fixture.edit_url("assets/cover_p");
        assert_not_found(
            admin_request(
                router.clone(),
                "PUT",
                &fixture.edit_url("assets/invalid"),
                Some(TOKEN),
                IMAGE,
            )
            .await,
        )
        .await;
        assert_error(
            admin_request(router.clone(), "PUT", &url, Some(TOKEN), "invalid").await,
            StatusCode::BAD_REQUEST,
            "INVALID_IMAGE",
        )
        .await;
        let mut max_image = vec![0; MAX_IMAGE_BYTES + 1];
        max_image[..IMAGE.len()].copy_from_slice(IMAGE);
        assert_error(
            admin_request(router.clone(), "PUT", &url, Some(TOKEN), max_image.clone()).await,
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
        )
        .await;
        max_image.pop();
        assert!(!fixture.data.exists());

        let public = fixture.public_url("/assets/cover_p");
        let assets = fixture.meta_dir().join("assets");
        let mut etag = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        for (ext, image) in [
            ("png", max_image.as_slice()),
            ("jpg", &b"\xff\xd8\xffjpeg"[..]),
            ("webp", &b"RIFF\x00\x00\x00\x00WEBP"[..]),
        ] {
            let response =
                admin_request(router.clone(), "PUT", &url, Some(TOKEN), image.to_vec()).await;
            assert_eq!(
                json_body(response, StatusCode::OK).await,
                json!({"assets":{"cover_p":public}})
            );
            assert_eq!(
                fs::read(assets.join(format!("cover_p.{ext}"))).unwrap(),
                image
            );
            assert_eq!(fs::read_dir(&assets).unwrap().count(), 1);
            let current = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
            assert_ne!(current, etag);
            etag = current;
        }
        assert_eq!(
            body_bytes(get(router, &public).await).await,
            b"RIFF\x00\x00\x00\x00WEBP".as_slice()
        );
    }

    #[tokio::test]
    async fn m6_deletes_assets_and_updates_etag_idempotently() {
        let fixture = AdminFixture::new();
        let images = mkdir(&fixture.meta_dir(), "assets");
        fs::write(images.join("logo.png"), IMAGE).unwrap();
        fs::write(images.join("logo.jpeg"), b"\xff\xd8\xff").unwrap();
        fs::write(images.join("icon.png"), IMAGE).unwrap();
        let router = fixture.router(true, false);
        let before = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        let url = fixture.edit_url("assets/logo");
        let expected = json!({"assets":{"icon":fixture.public_url("/assets/icon")}});
        let first = admin_request(router.clone(), "DELETE", &url, Some(TOKEN), "").await;
        assert_eq!(json_body(first, StatusCode::OK).await, expected);
        let after = get(router.clone(), GAMES).await.headers()[header::ETAG].clone();
        assert_ne!(before, after);
        assert_not_found(get(router.clone(), &fixture.public_url("/assets/logo")).await).await;
        let second = admin_request(router.clone(), "DELETE", &url, Some(TOKEN), "").await;
        assert_eq!(json_body(second, StatusCode::OK).await, expected);
        assert_eq!(get(router, GAMES).await.headers()[header::ETAG], after);
        assert_eq!(fs::read_dir(images).unwrap().count(), 1);
    }
}
