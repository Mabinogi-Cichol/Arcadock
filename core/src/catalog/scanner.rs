use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::config::{LibraryConfig, LibraryContentType, ScanConfig};

use super::{classification::*, discovery::*, index::*, meta_io::*, model::*, paths::*};

// The preview endpoint is wired in the API phase.
pub fn preview_library_scan(
    paths: &[PathBuf],
    scan: &ScanConfig,
    content_type: LibraryContentType,
    library_platform: Option<&str>,
    limit: usize,
) -> ScanPreviewResult {
    let start = Instant::now();
    let mut items = Vec::new();
    let discovery = discover_games(paths, scan, "", content_type, library_platform, |found| {
        if items.len() < limit {
            items.push(found.item);
        }
    });
    let total_games = discovery.seen_ids.len();
    let mut errors = discovery.errors;
    errors.sort_unstable();
    ScanPreviewResult {
        total_games,
        ignored_count: discovery.ignored_count,
        truncated: total_games > items.len(),
        duration_ms: start.elapsed().as_millis() as u64,
        items,
        errors,
    }
}

pub fn inspect_scan(library: &LibraryConfig, limit: usize) -> serde_json::Value {
    let start = Instant::now();
    let mut errors = Vec::new();
    let mut component_counts = BTreeMap::new();
    let mut suspects = BTreeMap::from([("package_name", 0), ("numeric", 0), ("hash", 0)]);
    let mut items = Vec::new();
    let component_layout =
        library.scan.use_standard_package_layout || !library.scan.component_subdirs.is_empty();
    let inspect = |found: DiscoveredGame| {
        let item = &found.item;
        let name = item.folder_name.to_lowercase();
        if standard_component_kind(&name).is_some() {
            *suspects.get_mut("package_name").unwrap() += 1;
        }
        if !name.is_empty() && name.chars().all(char::is_numeric) {
            *suspects.get_mut("numeric").unwrap() += 1;
        }
        if hash_name(&name) {
            *suspects.get_mut("hash").unwrap() += 1;
        }
        let mut count_component = |kind: Option<&str>| {
            *component_counts
                .entry(kind.unwrap_or("custom").to_owned())
                .or_insert(0) += 1;
        };
        if items.len() < limit {
            let (_, file_count, components) = measure_game(&found, library, &mut errors);
            if item.source_kind == SourceKind::Directory {
                for component in &components {
                    count_component(component.kind.as_deref());
                }
            }
            items.push(serde_json::json!({
                "folder_name": item.folder_name,
                "category_path": item.category_path,
                "root_path": item.root_path,
                "platform": item.platform,
                "matched_by": item.matched_by,
                "components": components,
                "file_count": file_count,
            }));
        } else if component_layout && item.source_kind == SourceKind::Directory {
            for entry in read_entries(&item.root_path, &library.id, Some(&found.id), &mut errors) {
                let kind = entry
                    .and_then(|entry| Ok(entry.file_type()?.is_dir().then(|| entry.file_name())));
                match kind {
                    Ok(Some(name)) => {
                        if let Some(kind) =
                            component_kind(&library.scan, &name.to_string_lossy().to_lowercase())
                        {
                            count_component(kind);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => errors.push(scan_error(
                        &library.id,
                        Some(&found.id),
                        &item.root_path,
                        error,
                    )),
                }
            }
        }
    };
    let discovery = discover_games(
        &library.paths,
        &library.scan,
        &library.id,
        library.content_type,
        library.platform.as_deref(),
        inspect,
    );
    let total = discovery.seen_ids.len();
    errors.extend(discovery.errors);
    errors.sort_unstable();
    serde_json::json!({
        "library": library.id,
        "use_standard_package_layout": library.scan.use_standard_package_layout,
        "total": total,
        "ignored_count": discovery.ignored_count,
        "duration_ms": start.elapsed().as_millis(),
        "component_counts": component_counts,
        "suspect_counts": suspects,
        "truncated": total > items.len(),
        "items": items,
        "scan_errors": errors,
    })
}

#[cfg(test)]
pub fn scan_single_library(
    library: &LibraryConfig,
    data_dir: &Path,
) -> (LibrarySnapshot, Vec<GameRecord>, Vec<ScanError>) {
    scan_single_library_with_progress(library, data_dir, |_| {})
}

pub fn scan_single_library_with_progress<F: FnMut(ScanProgress)>(
    library: &LibraryConfig,
    data_dir: &Path,
    mut on_progress: F,
) -> (LibrarySnapshot, Vec<GameRecord>, Vec<ScanError>) {
    let mut games = Vec::new();
    let mut scan_errors = Vec::new();
    let mut total_size_bytes = 0u64;
    let library_id = &library.id;
    let mut discovered = Vec::new();
    let discovery = discover_games(
        &library.paths,
        &library.scan,
        library_id,
        library.content_type,
        library.platform.as_deref(),
        |found| {
            discovered.push(found);
        },
    );
    let total = discovered.len();
    on_progress(ScanProgress {
        processed: 0,
        total,
        current_item: None,
    });
    for (idx, found) in discovered.into_iter().enumerate() {
        let current_item = found.item.folder_name.clone();
        let game = scan_game(library, found, data_dir, &mut scan_errors);
        total_size_bytes = total_size_bytes.saturating_add(game.size_bytes);
        games.push(game);
        on_progress(ScanProgress {
            processed: idx + 1,
            total,
            current_item: Some(current_item),
        });
    }
    scan_errors.extend(discovery.errors);
    sort_games(&mut games);
    scan_errors.sort_unstable();
    let mut snapshot = LibrarySnapshot::new(library, data_dir);
    snapshot.game_count = games.len();
    snapshot.error_count = scan_errors.len();
    snapshot.total_size_bytes = total_size_bytes;
    snapshot.preview_covers = compute_preview_covers(&games, library_id);
    (snapshot, games, scan_errors)
}

fn scan_game(
    library: &LibraryConfig,
    found: DiscoveredGame,
    data_dir: &Path,
    scan_errors: &mut Vec<ScanError>,
) -> GameRecord {
    let (size_bytes, file_count, components) = measure_game(&found, library, scan_errors);
    let DiscoveredGame { id, item, .. } = found;
    let root_path = item.root_path;
    let inferred_platform = item.platform;
    let mut game = GameRecord {
        id,
        library_id: library.id.clone(),
        folder_name: item.folder_name,
        category_path: item.category_path,
        components,
        root_path,
        source_kind: item.source_kind,
        platform: inferred_platform.clone(),
        inferred_platform,
        platform_override: None,
        size_bytes,
        file_count,
        has_metadata: false,
        title: String::new(),
        sort_title: String::new(),
        version: None,
        summary: None,
        launch: LaunchConfig::default(),
        steam: SteamConfig::default(),
        tags: Vec::new(),
        details: GameMetadataFields::default(),
        external_ids: BTreeMap::new(),
        assets: BTreeMap::new(),
        screenshots: Vec::new(),
        asset_digest: [0; 32],
    };
    read_game_meta(&mut game, data_dir, scan_errors);
    game
}

pub(super) fn scan_error(
    library_id: &str,
    item_id: Option<&str>,
    path: &Path,
    reason: impl fmt::Display,
) -> ScanError {
    ScanError {
        library_id: library_id.into(),
        item_id: item_id.map(str::to_owned),
        path: path.display().to_string(),
        reason: reason.to_string(),
    }
}

pub(super) fn read_entries(
    path: &Path,
    library_id: &str,
    item_id: Option<&str>,
    errors: &mut Vec<ScanError>,
) -> impl Iterator<Item = io::Result<fs::DirEntry>> {
    let contents = match fs::read_dir(path) {
        Ok(contents) => Some(contents),
        Err(error) => {
            errors.push(scan_error(library_id, item_id, path, error));
            None
        }
    };
    contents.into_iter().flatten()
}

fn measure_game(
    found: &DiscoveredGame,
    library: &LibraryConfig,
    errors: &mut Vec<ScanError>,
) -> (u64, u64, Vec<GameComponent>) {
    let root = &found.item.root_path;
    let mut size = 0u64;
    let mut count = 0;
    let mut components = Vec::new();
    let mut measure = |path: &PathBuf, kind: Option<&str>| match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            size = size.saturating_add(meta.len());
            count += 1;
            if let Some(kind) = kind {
                components.push(GameComponent {
                    name: directory_name(path),
                    kind: Some(kind.into()),
                    root_path: path.clone(),
                    size_bytes: meta.len(),
                    file_count: 1,
                });
            }
        }
        Ok(_) => {}
        Err(error) => errors.push(scan_error(&library.id, Some(&found.id), path, error)),
    };
    if found.item.source_kind == SourceKind::Rom {
        for (path, kind) in &found.rom_files {
            measure(
                path,
                (found.rom_files.len() > 1 || path != root).then_some(*kind),
            );
        }
    } else if let Some(archive) = &found.archive {
        for path in &archive.files {
            measure(
                path,
                if archive.is_volume {
                    Some("volume")
                } else if path != root {
                    Some("archive")
                } else {
                    None
                },
            );
        }
    } else {
        return measure_directory(root, library, &found.id, errors);
    }
    (size, count, components)
}

fn measure_directory(
    root: &Path,
    library: &LibraryConfig,
    id: &str,
    errors: &mut Vec<ScanError>,
) -> (u64, u64, Vec<GameComponent>) {
    let library_id = &library.id;
    let mut directories = vec![(root.to_path_buf(), None)];
    let mut components: Vec<GameComponent> = Vec::new();
    let component_layout =
        library.scan.use_standard_package_layout || !library.scan.component_subdirs.is_empty();
    let mut size = 0u64;
    let mut count = 0;
    while let Some((directory, component_index)) = directories.pop() {
        for entry in read_entries(&directory, library_id, Some(id), errors) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    errors.push(scan_error(library_id, Some(id), &directory, error));
                    continue;
                }
            };
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    errors.push(scan_error(library_id, Some(id), &entry.path(), error));
                    continue;
                }
            };
            // Skip symlinks without following them.
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                let path = entry.path();
                let mut index = component_index;
                if component_layout && directory == root {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if let Some(kind) = component_kind(&library.scan, &name.to_lowercase()) {
                        index = Some(components.len());
                        components.push(GameComponent {
                            name,
                            kind: kind.map(str::to_owned),
                            root_path: path.clone(),
                            size_bytes: 0,
                            file_count: 0,
                        });
                    }
                }
                directories.push((path, index));
            } else if file_type.is_file() {
                // On Windows, DirEntry::metadata reuses FindNextFileW data with no extra SMB round-trip.
                match entry.metadata() {
                    Ok(meta) => {
                        size = size.saturating_add(meta.len());
                        count += 1;
                        if let Some(index) = component_index {
                            let component = &mut components[index];
                            component.size_bytes = component.size_bytes.saturating_add(meta.len());
                            component.file_count += 1;
                        }
                    }
                    Err(error) => {
                        errors.push(scan_error(library_id, Some(id), &entry.path(), error));
                    }
                }
            }
        }
    }
    components.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    (size, count, components)
}
