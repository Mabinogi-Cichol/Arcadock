use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{LibraryConfig, ScanConfig, ScanMode};
use crate::db::{StoredGame, StoredGameComponent, StoredGameMetadata, StoredLibrary};

// Keep the existing import path for plugin modules.
pub(crate) use crate::util::format_utc;
use crate::util::hex_encode;

#[derive(Debug, Clone)]
pub struct Catalog {
    pub libraries: Vec<LibrarySnapshot>,
    pub games: Vec<GameRecord>,
    pub games_by_id: HashMap<String, usize>,
    pub scanned_at: String,
    pub duration_ms: u64,
    pub etag: String,
    game_fingerprint: [u8; 32],
    index_fingerprint: [u8; 32],
    error_fingerprint: u128,
    pub scan_errors: Vec<ScanError>,
    pub source_paths: Vec<PathBuf>,
    scan_times: BTreeMap<String, (String, u64)>,
}

impl Catalog {
    pub fn get_library(&self, key: &str) -> Option<&LibrarySnapshot> {
        self.libraries
            .iter()
            .find(|library| library.id == key)
            .or_else(|| self.libraries.iter().find(|library| library.slug == key))
    }

    pub fn get_game(&self, id: &str) -> Option<&GameRecord> {
        self.games_by_id.get(id).map(|&index| &self.games[index])
    }

    pub fn reload_game_meta(
        &mut self,
        game: GameRecord,
        mut errors: Vec<ScanError>,
    ) -> &GameRecord {
        let old = self.games_by_id[&game.id];
        errors.sort_unstable();
        let errors_changed = self
            .scan_errors
            .iter()
            .filter(|error| error.item_id.as_deref() == Some(&game.id))
            .ne(errors.iter());
        if self.games[old] == game && !errors_changed {
            return &self.games[old];
        }

        toggle_game_fingerprint(&mut self.game_fingerprint, &self.games[old]);
        toggle_game_fingerprint(&mut self.game_fingerprint, &game);

        let old_cover = preview_cover_slot(&self.games[old]);
        let new_cover = preview_cover_slot(&game);
        let same_sort_title = self.games[old].sort_title == game.sort_title;
        let index = if same_sort_title {
            self.games[old] = game;
            old
        } else {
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
            index
        };
        let preview_changed = old_cover != new_cover || (new_cover.is_some() && index != old);
        if preview_changed || errors_changed {
            let (position, library) = self
                .libraries
                .iter_mut()
                .enumerate()
                .find(|(_, library)| library.id == self.games[index].library_id)
                .expect("indexed game belongs to a library");
            toggle_library_fingerprint(&mut self.index_fingerprint, position, library);
            if preview_changed {
                library.preview_covers = compute_preview_covers(&self.games, &library.id);
            }
            if errors_changed {
                let game_id = &self.games[index].id;
                self.scan_errors.retain(|error| {
                    if error.item_id.as_deref() == Some(game_id) {
                        self.error_fingerprint =
                            self.error_fingerprint.wrapping_sub(hash_scan_error(error));
                        false
                    } else {
                        true
                    }
                });
                for error in &errors {
                    self.error_fingerprint =
                        self.error_fingerprint.wrapping_add(hash_scan_error(error));
                }
                self.scan_errors.extend(errors);
                self.scan_errors.sort_unstable();
                library.error_count = self
                    .scan_errors
                    .iter()
                    .filter(|error| error.library_id == library.id)
                    .count();
            }
            toggle_library_fingerprint(&mut self.index_fingerprint, position, library);
        }
        self.refresh_etag();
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
        self.scan_times
            .insert(library_id.to_owned(), (scanned_at, duration_ms));
        self.refresh_scan_time();
        self.recompute_etag();
    }

    pub fn remove_library(&mut self, library_id: &str, source_paths: Vec<PathBuf>) -> bool {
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
        self.scan_times.remove(library_id);
        self.refresh_scan_time();
        self.recompute_etag();
        true
    }

    pub fn configure_library(
        &mut self,
        snapshot: LibrarySnapshot,
        source_paths: Vec<PathBuf>,
        needs_scan: bool,
    ) {
        if needs_scan {
            self.scan_times.remove(&snapshot.id);
            self.refresh_scan_time();
        }
        if let Some(existing) = self.libraries.iter_mut().find(|lib| lib.id == snapshot.id) {
            existing.name = snapshot.name;
            existing.slug = snapshot.slug;
            existing.path_count = snapshot.path_count;
        } else {
            self.libraries.push(snapshot);
        }
        self.source_paths = source_paths;
        self.recompute_etag();
    }

    fn refresh_scan_time(&mut self) {
        if let Some((scanned_at, duration_ms)) = self.scan_times.values().max() {
            self.scanned_at.clone_from(scanned_at);
            self.duration_ms = *duration_ms;
        } else {
            self.scanned_at = format_utc(UNIX_EPOCH);
            self.duration_ms = 0;
        }
    }

    pub fn titled_scan_errors<'a>(&'a self, errors: &'a [ScanError]) -> impl Serialize + 'a {
        #[derive(Serialize)]
        struct TitledScanError<'a> {
            #[serde(flatten)]
            error: &'a ScanError,
            #[serde(skip_serializing_if = "Option::is_none")]
            item_title: Option<&'a str>,
        }

        errors
            .iter()
            .map(|error| TitledScanError {
                error,
                item_title: error
                    .item_id
                    .as_deref()
                    .and_then(|id| self.get_game(id))
                    .map(|game| game.title.as_str())
                    .or_else(|| {
                        Path::new(&error.path)
                            .file_name()
                            .and_then(|name| name.to_str())
                    }),
            })
            .collect::<Vec<_>>()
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
        self.game_fingerprint = [0; 32];
        for game in &self.games {
            toggle_game_fingerprint(&mut self.game_fingerprint, game);
        }
        let mut sources = Sha256::new();
        for source in &self.source_paths {
            hash_json(&mut sources, &source.as_os_str().as_encoded_bytes());
        }
        self.index_fingerprint = sources.finalize().into();
        for (position, library) in self.libraries.iter().enumerate() {
            toggle_library_fingerprint(&mut self.index_fingerprint, position, library);
        }
        self.error_fingerprint = self
            .scan_errors
            .iter()
            .fold(0u128, |sum, error| sum.wrapping_add(hash_scan_error(error)));
        self.refresh_etag();
    }

    fn refresh_etag(&mut self) {
        let mut digest = Sha256::new();
        digest.update(self.game_fingerprint);
        digest.update(self.index_fingerprint);
        digest.update(self.error_fingerprint.to_le_bytes());
        self.etag = format!(
            "\"catalog-{}-{}\"",
            self.games.len(),
            short_hex(&digest.finalize())
        );
    }
}

// Each game hash includes its unique ID. XOR lets an update remove the old
// contribution and add the new one while matching a full scan of the same state.
fn toggle_game_fingerprint(fingerprint: &mut [u8; 32], game: &GameRecord) {
    let mut digest = Sha256::new();
    hash_game(&mut digest, game);
    toggle_fingerprint(fingerprint, digest);
}

fn toggle_library_fingerprint(
    fingerprint: &mut [u8; 32],
    position: usize,
    library: &LibrarySnapshot,
) {
    let mut digest = Sha256::new();
    hash_json(&mut digest, &(position, library));
    digest.update(library.cover_digest);
    toggle_fingerprint(fingerprint, digest);
}

fn hash_scan_error(error: &ScanError) -> u128 {
    let mut digest = Sha256::new();
    hash_json(&mut digest, error);
    // Addition preserves duplicate errors and allows removing each occurrence.
    u128::from_le_bytes(digest.finalize()[..16].try_into().unwrap())
}

fn toggle_fingerprint(fingerprint: &mut [u8; 32], digest: Sha256) {
    for (accumulated, byte) in fingerprint.iter_mut().zip(digest.finalize()) {
        *accumulated ^= byte;
    }
}

fn hash_game(digest: &mut Sha256, game: &GameRecord) {
    hash_json(
        digest,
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
    hash_json(
        digest,
        &(
            &game.category_path,
            &game.components,
            &game.tags,
            &game.details,
        ),
    );
    digest.update(game.asset_digest);
    hash_json(digest, &game.root_path.as_os_str().as_encoded_bytes());
    for component in &game.components {
        hash_json(digest, &component.root_path.as_os_str().as_encoded_bytes());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibrarySnapshot {
    pub id: String,
    pub slug: String,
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
    pub fn new(library: &LibraryConfig, data_dir: &Path) -> Self {
        let (cover_path, cover_digest) = read_library_cover(data_dir, &library.id);
        Self {
            id: library.id.clone(),
            slug: library.slug().to_owned(),
            name: library.name.clone(),
            game_count: 0,
            path_count: library.paths.len(),
            error_count: 0,
            total_size_bytes: 0,
            cover_path,
            cover_digest,
            preview_covers: Vec::new(),
        }
    }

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
    pub const EXTENSIONS: [&str; 7] = ["png", "webp", "jpg", "jpeg", "ico", "gif", "avif"];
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRecord {
    pub id: String,
    pub library_id: String,
    pub folder_name: String,
    pub category_path: Vec<String>,
    pub components: Vec<GameComponent>,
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
    pub tags: Vec<String>,
    pub details: GameMetadataFields,
    pub external_ids: BTreeMap<String, String>,
    pub assets: BTreeMap<AssetSlot, PathBuf>,
    asset_digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameComponent {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip)]
    pub root_path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanPreviewItem {
    #[serde(skip)]
    pub root_path: PathBuf,
    pub relative_path: String,
    pub folder_name: String,
    pub category_path: Vec<String>,
    pub matched_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanPreviewResult {
    pub total_games: usize,
    pub ignored_count: usize,
    pub truncated: bool,
    pub duration_ms: u64,
    pub items: Vec<ScanPreviewItem>,
    pub errors: Vec<ScanError>,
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
    pub proton: ProtonConfig,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct SteamMetadata {
    #[serde(flatten)]
    pub(crate) config: SteamConfig,
    pub(crate) tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct GameMetadataFields {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub developers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publishers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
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
    pub(crate) schema_version: u32,
    pub(crate) title: Option<String>,
    pub(crate) sort_title: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) summary: Option<String>,
    #[serde(default)]
    pub launch: LaunchConfig,
    #[serde(default)]
    pub(crate) steam: SteamMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tags: Option<Vec<String>>,
    #[serde(flatten)]
    pub(crate) details: GameMetadataFields,
    #[serde(default)]
    pub(crate) external_ids: BTreeMap<String, String>,
}

impl RawMetaFile {
    pub(crate) fn promote_tags(&mut self) -> &mut Vec<String> {
        self.tags
            .get_or_insert_with(|| std::mem::take(&mut self.steam.tags))
    }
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
    hex_encode(&digest[..8])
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

fn preview_cover_slot(game: &GameRecord) -> Option<AssetSlot> {
    [AssetSlot::CoverWide, AssetSlot::Hero, AssetSlot::CoverP]
        .into_iter()
        .find(|slot| game.assets.contains_key(slot))
}

fn compute_preview_covers(games: &[GameRecord], library_id: &str) -> Vec<String> {
    games
        .iter()
        .filter(|game| game.library_id == library_id)
        .filter_map(|game| {
            preview_cover_slot(game)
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

// The preview endpoint is wired in the API phase.
pub fn preview_library_scan(
    paths: &[PathBuf],
    scan: &ScanConfig,
    limit: usize,
) -> ScanPreviewResult {
    let start = Instant::now();
    let mut items = Vec::new();
    let discovery = discover_games(paths, scan, "", |found| {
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

pub(crate) fn hash_name(name: &str) -> bool {
    matches!(name.len(), 32 | 40 | 64) && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn inspect_scan(library: &LibraryConfig, limit: usize) -> serde_json::Value {
    let start = Instant::now();
    let preview = preview_library_scan(&library.paths, &library.scan, usize::MAX);
    let mut errors = preview.errors;
    let mut component_counts = BTreeMap::new();
    let mut suspects = BTreeMap::from([("package_name", 0), ("numeric", 0), ("hash", 0)]);
    let mut items = Vec::new();
    let component_layout =
        library.scan.use_standard_package_layout || !library.scan.component_subdirs.is_empty();
    for (index, item) in preview.items.into_iter().enumerate() {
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
        if index < limit {
            let id = compute_item_id(&library.id, &item.root_path);
            let (_, file_count, components) =
                measure_directory(&item.root_path, library, &id, &mut errors);
            for component in &components {
                count_component(component.kind.as_deref());
            }
            items.push(serde_json::json!({
                "folder_name": item.folder_name,
                "category_path": item.category_path,
                "root_path": item.root_path,
                "matched_by": item.matched_by,
                "components": components,
                "file_count": file_count,
            }));
        } else if component_layout {
            let id = compute_item_id(&library.id, &item.root_path);
            for entry in read_entries(&item.root_path, &library.id, Some(&id), &mut errors) {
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
                    Err(error) => {
                        errors.push(scan_error(&library.id, Some(&id), &item.root_path, error))
                    }
                }
            }
        }
    }
    errors.sort_unstable();
    serde_json::json!({
        "library": library.id,
        "use_standard_package_layout": library.scan.use_standard_package_layout,
        "total": preview.total_games,
        "ignored_count": preview.ignored_count,
        "duration_ms": start.elapsed().as_millis(),
        "component_counts": component_counts,
        "suspect_counts": suspects,
        "truncated": preview.total_games > items.len(),
        "items": items,
        "scan_errors": errors,
    })
}

struct DiscoveredGame {
    id: String,
    item: ScanPreviewItem,
}

struct Discovery<'a> {
    scan: &'a ScanConfig,
    library_id: &'a str,
    seen_ids: HashSet<String>,
    ignored_count: usize,
    errors: Vec<ScanError>,
}

#[derive(Default)]
struct DirectoryContents {
    directories: Vec<PathBuf>,
    files: Vec<String>,
    ignored: bool,
    forced_game: bool,
}

enum DirectoryMatch {
    Ignore,
    Game(String),
    Category { allow_wrapper: bool },
}

fn discover_games<'a>(
    paths: &[PathBuf],
    scan: &'a ScanConfig,
    library_id: &'a str,
    mut emit: impl FnMut(DiscoveredGame),
) -> Discovery<'a> {
    let mut discovery = Discovery {
        scan,
        library_id,
        seen_ids: HashSet::new(),
        ignored_count: 0,
        errors: Vec::new(),
    };
    let mut category = Vec::new();
    for source in paths {
        if let Some(contents) = discovery.inspect(source, false) {
            for path in contents.directories {
                discovery.visit(path, &mut category, None, &mut emit);
            }
        }
    }
    discovery
}

impl Discovery<'_> {
    fn inspect(&mut self, path: &Path, candidate: bool) -> Option<DirectoryContents> {
        let mut contents = DirectoryContents::default();
        let collect_payloads = self.scan.mode == ScanMode::Auto;
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => {
                self.errors
                    .push(scan_error(self.library_id, None, path, error));
                return None;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.errors
                        .push(scan_error(self.library_id, None, path, error));
                    continue;
                }
            };
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => contents.directories.push(entry.path()),
                Ok(kind) if candidate => {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    let marker = matches!(name.as_ref(), ".arcadock-ignore" | ".arcadock-game");
                    if marker && (kind.is_file() || (kind.is_symlink() && entry.path().is_file())) {
                        contents.ignored |= name == ".arcadock-ignore";
                        contents.forced_game |= name == ".arcadock-game";
                    } else if collect_payloads && kind.is_file() {
                        contents.files.push(name.to_lowercase());
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    self.errors
                        .push(scan_error(self.library_id, None, &entry.path(), error))
                }
            }
        }
        contents.directories.sort_unstable();
        contents.files.sort_unstable();
        Some(contents)
    }

    fn visit(
        &mut self,
        path: PathBuf,
        category: &mut Vec<String>,
        inspected: Option<DirectoryContents>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        let folder_name = directory_name(&path);
        let relative_path = relative_name(category, &folder_name);
        let name = folder_name.to_lowercase();
        let relative = relative_path.to_lowercase();
        if self.is_excluded(&name, &relative) {
            self.ignored_count += 1;
            return;
        }
        let Some(contents) = inspected.or_else(|| self.inspect(&path, true)) else {
            return;
        };
        let depth = category.len() + 1;
        let mut decision = classify_directory(self.scan, &relative, depth, &contents);
        let mut probed = None;
        if matches!(
            decision,
            DirectoryMatch::Category {
                allow_wrapper: true
            }
        ) && !contents.files.iter().any(|file| is_payload(file))
        {
            let children = contents.directories.iter().filter(|child| {
                let name = directory_name(child).to_lowercase();
                !self.is_excluded(&name, &format!("{relative}/{name}"))
            });
            if children
                .clone()
                .any(|child| same_game_name(&name, &directory_name(child).to_lowercase()))
            {
                let mut children = children.peekable();
                let first = children.next().expect("matching child exists");
                // Probe only the possible wrapper child. Sibling markers need no directory listing.
                let child = if children.peek().is_none() {
                    Some(first)
                } else {
                    let mut visible = std::iter::once(first)
                        .chain(children)
                        .filter(|child| !child.join(".arcadock-ignore").is_file());
                    visible.next().filter(|_| visible.next().is_none())
                };
                if let Some(child) = child {
                    let child_name = directory_name(child).to_lowercase();
                    if same_game_name(&name, &child_name) {
                        let child_contents = self.inspect(child, true);
                        if child_contents.as_ref().is_some_and(|contents| {
                            matches!(
                                classify_directory(
                                    self.scan,
                                    &format!("{relative}/{child_name}"),
                                    depth + 1,
                                    contents
                                ),
                                DirectoryMatch::Game(_)
                            )
                        }) {
                            decision = DirectoryMatch::Game("wrapped_same_name".into());
                        }
                        probed = Some((child.clone(), child_contents));
                    }
                }
            }
        }

        match decision {
            DirectoryMatch::Ignore => self.ignored_count += 1,
            DirectoryMatch::Game(matched_by) => {
                let id = compute_item_id(self.library_id, &path);
                if self.seen_ids.insert(id.clone()) {
                    emit(DiscoveredGame {
                        id,
                        item: ScanPreviewItem {
                            root_path: path,
                            relative_path,
                            folder_name,
                            category_path: category.clone(),
                            matched_by,
                        },
                    });
                } else {
                    tracing::warn!(library_id = self.library_id, item_id = %id, path = %path.display(), "duplicate game directory");
                }
            }
            DirectoryMatch::Category { .. } => {
                category.push(folder_name);
                for child in contents.directories {
                    if probed.as_ref().is_some_and(|(path, _)| *path == child) {
                        if let Some((_, Some(child_contents))) = probed.take() {
                            self.visit(child, category, Some(child_contents), emit);
                        }
                    } else {
                        self.visit(child, category, None, emit);
                    }
                }
                category.pop();
            }
        }
    }

    fn is_excluded(&self, name: &str, relative: &str) -> bool {
        name.starts_with('.')
            || matches!(
                name,
                "@eadir" | "#recycle" | "$recycle.bin" | "system volume information" | "__macosx"
            )
            || self.scan.exclude_patterns.iter().any(|pattern| {
                let pattern = pattern.replace('\\', "/").to_lowercase();
                glob_matches(&pattern, name) || glob_matches(&pattern, relative)
            })
    }
}

fn directory_name(path: &Path) -> String {
    path.file_name()
        .expect("directory entry has a name")
        .to_string_lossy()
        .into_owned()
}

fn relative_name(category: &[String], name: &str) -> String {
    if category.is_empty() {
        name.to_owned()
    } else {
        format!("{}/{name}", category.join("/"))
    }
}

fn anchored(paths: &[String], relative: &str) -> bool {
    paths.iter().any(|path| {
        path.trim()
            .replace('\\', "/")
            .to_lowercase()
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .eq(relative.split('/'))
    })
}

fn glob_matches(pattern: &str, value: &str) -> bool {
    let mut pattern = pattern.chars();
    let mut value = value.chars();
    let mut star = None;
    while !value.as_str().is_empty() {
        let next = value.clone().next();
        match pattern.next() {
            Some('*') => star = Some((pattern.clone(), value.clone())),
            Some(ch) if ch == '?' || Some(ch) == next => {
                value.next();
            }
            _ => {
                let Some((restart, skipped)) = &mut star else {
                    return false;
                };
                skipped.next();
                pattern = restart.clone();
                value = skipped.clone();
            }
        }
    }
    pattern.all(|ch| ch == '*')
}

fn same_game_name(parent: &str, child: &str) -> bool {
    fn normalize(name: &str) -> String {
        name.chars().filter(|ch| ch.is_alphanumeric()).collect()
    }
    let parent = normalize(parent);
    let child = normalize(child);
    let (shorter, longer) = if parent.len() <= child.len() {
        (&parent, &child)
    } else {
        (&child, &parent)
    };
    let min_prefix_length = if shorter.is_ascii() { 4 } else { 3 };
    !shorter.is_empty()
        && (parent == child
            || (shorter.chars().take(min_prefix_length).count() == min_prefix_length
                && longer.starts_with(shorter.as_str())))
}

fn classify_directory(
    scan: &ScanConfig,
    relative: &str,
    depth: usize,
    contents: &DirectoryContents,
) -> DirectoryMatch {
    use DirectoryMatch::{Category, Game, Ignore};

    if contents.ignored {
        return Ignore;
    }
    match scan.mode {
        ScanMode::Flat => return Game("flat".into()),
        ScanMode::FixedDepth => {
            let fixed = scan.depth.expect("validated fixed_depth");
            return if depth == usize::from(fixed) {
                Game(format!("fixed_depth:{fixed}"))
            } else {
                Category {
                    allow_wrapper: false,
                }
            };
        }
        ScanMode::Auto => {}
    }
    if anchored(&scan.force_game_paths, relative) {
        return Game("force_game_path".into());
    }
    if contents.forced_game {
        return Game("marker_file".into());
    }
    let at_max_depth = depth == usize::from(scan.max_depth);
    if anchored(&scan.force_category_paths, relative) {
        return if at_max_depth {
            Ignore
        } else {
            Category {
                allow_wrapper: false,
            }
        };
    }

    let names: Vec<_> = contents
        .directories
        .iter()
        .map(|path| directory_name(path).to_lowercase())
        .collect();
    let has_dir = |name: &str| names.iter().any(|dir| dir == name);
    let payloads = || contents.files.iter().filter(|file| is_payload(file));
    let engine = if let Some(name) = names
        .iter()
        .find(|name| name.len() > 5 && name.ends_with("_data"))
    {
        Some(name.as_str())
    } else if has_dir("engine") && has_dir("binaries") {
        Some("engine")
    } else if has_dir("ps3_game") {
        Some("ps3_game")
    } else if has_dir("www")
        && (names.len() == 1 || payloads().any(|file| extension(file) == "exe"))
    {
        Some("www")
    } else if ["content", "data", "engine", "archive", "assets"]
        .into_iter()
        .any(has_dir)
    {
        ["bin", "binaries", "x64", "x86", "win64", "win32"]
            .into_iter()
            .find(|name| has_dir(name))
    } else {
        None
    };
    if let Some(name) = engine {
        return Game(format!("engine_dir:{name}"));
    }
    if let Some(name) = names
        .iter()
        .find(|name| component_kind(scan, name).is_some())
    {
        return Game(format!("component_dir:{name}"));
    }
    if let Some(ext) = payloads().map(|file| extension(file)).find(|ext| {
        // An archive at a category level may be a tool shared by its children.
        if !names.is_empty() && matches!(*ext, "7z" | "zip") {
            return false;
        }
        matches!(
            *ext,
            "exe"
                | "bat"
                | "cmd"
                | "sh"
                | "appimage"
                | "iso"
                | "mdf"
                | "mds"
                | "cue"
                | "chd"
                | "rvz"
                | "rar"
                | "7z"
                | "zip"
                | "nsp"
                | "xci"
                | "nsz"
                | "cia"
                | "3ds"
                | "nds"
                | "gba"
                | "sfc"
                | "smc"
                | "nes"
                | "pbp"
                | "wbfs"
                | "pak"
                | "pck"
                | "xp3"
                | "arc"
                | "ald"
                | "ain"
                | "rpa"
                | "rgss3a"
        )
    }) {
        return Game(format!("file_ext:{ext}"));
    }
    if names.is_empty() {
        return if payloads().next().is_some() {
            Game("leaf_dir".into())
        } else {
            Ignore
        };
    }
    if at_max_depth {
        return Game("max_depth".into());
    }
    Category {
        allow_wrapper: true,
    }
}

fn standard_component_kind(name: &str) -> Option<&'static str> {
    const STANDARD: &[&str] = &[
        "base",
        "dlc",
        "patch",
        "update",
        "translation",
        "mod",
        "hack",
        "archive",
        "extras",
        "manual",
        "soundtrack",
        "ost",
    ];
    STANDARD.iter().copied().find(|slot| *slot == name)
}

fn component_kind(scan: &ScanConfig, name: &str) -> Option<Option<&'static str>> {
    if scan.use_standard_package_layout {
        if let Some(slot) = standard_component_kind(name) {
            return Some(Some(slot));
        }
    }
    scan.component_subdirs
        .iter()
        .any(|alias| alias.to_lowercase() == name)
        .then_some(None)
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn is_payload(name: &str) -> bool {
    !name.starts_with('.')
        && name != "thumbs.db"
        && !matches!(
            extension(name),
            "txt" | "md" | "url" | "nfo" | "ini" | "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif"
        )
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ScanProgress {
    pub processed: usize,
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_item: Option<String>,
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
    let discovery = discover_games(&library.paths, &library.scan, library_id, |found| {
        discovered.push(found);
    });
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
                source_kind: stored.source_kind,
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

impl GameRecord {
    pub fn stored_metadata(&self) -> StoredGameMetadata {
        StoredGameMetadata {
            has_metadata: self.has_metadata,
            title: self.title.clone(),
            sort_title: self.sort_title.clone(),
            version: self.version.clone(),
            summary: self.summary.clone(),
            launch: self.launch.clone(),
            steam: self.steam.clone(),
            tags: self.tags.clone(),
            details: self.details.clone(),
            external_ids: self.external_ids.clone(),
        }
    }

    pub fn to_stored(&self, updated_at: &str) -> StoredGame {
        StoredGame {
            id: self.id.clone(),
            library_id: self.library_id.clone(),
            folder_name: self.folder_name.clone(),
            category_path: self.category_path.clone(),
            components: self
                .components
                .iter()
                .map(|component| StoredGameComponent {
                    name: component.name.clone(),
                    kind: component.kind.clone(),
                    root_path: component.root_path.clone(),
                    size_bytes: component.size_bytes,
                    file_count: component.file_count,
                })
                .collect(),
            root_path: self.root_path.clone(),
            source_kind: self.source_kind,
            size_bytes: self.size_bytes,
            file_count: self.file_count,
            metadata: self.stored_metadata(),
            updated_at: updated_at.to_owned(),
        }
    }
}

#[cfg(test)]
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

#[cfg(test)]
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

fn scan_game(
    library: &LibraryConfig,
    found: DiscoveredGame,
    data_dir: &Path,
    scan_errors: &mut Vec<ScanError>,
) -> GameRecord {
    let DiscoveredGame { id, item } = found;
    let root_path = item.root_path;
    let (size_bytes, file_count, components) =
        measure_directory(&root_path, library, &id, scan_errors);
    let mut game = GameRecord {
        id,
        library_id: library.id.clone(),
        folder_name: item.folder_name,
        category_path: item.category_path,
        components,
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
        tags: Vec::new(),
        details: GameMetadataFields::default(),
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

fn read_game_assets(game: &mut GameRecord, data_dir: &Path) {
    let mut assets = BTreeMap::new();
    let mut asset_digest = Sha256::new();
    let asset_dir = data_dir.join("meta").join(&game.id).join("assets");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_inspection_counts_components_and_suspects_past_the_display_limit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_fixture(root, "Vendor/011603/base/game.exe", b"game");
        write_fixture(root, "Vendor/Patch Game/archive/files.zip", b"archive");
        write_fixture(root, "Vendor/Extras/manual/guide.pdf", b"guide");
        let library = library("gal", &[root]);
        let config = LibraryConfig {
            scan: ScanConfig {
                mode: ScanMode::Auto,
                use_standard_package_layout: true,
                force_category_paths: vec!["Vendor".into()],
                ..Default::default()
            },
            ..library
        };
        let report = inspect_scan(&config, 1);
        assert_eq!(report["total"], 3);
        assert_eq!(report["truncated"], true);
        assert_eq!(
            report["component_counts"],
            serde_json::json!({"base": 1, "archive": 1, "manual": 1})
        );
        assert_eq!(report["suspect_counts"]["numeric"], 1);
        assert_eq!(report["suspect_counts"]["package_name"], 1);
        assert_eq!(report["items"][0]["folder_name"], "011603");
        assert_eq!(
            report["items"][0]["category_path"],
            serde_json::json!(["Vendor"])
        );
        assert_eq!(report["items"][0]["file_count"], 1);
        assert_eq!(report["items"][0]["components"][0]["kind"], "base");
        assert_eq!(report["scan_errors"], serde_json::json!([]));
    }

    fn library(id: &str, paths: &[&Path]) -> LibraryConfig {
        LibraryConfig {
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
        let result = preview_library_scan(&[root.to_path_buf()], config, usize::MAX);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result
    }

    #[test]
    fn adaptive_flat_and_fixed_depth() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_fixture(root, "Game/start.exe", b"x");
        for (mode, reason) in [(ScanMode::Flat, "flat"), (ScanMode::Auto, "file_ext:exe")] {
            let result = preview(
                root,
                &ScanConfig {
                    mode,
                    ..ScanConfig::default()
                },
            );
            assert_eq!(
                result.items,
                [ScanPreviewItem {
                    root_path: root.join("Game"),
                    relative_path: "Game".into(),
                    folder_name: "Game".into(),
                    category_path: vec![],
                    matched_by: reason.into(),
                }]
            );
        }

        write_fixture(root, "Genre/Game2/nested/start.exe", b"x");
        write_fixture(root, "HiddenGroup/Game3/start.exe", b"x");
        write_fixture(root, "HiddenGroup/.arcadock-ignore", b"");
        let config = ScanConfig {
            mode: ScanMode::FixedDepth,
            depth: Some(2),
            ..ScanConfig::default()
        };
        let result = preview(root, &config);
        assert_eq!(result.ignored_count, 1);
        assert_eq!(
            result.items,
            [ScanPreviewItem {
                root_path: root.join("Genre/Game2"),
                relative_path: "Genre/Game2".into(),
                folder_name: "Game2".into(),
                category_path: vec!["Genre".into()],
                matched_by: "fixed_depth:2".into(),
            }]
        );
    }

    #[test]
    fn adaptive_auto_mixed_layout_and_exclusions() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for path in [
            "Standalone/game.exe",
            "PC/RPG/Title/image.iso",
            "PC/Other/release.rar",
            "PC/@eaDir/Discard/game.exe",
            "#Recycle/Discard/game.exe",
            "PC/SkipMe/Discard/game.exe",
            "Cache1/Discard/game.exe",
            "Cache12/game.exe",
            ".hidden/Discard/game.exe",
        ] {
            write_fixture(root, path, b"x");
        }
        let config = ScanConfig {
            exclude_patterns: vec!["pC/sk*me".into(), "CaChe?".into()],
            ..ScanConfig::default()
        };
        let result = preview(root, &config);
        assert_eq!(result.ignored_count, 5);
        assert_eq!(
            result
                .items
                .iter()
                .map(|item| item.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["Cache12", "PC/Other", "PC/RPG/Title", "Standalone"]
        );
        assert_eq!(result.items[2].category_path, ["PC", "RPG"]);
    }

    #[test]
    fn adaptive_auto_objective_signatures_and_payloads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for path in [
            "Unity/Example_Data",
            "Unreal/Engine",
            "Unreal/Binaries",
            "PS3/PS3_GAME",
            "RpgMaker/www",
            "TwoDirs/bin",
            "TwoDirs/content",
            "ArchiveRuntime/x64",
            "ArchiveRuntime/Archive",
            "PCGroup/ActualGame",
        ] {
            mkdir(root, path);
        }
        for path in [
            "Exe/game.EXE",
            "Iso/image.iso",
            "Rom/game.nsp",
            "Rar/release.rar",
            "PCGroup/readme.txt",
            "PCGroup/cover.jpg",
            "PCGroup/ActualGame/data.bin",
            "DocsOnly/notes.txt",
            "DocsOnly/icon.jpg",
            "HiddenPayload/.secret.exe",
        ] {
            write_fixture(root, path, b"x");
        }
        let result = preview(root, &ScanConfig::default());
        let actual = result
            .items
            .iter()
            .map(|item| (item.relative_path.as_str(), item.matched_by.as_str()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            actual,
            BTreeMap::from([
                ("ArchiveRuntime", "engine_dir:x64"),
                ("Exe", "file_ext:exe"),
                ("Iso", "file_ext:iso"),
                ("PCGroup/ActualGame", "leaf_dir"),
                ("PS3", "engine_dir:ps3_game"),
                ("Rar", "file_ext:rar"),
                ("Rom", "file_ext:nsp"),
                ("RpgMaker", "engine_dir:www"),
                ("TwoDirs", "engine_dir:bin"),
                ("Unity", "engine_dir:example_data"),
                ("Unreal", "engine_dir:engine"),
            ])
        );
        assert_eq!(result.ignored_count, 2);
    }

    #[test]
    fn adaptive_auto_preserves_categories_with_weak_game_signatures() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        mkdir(root, "WebTools/www");
        mkdir(root, "WrappedWebGame/www");
        mkdir(root, "WrappedWebGame/save");
        for path in [
            "ZipTools/tools.zip",
            "ZipTools/Actual Game/game.exe",
            "SevenZipTools/tools.7z",
            "SevenZipTools/Actual Game/game.exe",
            "WebTools/Actual Game/game.exe",
            "RPG/RPG Adventure/game.exe",
            "ZipGame/game.zip",
            "SevenZipGame/game.7z",
            "WrappedWebGame/game.exe",
        ] {
            write_fixture(root, path, b"x");
        }
        let result = preview(root, &ScanConfig::default());
        let actual = result
            .items
            .iter()
            .map(|item| {
                (
                    item.relative_path.as_str(),
                    item.category_path.as_slice(),
                    item.matched_by.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            [
                ("RPG/RPG Adventure", &["RPG".into()][..], "file_ext:exe"),
                ("SevenZipGame", &[], "file_ext:7z"),
                (
                    "SevenZipTools/Actual Game",
                    &["SevenZipTools".into()][..],
                    "file_ext:exe"
                ),
                (
                    "WebTools/Actual Game",
                    &["WebTools".into()][..],
                    "file_ext:exe"
                ),
                ("WrappedWebGame", &[], "engine_dir:www"),
                ("ZipGame", &[], "file_ext:zip"),
                (
                    "ZipTools/Actual Game",
                    &["ZipTools".into()][..],
                    "file_ext:exe"
                ),
            ]
        );
    }

    #[test]
    fn adaptive_component_layout_is_opt_in_and_measured_by_direct_subdirectory() {
        let temp = tempfile::tempdir().unwrap();
        let root = mkdir(temp.path(), "source");
        for (path, bytes) in [
            ("Patch/Readme.txt", &b""[..]),
            ("OST/Cover.jpg", &b""[..]),
            ("Vendor/Release/Hack/nested/a.bin", &b"abc"[..]),
            ("Vendor/Release/Hack/b.bin", &b"de"[..]),
            ("Vendor/Release/Base/a.bin", &b"fghi"[..]),
            ("Vendor/Release/extras/nested/Hack/a.bin", &b"j"[..]),
            ("裸足少女/プリンセスハートリンク/本体/game.exe", &b"123"[..]),
            (
                "裸足少女/プリンセスハートリンク/补丁/sub/patch.bin",
                &b"45"[..],
            ),
            (
                "裸足少女/プリンセスハートリンク/附加内容/cover.jpg",
                &b"6"[..],
            ),
        ] {
            write_fixture(&root, path, bytes);
        }
        mkdir(&root, "裸足少女/プリンセスハートリンク/原始资源");
        let default = preview(&root, &ScanConfig::default());
        assert!(default.items.iter().all(|item| {
            !["Patch", "OST", "Release", "プリンセスハートリンク"]
                .contains(&item.folder_name.as_str())
        }));

        let mut lib = library("pc", &[&root]);
        lib.scan = ScanConfig {
            use_standard_package_layout: true,
            ..ScanConfig::default()
        };
        let data = temp.path().join("data");
        let standard = preview(&root, &lib.scan);
        assert!(standard
            .items
            .iter()
            .any(|item| item.relative_path == "Vendor/Release"
                && item.matched_by == "component_dir:base"));
        let (_, games, errors) = scan_single_library(&lib, &data);
        assert!(errors.is_empty());
        let game = games
            .iter()
            .find(|game| game.folder_name == "Release")
            .unwrap();
        assert_eq!(game.category_path, ["Vendor"]);
        assert_eq!((game.size_bytes, game.file_count), (10, 4));
        assert_eq!(
            game.components
                .iter()
                .map(|component| (
                    component.name.as_str(),
                    component.kind.as_deref(),
                    component.size_bytes,
                    component.file_count,
                ))
                .collect::<Vec<_>>(),
            [
                ("Base", Some("base"), 4, 1),
                ("Hack", Some("hack"), 5, 2),
                ("extras", Some("extras"), 1, 1),
            ]
        );
        assert_eq!(
            game.components[1].root_path,
            root.join("Vendor/Release/Hack")
        );

        lib.scan = ScanConfig {
            component_subdirs: ["本体", "补丁", "原始资源", "附加内容"]
                .map(String::from)
                .to_vec(),
            ..ScanConfig::default()
        };
        let custom = preview(&root, &lib.scan);
        assert!(custom.items.iter().any(|item| item.relative_path
            == "裸足少女/プリンセスハートリンク"
            && item.matched_by.starts_with("component_dir:")));
        let mut catalog = scan(&[lib], &data);
        let game = catalog
            .games
            .iter()
            .find(|game| game.folder_name == "プリンセスハートリンク")
            .unwrap();
        assert_eq!(game.category_path, ["裸足少女"]);
        assert_eq!(game.components.len(), 4);
        for (name, size, count) in [
            ("本体", 3, 1),
            ("补丁", 2, 1),
            ("原始资源", 0, 0),
            ("附加内容", 1, 1),
        ] {
            let component = game
                .components
                .iter()
                .find(|entry| entry.name == name)
                .unwrap();
            assert_eq!(
                (
                    component.kind.as_deref(),
                    component.size_bytes,
                    component.file_count
                ),
                (None, size, count)
            );
            let serialized = serde_json::to_value(component).unwrap();
            assert!(serialized.get("root_path").is_none());
            assert!(serialized.get("kind").is_none());
        }
        let initial = catalog.etag.clone();
        let index = catalog
            .games
            .iter()
            .position(|entry| entry.folder_name == "プリンセスハートリンク")
            .unwrap();
        catalog.games[index].category_path.push("Changed".into());
        catalog.recompute_etag();
        assert_ne!(catalog.etag, initial);
        let category_etag = catalog.etag.clone();
        catalog.games[index].components[0].file_count += 1;
        catalog.recompute_etag();
        assert_ne!(catalog.etag, category_etag);
    }

    #[test]
    fn adaptive_wrappers_markers_anchors_and_max_depth() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for path in [
            "Sekiro/Sekiro/sekiro.exe",
            "Clannad/Clannad_HD/game.exe",
            "Clannad/IgnoreMe/game.exe",
            "Clannad/IgnoreMe/.arcadock-ignore",
            "裸足少女/プリンセスハートリンク/launch.exe",
            "Ignore/.arcadock-ignore",
            "Ignore/.arcadock-game",
            "Ignore/Child/game.exe",
            "Mark/.arcadock-game",
            "Mark/Nested/game.exe",
            "Override/Both/.arcadock-game",
            "Category/launch.exe",
            "Category/Child/game.exe",
            "Depth/Inner/Bundle/deep.exe",
            "Stop/Inner/Bundle/deep.exe",
        ] {
            write_fixture(root, path, b"original");
        }
        fn files(root: &Path, dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut result = BTreeMap::new();
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    result.extend(files(root, &path));
                } else {
                    result.insert(
                        path.strip_prefix(root).unwrap().to_path_buf(),
                        fs::read(path).unwrap(),
                    );
                }
            }
            result
        }

        let before = files(root, root);
        let config = ScanConfig {
            max_depth: 2,
            force_game_paths: vec!["./OVERRIDE\\Both/".into(), "Ignore".into()],
            force_category_paths: vec!["Category".into(), "MARK".into(), "Stop/Inner".into()],
            ..ScanConfig::default()
        };
        let result = preview(root, &config);
        assert_eq!(result.ignored_count, 2);
        let actual = result
            .items
            .iter()
            .map(|item| (item.relative_path.as_str(), item.matched_by.as_str()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            actual,
            BTreeMap::from([
                ("Category/Child", "file_ext:exe"),
                ("Clannad", "wrapped_same_name"),
                ("Depth/Inner", "max_depth"),
                ("Mark", "marker_file"),
                ("Override/Both", "force_game_path"),
                ("Sekiro", "wrapped_same_name"),
                ("裸足少女/プリンセスハートリンク", "file_ext:exe"),
            ])
        );
        let mut lib = library("pc", &[root]);
        lib.scan = config;
        assert_eq!(
            scan_single_library(&lib, &root.join("absent-data")).1.len(),
            actual.len()
        );
        assert_eq!(files(root, root), before);
    }

    #[test]
    fn adaptive_preview_matches_formal_scan_and_keeps_count_when_truncated() {
        let temp = tempfile::tempdir().unwrap();
        let root = mkdir(temp.path(), "source");
        let data = temp.path().join("data");
        let missing = temp.path().join("offline");
        write_fixture(&root, "Group/Game/game.nsp", b"x");
        write_fixture(&root, "Flat/game.exe", b"x");
        let game = root.join("Flat");
        fs::write(meta_dir(&data, "pc", &game).join("meta.json"), "{broken").unwrap();
        let alias = root.join("../source");
        let mut lib = library("pc", &[&root, &alias, &missing]);
        lib.scan = ScanConfig::default();
        let full = preview_library_scan(&lib.paths, &lib.scan, 10);
        let (_, games, formal_errors) = scan_single_library(&lib, &data);
        assert_eq!(full.total_games, 2);
        assert_eq!(full.errors.len(), 1);
        assert_eq!(formal_errors.len(), 2);
        assert!(!full.truncated);
        for item in &full.items {
            assert!(games
                .iter()
                .any(|game| game.root_path == root.join(&item.relative_path)
                    && game.folder_name == item.folder_name
                    && game.category_path == item.category_path));
        }
        for limit in [0, 1, 2] {
            let limited = preview_library_scan(&lib.paths, &lib.scan, limit);
            assert_eq!(limited.total_games, full.total_games);
            assert_eq!(limited.items, full.items[..limit]);
            assert_eq!(limited.errors, full.errors);
            assert_eq!(limited.truncated, limit < full.total_games);
        }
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
                    slug: "pc".into(),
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
                    slug: "indie".into(),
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
        assert_eq!(game.tags, ["Action", "Deck"]);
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
    fn incremental_etag_matches_full_with_duplicate_errors_and_directory_changes() {
        let temp = tempfile::tempdir().unwrap();
        let root = mkdir(temp.path(), "repo");
        mkdir(&root, "Game");
        let mut catalog = scan(&[library("pc", &[&root])], &temp.path().join("data"));
        let original = catalog.etag.clone();
        let mut game = catalog.games[0].clone();
        let error = scan_error("pc", Some(&game.id), &game.root_path, "test error");

        catalog.reload_game_meta(game.clone(), vec![error.clone(), error]);
        let with_errors = catalog.etag.clone();
        assert_ne!(with_errors, original);
        catalog.recompute_etag();
        assert_eq!(catalog.etag, with_errors);
        catalog.reload_game_meta(game.clone(), Vec::new());
        assert_eq!(catalog.etag, original);

        game.root_path = root.join("Moved");
        catalog.reload_game_meta(game, Vec::new());
        let moved = catalog.etag.clone();
        assert_ne!(moved, original);
        catalog.recompute_etag();
        assert_eq!(catalog.etag, moved);
    }

    #[test]
    fn reload_game_meta_timing_at_catalog_scale() {
        const SAMPLES: u32 = 30;
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let root = mkdir(temp.path(), "repo");
        mkdir(&root, "G0000");
        let sample = scan(&[library("pc", &[&root])], &data);
        let base = &sample.games[0];

        for count in [100, 1000] {
            let mut catalog = sample.clone();
            catalog.games = (0..count)
                .map(|index| {
                    let mut game = base.clone();
                    game.id = format!("game-{index:04}");
                    game.folder_name = format!("G{index:04}");
                    game.root_path = root.join(&game.folder_name);
                    game.title.clone_from(&game.folder_name);
                    game.sort_title.clone_from(&game.title);
                    game
                })
                .collect();
            catalog.games_by_id = catalog
                .games
                .iter()
                .enumerate()
                .map(|(index, game)| (game.id.clone(), index))
                .collect();
            catalog.libraries[0].game_count = count;
            catalog.recompute_etag();

            let mut reload = Duration::ZERO;
            let mut full = Duration::ZERO;
            let mut full_catalog = catalog.clone();
            for n in 0..SAMPLES {
                let mut game = catalog.games[count / 2].clone();
                game.summary = Some(format!("Updated summary {n}"));
                let previous = catalog.etag.clone();
                let next = game.clone();
                let start = Instant::now();
                catalog.reload_game_meta(game, Vec::new());
                reload += start.elapsed();
                assert_ne!(catalog.etag, previous);
                assert_eq!(catalog.get_game(&next.id), Some(&next));

                full_catalog.games[count / 2] = next;
                let start = Instant::now();
                full_catalog.recompute_etag();
                full += start.elapsed();
                assert_eq!(catalog.etag, full_catalog.etag);
            }
            let current = catalog.etag.clone();
            catalog.reload_game_meta(catalog.games[count / 2].clone(), Vec::new());
            assert_eq!(catalog.etag, current);

            eprintln!(
                "{count} games ({SAMPLES} samples): reload_game_meta {:?}, full ETag {:?}, {:.1}x",
                reload / SAMPLES,
                full / SAMPLES,
                full.as_secs_f64() / reload.as_secs_f64()
            );
        }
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

    #[test]
    fn scan_single_library_with_progress_reports_start_and_each_item() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("lib");
        let data = tmp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        for name in ["Alpha", "Beta"] {
            let game = mkdir(&root, name);
            fs::write(game.join("run.exe"), [1u8; 8]).unwrap();
        }
        let mut updates = Vec::new();
        let (snap, _, _) =
            scan_single_library_with_progress(&library("pc", &[&root]), &data, |progress| {
                updates.push(progress);
            });
        assert_eq!(snap.game_count, 2);
        assert_eq!(updates.len(), 3);
        assert_eq!(
            updates[0],
            ScanProgress {
                processed: 0,
                total: 2,
                current_item: None,
            }
        );
        assert_eq!(updates[1].processed, 1);
        assert_eq!(updates[1].total, 2);
        assert!(updates[1].current_item.is_some());
        assert_eq!(updates[2].processed, 2);
        assert_eq!(updates[2].total, 2);
        assert!(updates[2].current_item.is_some());
    }
}
