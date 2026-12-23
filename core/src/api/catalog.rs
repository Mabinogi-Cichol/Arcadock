use super::{
    admin_libraries::LIBRARY_NOT_FOUND, error::GAME_NOT_FOUND, json_response,
    middleware::Principal, ApiError, AppState, ASSET_NOT_FOUND,
};

use std::collections::BTreeMap;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::catalog::{AssetSlot, GameRecord, LibrarySnapshot};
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
        "game_count": lib.game_count,
        "path_count": lib.path_count,
        "error_count": if principal.is_admin() { lib.error_count } else { 0 },
        "total_size_bytes": lib.total_size_bytes,
        "cover_url": library_cover_url(lib),
        "preview_covers": library_preview_urls(lib),
        "scanning": state.is_library_scanning(&lib.id),
    });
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

pub(super) fn asset_urls(game: &GameRecord) -> BTreeMap<&'static str, String> {
    game.assets
        .keys()
        .map(|slot| {
            let name = slot.as_str();
            (name, game_asset_url(&game.id, *slot))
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
