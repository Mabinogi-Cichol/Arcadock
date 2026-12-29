mod admin_covers;
mod admin_fs;
mod admin_games;
mod admin_libraries;
mod admin_plugins;
mod admin_scan;
mod admin_settings;
mod admin_users;
mod auth;
mod catalog;
mod error;
mod middleware;

pub(crate) use self::error::{ApiError, ASSET_NOT_FOUND, DIRECTORY_NOT_FOUND};
use self::{
    admin_covers::*, admin_fs::*, admin_games::*, admin_libraries::*, admin_plugins::*,
    admin_scan::*, admin_settings::*, admin_users::*, auth::*, catalog::*, middleware::*,
};

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as SyncMutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Instant, SystemTime};

use axum::extract::DefaultBodyLimit;
use axum::http::header;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::auth::AuthStore;
use crate::catalog::{self as game_catalog, Catalog};
use crate::config::{AppConfig, LibraryConfig, ScrapeMode, ScraperConfig};
use crate::db::{Db, DbError, LibraryScanStats, StoredLibrary};
use crate::plugin::{
    jobs::{JobStartError, ScrapeJobManager},
    settings::PluginSettings,
    ScraperManager,
};

use crate::util::{format_utc, LibraryWriteLocks};

#[derive(Clone, Debug, Default)]
struct LibraryScanState {
    active_count: usize,
    progress: game_catalog::ScanProgress,
    cancelled: Arc<AtomicBool>,
    cancelling: bool,
    publishing: bool,
}

struct ScanRun<'a> {
    state: &'a AppState,
    id: &'a str,
    cancelled: Arc<AtomicBool>,
}

impl Drop for ScanRun<'_> {
    fn drop(&mut self) {
        self.state.finish_scan(self.id);
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub catalog: Arc<RwLock<Catalog>>,
    pub auth: Arc<AuthStore>,
    pub scraper: Arc<ScraperManager>,
    pub scrape_jobs: Arc<ScrapeJobManager>,
    rescan_lock: Arc<Mutex<()>>,
    db: Db,
    library_write_locks: LibraryWriteLocks,
    scanning_libraries: Arc<RwLock<BTreeMap<String, LibraryScanState>>>,
    path_health: Arc<LibraryPathHealth>,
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
            path_health: Arc::default(),
            admin_digest,
        })
    }

    #[doc(hidden)]
    pub fn library_write_lock(&self, id: &str) -> Arc<SyncMutex<()>> {
        self.library_write_locks.for_library(id)
    }

    #[doc(hidden)]
    pub fn is_library_scanning(&self, id: &str) -> bool {
        self.scanning_libraries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
    }

    fn update_scan_progress(&self, id: &str, mut progress: game_catalog::ScanProgress) {
        let mut scans = self
            .scanning_libraries
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(state) = scans.get_mut(id) {
            progress.cancelling = state.cancelling;
            state.progress = progress;
        }
    }

    fn library_scan_progress(&self, id: &str) -> Option<game_catalog::ScanProgress> {
        self.scanning_libraries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .map(|state| state.progress.clone())
    }

    fn library_id(&self, key: &str) -> Result<String, ApiError> {
        self.read_catalog()
            .get_library(key)
            .map(|library| library.id.clone())
            .ok_or(LIBRARY_NOT_FOUND)
    }

    #[doc(hidden)]
    pub fn resolve_scraper_config(
        &self,
        mut config: ScraperConfig,
    ) -> Result<ScraperConfig, DbError> {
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
                ..LibraryScanState::default()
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
        } else {
            let active_count = state.active_count;
            *state = LibraryScanState {
                active_count,
                ..LibraryScanState::default()
            };
        }
    }

    fn scan_run<'a>(&'a self, id: &'a str) -> ScanRun<'a> {
        let scans = self
            .scanning_libraries
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        ScanRun {
            state: self,
            id,
            cancelled: scans[id].cancelled.clone(),
        }
    }

    fn cancel_library_scan(&self, id: &str) -> (bool, bool) {
        let mut scans = self
            .scanning_libraries
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(scan) = scans.get_mut(id) else {
            return (false, false);
        };
        if !scan.publishing {
            scan.cancelled.store(true, Ordering::Relaxed);
            scan.cancelling = true;
            scan.progress.cancelling = true;
        }
        (true, scan.cancelling)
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
                    let run = scan_state.scan_run(&scan_id);
                    scan_state.scan_and_scrape(&run, mode, |progress| {
                        scan_state.update_scan_progress(&scan_id, progress)
                    })
                })
                .await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::error!(library_id = %id, %error, "library scan failed")
                    }
                    Err(error) => {
                        tracing::error!(library_id = %id, %error, "library scan task failed")
                    }
                }
            }
        });
    }

    // The caller holds the library write lock.
    fn scan_and_scrape(
        &self,
        run: &ScanRun,
        mode: Option<LibraryScanMode>,
        on_progress: impl FnMut(game_catalog::ScanProgress),
    ) -> Result<(), DbError> {
        let id = run.id;
        let Some(library) = self.db.get_library(id)? else {
            return Ok(());
        };
        if mode.is_none() && library.scan.last_scanned_at.is_some() {
            return Ok(());
        }
        let mode = mode.unwrap_or_default();
        if !self.scan_library_with_options(&library, run, mode, on_progress)? {
            return Ok(());
        }
        let scraper = self.resolve_scraper_config(library.config.scraper)?;
        let (mode, missing_only) = match mode {
            LibraryScanMode::Incremental => (ScrapeMode::FillMissing, true),
            LibraryScanMode::FillMissing => (ScrapeMode::FillMissing, false),
            LibraryScanMode::ReplaceAll => (ScrapeMode::ReplaceAll, false),
        };
        if run.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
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
    #[doc(hidden)]
    pub fn scan_library(&self, library: &LibraryConfig) -> Result<(), DbError> {
        let started = Instant::now();
        let scan = game_catalog::scan_single_library_with_progress(
            library,
            &self.config.data_dir,
            |progress| self.update_scan_progress(&library.id, progress),
        );
        self.publish_scan(library, started, scan, None).map(|_| ())
    }

    fn scan_library_with_options(
        &self,
        library: &StoredLibrary,
        run: &ScanRun,
        mode: LibraryScanMode,
        on_progress: impl FnMut(game_catalog::ScanProgress),
    ) -> Result<bool, DbError> {
        let started = Instant::now();
        let previous =
            if mode != LibraryScanMode::ReplaceAll && library.scan.last_scanned_at.is_some() {
                self.read_catalog()
                    .games
                    .iter()
                    .filter(|game| game.library_id == run.id)
                    .filter_map(|game| {
                        Some((
                            game.id.clone(),
                            game_catalog::ReusableMeasurement::from_game(game)?,
                        ))
                    })
                    .collect()
            } else {
                HashMap::new()
            };
        let library = &library.config;
        let Some(scan) = game_catalog::scan_single_library_with_options(
            library,
            &self.config.data_dir,
            &run.cancelled,
            &previous,
            on_progress,
        ) else {
            return Ok(false);
        };
        self.publish_scan(library, started, scan, Some(run))
    }

    fn publish_scan(
        &self,
        library: &LibraryConfig,
        started: Instant,
        (snapshot, games, errors): (
            game_catalog::LibrarySnapshot,
            Vec<game_catalog::GameRecord>,
            Vec<game_catalog::ScanError>,
        ),
        run: Option<&ScanRun>,
    ) -> Result<bool, DbError> {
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
        if let Some(run) = run {
            // This is the commit boundary shared with the cancel endpoint.
            let mut scans = self
                .scanning_libraries
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let active = scans.get_mut(run.id).expect("active library scan");
            if run.cancelled.load(Ordering::Relaxed) {
                return Ok(false);
            }
            active.publishing = true;
        }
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
        Ok(true)
    }

    #[doc(hidden)]
    pub fn read_catalog(&self) -> RwLockReadGuard<'_, Catalog> {
        self.catalog.read().unwrap_or_else(PoisonError::into_inner)
    }
}

const SCAN_PREVIEW_SLUG: &str = "scan-preview";

const LIBRARY_HEALTH_SLUG: &str = "health";

pub(crate) fn reserved_library_slug(slug: &str) -> bool {
    matches!(slug, SCAN_PREVIEW_SLUG | LIBRARY_HEALTH_SLUG)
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
        .route(
            "/api/v1/games/{id}/screenshots/{screenshot_id}",
            get(get_screenshot),
        )
        .route_layer(from_fn_with_state(state.clone(), require_auth));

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
            &format!("/api/v1/admin/libraries/{LIBRARY_HEALTH_SLUG}"),
            get(admin_library_health),
        )
        .route(
            "/api/v1/admin/libraries/{id}",
            get(admin_get_library)
                .put(update_library)
                .delete(delete_library),
        )
        .route("/api/v1/admin/libraries/{id}/rescan", post(rescan_library))
        .route(
            "/api/v1/admin/libraries/{id}/scan/cancel",
            post(cancel_library_scan),
        )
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
            "/api/v1/admin/games/{id}/screenshots",
            post(post_screenshot).layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES)),
        )
        .route(
            "/api/v1/admin/games/{id}/screenshots/{screenshot_id}",
            delete(delete_screenshot),
        )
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
        .route("/api/v1/admin/plugins/{id}/thumb", get(plugin_thumb))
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
        .route_layer(from_fn(require_admin))
        .route_layer(from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .merge(public_routes)
        .merge(authed_routes)
        .merge(admin_routes)
        .route_layer(from_fn(csrf_protect))
        .with_state(state)
}

fn json_response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        Json(value),
    )
        .into_response()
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
