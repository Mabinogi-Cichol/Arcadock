use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{self, Write};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::LibraryConfig;

#[derive(Debug, Clone)]
pub struct Catalog {
    pub libraries: Vec<LibrarySnapshot>,
    pub games: Vec<GameRecord>,
    pub games_by_id: HashMap<String, usize>,
    pub scanned_at: String,
    pub duration_ms: u64,
    pub etag: String,
    pub scan_errors: Vec<ScanError>,
    pub source_paths: Vec<PathBuf>,
}

impl Catalog {
    pub fn get_game(&self, id: &str) -> Option<&GameRecord> {
        self.games_by_id.get(id).map(|&index| &self.games[index])
    }

    pub fn reload_game_meta(&mut self, game: GameRecord, errors: Vec<ScanError>) -> &GameRecord {
        self.scan_errors
            .retain(|error| error.item_id.as_deref() != Some(&game.id));
        self.scan_errors.extend(errors);
        self.scan_errors.sort_unstable();
        let library = self
            .libraries
            .iter_mut()
            .find(|library| library.id == game.library_id)
            .expect("indexed game belongs to a library");
        library.error_count = self
            .scan_errors
            .iter()
            .filter(|error| error.library_id == library.id)
            .count();

        let old = self.games_by_id[&game.id];
        let library_id = game.library_id.clone();
        if self.games[old].sort_title == game.sort_title {
            self.games[old] = game;
            let preview_covers = compute_preview_covers(&self.games, &library_id);
            if let Some(lib) = self.libraries.iter_mut().find(|lib| lib.id == library_id) {
                lib.preview_covers = preview_covers;
            }
            self.recompute_etag();
            return &self.games[old];
        }

        self.games.remove(old);
        let lower = game.sort_title.to_lowercase();
        let index = self
            .games
            .binary_search_by(|other| {
                (
                    other.sort_title.to_lowercase().as_str(),
                    &other.sort_title,
                    &other.library_id,
                    &other.id,
                )
                    .cmp(&(
                        lower.as_str(),
                        &game.sort_title,
                        &game.library_id,
                        &game.id,
                    ))
            })
            .expect_err("the updated game has been removed");
        self.games.insert(index, game);
        for i in old.min(index)..=old.max(index) {
            *self
                .games_by_id
                .get_mut(&self.games[i].id)
                .expect("game is indexed") = i;
        }
        let preview_covers = compute_preview_covers(&self.games, &library_id);
        if let Some(lib) = self.libraries.iter_mut().find(|lib| lib.id == library_id) {
            lib.preview_covers = preview_covers;
        }
        self.recompute_etag();
        &self.games[index]
    }

    pub fn replace_library(
        &mut self,
        library_id: &str,
        snapshot: LibrarySnapshot,
        new_games: Vec<GameRecord>,
        new_errors: Vec<ScanError>,
        scanned_at: String,
        duration_ms: u64,
    ) {
        if let Some(existing) = self.libraries.iter_mut().find(|lib| lib.id == library_id) {
            *existing = snapshot;
        } else {
            self.libraries.push(snapshot);
        }
        self.games.retain(|game| game.library_id != library_id);
        self.games.extend(new_games);
        sort_games(&mut self.games);
        self.games_by_id = self
            .games
            .iter()
            .enumerate()
            .map(|(index, game)| (game.id.clone(), index))
            .collect();
        self.scan_errors
            .retain(|error| error.library_id != library_id);
        self.scan_errors.extend(new_errors);
        self.scan_errors.sort_unstable();
        self.scanned_at = scanned_at;
        self.duration_ms = duration_ms;
        self.recompute_etag();
    }

    pub fn upsert_library(
        &mut self,
        snapshot: LibrarySnapshot,
        new_games: Vec<GameRecord>,
        new_errors: Vec<ScanError>,
        source_paths: Vec<PathBuf>,
        scanned_at: String,
        duration_ms: u64,
    ) {
        let library_id = snapshot.id.clone();
        self.source_paths = source_paths;
        self.replace_library(
            &library_id,
            snapshot,
            new_games,
            new_errors,
            scanned_at,
            duration_ms,
        );
    }

    pub fn rename_library(&mut self, library_id: &str, name: String) -> bool {
        let Some(lib) = self.libraries.iter_mut().find(|lib| lib.id == library_id) else {
            return false;
        };
        lib.name = name;
        self.recompute_etag();
        true
    }

    pub fn remove_library(
        &mut self,
        library_id: &str,
        source_paths: Vec<PathBuf>,
        scanned_at: String,
    ) -> bool {
        let Some(index) = self.libraries.iter().position(|lib| lib.id == library_id) else {
            return false;
        };
        self.libraries.remove(index);
        self.games.retain(|game| game.library_id != library_id);
        self.games_by_id = self
            .games
            .iter()
            .enumerate()
            .map(|(idx, game)| (game.id.clone(), idx))
            .collect();
        self.scan_errors
            .retain(|error| error.library_id != library_id);
        self.source_paths = source_paths;
        self.scanned_at = scanned_at;
        self.duration_ms = 0;
        self.recompute_etag();
        true
    }

    pub fn ensure_library_stub(
        &mut self,
        library: &LibraryConfig,
        data_dir: &Path,
        source_paths: Vec<PathBuf>,
    ) {
        if let Some(existing) = self.libraries.iter_mut().find(|lib| lib.id == library.id) {
            existing.name = library.name.clone();
            existing.path_count = library.paths.len();
        } else {
            let (cover_path, cover_digest) = read_library_cover(data_dir, &library.id);
            self.libraries.push(LibrarySnapshot {
                id: library.id.clone(),
                name: library.name.clone(),
                game_count: 0,
                path_count: library.paths.len(),
                error_count: 0,
                total_size_bytes: 0,
                cover_path,
                cover_digest,
                preview_covers: Vec::new(),
            });
        }
        self.source_paths = source_paths;
        self.recompute_etag();
    }

    pub fn reload_library_cover(
        &mut self,
        library_id: &str,
        cover_path: Option<PathBuf>,
        cover_digest: [u8; 32],
    ) -> Option<&LibrarySnapshot> {
        let index = self.libraries.iter().position(|lib| lib.id == library_id)?;
        self.libraries[index].cover_path = cover_path;
        self.libraries[index].cover_digest = cover_digest;
        self.recompute_etag();
        Some(&self.libraries[index])
    }

    fn recompute_etag(&mut self) {
        let mut digest = Sha256::new();
        hash_json(&mut digest, &self.libraries);
        for library in &self.libraries {
            digest.update(library.cover_digest);
        }
        for game in &self.games {
            hash_json(
                &mut digest,
                &(
                    &game.id,
                    &game.library_id,
                    &game.folder_name,
                    game.source_kind,
                    game.has_metadata,
                    &game.title,
                    &game.sort_title,
                    &game.version,
                    &game.summary,
                    game.size_bytes,
                    game.file_count,
                    &game.launch,
                    &game.steam,
                    &game.external_ids,
                ),
            );
            digest.update(game.asset_digest);
        }
        hash_json(&mut digest, &self.scan_errors);
        self.etag = format!(
            "\"catalog-{}-{}\"",
            self.games.len(),
            short_hex(&digest.finalize())
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibrarySnapshot {
    pub id: String,
    pub name: String,
    pub game_count: usize,
    pub path_count: usize,
    pub error_count: usize,
    pub total_size_bytes: u64,
    #[serde(skip)]
    pub cover_path: Option<PathBuf>,
    #[serde(skip)]
    pub cover_digest: [u8; 32],
    pub preview_covers: Vec<String>,
}

impl LibrarySnapshot {
    pub fn cover_url(&self) -> Option<String> {
        self.cover_path.as_ref().map(|_| {
            format!(
                "/api/v1/libraries/{}/cover?v={}",
                self.id,
                short_hex(&self.cover_digest)
            )
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssetSlot {
    CoverP,
    CoverWide,
    Hero,
    Logo,
    Icon,
}

impl AssetSlot {
    pub const EXTENSIONS: [&str; 4] = ["png", "webp", "jpg", "jpeg"];
    pub const ALL: [Self; 5] = [
        Self::CoverP,
        Self::CoverWide,
        Self::Hero,
        Self::Logo,
        Self::Icon,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CoverP => "cover_p",
            Self::CoverWide => "cover_wide",
            Self::Hero => "hero",
            Self::Logo => "logo",
            Self::Icon => "icon",
        }
    }

    pub fn parse(slot: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.as_str() == slot)
    }
}

#[derive(Debug, Clone)]
pub struct GameRecord {
    pub id: String,
    pub library_id: String,
    pub folder_name: String,
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub has_metadata: bool,
    pub title: String,
    pub sort_title: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub size_bytes: u64,
    pub file_count: u64,
    pub launch: LaunchConfig,
    pub steam: SteamConfig,
    pub external_ids: BTreeMap<String, String>,
    pub assets: BTreeMap<AssetSlot, PathBuf>,
    asset_digest: [u8; 32],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchConfig {
    pub exe: Option<String>,
    pub args: String,
    pub working_dir: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SteamConfig {
    pub tags: Vec<String>,
    pub proton: ProtonConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtonConfig {
    pub tool: Option<String>,
    pub env: BTreeMap<String, String>,
    pub launch_options: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ScanError {
    pub library_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub path: String,
    pub reason: String,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct RawMetaFile {
    schema_version: u32,
    title: Option<String>,
    sort_title: Option<String>,
    version: Option<String>,
    summary: Option<String>,
    #[serde(default)]
    pub launch: LaunchConfig,
    #[serde(default)]
    steam: SteamConfig,
    #[serde(default)]
    external_ids: BTreeMap<String, String>,
}

pub fn normalize_path(path: &Path) -> String {
    let path = fs::canonicalize(path).unwrap_or_else(|_| {
        let mut normalized = PathBuf::new();
        for component in path.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => match normalized.components().next_back() {
                    Some(Component::Normal(_)) => {
                        normalized.pop();
                    }
                    Some(Component::RootDir) => {}
                    _ => normalized.push(component),
                },
                _ => normalized.push(component),
            }
        }
        if normalized.as_os_str().is_empty() {
            normalized.push(".");
        }
        normalized
    });
    let normalized = path.to_string_lossy();
    #[cfg(windows)]
    {
        let mut normalized = normalized.replace('\\', "/");
        if normalized.starts_with("//?/UNC/") {
            normalized.replace_range(..8, "//");
        } else if normalized.starts_with("//?/") {
            normalized.drain(..4);
        }
        let drive = normalized.as_bytes().get(1..3) == Some(b":/")
            && normalized.as_bytes()[0].is_ascii_alphabetic();
        if drive {
            normalized[..1].make_ascii_uppercase();
        }
        let trimmed = normalized.trim_end_matches('/');
        let root_len = if drive { 3 } else { 1 };
        normalized.truncate(trimmed.len().max(root_len));
        normalized
    }
    #[cfg(not(windows))]
    {
        normalized.into_owned()
    }
}

pub fn compute_item_id(library_id: &str, game_dir: &Path) -> String {
    let mut digest = Sha256::new();
    digest.update(library_id);
    digest.update(b"\0");
    digest.update(normalize_path(game_dir));
    short_hex(&digest.finalize())
}

fn short_hex(digest: &[u8]) -> String {
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex
}

fn sort_games(games: &mut [GameRecord]) {
    games.sort_unstable_by(|a, b| {
        (
            a.sort_title.to_lowercase(),
            &a.sort_title,
            &a.library_id,
            &a.id,
        )
            .cmp(&(
                b.sort_title.to_lowercase(),
                &b.sort_title,
                &b.library_id,
                &b.id,
            ))
    });
}

fn compute_preview_covers(games: &[GameRecord], library_id: &str) -> Vec<String> {
    games
        .iter()
        .filter(|game| game.library_id == library_id)
        .filter_map(|game| {
            [AssetSlot::CoverWide, AssetSlot::Hero, AssetSlot::CoverP]
                .into_iter()
                .find(|slot| game.assets.contains_key(slot))
                .map(|slot| format!("/api/v1/games/{}/assets/{}", game.id, slot.as_str()))
        })
        .take(4)
        .collect()
}

pub fn read_library_cover(data_dir: &Path, library_id: &str) -> (Option<PathBuf>, [u8; 32]) {
    let libraries_dir = data_dir.join("libraries");
    match fs::symlink_metadata(&libraries_dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        _ => return (None, [0; 32]),
    }
    let lib_dir = libraries_dir.join(library_id);
    match fs::symlink_metadata(&lib_dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        _ => return (None, [0; 32]),
    }
    for ext in AssetSlot::EXTENSIONS {
        let path = lib_dir.join(format!("cover.{ext}"));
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

pub fn scan_single_library(
    library: &LibraryConfig,
    data_dir: &Path,
) -> (LibrarySnapshot, Vec<GameRecord>, Vec<ScanError>) {
    let mut games = Vec::new();
    let mut scan_errors = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut total_size_bytes = 0u64;
    let library_id = &library.id;
    for source in &library.paths {
        for entry in read_entries(source, library_id, None, &mut scan_errors) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    scan_errors.push(scan_error(library_id, None, source, error));
                    continue;
                }
            };
            let name = entry.file_name();
            let folder_name = name.to_string_lossy();
            if folder_name.starts_with('.') {
                continue;
            }
            let root_path = entry.path();
            match fs::symlink_metadata(&root_path) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => continue,
                Err(error) => {
                    scan_errors.push(scan_error(library_id, None, &root_path, error));
                    continue;
                }
            }
            let id = compute_item_id(library_id, &root_path);
            if !seen_ids.insert(id.clone()) {
                tracing::warn!(%library_id, item_id = %id, path = %root_path.display(), "duplicate game directory");
                continue;
            }
            let game = scan_game(
                library_id,
                id,
                folder_name.into_owned(),
                root_path,
                data_dir,
                &mut scan_errors,
            );
            total_size_bytes = total_size_bytes.saturating_add(game.size_bytes);
            games.push(game);
        }
    }
    sort_games(&mut games);
    scan_errors.sort_unstable();
    let preview_covers = compute_preview_covers(&games, library_id);
    let (cover_path, cover_digest) = read_library_cover(data_dir, library_id);
    let snapshot = LibrarySnapshot {
        id: library_id.clone(),
        name: library.name.clone(),
        game_count: games.len(),
        path_count: library.paths.len(),
        error_count: scan_errors.len(),
        total_size_bytes,
        cover_path,
        cover_digest,
        preview_covers,
    };
    (snapshot, games, scan_errors)
}

pub fn empty_from_config(libraries: &[LibraryConfig], data_dir: &Path) -> Catalog {
    let snapshots = libraries
        .iter()
        .map(|library| {
            let (cover_path, cover_digest) = read_library_cover(data_dir, &library.id);
            LibrarySnapshot {
                id: library.id.clone(),
                name: library.name.clone(),
                game_count: 0,
                path_count: library.paths.len(),
                error_count: 0,
                total_size_bytes: 0,
                cover_path,
                cover_digest,
                preview_covers: Vec::new(),
            }
        })
        .collect();
    let mut catalog = Catalog {
        libraries: snapshots,
        games: Vec::new(),
        games_by_id: HashMap::new(),
        scanned_at: format_utc(SystemTime::now()),
        duration_ms: 0,
        etag: String::new(),
        scan_errors: Vec::new(),
        source_paths: libraries
            .iter()
            .flat_map(|library| library.paths.iter().cloned())
            .collect(),
    };
    catalog.recompute_etag();
    catalog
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
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        etag: String::new(),
        scan_errors,
        source_paths: libraries
            .iter()
            .flat_map(|library| library.paths.iter().cloned())
            .collect(),
    };
    catalog.recompute_etag();
    catalog
}

fn scan_game(
    library_id: &str,
    id: String,
    folder_name: String,
    root_path: PathBuf,
    data_dir: &Path,
    scan_errors: &mut Vec<ScanError>,
) -> GameRecord {
    let (size_bytes, file_count) = measure_directory(&root_path, library_id, &id, scan_errors);
    let mut game = GameRecord {
        id,
        library_id: library_id.to_owned(),
        folder_name,
        root_path,
        source_kind: SourceKind::Directory,
        size_bytes,
        file_count,
        has_metadata: false,
        title: String::new(),
        sort_title: String::new(),
        version: None,
        summary: None,
        launch: LaunchConfig::default(),
        steam: SteamConfig::default(),
        external_ids: BTreeMap::new(),
        assets: BTreeMap::new(),
        asset_digest: [0; 32],
    };
    read_game_meta(&mut game, data_dir, scan_errors);
    game
}

pub fn read_game_meta(game: &mut GameRecord, data_dir: &Path, scan_errors: &mut Vec<ScanError>) {
    let meta_dir = data_dir.join("meta").join(&game.id);
    let meta_path = meta_dir.join("meta.json");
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
    let mut metadata = metadata.unwrap_or_default();
    let title = metadata
        .title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| game.folder_name.clone());
    let sort_title = metadata
        .sort_title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| title.clone());
    metadata.steam.tags = metadata
        .steam
        .tags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect();

    let mut assets = BTreeMap::new();
    let mut asset_digest = Sha256::new();
    let asset_dir = meta_dir.join("assets");
    for slot in AssetSlot::ALL {
        for ext in AssetSlot::EXTENSIONS {
            let path = asset_dir.join(format!("{}.{ext}", slot.as_str()));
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
    game.has_metadata = has_metadata;
    game.title = title;
    game.sort_title = sort_title;
    game.version = metadata.version;
    game.summary = metadata.summary;
    game.launch = metadata.launch;
    game.steam = metadata.steam;
    game.external_ids = metadata.external_ids;
    game.assets = assets;
    game.asset_digest = asset_digest.finalize().into();
}

fn hash_json(digest: &mut Sha256, value: &impl Serialize) {
    serde_json::to_writer(&mut *digest, value).expect("catalog summary is JSON serializable");
    digest.update(b"\n");
}

fn scan_error(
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

fn read_entries(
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

fn measure_directory(
    root: &Path,
    library_id: &str,
    id: &str,
    errors: &mut Vec<ScanError>,
) -> (u64, u64) {
    let mut directories = vec![root.to_path_buf()];
    let mut size = 0u64;
    let mut count = 0;
    while let Some(directory) = directories.pop() {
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
                directories.push(entry.path());
            } else if file_type.is_file() {
                // On Windows, DirEntry::metadata reuses FindNextFileW data with no extra SMB round-trip.
                match entry.metadata() {
                    Ok(meta) => {
                        size = size.saturating_add(meta.len());
                        count += 1;
                    }
                    Err(error) => {
                        errors.push(scan_error(library_id, Some(id), &entry.path(), error));
                    }
                }
            }
        }
    }
    (size, count)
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

fn epoch_duration(time: SystemTime) -> (bool, Duration) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => (false, duration),
        Err(error) => (true, error.duration()),
    }
}

pub fn format_utc(time: SystemTime) -> String {
    let (before_epoch, duration) = epoch_duration(time);
    let magnitude = i128::from(duration.as_secs());
    let seconds = if before_epoch {
        -magnitude - i128::from(duration.subsec_nanos() != 0)
    } else {
        magnitude
    };
    let day_seconds = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (day_seconds / 3600, day_seconds / 60 % 60, day_seconds % 60);

    // Use 400-year Gregorian cycles starting in March so leap days end the year.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12 + 1;
    let year = era * 400 + year_of_era + i128::from(month < 3);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(id: &str, paths: &[&Path]) -> LibraryConfig {
        LibraryConfig {
            id: id.into(),
            name: format!("库 {id}"),
            paths: paths.iter().map(|path| path.to_path_buf()).collect(),
            scan: Default::default(),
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

    #[test]
    fn s1_scans_multiple_libraries_and_deduplicates_source_aliases() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let first = mkdir(tmp.path(), "first");
        let second = mkdir(tmp.path(), "second");
        let third = mkdir(tmp.path(), "third");
        mkdir(&first, "A");
        mkdir(&second, "B");
        mkdir(&third, "C");
        let alias = second.join("../first");
        let catalog = scan(
            &[
                library("pc", &[&first, &second, &alias]),
                library("indie", &[&third]),
            ],
            &data,
        );
        assert_eq!(catalog.games.len(), 3);
        assert_eq!(
            catalog.libraries,
            [
                LibrarySnapshot {
                    id: "pc".into(),
                    name: "库 pc".into(),
                    game_count: 2,
                    path_count: 3,
                    error_count: 0,
                    total_size_bytes: 0,
                    cover_path: None,
                    cover_digest: [0; 32],
                    preview_covers: Vec::new(),
                },
                LibrarySnapshot {
                    id: "indie".into(),
                    name: "库 indie".into(),
                    game_count: 1,
                    path_count: 1,
                    error_count: 0,
                    total_size_bytes: 0,
                    cover_path: None,
                    cover_digest: [0; 32],
                    preview_covers: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn s2_preserves_distinct_instances_and_unicode_names() {
        let tmp = tempfile::tempdir().unwrap();
        let first = mkdir(tmp.path(), "first");
        let second = mkdir(tmp.path(), "second");
        let name = "游戏 名称 (v1)";
        let a = mkdir(&first, name);
        let b = mkdir(&second, name);
        let catalog = scan(
            &[
                library("pc", &[&first, &second]),
                library("other", &[&first]),
            ],
            &tmp.path().join("data"),
        );
        assert_eq!(catalog.games.len(), 3);
        for (library_id, game_path) in [
            ("pc", a.as_path()),
            ("pc", b.as_path()),
            ("other", a.as_path()),
        ] {
            let record = catalog
                .get_game(&compute_item_id(library_id, game_path))
                .unwrap();
            assert_eq!(record.library_id, library_id);
            assert_eq!(record.folder_name, name);
            assert_eq!(record.root_path, game_path);
        }
        assert!(catalog.get_game("missing").is_none());
    }

    #[test]
    fn s3_item_id_is_stable_and_scoped_to_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let path = mkdir(tmp.path(), "Game");
        let id = compute_item_id("pc", &path);
        let bytes = Sha256::digest(format!("pc\0{}", normalize_path(&path)));
        let expected = format!(
            "{:016x}",
            u64::from_be_bytes(bytes[..8].try_into().unwrap())
        );
        assert_eq!(id, expected);
        assert_eq!(compute_item_id("pc", &tmp.path().join("./Game/")), id);
        assert_ne!(compute_item_id("other", &path), id);
        assert_eq!(
            compute_item_id("pc", Path::new(".")),
            compute_item_id("pc", &std::env::current_dir().unwrap())
        );
        assert_eq!(
            normalize_path(&tmp.path().join("absent/../absent-game/")),
            normalize_path(&tmp.path().join("absent-game"))
        );
        #[cfg(windows)]
        {
            assert_eq!(
                compute_item_id("pc", Path::new(&path.to_string_lossy().replace('\\', "/"))),
                id
            );
            assert_eq!(
                normalize_path(
                    Path::new(r"c:\arcadock-not-present\..\")
                        .join("arcadock-not-present/")
                        .as_path()
                ),
                "C:/arcadock-not-present"
            );
        }
    }

    #[test]
    fn s4_filters_hidden_items_and_top_level_files() {
        let tmp = tempfile::tempdir().unwrap();
        mkdir(tmp.path(), ".hidden");
        mkdir(tmp.path(), "Visible");
        fs::write(tmp.path().join("readme.txt"), "").unwrap();
        let catalog = scan(&[library("pc", &[tmp.path()])], &tmp.path().join("data"));
        assert_eq!(catalog.games.len(), 1);
        assert_eq!(catalog.games[0].folder_name, "Visible");
        assert!(catalog.scan_errors.is_empty());
    }

    #[test]
    fn s5_reports_offline_sources_and_scans_remaining_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("missing");
        let file = tmp.path().join("file");
        fs::write(&file, "").unwrap();
        let source = mkdir(tmp.path(), "source");
        mkdir(&source, "Visible");
        let catalog = scan(
            &[library("pc", &[&missing, &file, &source])],
            &tmp.path().join("data"),
        );
        assert_eq!(catalog.games.len(), 1);
        assert_eq!(catalog.libraries[0].error_count, 2);
        for path in [&missing, &file] {
            assert!(catalog.scan_errors.iter().any(|error| {
                error.path == path.to_string_lossy()
                    && error.library_id == "pc"
                    && error.item_id.is_none()
                    && !error.reason.is_empty()
            }));
        }
    }

    #[test]
    fn s6_uses_folder_name_when_metadata_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = mkdir(tmp.path(), "repo");
        mkdir(&root, "Game (v2)");
        let data = tmp.path().join("data");
        let catalog = scan(&[library("pc", &[&root])], &data);
        let game = &catalog.games[0];
        assert!(!game.has_metadata);
        assert_eq!(game.title, "Game (v2)");
        assert_eq!(game.sort_title, game.title);
        assert_eq!(game.source_kind, SourceKind::Directory);
        assert_eq!(game.launch, LaunchConfig::default());
        assert_eq!(game.steam, SteamConfig::default());
        assert!(game.assets.is_empty());
        assert!(catalog.scan_errors.is_empty());
        assert!(!data.exists());
    }

    #[test]
    fn s7_loads_v1_metadata_and_applies_title_fallbacks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = mkdir(tmp.path(), "repo");
        let data = tmp.path().join("data");
        let game = mkdir(&root, "Game");
        let path = meta_dir(&data, "pc", &game).join("meta.json");
        fs::write(
            &path,
            r#"{
                "schema_version": 1,
                "title": "  ",
                "version": "v1",
                "summary": "summary",
                "launch": {"exe":"bin/Game.exe", "args":"--test", "working_dir":"bin"},
                "steam": {"tags":[" Action ", "", "  ", "Deck"], "proton":{
                    "tool":"proton_experimental", "env":{"LANG":"ja_JP.UTF-8"},
                    "launch_options":"custom %command%"
                }},
                "external_ids": {"steam":"123"},
                "extension": true
            }"#,
        )
        .unwrap();
        let libraries = [library("pc", &[&root])];
        let catalog = scan(&libraries, &data);
        assert!(catalog.scan_errors.is_empty());
        let game = &catalog.games[0];
        assert!(game.has_metadata);
        assert_eq!(game.title, "Game");
        assert_eq!(game.sort_title, "Game");
        assert_eq!(game.version.as_deref(), Some("v1"));
        assert_eq!(game.summary.as_deref(), Some("summary"));
        assert_eq!(game.launch.exe.as_deref(), Some("bin/Game.exe"));
        assert_eq!(game.launch.args, "--test");
        assert_eq!(game.launch.working_dir, "bin");
        assert_eq!(game.steam.tags, ["Action", "Deck"]);
        assert_eq!(
            game.steam.proton.tool.as_deref(),
            Some("proton_experimental")
        );
        assert_eq!(game.steam.proton.env["LANG"], "ja_JP.UTF-8");
        assert_eq!(game.steam.proton.launch_options, "custom %command%");
        assert_eq!(game.external_ids["steam"], "123");

        fs::write(
            path,
            r#"{"schema_version":1, "title":"Display", "sort_title":"  "}"#,
        )
        .unwrap();
        let catalog = scan(&libraries, &data);
        assert!(catalog.games[0].has_metadata);
        assert_eq!(catalog.games[0].sort_title, "Display");
    }

    #[test]
    fn s8_reports_bad_metadata_but_keeps_games_and_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let root = mkdir(tmp.path(), "repo");
        let data = tmp.path().join("data");
        for (name, invalid_json) in [
            ("Corrupt", Some("{")),
            ("Version", Some(r#"{"schema_version":2,"title":"Ignored"}"#)),
            ("MissingVersion", Some(r#"{"title":"Ignored"}"#)),
            ("IOError", None),
        ] {
            let game = mkdir(&root, name);
            let metadata = meta_dir(&data, "pc", &game);
            if let Some(contents) = invalid_json {
                fs::write(metadata.join("meta.json"), contents).unwrap();
            } else {
                mkdir(&metadata, "meta.json");
            }
            fs::write(mkdir(&metadata, "assets").join("hero.png"), "").unwrap();
        }
        let catalog = scan(&[library("pc", &[&root])], &data);
        assert_eq!(catalog.games.len(), 4);
        assert_eq!(catalog.libraries[0].error_count, 4);
        for game in &catalog.games {
            assert!(!game.has_metadata);
            assert_eq!(game.title, game.folder_name);
            assert_eq!(game.sort_title, game.title);
            assert!(game.assets.contains_key(&AssetSlot::Hero));
            assert!(catalog.scan_errors.iter().any(|error| {
                error.library_id == "pc"
                    && error.item_id.as_deref() == Some(game.id.as_str())
                    && error.path.ends_with("meta.json")
                    && !error.reason.is_empty()
            }));
        }
    }

    #[test]
    fn s9_discovers_all_asset_slots_in_extension_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = mkdir(tmp.path(), "repo");
        let data = tmp.path().join("data");
        let game = mkdir(&root, "Game");
        let assets = mkdir(&meta_dir(&data, "pc", &game), "assets");
        for file in [
            "cover_p.png",
            "cover_p.webp",
            "cover_p.jpg",
            "cover_wide.webp",
            "cover_wide.jpg",
            "hero.jpg",
            "hero.jpeg",
            "logo.jpeg",
            "icon.png",
            "background.png",
        ] {
            fs::write(assets.join(file), "").unwrap();
        }
        mkdir(&assets, "logo.png");
        let catalog = scan(&[library("pc", &[&root])], &data);
        let slots = &catalog.games[0].assets;
        assert_eq!(slots.len(), AssetSlot::ALL.len());
        assert_eq!(AssetSlot::parse("background"), None);
        for (slot, ext) in AssetSlot::ALL
            .into_iter()
            .zip(["png", "webp", "jpg", "jpeg", "png"])
        {
            assert_eq!(AssetSlot::parse(slot.as_str()), Some(slot));
            assert_eq!(
                slots[&slot],
                assets.join(format!("{}.{ext}", slot.as_str()))
            );
        }
    }

    #[test]
    fn s10_counts_regular_files_in_nested_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = mkdir(tmp.path(), "repo");
        let game = mkdir(&root, "Game");
        let leaf = mkdir(&game, "sub/deep");
        fs::write(game.join("file"), [1, 2]).unwrap();
        fs::write(leaf.join("file"), [3, 4, 5]).unwrap();
        fs::write(leaf.join(".empty"), []).unwrap();
        mkdir(&game, "empty-dir");
        let catalog = scan(&[library("pc", &[&root])], &tmp.path().join("data"));
        assert_eq!(catalog.games[0].file_count, 3);
        assert_eq!(catalog.games[0].size_bytes, 5);
        assert!(catalog.scan_errors.is_empty());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn s11_skips_symlinks_to_files_directories_and_cycles() {
        #[cfg(unix)]
        use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
        #[cfg(windows)]
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let tmp = tempfile::tempdir().unwrap();
        let root = mkdir(tmp.path(), "repo");
        let outside = mkdir(tmp.path(), "outside");
        let outside_file = outside.join("large");
        fs::write(&outside_file, [1; 100]).unwrap();
        let game = mkdir(&root, "Game");
        fs::write(game.join("real"), [1; 3]).unwrap();
        let data = tmp.path().join("data");
        let assets = mkdir(&meta_dir(&data, "pc", &game), "assets");
        for result in [
            symlink_dir(&outside, root.join("linked_game")),
            symlink_dir(&outside, game.join("linked_dir")),
            symlink_dir(&game, game.join("cycle")),
            symlink_file(&outside_file, game.join("linked_file")),
            symlink_file(&outside_file, assets.join("cover_p.png")),
        ] {
            if let Err(error) = result {
                // Windows requires Developer Mode or symlink privileges.
                if cfg!(windows)
                    && (error.raw_os_error() == Some(1314)
                        || error.kind() == io::ErrorKind::PermissionDenied)
                {
                    eprintln!("skipping symlink assertions: {error}");
                    return;
                }
                panic!("could not create symlink: {error}");
            }
        }
        let catalog = scan(&[library("pc", &[&root])], &data);
        assert_eq!(catalog.games.len(), 1);
        assert_eq!(catalog.games[0].file_count, 1);
        assert_eq!(catalog.games[0].size_bytes, 3);
        assert!(catalog.games[0].assets.is_empty());
        assert!(catalog.scan_errors.is_empty());
    }

    #[test]
    fn s12_sorts_games_and_hashes_content_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = mkdir(tmp.path(), "repo");
        let other = mkdir(tmp.path(), "other");
        let lower = mkdir(&root, "a");
        let capital = mkdir(&root, "A-capital");
        let another = mkdir(&root, "A-another");
        mkdir(&root, "B");
        let meta_path = meta_dir(&data, "pc", &capital).join("meta.json");
        let metadata = r#"{"schema_version":1,"sort_title":"A","summary":"old"}"#;
        fs::write(&meta_path, metadata).unwrap();
        fs::write(
            meta_dir(&data, "pc", &another).join("meta.json"),
            r#"{"schema_version":1,"sort_title":"A"}"#,
        )
        .unwrap();
        mkdir(&other, "A");
        let libraries = [library("pc", &[&root]), library("other", &[&other])];
        let initial = scan(&libraries, &data);
        assert_eq!(initial.etag, scan(&libraries, &data).etag);
        let hash = initial
            .etag
            .strip_prefix("\"catalog-5-")
            .unwrap()
            .strip_suffix('"')
            .unwrap();
        assert_eq!(hash.len(), 16);
        assert!(hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        assert_eq!(
            initial
                .games
                .iter()
                .map(|g| (g.sort_title.as_str(), g.library_id.as_str()))
                .collect::<Vec<_>>(),
            [
                ("A", "other"),
                ("A", "pc"),
                ("A", "pc"),
                ("a", "pc"),
                ("B", "pc")
            ]
        );
        assert!(initial.games[1].id < initial.games[2].id);
        assert_eq!(
            initial.get_game(&initial.games[3].id).unwrap().root_path,
            lower
        );

        fs::write(&meta_path, metadata.replace("old", "new")).unwrap();
        let edited = scan(&libraries, &data).etag;
        assert_ne!(edited, initial.etag);
        let cover = mkdir(&meta_dir(&data, "pc", &lower), "assets").join("cover_p.png");
        fs::write(&cover, [1]).unwrap();
        let added = scan(&libraries, &data).etag;
        assert_ne!(added, edited);
        let file = fs::OpenOptions::new().write(true).open(&cover).unwrap();
        let mtime = file.metadata().unwrap().modified().unwrap();
        file.set_modified(mtime + Duration::from_secs(2)).unwrap();
        drop(file);
        let modified = scan(&libraries, &data).etag;
        assert_ne!(modified, added);
        fs::write(cover, [1, 2]).unwrap();
        let resized = scan(&libraries, &data).etag;
        assert_ne!(resized, modified);
        mkdir(&root, "New");
        let more_games = scan(&libraries, &data).etag;
        assert_ne!(more_games, resized);
        let mut libraries = libraries;
        libraries[0].name.push('!');
        let renamed_library = scan(&libraries, &data).etag;
        assert_ne!(renamed_library, more_games);
        fs::write(meta_path, "{").unwrap();
        assert_ne!(scan(&libraries, &data).etag, renamed_library);

        assert_eq!(
            format_utc(UNIX_EPOCH + Duration::from_secs(1_797_293_700)),
            "2026-12-15T00:15:00Z"
        );
        assert_eq!(
            format_utc(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(
            format_utc(UNIX_EPOCH - Duration::from_millis(1)),
            "1969-12-31T23:59:59Z"
        );
    }

    #[test]
    fn library_snapshot_computes_total_size_and_preview_cover_priority() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = mkdir(tmp.path(), "repo");
        for (name, size, files) in [
            ("G1", 10, &["cover_p.png", "hero.png", "cover_wide.jpg"][..]),
            ("G2", 20, &["cover_p.png", "hero.webp"][..]),
            ("G3", 30, &["cover_p.jpg"][..]),
            ("G4", 40, &["cover_wide.png"][..]),
            ("G5", 50, &["cover_p.png"][..]),
            ("G6", 60, &[]),
        ] {
            let game = mkdir(&root, name);
            fs::write(game.join("data.bin"), vec![0u8; size]).unwrap();
            if !files.is_empty() {
                let assets = mkdir(&meta_dir(&data, "pc", &game), "assets");
                for file in files {
                    fs::write(assets.join(file), b"img").unwrap();
                }
            }
        }
        let mut catalog = scan(&[library("pc", &[&root])], &data);
        let lib = &catalog.libraries[0];
        assert_eq!(lib.total_size_bytes, 210);
        assert_eq!(lib.cover_url(), None);
        let expected_urls: Vec<String> = [
            ("G1", "cover_wide"),
            ("G2", "hero"),
            ("G3", "cover_p"),
            ("G4", "cover_wide"),
        ]
        .into_iter()
        .map(|(name, slot)| {
            format!(
                "/api/v1/games/{}/assets/{slot}",
                compute_item_id("pc", &root.join(name))
            )
        })
        .collect();
        assert_eq!(lib.preview_covers, expected_urls);

        // Reloading game meta updates preview_covers dynamically.
        let g1_id = compute_item_id("pc", &root.join("G1"));
        fs::remove_file(data.join("meta").join(&g1_id).join("assets/cover_wide.jpg")).unwrap();
        let mut g1 = catalog.get_game(&g1_id).unwrap().clone();
        let mut errs = Vec::new();
        read_game_meta(&mut g1, &data, &mut errs);
        catalog.reload_game_meta(g1, errs);
        assert_eq!(
            catalog.libraries[0].preview_covers[0],
            format!("/api/v1/games/{g1_id}/assets/hero")
        );
    }

    #[test]
    fn library_cover_read_and_single_library_replace_update_etag() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let pc = mkdir(tmp.path(), "pc");
        let indie = mkdir(tmp.path(), "indie");
        mkdir(&pc, "Alpha");
        mkdir(&indie, "Beta");

        let mut catalog = scan(&[library("pc", &[&pc]), library("indie", &[&indie])], &data);
        let initial_etag = catalog.etag.clone();

        let lib_cover_dir = mkdir(&data.join("libraries"), "pc");
        let cover_path = lib_cover_dir.join("cover.png");
        fs::write(&cover_path, b"\x89PNG\r\n\x1a\ncover-v1").unwrap();
        let (found, digest_v1) = read_library_cover(&data, "pc");
        assert_eq!(found.as_deref(), Some(cover_path.as_path()));
        let snap = catalog
            .reload_library_cover("pc", found, digest_v1)
            .unwrap();
        let url_v1 = snap.cover_url().unwrap();
        assert!(url_v1.starts_with("/api/v1/libraries/pc/cover?v="));
        let etag_v1 = catalog.etag.clone();
        assert_ne!(etag_v1, initial_etag);

        fs::write(&cover_path, b"\x89PNG\r\n\x1a\ncover-v2").unwrap();
        let (found2, digest_v2) = read_library_cover(&data, "pc");
        assert_ne!(digest_v1, digest_v2);
        let url_v2 = catalog
            .reload_library_cover("pc", found2, digest_v2)
            .unwrap()
            .cover_url()
            .unwrap();
        assert_ne!(url_v1, url_v2);
        assert_ne!(catalog.etag, etag_v1);

        // Single library scan + replace leaves the other library intact.
        let added = mkdir(&pc, "Gamma");
        fs::write(added.join("bin"), [1u8; 42]).unwrap();
        let (pc_snap, pc_games, pc_errors) = scan_single_library(&library("pc", &[&pc]), &data);
        assert_eq!(pc_snap.game_count, 2);
        assert_eq!(pc_snap.total_size_bytes, 42);
        catalog.replace_library(
            "pc",
            pc_snap,
            pc_games,
            pc_errors,
            "2026-12-20T00:00:00Z".into(),
            12,
        );
        assert_eq!(catalog.games.len(), 3);
        assert_eq!(catalog.libraries[0].game_count, 2);
        assert_eq!(catalog.libraries[1].game_count, 1);
        assert_eq!(catalog.duration_ms, 12);
        assert_eq!(catalog.scanned_at, "2026-12-20T00:00:00Z");
        for (i, game) in catalog.games.iter().enumerate() {
            assert_eq!(catalog.games_by_id[&game.id], i);
        }
    }
}
