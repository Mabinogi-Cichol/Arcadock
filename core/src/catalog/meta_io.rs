use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use super::{index::*, model::*, paths::*, scanner::*, valid_platform_id};

pub fn read_library_cover(data_dir: &Path, library_id: &str) -> (Option<PathBuf>, [u8; 32]) {
    let libraries_dir = data_dir.join("libraries");
    match fs::symlink_metadata(&libraries_dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        _ => return (None, [0; 32]),
    }
    let lib_dir = library_data_dir(data_dir, library_id);
    match fs::symlink_metadata(&lib_dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        _ => return (None, [0; 32]),
    }
    for ext in AssetSlot::EXTENSIONS {
        let path = cover_path(&lib_dir, ext);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.is_file() && !meta.file_type().is_symlink() {
                if let Ok(bytes) = fs::read(&path) {
                    let digest: [u8; 32] = Sha256::digest(&bytes).into();
                    return (Some(path), digest);
                }
            }
        }
    }
    (None, [0; 32])
}

pub fn read_game_meta(game: &mut GameRecord, data_dir: &Path, scan_errors: &mut Vec<ScanError>) {
    let meta_dir = game_meta_dir(data_dir, &game.id);
    let meta_path = metadata_path(&meta_dir);
    let metadata = read_metadata(&meta_path).unwrap_or_else(|error| {
        scan_errors.push(scan_error(
            &game.library_id,
            Some(&game.id),
            &meta_path,
            error,
        ));
        None
    });
    let has_metadata = metadata.is_some();
    let metadata = metadata.unwrap_or_default();
    let title = metadata
        .title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| game.folder_name.clone());
    let sort_title = metadata
        .sort_title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| title.clone());
    game.tags = metadata
        .tags
        .unwrap_or(metadata.steam.tags)
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect();

    game.platform_override = metadata
        .platform
        .map(|platform| platform.trim().to_ascii_lowercase())
        .filter(|platform| !platform.is_empty())
        .filter(|platform| {
            if valid_platform_id(platform) {
                return true;
            }
            scan_errors.push(scan_error(
                &game.library_id,
                Some(&game.id),
                &meta_path,
                format!("invalid platform {platform:?}"),
            ));
            false
        });
    game.platform = game
        .platform_override
        .clone()
        .or_else(|| game.inferred_platform.clone());
    game.has_metadata = has_metadata;
    game.title = title;
    game.sort_title = sort_title;
    game.version = metadata.version;
    game.summary = metadata.summary;
    game.launch = metadata.launch;
    game.steam = metadata.steam.config;
    game.details = metadata.details;
    game.external_ids = metadata.external_ids;
    read_game_assets(game, data_dir);
}

pub(super) fn read_game_assets(game: &mut GameRecord, data_dir: &Path) {
    let mut assets = BTreeMap::new();
    let mut asset_digest = Sha256::new();
    let asset_dir = game_assets_dir(&game_meta_dir(data_dir, &game.id));
    for slot in AssetSlot::ALL {
        for ext in AssetSlot::EXTENSIONS {
            let path = asset_path(&asset_dir, slot, ext);
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if meta.is_file() {
                    let modified = meta.modified().ok().map(epoch_duration);
                    hash_json(
                        &mut asset_digest,
                        &(slot.as_str(), ext, meta.len(), modified),
                    );
                    assets.insert(slot, path);
                    break;
                }
            }
        }
    }
    game.screenshots = read_screenshots(data_dir, &game.id)
        .unwrap_or_default()
        .into_iter()
        .map(|(_, asset, meta)| {
            hash_json(
                &mut asset_digest,
                &(
                    "screenshots",
                    &asset.id,
                    asset.path.extension().and_then(|ext| ext.to_str()),
                    meta.len(),
                    meta.modified().ok().map(epoch_duration),
                ),
            );
            asset
        })
        .collect::<Vec<_>>();
    game.screenshots.dedup_by(|a, b| a.id == b.id);
    game.assets = assets;
    game.asset_digest = asset_digest.finalize().into();
}

// Resolve each child independently to reject symlinks and Windows junctions.
pub(crate) fn screenshot_dir(data_dir: &Path, id: &str, create: bool) -> io::Result<PathBuf> {
    if create {
        fs::create_dir_all(data_dir)?;
    }
    let mut parent = data_dir.canonicalize()?;
    for child in ["meta", id, "assets", "screenshots"] {
        let path = parent.join(child);
        check_directory(&path, create)?;
        if path.canonicalize()? != path {
            return Err(io::Error::other("expected a local screenshot directory"));
        }
        parent = path;
    }
    Ok(parent)
}

pub(crate) fn read_screenshots(
    data_dir: &Path,
    id: &str,
) -> io::Result<Vec<(u64, ScreenshotAsset, fs::Metadata)>> {
    let path = match screenshot_dir(data_dir, id, false) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut screenshots = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
            continue;
        };
        if !id.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(number @ 1..) = id.parse::<u64>() else {
            continue;
        };
        if !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["png", "webp", "jpg", "jpeg", "gif", "avif"]
                    .iter()
                    .any(|supported| ext.eq_ignore_ascii_case(supported))
            })
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_file() {
            screenshots.push((
                number,
                ScreenshotAsset {
                    id: id.into(),
                    path,
                },
                meta,
            ));
        }
    }
    screenshots
        .sort_unstable_by(|a, b| (&a.0, &a.1.id, &a.1.path).cmp(&(&b.0, &b.1.id, &b.1.path)));
    Ok(screenshots)
}

pub(crate) fn screenshot_path(dir: &Path, number: u64, ext: &str) -> PathBuf {
    dir.join(format!("{number:02}.{ext}"))
}

fn read_metadata(path: &Path) -> io::Result<Option<RawMetaFile>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata: RawMetaFile = serde_json::from_slice(&bytes)?;
    if metadata.schema_version != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported schema_version {}", metadata.schema_version),
        ));
    }
    Ok(Some(metadata))
}

pub(super) fn epoch_duration(time: SystemTime) -> (bool, Duration) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => (false, duration),
        Err(error) => (true, error.duration()),
    }
}

// Resolve existing ancestors even if the management directory has yet to be created.
pub(crate) fn resolved_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        if let Ok(resolved) = ancestor.canonicalize() {
            let tail = absolute
                .strip_prefix(ancestor)
                .expect("ancestor is a prefix");
            return Ok(PathBuf::from(normalize_path(&resolved.join(tail))));
        }
    }
    Ok(PathBuf::from(normalize_path(&absolute)))
}

pub(crate) fn game_data_dir(data_dir: &Path, id: &str, create: bool) -> io::Result<PathBuf> {
    if create {
        fs::create_dir_all(data_dir)?;
    }
    let meta = data_dir.join("meta");
    check_directory(&meta, create)?;
    let directory = game_meta_dir(data_dir, id);
    check_directory(&directory, create)?;
    Ok(directory)
}

pub(crate) fn library_cover_dir(
    data_dir: &Path,
    library_id: &str,
    create: bool,
) -> io::Result<PathBuf> {
    if create {
        fs::create_dir_all(data_dir)?;
    }
    let libraries = data_dir.join("libraries");
    check_directory(&libraries, create)?;
    let directory = library_data_dir(data_dir, library_id);
    check_directory(&directory, create)?;
    Ok(directory)
}

pub(crate) fn remove_library_cover_files(dir: &Path, keep: Option<&str>) -> io::Result<()> {
    for ext in AssetSlot::EXTENSIONS {
        if Some(ext) != keep {
            ignore_missing(fs::remove_file(cover_path(dir, ext)))?;
        }
    }
    Ok(())
}

pub(crate) fn check_directory(path: &Path, create: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::other("expected a regular game data directory")),
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => fs::create_dir(path),
        Err(error) => Err(error),
    }
}

pub(crate) fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    result.or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(error)
        }
    })
}

pub(crate) fn remove_slot_files(
    assets: &Path,
    slot: AssetSlot,
    keep: Option<&str>,
) -> io::Result<()> {
    for ext in AssetSlot::EXTENSIONS {
        if Some(ext) != keep {
            ignore_missing(fs::remove_file(asset_path(assets, slot, ext)))?;
        }
    }
    Ok(())
}

pub(crate) fn game_meta_dir(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("meta").join(id)
}

pub(crate) fn library_data_dir(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("libraries").join(id)
}

pub(crate) fn game_assets_dir(dir: &Path) -> PathBuf {
    dir.join("assets")
}

pub(crate) fn metadata_path(dir: &Path) -> PathBuf {
    dir.join("meta.json")
}

pub(crate) fn asset_path(dir: &Path, slot: AssetSlot, ext: &str) -> PathBuf {
    dir.join(format!("{}.{ext}", slot.as_str()))
}

pub(crate) fn cover_path(dir: &Path, ext: &str) -> PathBuf {
    dir.join(format!("cover.{ext}"))
}

pub(crate) fn stage_write(dir: &Path, content: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(content)?;
    temp.flush()?;
    Ok(temp)
}

pub(crate) fn commit_write(temp: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    temp.persist(path).map(drop).map_err(|error| error.error)
}

pub(crate) fn atomic_write(path: &Path, content: &[u8]) -> io::Result<()> {
    let temp = stage_write(path.parent().expect("data file has a parent"), content)?;
    commit_write(temp, path)
}
