use super::*;
use crate::catalog::AssetSlot;
use http::{HttpOptions, HttpResponse};
use serde_json::json;

mod bangumi;
mod core_engine;
mod core_engine_matching;
mod dlsite;
mod getchu;
mod gog;
mod loopback_job;
mod nintendo_switch;
mod rom_providers;
mod steam;
mod vndb;

impl ScraperManager {
    pub(super) fn seed_test_library(&self, library: &crate::config::LibraryConfig) {
        let catalog = self.catalog.read().unwrap();
        let snapshot = catalog
            .libraries
            .iter()
            .find(|row| row.id == library.id)
            .unwrap();
        let now = crate::util::format_utc(std::time::SystemTime::now());
        let stats = crate::db::LibraryScanStats {
            game_count: snapshot.game_count as u64,
            error_count: snapshot.error_count as u64,
            total_size_bytes: snapshot.total_size_bytes,
            last_scanned_at: Some(now.clone()),
            last_duration_ms: 0,
        };
        let games: Vec<_> = catalog
            .games
            .iter()
            .map(|game| game.to_stored(&now))
            .collect();
        self.db.insert_library(library, &now).unwrap();
        self.db
            .replace_library_scan(&library.id, &stats, &games, &catalog.scan_errors, &now)
            .unwrap();
    }
}

pub(super) fn manager_catalog() -> Arc<RwLock<Catalog>> {
    Arc::new(RwLock::new(crate::catalog::empty_from_config(
        &[],
        Path::new("."),
    )))
}

async fn context_matching_library(
    dir: &Path,
    folder: &str,
    external_ids: Value,
) -> (ScraperManager, ScraperConfig, String) {
    use crate::config::{ScanConfig, ScanMode};

    let repo = dir.join("repo");
    let root = repo.join("Empress").join(folder);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("game.exe"), b"game").unwrap();
    let data = dir.join("data");
    let id = crate::catalog::compute_item_id("pc", &root);
    let meta = data.join("meta").join(&id);
    fs::create_dir_all(&meta).unwrap();
    fs::write(
        meta.join("meta.json"),
        json!({"schema_version":1,"external_ids":external_ids}).to_string(),
    )
    .unwrap();
    let config = ScraperConfig {
        providers: vec!["vndb".into(), "steam".into()],
        ..Default::default()
    };
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "pc".into(),
        name: "PC".into(),
        paths: vec![repo],
        scan: ScanConfig {
            mode: ScanMode::FixedDepth,
            depth: Some(2),
            ..Default::default()
        },
        scraper: config.clone(),
    };
    let catalog = Arc::new(RwLock::new(crate::catalog::scan(
        std::slice::from_ref(&library),
        &data,
    )));
    let manager = ScraperManager::load(data, catalog).await.unwrap();
    manager.seed_test_library(&library);
    assert_eq!(manager.game(&id).unwrap().category_path, ["Empress"]);
    (manager, config, id)
}

fn response(body: Value) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: Default::default(),
        body: serde_json::to_vec(&body).unwrap(),
    }
}

fn all_artwork(id: &str) -> FetchRequest {
    FetchRequest {
        id: id.into(),
        want_artwork: true,
        slots: AssetSlot::ALL
            .iter()
            .map(|slot| slot.as_str().into())
            .collect(),
    }
}

fn urls<'a>(payload: &'a runtime::ScrapePayload, slot: &str) -> Vec<&'a str> {
    match &payload.assets[slot] {
        runtime::AssetUrls::Multiple(urls) => urls
            .iter()
            .map(|source| match source {
                runtime::AssetSource::Url(url) => url.as_str(),
                _ => panic!("expected a plain URL"),
            })
            .collect(),
        runtime::AssetUrls::Single(_) => panic!("expected ordered URL candidates"),
    }
}
