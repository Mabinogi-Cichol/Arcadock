use super::index::sort_games;
use super::scanner::scan_error;
use super::*;
use crate::config::{LibraryConfig, LibraryContentType, ScanConfig, ScanMode};
use crate::db::StoredLibrary;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod adaptive;
mod archives;
mod index_inspect;
mod rom;
mod scan_basic;

fn library(id: &str, paths: &[&Path]) -> LibraryConfig {
    LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: id.into(),
        name: format!("库 {id}"),
        paths: paths.iter().map(|path| path.to_path_buf()).collect(),
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..ScanConfig::default()
        },
        scraper: crate::config::ScraperConfig::default(),
    }
}

fn mkdir(parent: &Path, name: &str) -> PathBuf {
    let path = parent.join(name);
    fs::create_dir_all(&path).unwrap();
    path
}

fn meta_dir(data: &Path, library_id: &str, game: &Path) -> PathBuf {
    mkdir(&data.join("meta"), &compute_item_id(library_id, game))
}

fn write_fixture(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn preview(root: &Path, config: &ScanConfig) -> ScanPreviewResult {
    let result = preview_library_scan(
        &[root.to_path_buf()],
        config,
        LibraryContentType::Pc,
        None,
        usize::MAX,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    result
}

pub fn empty_from_config(libraries: &[LibraryConfig], data_dir: &Path) -> Catalog {
    let libraries: Vec<_> = libraries
        .iter()
        .cloned()
        .map(|config| StoredLibrary {
            config,
            scan: crate::db::LibraryScanStats {
                game_count: 0,
                error_count: 0,
                total_size_bytes: 0,
                last_scanned_at: None,
                last_duration_ms: 0,
            },
            updated_at: String::new(),
        })
        .collect();
    from_storage(&libraries, Vec::new(), Vec::new(), data_dir)
}

pub fn scan(libraries: &[LibraryConfig], data_dir: &Path) -> Catalog {
    let started = Instant::now();
    let scanned_at = format_utc(SystemTime::now());
    let mut snapshots = Vec::with_capacity(libraries.len());
    let mut games = Vec::new();
    let mut scan_errors = Vec::new();
    for library in libraries {
        let (snapshot, lib_games, lib_errors) = scan_single_library(library, data_dir);
        snapshots.push(snapshot);
        games.extend(lib_games);
        scan_errors.extend(lib_errors);
    }
    sort_games(&mut games);
    scan_errors.sort_unstable();
    let games_by_id = games
        .iter()
        .enumerate()
        .map(|(index, game)| (game.id.clone(), index))
        .collect();
    let mut catalog = Catalog {
        libraries: snapshots,
        games,
        games_by_id,
        scanned_at,
        scan_times: BTreeMap::new(),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        etag: String::new(),
        game_fingerprint: [0; 32],
        index_fingerprint: [0; 32],
        error_fingerprint: 0,
        scan_errors,
        source_paths: libraries
            .iter()
            .flat_map(|library| library.paths.iter().cloned())
            .collect(),
    };
    catalog.recompute_etag();
    catalog
}
