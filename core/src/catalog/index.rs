use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::util::format_utc;

use super::{model::*, paths::*};

#[derive(Debug, Clone)]
pub struct Catalog {
    pub libraries: Vec<LibrarySnapshot>,
    pub games: Vec<GameRecord>,
    pub games_by_id: HashMap<String, usize>,
    pub scanned_at: String,
    pub duration_ms: u64,
    pub etag: String,
    pub(super) game_fingerprint: [u8; 32],
    pub(super) index_fingerprint: [u8; 32],
    pub(super) error_fingerprint: u128,
    pub scan_errors: Vec<ScanError>,
    pub source_paths: Vec<PathBuf>,
    pub(super) scan_times: BTreeMap<String, (String, u64)>,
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
            existing.content_type = snapshot.content_type;
            existing.platform = snapshot.platform;
        } else {
            self.libraries.push(snapshot);
        }
        self.source_paths = source_paths;
        self.recompute_etag();
    }

    pub(super) fn refresh_scan_time(&mut self) {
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

    pub(super) fn recompute_etag(&mut self) {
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
            &game.platform,
            &game.platform_override,
        ),
    );
    digest.update(game.asset_digest);
    hash_json(digest, &game.root_path.as_os_str().as_encoded_bytes());
    for component in &game.components {
        hash_json(digest, &component.root_path.as_os_str().as_encoded_bytes());
    }
}

pub(super) fn sort_games(games: &mut [GameRecord]) {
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

pub(super) fn compute_preview_covers(
    games: &[GameRecord],
    library_id: &str,
) -> Vec<(String, AssetSlot)> {
    games
        .iter()
        .filter(|game| game.library_id == library_id)
        .filter_map(|game| preview_cover_slot(game).map(|slot| (game.id.clone(), slot)))
        .take(4)
        .collect()
}

pub(super) fn hash_json(digest: &mut Sha256, value: &impl Serialize) {
    serde_json::to_writer(&mut *digest, value).expect("catalog summary is JSON serializable");
    digest.update(b"\n");
}
