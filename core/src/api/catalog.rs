use super::{
    admin_libraries::LIBRARY_NOT_FOUND, error::GAME_NOT_FOUND, json_response,
    middleware::Principal, ApiError, AppState, ASSET_NOT_FOUND,
};

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path as FsPath;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::catalog::{archive_name, AssetSlot, GameRecord, LibrarySnapshot, SourceKind};
use crate::distribution::{self, ZipLimits};

use crate::util::hex_encode;

pub(super) fn scoped_etag(base_etag: &str, fingerprint: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(base_etag.as_bytes());
    hasher.update(b"\0");
    hasher.update(fingerprint.as_bytes());
    let digest = hasher.finalize();
    format!("\"{}\"", hex_encode(&digest[..16]))
}

pub(super) async fn list_libraries(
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
        "content_type": lib.content_type,
        "game_count": lib.game_count,
        "path_count": lib.path_count,
        "error_count": if principal.is_admin() { lib.error_count } else { 0 },
        "total_size_bytes": lib.total_size_bytes,
        "cover_url": library_cover_url(lib),
        "preview_covers": library_preview_urls(lib),
        "scanning": state.is_library_scanning(&lib.id),
    });
    if let Some(platform) = &lib.platform {
        obj["platform"] = json!(platform);
    }
    if let Some(progress) = state.library_scan_progress(&lib.id) {
        obj["scan_progress"] = json!(progress);
    }
    obj
}

pub(super) async fn get_library(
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
pub(super) struct GamesQuery {
    library: Option<String>,
    q: Option<String>,
    category: Option<String>,
    platform: Option<String>,
}

pub(super) async fn list_games(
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
    let platform = query
        .platform
        .as_deref()
        .map(str::trim)
        .filter(|platform| !platform.is_empty())
        .map(str::to_ascii_lowercase);
    let platform = match platform.as_deref() {
        Some("none") => Some("unassigned"),
        platform => platform,
    };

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
        let computed_etag = if let Some(platform) = platform {
            scoped_etag(&computed_etag, &format!("platform={platform}"))
        } else {
            computed_etag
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
                .filter(|game| match platform {
                    None => true,
                    Some("unassigned") => game.platform.is_none(),
                    Some(platform) => game.platform.as_deref() == Some(platform),
                })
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
                    let mut item = json!({
                        "id": game.id,
                        "library_id": game.library_id,
                        "folder_name": game.folder_name,
                        "source_kind": game.source_kind,
                        "category_path": game.category_path,
                        "title": game.title,
                        "version": game.version,
                        "size_bytes": game.size_bytes,
                        "file_count": game.file_count,
                        "has_metadata": game.has_metadata,
                        "tags": game.tags,
                        "assets": asset_urls(game),
                    });
                    if let Some(format) = archive_format(game) {
                        item["archive_format"] = json!(format);
                    }
                    if let Some(platform) = &game.platform {
                        item["platform"] = json!(platform);
                    }
                    if let Some(format) = rom_format(game) {
                        item["rom_format"] = json!(format);
                    }
                    item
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

pub(super) fn asset_urls(game: &GameRecord) -> BTreeMap<&'static str, String> {
    game.assets
        .keys()
        .map(|slot| {
            let name = slot.as_str();
            (name, game_asset_url(&game.id, *slot))
        })
        .collect()
}

pub(super) fn screenshot_urls(game: &GameRecord) -> Vec<Value> {
    game.screenshots
        .iter()
        .map(|asset| {
            json!({
                "id": asset.id,
                "url": format!("/api/v1/games/{}/screenshots/{}", game.id, asset.id),
            })
        })
        .collect()
}

pub(super) async fn get_game(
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

pub(super) fn game_details(game: &GameRecord) -> Value {
    let rom_file = (game.source_kind == SourceKind::Rom)
        .then(|| single_rom_file(game))
        .flatten();
    let components: Vec<_> = game
        .components
        .iter()
        .filter(|component| {
            rom_file.is_none()
                && (game.source_kind != SourceKind::Archive
                    || component.kind.as_deref() != Some("archive"))
        })
        .collect();
    let mut detail = json!({
        "id": game.id,
        "library_id": game.library_id,
        "folder_name": game.folder_name,
        "source_kind": game.source_kind,
        "category_path": game.category_path,
        "components": components,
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
        "screenshots": screenshot_urls(game),
    });
    if let Some(platform) = &game.platform {
        detail["platform"] = json!(platform);
    }
    if let Some(platform) = &game.platform_override {
        detail["platform_override"] = json!(platform);
    }
    if let Some(format) = rom_format(game) {
        detail["rom_format"] = json!(format);
    }
    if let Some(name) = rom_file.and_then(FsPath::file_name) {
        detail["source_file_name"] = json!(name.to_string_lossy());
    }
    if game.source_kind == SourceKind::Archive {
        if let Some(format) = archive_format(game) {
            detail["archive_format"] = json!(format);
        }
        if let Some((_, name)) = single_archive_file(game) {
            detail["source_file_name"] = json!(name);
        }
    }
    detail
}

fn archive_format(game: &GameRecord) -> Option<&'static str> {
    if game.source_kind != SourceKind::Archive {
        return None;
    }
    let name = match game.components.first() {
        Some(component) => Cow::Borrowed(component.name.as_str()),
        None => game.root_path.file_name()?.to_string_lossy(),
    };
    archive_name(&name).map(|archive| archive.format())
}

fn single_archive_file(game: &GameRecord) -> Option<(&FsPath, Cow<'_, str>)> {
    match game.components.as_slice() {
        [] => Some((
            &game.root_path,
            game.root_path.file_name()?.to_string_lossy(),
        )),
        [component] if component.kind.as_deref() == Some("archive") => {
            Some((&component.root_path, Cow::Borrowed(&component.name)))
        }
        _ => None,
    }
}

fn single_rom_file(game: &GameRecord) -> Option<&FsPath> {
    match game.components.as_slice() {
        [] => Some(&game.root_path),
        [component] if component.kind.as_deref() == Some("rom") => Some(&component.root_path),
        _ => None,
    }
}

fn rom_format(game: &GameRecord) -> Option<String> {
    if game.source_kind != SourceKind::Rom {
        return None;
    }
    let file = single_rom_file(game).unwrap_or_else(|| FsPath::new(&game.components[0].name));
    let extension = file.extension()?.to_str()?;
    (!extension.is_empty()).then(|| extension.to_ascii_lowercase())
}

pub(super) async fn get_library_cover(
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
    serve_private_asset(path, request).await
}

pub(super) async fn get_asset(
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
    serve_private_asset(path, request).await
}

pub(super) async fn get_screenshot(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Path((id, screenshot_id)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let library_id = state
        .read_catalog()
        .get_game(&id)
        .filter(|game| principal.can_access_library(&game.library_id))
        .map(|game| game.library_id.clone())
        .ok_or(ASSET_NOT_FOUND)?;
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        // Keep the directory swap and catalog refresh invisible to screenshot readers.
        let lock = state.library_write_lock(&library_id);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = state
            .read_catalog()
            .get_game(&id)
            .filter(|game| game.library_id == library_id)
            .and_then(|game| {
                game.screenshots
                    .iter()
                    .find(|asset| asset.id == screenshot_id)
            })
            .map(|asset| asset.path.clone())
            .ok_or(ASSET_NOT_FOUND)?;
        let dir = crate::catalog::meta_io::screenshot_dir(&state.config.data_dir, &id, false)
            .map_err(|_| ASSET_NOT_FOUND)?;
        if path.parent() != Some(dir.as_path()) {
            return Err(ASSET_NOT_FOUND);
        }
        runtime.block_on(serve_private_asset(path, request))
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

async fn serve_private_asset(
    path: std::path::PathBuf,
    request: Request,
) -> Result<Response, ApiError> {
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
pub(super) struct DownloadQuery {
    component: Option<String>,
}

pub(super) async fn download_game(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<DownloadQuery>, QueryRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::BadRequest("invalid download query"))?;
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let component = query.component.as_deref();
    let named_component = component.filter(|name| !name.trim().is_empty());
    let component_not_found = ApiError::NotFound("component not found");
    let (source_kind, download_name, root) = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        if !principal.can_access_library(&game.library_id) {
            return Err(GAME_NOT_FOUND);
        }
        let (download_name, root) = if game.source_kind != SourceKind::Directory {
            let (single, requires_component) = if game.source_kind == SourceKind::Archive {
                (
                    single_archive_file(game),
                    "multi-volume archive download requires a component parameter",
                )
            } else {
                (
                    single_rom_file(game)
                        .and_then(|path| Some((path, path.file_name()?.to_string_lossy()))),
                    "multi-file ROM download requires a component parameter",
                )
            };
            if let Some((path, name)) = single {
                if component.is_some_and(|name| !name.is_empty()) {
                    return Err(component_not_found);
                }
                (name.into_owned(), path.to_path_buf())
            } else {
                let name = named_component.ok_or(ApiError::BadRequest(requires_component))?;
                let component = game
                    .components
                    .iter()
                    .find(|component| {
                        component.name == name
                            && (game.source_kind == SourceKind::Rom
                                || component.kind.as_deref() == Some("volume"))
                    })
                    .ok_or(component_not_found)?;
                (component.name.clone(), component.root_path.clone())
            }
        } else if let Some(name) = named_component {
            let component = game
                .components
                .iter()
                .find(|component| component.name == name)
                .ok_or(component_not_found)?;
            (
                format!("{}-{}", game.folder_name, component.name),
                component.root_path.clone(),
            )
        } else {
            (game.folder_name.clone(), game.root_path.clone())
        };
        (game.source_kind, download_name, root)
    };
    let response = match source_kind {
        SourceKind::Directory => {
            distribution::download(id, download_name, root, ZipLimits::STANDARD).await?
        }
        SourceKind::Archive | SourceKind::Rom => {
            distribution::download_file(id, root, download_name, source_kind, request).await?
        }
    };
    Ok(response)
}

pub(super) fn library_cover_url(library: &LibrarySnapshot) -> Option<String> {
    library.cover_path.as_ref().map(|_| {
        format!(
            "/api/v1/libraries/{}/cover?v={}",
            library.id,
            hex_encode(&library.cover_digest[..8])
        )
    })
}

pub(super) fn library_preview_urls(library: &LibrarySnapshot) -> Vec<String> {
    library
        .preview_covers
        .iter()
        .map(|(id, slot)| game_asset_url(id, *slot))
        .collect()
}

fn game_asset_url(id: &str, slot: AssetSlot) -> String {
    format!("/api/v1/games/{id}/assets/{}", slot.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use std::{
        fs,
        io::{Cursor, Read},
    };
    use zip::{CompressionMethod, ZipArchive};
    #[tokio::test]
    async fn screenshot_routes_enforce_storage_limits_index_and_library_access() {
        use crate::auth::{CreateUserInput, LibraryAccess, LibraryAccessMode, UserRole};
        use crate::{load_from_cli, load_index, CliArgs};
        use axum::body::Body;
        use std::sync::Arc;
        use tower::ServiceExt;

        const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        let root = repo.join("A Game");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("game.exe"), b"game").unwrap();
        let data = fixture.path().join("data");
        let config = load_from_cli(CliArgs {
            repo_dir: Some(repo),
            data_dir: Some(data.clone()),
            admin_token: Some("fixture-admin".into()),
            ..Default::default()
        })
        .unwrap();
        let (db, catalog, pending) = load_index(&config).unwrap();
        let state = AppState::new(Arc::new(config), catalog, db.clone()).unwrap();
        for id in pending {
            state
                .scan_library(&db.get_library(&id).unwrap().unwrap().config)
                .unwrap();
        }
        let id = state.read_catalog().games[0].id.clone();
        let public = format!("/api/v1/games/{id}");
        let admin = format!("/api/v1/admin/games/{id}/screenshots");
        let app = crate::build_app(state.clone());
        let request = |method: &str, uri: &str, body: Body| {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, "Bearer fixture-admin")
                .body(body)
                .unwrap();
            app.clone().oneshot(req)
        };
        let json_body = |response: Response| async move {
            assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<Value>(&body).unwrap()
        };
        let detail = json_body(request("GET", &public, Body::empty()).await.unwrap()).await;
        assert_eq!(detail["screenshots"], json!([]));
        let before = state.read_catalog().etag.clone();

        let invalid = request("POST", &admin, Body::from("invalid"))
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let oversize = request(
            "POST",
            &admin,
            Body::from(vec![0; super::super::MAX_IMAGE_BYTES + 1]),
        )
        .await
        .unwrap();
        assert_eq!(oversize.status(), StatusCode::PAYLOAD_TOO_LARGE);
        for _ in 0..16 {
            let response = request("POST", &admin, Body::from(PNG)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
        assert_ne!(state.read_catalog().etag, before);
        let response = request("POST", &admin, Body::from(PNG)).await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let response = request("DELETE", &format!("{admin}/02"), Body::empty())
            .await
            .unwrap();
        let gallery = json_body(response).await;
        assert_eq!(gallery["screenshots"][1]["id"], "03");
        let response = request("POST", &admin, Body::from(PNG)).await.unwrap();
        let gallery = json_body(response).await;
        assert_eq!(gallery["screenshots"][15]["id"], "17");
        assert_eq!(gallery["screenshots"][1]["id"], "03");
        assert_eq!(
            json_body(request("GET", &public, Body::empty()).await.unwrap()).await["screenshots"],
            gallery["screenshots"]
        );
        let list = json_body(
            request("GET", "/api/v1/games", Body::empty())
                .await
                .unwrap(),
        )
        .await;
        assert!(list["games"][0].is_object(), "{list}");
        assert!(list["games"][0].get("screenshots").is_none());

        let url = gallery["screenshots"][0]["url"].as_str().unwrap();
        let image = request("GET", url, Body::empty()).await.unwrap();
        assert_eq!(image.status(), StatusCode::OK);
        assert_eq!(
            image.headers()[header::CACHE_CONTROL],
            "private, max-age=300"
        );
        assert_eq!(image.headers()[header::VARY], "Cookie");
        assert_eq!(to_bytes(image.into_body(), 1024).await.unwrap(), PNG);

        let dir = data.join("meta").join(&id).join("assets/screenshots");
        assert!(!dir.join("02.png").exists());
        assert!(dir.join("17.png").is_file());
        fs::write(dir.join("18.png"), PNG).unwrap();
        for suffix in ["02", "18", "99", "..%2F01"] {
            let url = format!("{public}/screenshots/{suffix}");
            assert_eq!(
                request("GET", &url, Body::empty()).await.unwrap().status(),
                StatusCode::NOT_FOUND
            );
        }

        state
            .auth
            .setup_first_admin("admin", None, "strong-password", "test")
            .await
            .unwrap();
        state
            .auth
            .create_user(CreateUserInput {
                username: "reader".into(),
                display_name: None,
                password: "reader-password".into(),
                role: UserRole::User,
                disabled: false,
                library_access: LibraryAccess {
                    mode: LibraryAccessMode::Selected,
                    library_ids: vec!["other".into()],
                },
            })
            .await
            .unwrap();
        let session = state
            .auth
            .login("reader", "reader-password", false, "test", None)
            .await
            .unwrap();
        let denied = Request::builder()
            .uri(url)
            .header(
                header::COOKIE,
                format!("arcadock_session={}", session.raw_token),
            )
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(denied).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let anonymous = Request::builder().uri(url).body(Body::empty()).unwrap();
        assert_eq!(
            app.oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let (_, restored, pending) = load_index(&state.config).unwrap();
        assert!(pending.is_empty());
        assert_eq!(
            restored
                .get_game(&id)
                .unwrap()
                .screenshots
                .last()
                .unwrap()
                .id,
            "18"
        );
    }

    #[tokio::test]
    async fn d5_streams_zip64_sizes_counts_and_offsets_with_low_thresholds() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let contents = [b'x'; 70];
        fs::write(root.join("a.bin"), contents).unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        fs::write(root.join("z.txt"), b"small").unwrap();

        let response = distribution::download(
            "fixture".into(),
            "Zip64".into(),
            root.to_owned(),
            ZipLimits {
                size: 64,
                entries: 2,
            },
        )
        .await
        .unwrap();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
        assert_eq!(archive.len(), 3);
        for (index, (name, expected)) in [
            ("a.bin", &contents[..]),
            ("empty/", &[][..]),
            ("z.txt", &b"small"[..]),
        ]
        .into_iter()
        .enumerate()
        {
            let mut entry = archive.by_index(index).unwrap();
            assert_eq!(entry.name(), name);
            assert_eq!(entry.compression(), CompressionMethod::Stored);
            let mut actual = Vec::new();
            entry.read_to_end(&mut actual).unwrap();
            assert_eq!(actual, expected);
        }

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
}
