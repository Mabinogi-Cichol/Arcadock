use std::collections::BTreeMap;
use std::path::Path;

use crate::db::{StoredGame, StoredLibrary};

use super::{index::*, meta_io::*, model::*};

pub fn from_storage(
    libraries: &[StoredLibrary],
    games: Vec<StoredGame>,
    mut scan_errors: Vec<ScanError>,
    data_dir: &Path,
) -> Catalog {
    let mut games: Vec<_> = games
        .into_iter()
        .map(|stored| {
            let mut game = GameRecord {
                id: stored.id,
                library_id: stored.library_id,
                folder_name: stored.folder_name,
                category_path: stored.category_path,
                components: stored
                    .components
                    .into_iter()
                    .map(|component| GameComponent {
                        name: component.name,
                        kind: component.kind,
                        root_path: component.root_path,
                        size_bytes: component.size_bytes,
                        file_count: component.file_count,
                    })
                    .collect(),
                root_path: stored.root_path,
                root_mtime: None,
                source_kind: stored.source_kind,
                platform: stored
                    .metadata
                    .platform_override
                    .clone()
                    .or_else(|| stored.inferred_platform.clone()),
                inferred_platform: stored.inferred_platform,
                platform_override: stored.metadata.platform_override,
                size_bytes: stored.size_bytes,
                file_count: stored.file_count,
                has_metadata: stored.metadata.has_metadata,
                title: stored.metadata.title,
                sort_title: stored.metadata.sort_title,
                version: stored.metadata.version,
                summary: stored.metadata.summary,
                launch: stored.metadata.launch,
                steam: stored.metadata.steam,
                tags: stored.metadata.tags,
                details: stored.metadata.details,
                external_ids: stored.metadata.external_ids,
                assets: BTreeMap::new(),
                screenshots: Vec::new(),
                asset_digest: [0; 32],
            };
            read_game_assets(&mut game, data_dir);
            game
        })
        .collect();
    sort_games(&mut games);
    scan_errors.sort_unstable();
    let mut catalog = Catalog {
        libraries: libraries
            .iter()
            .map(|library| {
                let mut snapshot = LibrarySnapshot::new(&library.config, data_dir);
                snapshot.game_count = library.scan.game_count as usize;
                snapshot.error_count = library.scan.error_count as usize;
                snapshot.total_size_bytes = library.scan.total_size_bytes;
                snapshot.preview_covers = compute_preview_covers(&games, &snapshot.id);
                snapshot
            })
            .collect(),
        games_by_id: games
            .iter()
            .enumerate()
            .map(|(index, game)| (game.id.clone(), index))
            .collect(),
        games,
        scanned_at: String::new(),
        duration_ms: 0,
        etag: String::new(),
        game_fingerprint: [0; 32],
        index_fingerprint: [0; 32],
        error_fingerprint: 0,
        scan_errors,
        source_paths: libraries
            .iter()
            .flat_map(|library| library.config.paths.iter().cloned())
            .collect(),
        scan_times: libraries
            .iter()
            .filter_map(|library| {
                let scanned_at = library.scan.last_scanned_at.clone()?;
                Some((
                    library.config.id.clone(),
                    (scanned_at, library.scan.last_duration_ms),
                ))
            })
            .collect(),
    };
    catalog.refresh_scan_time();
    catalog.recompute_etag();
    catalog
}
