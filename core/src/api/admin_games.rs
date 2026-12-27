use super::{
    catalog::{asset_urls, game_details, screenshot_urls},
    error::GAME_NOT_FOUND,
    json_response, run_admin, ApiError, AppState, ASSET_NOT_FOUND, DIRECTORY_NOT_FOUND,
};
use crate::catalog::meta_io::{
    asset_path, atomic_write, check_directory, game_assets_dir, game_data_dir, game_meta_dir,
    ignore_missing, metadata_path, read_screenshots, remove_slot_files, resolved_path,
    screenshot_dir, screenshot_path, stage_write,
};

use std::path::Path as FsPath;
use std::sync::PoisonError;
use std::time::SystemTime;
use std::{fs, io};

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};

use crate::catalog::{
    self as game_catalog, AssetSlot, GameRecord, RawMetaFile, SourceKind, MAX_SCREENSHOTS,
};
use crate::distribution::{self};

use crate::util::format_utc;

pub(super) async fn get_executables(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let root = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        if game.source_kind != SourceKind::Directory
            || game
                .platform
                .as_deref()
                .is_some_and(|platform| platform != "pc")
        {
            return Ok(json_response(json!({"executables": []})));
        }
        game.root_path.clone()
    };
    tokio::task::spawn_blocking(move || {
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

pub(super) async fn put_meta(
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
    metadata.platform = metadata
        .platform
        .map(|platform| platform.trim().to_ascii_lowercase())
        .filter(|platform| !platform.is_empty());
    if metadata
        .platform
        .as_deref()
        .is_some_and(|platform| !game_catalog::valid_platform_id(platform))
    {
        return Err(ApiError::InvalidMeta);
    }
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
            game_data_dir(data_dir, &game.id, true)
                .and_then(|directory| atomic_write(&metadata_path(&directory), &content))
                .map_err(game_edit_error)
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

pub(super) const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

pub(super) fn detect_image_ext(body: &[u8]) -> Result<&'static str, ApiError> {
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

pub(super) async fn put_asset(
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
            game_data_dir(data_dir, &game.id, true)
                .and_then(|directory| {
                    let assets = game_assets_dir(&directory);
                    check_directory(&assets, true)?;
                    atomic_write(&asset_path(&assets, slot, ext), &body)?;
                    remove_slot_files(&assets, slot, Some(ext))
                })
                .map_err(game_edit_error)
        },
        |game| json!({"assets": asset_urls(game)}),
    )
    .await
}

pub(super) async fn delete_asset(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((id, slot)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let slot = AssetSlot::parse(&slot).ok_or(ASSET_NOT_FOUND)?;
    edit_game(
        state,
        id,
        move |data_dir, game| {
            let result = game_data_dir(data_dir, &game.id, false).and_then(|directory| {
                let assets = game_assets_dir(&directory);
                check_directory(&assets, false)?;
                remove_slot_files(&assets, slot, None)
            });
            ignore_missing(result).map_err(game_edit_error)
        },
        |game| json!({"assets": asset_urls(game)}),
    )
    .await
}

pub(super) async fn post_screenshot(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let body = body.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::PayloadTooLarge
        } else {
            ApiError::InvalidImage
        }
    })?;
    edit_game(
        state,
        id,
        move |data_dir, game| {
            if body.len() > MAX_IMAGE_BYTES {
                return Err(ApiError::PayloadTooLarge);
            }
            let ext = detect_image_ext(&body)?;
            let screenshots = read_screenshots(data_dir, &game.id).map_err(game_edit_error)?;
            if screenshots.len() >= MAX_SCREENSHOTS {
                return Err(ApiError::Conflict("screenshot limit reached"));
            }
            let number = screenshots
                .last()
                .map_or(0, |(number, _, _)| *number)
                .checked_add(1)
                .ok_or(ApiError::Conflict("screenshot numbering exhausted"))?;
            let dir = screenshot_dir(data_dir, &game.id, true).map_err(game_edit_error)?;
            stage_write(&dir, &body)
                .and_then(|temp| {
                    temp.persist_noclobber(screenshot_path(&dir, number, ext))
                        .map(drop)
                        .map_err(|error| error.error)
                })
                .map_err(game_edit_error)
        },
        |game| json!({"screenshots": screenshot_urls(game)}),
    )
    .await
}

pub(super) async fn delete_screenshot(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((id, screenshot_id)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    edit_game(
        state,
        id,
        move |data_dir, game| {
            let screenshots = read_screenshots(data_dir, &game.id).map_err(game_edit_error)?;
            let mut matches = screenshots
                .into_iter()
                .filter(|(_, asset, _)| asset.id == screenshot_id);
            let (_, asset, _) = matches.next().ok_or(ASSET_NOT_FOUND)?;
            fs::remove_file(asset.path).map_err(game_edit_error)?;
            for (_, asset, _) in matches {
                fs::remove_file(asset.path).map_err(game_edit_error)?;
            }
            Ok(())
        },
        |game| json!({"screenshots": screenshot_urls(game)}),
    )
    .await
}

fn game_edit_error(error: io::Error) -> ApiError {
    tracing::warn!(%error, "game data edit failed");
    ApiError::Internal
}

async fn edit_game(
    state: AppState,
    id: String,
    edit: impl FnOnce(&FsPath, &GameRecord) -> Result<(), ApiError> + Send + 'static,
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
            resolved_path(&game_meta_dir(data_dir, &game.id)).map_err(|_| ApiError::Internal)?;
        for source in sources {
            let source = resolved_path(&source).map_err(|_| ApiError::Internal)?;
            if target.starts_with(&source) || source.starts_with(&target) {
                tracing::warn!(item_id = %id, "game data directory overlaps a game source");
                return Err(ApiError::Internal);
            }
        }
        edit(data_dir, &game)?;
        let mut errors = Vec::new();
        game_catalog::read_game_meta(&mut game, data_dir, &mut errors);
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

#[cfg(test)]
mod tests {
    use super::relative_launch_path;

    #[test]
    fn rejects_absolute_drive_relative_and_parent_launch_paths() {
        for path in [
            "../secret.exe",
            "/etc/program.exe",
            r"bin\..\temp",
            r"C:\Windows",
            r"\\host\share",
            "C:relative.exe",
        ] {
            assert!(!relative_launch_path(path), "{path}");
        }
        for path in ["", ".", "bin/run.exe", r"bin\run.exe"] {
            assert!(relative_launch_path(path), "{path}");
        }
    }
}
