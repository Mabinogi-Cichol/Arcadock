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
                let run = state.scan_run(id);
                state.scan_and_scrape(&run, Some(LibraryScanMode::Incremental), |progress| {
                    state.update_scan_progress(id, progress)
                })?;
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

pub(super) async fn cancel_library_scan(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(key) = path.map_err(|_| LIBRARY_NOT_FOUND)?;
    let id = state.library_id(&key)?;
    let (scanning, cancelling) = state.cancel_library_scan(&id);
    Ok(json_response(json!({
        "library_id": id,
        "scanning": scanning,
        "cancelling": cancelling,
    })))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ScanPhase;
    use crate::{build_app, load_from_cli, load_index, CliArgs};
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use std::fs;
    use std::sync::{atomic::Ordering, Arc};
    use tower::ServiceExt;

    #[tokio::test]
    async fn cancelling_a_running_scan_preserves_index_and_does_not_start_scraping() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        let original = repo.join("Original");
        fs::create_dir_all(&original).unwrap();
        fs::write(original.join("game.exe"), b"original").unwrap();
        let config = load_from_cli(CliArgs {
            repo_dir: Some(repo.clone()),
            data_dir: Some(fixture.path().join("data")),
            admin_token: Some("fixture-token".into()),
            ..Default::default()
        })
        .unwrap();
        let (db, catalog, _) = load_index(&config).unwrap();
        let state = AppState::new(Arc::new(config), catalog, db.clone()).unwrap();
        let id = "default";
        let mut library = db.get_library(id).unwrap().unwrap().config;
        library.scraper.enabled = true;
        db.update_library_config(&library, false, "2026-12-30T00:00:00Z")
            .unwrap();
        *state.scraper.mock.lock().unwrap() =
            Some(|_, _, _| panic!("cancelled scan contacted a provider"));
        state.scan_library(&library).unwrap();
        let before_etag = state.read_catalog().etag.clone();
        let before_scan = db.get_library(id).unwrap().unwrap().scan;
        let before_rows = db.list_games(Some(id)).unwrap();
        let added = repo.join("Added");
        fs::create_dir_all(&added).unwrap();
        fs::write(added.join("game.exe"), b"added").unwrap();

        assert!(state.try_begin_scan(id));
        let (ready, reached_measurement) = tokio::sync::oneshot::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let worker = state.clone();
        let scan = tokio::task::spawn_blocking(move || {
            let lock = worker.library_write_lock(id);
            let _guard = lock.lock().unwrap();
            let run = worker.scan_run(id);
            let mut ready = Some(ready);
            worker
                .scan_and_scrape(&run, Some(LibraryScanMode::ReplaceAll), |progress| {
                    let started = progress.phase == ScanPhase::Scanning && progress.processed > 0;
                    worker.update_scan_progress(id, progress);
                    if started {
                        if let Some(ready) = ready.take() {
                            ready.send(()).unwrap();
                            wait.recv().unwrap();
                        }
                    }
                })
                .unwrap();
            assert!(run.cancelled.load(Ordering::Relaxed));
            run.cancelled.clone()
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), reached_measurement)
            .await
            .unwrap()
            .unwrap();
        let app = build_app(state.clone());
        let cancel = || {
            app.clone().oneshot(
                Request::post("/api/v1/admin/libraries/default/scan/cancel")
                    .header("authorization", "Bearer fixture-token")
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        for _ in 0..2 {
            let response = cancel().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "library_id": id, "scanning": true, "cancelling": true,
                })
            );
        }
        assert!(state.library_scan_progress(id).unwrap().cancelling);
        resume.send(()).unwrap();
        let cancelled = scan.await.unwrap();
        let after_scan = db.get_library(id).unwrap().unwrap().scan;
        assert_eq!(after_scan.last_scanned_at, before_scan.last_scanned_at);
        assert_eq!(after_scan.game_count, before_scan.game_count);
        let after_rows = db.list_games(Some(id)).unwrap();
        assert_eq!(after_rows.len(), before_rows.len());
        assert_eq!(after_rows[0].id, before_rows[0].id);
        assert_eq!(state.read_catalog().etag, before_etag);
        assert!(state.scrape_jobs.list_jobs().is_empty());
        let response = cancel().await.unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "library_id": id, "scanning": false, "cancelling": false,
            })
        );
        assert!(state.try_begin_scan(id));
        let run = state.scan_run(id);
        assert!(!Arc::ptr_eq(&cancelled, &run.cancelled));
        assert!(!run.cancelled.load(Ordering::Relaxed));
    }

    #[test]
    fn replace_all_remeasures_a_directory_even_if_its_top_level_mtime_matches() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        let root = repo.join("Game");
        let payload = root.join("payload");
        fs::create_dir_all(&payload).unwrap();
        fs::write(root.join("game.exe"), b"").unwrap();
        let asset = payload.join("asset");
        fs::write(&asset, b"old").unwrap();
        let config = load_from_cli(CliArgs {
            repo_dir: Some(repo),
            data_dir: Some(fixture.path().join("data")),
            ..Default::default()
        })
        .unwrap();
        let (db, catalog, _) = load_index(&config).unwrap();
        let state = AppState::new(Arc::new(config), catalog, db.clone()).unwrap();
        let library = db.get_library("default").unwrap().unwrap().config;
        let id = &library.id;
        let lock = state.library_write_lock(id);
        let _guard = lock.lock().unwrap();

        state.scan_library(&library).unwrap();
        let mtime = state.read_catalog().games[0].root_mtime.unwrap();
        fs::write(asset, b"replacement").unwrap();
        assert_eq!(fs::metadata(root).unwrap().modified().unwrap(), mtime);
        for (mode, size) in [
            (LibraryScanMode::Incremental, 3),
            (LibraryScanMode::FillMissing, 3),
            (LibraryScanMode::ReplaceAll, 11),
        ] {
            assert!(state.try_begin_scan(id));
            let run = state.scan_run(id);
            state.scan_and_scrape(&run, Some(mode), |_| {}).unwrap();
            assert_eq!(state.read_catalog().games[0].size_bytes, size);
            assert_eq!(db.list_games(Some(id)).unwrap()[0].size_bytes, size);
        }
    }
}
