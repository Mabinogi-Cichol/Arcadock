use super::{
    admin_libraries::{library_save_error, LIBRARY_NOT_FOUND},
    catalog::game_details,
    error::GAME_NOT_FOUND,
    json_response, ApiError, AppState,
};

use std::collections::BTreeMap;
use std::time::Instant;

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use crate::config::{validate_scraper_config, ScrapeMode, ScraperConfig};
use crate::plugin::{
    jobs::JobStartError, run_local, runtime::FetchRequest, UpdateNetworkSettingsRequest,
};

pub(super) const PLUGIN_NOT_FOUND: ApiError = ApiError::NotFound("plugin not found");
const JOB_NOT_FOUND: ApiError = ApiError::NotFound("scrape job not found");

fn scrape_payload<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    payload
        .map(|Json(value)| value)
        .map_err(|_| ApiError::BadRequest("invalid scraper request"))
}

pub(super) async fn admin_plugins(State(state): State<AppState>) -> Response {
    state.scraper.initialize().await;
    json_response(state.scraper.plugin_report(true))
}

#[derive(Deserialize)]
pub(super) struct PluginThumbQuery {
    url: String,
    referer: Option<String>,
}

pub(super) async fn plugin_thumb(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PluginThumbQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    state.scraper.initialize().await;
    let http = state
        .scraper
        .plugin_http_client(&id)
        .map_err(|_| ApiError::ScrapeFailed)?
        .ok_or(PLUGIN_NOT_FOUND)?;
    let Query(PluginThumbQuery { url, referer }) =
        query.map_err(|_| ApiError::BadRequest("invalid thumbnail query"))?;
    let check_url = |value: &str, message| {
        let parsed = Url::parse(value).map_err(|_| ApiError::BadRequest(message))?;
        http.check_url(&parsed)
            .map_err(|_| ApiError::BadRequest(message))
    };
    check_url(&url, "invalid thumbnail URL")?;
    let result = if let Some(referer) = referer {
        check_url(&referer, "invalid thumbnail referer")?;
        HeaderValue::from_str(&referer)
            .map_err(|_| ApiError::BadRequest("invalid thumbnail referer"))?;
        http.download_image_with_headers(&url, BTreeMap::from([("referer".into(), referer)]))
            .await
    } else {
        http.download_image(&url).await
    };
    let (bytes, extension) = result.map_err(|_| ApiError::ScrapeFailed)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                mime_guess::from_ext(extension).first_raw().unwrap(),
            ),
            (header::CACHE_CONTROL, "private, max-age=300"),
        ],
        bytes,
    )
        .into_response())
}

pub(super) async fn update_plugin_network(
    State(state): State<AppState>,
    payload: Result<Json<UpdateNetworkSettingsRequest>, JsonRejection>,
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
pub(super) struct UpdatePluginRequest {
    enabled: Option<bool>,
    #[serde(default)]
    values: BTreeMap<String, Value>,
}

pub(super) async fn update_plugin(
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

pub(super) async fn test_plugin(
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

pub(super) async fn reload_plugins(State(state): State<AppState>) -> Result<Response, ApiError> {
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

pub(super) async fn library_scraper_config(
    state: &AppState,
    id: String,
) -> Result<ScraperConfig, ApiError> {
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let library = state.db.get_library(&id)?.ok_or(LIBRARY_NOT_FOUND)?;
        Ok(state.resolve_scraper_config(library.config.scraper)?)
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

pub(super) async fn game_scraper_config(
    state: &AppState,
    id: &str,
) -> Result<ScraperConfig, ApiError> {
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
pub(super) struct ScrapeSearchRequest {
    plugin_id: Option<String>,
    query: Option<String>,
}

pub(super) async fn search_scraper_game(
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
pub(super) struct ScrapeApplyRequest {
    plugin_id: String,
    external_id: String,
    mode: Option<ScrapeMode>,
    want_artwork: Option<bool>,
}

pub(super) async fn apply_scraper_game(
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
    let fetch = FetchRequest::scrape(request.external_id, request.want_artwork.unwrap_or(true));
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
        "updated_screenshots": result.updated_screenshots,
        "warnings": result.warnings,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ScrapeAutoRequest {
    plugin_id: Option<String>,
    mode: Option<ScrapeMode>,
}

pub(super) async fn auto_scraper_game(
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
            json!({ "status": "failed", "warnings": ["scrape failed"], "updated_screenshots": 0 }),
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
    body["updated_screenshots"] = json!(result
        .applied
        .iter()
        .map(|(_, _, applied)| applied.updated_screenshots)
        .sum::<usize>());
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
pub(super) struct StartScrapeRequest {
    mode: Option<ScrapeMode>,
    plugin_ids: Option<Vec<String>>,
}

pub(super) async fn start_scrape_job(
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

pub(super) async fn list_scrape_jobs(State(state): State<AppState>) -> Response {
    json_response(json!({ "jobs": state.scrape_jobs.list_jobs() }))
}

pub(super) async fn get_scrape_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let job = state.scrape_jobs.get_job(&id).ok_or(JOB_NOT_FOUND)?;
    Ok(json_response(
        json!({ "job": job.with_item_titles(&state.read_catalog()) }),
    ))
}

pub(super) async fn cancel_scrape_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::BadRequest("invalid scraper resource ID"))?;
    let job = state.scrape_jobs.cancel_job(&id).ok_or(JOB_NOT_FOUND)?;
    Ok(json_response(
        json!({ "job": job.with_item_titles(&state.read_catalog()) }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{api_router, middleware::SESSION_COOKIE_NAME};
    use crate::auth::{CreateUserInput, LibraryAccess, UserRole};
    use crate::catalog::empty_from_config;
    use crate::config::{load_from_cli, CliArgs};
    use crate::db::Db;
    use crate::plugin::http::{HttpResponse, MAX_IMAGE_BYTES};
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use std::sync::Arc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn thumbnail_route_requires_admin_and_validates_both_urls() {
        const URL: &str = "https://cdn.akamai.steamstatic.com/image";
        const REFERER: &str = "https://store.steampowered.com/app/42";
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let config = load_from_cli(CliArgs {
            repo_dir: Some(data.into()),
            data_dir: Some(data.into()),
            ..Default::default()
        })
        .unwrap();
        let db = Db::open(&data.join("arcadock.db")).unwrap();
        let state = AppState::new(Arc::new(config), empty_from_config(&[], data), db).unwrap();
        let admin = state
            .auth
            .setup_first_admin("admin", None, "fixture-password", "test")
            .await
            .unwrap();
        state
            .auth
            .create_user(CreateUserInput {
                username: "viewer".into(),
                display_name: None,
                password: "fixture-password".into(),
                role: UserRole::User,
                disabled: false,
                library_access: LibraryAccess::all(),
            })
            .await
            .unwrap();
        let viewer = state
            .auth
            .login("viewer", "fixture-password", false, "test", None)
            .await
            .unwrap();
        *state.scraper.mock.lock().unwrap() = Some(|method, url, options| {
            assert_eq!(method, "GET");
            let body = match url.strip_prefix(URL).unwrap() {
                "" => {
                    assert_eq!(
                        options.headers,
                        BTreeMap::from([("referer".into(), REFERER.into())])
                    );
                    PNG.to_vec()
                }
                "/no-referer" => {
                    assert!(options.headers.is_empty());
                    PNG.to_vec()
                }
                "/corrupt" => b"<html>".to_vec(),
                "/oversize" => {
                    let mut body = vec![0; MAX_IMAGE_BYTES + 1];
                    body[..PNG.len()].copy_from_slice(PNG);
                    body
                }
                _ => panic!("unexpected upstream URL"),
            };
            Ok(HttpResponse {
                status: 200,
                headers: Default::default(),
                body,
            })
        });
        let router = api_router(state);
        let request = |id: &str, url: &str, referer: Option<&str>, token: Option<&str>| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("url", url);
            if let Some(referer) = referer {
                query.append_pair("referer", referer);
            }
            let mut request = Request::builder().uri(format!(
                "/api/v1/admin/plugins/{id}/thumb?{}",
                query.finish(),
            ));
            if let Some(token) = token {
                request = request.header(header::COOKIE, format!("{SESSION_COOKIE_NAME}={token}"));
            }
            router.clone().oneshot(request.body(Body::empty()).unwrap())
        };
        let admin = Some(admin.raw_token.as_str());
        for (token, status) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(viewer.raw_token.as_str()), StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                request("steam", URL, Some(REFERER), token)
                    .await
                    .unwrap()
                    .status(),
                status
            );
        }
        assert_eq!(
            request("missing", URL, None, admin).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        for (url, referer) in [
            ("https://example.org/image", Some(REFERER)),
            ("ftp://cdn.akamai.steamstatic.com/image", None),
            (URL, Some("https://example.org/page")),
            (URL, Some("ftp://store.steampowered.com/")),
        ] {
            assert_eq!(
                request("steam", url, referer, admin)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
        }
        for suffix in ["/corrupt", "/oversize"] {
            let url = format!("{URL}{suffix}");
            let response = request("steam", &url, None, admin).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        }
        for (url, referer) in [(URL, Some(REFERER)), (&format!("{URL}/no-referer"), None)] {
            let response = request("steam", url, referer, admin).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, max-age=300"
            );
            assert_eq!(
                to_bytes(response.into_body(), PNG.len()).await.unwrap(),
                PNG
            );
        }
    }
}
