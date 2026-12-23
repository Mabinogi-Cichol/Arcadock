use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex as SyncMutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Instant, SystemTime};

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, JsonRejection, PathRejection, QueryRejection};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::auth::{
    AuthError, AuthStore, CreateUserInput, LibraryAccess, Theme, UpdateUserInput, UserDto,
    UserPreferences, UserRole,
};
use crate::catalog::{self, AssetSlot, Catalog, GameRecord, LibrarySnapshot, RawMetaFile};
use crate::config::{
    self, normalize_fallback_language, normalize_language, validate_scan_config,
    validate_scraper_config, AppConfig, ConfigError, LibraryConfig, ScanConfig, ScrapeMode,
    ScraperConfig, SystemSettings,
};
use crate::db::{Db, DbError, LibraryScanStats};
use crate::distribution::{self, DistributionError, ZipLimits};
use crate::plugin::{
    jobs::{JobStartError, ScrapeJobManager},
    run_local,
    runtime::FetchRequest,
    settings::{NetworkSettings, PluginSettings},
    ScraperManager, SettingsError,
};

use crate::util::{format_utc, hex_encode, LibraryWriteLocks};

const SESSION_COOKIE_NAME: &str = "arcadock_session";
const REMEMBER_ME_MAX_AGE_SECS: u64 = 34_560_000;

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Principal {
    User {
        user: UserDto,
        session_id: String,
        #[allow(dead_code)]
        raw_token: String,
        #[allow(dead_code)]
        remember_me: bool,
    },
    LegacyAdminToken,
}

impl fmt::Debug for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User {
                user,
                session_id,
                raw_token: _,
                remember_me,
            } => f
                .debug_struct("Principal::User")
                .field("user", user)
                .field("session_id", session_id)
                .field("raw_token", &"[REDACTED]")
                .field("remember_me", remember_me)
                .finish(),
            Self::LegacyAdminToken => write!(f, "Principal::LegacyAdminToken"),
        }
    }
}

impl Principal {
    pub fn is_admin(&self) -> bool {
        matches!(self, Self::LegacyAdminToken)
            || matches!(self, Self::User { user, .. } if user.role == UserRole::Admin)
    }

    pub fn can_access_library(&self, library_id: &str) -> bool {
        match self {
            Self::LegacyAdminToken => true,
            Self::User { user, .. } => {
                user.role == UserRole::Admin || user.library_access.allows(library_id)
            }
        }
    }

    pub fn actor_user_id(&self) -> Option<&str> {
        match self {
            Self::User { user, .. } => Some(&user.id),
            Self::LegacyAdminToken => None,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        match self {
            Self::User { session_id, .. } => Some(session_id),
            Self::LegacyAdminToken => None,
        }
    }

    /// Generates a deterministic visibility fingerprint for ETag scoping so
    /// switching accounts or changing library permissions invalidates 304 caches.
    pub fn visibility_fingerprint(&self, all_library_ids: &[String]) -> String {
        if self.is_admin() {
            return "all".to_owned();
        }
        let visible: BTreeSet<&str> = all_library_ids
            .iter()
            .map(String::as_str)
            .filter(|id| self.can_access_library(id))
            .collect();
        let mut hasher = Sha256::new();
        hasher.update(b"selected\0");
        for id in visible {
            hasher.update(id.as_bytes());
            hasher.update(b"\n");
        }
        format!("sel:{}", hex_encode(&hasher.finalize()))
    }
}

#[derive(Clone, Debug, Default)]
struct LibraryScanState {
    active_count: usize,
    progress: Option<catalog::ScanProgress>,
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub catalog: Arc<RwLock<Catalog>>,
    pub auth: Arc<AuthStore>,
    pub scraper: Arc<ScraperManager>,
    pub scrape_jobs: Arc<ScrapeJobManager>,
    pub rescan_lock: Arc<Mutex<()>>,
    db: Db,
    library_write_locks: LibraryWriteLocks,
    scanning_libraries: Arc<RwLock<BTreeMap<String, LibraryScanState>>>,
    admin_digest: Option<[u8; 32]>,
}

impl AppState {
    pub fn new(
        config: Arc<AppConfig>,
        catalog: Catalog,
        db: Db,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let auth = Arc::new(AuthStore::load(db.clone())?);
        let settings = PluginSettings::load(&db)?;
        let scrape_jobs = Arc::new(ScrapeJobManager::load(db.clone())?);
        let library_write_locks = LibraryWriteLocks::default();
        let admin_digest = config
            .admin_token
            .as_deref()
            .filter(|token| !token.trim().is_empty())
            .map(|token| Sha256::digest(token).into());
        let catalog = Arc::new(RwLock::new(catalog));
        let scraper = Arc::new(ScraperManager::new(
            config.data_dir.clone(),
            catalog.clone(),
            db.clone(),
            library_write_locks.clone(),
            settings,
        ));
        Ok(Self {
            config,
            catalog,
            scraper,
            scrape_jobs,
            auth,
            rescan_lock: Arc::new(Mutex::new(())),
            db,
            library_write_locks,
            scanning_libraries: Arc::default(),
            admin_digest,
        })
    }

    fn library_write_lock(&self, id: &str) -> Arc<SyncMutex<()>> {
        self.library_write_locks.for_library(id)
    }

    fn is_library_scanning(&self, id: &str) -> bool {
        self.scanning_libraries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
    }

    fn update_scan_progress(&self, id: &str, progress: catalog::ScanProgress) {
        let mut scans = self
            .scanning_libraries
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(state) = scans.get_mut(id) {
            state.progress = Some(progress);
        }
    }

    fn library_scan_progress(&self, id: &str) -> Option<catalog::ScanProgress> {
        self.scanning_libraries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .and_then(|state| state.progress.clone())
    }

    fn library_id(&self, key: &str) -> Result<String, ApiError> {
        self.read_catalog()
            .get_library(key)
            .map(|library| library.id.clone())
            .ok_or(LIBRARY_NOT_FOUND)
    }

    fn resolve_scraper_config(&self, mut config: ScraperConfig) -> Result<ScraperConfig, DbError> {
        config.inherit_languages(self.db.system_settings()?);
        Ok(config)
    }

    fn try_begin_scan(&self, id: &str) -> bool {
        let mut scans = self
            .scanning_libraries
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if scans.contains_key(id) {
            return false;
        }
        scans.insert(
            id.to_owned(),
            LibraryScanState {
                active_count: 1,
                progress: None,
            },
        );
        true
    }

    fn finish_scan(&self, id: &str) {
        let mut scans = self
            .scanning_libraries
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let state = scans.get_mut(id).expect("queued library scan");
        state.active_count -= 1;
        if state.active_count == 0 {
            scans.remove(id);
        }
    }

    pub fn spawn_library_scans(&self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        {
            let mut scanning = self
                .scanning_libraries
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            for id in &ids {
                scanning.entry(id.clone()).or_default().active_count += 1;
            }
        }
        self.spawn_scans(ids, None);
    }

    fn spawn_scans(&self, ids: Vec<String>, mode: Option<LibraryScanMode>) {
        let state = self.clone();
        tokio::spawn(async move {
            for id in ids {
                let scan_state = state.clone();
                let scan_id = id.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let lock = scan_state.library_write_lock(&scan_id);
                    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let result = scan_state.scan_and_scrape(&scan_id, mode);
                    scan_state.finish_scan(&scan_id);
                    result
                })
                .await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::error!(library_id = %id, %error, "library scan failed")
                    }
                    Err(error) => {
                        state.finish_scan(&id);
                        tracing::error!(library_id = %id, %error, "library scan task failed")
                    }
                }
            }
        });
    }

    // The caller holds the library write lock.
    fn scan_and_scrape(&self, id: &str, mode: Option<LibraryScanMode>) -> Result<(), DbError> {
        let Some(library) = self.db.get_library(id)? else {
            return Ok(());
        };
        if mode.is_none() && library.scan.last_scanned_at.is_some() {
            return Ok(());
        }
        self.scan_library(&library.config)?;
        let scraper = self.resolve_scraper_config(library.config.scraper)?;
        let (mode, missing_only) = match mode.unwrap_or_default() {
            LibraryScanMode::Incremental => (ScrapeMode::FillMissing, true),
            LibraryScanMode::FillMissing => (ScrapeMode::FillMissing, false),
            LibraryScanMode::ReplaceAll => (ScrapeMode::ReplaceAll, false),
        };
        match self.scrape_jobs.start_library_scrape_with_mode(
            &self.scraper,
            id,
            &scraper,
            mode,
            missing_only,
        ) {
            Ok(_) | Err(JobStartError::Conflict) => Ok(()),
            Err(JobStartError::Storage(error)) => Err(error),
        }
    }

    // The caller holds the library write lock through both the scan and publication.
    fn scan_library(&self, library: &LibraryConfig) -> Result<(), DbError> {
        let started = Instant::now();
        let (snapshot, games, errors) = catalog::scan_single_library_with_progress(
            library,
            &self.config.data_dir,
            |progress| {
                self.update_scan_progress(&library.id, progress);
            },
        );
        let scanned_at = format_utc(SystemTime::now());
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stats = LibraryScanStats {
            game_count: snapshot.game_count as u64,
            error_count: snapshot.error_count as u64,
            total_size_bytes: snapshot.total_size_bytes,
            last_scanned_at: Some(scanned_at.clone()),
            last_duration_ms: duration_ms,
        };
        let stored: Vec<_> = games
            .iter()
            .map(|game| game.to_stored(&scanned_at))
            .collect();
        self.db
            .replace_library_scan(&library.id, &stats, &stored, &errors, &scanned_at)?;
        tracing::info!(library_id = %library.id, game_count = snapshot.game_count,
            error_count = snapshot.error_count, duration_ms, "library scan finished");
        self.catalog
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .replace_library(
                &library.id,
                snapshot,
                games,
                errors,
                scanned_at,
                duration_ms,
            );
        Ok(())
    }

    fn read_catalog(&self) -> RwLockReadGuard<'_, Catalog> {
        self.catalog.read().unwrap_or_else(PoisonError::into_inner)
    }
}

const SCAN_PREVIEW_SLUG: &str = "scan-preview";

pub(crate) fn reserved_library_slug(slug: &str) -> bool {
    slug == SCAN_PREVIEW_SLUG
}

pub fn api_router(state: AppState) -> Router {
    let public_routes = Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/v1/auth/setup", post(auth_setup))
        .route("/api/v1/auth/login", post(auth_login))
        .route("/api/v1/auth/logout", post(auth_logout));

    let authed_routes = Router::new()
        .route("/api/v1/meta", get(api_meta))
        .route("/api/v1/auth/me", get(auth_me))
        .route("/api/v1/auth/preferences", put(auth_update_preferences))
        .route("/api/v1/auth/password", put(auth_change_password))
        .route("/api/v1/auth/sessions", get(auth_list_sessions))
        .route("/api/v1/auth/sessions/{id}", delete(auth_revoke_session))
        .route("/api/v1/libraries", get(list_libraries))
        .route("/api/v1/libraries/{id}", get(get_library))
        .route("/api/v1/libraries/{id}/cover", get(get_library_cover))
        .route("/api/v1/games", get(list_games))
        .route("/api/v1/games/{id}", get(get_game))
        .route("/api/v1/games/{id}/download", get(download_game))
        .route("/api/v1/games/{id}/assets/{slot}", get(get_asset))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    let admin_routes = Router::new()
        .route("/api/v1/admin/overview", get(admin_overview))
        .route(
            "/api/v1/admin/settings",
            get(admin_get_settings).put(admin_update_settings),
        )
        .route("/api/v1/admin/rescan", post(rescan))
        .route("/api/v1/admin/session", get(admin_session))
        .route(
            "/api/v1/admin/libraries",
            get(admin_libraries).post(create_library),
        )
        .route(
            &format!("/api/v1/admin/libraries/{SCAN_PREVIEW_SLUG}"),
            post(scan_preview),
        )
        .route(
            "/api/v1/admin/libraries/{id}",
            get(admin_get_library)
                .put(update_library)
                .delete(delete_library),
        )
        .route("/api/v1/admin/libraries/{id}/rescan", post(rescan_library))
        .route(
            "/api/v1/admin/libraries/{id}/cover",
            put(put_library_cover)
                .layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES))
                .delete(delete_library_cover),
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
        .route(
            "/api/v1/admin/users",
            get(admin_list_users).post(admin_create_user),
        )
        .route(
            "/api/v1/admin/users/{id}",
            put(admin_update_user).delete(admin_delete_user),
        )
        .route(
            "/api/v1/admin/users/{id}/reset-password",
            post(admin_reset_user_password),
        )
        .route("/api/v1/admin/plugins", get(admin_plugins))
        .route("/api/v1/admin/plugins/settings", put(update_plugin_network))
        .route("/api/v1/admin/plugins/{id}", put(update_plugin))
        .route("/api/v1/admin/plugins/{id}/test", post(test_plugin))
        .route("/api/v1/admin/plugins/reload", post(reload_plugins))
        .route(
            "/api/v1/admin/games/{id}/scrape/search",
            post(search_scraper_game),
        )
        .route(
            "/api/v1/admin/games/{id}/scrape/apply",
            post(apply_scraper_game),
        )
        .route(
            "/api/v1/admin/games/{id}/scrape/auto",
            post(auto_scraper_game),
        )
        .route(
            "/api/v1/admin/libraries/{id}/scrape",
            post(start_scrape_job),
        )
        .route("/api/v1/admin/scrape/jobs", get(list_scrape_jobs))
        .route("/api/v1/admin/scrape/jobs/{job_id}", get(get_scrape_job))
        .route(
            "/api/v1/admin/scrape/jobs/{job_id}/cancel",
            post(cancel_scrape_job),
        )
        .route_layer(middleware::from_fn(require_admin))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .merge(public_routes)
        .merge(authed_routes)
        .merge(admin_routes)
        .route_layer(middleware::from_fn(csrf_protect))
        .with_state(state)
}

#[derive(Debug)]
pub(crate) enum ApiError {
    NotFound(&'static str),
    BadQuery,
    BadRequest(&'static str),
    Conflict(&'static str),
    ScrapeFailed,
    InvalidScraperConfig(String),
    Internal,
    Unauthorized,
    Forbidden,
    CsrfRejected,
    SetupRequired,
    InvalidUsername,
    InvalidPassword,
    InvalidCredentials,
    UserDisabled,
    UserNotFound,
    AlreadyInitialized,
    UsernameExists,
    LastAdminForbidden,
    SelfOperationForbidden,
    RateLimited,
    AuthStoreFailed,
    InvalidLibrary,
    InvalidScanConfig(String),
    LastLibraryForbidden,
    DirNotFound,
    ConfigReadOnly,
    LibraryExists,
    ConfigSaveFailed,
    InvalidMeta,
    InvalidImage,
    PayloadTooLarge,
}

impl From<DistributionError> for ApiError {
    fn from(error: DistributionError) -> Self {
        match error {
            DistributionError::AssetNotFound => ASSET_NOT_FOUND,
            DistributionError::DirectoryNotFound => DIRECTORY_NOT_FOUND,
            DistributionError::Internal => Self::Internal,
        }
    }
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        tracing::error!(%error, "database operation failed");
        Self::Internal
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::InvalidUsername => Self::InvalidUsername,
            AuthError::InvalidPassword => Self::InvalidPassword,
            AuthError::InvalidCredentials => Self::InvalidCredentials,
            AuthError::UserDisabled => Self::UserDisabled,
            AuthError::UserNotFound => Self::UserNotFound,
            AuthError::SessionNotFound => Self::NotFound("session not found"),
            AuthError::AlreadyInitialized => Self::AlreadyInitialized,
            AuthError::UsernameExists => Self::UsernameExists,
            AuthError::LastAdminForbidden => Self::LastAdminForbidden,
            AuthError::SelfOperationForbidden => Self::SelfOperationForbidden,
            AuthError::RateLimited => Self::RateLimited,
            AuthError::Storage(message) => {
                tracing::error!(%message, "auth store operation failed");
                Self::AuthStoreFailed
            }
        }
    }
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
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "BAD_REQUEST", message),
            Self::Conflict(message) => (StatusCode::CONFLICT, "CONFLICT", message),
            Self::ScrapeFailed => (
                StatusCode::BAD_GATEWAY,
                "SCRAPE_FAILED",
                "plugin operation failed",
            ),
            Self::InvalidScraperConfig(ref message) => (
                StatusCode::BAD_REQUEST,
                "INVALID_SCRAPER_CONFIG",
                message.as_str(),
            ),
            Self::InvalidScanConfig(ref message) => (
                StatusCode::BAD_REQUEST,
                "INVALID_SCAN_CONFIG",
                message.as_str(),
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "internal server error",
            ),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "authentication is required",
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "admin privileges are required",
            ),
            Self::CsrfRejected => (
                StatusCode::FORBIDDEN,
                "CSRF_REJECTED",
                "cross-site request rejected",
            ),
            Self::SetupRequired => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SETUP_REQUIRED",
                "initial admin setup is required",
            ),
            Self::InvalidUsername => (
                StatusCode::BAD_REQUEST,
                "INVALID_USERNAME",
                "invalid username format",
            ),
            Self::InvalidPassword => (
                StatusCode::BAD_REQUEST,
                "INVALID_PASSWORD",
                "invalid password",
            ),
            Self::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "INVALID_CREDENTIALS",
                "invalid username or password",
            ),
            Self::UserDisabled => (
                StatusCode::FORBIDDEN,
                "USER_DISABLED",
                "user account is disabled",
            ),
            Self::UserNotFound => (StatusCode::NOT_FOUND, "USER_NOT_FOUND", "user not found"),
            Self::AlreadyInitialized => (
                StatusCode::CONFLICT,
                "ALREADY_INITIALIZED",
                "instance is already initialized",
            ),
            Self::UsernameExists => (
                StatusCode::CONFLICT,
                "USERNAME_EXISTS",
                "username already exists",
            ),
            Self::LastAdminForbidden => (
                StatusCode::BAD_REQUEST,
                "LAST_ADMIN_FORBIDDEN",
                "at least one enabled admin is required",
            ),
            Self::SelfOperationForbidden => (
                StatusCode::BAD_REQUEST,
                "SELF_OPERATION_FORBIDDEN",
                "cannot disable or delete the current admin account",
            ),
            Self::RateLimited => (
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "too many failed login attempts",
            ),
            Self::AuthStoreFailed => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "AUTH_STORE_FAILED",
                "failed to persist authentication state",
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

fn scoped_etag(base_etag: &str, fingerprint: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(base_etag.as_bytes());
    hasher.update(b"\0");
    hasher.update(fingerprint.as_bytes());
    let digest = hasher.finalize();
    format!("\"{}\"", hex_encode(&digest[..16]))
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .filter(|token| !token.is_empty())
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let Some((name, val)) = pair.trim().split_once('=') else {
                continue;
            };
            if name.trim() == SESSION_COOKIE_NAME {
                let token = val.trim();
                if !token.is_empty() {
                    return Some(token.to_owned());
                }
            }
        }
    }
    None
}

fn is_https_request(headers: &HeaderMap, uri_scheme: Option<&str>) -> bool {
    if let Some(proto) = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
    {
        if proto.eq_ignore_ascii_case("https") {
            return true;
        }
    }
    uri_scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
}

fn build_session_cookie(raw_token: &str, remember_me: bool, secure: bool) -> HeaderValue {
    let mut cookie = format!("{SESSION_COOKIE_NAME}={raw_token}; HttpOnly; Path=/; SameSite=Lax");
    if remember_me {
        cookie.push_str(&format!("; Max-Age={REMEMBER_ME_MAX_AGE_SECS}"));
    }
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie)
        .expect("session cookie contains only valid ASCII header characters")
}

fn build_clear_session_cookie(secure: bool) -> HeaderValue {
    HeaderValue::from_static(if secure {
        "arcadock_session=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0; Secure"
    } else {
        "arcadock_session=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0"
    })
}

fn request_user_agent(headers: &HeaderMap) -> &str {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

fn origin_host_port(origin: &str) -> Option<&str> {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    if scheme.eq_ignore_ascii_case("http") {
        Some(authority.strip_suffix(":80").unwrap_or(authority))
    } else if scheme.eq_ignore_ascii_case("https") {
        Some(authority.strip_suffix(":443").unwrap_or(authority))
    } else {
        Some(authority)
    }
}

fn header_host_matches(origin_authority: &str, headers: &HeaderMap) -> bool {
    let host_match = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .is_some_and(|host| host.eq_ignore_ascii_case(origin_authority));
    if host_match {
        return true;
    }
    headers
        .get("x-forwarded-host")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .is_some_and(|host| host.eq_ignore_ascii_case(origin_authority))
}

async fn csrf_protect(request: Request, next: Next) -> Result<Response, ApiError> {
    let is_write = matches!(
        *request.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if !is_write || extract_bearer_token(request.headers()).is_some() {
        return Ok(next.run(request).await);
    }

    let headers = request.headers();
    if let Some(origin_value) = headers.get(header::ORIGIN) {
        let origin = origin_value.to_str().map_err(|_| ApiError::CsrfRejected)?;
        let authority = origin_host_port(origin).ok_or(ApiError::CsrfRejected)?;
        if !header_host_matches(authority, headers) {
            return Err(ApiError::CsrfRejected);
        }
    } else if let Some(sec_fetch_site) = headers.get("sec-fetch-site") {
        let value = sec_fetch_site
            .to_str()
            .map_err(|_| ApiError::CsrfRejected)?;
        if value.trim().eq_ignore_ascii_case("cross-site") {
            return Err(ApiError::CsrfRejected);
        }
    }

    Ok(next.run(request).await)
}

async fn require_auth(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let secure = is_https_request(request.headers(), request.uri().scheme_str());
    if let Some(raw_token) = extract_session_cookie(request.headers()) {
        if let Some(session) = state.auth.authenticate_token(&raw_token).await {
            let should_refresh = session.refresh_cookie && session.remember_me;
            let refresh_token = should_refresh.then(|| raw_token.clone());
            request.extensions_mut().insert(Principal::User {
                user: session.user,
                session_id: session.session_id,
                raw_token,
                remember_me: session.remember_me,
            });
            let mut response = next.run(request).await;
            if let Some(token) = refresh_token {
                response.headers_mut().append(
                    header::SET_COOKIE,
                    build_session_cookie(&token, true, secure),
                );
            }
            return Ok(response);
        }
    } else if let (Some(expected), Some(token)) =
        (state.admin_digest, extract_bearer_token(request.headers()))
    {
        let actual = Sha256::digest(token);
        // Accumulate differences over the entire fixed-size digest.
        let mut difference = 0;
        for (left, right) in expected.into_iter().zip(actual) {
            difference = std::hint::black_box(difference | (left ^ right));
        }
        if difference == 0 {
            request.extensions_mut().insert(Principal::LegacyAdminToken);
            return Ok(next.run(request).await);
        }
    }

    if !state.auth.is_initialized() {
        Err(ApiError::SetupRequired)
    } else {
        Err(ApiError::Unauthorized)
    }
}

async fn require_admin(request: Request, next: Next) -> Result<Response, ApiError> {
    let principal = request
        .extensions()
        .get::<Principal>()
        .ok_or(ApiError::Unauthorized)?;
    if !principal.is_admin() {
        return Err(ApiError::Forbidden);
    }
    Ok(next.run(request).await)
}

async fn health(State(state): State<AppState>) -> Response {
    json_response(json!({
        "status": "ok",
        "initialized": state.auth.is_initialized(),
    }))
}

async fn auth_status(State(state): State<AppState>, request: Request) -> Response {
    let initialized = state.auth.is_initialized();
    let secure = is_https_request(request.headers(), request.uri().scheme_str());
    let mut refresh_cookie = None;
    let user = if let Some(raw_token) = extract_session_cookie(request.headers()) {
        if let Some(session) = state.auth.authenticate_token(&raw_token).await {
            if session.refresh_cookie && session.remember_me {
                refresh_cookie = Some(build_session_cookie(&raw_token, true, secure));
            }
            Some(session.user)
        } else {
            None
        }
    } else {
        None
    };

    let mut response = json_response(json!({
        "initialized": initialized,
        "authenticated": user.is_some(),
        "user": user,
    }));
    if let Some(cookie) = refresh_cookie {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

#[derive(Deserialize)]
struct SetupRequest {
    username: String,
    display_name: Option<String>,
    password: String,
}

async fn auth_setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SetupRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid setup payload"))?;
    let secure = is_https_request(&headers, None);
    let issued = state
        .auth
        .setup_first_admin(
            &payload.username,
            payload.display_name.as_deref(),
            &payload.password,
            request_user_agent(&headers),
        )
        .await?;
    let mut response = json_response(json!({ "user": issued.user }));
    *response.status_mut() = StatusCode::CREATED;
    response.headers_mut().append(
        header::SET_COOKIE,
        build_session_cookie(&issued.raw_token, issued.remember_me, secure),
    );
    Ok(response)
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
    #[serde(default)]
    remember_me: bool,
}

async fn auth_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid login payload"))?;
    let secure = is_https_request(&headers, None);
    let issued = state
        .auth
        .login(
            &payload.username,
            &payload.password,
            payload.remember_me,
            request_user_agent(&headers),
            peer.map(|Extension(ConnectInfo(addr))| addr.ip().to_canonical()),
        )
        .await?;
    let mut response = json_response(json!({ "user": issued.user }));
    response.headers_mut().append(
        header::SET_COOKIE,
        build_session_cookie(&issued.raw_token, issued.remember_me, secure),
    );
    Ok(response)
}

async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let secure = is_https_request(&headers, None);
    if let Some(raw_token) = extract_session_cookie(&headers) {
        if let Err(error) = state.auth.logout_token(&raw_token).await {
            tracing::warn!(%error, "could not remove session during logout");
        }
    }
    let mut response = json_response(json!({ "ok": true }));
    response
        .headers_mut()
        .append(header::SET_COOKIE, build_clear_session_cookie(secure));
    response
}

async fn auth_me(Extension(principal): Extension<Principal>) -> Response {
    let user = match principal {
        Principal::User { user, .. } => user,
        Principal::LegacyAdminToken => UserDto {
            id: "legacy_admin_token".to_owned(),
            username: "admin_token".to_owned(),
            display_name: "Legacy Admin Token".to_owned(),
            role: UserRole::Admin,
            disabled: false,
            library_access: LibraryAccess::all(),
            preferences: UserPreferences::default(),
            created_at: String::new(),
            updated_at: String::new(),
        },
    };
    json_response(json!({ "user": user }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreferencesRequest {
    theme: Theme,
}

async fn auth_update_preferences(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    payload: Result<Json<PreferencesRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let user_id = principal.actor_user_id().ok_or(ApiError::Unauthorized)?;
    let Json(request) = payload.map_err(|_| ApiError::BadRequest("invalid preferences payload"))?;
    let user = state
        .auth
        .update_preferences(
            user_id,
            UserPreferences {
                theme: request.theme,
            },
        )
        .await?;
    Ok(json_response(json!({ "user": user })))
}

#[derive(Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

async fn auth_change_password(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    payload: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Principal::User {
        user, session_id, ..
    } = principal
    else {
        return Err(ApiError::BadRequest(
            "password change requires a local user session",
        ));
    };
    let Json(payload) =
        payload.map_err(|_| ApiError::BadRequest("invalid password change payload"))?;
    state
        .auth
        .change_password(
            &user.id,
            &session_id,
            &payload.current_password,
            &payload.new_password,
        )
        .await?;
    Ok(json_response(json!({ "ok": true })))
}

async fn auth_list_sessions(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> Result<Response, ApiError> {
    let Principal::User {
        user, session_id, ..
    } = principal
    else {
        return Err(ApiError::BadRequest(
            "session listing requires a local user session",
        ));
    };
    let sessions = state.auth.list_user_sessions(&user.id, &session_id);
    Ok(json_response(json!({ "sessions": sessions })))
}

async fn auth_revoke_session(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Principal::User { user, .. } = principal else {
        return Err(ApiError::BadRequest(
            "session revocation requires a local user session",
        ));
    };
    let Path(id) = path.map_err(|_| ApiError::NotFound("session not found"))?;
    state.auth.revoke_user_session(&user.id, &id).await?;
    Ok(json_response(json!({ "ok": true })))
}

async fn list_libraries(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> Response {
    let libraries: Vec<_> = state
        .read_catalog()
        .libraries
        .iter()
        .filter(|lib| principal.can_access_library(&lib.id))
        .map(|lib| library_summary(&state, &principal, lib))
        .collect();
    json_response(json!({ "libraries": libraries }))
}

fn library_summary(state: &AppState, principal: &Principal, lib: &LibrarySnapshot) -> Value {
    let mut obj = json!({
        "id": lib.id,
        "slug": lib.slug,
        "name": lib.name,
        "game_count": lib.game_count,
        "path_count": lib.path_count,
        "error_count": if principal.is_admin() { lib.error_count } else { 0 },
        "total_size_bytes": lib.total_size_bytes,
        "cover_url": lib.cover_url(),
        "preview_covers": lib.preview_covers,
        "scanning": state.is_library_scanning(&lib.id),
    });
    if let Some(progress) = state.library_scan_progress(&lib.id) {
        obj["scan_progress"] = json!(progress);
    }
    obj
}

async fn get_library(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(key) = path.map_err(|_| LIBRARY_NOT_FOUND)?;
    let catalog = state.read_catalog();
    let library = catalog
        .get_library(&key)
        .filter(|library| principal.can_access_library(&library.id))
        .ok_or(LIBRARY_NOT_FOUND)?;
    Ok(json_response(
        json!({ "library": library_summary(&state, &principal, library) }),
    ))
}

#[derive(Deserialize)]
struct GamesQuery {
    library: Option<String>,
    q: Option<String>,
    category: Option<String>,
}

async fn list_games(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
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
    let category: Vec<_> = query
        .category
        .as_deref()
        .unwrap_or_default()
        .trim()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_lowercase)
        .collect();

    let (etag, body) = {
        let catalog = state.read_catalog();
        let library = library
            .map(|key| {
                catalog
                    .get_library(key)
                    .filter(|lib| principal.can_access_library(&lib.id))
                    .map(|lib| lib.id.as_str())
                    .ok_or(LIBRARY_NOT_FOUND)
            })
            .transpose()?;
        let all_library_ids: Vec<String> =
            catalog.libraries.iter().map(|lib| lib.id.clone()).collect();
        let fingerprint = principal.visibility_fingerprint(&all_library_ids);
        let computed_etag = scoped_etag(&catalog.etag, &fingerprint);
        let computed_etag = if category.is_empty() {
            computed_etag
        } else {
            scoped_etag(&computed_etag, &json!(category).to_string())
        };
        let etag = HeaderValue::from_str(&computed_etag).map_err(|_| ApiError::Internal)?;
        let body = if etag_matches(&headers, &computed_etag) {
            None
        } else {
            let games: Vec<_> = catalog
                .games
                .iter()
                .filter(|game| principal.can_access_library(&game.library_id))
                .filter(|game| library.is_none_or(|library| game.library_id == library))
                .filter(|game| {
                    game.category_path.len() >= category.len()
                        && game
                            .category_path
                            .iter()
                            .zip(&category)
                            .all(|(actual, expected)| actual.to_lowercase() == *expected)
                })
                .filter(|game| {
                    search.as_ref().is_none_or(|q| {
                        game.title.to_lowercase().contains(q)
                            || game.folder_name.to_lowercase().contains(q)
                            || game.tags.iter().any(|tag| tag.to_lowercase().contains(q))
                    })
                })
                .map(|game| {
                    json!({
                        "id": game.id,
                        "library_id": game.library_id,
                        "folder_name": game.folder_name,
                        "category_path": game.category_path,
                        "title": game.title,
                        "version": game.version,
                        "size_bytes": game.size_bytes,
                        "file_count": game.file_count,
                        "has_metadata": game.has_metadata,
                        "tags": game.tags,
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
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Cookie"));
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
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let body = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        if !principal.can_access_library(&game.library_id) {
            return Err(GAME_NOT_FOUND);
        }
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
        "category_path": game.category_path,
        "components": game.components,
        "has_metadata": game.has_metadata,
        "title": game.title,
        "sort_title": game.sort_title,
        "version": game.version,
        "summary": game.summary,
        "size_bytes": game.size_bytes,
        "file_count": game.file_count,
        "download_url": format!("/api/v1/games/{}/download", game.id),
        "launch": game.launch,
        "steam": {"tags": game.tags, "proton": game.steam.proton},
        "external_ids": game.external_ids,
        "assets": asset_urls(game),
    })
}

async fn get_library_cover(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Path(key) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let path = state
        .read_catalog()
        .get_library(&key)
        .filter(|lib| principal.can_access_library(&lib.id))
        .and_then(|lib| lib.cover_path.clone())
        .ok_or(ASSET_NOT_FOUND)?;
    let mut response = distribution::serve_asset(path, request).await?;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Cookie"));
    Ok(response)
}

async fn get_asset(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Path((id, slot)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let slot = AssetSlot::parse(&slot).ok_or(ASSET_NOT_FOUND)?;
    let path = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(ASSET_NOT_FOUND)?;
        if !principal.can_access_library(&game.library_id) {
            return Err(ASSET_NOT_FOUND);
        }
        game.assets.get(&slot).cloned().ok_or(ASSET_NOT_FOUND)?
    };
    let mut response = distribution::serve_asset(path, request).await?;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Cookie"));
    Ok(response)
}

#[derive(Deserialize)]
struct DownloadQuery {
    component: Option<String>,
}

async fn download_game(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<DownloadQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::BadRequest("invalid download query"))?;
    download_with_limits(
        state,
        Some(principal),
        path,
        query.component,
        distribution::ZipLimits::STANDARD,
    )
    .await
}

async fn download_with_limits(
    state: AppState,
    principal: Option<Principal>,
    path: Result<Path<String>, PathRejection>,
    component: Option<String>,
    limits: ZipLimits,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let (folder_name, root) = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        if let Some(principal) = principal.as_ref() {
            if !principal.can_access_library(&game.library_id) {
                return Err(GAME_NOT_FOUND);
            }
        }
        if let Some(name) = component.filter(|name| !name.trim().is_empty()) {
            let component = game
                .components
                .iter()
                .find(|component| component.name == name)
                .ok_or(ApiError::NotFound("component not found"))?;
            (
                format!("{}-{}", game.folder_name, component.name),
                component.root_path.clone(),
            )
        } else {
            (game.folder_name.clone(), game.root_path.clone())
        }
    };
    distribution::download(id, folder_name, root, limits)
        .await
        .map_err(Into::into)
}

pub async fn api_not_found() -> ApiError {
    ApiError::NotFound("API route not found")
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
enum LibraryScanMode {
    #[default]
    Incremental,
    FillMissing,
    ReplaceAll,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryRescanRequest {
    #[serde(default)]
    mode: LibraryScanMode,
}

async fn rescan_library(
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

fn scan_summary(catalog: &Catalog) -> Value {
    json!({
        "library_count": catalog.libraries.len(),
        "game_count": catalog.games.len(),
        "scanned_at": catalog.scanned_at,
        "duration_ms": catalog.duration_ms,
        "etag": catalog.etag,
        "scan_errors": catalog.titled_scan_errors(&catalog.scan_errors),
    })
}

async fn admin_overview(State(state): State<AppState>) -> Response {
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

async fn api_meta(State(state): State<AppState>) -> Response {
    json_response(json!({
        "languages": config::metadata_languages().collect::<Vec<_>>(),
        "default_plugins": config::DEFAULT_SCRAPER_PROVIDERS,
        "plugins": state.scraper.plugin_capabilities(),
    }))
}

async fn admin_get_settings(State(state): State<AppState>) -> Result<Response, ApiError> {
    let settings = tokio::task::spawn_blocking(move || state.db.system_settings())
        .await
        .map_err(|_| ApiError::Internal)??;
    Ok(json_response(json!(settings)))
}

async fn admin_update_settings(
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

async fn admin_session(State(state): State<AppState>) -> Response {
    json_response(json!({
        "authenticated": true,
        "config_mode": state.config.config_mode(),
        "config_writable": state.config.is_writable(),
        "data_dir": state.config.data_dir.to_string_lossy(),
    }))
}

async fn admin_list_users(State(state): State<AppState>) -> Response {
    json_response(json!({ "users": state.auth.list_users() }))
}

#[derive(Deserialize)]
struct CreateUserRequest {
    username: String,
    display_name: Option<String>,
    password: String,
    role: UserRole,
    #[serde(default)]
    disabled: bool,
    library_access: LibraryAccess,
}

async fn admin_create_user(
    State(state): State<AppState>,
    payload: Result<Json<CreateUserRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid user payload"))?;
    let user = state
        .auth
        .create_user(CreateUserInput {
            username: payload.username,
            display_name: payload.display_name,
            password: payload.password,
            role: payload.role,
            disabled: payload.disabled,
            library_access: payload.library_access,
        })
        .await?;
    let mut response = json_response(json!({ "user": user }));
    *response.status_mut() = StatusCode::CREATED;
    Ok(response)
}

#[derive(Deserialize)]
struct UpdateUserRequest {
    display_name: Option<String>,
    role: UserRole,
    disabled: bool,
    library_access: LibraryAccess,
}

async fn admin_update_user(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<UpdateUserRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::UserNotFound)?;
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid user payload"))?;
    let user = state
        .auth
        .update_user(
            principal.actor_user_id(),
            &id,
            UpdateUserInput {
                display_name: payload.display_name,
                role: payload.role,
                disabled: payload.disabled,
                library_access: payload.library_access,
            },
        )
        .await?;
    Ok(json_response(json!({ "user": user })))
}

#[derive(Deserialize)]
struct ResetPasswordRequest {
    new_password: String,
}

async fn admin_reset_user_password(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ResetPasswordRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::UserNotFound)?;
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid password payload"))?;
    state
        .auth
        .reset_user_password(
            principal.actor_user_id(),
            &id,
            principal.session_id(),
            &payload.new_password,
        )
        .await?;
    Ok(json_response(json!({ "ok": true })))
}

async fn admin_delete_user(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::UserNotFound)?;
    state
        .auth
        .delete_user(principal.actor_user_id(), &id)
        .await?;
    Ok(json_response(json!({ "ok": true })))
}

async fn admin_libraries(State(state): State<AppState>) -> Result<Response, ApiError> {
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

async fn admin_get_library(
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

const PLUGIN_NOT_FOUND: ApiError = ApiError::NotFound("plugin not found");
const JOB_NOT_FOUND: ApiError = ApiError::NotFound("scrape job not found");

fn scrape_payload<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    payload
        .map(|Json(value)| value)
        .map_err(|_| ApiError::BadRequest("invalid scraper request"))
}

impl From<SettingsError> for ApiError {
    fn from(error: SettingsError) -> Self {
        match error {
            SettingsError::UnknownPlugin => PLUGIN_NOT_FOUND,
            SettingsError::Invalid => Self::BadRequest("invalid plugin settings"),
            SettingsError::Save => Self::Internal,
        }
    }
}

async fn admin_plugins(State(state): State<AppState>) -> Response {
    state.scraper.initialize().await;
    json_response(state.scraper.plugin_report(true))
}

async fn update_plugin_network(
    State(state): State<AppState>,
    payload: Result<Json<NetworkSettings>, JsonRejection>,
) -> Result<Response, ApiError> {
    let network = scrape_payload(payload)?;
    state.scraper.initialize().await;
    let network =
        run_local(move || async move { state.scraper.update_network_settings(network).await })
            .await
            .map_err(|_| ApiError::Internal)??;
    Ok(json_response(json!({ "network": network })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdatePluginRequest {
    enabled: Option<bool>,
    #[serde(default)]
    values: BTreeMap<String, Value>,
}

async fn update_plugin(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<UpdatePluginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let request = scrape_payload(payload)?;
    state.scraper.initialize().await;
    let settings = run_local(move || async move {
        state
            .scraper
            .update_plugin_settings(&id, request.enabled, request.values)
            .await
    })
    .await
    .map_err(|_| ApiError::Internal)??;
    Ok(json_response(json!({ "settings": settings })))
}

async fn test_plugin(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    state.scraper.initialize().await;
    if !state.scraper.has_plugin(&id) {
        return Err(PLUGIN_NOT_FOUND);
    }
    let started = Instant::now();
    let config = {
        let state = state.clone();
        tokio::task::spawn_blocking(move || state.resolve_scraper_config(ScraperConfig::default()))
            .await
            .map_err(|_| ApiError::Internal)??
    };
    let result = run_local(move || async move { state.scraper.test_plugin(&id, &config).await })
        .await
        .map_err(|_| ApiError::Internal)?;
    let (ok, message) = match result {
        Ok(result) => (result.ok, result.message),
        Err(_) => (false, "plugin test failed".to_owned()),
    };
    Ok(json_response(
        json!({ "ok": ok, "message": message, "duration_ms": started.elapsed().as_millis() }),
    ))
}

async fn reload_plugins(State(state): State<AppState>) -> Result<Response, ApiError> {
    state.scraper.initialize().await;
    run_local(move || async move {
        state
            .scraper
            .reload()
            .await
            .map_err(|_| ApiError::Internal)?;
        Ok(json_response(state.scraper.plugin_report(false)))
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

async fn library_scraper_config(state: &AppState, id: String) -> Result<ScraperConfig, ApiError> {
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let library = state.db.get_library(&id)?.ok_or(LIBRARY_NOT_FOUND)?;
        Ok(state.resolve_scraper_config(library.config.scraper)?)
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

async fn game_scraper_config(state: &AppState, id: &str) -> Result<ScraperConfig, ApiError> {
    let library_id = state
        .read_catalog()
        .get_game(id)
        .ok_or(GAME_NOT_FOUND)?
        .library_id
        .clone();
    library_scraper_config(state, library_id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrapeSearchRequest {
    plugin_id: Option<String>,
    query: Option<String>,
}

async fn search_scraper_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ScrapeSearchRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let request = scrape_payload(payload)?;
    let config = game_scraper_config(&state, &id).await?;
    state.scraper.initialize().await;
    if request
        .plugin_id
        .as_deref()
        .is_some_and(|plugin_id| !state.scraper.has_plugin(plugin_id))
    {
        return Err(PLUGIN_NOT_FOUND);
    }
    let result = run_local(move || async move {
        let query = request.query.as_deref();
        match request.plugin_id.as_deref() {
            Some(plugin_id) => state
                .scraper
                .search_game(&id, plugin_id, &config, query)
                .await
                .map_err(|_| ApiError::ScrapeFailed),
            None => state
                .scraper
                .search_game_all(&id, &config, query)
                .await
                .map_err(|_| ApiError::ScrapeFailed),
        }
    })
    .await
    .map_err(|_| ApiError::Internal)??;
    Ok(json_response(json!(result)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrapeApplyRequest {
    plugin_id: String,
    external_id: String,
    mode: Option<ScrapeMode>,
    want_artwork: Option<bool>,
}

async fn apply_scraper_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ScrapeApplyRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let request = scrape_payload(payload)?;
    if request.external_id.trim().is_empty() {
        return Err(ApiError::BadRequest("external_id must not be blank"));
    }
    let config = game_scraper_config(&state, &id).await?;
    state.scraper.initialize().await;
    if !state.scraper.has_plugin(&request.plugin_id) {
        return Err(PLUGIN_NOT_FOUND);
    }
    let fetch = FetchRequest {
        id: request.external_id,
        want_artwork: request.want_artwork.unwrap_or(true),
        slots: AssetSlot::ALL
            .iter()
            .map(|slot| slot.as_str().into())
            .collect(),
    };
    let result = run_local(move || async move {
        state
            .scraper
            .apply_game(
                &id,
                &request.plugin_id,
                &config,
                &fetch,
                request.mode.unwrap_or(config.default_mode),
            )
            .await
    })
    .await
    .map_err(|_| ApiError::Internal)?
    .map_err(|_| ApiError::ScrapeFailed)?;
    Ok(json_response(json!({
        "game": game_details(&result.game),
        "updated_fields": result.updated_fields,
        "updated_assets": result.updated_assets.iter().map(|slot| slot.as_str()).collect::<Vec<_>>(),
        "warnings": result.warnings,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrapeAutoRequest {
    plugin_id: Option<String>,
    mode: Option<ScrapeMode>,
}

async fn auto_scraper_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ScrapeAutoRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let request = scrape_payload(payload)?;
    let config = game_scraper_config(&state, &id).await?;
    state.scraper.initialize().await;
    if request
        .plugin_id
        .as_deref()
        .is_some_and(|id| !state.scraper.has_plugin(id))
    {
        return Err(PLUGIN_NOT_FOUND);
    }
    let result = run_local(move || async move {
        state
            .scraper
            .auto_scrape_game(&id, &config, request.plugin_id.as_deref(), request.mode)
            .await
    })
    .await
    .map_err(|_| ApiError::Internal)?;
    let Ok(result) = result else {
        return Ok(json_response(
            json!({ "status": "failed", "warnings": ["scrape failed"] }),
        ));
    };
    let mut warnings = result.warnings;
    let mut body = json!({ "status": result.status });
    if let (Some((plugin, matched, _)), Some((_, _, last))) =
        (result.applied.first(), result.applied.last())
    {
        body["plugin_id"] = json!(plugin);
        body["matched_id"] = json!(matched);
        body["game"] = game_details(&last.game);
    }
    warnings.extend(
        result
            .applied
            .into_iter()
            .flat_map(|(_, _, applied)| applied.warnings),
    );
    body["warnings"] = json!(warnings);
    Ok(json_response(body))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartScrapeRequest {
    mode: Option<ScrapeMode>,
    plugin_ids: Option<Vec<String>>,
}

async fn start_scrape_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<StartScrapeRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let request = scrape_payload(payload)?;
    let id = state.library_id(&id)?;
    let mut config = library_scraper_config(&state, id.clone()).await?;
    if !config.enabled {
        return Err(ApiError::BadRequest(
            "bulk scraping is disabled for this library",
        ));
    }
    state.scraper.initialize().await;
    if let Some(providers) = request.plugin_ids {
        config.providers = providers;
        validate_scraper_config(&id, &mut config).map_err(library_save_error)?;
        if config
            .providers
            .iter()
            .any(|id| !state.scraper.has_plugin(id))
        {
            return Err(PLUGIN_NOT_FOUND);
        }
    }
    let job = tokio::task::spawn_blocking(move || {
        let catalog = state.read_catalog();
        let item_ids = catalog
            .games
            .iter()
            .filter(|game| game.library_id == id)
            .map(|game| game.id.clone())
            .collect();
        state
            .scrape_jobs
            .start_library_job(state.scraper.clone(), id, item_ids, config, request.mode)
            .map_err(|error| match error {
                JobStartError::Conflict => {
                    ApiError::Conflict("library already has an active scrape job")
                }
                JobStartError::Storage(error) => error.into(),
            })
    })
    .await
    .map_err(|_| ApiError::Internal)??;
    Ok((StatusCode::ACCEPTED, json_response(json!({ "job": job }))).into_response())
}

async fn list_scrape_jobs(State(state): State<AppState>) -> Response {
    json_response(json!({ "jobs": state.scrape_jobs.list_jobs() }))
}

async fn get_scrape_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let job = state.scrape_jobs.get_job(&id).ok_or(JOB_NOT_FOUND)?;
    Ok(json_response(
        json!({ "job": job.with_item_titles(&state.read_catalog()) }),
    ))
}

async fn cancel_scrape_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let job = state.scrape_jobs.cancel_job(&id).ok_or(JOB_NOT_FOUND)?;
    Ok(json_response(
        json!({ "job": job.with_item_titles(&state.read_catalog()) }),
    ))
}

#[derive(Deserialize)]
struct ScanPreviewRequest {
    paths: Vec<PathBuf>,
    #[serde(default)]
    scan: ScanConfig,
}

async fn scan_preview(
    State(state): State<AppState>,
    payload: Result<Json<ScanPreviewRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(ScanPreviewRequest { paths, mut scan }) =
        payload.map_err(|_| ApiError::BadRequest("invalid scan preview request"))?;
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
    let resolved_paths: Vec<_> = paths
        .iter()
        .map(|path| state.config.resolve_library_path(path))
        .collect();
    let preview = tokio::task::spawn_blocking(move || {
        catalog::preview_library_scan(&resolved_paths, &scan, 500)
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
                "game_count": snapshot.map_or(0, |lib| lib.game_count),
                "error_count": snapshot.map_or(0, |lib| lib.error_count),
                "total_size_bytes": snapshot.map_or(0, |lib| lib.total_size_bytes),
                "cover_url": snapshot.copied().and_then(LibrarySnapshot::cover_url),
                "preview_covers": snapshot.map_or(&[][..], |lib| lib.preview_covers.as_slice()),
                "scanning": state.is_library_scanning(&library.id),
                "paths": paths,
                "scan": library.scan,
                "scraper": library.scraper,
            });
            if let Some(progress) = state.library_scan_progress(&library.id) {
                obj["scan_progress"] = json!(progress);
            }
            obj
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateLibraryRequest {
    #[serde(default)]
    id: Option<String>,
    slug: Option<String>,
    name: String,
    paths: Vec<PathBuf>,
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

async fn create_library(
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
struct LibraryUpdate {
    slug: Option<String>,
    name: String,
    paths: Vec<PathBuf>,
    scan: Option<ScanConfig>,
    scraper: Option<ScraperConfig>,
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
            .find(|lib| lib.matches_key(&id))
            .ok_or(LIBRARY_NOT_FOUND)?;
        let Json(update) = payload.map_err(|_| ApiError::InvalidLibrary)?;
        if let Some(scraper) = update.scraper {
            library.scraper = scraper;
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

async fn delete_library(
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
                        || previous.config.scan != target.scan;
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

fn library_save_error(error: ConfigError) -> ApiError {
    match error {
        ConfigError::InvalidScanConfig(message) => ApiError::InvalidScanConfig(message),
        ConfigError::InvalidScraperConfig(message) => ApiError::InvalidScraperConfig(message),
        ConfigError::MissingLibraries
        | ConfigError::InvalidLibraryId(_)
        | ConfigError::DuplicateLibraryId(_)
        | ConfigError::InvalidLibrarySlug(_)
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
    tokio::task::spawn_blocking(move || {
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
    .map_err(|_| ApiError::Internal)?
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
    let mut metadata: RawMetaFile =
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
    metadata.steam.tags = metadata.promote_tags().clone();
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

fn detect_image_ext(body: &[u8]) -> Result<&'static str, ApiError> {
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("png")
    } else if body.starts_with(b"\xff\xd8\xff") {
        Ok("jpg")
    } else if body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP") {
        Ok("webp")
    } else {
        Err(ApiError::InvalidImage)
    }
}

async fn put_library_cover(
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
            resolved_path(&data_dir.join("libraries").join(&id)).map_err(|_| ApiError::Internal)?;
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
        atomic_write(&dir.join(format!("cover.{ext}")), &body)
            .and_then(|()| remove_library_cover_files(&dir, Some(ext)))
            .map_err(|error| {
                tracing::warn!(library_id = %id, %error, "library cover write failed");
                ApiError::Internal
            })?;
        let (cover_path, cover_digest) = catalog::read_library_cover(data_dir, &id);
        let cover_url = {
            let mut catalog = state
                .catalog
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            catalog
                .reload_library_cover(&id, cover_path, cover_digest)
                .and_then(LibrarySnapshot::cover_url)
        };
        Ok(json_response(json!({ "cover_url": cover_url })))
    })
    .await
}

async fn delete_library_cover(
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
            resolved_path(&data_dir.join("libraries").join(&id)).map_err(|_| ApiError::Internal)?;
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
    let ext = detect_image_ext(&body)?;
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
        let library_id = state
            .read_catalog()
            .get_game(&id)
            .ok_or(GAME_NOT_FOUND)?
            .library_id
            .clone();
        let lock = state.library_write_lock(&library_id);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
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
        edit(data_dir, &game).map_err(|error| {
            tracing::warn!(item_id = %id, %error, "game data edit failed");
            ApiError::Internal
        })?;
        let mut errors = Vec::new();
        catalog::read_game_meta(&mut game, data_dir, &mut errors);
        state.db.update_game_metadata(
            &library_id,
            &id,
            &game.stored_metadata(),
            &errors,
            &format_utc(SystemTime::now()),
        )?;
        let mut catalog = state
            .catalog
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let game = catalog.reload_game_meta(game, errors);
        Ok(json_response(response(game)))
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

fn library_cover_dir(data_dir: &FsPath, library_id: &str, create: bool) -> io::Result<PathBuf> {
    if create {
        fs::create_dir_all(data_dir)?;
    }
    let libraries = data_dir.join("libraries");
    check_directory(&libraries, create)?;
    let directory = libraries.join(library_id);
    check_directory(&directory, create)?;
    Ok(directory)
}

fn remove_library_cover_files(dir: &FsPath, keep: Option<&str>) -> io::Result<()> {
    for ext in AssetSlot::EXTENSIONS {
        if Some(ext) != keep {
            ignore_missing(fs::remove_file(dir.join(format!("cover.{ext}"))))?;
        }
    }
    Ok(())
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

    use crate::catalog::compute_item_id;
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

            let config_path = temp.path().join("arcadock.toml");
            let libraries = vec![library("pc", &[pc, offline]), library("indie", &[indie])];
            let toml = toml::Table::from_iter([(
                "libraries".into(),
                toml::Value::try_from(libraries).unwrap(),
            )]);
            fs::write(&config_path, toml::to_string(&toml).unwrap()).unwrap();
            let config = config::load_from_cli(config::CliArgs {
                config: Some(config_path),
                data_dir: Some(data),
                ..Default::default()
            })
            .unwrap();
            let state = scanned_state(config);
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

        async fn setup_admin_cookie(&self) -> String {
            let issued = self
                .state
                .auth
                .setup_first_admin("admin", Some("管理员"), "admin-pass-123", "test-agent")
                .await
                .unwrap();
            format!("{SESSION_COOKIE_NAME}={}", issued.raw_token)
        }
    }

    fn mkdir(parent: &FsPath, name: &str) -> PathBuf {
        let path = parent.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn library(id: &str, paths: &[PathBuf]) -> LibraryConfig {
        LibraryConfig {
            slug: None,
            id: id.into(),
            name: format!("库 {id}"),
            paths: paths.to_vec(),
            scan: ScanConfig {
                mode: config::ScanMode::Flat,
                ..Default::default()
            },
            scraper: config::ScraperConfig::default(),
        }
    }

    async fn get(router: Router, url: &str) -> Response {
        router
            .oneshot(Request::get(url).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn get_with_cookie(router: Router, url: &str, cookie: &str) -> Response {
        router
            .oneshot(
                Request::get(url)
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn get_with_auth(router: Router, url: &str, auth: &str) -> Response {
        router
            .oneshot(
                Request::get(url)
                    .header(header::AUTHORIZATION, auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    fn cookie_pair_from_response(response: &Response) -> String {
        let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        set_cookie.split(';').next().unwrap().trim().to_owned()
    }

    async fn request_with_cookie(
        router: Router,
        method: &str,
        url: &str,
        cookie: Option<&str>,
        body: impl Into<Body>,
    ) -> Response {
        let mut request = Request::builder()
            .method(method)
            .uri(url)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        router
            .oneshot(request.body(body.into()).unwrap())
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
        let cookie = fixture.setup_admin_cookie().await;
        let response = get_with_cookie(fixture.router(), "/api/v1/libraries", &cookie).await;
        assert_eq!(
            json_body(response, StatusCode::OK).await,
            json!({"libraries": [
                {
                    "id": "pc",
                    "slug": "库-pc",
                    "name": "库 pc",
                    "game_count": 2,
                    "path_count": 2,
                    "error_count": 2,
                    "total_size_bytes": 0,
                    "cover_url": Value::Null,
                    "preview_covers": [fixture.url("/assets/cover_p")],
                    "scanning": false,
                },
                {
                    "id": "indie",
                    "slug": "库-indie",
                    "name": "库 indie",
                    "game_count": 1,
                    "path_count": 1,
                    "error_count": 0,
                    "total_size_bytes": 0,
                    "cover_url": Value::Null,
                    "preview_covers": [],
                    "scanning": false,
                },
            ]})
        );
    }

    #[tokio::test]
    async fn r2_reports_scan_state_and_errors() {
        let fixture = Fixture::new("Moon Folder");
        let health = json_body(
            get(fixture.router(), "/api/v1/health").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(health, json!({"status": "ok", "initialized": false}));

        let cookie = fixture.setup_admin_cookie().await;
        let health = json_body(
            get(fixture.router(), "/api/v1/health").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(health, json!({"status": "ok", "initialized": true}));

        let response = get_with_cookie(fixture.router(), "/api/v1/admin/overview", &cookie).await;
        let body = json_body(response, StatusCode::OK).await;
        let catalog = fixture.state.read_catalog();
        assert_eq!(body["library_count"], 2);
        assert_eq!(body["game_count"], 3);
        assert_eq!(body["scanned_at"], catalog.scanned_at);
        assert_eq!(body["etag"], catalog.etag);
        assert_eq!(body["legacy_token_configured"], false);
        let errors = body["scan_errors"].as_array().unwrap();
        assert_eq!(errors.len(), 2);
        assert!(errors.iter().any(|e| e["library_id"] == "pc"
            && e["path"].as_str().unwrap().ends_with("offline")
            && e["item_id"].is_null()
            && e["item_title"] == "offline"));
        assert!(errors.iter().any(|e| e["library_id"] == "pc"
            && e["path"].as_str().unwrap().ends_with("meta.json")
            && e["item_id"].is_string()
            && e["item_title"] == "Broken"));
        for error in errors {
            assert!(!error["reason"].as_str().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn r3_filters_games_and_only_exposes_public_fields() {
        let fixture = Fixture::new("Moon Folder");
        let cookie = fixture.setup_admin_cookie().await;
        for (query, titles) in [
            ("", &["Night Lake", "Broken", "Ridge"][..]),
            ("?library=pc", &["Night Lake", "Broken"]),
            ("?library=%20indie%20", &["Ridge"]),
            ("?q=nIgHt", &["Night Lake"]),
            ("?q=moOn%20fOlD", &["Night Lake"]),
            ("?q=DECK%20vER", &["Night Lake"]),
            ("?library=pc&q=%20DECK%20", &["Night Lake"]),
            ("?library=indie&q=deck", &[]),
            ("?library=%20&q=%20", &["Night Lake", "Broken", "Ridge"]),
        ] {
            let response =
                get_with_cookie(fixture.router(), &format!("{GAMES}{query}"), &cookie).await;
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
                        "category_path": [],
                        "has_metadata": true, "tags": ["Deck Verified"],
                        "assets": {"cover_p": fixture.url("/assets/cover_p")},
                    })
                );
            }
        }
        assert_not_found(
            get_with_cookie(
                fixture.router(),
                &format!("{GAMES}?library=unknown"),
                &cookie,
            )
            .await,
        )
        .await;
        let response =
            get_with_cookie(fixture.router(), &format!("{GAMES}?q=a&q=b"), &cookie).await;
        assert_eq!(
            json_body(response, StatusCode::BAD_REQUEST).await["error"]["code"],
            "BAD_REQUEST"
        );
    }

    #[tokio::test]
    async fn r4_negotiates_etag_and_preserves_cache_headers() {
        let fixture = Fixture::new("Moon Folder");
        let cookie = fixture.setup_admin_cookie().await;
        let initial = get_with_cookie(fixture.router(), GAMES, &cookie).await;
        assert_eq!(initial.status(), StatusCode::OK);
        assert_eq!(
            initial.headers()[header::CACHE_CONTROL],
            "private, no-cache"
        );
        assert_eq!(initial.headers()[header::VARY], "Cookie");
        let etag = initial.headers()[header::ETAG].to_str().unwrap();
        let expected_etag = scoped_etag(&fixture.state.read_catalog().etag, "all");
        assert_eq!(etag, expected_etag);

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
                .header(header::COOKIE, &cookie)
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
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-cache"
            );
            assert_eq!(response.headers()[header::VARY], "Cookie");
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
        let cookie = fixture.setup_admin_cookie().await;
        let response = get_with_cookie(fixture.router(), &fixture.url(""), &cookie).await;
        assert_eq!(
            json_body(response, StatusCode::OK).await,
            json!({
                "id": fixture.id, "library_id": "pc", "folder_name": "Moon Folder",
                "source_kind": "directory", "has_metadata": true, "title": "Night Lake",
                "sort_title": "A Lake", "version": "1.0", "summary": "A game",
                "size_bytes": 0, "file_count": 0, "download_url": fixture.url("/download"),
                "category_path": [], "components": [],
                "launch": {"exe": "bin/run.exe", "args": "", "working_dir": "bin"},
                "steam": {
                    "tags": ["Deck Verified"],
                    "proton": {"tool": "proton_experimental", "env": {}, "launch_options": ""},
                },
                "external_ids": {"steam": "42"},
                "assets": {"cover_p": fixture.url("/assets/cover_p")},
            })
        );
        assert_not_found(get_with_cookie(fixture.router(), "/api/v1/games/missing", &cookie).await)
            .await;
    }

    #[tokio::test]
    async fn r6_serves_asset_bytes_and_range_with_cache_headers() {
        let fixture = Fixture::new("Moon Folder");
        let cookie = fixture.setup_admin_cookie().await;
        let url = fixture.url("/assets/cover_p");
        let response = get_with_cookie(fixture.router(), &url, &cookie).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, max-age=300"
        );
        assert_eq!(response.headers()[header::VARY], "Cookie");
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH],
            IMAGE.len().to_string()
        );
        assert!(response.headers().contains_key(header::LAST_MODIFIED));
        assert_eq!(body_bytes(response).await.as_ref(), IMAGE);

        let request = Request::get(url)
            .header(header::COOKIE, &cookie)
            .header(header::RANGE, "bytes=0-3")
            .body(Body::empty())
            .unwrap();
        let response = fixture.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, max-age=300"
        );
        assert_eq!(response.headers()[header::VARY], "Cookie");
        assert_eq!(body_bytes(response).await.as_ref(), &IMAGE[..4]);
    }

    #[tokio::test]
    async fn r7_rejects_invalid_missing_and_non_file_assets() {
        let fixture = Fixture::new("Moon Folder");
        let cookie = fixture.setup_admin_cookie().await;
        for url in [
            fixture.url("/assets/not_a_slot"),
            fixture.url("/assets/%FF"),
            fixture.url("/assets/hero"),
            "/api/v1/games/missing/assets/cover_p".to_owned(),
        ] {
            assert_not_found(get_with_cookie(fixture.router(), &url, &cookie).await).await;
        }
        let url = fixture.url("/assets/cover_p");
        fs::remove_file(&fixture.cover).unwrap();
        assert_not_found(get_with_cookie(fixture.router(), &url, &cookie).await).await;
        fs::create_dir(&fixture.cover).unwrap();
        assert_not_found(get_with_cookie(fixture.router(), &url, &cookie).await).await;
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
        let cookie = fixture.setup_admin_cookie().await;
        let bin = mkdir(&fixture.root, "bin");
        let empty = mkdir(&fixture.root, "empty");
        mkdir(&empty, "nested");
        let large: Vec<_> = (0..CHUNK_SIZE * 2 + 117).map(|i| (i % 251) as u8).collect();
        fs::write(fixture.root.join("z-last.txt"), b"last").unwrap();
        fs::write(bin.join("数据.bin"), &large).unwrap();
        fs::write(bin.join("first.exe"), b"\x00\x80\xff").unwrap();
        fs::write(fixture.root.join("a-first.txt"), b"first").unwrap();
        fs::write(fixture.root.join("zero.dat"), b"").unwrap();

        let response = get_with_cookie(fixture.router(), &fixture.url("/download"), &cookie).await;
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
        let cookie = fixture.setup_admin_cookie().await;
        let response = get_with_cookie(fixture.router(), &fixture.url("/download"), &cookie).await;
        let bytes = archive_bytes(response).await;
        assert_eq!(bytes.len(), 22);
        assert_archive(&bytes, &[]);
    }

    #[tokio::test]
    async fn d3_returns_json_404_for_missing_game_or_removed_directory() {
        let fixture = Fixture::new("Missing");
        let cookie = fixture.setup_admin_cookie().await;
        assert_not_found(
            get_with_cookie(fixture.router(), "/api/v1/games/missing/download", &cookie).await,
        )
        .await;
        fs::remove_dir(&fixture.root).unwrap();
        assert_not_found(
            get_with_cookie(fixture.router(), &fixture.url("/download"), &cookie).await,
        )
        .await;
        fs::write(&fixture.root, b"replacement file").unwrap();
        assert_not_found(
            get_with_cookie(fixture.router(), &fixture.url("/download"), &cookie).await,
        )
        .await;
    }

    #[tokio::test]
    async fn d4_skips_symlinks_and_rejects_symlink_root() {
        #[cfg(unix)]
        use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
        #[cfg(windows)]
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let fixture = Fixture::new("Links");
        let cookie = fixture.setup_admin_cookie().await;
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
        let bytes = archive_bytes(get_with_cookie(fixture.router(), &url, &cookie).await).await;
        assert_archive(&bytes, &[("valid.txt", b"inside content")]);
        if !skipped {
            let moved = fixture.temp.path().join("moved");
            fs::rename(&fixture.root, moved).unwrap();
            symlink_dir(&outside, &fixture.root).unwrap();
            assert_not_found(get_with_cookie(fixture.router(), &url, &cookie).await).await;

            fs::remove_file(&fixture.cover).unwrap();
            symlink_file(&secret, &fixture.cover).unwrap();
            assert_not_found(
                get_with_cookie(fixture.router(), &fixture.url("/assets/cover_p"), &cookie).await,
            )
            .await;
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
                            None,
                            path,
                            None,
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
        let cookie = fixture.setup_admin_cookie().await;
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
            let response =
                get_with_cookie(fixture.router(), &fixture.url("/download"), &cookie).await;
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

    fn scanned_state(config: AppConfig) -> AppState {
        let (db, catalog, pending) = crate::load_index(&config).unwrap();
        let state = AppState::new(Arc::new(config), catalog, db).unwrap();
        for id in pending {
            state
                .scan_library(&state.db.get_library(&id).unwrap().unwrap().config)
                .unwrap();
        }
        state
    }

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
                format!("[[libraries]]\nid = {library:?}\nname = 'Games'\npaths = ['repo']\n[libraries.scan]\nmode = 'flat'\n"),
            )
            .unwrap();
        }

        fn router(&self, enabled: bool, single_repo: bool) -> Router {
            crate::build_app(self.state(enabled, single_repo))
        }

        fn state(&self, enabled: bool, single_repo: bool) -> AppState {
            let config = config::load_from_cli(config::CliArgs {
                config: (!single_repo).then(|| self.config_path.clone()),
                repo_dir: single_repo.then(|| self.temp.path().join("repo")),
                data_dir: Some(self.data.clone()),
                admin_token: enabled.then(|| "fixture-token".into()),
                ..Default::default()
            })
            .unwrap();
            scanned_state(config)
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

    const ADMIN_PLUGINS: &str = "/api/v1/admin/plugins";
    const SCRAPE_JOBS: &str = "/api/v1/admin/scrape/jobs";

    #[tokio::test]
    async fn scraper_routes_enforce_auth_admin_and_csrf() {
        let fixture = Fixture::new("Scrape permissions");
        let admin = fixture.setup_admin_cookie().await;
        let response = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/admin/users",
            Some(&admin),
            r#"{"username":"viewer","password":"viewer-password-1","role":"user","library_access":{"mode":"all","library_ids":[]}}"#,
        )
        .await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let response = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"viewer","password":"viewer-password-1"}"#,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let user = cookie_pair_from_response(&response);
        let game = format!("/api/v1/admin/games/{}/scrape", fixture.id);
        for (method, path) in [
            ("GET", ADMIN_PLUGINS.to_owned()),
            ("PUT", format!("{ADMIN_PLUGINS}/settings")),
            ("PUT", format!("{ADMIN_PLUGINS}/steam")),
            ("POST", format!("{ADMIN_PLUGINS}/steam/test")),
            ("POST", format!("{ADMIN_PLUGINS}/reload")),
            ("POST", format!("{game}/search")),
            ("POST", format!("{game}/apply")),
            ("POST", format!("{game}/auto")),
            ("POST", format!("{ADMIN_LIBRARIES}/pc/scrape")),
            ("GET", SCRAPE_JOBS.to_owned()),
            ("GET", format!("{SCRAPE_JOBS}/example")),
            ("POST", format!("{SCRAPE_JOBS}/example/cancel")),
        ] {
            assert_error(
                request_with_cookie(fixture.router(), method, &path, None, "{}").await,
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
            )
            .await;
            assert_error(
                request_with_cookie(fixture.router(), method, &path, Some(&user), "{}").await,
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
            )
            .await;
            if method != "GET" {
                let response = fixture
                    .router()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(&path)
                            .header(header::COOKIE, &admin)
                            .header("sec-fetch-site", "cross-site")
                            .body(Body::from("{}"))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_error(response, StatusCode::FORBIDDEN, "CSRF_REJECTED").await;
            }
        }
    }

    #[tokio::test]
    async fn scraper_settings_redact_credentials_and_survive_reload() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let send =
            |method, path, body| admin_request(router.clone(), method, path, Some(TOKEN), body);
        let initial = json_body(send("GET", ADMIN_PLUGINS, "").await, StatusCode::OK).await;
        assert_eq!(initial["plugins"][0]["manifest"]["id"], "steam");
        assert_eq!(initial["plugins"][1]["manifest"]["id"], "vndb");
        assert_eq!(initial["errors"], json!([]));
        assert_eq!(initial["network"]["request_timeout_secs"], 15);
        let network_url = "/api/v1/admin/plugins/settings";
        for invalid in [
            r#"{"proxy_url":"ftp://bad.example"}"#,
            r#"{"request_timeout_secs":61}"#,
        ] {
            assert_error(
                send("PUT", network_url, invalid).await,
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
            )
            .await;
        }
        let network = json_body(send("PUT", network_url,
            r#"{"proxy_url":"http://proxy-login:proxy-password@example.com:8080?auth=private","request_timeout_secs":9}"#,
        ).await, StatusCode::OK).await;
        assert_eq!(network["network"]["proxy_url"], "http://example.com:8080/");
        assert_eq!(network["network"]["request_timeout_secs"], 9);
        let settings = |value: &Value| value["settings"]["values"]["steamgriddb_api_key"].clone();
        const STEAM: &str = "/api/v1/admin/plugins/steam";
        for (request, has_value) in [
            (
                r#"{"values":{"steamgriddb_api_key":"private-steam-key"}}"#,
                true,
            ),
            (r#"{"enabled":false}"#, true),
            (
                r#"{"enabled":true,"values":{"steamgriddb_api_key":null}}"#,
                true,
            ),
        ] {
            let result = json_body(send("PUT", STEAM, request).await, StatusCode::OK).await;
            assert_eq!(settings(&result), json!({ "has_value": has_value }));
            assert!(!result.to_string().contains("private-steam-key"));
        }
        assert_not_found(send("PUT", "/api/v1/admin/plugins/missing", "{}").await).await;
        let reloaded = json_body(
            send("POST", "/api/v1/admin/plugins/reload", "").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(settings(&reloaded["plugins"][0]), json!({"has_value":true}));
        assert_eq!(reloaded["errors"], json!([]));
        assert!(!reloaded.to_string().contains("private-steam-key"));
        let listing = json_body(send("GET", ADMIN_PLUGINS, "").await, StatusCode::OK).await;
        assert_eq!(listing["network"], network["network"]);
        let result = json_body(
            send("PUT", STEAM, r#"{"values":{"steamgriddb_api_key":""}}"#).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(settings(&result), json!({"has_value":false}));
    }

    #[tokio::test]
    async fn admin_libraries_validates_preserves_and_persists_scraper_config() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let send =
            |method, path, body| admin_request(router.clone(), method, path, Some(TOKEN), body);
        let created = json_body(
            send(
                "POST",
                ADMIN_LIBRARIES,
                r#"{
            "id":"vn","name":"VN","paths":["repo"],
            "scraper":{"enabled":false,"providers":["vndb","vndb"],"language":" japanese "}
        }"#,
            )
            .await,
            StatusCode::CREATED,
        )
        .await;
        let expected = json!({"enabled":false, "providers":["vndb"], "language":"ja", "fallback_language":null, "default_mode":"fill_missing"});
        assert_eq!(created["libraries"][1]["scraper"], expected);
        assert_error(
            send(
                "PUT",
                "/api/v1/admin/libraries/vn",
                r#"{"name":"VN","paths":["repo"],"scraper":{"providers":[]}}"#,
            )
            .await,
            StatusCode::BAD_REQUEST,
            "INVALID_SCRAPER_CONFIG",
        )
        .await;
        let preserve = json_body(
            send(
                "PUT",
                "/api/v1/admin/libraries/vn",
                r#"{"name":"VN renamed","paths":["repo"]}"#,
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(preserve["libraries"][1]["scraper"], expected);
        let update = json_body(send("PUT", "/api/v1/admin/libraries/vn",
            r#"{"name":"VN","paths":["repo"],"scraper":{"providers":["vndb","steam"],"default_mode":"replace_all"}}"#).await,
            StatusCode::OK).await;
        assert_eq!(
            update["libraries"][1]["scraper"]["providers"],
            json!(["vndb", "steam"])
        );
        let get = json_body(send("GET", ADMIN_LIBRARIES, "").await, StatusCode::OK).await;
        assert_eq!(
            get["libraries"][1]["scraper"],
            update["libraries"][1]["scraper"]
        );
        assert_eq!(
            get["libraries"][1]["scraper"]["default_mode"],
            "replace_all"
        );
    }

    fn scraper_override(fixture: &AdminFixture, source: &str) {
        let dir = mkdir(&fixture.data, "plugins/steam");
        fs::write(
            dir.join("plugin.toml"),
            include_str!("../../plugins/steam/plugin.toml"),
        )
        .unwrap();
        fs::write(dir.join("main.lua"), source).unwrap();
    }

    fn scraper_mock_response(status: u16, body: Value) -> crate::plugin::http::HttpResponse {
        crate::plugin::http::HttpResponse {
            status,
            body: body.to_string().into_bytes(),
            headers: HeaderMap::new(),
        }
    }

    #[tokio::test]
    async fn scans_auto_scrape_only_games_without_metadata_in_fill_missing_mode() {
        let fixture = AdminFixture::new();
        let mut config = fs::read_to_string(&fixture.config_path).unwrap();
        config.push_str("[libraries.scraper]\ndefault_mode = 'replace_all'\n");
        fs::write(&fixture.config_path, config).unwrap();
        fs::create_dir_all(fixture.meta_dir()).unwrap();
        fs::write(
            fixture.meta_dir().join("meta.json"),
            r#"{"schema_version":1,"title":"Already filled"}"#,
        )
        .unwrap();
        scraper_override(
            &fixture,
            r#"
            return {
                search = function(_, query) return {{id="123", title=query}} end,
                fetch = function(_, req)
                    return {external_id=req.id, metadata={title="Steam title"}}
                end
            }
            "#,
        );
        let state = fixture.state(true, false);
        *state.scraper.mock.lock().unwrap() = Some(|_, url, options| {
            assert_eq!(url, "https://api.vndb.org/kana/vn");
            let request: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
            let title = if request["filters"][0] == "search" {
                request["filters"][2].as_str().unwrap()
            } else {
                "VNDB title"
            };
            Ok(scraper_mock_response(
                200,
                json!({"results":[{"id":"v17","title":title,"description":"VNDB summary"}]}),
            ))
        });
        state.scraper.initialize().await;
        let router = crate::build_app(state.clone());
        let rescan = || {
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/rescan",
                Some(TOKEN),
                "",
            )
        };
        assert_eq!(rescan().await.status(), StatusCode::OK);
        assert!(state.scrape_jobs.list_jobs().is_empty());

        for (index, folder) in ["Background scan", "Full rescan"].into_iter().enumerate() {
            let root = mkdir(fixture.root.parent().unwrap(), folder);
            let item_id = compute_item_id("local", &root);
            if index == 0 {
                let library = state.db.get_library("local").unwrap().unwrap().config;
                state
                    .db
                    .update_library_config(&library, true, &format_utc(SystemTime::now()))
                    .unwrap();
                state.spawn_library_scans(vec!["local".into()]);
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while state.is_library_scanning("local") {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
            } else {
                assert_eq!(rescan().await.status(), StatusCode::OK);
            }
            let jobs = state.scrape_jobs.list_jobs();
            assert_eq!(jobs.len(), index + 1);
            assert_eq!(jobs[0].total, 1);
            let detail = format!("{SCRAPE_JOBS}/{}", jobs[0].id);
            let job = wait_for_scrape_job(&router, &detail, "completed").await;
            assert_eq!(job["items"][0]["item_id"], item_id);
            assert_eq!(job["items"][0]["status"], "succeeded");
            let catalog = state.read_catalog();
            let game = catalog.get_game(&item_id).unwrap();
            assert!(game.has_metadata);
            assert_eq!(game.title, "Steam title");
            assert_eq!(game.summary, None);
            assert_eq!(
                game.external_ids,
                BTreeMap::from([("steam".into(), "123".into())])
            );
            assert_eq!(
                catalog.get_game(&fixture.id).unwrap().title,
                "Already filled"
            );
        }
        assert_eq!(rescan().await.status(), StatusCode::OK);
        assert_eq!(state.scrape_jobs.list_jobs().len(), 2);
    }

    #[tokio::test]
    async fn rescan_library_supports_incremental_fill_missing_replace_all_and_rejects_invalid_mode()
    {
        let fixture = AdminFixture::new();
        let mut config = fs::read_to_string(&fixture.config_path).unwrap();
        config.push_str("[libraries.scraper]\nproviders = ['steam']\n");
        fs::write(&fixture.config_path, config).unwrap();
        fs::create_dir_all(fixture.meta_dir()).unwrap();
        fs::write(
            fixture.meta_dir().join("meta.json"),
            r#"{"schema_version":1,"title":"Already filled"}"#,
        )
        .unwrap();
        let unscraped_root = mkdir(fixture.root.parent().unwrap(), "New Game");
        let unscraped_id = compute_item_id("local", &unscraped_root);
        scraper_override(
            &fixture,
            r#"
            return {
                search = function(_, query) return {{id="123", title=query}} end,
                fetch = function(_, req)
                    return {external_id=req.id, metadata={title="Scraped title", summary="Scraped summary"}}
                end
            }
            "#,
        );
        let state = fixture.state(true, false);
        *state.scraper.mock.lock().unwrap() =
            Some(|_, _, _| Ok(scraper_mock_response(200, json!({"results":[]}))));
        state.scraper.initialize().await;
        let router = crate::build_app(state.clone());

        // 1. Invalid mode returns 400.
        let bad = admin_request(
            router.clone(),
            "POST",
            "/api/v1/admin/libraries/local/rescan",
            Some(TOKEN),
            json!({"mode":"unknown"}).to_string(),
        )
        .await;
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        // 2. Empty body defaults to incremental (only unscraped games).
        let inc = json_body(
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/libraries/local/rescan",
                Some(TOKEN),
                "",
            )
            .await,
            StatusCode::ACCEPTED,
        )
        .await;
        assert_eq!(
            inc,
            json!({"accepted":true,"library_id":"local","mode":"incremental","scanning":true,"scrape_job_id":null})
        );
        wait_for_library_scan(&state, "local").await;
        let job = state.scrape_jobs.list_jobs().remove(0);
        let inc_job_id = job.id;
        assert_eq!(job.total, 1);
        wait_for_scrape_job(&router, &format!("{SCRAPE_JOBS}/{inc_job_id}"), "completed").await;
        {
            let catalog = state.read_catalog();
            assert_eq!(
                catalog.get_game(&fixture.id).unwrap().title,
                "Already filled"
            );
            assert_eq!(
                catalog.get_game(&unscraped_id).unwrap().title,
                "Scraped title"
            );
        }

        // 3. fill_missing scans all games without overwriting existing title.
        let fill = json_body(
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/libraries/local/rescan",
                Some(TOKEN),
                json!({"mode":"fill_missing"}).to_string(),
            )
            .await,
            StatusCode::ACCEPTED,
        )
        .await;
        assert_eq!(
            fill,
            json!({"accepted":true,"library_id":"local","mode":"fill_missing","scanning":true,"scrape_job_id":null})
        );
        wait_for_library_scan(&state, "local").await;
        let job = state.scrape_jobs.list_jobs().remove(0);
        let fill_job_id = job.id;
        assert_eq!(job.total, 2);
        wait_for_scrape_job(
            &router,
            &format!("{SCRAPE_JOBS}/{fill_job_id}"),
            "completed",
        )
        .await;
        {
            let catalog = state.read_catalog();
            let existing = catalog.get_game(&fixture.id).unwrap();
            assert_eq!(existing.title, "Already filled");
            assert_eq!(existing.summary.as_deref(), Some("Scraped summary"));
        }

        // 4. replace_all overwrites existing metadata title across the whole library.
        let replace = json_body(
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/libraries/local/rescan",
                Some(TOKEN),
                json!({"mode":"replace_all"}).to_string(),
            )
            .await,
            StatusCode::ACCEPTED,
        )
        .await;
        assert_eq!(
            replace,
            json!({"accepted":true,"library_id":"local","mode":"replace_all","scanning":true,"scrape_job_id":null})
        );
        wait_for_library_scan(&state, "local").await;
        let job = state.scrape_jobs.list_jobs().remove(0);
        let replace_job_id = job.id;
        assert_eq!(job.total, 2);
        wait_for_scrape_job(
            &router,
            &format!("{SCRAPE_JOBS}/{replace_job_id}"),
            "completed",
        )
        .await;
        {
            let catalog = state.read_catalog();
            assert_eq!(
                catalog.get_game(&fixture.id).unwrap().title,
                "Scraped title"
            );
        }
    }

    #[tokio::test]
    async fn scraper_game_search_apply_auto_and_test_use_mock_http() {
        let fixture = AdminFixture::new();
        let cleaned = mkdir(fixture.root.parent().unwrap(), "Moon (v1.2)");
        let cleaned_id = compute_item_id("local", &cleaned);
        scraper_override(
            &fixture,
            r#"
            local function get(path)
                local response = arcadock.http.get("https://store.steampowered.com/" .. path)
                return arcadock.json.decode(response.body)
            end
            return {
                search = function(ctx, query)
                    return {{id=get("search").id, title=query, subtitle=ctx.settings.steamgriddb_api_key}}
                end,
                fetch = function(ctx, request)
                    return {external_id=request.id, metadata={title=get("fetch").title,
                        summary=ctx.settings.steamgriddb_api_key}}
                end,
                test = function(ctx)
                    return {ok=get("test").ok, message=ctx.settings.steamgriddb_api_key}
                end
            }
        "#,
        );
        let state = fixture.state(true, false);
        *state.scraper.mock.lock().unwrap() = Some(|_, url, _| {
            Ok(scraper_mock_response(
                200,
                if url.ends_with("/search") {
                    json!({"id":"123"})
                } else if url.ends_with("/fetch") {
                    json!({"title":"Fetched"})
                } else {
                    assert!(url.ends_with("/test"));
                    json!({"ok":true})
                },
            ))
        });
        let router = crate::build_app(state);
        let send =
            |method, path, body| admin_request(router.clone(), method, path, Some(TOKEN), body);
        assert_eq!(
            send(
                "PUT",
                "/api/v1/admin/plugins/steam",
                r#"{"values":{"steamgriddb_api_key":"private-test-secret"}}"#
            )
            .await
            .status(),
            StatusCode::OK
        );
        let test = json_body(
            send("POST", "/api/v1/admin/plugins/steam/test", "").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(test["ok"], true);
        assert_eq!(test["message"], "[redacted]");
        assert!(test["duration_ms"].is_u64());

        let search_path = format!("/api/v1/admin/games/{cleaned_id}/scrape/search");
        let search = json_body(
            send("POST", &search_path, r#"{"plugin_id":"steam"}"#).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(search["query"], "Moon");
        assert_eq!(search["candidates"][0]["id"], "123");
        assert_eq!(search["candidates"][0]["subtitle"], "[redacted]");
        assert_eq!(search["candidates"][0]["plugin_id"], "steam");
        assert_eq!(search["candidates"][0]["plugin_name"], "Steam");
        assert_eq!(search["errors"], json!([]));
        let path = fixture.edit_url("scrape/apply");
        let apply = json_body(send("POST", &path,
            r#"{"plugin_id":"steam","external_id":"456","mode":"replace_all","want_artwork":false}"#).await, StatusCode::OK).await;
        assert_eq!(apply["game"]["title"], "Fetched");
        assert_eq!(apply["game"]["summary"], "[redacted]");
        assert_eq!(apply["game"]["external_ids"]["steam"], "456");
        assert_eq!(apply["updated_assets"], json!([]));
        assert!(apply["updated_fields"]
            .as_array()
            .unwrap()
            .contains(&json!("title")));
        let path = format!("/api/v1/admin/games/{cleaned_id}/scrape/auto");
        let auto = json_body(
            send("POST", &path, r#"{"plugin_id":"steam"}"#).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(auto["status"], "succeeded");
        assert_eq!(auto["plugin_id"], "steam");
        assert_eq!(auto["matched_id"], "123");
        assert_eq!(auto["game"]["external_ids"]["steam"], "123");
    }

    #[tokio::test]
    async fn scraper_game_search_aggregates_sources_in_provider_order_and_keeps_partial_results() {
        let fixture = AdminFixture::new();
        let mut config = fs::read_to_string(&fixture.config_path).unwrap();
        config.push_str("[libraries.scraper]\nproviders = ['vndb', 'steam']\n");
        fs::write(&fixture.config_path, &config).unwrap();
        scraper_override(
            &fixture,
            r#"
            return {
                search = function(_, query)
                    if query == "Broken" then error("source temporarily unavailable") end
                    return {{id="123", title=query}}
                end,
                fetch = function() end
            }
            "#,
        );
        let state = fixture.state(true, false);
        *state.scraper.mock.lock().unwrap() = Some(|_, url, _| {
            assert_eq!(url, "https://api.vndb.org/kana/vn");
            Ok(scraper_mock_response(
                200,
                json!({"results":[{"id":"v17","title":"VNDB title"}]}),
            ))
        });
        let router = crate::build_app(state);
        let path = fixture.edit_url("scrape/search");
        let search = |body| admin_request(router.clone(), "POST", &path, Some(TOKEN), body);

        let both = json_body(search(r#"{"query":"  Moon  "}"#).await, StatusCode::OK).await;
        assert_eq!(both["query"], "Moon");
        let candidates = both["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0]["id"], "123");
        assert_eq!(candidates[0]["title"], "Moon");
        assert_eq!(candidates[0]["plugin_id"], "steam");
        assert_eq!(candidates[0]["plugin_name"], "Steam");
        assert_eq!(candidates[1]["id"], "v17");
        assert_eq!(candidates[1]["plugin_id"], "vndb");
        assert_eq!(candidates[1]["plugin_name"], "VNDB");
        assert_eq!(both["errors"], json!([]));

        let partial = json_body(search(r#"{"query":"Broken"}"#).await, StatusCode::OK).await;
        assert_eq!(partial["candidates"], json!([candidates[1]]));
        let errors = partial["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["plugin_id"], "steam");
        assert_eq!(errors[0]["plugin_name"], "Steam");
        assert!(errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("source temporarily unavailable"));

        fs::write(
            &fixture.config_path,
            config.replace("['vndb', 'steam']", "['vndb']"),
        )
        .unwrap();
        assert_eq!(
            admin_request(
                router.clone(),
                "PUT",
                "/api/v1/admin/plugins/vndb",
                Some(TOKEN),
                r#"{"enabled":false}"#,
            )
            .await
            .status(),
            StatusCode::OK
        );
        let fallback = json_body(search("{}").await, StatusCode::OK).await;
        assert_eq!(fallback["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(fallback["candidates"][0]["plugin_id"], "steam");
        assert_eq!(fallback["errors"], json!([]));
    }

    #[tokio::test]
    async fn scrape_jobs_retry_real_statuses_and_support_conflict_and_cancel() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
        static PHASE: AtomicUsize = AtomicUsize::new(0);
        let fixture = AdminFixture::new();
        scraper_override(
            &fixture,
            r#"
            return {
                search = function(ctx, query)
                    local response = arcadock.http.get("https://store.steampowered.com/search")
                    if response.status ~= 200 then error("source temporarily unavailable") end
                    return {{id="123",title=query}}
                end,
                fetch = function(ctx, request)
                    local response = arcadock.http.get("https://store.steampowered.com/fetch")
                    if response.status ~= 200 then error("try again: HTTP 429") end
                    return {external_id=request.id, metadata={title="scraped"}}
                end,
            }
        "#,
        );
        let state = fixture.state(true, false);
        *state.scraper.mock.lock().unwrap() = Some(|_, _, _| {
            let attempt = ATTEMPTS.fetch_add(1, SeqCst);
            let status = match PHASE.load(SeqCst) {
                1 => 429,
                2 => 503,
                3 => 400,
                _ if attempt == 0 => 429,
                _ if attempt == 1 => 503,
                _ => 200,
            };
            Ok(scraper_mock_response(status, json!({})))
        });
        let router = crate::build_app(state.clone());
        let send =
            |method, path, body| admin_request(router.clone(), method, path, Some(TOKEN), body);
        let start = "/api/v1/admin/libraries/local/scrape";
        let steam_only = r#"{"plugin_ids":["steam"]}"#;
        let created = json_body(send("POST", start, steam_only).await, StatusCode::ACCEPTED).await;
        let first = created["job"]["id"].as_str().unwrap();
        let detail = format!("{SCRAPE_JOBS}/{first}");
        let completed = wait_for_scrape_job(&router, &detail, "completed").await;
        assert_eq!(ATTEMPTS.load(SeqCst), 4);
        assert_eq!(completed["items"][0]["status"], "succeeded");
        let item_id = completed["items"][0]["item_id"].as_str().unwrap();
        assert_eq!(
            completed["items"][0]["item_title"],
            state.read_catalog().get_game(item_id).unwrap().title
        );

        PHASE.store(1, SeqCst);
        let created = json_body(send("POST", start, steam_only).await, StatusCode::ACCEPTED).await;
        let second = created["job"]["id"].as_str().unwrap();
        assert_error(
            send("POST", start, steam_only).await,
            StatusCode::CONFLICT,
            "CONFLICT",
        )
        .await;
        let list = json_body(send("GET", SCRAPE_JOBS, "").await, StatusCode::OK).await;
        assert_eq!(list["jobs"][0]["id"], second);
        assert_eq!(list["jobs"][1]["id"], first);
        assert!(list["jobs"][0].get("items").is_none());
        let detail = format!("{SCRAPE_JOBS}/{second}");
        let cancel = format!("{detail}/cancel");
        let cancelled = json_body(send("POST", &cancel, "").await, StatusCode::OK).await;
        assert_eq!(cancelled["job"]["id"], second);
        let terminal = wait_for_scrape_job(&router, &detail, "cancelled").await;
        assert!(terminal["items"].as_array().unwrap().len() <= 1);

        for (phase, attempts) in [(2, 3), (3, 1)] {
            PHASE.store(phase, SeqCst);
            ATTEMPTS.store(0, SeqCst);
            let created =
                json_body(send("POST", start, steam_only).await, StatusCode::ACCEPTED).await;
            let id = created["job"]["id"].as_str().unwrap();
            let failed =
                wait_for_scrape_job(&router, &format!("{SCRAPE_JOBS}/{id}"), "completed").await;
            assert_eq!(failed["items"][0]["status"], "failed");
            assert_eq!(ATTEMPTS.load(SeqCst), attempts);
        }
        state
            .catalog
            .write()
            .unwrap()
            .remove_library("local", Vec::new());
        let removed = json_body(
            send("GET", &format!("{SCRAPE_JOBS}/{first}"), "").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(removed["job"]["items"][0]["item_title"], "已移除的游戏");
    }

    async fn wait_for_scrape_job(router: &Router, url: &str, terminal: &str) -> Value {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let response = admin_request(router.clone(), "GET", url, Some(TOKEN), "").await;
                let body = json_body(response, StatusCode::OK).await;
                if body["job"]["status"] == terminal {
                    return body["job"].clone();
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("job reached expected status")
    }

    #[tokio::test]
    async fn categorized_games_and_component_downloads_use_the_scan_index() {
        let fixture = AdminFixture::new();
        let game = mkdir(fixture.temp.path(), "collection/PC/RPG/Series/Moon");
        fs::write(mkdir(&game, "base").join("game.exe"), b"game").unwrap();
        fs::write(mkdir(&game, "patch").join("update.bin"), b"update").unwrap();
        fs::write(
            mkdir(fixture.temp.path(), "collection/PC/RPGs/Other").join("other.exe"),
            [],
        )
        .unwrap();
        fs::write(
            &fixture.config_path,
            "[[libraries]]\nid = 'local'\nname = 'Games'\npaths = ['collection']\n[libraries.scan]\nuse_standard_package_layout = true\n",
        )
        .unwrap();
        let router = fixture.router(true, false);
        let all = get_with_auth(router.clone(), GAMES, TOKEN).await;
        let all_tag = all.headers()[header::ETAG].clone();
        assert_eq!(
            json_body(all, StatusCode::OK).await["games"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let filtered_url = format!("{GAMES}?category=%20//pC//rPg/%20");
        let filtered = get_with_auth(router.clone(), &filtered_url, TOKEN).await;
        let filtered_tag = filtered.headers()[header::ETAG].clone();
        assert_ne!(all_tag, filtered_tag);
        let id = compute_item_id("local", &game);
        let body = json_body(filtered, StatusCode::OK).await;
        let games = body["games"].as_array().unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0]["id"], id);
        assert_eq!(games[0]["category_path"], json!(["PC", "RPG", "Series"]));
        for (category, tag, status) in [
            ("PC/RPG", &filtered_tag, StatusCode::NOT_MODIFIED),
            ("PC/RPG", &all_tag, StatusCode::OK),
            ("PC/RPGs", &filtered_tag, StatusCode::OK),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::get(format!("{GAMES}?category={category}"))
                        .header(header::AUTHORIZATION, TOKEN)
                        .header(header::IF_NONE_MATCH, tag)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
        }

        let url = format!("{GAMES}/{id}");
        let detail = json_body(
            get_with_auth(router.clone(), &url, TOKEN).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(detail["category_path"], games[0]["category_path"]);
        assert_eq!(
            detail["components"],
            json!([
                {"name":"base","kind":"base","size_bytes":4,"file_count":1},
                {"name":"patch","kind":"patch","size_bytes":6,"file_count":1}
            ])
        );

        let download = format!("{url}/download");
        let response = get_with_auth(
            router.clone(),
            &format!("{download}?component=patch"),
            TOKEN,
        )
        .await;
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"Moon-patch.zip\"; filename*=UTF-8''Moon-patch.zip"
        );
        assert_archive(&archive_bytes(response).await, &[("update.bin", b"update")]);
        let whole =
            get_with_auth(router.clone(), &format!("{download}?component=%20"), TOKEN).await;
        assert_archive(
            &archive_bytes(whole).await,
            &[("base/game.exe", b"game"), ("patch/update.bin", b"update")],
        );
        for name in ["missing", "../other", "base/game.exe", "PATCH"] {
            assert_not_found(
                get_with_auth(
                    router.clone(),
                    &format!("{download}?component={name}"),
                    TOKEN,
                )
                .await,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn library_scan_settings_persist_and_trigger_a_scan_without_path_changes() {
        let fixture = AdminFixture::new();
        mkdir(fixture.temp.path(), "extra/Group/Moon");
        let router = fixture.router(true, false);
        let url = format!("{ADMIN_LIBRARIES}/extra");
        for (method, path, payload, status, mode) in [
            (
                "POST",
                ADMIN_LIBRARIES,
                r#"{"id":"extra","name":"Extra","paths":["extra"],"scan":{"mode":"flat"}}"#,
                StatusCode::CREATED,
                "flat",
            ),
            (
                "PUT",
                url.as_str(),
                r#"{"name":"Extra","paths":["extra"],"scan":{"mode":"fixed_depth","depth":2}}"#,
                StatusCode::OK,
                "fixed_depth",
            ),
            (
                "PUT",
                url.as_str(),
                r#"{"name":"Renamed","paths":["extra"]}"#,
                StatusCode::OK,
                "fixed_depth",
            ),
        ] {
            let response = admin_request(router.clone(), method, path, Some(TOKEN), payload).await;
            let body = json_body(response, status).await;
            assert_eq!(body["libraries"][1]["scan"]["mode"], mode);
            let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
            let saved = db.get_library("extra").unwrap().unwrap().config;
            assert_eq!(json!(saved.scan.mode), mode);
            if mode == "fixed_depth" {
                assert_eq!(saved.scan.depth, Some(2));
            }
            for attempt in 0..100 {
                let response = get_with_auth(router.clone(), ADMIN_LIBRARIES, TOKEN).await;
                let body = json_body(response, StatusCode::OK).await;
                let library = &body["libraries"][1];
                assert_eq!(library["scan"]["mode"], mode);
                if library["scanning"] == false {
                    let query = format!("{GAMES}?library=extra");
                    let games = json_body(
                        get_with_auth(router.clone(), &query, TOKEN).await,
                        StatusCode::OK,
                    )
                    .await;
                    let expected = if mode == "flat" { "Group" } else { "Moon" };
                    assert_eq!(games["games"][0]["folder_name"], expected);
                    break;
                }
                assert!(attempt < 99, "background scan did not finish");
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    }

    #[tokio::test]
    async fn scan_preview_resolves_relative_paths_and_validates_requests() {
        let fixture = AdminFixture::new();
        fs::write(
            mkdir(fixture.temp.path(), "preview/RPG/Moon").join("game.exe"),
            [],
        )
        .unwrap();
        let router = fixture.router(true, false);
        let url = format!("{ADMIN_LIBRARIES}/scan-preview");
        let payload = r#"{"paths":["preview"]}"#;
        let response = admin_request(router.clone(), "POST", &url, Some(TOKEN), payload).await;
        let preview = json_body(response, StatusCode::OK).await;
        assert_eq!(preview["total_games"], 1);
        assert_eq!(preview["truncated"], false);
        assert_eq!(preview["errors"], json!([]));
        assert_eq!(preview["items"][0]["relative_path"], "RPG/Moon");
        assert_eq!(preview["items"][0]["category_path"], json!(["RPG"]));
        let games = json_body(
            get_with_auth(router.clone(), GAMES, TOKEN).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(games["games"][0]["folder_name"], "original");

        for (payload, field) in [
            (
                r#"{"paths":["preview"],"scan":{"mode":"fixed_depth"}}"#,
                "depth",
            ),
            (
                r#"{"paths":["preview"],"scan":{"force_game_paths":["RPG/../Moon"]}}"#,
                "force_game_paths",
            ),
            (r#"{"paths":[]}"#, "paths"),
            (r#"{"paths":["  "]}"#, "paths"),
        ] {
            let response = admin_request(router.clone(), "POST", &url, Some(TOKEN), payload).await;
            let error = json_body(response, StatusCode::BAD_REQUEST).await;
            assert!(error["error"]["message"].as_str().unwrap().contains(field));
        }
    }

    #[tokio::test]
    async fn console_routes_require_admin_and_report_config_mode() {
        let fixture = AdminFixture::new();
        let uninit = fixture.router(false, false);
        let health = json_body(get(uninit.clone(), "/api/v1/health").await, StatusCode::OK).await;
        assert_eq!(health, json!({"status": "ok", "initialized": false}));
        assert_error(
            get(uninit, SESSION).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "SETUP_REQUIRED",
        )
        .await;

        let router = fixture.router(true, false);
        let setup_res = request_with_cookie(
            router.clone(),
            "POST",
            "/api/v1/auth/setup",
            None,
            r#"{"username":"admin","password":"admin-password-123"}"#,
        )
        .await;
        assert_eq!(setup_res.status(), StatusCode::CREATED);
        let health = json_body(get(router.clone(), "/api/v1/health").await, StatusCode::OK).await;
        assert_eq!(health, json!({"status": "ok", "initialized": true}));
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
        fs::write(fixture.root.join("game.exe"), []).unwrap();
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
                    "raw": fixture.temp.path().join(raw).to_string_lossy(),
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
        fs::write(added.join("game.exe"), []).unwrap();
        fs::write(updated.join("game.exe"), []).unwrap();
        let added_id = compute_item_id("extra", &added);
        let updated_id = compute_item_id("extra", &updated);
        let meta = mkdir(&fixture.data.join("meta"), &updated_id).join("meta.json");
        fs::write(&meta, r#"{"schema_version":1,"title":"Retained metadata"}"#).unwrap();
        let router = fixture.router(true, false);
        let url = format!("{ADMIN_LIBRARIES}/extra");
        async fn wait_for_library_scan(router: Router, lib_id: &str) {
            for _ in 0..100 {
                let res = get_with_auth(router.clone(), "/api/v1/libraries", TOKEN).await;
                let libs = json_body(res, StatusCode::OK).await;
                if let Some(lib) = libs["libraries"]
                    .as_array()
                    .and_then(|arr| arr.iter().find(|item| item["id"] == lib_id))
                {
                    if lib["scanning"] == false {
                        return;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("library scan did not finish in time for {lib_id}");
        }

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
            assert!(body["scanned_at"].as_str().unwrap().ends_with('Z'));
            assert!(body["duration_ms"].as_u64().is_some());
            assert_eq!(body["scan_errors"], json!([]));
            assert_eq!(body["libraries"].as_array().unwrap().len(), library_count);
            if method == "POST" {
                assert_eq!(body["libraries"][1]["name"], "Added");
                assert_eq!(body["libraries"][1]["paths"].as_array().unwrap().len(), 1);
                assert_eq!(
                    body["libraries"][1]["paths"][0]["raw"],
                    fixture
                        .temp
                        .path()
                        .join("second")
                        .to_string_lossy()
                        .as_ref()
                );
                wait_for_library_scan(router.clone(), "extra").await;
            } else if method == "PUT" {
                assert_eq!(body["libraries"][1]["id"], "extra");
                assert_eq!(body["libraries"][1]["name"], "Updated");
                assert_eq!(
                    body["libraries"][1]["paths"][0]["raw"],
                    fixture.temp.path().join("third").to_string_lossy().as_ref()
                );
                wait_for_library_scan(router.clone(), "extra").await;
            }
            let persisted = fixture.router(true, false);
            for instance in [router.clone(), persisted] {
                let response = get_with_auth(instance, GAMES, TOKEN).await;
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
            let response = get_with_auth(router.clone(), GAMES, TOKEN).await;
            let latest_etag = response.headers()[header::ETAG].clone();
            if method == "DELETE" {
                assert_eq!(
                    latest_etag,
                    scoped_etag(body["etag"].as_str().unwrap(), "all")
                );
            }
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
        let etag =
            get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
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
        assert_eq!(
            get_with_auth(router, GAMES, TOKEN).await.headers()[header::ETAG],
            etag
        );
    }

    #[tokio::test]
    async fn deleted_toml_library_stays_deleted_after_restart() {
        let fixture = AdminFixture::new();
        let mut config = fs::read_to_string(&fixture.config_path).unwrap();
        config.push_str("[[libraries]]\nid = 'keep'\nname = 'Keep'\npaths = ['second']\n");
        mkdir(fixture.temp.path(), "second");
        fs::write(&fixture.config_path, &config).unwrap();

        let state = fixture.state(true, false);
        assert!(state.read_catalog().get_game(&fixture.id).is_some());
        let response = admin_request(
            crate::build_app(state),
            "DELETE",
            &format!("{ADMIN_LIBRARIES}/local"),
            Some(TOKEN),
            "",
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), config);

        let restarted = fixture.state(true, false);
        assert!(restarted.db.libraries_seeded().unwrap());
        assert!(restarted.db.get_library("local").unwrap().is_none());
        assert_eq!(restarted.read_catalog().libraries[0].id, "keep");
        assert!(restarted.read_catalog().get_game(&fixture.id).is_none());
    }

    #[test]
    fn restart_reads_sqlite_without_sources_or_meta_and_recovers_after_db_removal() {
        let fixture = AdminFixture::new();
        let config = fs::read_to_string(&fixture.config_path)
            .unwrap()
            .replace("paths = ['repo']", "paths = ['repo', 'missing']");
        fs::write(&fixture.config_path, config).unwrap();
        let cover = mkdir(&fixture.data.join("libraries"), "local").join("cover.png");
        let poster = mkdir(&fixture.meta_dir(), "assets").join("cover_p.png");
        fs::write(&cover, IMAGE).unwrap();
        fs::write(&poster, IMAGE).unwrap();
        let meta = fixture.meta_dir().join("meta.json");
        fs::write(
            &meta,
            r#"{
            "schema_version":1, "title":"Night Lake", "sort_title":"Lake",
            "version":"1.2", "summary":"A game",
            "launch":{"exe":"game.exe","args":"--windowed"},
            "steam":{"tags":["Deck"], "proton":{"tool":"GE"}},
            "external_ids":{"steam":"42"}
        }"#,
        )
        .unwrap();

        let state = fixture.state(true, false);
        let initial = state.read_catalog().clone();
        let config = state.config.clone();
        drop(state);
        let offline = fixture.temp.path().join("offline");
        let source = fixture.root.parent().unwrap();
        let saved_meta = meta.with_extension("saved");
        fs::rename(source, &offline).unwrap();
        fs::rename(&meta, &saved_meta).unwrap();

        let (db, restarted, pending) = crate::load_index(&config).unwrap();
        assert!(pending.is_empty());
        assert_eq!(restarted.etag, initial.etag);
        assert_eq!(restarted.scan_errors, initial.scan_errors);
        assert_eq!(restarted.scan_errors.len(), 1);
        assert_eq!(restarted.scanned_at, initial.scanned_at);
        assert_eq!(restarted.duration_ms, initial.duration_ms);
        assert_eq!(restarted.source_paths, initial.source_paths);
        assert_eq!(restarted.libraries, initial.libraries);
        let game = restarted.get_game(&fixture.id).unwrap();
        assert_eq!(game.title, "Night Lake");
        assert_eq!(game.assets[&AssetSlot::CoverP], poster);
        assert_eq!(restarted.libraries[0].cover_path.as_ref(), Some(&cover));
        assert_eq!(restarted.libraries[0].preview_covers.len(), 1);
        drop(db);

        fs::rename(&offline, source).unwrap();
        fs::rename(&saved_meta, &meta).unwrap();
        fs::remove_file(fixture.data.join("arcadock.db")).unwrap();
        let (db, catalog, pending) = crate::load_index(&config).unwrap();
        assert!(catalog.games.is_empty());
        assert_eq!(pending, ["local"]);
        drop(db);
        let recovered = scanned_state((*config).clone());
        let recovered = recovered.read_catalog();
        assert_eq!(recovered.etag, initial.etag);
        assert_eq!(
            recovered.get_game(&fixture.id).unwrap().stored_metadata(),
            initial.get_game(&fixture.id).unwrap().stored_metadata()
        );
        assert_eq!(recovered.libraries, initial.libraries);
        assert_eq!(fs::read(cover).unwrap(), IMAGE);
        assert_eq!(fs::read(poster).unwrap(), IMAGE);
    }

    #[test]
    fn cli_path_override_marks_only_default_pending() {
        let fixture = AdminFixture::new();
        let file_state = fixture.state(true, false);
        let first = fixture.state(true, true);
        let mut config = (*first.config).clone();
        let replacement = mkdir(fixture.temp.path(), "replacement");
        config.source = config::ConfigSource::SingleRepo(replacement.clone());
        let (db, _, pending) = crate::load_index(&config).unwrap();
        assert_eq!(pending, ["default"]);
        assert_eq!(
            db.get_library("default").unwrap().unwrap().config.paths,
            [replacement]
        );
        assert!(db
            .get_library("local")
            .unwrap()
            .unwrap()
            .scan
            .last_scanned_at
            .is_some());
        drop((file_state, first, db));

        let state = scanned_state(config);
        let catalog = state.read_catalog();
        assert_eq!(catalog.games.len(), 1);
        assert_eq!(catalog.games[0].library_id, "local");
    }

    #[tokio::test]
    async fn library_writes_use_sqlite_without_reopening_toml() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let invalid = "admin_token = 'fixture-token' junk";
        fs::write(&fixture.config_path, invalid).unwrap();
        let response = admin_request(
            router,
            "POST",
            ADMIN_LIBRARIES,
            Some(TOKEN),
            r#"{"id":"extra","name":"Games","paths":["repo"]}"#,
        )
        .await;
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), invalid);
    }

    #[tokio::test]
    async fn single_repo_library_routes_are_read_only() {
        let fixture = AdminFixture::new();
        fs::write(fixture.root.join("game.exe"), []).unwrap();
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
    async fn a1_admin_unconfigured_token_allows_cookie_admin() {
        let fixture = AdminFixture::new();
        let router = fixture.router(false, false);
        assert_error(
            admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "").await,
            StatusCode::SERVICE_UNAVAILABLE,
            "SETUP_REQUIRED",
        )
        .await;
        let setup = request_with_cookie(
            router.clone(),
            "POST",
            "/api/v1/auth/setup",
            None,
            r#"{"username":"admin","password":"admin-password-123"}"#,
        )
        .await;
        assert_eq!(setup.status(), StatusCode::CREATED);
        let cookie = cookie_pair_from_response(&setup);
        let rescan_res =
            request_with_cookie(router.clone(), "POST", RESCAN, Some(&cookie), "").await;
        assert_eq!(rescan_res.status(), StatusCode::OK);
        assert_error(
            admin_request(router, "POST", RESCAN, Some(TOKEN), "").await,
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;
    }

    #[tokio::test]
    async fn a2_admin_rejects_missing_or_invalid_credentials() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let setup = request_with_cookie(
            router.clone(),
            "POST",
            "/api/v1/auth/setup",
            None,
            r#"{"username":"admin","password":"admin-password-123"}"#,
        )
        .await;
        assert_eq!(setup.status(), StatusCode::CREATED);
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
    async fn a3_rescan_uses_database_config_and_replaces_catalog() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let before =
            get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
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
        let response = get_with_auth(router, GAMES, TOKEN).await;
        assert_ne!(response.headers()[header::ETAG], before);
        assert_eq!(
            response.headers()[header::ETAG],
            scoped_etag(summary["etag"].as_str().unwrap(), "all")
        );
        let games = json_body(response, StatusCode::OK).await;
        assert_eq!(games["games"][0]["title"], "new");
        assert_eq!(games["games"][1]["library_id"], "local");
    }

    #[tokio::test]
    async fn a4_rescan_does_not_reopen_toml() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let original = get_with_auth(router.clone(), GAMES, TOKEN).await;
        let etag = original.headers()[header::ETAG].clone();
        let original = body_bytes(original).await;
        fs::write(&fixture.config_path, "admin_token = 'fixture-token' junk").unwrap();

        let response = admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "").await;
        assert_eq!(response.status(), StatusCode::OK);
        let response = get_with_auth(router, GAMES, TOKEN).await;
        assert_eq!(response.headers()[header::ETAG], etag);
        assert_eq!(body_bytes(response).await, original);
    }

    #[tokio::test]
    async fn a5_rescan_reloads_single_repo() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, true);
        fs::write(
            mkdir(fixture.temp.path(), "repo/another").join("game.exe"),
            [],
        )
        .unwrap();
        fs::remove_dir(&fixture.root).unwrap();
        let response = admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "").await;
        assert_eq!(json_body(response, StatusCode::OK).await["game_count"], 1);
        let games = json_body(get_with_auth(router, GAMES, TOKEN).await, StatusCode::OK).await;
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
        let setup = request_with_cookie(
            router.clone(),
            "POST",
            "/api/v1/auth/setup",
            None,
            r#"{"username":"admin","password":"admin-password-123"}"#,
        )
        .await;
        assert_eq!(setup.status(), StatusCode::CREATED);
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
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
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
        let before =
            get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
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
        let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
        let indexed = db
            .list_games(Some("local"))
            .unwrap()
            .into_iter()
            .find(|game| game.id == fixture.id)
            .unwrap()
            .metadata;
        assert!(indexed.has_metadata);
        assert_eq!(indexed.title, saved["title"].as_str().unwrap());
        assert_eq!(indexed.sort_title, saved["sort_title"].as_str().unwrap());
        assert_eq!(json!(indexed.launch), saved["launch"]);
        assert!(!meta.join("meta.json.tmp").exists());
        assert_eq!(
            json_body(
                get_with_auth(router.clone(), &fixture.public_url(""), TOKEN).await,
                StatusCode::OK
            )
            .await,
            updated
        );
        let response = get_with_auth(router.clone(), GAMES, TOKEN).await;
        let updated_etag = response.headers()[header::ETAG].clone();
        assert_ne!(updated_etag, before);
        assert_eq!(
            json_body(response, StatusCode::OK).await["games"][0]["id"],
            fixture.id
        );
        let response = admin_request(router, "POST", RESCAN, Some(TOKEN), "").await;
        assert_eq!(
            scoped_etag(
                json_body(response, StatusCode::OK).await["etag"]
                    .as_str()
                    .unwrap(),
                "all"
            ),
            updated_etag.to_str().unwrap()
        );
        assert_eq!(
            fs::read(fixture.root.join("launch.exe")).unwrap(),
            b"source"
        );
        assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 1);

        let config = config::load_from_cli(config::CliArgs {
            config: Some(fixture.config_path.clone()),
            data_dir: Some(fixture.root.join("nested-data")),
            admin_token: Some("fixture-token".into()),
            ..Default::default()
        })
        .unwrap();
        let router = crate::build_app(scanned_state(config));
        let response =
            admin_request(router, "PUT", &fixture.edit_url("meta"), Some(TOKEN), "{}").await;
        assert_error(
            response,
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
        )
        .await;
        assert!(!fixture.root.join("nested-data/meta").exists());
    }

    #[tokio::test]
    async fn metadata_edit_waits_for_same_library_scan_to_publish() {
        let fixture = AdminFixture::new();
        let state = fixture.state(true, false);
        let scan_state = state.clone();
        let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let scan = tokio::task::spawn_blocking(move || {
            let lock = scan_state.library_write_lock("local");
            let _guard = lock.lock().unwrap();
            let library = scan_state.db.get_library("local").unwrap().unwrap().config;
            locked_tx.send(()).unwrap();
            release_rx.blocking_recv().unwrap();
            scan_state.scan_library(&library).unwrap();
        });
        locked_rx.await.unwrap();
        let edit_url = fixture.edit_url("meta");
        let mut edit = tokio::spawn(async move {
            admin_request(
                crate::build_app(state),
                "PUT",
                &edit_url,
                Some(TOKEN),
                r#"{"title":"After scan"}"#,
            )
            .await
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut edit)
                .await
                .is_err()
        );
        assert!(!fixture.meta_dir().join("meta.json").exists());

        release_tx.send(()).unwrap();
        scan.await.unwrap();
        assert_eq!(edit.await.unwrap().status(), StatusCode::OK);
        let restarted = fixture.state(true, false);
        assert_eq!(
            restarted
                .read_catalog()
                .get_game(&fixture.id)
                .unwrap()
                .title,
            "After scan"
        );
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
        assert!(!fixture.data.join("meta").exists());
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
        let overview = "/api/v1/admin/overview";
        assert_eq!(
            json_body(
                get_with_auth(router.clone(), overview, TOKEN).await,
                StatusCode::OK
            )
            .await["scan_errors"]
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
        let body = json_body(
            get_with_auth(router.clone(), overview, TOKEN).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(body["scan_errors"].as_array().unwrap().len(), 1);
        assert_eq!(body["scan_errors"][0]["item_id"], other_id);
        let body = json_body(
            get_with_auth(router, "/api/v1/libraries", TOKEN).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(body["libraries"][0]["error_count"], 1);
        let restarted = fixture.state(true, false);
        assert_eq!(restarted.read_catalog().scan_errors.len(), 1);
        assert_eq!(restarted.read_catalog().libraries[0].error_count, 1);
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
        assert!(!fixture.data.join("meta").exists());

        let public = fixture.public_url("/assets/cover_p");
        let assets = fixture.meta_dir().join("assets");
        let mut etag =
            get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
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
            let current =
                get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
            assert_ne!(current, etag);
            etag = current;
        }
        assert_eq!(
            body_bytes(get_with_auth(router, &public, TOKEN).await).await,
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
        let before =
            get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
        let url = fixture.edit_url("assets/logo");
        let expected = json!({"assets":{"icon":fixture.public_url("/assets/icon")}});
        let first = admin_request(router.clone(), "DELETE", &url, Some(TOKEN), "").await;
        assert_eq!(json_body(first, StatusCode::OK).await, expected);
        let after =
            get_with_auth(router.clone(), GAMES, TOKEN).await.headers()[header::ETAG].clone();
        assert_ne!(before, after);
        assert_not_found(
            get_with_auth(router.clone(), &fixture.public_url("/assets/logo"), TOKEN).await,
        )
        .await;
        let second = admin_request(router.clone(), "DELETE", &url, Some(TOKEN), "").await;
        assert_eq!(json_body(second, StatusCode::OK).await, expected);
        assert_eq!(
            get_with_auth(router, GAMES, TOKEN).await.headers()[header::ETAG],
            after
        );
        assert_eq!(fs::read_dir(images).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn metadata_api_reports_authoritative_languages_and_plugins() {
        let fixture = AdminFixture::new();
        let state = fixture.state(true, false);
        state.scraper.reload().await.unwrap();
        let router = crate::build_app(state);
        let url = "/api/v1/meta";
        let body = json_body(
            get_with_auth(router.clone(), url, TOKEN).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(
            body["languages"],
            json!(config::metadata_languages().collect::<Vec<_>>())
        );
        assert_eq!(
            body["default_plugins"],
            json!(config::DEFAULT_SCRAPER_PROVIDERS)
        );
        let plugins = body["plugins"].as_array().unwrap();
        let steam = plugins
            .iter()
            .find(|plugin| plugin["id"] == "steam")
            .unwrap();
        assert_eq!(
            *steam,
            json!({
                "id": "steam",
                "name": "Steam",
                "enabled": true,
                "capabilities": ["metadata", "artwork"],
                "external_id_key": "steam",
                "id_patterns": [{"prefix": "appid", "separators": [":", "="], "include_prefix": false}],
            })
        );
        let vndb = plugins
            .iter()
            .find(|plugin| plugin["id"] == "vndb")
            .unwrap();
        assert_eq!(
            vndb["id_patterns"],
            json!([{"prefix": "v", "include_prefix": true}])
        );
        assert_eq!(
            admin_request(router, "PUT", url, Some(TOKEN), "{}")
                .await
                .status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    #[tokio::test]
    async fn system_settings_api_validates_persists_and_resolves_languages() {
        let fixture = Fixture::new("Language Game");
        let cookie = fixture.setup_admin_cookie().await;
        let path = "/api/v1/admin/settings";
        let update =
            |cookie, body| request_with_cookie(fixture.router(), "PUT", path, cookie, body);
        let read = || get_with_cookie(fixture.router(), path, &cookie);
        let resolve = |config| {
            fixture
                .state
                .resolve_scraper_config(config)
                .unwrap()
                .languages()
        };

        let valid = r#"{"metadata_language":"JAPANESE","metadata_fallback_language":"TCHINESE"}"#;
        assert_eq!(
            get(fixture.router(), path).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(update(None, valid).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            json_body(read().await, StatusCode::OK).await,
            json!({"metadata_language":"zh-Hans","metadata_fallback_language":"en"})
        );
        assert_eq!(resolve(ScraperConfig::default()), ["zh-Hans", "en"]);

        for invalid in [
            r#"{"metadata_language":"","metadata_fallback_language":"en"}"#,
            r#"{"metadata_language":"ja","metadata_fallback_language":"xx"}"#,
            r#"{"metadata_language":"ja","metadata_fallback_language":"en","theme":"dark"}"#,
        ] {
            assert_eq!(
                update(Some(&cookie), invalid).await.status(),
                StatusCode::BAD_REQUEST
            );
        }
        let expected = json!({"metadata_language":"ja","metadata_fallback_language":"zh-Hant"});
        assert_eq!(
            json_body(update(Some(&cookie), valid).await, StatusCode::OK).await,
            expected
        );
        assert_eq!(json_body(read().await, StatusCode::OK).await, expected);
        let reopened = Db::open(&fixture.state.config.data_dir.join("arcadock.db")).unwrap();
        assert_eq!(json!(reopened.system_settings().unwrap()), expected);

        assert_eq!(resolve(ScraperConfig::default()), ["ja", "zh-Hant"]);
        let config = ScraperConfig {
            language: Some("ko".into()),
            ..Default::default()
        };
        assert_eq!(resolve(config), ["ko", "zh-Hant"]);
        let config = ScraperConfig {
            fallback_language: Some("en".into()),
            ..Default::default()
        };
        assert_eq!(resolve(config), ["ja", "en"]);
        for fallback in ["", "TCHINESE"] {
            let config = ScraperConfig {
                language: Some("zh-Hant".into()),
                fallback_language: Some(fallback.into()),
                ..Default::default()
            };
            assert_eq!(resolve(config), ["zh-Hant"]);
        }

        for fallback in [" KOREANA ", ""] {
            let body = json!({"metadata_language":"ko","metadata_fallback_language":fallback});
            let response = request_with_cookie(
                fixture.router(),
                "PUT",
                path,
                Some(&cookie),
                body.to_string(),
            )
            .await;
            assert_eq!(
                json_body(response, StatusCode::OK).await,
                json!({"metadata_language":"ko","metadata_fallback_language":""})
            );
            assert_eq!(resolve(ScraperConfig::default()), ["ko"]);
        }
    }

    #[tokio::test]
    async fn preferences_api_saves_only_theme_after_migrating_legacy_admin_languages() {
        let fixture = Fixture::new("Legacy Preferences");
        let cookie = fixture.setup_admin_cookie().await;
        let db_path = fixture.state.config.data_dir.join("arcadock.db");
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.execute("DELETE FROM app_meta WHERE key = 'system_settings'", [])
            .unwrap();
        raw.execute(
            "UPDATE users SET preferences_json = ?1 WHERE username = 'admin'",
            [r#"{"theme":"light","metadata_language":"japanese","metadata_fallback_language":"tchinese"}"#],
        ).unwrap();

        let state = scanned_state((*fixture.state.config).clone());
        let router = api_router(state);
        let read = |url| get_with_cookie(router.clone(), url, &cookie);
        let expected = json!({"metadata_language":"ja","metadata_fallback_language":"zh-Hant"});
        assert_eq!(
            json_body(read("/api/v1/admin/settings").await, StatusCode::OK).await,
            expected
        );
        assert_eq!(
            json_body(read("/api/v1/auth/me").await, StatusCode::OK).await["user"]["preferences"],
            json!({"theme":"light"})
        );

        let path = "/api/v1/auth/preferences";
        let update = |cookie, body| request_with_cookie(router.clone(), "PUT", path, cookie, body);
        let valid = r#"{"theme":"dark"}"#;
        assert_eq!(update(None, valid).await.status(), StatusCode::UNAUTHORIZED);
        for invalid in [
            r#"{"theme":"blue"}"#,
            r#"{"theme":"light","metadata_language":"ja"}"#,
            "{}",
        ] {
            assert_eq!(
                update(Some(&cookie), invalid).await.status(),
                StatusCode::BAD_REQUEST
            );
        }

        let updated = json_body(update(Some(&cookie), valid).await, StatusCode::OK).await;
        assert_eq!(updated["user"]["preferences"], json!({"theme":"dark"}));
        for path in ["/api/v1/auth/status", "/api/v1/auth/me"] {
            assert_eq!(
                json_body(read(path).await, StatusCode::OK).await["user"]["preferences"],
                json!({"theme":"dark"})
            );
        }
        let list = json_body(read("/api/v1/admin/users").await, StatusCode::OK).await;
        assert_eq!(list["users"][0]["preferences"], json!({"theme":"dark"}));
        let saved: String = raw
            .query_row(
                "SELECT preferences_json FROM users WHERE username = 'admin'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&saved).unwrap(),
            json!({"theme":"dark"})
        );
        let reopened = Db::open(&db_path).unwrap();
        assert_eq!(json!(reopened.system_settings().unwrap()), expected);
    }

    #[tokio::test]
    async fn auth_setup_initializes_once_and_prevents_concurrent_race() {
        let fixture = Fixture::new("Race Game");
        let status = json_body(
            get(fixture.router(), "/api/v1/auth/status").await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(
            status,
            json!({"initialized": false, "authenticated": false, "user": Value::Null})
        );
        assert_error(
            get(fixture.router(), GAMES).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "SETUP_REQUIRED",
        )
        .await;

        let r1 = fixture.router();
        let r2 = fixture.router();
        let payload =
            r#"{"username":"admin","display_name":"Admin","password":"strong-password-1"}"#;
        let (res1, res2) = tokio::join!(
            request_with_cookie(r1, "POST", "/api/v1/auth/setup", None, payload),
            request_with_cookie(r2, "POST", "/api/v1/auth/setup", None, payload),
        );
        let mut statuses = [res1.status(), res2.status()];
        statuses.sort_by_key(|status| status.as_u16());
        assert_eq!(statuses, [StatusCode::CREATED, StatusCode::CONFLICT]);

        let conflict = if res1.status() == StatusCode::CONFLICT {
            res1
        } else {
            res2
        };
        assert_error(conflict, StatusCode::CONFLICT, "ALREADY_INITIALIZED").await;
    }

    #[tokio::test]
    async fn auth_cookie_attributes_and_csrf_protection() {
        let fixture = Fixture::new("Cookie Game");
        let setup_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/setup",
            None,
            r#"{"username":"admin","password":"strong-password-1"}"#,
        )
        .await;
        assert_eq!(setup_res.status(), StatusCode::CREATED);
        let set_cookie = setup_res.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(set_cookie.starts_with("arcadock_session="));
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("Path=/"));
        assert!(set_cookie.contains("SameSite=Lax"));
        assert!(set_cookie.contains("Max-Age=34560000"));
        assert!(!set_cookie.contains("Secure"));
        let cookie = cookie_pair_from_response(&setup_res);

        // HTTPS via X-Forwarded-Proto attaches Secure; remember_me=false omits Max-Age.
        let login_req = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-proto", "https, http")
            .body(Body::from(
                r#"{"username":"admin","password":"strong-password-1","remember_me":false}"#,
            ))
            .unwrap();
        let login_res = fixture.router().oneshot(login_req).await.unwrap();
        assert_eq!(login_res.status(), StatusCode::OK);
        let login_cookie = login_res.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(login_cookie.contains("Secure"));
        assert!(!login_cookie.contains("Max-Age="));

        // Cross-origin Origin header rejected.
        let cross_origin = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/logout")
            .header(header::COOKIE, &cookie)
            .header(header::HOST, "arcadock.local:8080")
            .header(header::ORIGIN, "https://evil.example")
            .body(Body::empty())
            .unwrap();
        assert_error(
            fixture.router().oneshot(cross_origin).await.unwrap(),
            StatusCode::FORBIDDEN,
            "CSRF_REJECTED",
        )
        .await;

        // Sec-Fetch-Site: cross-site rejected when Origin absent.
        let sec_fetch = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/logout")
            .header(header::COOKIE, &cookie)
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap();
        assert_error(
            fixture.router().oneshot(sec_fetch).await.unwrap(),
            StatusCode::FORBIDDEN,
            "CSRF_REJECTED",
        )
        .await;

        // Same-origin matching X-Forwarded-Host allowed.
        let same_origin = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/logout")
            .header(header::COOKIE, &cookie)
            .header("x-forwarded-host", "Games.Example.COM")
            .header(header::ORIGIN, "https://games.example.com:443")
            .body(Body::empty())
            .unwrap();
        let logout_res = fixture.router().oneshot(same_origin).await.unwrap();
        assert_eq!(logout_res.status(), StatusCode::OK);
        let clear = logout_res.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(clear.contains("Max-Age=0"));
        assert_eq!(clear.split(';').next().unwrap(), "arcadock_session=");
    }

    #[tokio::test]
    async fn auth_login_rate_limits_after_ten_failures() {
        let fixture = Fixture::new("Rate Limit");
        let _ = fixture.setup_admin_cookie().await;
        for _ in 0..10 {
            let res = request_with_cookie(
                fixture.router(),
                "POST",
                "/api/v1/auth/login",
                None,
                r#"{"username":"admin","password":"wrong-password"}"#,
            )
            .await;
            assert_error(res, StatusCode::UNAUTHORIZED, "INVALID_CREDENTIALS").await;
        }
        let blocked = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"admin","password":"admin-pass-123"}"#,
        )
        .await;
        assert_error(blocked, StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED").await;
    }

    #[tokio::test]
    async fn auth_login_scopes_lockout_to_socket_peer() {
        let fixture = Fixture::new("Peer Rate Limit");
        let _ = fixture.setup_admin_cookie().await;
        let router = fixture.router();
        let login = |peer: &str, password: &str, forwarded: &str| {
            let mut request = Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", forwarded)
                .body(Body::from(
                    json!({"username": "admin", "password": password}).to_string(),
                ))
                .unwrap();
            request
                .extensions_mut()
                .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
            router.clone().oneshot(request)
        };

        for _ in 0..10 {
            let failure = login("192.0.2.1:1000", "wrong-password", "192.0.2.2")
                .await
                .unwrap();
            assert_error(failure, StatusCode::UNAUTHORIZED, "INVALID_CREDENTIALS").await;
        }
        let blocked = login("192.0.2.1:2000", "admin-pass-123", "192.0.2.3")
            .await
            .unwrap();
        assert_error(blocked, StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED").await;
        let allowed = login("192.0.2.2:1000", "admin-pass-123", "192.0.2.1")
            .await
            .unwrap();
        assert_eq!(allowed.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn auth_user_cannot_access_unauthorized_libraries_or_admin_routes() {
        let fixture = Fixture::new("Moon Folder");
        let admin_cookie = fixture.setup_admin_cookie().await;

        let create_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/admin/users",
            Some(&admin_cookie),
            r#"{
                "username": "deck",
                "display_name": "Steam Deck",
                "password": "deck-password-1",
                "role": "user",
                "library_access": {"mode": "selected", "library_ids": ["indie"]}
            }"#,
        )
        .await;
        let created = json_body(create_res, StatusCode::CREATED).await;
        assert!(created["user"].get("password_hash").is_none());

        let login_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"deck","password":"deck-password-1","remember_me":true}"#,
        )
        .await;
        assert_eq!(login_res.status(), StatusCode::OK);
        let user_cookie = cookie_pair_from_response(&login_res);

        let libs = json_body(
            get_with_cookie(fixture.router(), "/api/v1/libraries", &user_cookie).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(
            libs,
            json!({"libraries": [
                {
                    "id": "indie",
                    "slug": "库-indie",
                    "name": "库 indie",
                    "game_count": 1,
                    "path_count": 1,
                    "error_count": 0,
                    "total_size_bytes": 0,
                    "cover_url": Value::Null,
                    "preview_covers": [],
                    "scanning": false,
                }
            ]})
        );

        let games = json_body(
            get_with_cookie(fixture.router(), GAMES, &user_cookie).await,
            StatusCode::OK,
        )
        .await;
        let list = games["games"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["title"], "Ridge");

        // Probing unauthorized library or game returns 404.
        assert_not_found(
            get_with_cookie(
                fixture.router(),
                &format!("{GAMES}?library=pc"),
                &user_cookie,
            )
            .await,
        )
        .await;
        assert_not_found(get_with_cookie(fixture.router(), &fixture.url(""), &user_cookie).await)
            .await;
        assert_not_found(
            get_with_cookie(fixture.router(), &fixture.url("/download"), &user_cookie).await,
        )
        .await;
        assert_not_found(
            get_with_cookie(
                fixture.router(),
                &fixture.url("/assets/cover_p"),
                &user_cookie,
            )
            .await,
        )
        .await;

        // Any admin route returns 403 FORBIDDEN.
        for (method, url) in [
            ("GET", "/api/v1/admin/overview"),
            ("GET", "/api/v1/admin/settings"),
            ("PUT", "/api/v1/admin/settings"),
            ("GET", "/api/v1/admin/users"),
            ("POST", "/api/v1/admin/rescan"),
            ("GET", "/api/v1/admin/libraries"),
            ("POST", "/api/v1/admin/libraries/scan-preview"),
        ] {
            assert_error(
                request_with_cookie(fixture.router(), method, url, Some(&user_cookie), "").await,
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
            )
            .await;
        }
    }

    #[tokio::test]
    async fn auth_etag_and_cache_headers_isolate_users_and_permission_changes() {
        let fixture = Fixture::new("Moon Folder");
        let admin_cookie = fixture.setup_admin_cookie().await;

        let create_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/admin/users",
            Some(&admin_cookie),
            r#"{
                "username": "member",
                "password": "member-password-1",
                "role": "user",
                "library_access": {"mode": "selected", "library_ids": ["indie"]}
            }"#,
        )
        .await;
        let user_id = json_body(create_res, StatusCode::CREATED).await["user"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let login_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"member","password":"member-password-1"}"#,
        )
        .await;
        let user_cookie = cookie_pair_from_response(&login_res);

        let admin_res = get_with_cookie(fixture.router(), GAMES, &admin_cookie).await;
        let user_res = get_with_cookie(fixture.router(), GAMES, &user_cookie).await;
        let admin_etag = admin_res.headers()[header::ETAG]
            .to_str()
            .unwrap()
            .to_owned();
        let user_etag = user_res.headers()[header::ETAG]
            .to_str()
            .unwrap()
            .to_owned();
        assert_ne!(admin_etag, user_etag);
        assert_eq!(
            user_res.headers()[header::CACHE_CONTROL],
            "private, no-cache"
        );
        assert_eq!(user_res.headers()[header::VARY], "Cookie");

        // Update user's library permissions -> old ETag must NOT return 304.
        let update_res = request_with_cookie(
            fixture.router(),
            "PUT",
            &format!("/api/v1/admin/users/{user_id}"),
            Some(&admin_cookie),
            r#"{
                "display_name": "Member",
                "role": "user",
                "disabled": false,
                "library_access": {"mode": "selected", "library_ids": ["pc", "indie"]}
            }"#,
        )
        .await;
        assert_eq!(update_res.status(), StatusCode::OK);

        let after_req = Request::get(GAMES)
            .header(header::COOKIE, &user_cookie)
            .header(header::IF_NONE_MATCH, &user_etag)
            .body(Body::empty())
            .unwrap();
        let after_res = fixture.router().oneshot(after_req).await.unwrap();
        assert_eq!(after_res.status(), StatusCode::OK);
        assert_ne!(
            after_res.headers()[header::ETAG].to_str().unwrap(),
            user_etag
        );
    }

    #[tokio::test]
    async fn auth_prevents_self_lockout_and_immediately_revokes_sessions() {
        let fixture = Fixture::new("Revoke Game");
        let admin_cookie = fixture.setup_admin_cookie().await;
        let me = json_body(
            get_with_cookie(fixture.router(), "/api/v1/auth/me", &admin_cookie).await,
            StatusCode::OK,
        )
        .await;
        let admin_id = me["user"]["id"].as_str().unwrap().to_owned();

        // Admin cannot disable or delete self, nor demote the last admin.
        assert_error(
            request_with_cookie(
                fixture.router(),
                "PUT",
                &format!("/api/v1/admin/users/{admin_id}"),
                Some(&admin_cookie),
                r#"{"role":"admin","disabled":true,"library_access":{"mode":"all","library_ids":[]}}"#,
            )
            .await,
            StatusCode::BAD_REQUEST,
            "SELF_OPERATION_FORBIDDEN",
        )
        .await;
        assert_error(
            request_with_cookie(
                fixture.router(),
                "DELETE",
                &format!("/api/v1/admin/users/{admin_id}"),
                Some(&admin_cookie),
                "",
            )
            .await,
            StatusCode::BAD_REQUEST,
            "SELF_OPERATION_FORBIDDEN",
        )
        .await;
        assert_error(
            request_with_cookie(
                fixture.router(),
                "PUT",
                &format!("/api/v1/admin/users/{admin_id}"),
                Some(&admin_cookie),
                r#"{"role":"user","disabled":false,"library_access":{"mode":"all","library_ids":[]}}"#,
            )
            .await,
            StatusCode::BAD_REQUEST,
            "LAST_ADMIN_FORBIDDEN",
        )
        .await;

        // Create user, log in, reset password -> old session immediately 401.
        let created = json_body(
            request_with_cookie(
                fixture.router(),
                "POST",
                "/api/v1/admin/users",
                Some(&admin_cookie),
                r#"{"username":"bob","password":"bob-password-1","role":"user","library_access":{"mode":"all","library_ids":[]}}"#,
            )
            .await,
            StatusCode::CREATED,
        )
        .await;
        let bob_id = created["user"]["id"].as_str().unwrap().to_owned();
        let bob_login = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"bob","password":"bob-password-1"}"#,
        )
        .await;
        let bob_cookie = cookie_pair_from_response(&bob_login);
        assert_eq!(
            request_with_cookie(
                fixture.router(),
                "POST",
                &format!("/api/v1/admin/users/{bob_id}/reset-password"),
                Some(&admin_cookie),
                r#"{"new_password":"bob-password-2"}"#,
            )
            .await
            .status(),
            StatusCode::OK
        );
        assert_error(
            get_with_cookie(fixture.router(), "/api/v1/auth/me", &bob_cookie).await,
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;

        // Disable revokes active session.
        let bob_login2 = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"bob","password":"bob-password-2"}"#,
        )
        .await;
        let bob_cookie2 = cookie_pair_from_response(&bob_login2);
        assert_eq!(
            request_with_cookie(
                fixture.router(),
                "PUT",
                &format!("/api/v1/admin/users/{bob_id}"),
                Some(&admin_cookie),
                r#"{"role":"user","disabled":true,"library_access":{"mode":"all","library_ids":[]}}"#,
            )
            .await
            .status(),
            StatusCode::OK
        );
        assert_error(
            get_with_cookie(fixture.router(), "/api/v1/auth/me", &bob_cookie2).await,
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;

        // Delete removes user.
        assert_eq!(
            request_with_cookie(
                fixture.router(),
                "DELETE",
                &format!("/api/v1/admin/users/{bob_id}"),
                Some(&admin_cookie),
                "",
            )
            .await
            .status(),
            StatusCode::OK
        );
        assert_error(
            request_with_cookie(
                fixture.router(),
                "DELETE",
                &format!("/api/v1/admin/users/{bob_id}"),
                Some(&admin_cookie),
                "",
            )
            .await,
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
        )
        .await;
    }

    #[tokio::test]
    async fn auth_change_password_keeps_current_session_and_revokes_others() {
        let fixture = Fixture::new("Sessions Game");
        let s1 = fixture.setup_admin_cookie().await;
        let s2_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"admin","password":"admin-pass-123","remember_me":true}"#,
        )
        .await;
        let s2 = cookie_pair_from_response(&s2_res);

        let sessions = json_body(
            get_with_cookie(fixture.router(), "/api/v1/auth/sessions", &s1).await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);
        assert!(sessions["sessions"][0].get("token_hash").is_none());
        assert!(sessions["sessions"][0].get("expires_at").is_none());

        let change_res = request_with_cookie(
            fixture.router(),
            "PUT",
            "/api/v1/auth/password",
            Some(&s1),
            r#"{"current_password":"admin-pass-123","new_password":"new-admin-pass-456"}"#,
        )
        .await;
        assert_eq!(change_res.status(), StatusCode::OK);

        // Current session s1 stays valid; other session s2 is revoked.
        assert_eq!(
            get_with_cookie(fixture.router(), "/api/v1/auth/me", &s1)
                .await
                .status(),
            StatusCode::OK
        );
        assert_error(
            get_with_cookie(fixture.router(), "/api/v1/auth/me", &s2).await,
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;
    }

    #[tokio::test]
    async fn auth_legacy_admin_token_transition_compatibility() {
        let fixture = AdminFixture::new();
        let router = fixture.router(true, false);
        let overview = json_body(
            admin_request(
                router.clone(),
                "GET",
                "/api/v1/admin/overview",
                Some(TOKEN),
                "",
            )
            .await,
            StatusCode::OK,
        )
        .await;
        assert_eq!(overview["legacy_token_configured"], true);
        assert_eq!(
            admin_request(router.clone(), "POST", RESCAN, Some(TOKEN), "")
                .await
                .status(),
            StatusCode::OK
        );
        assert_error(
            admin_request(
                router.clone(),
                "PUT",
                "/api/v1/auth/password",
                Some(TOKEN),
                "{}",
            )
            .await,
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
        )
        .await;
        assert_error(
            admin_request(router, "POST", RESCAN, Some("Bearer invalid"), "").await,
            StatusCode::SERVICE_UNAVAILABLE,
            "SETUP_REQUIRED",
        )
        .await;
    }

    #[tokio::test]
    async fn library_cover_lifecycle_validation_and_authorization() {
        let fixture = Fixture::new("Moon Folder");
        let admin_cookie = fixture.setup_admin_cookie().await;

        let create_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/admin/users",
            Some(&admin_cookie),
            r#"{
                "username": "viewer",
                "password": "viewer-password-1",
                "role": "user",
                "library_access": {"mode": "selected", "library_ids": ["indie"]}
            }"#,
        )
        .await;
        assert_eq!(create_res.status(), StatusCode::CREATED);
        let login_res = request_with_cookie(
            fixture.router(),
            "POST",
            "/api/v1/auth/login",
            None,
            r#"{"username":"viewer","password":"viewer-password-1"}"#,
        )
        .await;
        let user_cookie = cookie_pair_from_response(&login_res);

        let admin_cover_url = "/api/v1/admin/libraries/pc/cover";
        let public_cover_url = "/api/v1/libraries/pc/cover";

        // No cover yet -> 404.
        assert_not_found(get_with_cookie(fixture.router(), public_cover_url, &admin_cookie).await)
            .await;

        // Invalid image -> 400 INVALID_IMAGE.
        assert_error(
            request_with_cookie(
                fixture.router(),
                "PUT",
                admin_cover_url,
                Some(&admin_cookie),
                "not-an-image",
            )
            .await,
            StatusCode::BAD_REQUEST,
            "INVALID_IMAGE",
        )
        .await;

        // Non-existent library -> 404.
        assert_not_found(
            request_with_cookie(
                fixture.router(),
                "PUT",
                "/api/v1/admin/libraries/missing/cover",
                Some(&admin_cookie),
                IMAGE,
            )
            .await,
        )
        .await;

        // Non-admin cannot upload/delete cover or rescan library.
        for (method, url) in [
            ("PUT", admin_cover_url),
            ("DELETE", admin_cover_url),
            ("POST", "/api/v1/admin/libraries/pc/rescan"),
        ] {
            assert_error(
                request_with_cookie(fixture.router(), method, url, Some(&user_cookie), IMAGE).await,
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
            )
            .await;
        }

        // Upload PNG cover -> GET serves image with private cache headers.
        let before_etag = get_with_cookie(fixture.router(), GAMES, &admin_cookie)
            .await
            .headers()[header::ETAG]
            .clone();
        let upload = request_with_cookie(
            fixture.router(),
            "PUT",
            admin_cover_url,
            Some(&admin_cookie),
            IMAGE,
        )
        .await;
        let upload_body = json_body(upload, StatusCode::OK).await;
        let cover_url = upload_body["cover_url"].as_str().unwrap().to_owned();
        assert!(cover_url.starts_with("/api/v1/libraries/pc/cover?v="));
        let after_etag = get_with_cookie(fixture.router(), GAMES, &admin_cookie)
            .await
            .headers()[header::ETAG]
            .clone();
        assert_ne!(before_etag, after_etag);

        let cover_res = get_with_cookie(fixture.router(), &cover_url, &admin_cookie).await;
        assert_eq!(cover_res.status(), StatusCode::OK);
        assert_eq!(cover_res.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            cover_res.headers()[header::CACHE_CONTROL],
            "private, max-age=300"
        );
        assert_eq!(cover_res.headers()[header::VARY], "Cookie");
        assert_eq!(body_bytes(cover_res).await.as_ref(), IMAGE);

        // Unauthorized user probing pc cover receives 404.
        assert_not_found(get_with_cookie(fixture.router(), public_cover_url, &user_cookie).await)
            .await;

        // Replace with WebP cleans up old cover.png.
        let webp = b"RIFF\x00\x00\x00\x00WEBP";
        let replace = request_with_cookie(
            fixture.router(),
            "PUT",
            admin_cover_url,
            Some(&admin_cookie),
            webp.as_slice(),
        )
        .await;
        let cover_url_2 = json_body(replace, StatusCode::OK).await["cover_url"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(cover_url, cover_url_2);
        let dir = fixture.state.config.data_dir.join("libraries/pc");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(dir.join("cover.webp").is_file());

        // Delete is idempotent and clears cover_url.
        let first_del = request_with_cookie(
            fixture.router(),
            "DELETE",
            admin_cover_url,
            Some(&admin_cookie),
            "",
        )
        .await;
        assert_eq!(
            json_body(first_del, StatusCode::OK).await,
            json!({ "cover_url": Value::Null })
        );
        let second_del = request_with_cookie(
            fixture.router(),
            "DELETE",
            admin_cover_url,
            Some(&admin_cookie),
            "",
        )
        .await;
        assert_eq!(
            json_body(second_del, StatusCode::OK).await,
            json!({ "cover_url": Value::Null })
        );
        assert_not_found(get_with_cookie(fixture.router(), public_cover_url, &admin_cookie).await)
            .await;
    }

    #[tokio::test]
    async fn rescan_single_library_supports_file_and_single_repo_modes() {
        let fixture = AdminFixture::new();
        let second = mkdir(fixture.temp.path(), "second");
        fs::write(mkdir(&second, "Keep").join("game.exe"), []).unwrap();
        fs::write(fixture.root.join("game.exe"), []).unwrap();
        fs::write(
            &fixture.config_path,
            "[[libraries]]\nid = 'local'\nname = 'Local'\npaths = ['repo']\n[[libraries]]\nid = 'extra'\nname = 'Extra'\npaths = ['second']\n",
        )
        .unwrap();
        let state = fixture.state(true, false);
        let router = crate::build_app(state.clone());

        // Missing library returns 404.
        assert_not_found(
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/libraries/missing/rescan",
                Some(TOKEN),
                "",
            )
            .await,
        )
        .await;

        // Add games in both libraries, only rescan `local`.
        let added_local = mkdir(fixture.temp.path(), "repo/added-local");
        fs::write(added_local.join("game.exe"), [0u8; 64]).unwrap();
        fs::write(mkdir(&second, "NotScannedYet").join("game.exe"), []).unwrap();
        let res = admin_request(
            router.clone(),
            "POST",
            "/api/v1/admin/libraries/local/rescan",
            Some(TOKEN),
            "",
        )
        .await;
        let body = json_body(res, StatusCode::ACCEPTED).await;
        assert_eq!(body["library_id"], "local");
        wait_for_library_scan(&state, "local").await;
        {
            let catalog = state.read_catalog();
            let local = catalog.get_library("local").unwrap();
            assert_eq!(local.game_count, 2);
            assert_eq!(local.total_size_bytes, 64);
            assert_eq!(catalog.get_library("extra").unwrap().game_count, 1);
        }

        let single_state = fixture.state(true, true);
        let single_res = admin_request(
            crate::build_app(single_state.clone()),
            "POST",
            "/api/v1/admin/libraries/default/rescan",
            Some(TOKEN),
            "",
        )
        .await;
        let single_body = json_body(single_res, StatusCode::ACCEPTED).await;
        assert_eq!(single_body["library_id"], "default");
        wait_for_library_scan(&single_state, "default").await;
        let catalog = single_state.read_catalog();
        let library = catalog.get_library("default").unwrap();
        assert_eq!(library.game_count, 2);
        assert_eq!(library.total_size_bytes, 64);
    }

    async fn wait_for_library_scan(state: &AppState, id: &str) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while state.is_library_scanning(id) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("library scan completed");
    }

    #[tokio::test]
    async fn rescan_returns_before_scan_and_rejects_duplicates_across_slug_and_id() {
        let fixture = AdminFixture::new();
        let state = fixture.state(true, false);
        let library_lock = state.library_write_lock("local");
        let (locked, ready) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let blocker = std::thread::spawn(move || {
            let _guard = library_lock.lock().unwrap();
            locked.send(()).unwrap();
            let _ = released.recv();
        });
        ready.await.unwrap();
        let router = crate::build_app(state.clone());
        let request = |url| admin_request(router.clone(), "POST", url, Some(TOKEN), "");
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            request("/api/v1/admin/libraries/games/rescan"),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(
            request("/api/v1/admin/libraries/local/rescan")
                .await
                .status(),
            StatusCode::CONFLICT,
        );
        for url in ["/api/v1/libraries/games", "/api/v1/admin/libraries/games"] {
            let detail = json_body(
                get_with_auth(router.clone(), url, TOKEN).await,
                StatusCode::OK,
            )
            .await;
            assert_eq!(detail["library"]["id"], "local");
            assert_eq!(detail["library"]["scanning"], true);
        }
        assert!(state.scrape_jobs.list_jobs().is_empty());
        release.send(()).unwrap();
        blocker.join().unwrap();
        wait_for_library_scan(&state, "local").await;
        let response = get_with_auth(router, "/api/v1/libraries/local", TOKEN).await;
        assert_eq!(
            json_body(response, StatusCode::OK).await["library"]["scanning"],
            false
        );
    }

    #[tokio::test]
    async fn library_slugs_are_unique_validated_and_resolve_on_edit_and_read() {
        let fixture = AdminFixture::new();
        let state = fixture.state(true, false);
        let router = crate::build_app(state.clone());
        let send =
            |method, path, body| admin_request(router.clone(), method, path, Some(TOKEN), body);
        for (id, expected) in [
            ("another", "games-2"),
            ("third", "games-3"),
            ("symbols", "symbols"),
            ("preview", "scan-preview-2"),
        ] {
            let name = match id {
                "symbols" => "!!!",
                "preview" => "Scan Preview",
                _ => "Games",
            };
            let response = send(
                "POST",
                ADMIN_LIBRARIES,
                json!({"id":id,"name":name,"paths":["repo"]}).to_string(),
            )
            .await;
            let body = json_body(response, StatusCode::CREATED).await;
            assert_eq!(
                body["libraries"].as_array().unwrap().last().unwrap()["slug"],
                expected
            );
            wait_for_library_scan(&state, id).await;
        }
        for slug in ["games", "local", "scan-preview", "../unsafe", ""] {
            let body = json!({"name":"Games","paths":["repo"],"slug":slug}).to_string();
            let response = send("PUT", "/api/v1/admin/libraries/games-2", body).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        let body = json!({"name":"Games","paths":["repo"],"slug":"indie-games"}).to_string();
        let response = send("PUT", "/api/v1/admin/libraries/games-2", body).await;
        assert_eq!(response.status(), StatusCode::OK);
        for key in ["another", "indie-games"] {
            let response =
                get_with_auth(router.clone(), &format!("/api/v1/libraries/{key}"), TOKEN).await;
            let detail = json_body(response, StatusCode::OK).await;
            assert_eq!(detail["library"]["id"], "another");
            assert_eq!(detail["library"]["slug"], "indie-games");
        }
        let by_id = get_with_auth(router.clone(), "/api/v1/games?library=another", TOKEN).await;
        let by_slug =
            get_with_auth(router.clone(), "/api/v1/games?library=indie-games", TOKEN).await;
        assert_eq!(
            json_body(by_id, StatusCode::OK).await,
            json_body(by_slug, StatusCode::OK).await
        );
        let response = send(
            "DELETE",
            "/api/v1/admin/libraries/indie-games",
            String::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_not_found(get_with_auth(router, "/api/v1/libraries/another", TOKEN).await).await;
    }

    #[tokio::test]
    async fn create_library_generates_internal_id_when_omitted_or_blank() {
        let fixture = AdminFixture::new();
        let dir_a = mkdir(fixture.temp.path(), "auto-a");
        fs::write(mkdir(&dir_a, "GameA").join("game.exe"), []).unwrap();
        let dir_b = mkdir(fixture.temp.path(), "auto-b");
        fs::write(mkdir(&dir_b, "GameB").join("game.exe"), []).unwrap();
        let router = fixture.router(true, false);

        // Omit `id` completely.
        let body_a = json_body(
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/libraries",
                Some(TOKEN),
                json!({ "name": "独立游戏", "paths": ["auto-a"] }).to_string(),
            )
            .await,
            StatusCode::CREATED,
        )
        .await;
        let libs_a = body_a["libraries"].as_array().unwrap();
        let created_a = libs_a
            .iter()
            .find(|lib| lib["name"] == "独立游戏")
            .expect("created library should exist");
        let id_a = created_a["id"].as_str().unwrap().to_owned();
        assert!(id_a.starts_with("lib_"));
        assert_eq!(id_a.len(), 16);

        // Blank `id` also auto-generates a distinct ID.
        let body_b = json_body(
            admin_request(
                router.clone(),
                "POST",
                "/api/v1/admin/libraries",
                Some(TOKEN),
                json!({ "id": "   ", "name": "复古怀旧", "paths": ["auto-b"] }).to_string(),
            )
            .await,
            StatusCode::CREATED,
        )
        .await;
        let libs_b = body_b["libraries"].as_array().unwrap();
        let created_b = libs_b
            .iter()
            .find(|lib| lib["name"] == "复古怀旧")
            .expect("second created library should exist");
        let id_b = created_b["id"].as_str().unwrap().to_owned();
        assert!(id_b.starts_with("lib_"));
        assert_eq!(id_b.len(), 16);
        assert_ne!(id_a, id_b);

        for target_id in [&id_a, &id_b] {
            let mut finished = false;
            for _ in 0..100 {
                let res = get_with_auth(router.clone(), "/api/v1/libraries", TOKEN).await;
                let libs = json_body(res, StatusCode::OK).await;
                if let Some(lib) = libs["libraries"]
                    .as_array()
                    .and_then(|arr| arr.iter().find(|item| item["id"] == target_id.as_str()))
                {
                    if lib["scanning"] == false {
                        assert_eq!(lib["game_count"], 1);
                        finished = true;
                        break;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert!(finished, "background scan did not finish for {target_id}");
        }
    }
}
