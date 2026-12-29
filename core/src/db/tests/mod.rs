use std::collections::BTreeMap;
use std::path::PathBuf;

use tempfile::TempDir;

use crate::catalog::{GameMetadataFields, LaunchConfig, ScanError, SourceKind, SteamConfig};
use crate::config::LibraryConfig;

use super::{Db, LibraryScanStats, StoredGame, StoredGameComponent, StoredGameMetadata};

mod auth_plugins_jobs;
mod catalog;
mod schema_migration;

const CREATED: &str = "2026-12-21T01:00:00Z";
const UPDATED: &str = "2026-12-21T02:00:00Z";

fn open_db() -> (TempDir, Db) {
    let temp = tempfile::tempdir().unwrap();
    let db = Db::open(&temp.path().join("arcadock.db")).unwrap();
    (temp, db)
}

fn library(id: &str) -> LibraryConfig {
    LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: id.into(),
        name: format!("Library {id}"),
        paths: vec![PathBuf::from("/nas/游戏")],
        scan: Default::default(),
        scraper: Default::default(),
    }
}

fn game(id: &str, library_id: &str) -> StoredGame {
    let root_path = PathBuf::from("/nas/游戏");
    StoredGame {
        id: id.into(),
        library_id: library_id.into(),
        folder_name: "游戏".into(),
        category_path: vec!["冒险".into()],
        components: vec![StoredGameComponent {
            name: "主体".into(),
            kind: Some("base".into()),
            root_path: root_path.join("主体"),
            size_bytes: 30,
            file_count: 3,
        }],
        root_path,
        source_kind: SourceKind::Directory,
        inferred_platform: Some("pc".into()),
        platform: Some("pc".into()),
        size_bytes: 50,
        file_count: 5,
        metadata: StoredGameMetadata {
            platform_override: None,
            has_metadata: true,
            title: "Game".into(),
            sort_title: "game".into(),
            version: Some("1.2".into()),
            summary: Some("Adventure".into()),
            launch: LaunchConfig {
                exe: Some("Game.exe".into()),
                args: "-windowed".into(),
                working_dir: ".".into(),
            },
            tags: vec!["冒险".into()],
            details: GameMetadataFields::default(),
            steam: SteamConfig::default(),
            external_ids: BTreeMap::from([("steam".into(), "123456".into())]),
        },
        updated_at: CREATED.into(),
    }
}

fn scan_error(library_id: &str, item_id: Option<&str>) -> ScanError {
    ScanError {
        library_id: library_id.into(),
        item_id: item_id.map(str::to_owned),
        path: "/nas/游戏".into(),
        reason: "invalid metadata".into(),
    }
}

fn stats(games: &[StoredGame], errors: &[ScanError]) -> LibraryScanStats {
    LibraryScanStats {
        game_count: games.len() as u64,
        error_count: errors.len() as u64,
        total_size_bytes: games.iter().map(|game| game.size_bytes).sum(),
        last_scanned_at: Some(UPDATED.into()),
        last_duration_ms: 25,
    }
}
