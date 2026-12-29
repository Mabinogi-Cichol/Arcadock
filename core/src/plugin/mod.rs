use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OnceCell, OwnedMutexGuard};

#[cfg(test)]
use crate::catalog::AssetSlot;
use crate::catalog::{preview_library_scan, Catalog, GameRecord};
use crate::config::{LibraryConfig, ScrapeMode, ScraperConfig};
use crate::db::{Db, DbError};
use crate::util::LibraryWriteLocks;

use manifest::{PluginManifest, PluginSettingType};
use matcher::{
    build_search_queries, effective_score, provider_queries, search_best, unique_embedded_id,
};
use runtime::{
    FetchRequest, PluginContext, PluginRuntime, PluginScript, PluginTestResult, SearchCandidate,
};
pub use settings::UpdateNetworkSettingsRequest;
use settings::{NetworkSettings, PluginSettings, PluginSettingsEntry};
use writer::{merge_and_write_meta, ApplyResult};

pub mod http;
pub mod jobs;
pub mod manifest;
mod matcher;
mod outbound;
mod registry;
pub mod runtime;
mod scrape;
pub mod settings;
pub mod writer;
use self::scrape::ScoredCandidate;
mod inspect;
pub use self::inspect::inspect_scrape;

#[derive(rust_embed::RustEmbed)]
#[folder = "../plugins"]
struct EmbeddedPlugins;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSource {
    Builtin,
    External,
}

#[derive(Clone, Serialize)]
pub struct PluginLoadError {
    pub id: String,
    pub source: PluginSource,
    pub message: String,
}

#[derive(Serialize)]
pub struct PluginInfo {
    pub manifest: PluginManifest,
    pub source: PluginSource,
    pub settings: PluginSettingsEntry,
}

struct LoadedPlugin {
    manifest: PluginManifest,
    source: PluginSource,
    script: Arc<PluginScript>,
}

#[derive(Serialize)]
pub struct AggregatedSearchCandidate {
    #[serde(flatten)]
    pub candidate: SearchCandidate,
    pub plugin_id: String,
    pub plugin_name: String,
    pub is_current: bool,
}

#[derive(Serialize)]
pub struct PluginSearchError {
    pub plugin_id: String,
    pub plugin_name: String,
    pub message: String,
}

#[derive(Serialize)]
pub struct AggregatedSearchResult {
    pub query: String,
    pub candidates: Vec<AggregatedSearchCandidate>,
    pub errors: Vec<PluginSearchError>,
}

impl LoadedPlugin {
    fn invocation(
        &self,
        registry: &PluginRegistry,
        config: &ScraperConfig,
        external_ids: BTreeMap<String, String>,
        require_enabled: bool,
    ) -> Result<(PluginRuntime, PluginContext), String> {
        let entry = registry.settings.effective_plugin(&self.manifest);
        if require_enabled && !entry.enabled {
            return Err(format!("plugin {:?} is disabled", self.manifest.id));
        }
        let runtime = PluginRuntime::with_script(
            &self.manifest,
            self.script.clone(),
            registry.transport.clone(),
        )?;
        let languages = config.languages();
        let ctx = PluginContext {
            language: languages[0].clone(),
            fallback_language: languages.get(1).cloned(),
            languages,
            settings: entry.values,
            external_ids,
            platform: None,
            source_kind: None,
            rom_file: None,
        };
        Ok((runtime, ctx))
    }

    fn tag_candidates(
        &self,
        candidates: Vec<SearchCandidate>,
        game: &GameRecord,
    ) -> Vec<AggregatedSearchCandidate> {
        let current = game.external_ids.get(&self.manifest.external_id_key);
        candidates
            .into_iter()
            .map(|mut candidate| {
                if let Some(url) = candidate.thumb_url.as_mut().filter(|url| !url.is_empty()) {
                    if let Some((_, referer)) = candidate
                        .thumb_headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("referer"))
                    {
                        *url = format!(
                            "/api/v1/admin/plugins/{}/thumb?url={}&referer={}",
                            self.manifest.id,
                            runtime::percent_encode(url.as_bytes()),
                            runtime::percent_encode(referer.as_bytes()),
                        );
                    }
                }
                candidate.thumb_headers.clear();
                AggregatedSearchCandidate {
                    is_current: current == Some(&candidate.id),
                    candidate,
                    plugin_id: self.manifest.id.clone(),
                    plugin_name: self.manifest.name.clone(),
                }
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoScrapeStatus {
    Succeeded,
    #[default]
    Unmatched,
    Failed,
}

#[derive(Default)]
pub struct AutoScrapeResult {
    pub status: AutoScrapeStatus,
    pub applied: Vec<(String, String, ApplyResult)>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum SettingsError {
    UnknownPlugin,
    Invalid,
    Save,
}

#[derive(Debug)]
pub struct ScrapeError {
    pub message: String,
}

impl From<String> for ScrapeError {
    fn from(message: String) -> Self {
        Self { message }
    }
}

#[derive(Clone)]
struct PluginRegistry {
    plugins: BTreeMap<String, Arc<LoadedPlugin>>,
    settings: PluginSettings,
    transport: Arc<http::HttpTransport>,
    errors: Vec<PluginLoadError>,
}

impl PluginRegistry {
    fn plugin(&self, id: &str) -> Result<&LoadedPlugin, String> {
        self.plugins
            .get(id)
            .map(Arc::as_ref)
            .ok_or_else(|| format!("unknown plugin {id:?}"))
    }
}

pub async fn run_local<F, Fut, T>(operation: F) -> Result<T, tokio::task::JoinError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T>,
    T: Send + 'static,
{
    runtime::run_local(operation).await
}

async fn run_blocking<F, T>(
    limit: &'static tokio::sync::Semaphore,
    operation: F,
) -> Result<T, tokio::task::JoinError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let permit = limit.acquire().await.expect("blocking semaphore open");
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
}

pub struct ScraperManager {
    data_dir: PathBuf,
    catalog: Arc<RwLock<Catalog>>,
    db: Db,
    library_write_locks: LibraryWriteLocks,
    registry: Arc<RwLock<Arc<PluginRegistry>>>,
    mutation: Arc<AsyncMutex<()>>,
    initialized: OnceCell<()>,
    #[cfg(test)]
    pub(crate) mock: Mutex<Option<http::MockTransport>>,
    item_locks: Mutex<BTreeMap<String, Weak<AsyncMutex<()>>>>,
}

impl ScraperManager {
    pub(crate) fn plugin_http_client(
        &self,
        id: &str,
    ) -> Result<Option<http::PluginHttpClient>, &'static str> {
        let registry = self.registry();
        let Some(plugin) = registry.plugins.get(id) else {
            return Ok(None);
        };
        let client = http::PluginHttpClient::with_transport(
            registry.transport.clone(),
            plugin.manifest.allowed_hosts.clone(),
            &plugin.manifest.id,
        )?;
        #[cfg(test)]
        let client = {
            let mut client = client;
            client.mock = *self.mock.lock().unwrap();
            client
        };
        Ok(Some(client))
    }

    pub(crate) fn new(
        data_dir: PathBuf,
        catalog: Arc<RwLock<Catalog>>,
        db: Db,
        library_write_locks: LibraryWriteLocks,
        settings: PluginSettings,
    ) -> Self {
        Self {
            data_dir,
            catalog,
            db,
            library_write_locks,
            registry: Arc::new(RwLock::new(Arc::new(PluginRegistry {
                transport: Arc::new(http::HttpTransport::new(settings.network().clone())),
                settings,
                plugins: BTreeMap::new(),
                errors: Vec::new(),
            }))),
            mutation: Arc::default(),
            initialized: OnceCell::new(),
            item_locks: Mutex::default(),
            #[cfg(test)]
            mock: Mutex::default(),
        }
    }

    #[cfg(test)]
    pub async fn load(data_dir: PathBuf, catalog: Arc<RwLock<Catalog>>) -> io::Result<Self> {
        let db = Db::open(&data_dir.join("arcadock.db")).map_err(io::Error::other)?;
        let settings = PluginSettings::load(&db)?;
        let manager = Self::new(
            data_dir,
            catalog,
            db,
            LibraryWriteLocks::default(),
            settings,
        );
        manager.reload().await?;
        Ok(manager)
    }

    #[cfg(test)]
    fn seed_test_library(&self, library: &crate::config::LibraryConfig) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HttpOptions, HttpResponse};
    use serde_json::json;

    pub(super) fn manager_catalog() -> Arc<RwLock<Catalog>> {
        Arc::new(RwLock::new(crate::catalog::empty_from_config(
            &[],
            Path::new("."),
        )))
    }

    #[tokio::test]
    async fn network_settings_patch_preserves_credentials_until_explicitly_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let proxy = "http://user:password@example.com:8080";
        let full = serde_json::from_value::<UpdateNetworkSettingsRequest>(json!({
            "proxy_url": proxy,
            "request_timeout_secs": 20,
        }))
        .unwrap();
        manager.update_network_settings(full).await.unwrap();

        let timeout = serde_json::from_value::<UpdateNetworkSettingsRequest>(json!({
            "request_timeout_secs": 30,
        }))
        .unwrap();
        let public = manager.update_network_settings(timeout).await.unwrap();
        assert_eq!(public.proxy_url, "http://example.com:8080/");
        assert_eq!(public.request_timeout_secs, 30);
        let stored = PluginSettings::load(&manager.db).unwrap();
        assert_eq!(stored.network().proxy_url, proxy);
        assert_eq!(stored.network().request_timeout_secs, 30);
        assert_eq!(manager.registry().transport.network().proxy_url, proxy);
        assert_eq!(
            manager.registry().transport.network().request_timeout_secs,
            30
        );

        let clear = serde_json::from_value::<UpdateNetworkSettingsRequest>(json!({
            "proxy_url": "",
        }))
        .unwrap();
        let public = manager.update_network_settings(clear).await.unwrap();
        assert_eq!(public.proxy_url, "");
        assert_eq!(public.request_timeout_secs, 30);
        let stored = PluginSettings::load(&manager.db).unwrap();
        assert_eq!(stored.network().proxy_url, "");
        assert_eq!(stored.network().request_timeout_secs, 30);
        assert_eq!(manager.registry().transport.network().proxy_url, "");
    }

    #[tokio::test]
    async fn tagged_candidates_proxy_referer_and_hide_request_headers() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, _, id) =
            context_matching_library(dir.path(), "Game", json!({"steam": "42"})).await;
        let registry = manager.registry();
        let plugin = registry.plugin("steam").unwrap();
        let game = manager.game(&id).unwrap();
        let url = "https://cdn.akamai.steamstatic.com/image?size=2&tag=a+b";
        let referer = "https://store.steampowered.com/app/42?q=a%20b";
        let candidates = serde_json::from_value(json!([
            {"id": "42", "title": "Proxy", "thumb_url": url,
             "thumb_headers": {"rEfErEr": referer, "Cookie": "private"}},
            {"id": "43", "title": "Plain", "thumb_url": url},
            {"id": "44", "title": "Other header", "thumb_url": url,
             "thumb_headers": {"Cookie": "private"}},
            {"id": "45", "title": "Empty URL", "thumb_url": "", "thumb_headers": {"Referer": referer}}
        ]))
        .unwrap();
        let tagged = plugin.tag_candidates(candidates, &game);
        assert!(tagged[0].is_current);
        let proxy = tagged[0].candidate.thumb_url.as_deref().unwrap();
        let query = proxy
            .strip_prefix("/api/v1/admin/plugins/steam/thumb?")
            .unwrap();
        assert_eq!(
            url::form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>(),
            [
                ("url".into(), url.into()),
                ("referer".into(), referer.into())
            ]
        );
        assert_eq!(tagged[1].candidate.thumb_url.as_deref(), Some(url));
        assert_eq!(tagged[2].candidate.thumb_url.as_deref(), Some(url));
        assert_eq!(tagged[3].candidate.thumb_url.as_deref(), Some(""));
        for tagged in tagged {
            assert!(tagged.candidate.thumb_headers.is_empty());
            assert!(serde_json::to_value(tagged)
                .unwrap()
                .get("thumb_headers")
                .is_none());
        }
    }

    #[tokio::test]
    async fn writer_downloads_artwork_with_asset_headers() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, _, id) = context_matching_library(dir.path(), "Game", json!({})).await;
        *manager.mock.lock().unwrap() = Some(|method, url, options| {
            assert_eq!(method, "GET");
            assert_eq!(url, "https://cdn.akamai.steamstatic.com/cover");
            assert_eq!(
                options.headers,
                BTreeMap::from([("Referer".into(), "https://store.steampowered.com/".into())])
            );
            Ok(HttpResponse {
                status: 200,
                headers: Default::default(),
                body: b"\xff\xd8\xff\xe0JPEG".to_vec(),
            })
        });
        let payload = serde_json::from_value(json!({
            "external_id": "42",
            "assets": {"cover_p": {
                "url": "https://cdn.akamai.steamstatic.com/cover",
                "headers": {"Referer": "https://store.steampowered.com/"}
            }}
        }))
        .unwrap();
        let applied = merge_and_write_meta(
            &manager,
            &id,
            "steam",
            payload,
            ScrapeMode::ReplaceAll,
            &manager.plugin_http_client("steam").unwrap().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(applied.updated_assets, [AssetSlot::CoverP]);
        assert_eq!(
            fs::read(&applied.game.assets[&AssetSlot::CoverP]).unwrap(),
            b"\xff\xd8\xff\xe0JPEG"
        );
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

    fn discipline_vndb_mock(options: HttpOptions) -> HttpResponse {
        let request: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
        let rows = [
            json!({"id":"v31935","title":"Discipline","developers":[{"name":"Other"}]}),
            json!({"id":"v1793","title":"Discipline LS","developers":[{"name":"Empress"}]}),
            json!({"id":"v114","title":"Discipline -The Record of a Crusade-","developers":[{"name":"Empress"}]}),
        ];
        let filters = &request["filters"];
        let results = if filters[0] == "search" {
            assert_eq!(filters, &json!(["search", "=", "DISCIPLINE"]));
            rows.to_vec()
        } else {
            assert_eq!(filters[0], "id");
            vec![rows
                .into_iter()
                .find(|row| row["id"] == filters[2])
                .unwrap()]
        };
        response(json!({"results":results}))
    }

    #[tokio::test]
    async fn interactive_search_ranks_with_context_and_keeps_current_bindings_visible() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, config, id) = context_matching_library(
            dir.path(),
            "DISCIPLINE",
            json!({"vndb":"v31935","steam":"9"}),
        )
        .await;
        *manager.mock.lock().unwrap() = Some(|_, url, options| {
            if url == "https://api.vndb.org/kana/vn" {
                return Ok(discipline_vndb_mock(options));
            }
            assert!(url.ends_with("/storesearch/"));
            assert_eq!(options.query["term"], "DISCIPLINE");
            Ok(response(json!({"items":[
                {"type":"app","id":9,"name":"Discipline"},
                {"type":"app","id":8,"name":"Discipline"}
            ]})))
        });
        let result = manager.search_game_all(&id, &config, None).await.unwrap();
        assert!(result.errors.is_empty());
        assert_eq!(result.query, "DISCIPLINE");
        assert_eq!(
            result
                .candidates
                .iter()
                .map(|entry| (entry.candidate.id.as_str(), entry.is_current))
                .collect::<Vec<_>>(),
            [
                ("v114", false),
                ("v1793", false),
                ("v31935", true),
                ("9", true),
                ("8", false)
            ]
        );
        for (entry, expected) in result
            .candidates
            .iter()
            .zip([1.15, 1.0833333333333333, 1.0])
        {
            let (score, _) = effective_score(
                "DISCIPLINE",
                "DISCIPLINE",
                &["Empress".into()],
                None,
                &entry.candidate,
            );
            assert!((score - expected).abs() < 1e-9);
        }
        let single = manager
            .search_game(&id, "vndb", &config, None)
            .await
            .unwrap();
        assert_eq!(single.candidates.len(), 3);
        assert!(single.candidates[0].is_current);
        let explicit = manager
            .search_game(&id, "vndb", &config, Some(" V114 "))
            .await
            .unwrap();
        assert_eq!(explicit.candidates.len(), 1);
        assert_eq!(explicit.candidates[0].candidate.id, "v114");
        assert!(!explicit.candidates[0].is_current);

        let hash = tempfile::tempdir().unwrap();
        let (manager, config, id) = context_matching_library(
            hash.path(),
            "abcdef0123456789abcdef0123456789",
            json!({"vndb":"v114","steam":" "}),
        )
        .await;
        *manager.mock.lock().unwrap() = Some(|_, url, options| {
            assert_eq!(url, "https://api.vndb.org/kana/vn");
            Ok(discipline_vndb_mock(options))
        });
        let result = manager.search_game_all(&id, &config, None).await.unwrap();
        assert!(result.errors.is_empty());
        assert!(result.query.is_empty());
        assert_eq!(result.candidates.len(), 1);
        assert!(result.candidates[0].is_current);
    }

    #[tokio::test]
    async fn auto_scrape_only_uses_prebound_providers_after_a_match() {
        for (ids, mode, count) in [
            (json!({}), ScrapeMode::FillMissing, 1),
            (json!({"steam":" "}), ScrapeMode::FillMissing, 1),
            (json!({"steam":"9"}), ScrapeMode::FillMissing, 2),
            (json!({"steam":"9"}), ScrapeMode::ReplaceAll, 2),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (manager, config, id) =
                context_matching_library(dir.path(), "DISCIPLINE", ids).await;
            *manager.mock.lock().unwrap() = Some(|_, url, options| {
                if url == "https://api.vndb.org/kana/vn" {
                    return Ok(discipline_vndb_mock(options));
                }
                if url.ends_with("/appdetails") {
                    assert_eq!(options.query["appids"], "9");
                    return Ok(response(json!({"9":{"success":true,"data":{
                        "name":"Other title","short_description":"Supplemental summary"
                    }}})));
                }
                assert!(url.starts_with("https://shared.akamai.steamstatic.com/"));
                Ok(HttpResponse {
                    status: 200,
                    headers: Default::default(),
                    body: b"\xff\xd8\xff\xe0JPEG".to_vec(),
                })
            });
            let result = manager
                .auto_scrape_game(&id, &config, None, Some(mode))
                .await
                .unwrap();
            assert_eq!(result.status, AutoScrapeStatus::Succeeded);
            assert!(result.warnings.is_empty());
            assert_eq!(result.applied.len(), count);
            assert_eq!(result.applied[0].1, "v114");
            let game = manager.game(&id).unwrap();
            assert_eq!(game.title, "Discipline -The Record of a Crusade-");
            assert_eq!(game.external_ids["vndb"], "v114");
            if count == 2 {
                assert_eq!(result.applied[1].1, "9");
                assert_eq!(game.external_ids["steam"], "9");
                assert_eq!(game.summary.as_deref(), Some("Supplemental summary"));
            }
        }
    }

    #[tokio::test]
    async fn rom_scraping_passes_source_context_and_prefers_matching_platform() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("0045 - Game (Japan).nsp"), b"123456789").unwrap();
        let data = dir.path().join("data");
        let external = data.join("plugins/fixture");
        fs::create_dir_all(&external).unwrap();
        fs::write(
            external.join("plugin.toml"),
            manifest::tests::MANIFEST
                .replace("id = \"steam\"", "id = \"fixture\"")
                .replace(
                    "external_id_key = \"steam\"",
                    "external_id_key = \"fixture\"",
                )
                .replace(
                    "allowed_hosts",
                    "supported_platforms = [\"Switch\"]\nallowed_hosts",
                ),
        )
        .unwrap();
        fs::write(
            external.join("main.lua"),
            r#"local function assert_rom(ctx)
                assert(ctx.platform == "switch" and ctx.source_kind == "rom")
            end
            return {
                test = function(ctx)
                    assert(ctx.platform == nil and ctx.source_kind == nil and ctx.rom_file == nil)
                    return {ok = true, message = "ok"}
                end,
                search = function(ctx, query)
                    assert_rom(ctx)
                    assert(query == "Game")
                    return {
                        {id = "1", title = "Game", platforms = {"ps2"}},
                        {id = "2", title = "Game", platforms = {"SWITCH"}},
                    }
                end,
                fetch = function(ctx, req)
                    assert_rom(ctx)
                    assert(ctx.rom_file.file_name == "0045 - Game (Japan).nsp")
                    assert(ctx.rom_file.file_size == 9 and ctx.rom_file.crc32 == "CBF43926")
                    assert(req.id == "2")
                    return {external_id = req.id, metadata = {title = "Game"}}
                end,
            }"#,
        )
        .unwrap();
        let library = LibraryConfig {
            id: "rom".into(),
            name: "ROM".into(),
            slug: None,
            content_type: crate::config::LibraryContentType::Rom,
            platform: Some("switch".into()),
            paths: vec![repo],
            scan: Default::default(),
            scraper: ScraperConfig {
                providers: vec!["fixture".into()],
                ..Default::default()
            },
        };
        let catalog = crate::catalog::scan(std::slice::from_ref(&library), &data);
        assert_eq!(catalog.games.len(), 1);
        let id = catalog.games[0].id.clone();
        let manager = ScraperManager::load(data.clone(), Arc::new(RwLock::new(catalog)))
            .await
            .unwrap();
        manager.seed_test_library(&library);
        let capabilities = manager.plugin_capabilities();
        for (plugin, platforms) in [
            ("fixture", json!(["switch"])),
            ("bangumi", json!([])),
            ("steam", json!([])),
            ("vndb", json!(["pc"])),
            ("dlsite", json!(["pc"])),
            ("getchu", json!(["pc"])),
        ] {
            let capability = capabilities
                .iter()
                .find(|entry| entry["id"] == plugin)
                .unwrap();
            assert_eq!(capability["supported_platforms"], platforms, "{plugin}");
        }
        let config = &library.scraper;
        assert!(manager.test_plugin("fixture", config).await.unwrap().ok);
        let single = manager
            .search_game(&id, "fixture", config, Some("Game"))
            .await
            .unwrap();
        assert_eq!(single.candidates.len(), 2);
        let all = manager
            .search_game_all(&id, config, Some("Game"))
            .await
            .unwrap();
        assert!(all.errors.is_empty());
        assert_eq!(all.candidates[0].candidate.id, "2");

        let report = inspect_scrape(&data, &library, 1, true).await.unwrap();
        let item = &report["items"][0];
        assert_eq!(item["status"], "matched", "{item}");
        assert_eq!(item["match"]["external_id"], "2");
        let result = manager
            .auto_scrape_game(&id, config, None, None)
            .await
            .unwrap();
        assert_eq!(
            result.status,
            AutoScrapeStatus::Succeeded,
            "{:?}",
            result.warnings
        );
        assert_eq!(result.applied[0].1, "2");

        manager
            .apply_game(
                &id,
                "fixture",
                config,
                &FetchRequest::scrape("2".into(), false),
                ScrapeMode::ReplaceAll,
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn auto_scrape_and_inspect_agree_on_cross_subtitle_matches() {
        use crate::config::{ScanConfig, ScanMode};

        let folder = "陰陽騎士トワコ Animation";
        let title = "陰陽騎士トワコ～蛇神の淫魔調教～";
        let expected_score = 0.76 + 0.10 * (14.0 / 23.0) + 0.25;
        for ambiguous in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("repo");
            let root = repo.join("GAL").join("Lilith").join(folder);
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("game.exe"), b"game").unwrap();
            let data = dir.path().join("data");
            let external = data.join("plugins/vndb");
            fs::create_dir_all(&external).unwrap();
            fs::write(
                external.join("plugin.toml"),
                include_str!("../../../plugins/vndb/plugin.toml"),
            )
            .unwrap();
            fs::write(
                external.join("main.lua"),
                format!(
                    r#"return {{
                        search = function(_, query)
                            assert(query == "{folder}")
                            local candidates = {{
                                {{id = "v13015", title = "{title}", developers = {{"Black Lilith"}}}},
                            }}
                            if {ambiguous} then
                                candidates[2] = {{id = "v99999", title = "陰陽騎士トワコ～外伝～", developers = {{"Black Lilith"}}}}
                            end
                            return candidates
                        end,
                        fetch = function(_, req)
                            assert(not {ambiguous} and req.id == "v13015")
                            return {{external_id = req.id, metadata = {{title = "{title}"}}}}
                        end,
                    }}"#
                ),
            )
            .unwrap();
            let library = LibraryConfig {
                content_type: Default::default(),
                platform: None,
                slug: None,
                id: "pc".into(),
                name: "PC".into(),
                paths: vec![repo],
                scan: ScanConfig {
                    mode: ScanMode::FixedDepth,
                    depth: Some(3),
                    ..Default::default()
                },
                scraper: ScraperConfig {
                    providers: vec!["vndb".into()],
                    ..Default::default()
                },
            };
            let id = crate::catalog::compute_item_id(&library.id, &root);
            let catalog = Arc::new(RwLock::new(crate::catalog::scan(
                std::slice::from_ref(&library),
                &data,
            )));
            let manager = ScraperManager::load(data.clone(), catalog).await.unwrap();
            manager.seed_test_library(&library);

            let report = inspect_scrape(&data, &library, 2, true).await.unwrap();
            assert_eq!(report["processed"], 1);
            let item = &report["items"][0];
            assert_eq!(item["category_path"], json!(["GAL", "Lilith"]));
            let candidates = item["candidates"].as_array().unwrap();
            assert_eq!(candidates.len(), if ambiguous { 2 } else { 1 });
            for candidate in candidates {
                let score = candidate["score"].as_f64().unwrap();
                assert!((score - expected_score).abs() < 1e-12, "{candidate}");
            }

            let meta = data.join("meta").join(&id).join("meta.json");
            assert!(!meta.try_exists().unwrap());
            let result = manager
                .auto_scrape_game(&id, &library.scraper, None, None)
                .await
                .unwrap();
            if ambiguous {
                assert_eq!(item["status"], "rejected");
                assert_eq!(item["reason"], "ambiguous_match");
                assert!(item["match"].is_null());
                assert_eq!(candidates[0]["external_id"], "v13015");
                assert_eq!(candidates[1]["external_id"], "v99999");
                for candidate in candidates {
                    assert_eq!(candidate["rejection"], "ambiguous_match");
                    assert_eq!(candidate["accepted"], false);
                }
                assert_eq!(result.status, AutoScrapeStatus::Unmatched);
                assert!(result.applied.is_empty());
                assert!(!meta.try_exists().unwrap());
            } else {
                assert_eq!(item["status"], "matched");
                assert_eq!(item["match"]["external_id"], "v13015");
                assert_eq!(result.status, AutoScrapeStatus::Succeeded);
                assert_eq!(result.applied.len(), 1);
                assert_eq!(result.applied[0].1, "v13015");
                let persisted: Value = serde_json::from_slice(&fs::read(meta).unwrap()).unwrap();
                assert_eq!(persisted["external_ids"]["vndb"], "v13015");
            }
        }
    }

    #[tokio::test]
    async fn custom_manifest_marks_explicit_ids_for_matching() {
        let manifest = PluginManifest::parse(
            &manifest::tests::MANIFEST
                .replace("steam", "virtual")
                .replace(
                    "[[settings]]",
                    "id_patterns = [{ prefix = \"game\", separators = [\"#\"] }]\n[[settings]]",
                ),
            Some("virtual"),
        )
        .unwrap();
        let runtime = PluginRuntime::new(
            &manifest,
            r#"return {
                search = function() return {{ id = "123", title = "Unrelated Title" }} end,
                fetch = function() end,
            }"#
            .into(),
            &NetworkSettings::default(),
        )
        .unwrap();
        let titles = ["title".into()];
        let explicit = unique_embedded_id("GAME # 123", [&manifest]);
        let queries = provider_queries("virtual", explicit.as_ref(), &titles);
        assert_eq!(queries, [("GAME # 123", Some("123")), ("title", None)]);
        assert!(unique_embedded_id("game#123beta", [&manifest]).is_none());
        let mut scored = Vec::new();
        let matched = search_best(
            "virtual",
            &runtime,
            &PluginContext::default(),
            &queries,
            &[],
            &mut scored,
        )
        .await
        .unwrap();
        assert_eq!(matched, Some(0));
        assert!(scored[0].accepted);
        assert_eq!(scored[0].score, 1.0);
    }

    #[test]
    fn embedded_ids_require_boundaries_lengths_and_global_uniqueness() {
        let manifest = PluginManifest::parse(
            &manifest::tests::MANIFEST.replace(
                "[[settings]]",
                r#"id_patterns = [
                    { prefix = "rj", include_prefix = true, digit_lengths = [6, 8] },
                    { prefix = "vj", include_prefix = true, digit_lengths = [6, 8] }
                ]
                [[settings]]"#,
            ),
            Some("steam"),
        )
        .unwrap();
        let raw = "[rj123456] Game (RJ123456)";
        let explicit = unique_embedded_id(raw, [&manifest]).unwrap();
        assert_eq!(explicit.query, "RJ123456");
        let titles = build_search_queries(raw);
        assert_eq!(
            provider_queries("steam", Some(&explicit), &titles),
            [("RJ123456", Some("RJ123456")), ("Game", None)]
        );
        for query in [
            "XRJ123456",
            "Title_RJ123456",
            "RJ123456_suffix",
            "RJ123456beta",
            "界RJ123456",
            "RJ123456図",
            "RJ１２３４５６",
            "RJ12345",
            "RJ1234567",
            "RJ123456789",
        ] {
            assert!(unique_embedded_id(query, [&manifest]).is_none(), "{query}");
        }
        assert_eq!(
            unique_embedded_id("Title (vJ01234567)", [&manifest])
                .unwrap()
                .query,
            "VJ01234567"
        );
        let ambiguous = "[RJ123456] Game (vj01234567)";
        let titles = build_search_queries(ambiguous);
        let explicit = unique_embedded_id(ambiguous, [&manifest]);
        assert_eq!(
            provider_queries("steam", explicit.as_ref(), &titles),
            [("Game", None)]
        );

        let vndb =
            PluginManifest::parse(include_str!("../../../plugins/vndb/plugin.toml"), None).unwrap();
        assert!(unique_embedded_id("RJ123456 (v114)", [&manifest, &vndb]).is_none());
    }

    #[tokio::test]
    async fn embedded_ids_drive_auto_interactive_and_inspect_searches() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        let direct = repo.join("[xj123456] Direct Game");
        let ambiguous = repo.join("[XJ123456] Ambiguous Game (YJ01234567)");
        for root in [&direct, &ambiguous] {
            fs::create_dir_all(root).unwrap();
            fs::write(root.join("game.exe"), "game").unwrap();
        }
        let data = fixture.path().join("data");
        let plugin = data.join("plugins/virtual");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            manifest::tests::MANIFEST
                .replace("steam", "virtual")
                .replace(
                    "[[settings]]",
                    r#"id_patterns = [
                    { prefix = "xj", include_prefix = true, digit_lengths = [6, 8] },
                    { prefix = "yj", include_prefix = true, digit_lengths = [6, 8] }
                ]
                [[settings]]"#,
                ),
        )
        .unwrap();
        fs::write(
            plugin.join("main.lua"),
            r#"return {
                search = function(_, query)
                    if query == "XJ123456" then
                        return {{ id = "XJ123456", title = "Unrelated Title" }}
                    end
                    assert(query == "Ambiguous Game", query)
                    return {{ id = "XJ999999", title = query }}
                end,
                fetch = function(_, request)
                    assert(request.slots[6] == "screenshots")
                    return {external_id = request.id, metadata = {}}
                end,
            }"#,
        )
        .unwrap();
        let library = LibraryConfig {
            content_type: Default::default(),
            platform: None,
            slug: None,
            id: "pc".into(),
            name: "PC".into(),
            paths: vec![repo],
            scan: crate::config::ScanConfig {
                mode: crate::config::ScanMode::Flat,
                ..Default::default()
            },
            scraper: ScraperConfig {
                providers: vec!["virtual".into()],
                ..Default::default()
            },
        };
        let catalog = Arc::new(RwLock::new(crate::catalog::scan(
            std::slice::from_ref(&library),
            &data,
        )));
        let manager = ScraperManager::load(data.clone(), catalog).await.unwrap();
        manager.seed_test_library(&library);
        let report = inspect_scrape(&data, &library, 10, true).await.unwrap();
        for (root, expected) in [(&direct, "XJ123456"), (&ambiguous, "XJ999999")] {
            let id = crate::catalog::compute_item_id(&library.id, root);
            let inspected = report["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["folder_name"] == root.file_name().unwrap().to_str().unwrap())
                .unwrap();
            assert_eq!(inspected["match"]["external_id"], expected);
            let applied = manager
                .auto_scrape_game(&id, &library.scraper, None, None)
                .await
                .unwrap();
            assert_eq!(applied.status, AutoScrapeStatus::Succeeded);
            assert_eq!(applied.applied[0].1, expected);
        }
        let id = crate::catalog::compute_item_id(&library.id, &ambiguous);
        let query = Some("Identify (xJ123456)");
        for result in [
            manager
                .search_game(&id, "virtual", &library.scraper, query)
                .await
                .unwrap(),
            manager
                .search_game_all(&id, &library.scraper, query)
                .await
                .unwrap(),
        ] {
            assert_eq!(result.query, "XJ123456");
            assert_eq!(result.candidates[0].candidate.id, "XJ123456");
        }
    }

    #[tokio::test]
    async fn loads_embedded_plugins_and_reloads_valid_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let builtin = manager.list_plugins();
        assert!(
            manager.load_errors().is_empty(),
            "{}",
            serde_json::to_string(&manager.load_errors()).unwrap()
        );
        assert_eq!(
            builtin
                .iter()
                .map(|plugin| plugin.manifest.id.as_str())
                .collect::<Vec<_>>(),
            [
                "bangumi",
                "dlsite",
                "getchu",
                "gog",
                "hasheous",
                "libretro",
                "nintendo-switch",
                "steam",
                "vndb"
            ]
        );
        assert!(builtin
            .iter()
            .all(|plugin| matches!(plugin.source, PluginSource::Builtin)));
        let steam = dir.path().join("plugins/steam");
        let vndb = dir.path().join("plugins/vndb");
        let broken = dir.path().join("plugins/broken");
        for path in [&steam, &vndb, &broken] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(
            steam.join("plugin.toml"),
            include_str!("../../../plugins/steam/plugin.toml")
                .replace("name = \"Steam\"", "name = \"External Steam\""),
        )
        .unwrap();
        fs::write(
            steam.join("main.lua"),
            "return {search=function() end, fetch=function() end}",
        )
        .unwrap();
        fs::write(
            vndb.join("plugin.toml"),
            include_str!("../../../plugins/vndb/plugin.toml"),
        )
        .unwrap();
        fs::write(vndb.join("main.lua"), "return {search=1}").unwrap();
        fs::write(broken.join("plugin.toml"), "invalid").unwrap();
        fs::write(broken.join("main.lua"), "return {}").unwrap();
        manager.reload().await.unwrap();
        let plugins: BTreeMap<_, _> = manager
            .list_plugins()
            .into_iter()
            .map(|plugin| (plugin.manifest.id.clone(), plugin))
            .collect();
        assert_eq!(plugins["steam"].manifest.name, "External Steam");
        assert!(matches!(plugins["steam"].source, PluginSource::External));
        assert!(matches!(plugins["vndb"].source, PluginSource::Builtin));
        assert!(matches!(plugins["dlsite"].source, PluginSource::Builtin));
        assert!(matches!(plugins["getchu"].source, PluginSource::Builtin));
        assert_eq!(
            manager
                .load_errors()
                .iter()
                .map(|error| error.id.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["broken", "vndb"])
        );
    }

    #[tokio::test]
    async fn auto_applies_matches_and_serializes_same_item_writes() {
        use crate::config::{LibraryConfig, ScanConfig, ScanMode};

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let root = repo.join("Hades (v2.0)");
        let unmatched = repo.join("Unrelated");
        let japanese = repo.join("俺嫁！？");
        for path in [&root, &unmatched, &japanese] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("game.exe"), b"game").unwrap();
        }
        let data = dir.path().join("data");
        let external = data.join("plugins/steam");
        fs::create_dir_all(&external).unwrap();
        fs::write(
            external.join("plugin.toml"),
            include_str!("../../../plugins/steam/plugin.toml"),
        )
        .unwrap();
        fs::write(external.join("main.lua"), r#"
            return {
                search = function(ctx, query)
                    assert(ctx.external_ids.steam == nil)
                    if query == "俺嫁！？" then
                        return {
                            {id = "124", title = "Other Game", confidence = 0.99},
                            {id = "125", title = "My Bride", aliases = {"俺嫁！？"}},
                        }
                    end
                    assert(query == "Hades" or query == "Unrelated")
                    return {{id = "123", title = "Hades"}}
                end,
                fetch = function(ctx, req)
                    if req.id == "125" then
                        return { external_id = req.id, metadata = { title = "My Bride" } }
                    end
                    assert(req.id == "123")
                    return { external_id = req.id, metadata = { title = "Hades", summary = "Description" } }
                end
            }
        "#).unwrap();
        let config = ScraperConfig {
            providers: vec!["steam".into()],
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
                mode: ScanMode::Flat,
                ..Default::default()
            },
            scraper: config.clone(),
        };
        let catalog = Arc::new(RwLock::new(crate::catalog::scan(
            std::slice::from_ref(&library),
            &data,
        )));
        let manager = ScraperManager::load(data, catalog.clone()).await.unwrap();
        manager.seed_test_library(&library);
        let item_id = crate::catalog::compute_item_id("pc", &root);
        let unmatched = crate::catalog::compute_item_id("pc", &unmatched);
        let japanese = crate::catalog::compute_item_id("pc", &japanese);
        let result = manager
            .auto_scrape_game(&japanese, &config, Some("steam"), None)
            .await
            .unwrap();
        assert_eq!(result.status, AutoScrapeStatus::Succeeded);
        assert_eq!(result.applied[0].1, "125");
        assert_eq!(manager.game(&japanese).unwrap().title, "My Bride");
        assert_eq!(
            manager
                .auto_scrape_game(&unmatched, &config, None, None)
                .await
                .unwrap()
                .status,
            AutoScrapeStatus::Unmatched
        );
        assert!(
            !catalog
                .read()
                .unwrap()
                .get_game(&unmatched)
                .unwrap()
                .has_metadata
        );
        let lock = manager.lock_item(&item_id).await;
        let mut pending = std::pin::pin!(manager.auto_scrape_game(&item_id, &config, None, None));
        assert!(
            tokio::time::timeout(std::time::Duration::ZERO, &mut pending)
                .await
                .is_err()
        );
        drop(lock);
        let result = pending.await.unwrap();
        assert_eq!(result.status, AutoScrapeStatus::Succeeded);
        assert_eq!(result.applied[0].1, "123");
        assert_eq!(manager.game(&item_id).unwrap().external_ids["steam"], "123");
        assert_eq!(
            manager
                .auto_scrape_game(&item_id, &config, Some("steam"), None)
                .await
                .unwrap()
                .status,
            AutoScrapeStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn transport_errors_are_optional_for_all_http_entry_points() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let mut runtime = PluginRuntime::new(
            &manager.registry().plugin("steam").unwrap().manifest,
            r#"return {
                search = function(ctx, query)
                    local url = "https://store.steampowered.com/api/storesearch/"
                    local options = {allow_error = query == "optional"}
                    for _, name in ipairs({"get", "post"}) do
                        local response = arcadock.http[name](url, options)
                        assert(response.status == 0 and response.error == "mock timeout")
                        assert(response.body == "" and next(response.headers) == nil)
                    end
                    local response = arcadock.http.request({method = "GET", url = url, allow_error = true})
                    assert(response.status == 0 and response.error == "mock timeout")
                    return {}
                end
            }"#.into(),
            manager.registry().settings.network(),
        ).unwrap();
        runtime.http.mock = Some(|_, _, _| Err("mock timeout"));
        let ctx = PluginContext::default();
        assert!(runtime
            .call_search(&ctx, "optional")
            .await
            .unwrap()
            .is_empty());
        assert!(runtime
            .call_search(&ctx, "strict")
            .await
            .unwrap_err()
            .to_string()
            .contains("mock timeout"));
    }

    fn response(body: Value) -> HttpResponse {
        HttpResponse {
            status: 200,
            headers: Default::default(),
            body: serde_json::to_vec(&body).unwrap(),
        }
    }

    fn bangumi_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(
            options.headers["User-Agent"],
            "Arcadock/0.1 (https://github.com/arcadock)"
        );
        let auth = options.headers.get("Authorization").map(String::as_str);
        let subject = json!({
            "id": 716, "name": "日本語の題名", "name_cn": "中文译名",
            "date": "2008-04-01", "summary": "  简介\n",
            "images": {"large": "https://lain.bgm.tv/large", "common": "https://lain.bgm.tv/common"},
            "meta_tags": ["冒险", "剧情"], "tags": [{"name": "剧情"}, {"name": "单人"}],
            "infobox": [
                {"key": "开发", "value": "Studio"},
                {"key": "开发商", "value": [{"v": "Co-studio"}]},
                {"key": "发行", "value": [{"v": "Publisher A"}, {"v": "Publisher B"}]},
                {"key": "发行商", "value": "Publisher C"}
            ]
        });
        match (method, url) {
            ("POST", "https://api.bgm.tv/v0/search/subjects?limit=10") => {
                assert_eq!(options.headers["Content-Type"], "application/json");
                let body: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
                let mut expected = json!({"keyword": "Game", "filter": {"type": [4]}});
                match auth {
                    None => expected["filter"]["nsfw"] = json!(false),
                    Some("Bearer valid") => {}
                    _ => panic!("unexpected search credentials"),
                }
                assert_eq!(body, expected);
                Ok(response(json!({"data": [subject]})))
            }
            ("GET", "https://api.bgm.tv/v0/subjects/716") => {
                assert!(auth.is_none());
                Ok(response(subject))
            }
            ("GET", "https://api.bgm.tv/v0/me") => {
                let mut result = response(json!({}));
                match auth {
                    Some("Bearer valid") => {}
                    Some("Bearer expired") => result.status = 401,
                    _ => panic!("expected connectivity test credentials"),
                }
                Ok(result)
            }
            _ => panic!("unexpected Bangumi request: {method} {url}"),
        }
    }

    #[tokio::test]
    async fn bangumi_search_fetch_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("bangumi").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(bangumi_mock);

        ctx.language = "zh-Hans".into();
        let keyword = runtime.call_search(&ctx, "Game").await.unwrap();
        assert_eq!(keyword.len(), 1);
        assert_eq!(keyword[0].id, "716");
        assert_eq!(keyword[0].title, "中文译名");
        assert_eq!(keyword[0].aliases, ["日本語の題名"]);
        assert_eq!(keyword[0].year.as_deref(), Some("2008"));
        assert_eq!(
            keyword[0].thumb_url.as_deref(),
            Some("https://lain.bgm.tv/common")
        );
        assert_eq!(keyword[0].confidence, None);
        ctx.language = "zh-Hant".into();
        for query in ["bgm:716", "bgm=716"] {
            let direct = runtime.call_search(&ctx, query).await.unwrap();
            assert_eq!(direct.len(), 1);
            assert_eq!(direct[0].id, "716");
            assert_eq!(direct[0].title, "中文译名");
            assert_eq!(direct[0].confidence, Some(1.0));
        }
        ctx.language = "ja".into();
        ctx.external_ids.insert("bangumi".into(), "716".into());
        let saved = runtime.call_search(&ctx, "Game").await.unwrap();
        assert_eq!(saved[0].title, "日本語の題名");
        assert_eq!(saved[0].aliases, ["中文译名"]);
        assert_eq!(saved[0].confidence, Some(1.0));

        ctx.language = "zh-Hans".into();
        let mut request = all_artwork("716");
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, "716");
        assert_eq!(payload.metadata.title.as_deref(), Some("中文译名"));
        assert_eq!(
            payload.metadata.details.original_title.as_deref(),
            Some("日本語の題名")
        );
        assert_eq!(
            payload.metadata.details.release_date.as_deref(),
            Some("2008-04-01")
        );
        assert_eq!(payload.metadata.summary.as_deref(), Some("简介"));
        assert_eq!(payload.metadata.details.developers, ["Studio", "Co-studio"]);
        assert_eq!(
            payload.metadata.details.publishers,
            ["Publisher A", "Publisher B", "Publisher C"]
        );
        assert_eq!(payload.metadata.tags, ["冒险", "剧情", "单人"]);
        assert_eq!(
            urls(&payload, "cover_p"),
            ["https://lain.bgm.tv/large", "https://lain.bgm.tv/common"]
        );
        assert_eq!(payload.assets.len(), 1);
        request.slots = vec!["hero".into()];
        assert!(runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .is_empty());

        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(status.ok);
        assert_eq!(status.message, "Bangumi 连接正常");
        ctx.external_ids.clear();
        ctx.settings.insert("access_token".into(), json!("valid"));
        ctx.settings.insert("include_nsfw".into(), json!(true));
        assert_eq!(runtime.call_search(&ctx, "Game").await.unwrap().len(), 1);
        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(status.ok);
        assert_eq!(status.message, "Bangumi 连接与 Access Token 校验正常");
        ctx.settings.insert("access_token".into(), json!("expired"));
        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(!status.ok);
        assert_eq!(status.message, "Bangumi Access Token 无效或已过期");
    }

    fn gog_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        let query = options.query;
        match url {
            "https://catalog.gog.com/v1/catalog" => {
                assert_eq!(query["productType"], "in:game,pack");
                match (
                    query["query"].as_str().unwrap(),
                    query["limit"].as_u64().unwrap(),
                ) {
                    ("Witcher", 1) => {
                        assert_eq!(query["locale"], "ja-JP");
                        let mut result = response(json!({}));
                        match query["countryCode"].as_str().unwrap() {
                            "CN" => {}
                            "JP" => result.status = 503,
                            country => panic!("unexpected GOG country: {country}"),
                        }
                        Ok(result)
                    }
                    ("Witcher" | "the_witcher", 10) => {
                        assert_eq!(query["countryCode"], "CN");
                        assert_eq!(query["locale"], "zh-Hans");
                        Ok(response(json!({"products": [
                            {"id": 1, "title": "Another game", "releaseDate": "2015-05-18",
                             "coverVertical": "//images.gog-statics.com/other"},
                            {"id": 1207658930, "title": "巫师", "slug": "the_witcher_2", "releaseDate": "2012.04.17",
                             "developers": ["Studio"], "publishers": ["Publisher"],
                             "coverVertical": "//images.gog-statics.com/poster",
                             "coverHorizontal": "//images.gog-statics.com/wide"}
                        ]})))
                    }
                    _ => panic!("unexpected GOG Catalog query: {query:?}"),
                }
            }
            "https://api.gog.com/products/1207658930" => {
                assert_eq!(query["expand"], "description,screenshots");
                match query["locale"].as_str().unwrap() {
                    "zh-Hans" => Ok(response(json!({
                        "id": 1207658930, "title": "巫师", "slug": "the_witcher",
                        "description": {"lead": " <p> </p> ", "full": ""},
                        "genres": [{"name": "角色扮演"}, {"name": "角色扮演"}, {"name": "冒险"}],
                        "images": {
                            "background": "//images-1.gog-statics.com/hero",
                            "logo": "//images-2.gog-statics.com/logo",
                            "logo2x": "//images-2.gog-statics.com/logo2x",
                            "icon": "//images-3.gog-statics.com/icon",
                            "sidebarIcon2x": "//images-3.gog-statics.com/sidebar"
                        },
                        "screenshots": (0_u8..18).map(|index| json!({
                            "formatted_images": [
                                {"image_url": ""},
                                {"image_url": format!("//images-4.gog-statics.com/{}", index.saturating_sub(1))}
                            ]
                        })).collect::<Vec<_>>()
                    }))),
                    "en-US" => Ok(response(json!({
                        "id": 1207658930, "title": "The Witcher",
                        "description": {"full": "  <p>A <b>monster hunter</b>.</p>  "}
                    }))),
                    language => panic!("unexpected GOG product locale: {language}"),
                }
            }
            _ => panic!("unexpected GOG URL: {url}"),
        }
    }

    #[tokio::test]
    async fn gog_search_fetch_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("gog").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(gog_mock);
        ctx.language = "zh-Hans".into();
        let results = runtime.call_search(&ctx, "Witcher").await.unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].year.as_deref(), Some("2015"));
        let game = &results[1];
        assert_eq!(game.id, "1207658930");
        assert_eq!(game.title, "巫师");
        assert_eq!(game.aliases, ["the witcher 2"]);
        assert_eq!(game.year.as_deref(), Some("2012"));
        assert_eq!(game.developers, ["Studio"]);
        assert_eq!(game.publishers, ["Publisher"]);
        assert_eq!(
            game.thumb_url.as_deref(),
            Some("https://images.gog-statics.com/poster")
        );

        for query in ["gog:1207658930", "gog=1207658930", "Witcher"] {
            if query == "Witcher" {
                ctx.external_ids.insert("gog".into(), game.id.clone());
            }
            let results = runtime.call_search(&ctx, query).await.unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].id, game.id);
            assert_eq!(results[0].title, "巫师");
            assert_eq!(
                results[0].thumb_url.as_deref(),
                Some("https://images-3.gog-statics.com/icon")
            );
            assert_eq!(results[0].confidence, Some(1.0));
        }

        ctx.fallback_language = Some("en".into());
        let mut request = all_artwork(&game.id);
        request.slots.push("screenshots".into());
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, game.id);
        assert_eq!(payload.metadata.title.as_deref(), Some("巫师"));
        assert_eq!(
            payload.metadata.summary.as_deref(),
            Some("A monster hunter.")
        );
        assert_eq!(
            payload.metadata.details.release_date.as_deref(),
            Some("2012-04-17")
        );
        assert_eq!(payload.metadata.details.developers, ["Studio"]);
        assert_eq!(payload.metadata.details.publishers, ["Publisher"]);
        assert_eq!(payload.metadata.tags, ["角色扮演", "冒险"]);
        for (slot, url) in [
            ("cover_p", "https://images.gog-statics.com/poster"),
            ("cover_wide", "https://images.gog-statics.com/wide"),
            ("hero", "https://images-1.gog-statics.com/hero"),
            ("logo", "https://images-2.gog-statics.com/logo2x"),
            ("icon", "https://images-3.gog-statics.com/icon"),
        ] {
            assert_eq!(urls(&payload, slot), [url]);
        }
        assert_eq!(payload.assets.len(), 6);
        assert_eq!(
            urls(&payload, "screenshots"),
            (0..16)
                .map(|index| format!("https://images-4.gog-statics.com/{index}"))
                .collect::<Vec<_>>()
        );
        request.slots = vec!["hero".into()];
        assert_eq!(
            runtime
                .call_fetch(&ctx, &request)
                .await
                .unwrap()
                .assets
                .len(),
            1
        );
        request.want_artwork = false;
        assert!(runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .is_empty());
        request.id = "invalid".into();
        assert!(runtime.call_fetch(&ctx, &request).await.is_err());

        ctx.language = "ja".into();
        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(status.ok);
        assert_eq!(status.message, "GOG Catalog 连接正常");
        ctx.settings.insert("country_code".into(), json!("JP"));
        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(!status.ok);
        assert_eq!(status.message, "GOG Catalog HTTP 503");
    }

    fn nintendo_switch_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        let body = match url {
            "https://raw.githubusercontent.com/blawar/titledb/master/CN.zh.json" => json!({
                "70010000026376": {
                    "id": "0100EB40103EA000", "nsuId": 70010000026376u64,
                    "name": "Switch 游戏", "description": "国行简介",
                    "publisher": "国行发行", "developer": "国行开发",
                    "category": ["其他"], "releaseDate": 20201104,
                    "bannerUrl": "https://img-eshop.cdn.nintendo.net/i/banner.jpg",
                    "iconUrl": "https://img-eshop.cdn.nintendo.net/i/icon.jpg",
                    "screenshots": (0..18).map(|i| format!(
                        "https://img-eshop.cdn.nintendo.net/i/{i}.jpg"
                    )).collect::<Vec<_>>()
                }
            }),
            "https://www.nintendo.com/hk/data/json/switch_software.json" => json!([
                {
                    "title": "Switch 遊戲", "title_sc": "Switch 游戏",
                    "maker_publisher": "任天堂", "release_date": "2022.6.24",
                    "category": "動作", "category_sc": "动作",
                    "link": "https://store.nintendo.com.hk/70010000050752",
                    "thumb_img": "70010000050752.jpeg", "thumb_img_sc": "switch-sc.jpeg"
                },
                {
                    "title": "Switch 重複",
                    "link": "https://store.nintendo.com.hk/70010000026376?lang=zh"
                },
                { "title": "Switch 無識別碼" }
            ]),
            "https://search.nintendo.jp/nintendo_soft/search.json" => {
                assert_eq!(options.query["opt_hard"], "1_HAC");
                let query = options.query["q"].as_str().unwrap();
                if query == "zelda" {
                    assert_eq!(options.query["limit"], 1);
                    return Ok(response(json!({})));
                }
                assert_eq!(options.query["limit"], 10);
                if query == "游戏" {
                    return Err("fixture transport failure");
                }
                assert!(matches!(query, "Switch" | "70010000084617"));
                json!({
                    "result": { "items": [{
                        "id": "70010000084617", "title": "スイッチ",
                        "maker": "任天堂", "pdate": "2024-06-21 15:00:00",
                        "genre": ["アクション"], "text": "日本語の紹介", "iurl": "jp-cover"
                    }] }
                })
            }
            _ => panic!("unexpected Nintendo Switch URL: {url}"),
        };
        Ok(response(body))
    }

    #[tokio::test]
    async fn nintendo_switch_search_fetch_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("nintendo-switch").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(nintendo_switch_mock);
        ctx.language = "zh-Hans".into();
        let results = runtime.call_search(&ctx, "0100eb40103ea000").await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "cn:70010000026376");
        assert_eq!(results[0].confidence, Some(1.0));

        let nsuid_results = runtime
            .call_search(&ctx, "nsuid:70010000026376")
            .await
            .unwrap();
        assert_eq!(nsuid_results.len(), 1);
        assert_eq!(nsuid_results[0].id, "70010000026376");
        assert_eq!(nsuid_results[0].confidence, Some(1.0));
        let bare_payload = runtime
            .call_fetch(&ctx, &all_artwork(&nsuid_results[0].id))
            .await
            .unwrap();
        assert_eq!(bare_payload.external_id, "cn:70010000026376");

        let mut request = all_artwork(&results[0].id);
        request.slots.push("screenshots".into());
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, "cn:70010000026376");
        assert_eq!(payload.metadata.summary.as_deref(), Some("国行简介"));
        assert_eq!(
            payload.metadata.details.release_date.as_deref(),
            Some("2020-11-04")
        );
        assert_eq!(payload.metadata.details.developers, ["国行开发"]);
        assert_eq!(payload.metadata.details.publishers, ["国行发行"]);
        assert_eq!(payload.metadata.tags, ["其他"]);
        for slot in ["cover_wide", "hero"] {
            assert_eq!(
                urls(&payload, slot),
                ["https://img-eshop.cdn.nintendo.net/i/banner.jpg"]
            );
        }
        for slot in ["cover_p", "icon"] {
            assert_eq!(
                urls(&payload, slot),
                ["https://img-eshop.cdn.nintendo.net/i/icon.jpg"]
            );
        }
        assert_eq!(
            urls(&payload, "screenshots"),
            (0..16)
                .map(|index| format!("https://img-eshop.cdn.nintendo.net/i/{index}.jpg"))
                .collect::<Vec<_>>()
        );

        let results = runtime.call_search(&ctx, "游戏").await.unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].id, "cn:70010000026376");
        assert_eq!(results[1].id, "hk:70010000050752");
        assert_eq!(results[1].title, "Switch 游戏");
        assert_eq!(
            results[1].thumb_url.as_deref(),
            Some("https://www.nintendo.com/hk/switch/img/switch-sc.jpeg")
        );

        ctx.language = "zh-Hant".into();
        let results = runtime.call_search(&ctx, "Switch").await.unwrap();
        assert_eq!(
            results
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [
                "hk:70010000050752",
                "hk:70010000026376",
                "jp:70010000084617"
            ]
        );
        assert_eq!(results[0].title, "Switch 遊戲");
        assert_eq!(results[0].year.as_deref(), Some("2022"));
        for query in ["nsuid:70010000050752", "nsuid=70010000050752"] {
            let direct = runtime.call_search(&ctx, query).await.unwrap();
            assert_eq!(direct[0].id, "70010000050752");
            assert_eq!(direct[0].confidence, Some(1.0));
        }
        request.id = "70010000050752".into();
        request.slots = vec!["cover_p".into()];
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, results[0].id);
        assert_eq!(payload.metadata.title.as_deref(), Some("Switch 遊戲"));
        assert_eq!(
            payload.metadata.details.release_date.as_deref(),
            Some("2022-06-24")
        );
        assert_eq!(payload.metadata.tags, ["動作"]);
        assert_eq!(payload.assets.len(), 1);
        assert_eq!(
            urls(&payload, "cover_p"),
            ["https://www.nintendo.com/hk/switch/img/70010000050752.jpeg"]
        );

        ctx.language = "ja".into();
        let results = runtime.call_search(&ctx, "Switch").await.unwrap();
        assert_eq!(results[0].id, "jp:70010000084617");
        assert_eq!(results[0].title, "スイッチ");
        let cover = "https://img-eshop.cdn.nintendo.net/i/jp-cover.jpg";
        assert_eq!(results[0].thumb_url.as_deref(), Some(cover));
        ctx.settings.insert("region".into(), json!("cn"));
        let overridden = runtime.call_search(&ctx, "Switch").await.unwrap();
        assert_eq!(overridden[0].id, "cn:70010000026376");

        ctx.external_ids
            .insert("nintendo_switch".into(), results[0].id.clone());
        let direct = runtime.call_search(&ctx, "Folder").await.unwrap();
        assert_eq!(direct[0].id, results[0].id);
        assert_eq!(direct[0].confidence, Some(1.0));
        request.id = results[0].id.clone();
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.metadata.summary.as_deref(), Some("日本語の紹介"));
        assert_eq!(
            payload.metadata.details.release_date.as_deref(),
            Some("2024-06-21")
        );
        assert_eq!(payload.metadata.details.publishers, ["任天堂"]);
        assert_eq!(payload.metadata.tags, ["アクション"]);
        assert_eq!(urls(&payload, "cover_p"), [cover]);
        request.want_artwork = false;
        assert!(runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .is_empty());

        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(status.ok);
        assert_eq!(status.message, "Switch 官方搜索接口连接正常");
        runtime.http.mock = Some(|method, url, options| {
            let mut result = nintendo_switch_mock(method, url, options)?;
            result.status = 503;
            Ok(result)
        });
        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(!status.ok);
        assert_eq!(status.message, "Switch 官方搜索 HTTP 503");
    }
    const LIBRETRO_GBA: &str =
        "https://thumbnails.libretro.com/Nintendo%20-%20Game%20Boy%20Advance";
    const LIBRETRO_MINISH_USA: &str =
        "Legend%20of%20Zelda%2C%20The%20-%20The%20Minish%20Cap%20%28USA%29.png";

    fn libretro_mock(
        method: &str,
        url: &str,
        _options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        assert_eq!(url, format!("{LIBRETRO_GBA}/Named_Boxarts/"));
        let mut index = format!(
            r#"<a href="{LIBRETRO_MINISH_USA}">Legend of Zelda, The - The Minish Cap (USA).png</a>"#
        );
        for region in [
            "Europe",
            "Japan",
            "Taiwan",
            "China",
            "World",
            "Hong%20Kong",
            "Asia",
        ] {
            index.push_str(&format!(
                r#"<a href="Legend%20of%20Zelda%2C%20The%20-%20The%20Minish%20Cap%20%28{region}%29%20%5BRev%201%5D.png">game</a>"#
            ));
        }
        index.push_str(
            r#"
<a href="Minish%20Cap%20%28Europe%29.png">exact</a>
<a href="Minish%20Caps%20%28China%29.png">substring</a>
<a href="Minish%20Capsule%20%28Europe%29.png">lower-ranked substring</a>
<a href="https://thumbnails.libretro.com/Minish%20Cap.png">absolute</a>
<a href="//thumbnails.libretro.com/Minish%20Cap.png">protocol relative</a>
<a href="subdir/Minish%20Cap.png">subdirectory</a>
<a href="subdir%2fMinish%20Cap.png">encoded subdirectory</a>
<a href="Minish%20Cap.png/">directory</a>
<a href="Minish%20Cap.jpg">other extension</a>
<a href="%E5%A1%9E%E7%88%BE%E9%81%94%20&amp;%20%E5%B8%BD%E5%AD%90%20%5BTaiwan%5D.png">中文</a>
"#,
        );
        Ok(HttpResponse {
            status: 200,
            headers: Default::default(),
            body: index.into_bytes(),
        })
    }

    #[tokio::test]
    async fn hasheous_search_fetch_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("hasheous").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        ctx.platform = Some("nes".into());
        runtime.http.mock = Some(|_, url, _| panic!("unexpected HTTP request: {url}"));
        for query in [
            "Super Mario Bros.",
            "crc:1234567",
            "crc:123456789",
            "crc:1234567g",
        ] {
            assert!(runtime.call_search(&ctx, query).await.unwrap().is_empty());
        }

        runtime.http.mock = Some(|method, url, _| {
            assert_eq!(method, "GET");
            let (status, body) = match url {
                "https://hasheous.org/api/v1/Lookup/ByHash/crc/D445F698?returnAllSources=true" => (
                    200,
                    json!({
                        "id": 42,
                        "name": "Super Mario Bros.",
                        "publisher": { "name": "Nintendo" },
                        "attributes": [
                            { "attributeName": "AIDescription", "value": "# Overview\nA **classic** platformer.\n## Gameplay\nPlay as *Mario*." },
                            { "attributeName": "Logo", "value": "518097" }
                        ]
                    }),
                ),
                "https://hasheous.org/api/v1/Lookup/ByHash/crc/00000000?returnAllSources=true" => {
                    (404, json!({ "name": "Not found" }))
                }
                "https://hasheous.org/api/v1/Healthcheck" => (200, json!(null)),
                _ => panic!("unexpected HTTP request: {url}"),
            };
            Ok(HttpResponse {
                status,
                headers: Default::default(),
                body: body.to_string().into_bytes(),
            })
        });
        ctx.rom_file = Some(runtime::RomFileHint {
            file_name: "Super Mario Bros.nes".into(),
            file_size: 40976,
            crc32: "d445f698".into(),
        });
        let candidates = runtime
            .call_search(&ctx, "Super Mario Bros.")
            .await
            .unwrap();
        let logo = "https://hasheous.org/api/v1/images/518097";
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, "D445F698");
        assert_eq!(candidates[0].title, "Super Mario Bros.");
        assert_eq!(candidates[0].confidence, Some(1.0));
        assert_eq!(candidates[0].thumb_url.as_deref(), Some(logo));

        ctx.external_ids
            .insert("hasheous".into(), "00000000".into());
        assert!(runtime.call_search(&ctx, "Mario").await.unwrap().is_empty());
        let candidates = runtime.call_search(&ctx, "crc = d445f698").await.unwrap();
        assert_eq!(candidates[0].id, "D445F698");

        let mut request = FetchRequest::scrape("d445f698".into(), true);
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, "D445F698");
        assert_eq!(payload.metadata.title.as_deref(), Some("Super Mario Bros."));
        assert_eq!(
            payload.metadata.summary.as_deref(),
            Some("Overview\nA classic platformer.\nGameplay\nPlay as Mario.")
        );
        assert_eq!(payload.metadata.details.publishers, ["Nintendo"]);
        assert_eq!(payload.assets.len(), 2);
        assert_eq!(urls(&payload, "cover_p"), [logo]);
        assert_eq!(urls(&payload, "logo"), [logo]);
        request.slots = vec!["logo".into()];
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.assets.len(), 1);
        assert_eq!(urls(&payload, "logo"), [logo]);
        request.want_artwork = false;
        assert!(runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .is_empty());

        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(status.ok);
        assert_eq!(status.message, "Hasheous 服务连接正常");
    }

    #[tokio::test]
    async fn libretro_search_fetch_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let plugin = registry.plugin("libretro").unwrap();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                plugin,
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(libretro_mock);
        ctx.platform = Some("gba".into());
        assert_eq!(ctx.settings["region_priority"], "auto");

        for (language, priority, first) in [
            ("zh-Hans", "auto", "China"),
            ("zh-Hant", "auto", "China"),
            ("ja", "auto", "Japan"),
            ("en", "auto", "USA"),
            ("en", "zh", "China"),
            ("en", "jp", "Japan"),
            ("zh-Hant", "us", "USA"),
            ("ja", "eu", "Europe"),
        ] {
            ctx.language = language.into();
            ctx.settings
                .insert("region_priority".into(), json!(priority));
            let results = runtime
                .call_search(&ctx, "The Legend of Zelda Minish Cap")
                .await
                .unwrap();
            assert_eq!(results.len(), 8);
            assert_eq!(results[0].subtitle.as_deref(), Some(first));
            assert_eq!(results[0].title, "Legend of Zelda, The - The Minish Cap");
        }

        ctx.settings.insert("region_priority".into(), json!("zh"));
        let results = runtime.call_search(&ctx, "Minish Cap").await.unwrap();
        assert_eq!(results.len(), 10);
        assert_eq!(results[0].title, "Minish Cap");
        let regions: Vec<_> = results[1..9]
            .iter()
            .map(|game| game.subtitle.as_deref().unwrap())
            .collect();
        assert_eq!(
            regions,
            [
                "China",
                "Taiwan",
                "Hong Kong",
                "Asia",
                "Japan",
                "USA",
                "World",
                "Europe"
            ]
        );
        assert_eq!(results[9].title, "Minish Caps");
        let game = &results[6];
        let cover = format!("{LIBRETRO_GBA}/Named_Boxarts/{LIBRETRO_MINISH_USA}");
        assert_eq!(game.id, format!("gba|{LIBRETRO_MINISH_USA}"));
        assert_eq!(game.thumb_url.as_deref(), Some(cover.as_str()));
        assert_eq!(game.platforms, ["gba"]);

        let localized = runtime.call_search(&ctx, "塞爾達 帽子").await.unwrap();
        assert_eq!(localized.len(), 1);
        assert_eq!(localized[0].title, "塞爾達 & 帽子");
        assert_eq!(localized[0].subtitle.as_deref(), Some("Taiwan"));
        assert!(localized[0].id.contains("%20&%20"));
        assert!(runtime
            .call_search(&ctx, "unmatched")
            .await
            .unwrap()
            .is_empty());

        let mut request = FetchRequest::scrape(game.id.clone(), true);
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, game.id);
        assert_eq!(payload.metadata.title.as_deref(), Some(game.title.as_str()));
        assert_eq!(payload.assets.len(), 2);
        assert_eq!(urls(&payload, "cover_p"), [cover]);
        assert_eq!(
            urls(&payload, "screenshots"),
            ["Named_Snaps", "Named_Titles"]
                .map(|folder| format!("{LIBRETRO_GBA}/{folder}/{LIBRETRO_MINISH_USA}"))
        );
        request.slots = vec!["screenshots".into()];
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.assets.len(), 1);
        assert!(payload.assets.contains_key("screenshots"));
        request.want_artwork = false;
        assert!(runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .is_empty());

        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(status.ok);
        assert_eq!(status.message, "Libretro Thumbnails 连接正常");
        runtime.http.mock = Some(|method, url, _| {
            let mut response = libretro_mock(method, url, HttpOptions::default())?;
            response.status = 503;
            Ok(response)
        });
        let status = runtime.call_test(&ctx).await.unwrap();
        assert!(!status.ok);
        assert_eq!(status.message, "Libretro Thumbnails HTTP 503");
    }

    #[tokio::test]
    async fn libretro_rejects_invalid_platforms_and_filenames_without_http() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("libretro").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(|_, _, _| panic!("invalid input reached Libretro CDN"));
        for platform in [
            None,
            Some("pc"),
            Some("dos"),
            Some("switch"),
            Some("unknown"),
        ] {
            ctx.platform = platform.map(str::to_owned);
            assert!(runtime
                .call_search(&ctx, "Minish Cap")
                .await
                .unwrap()
                .is_empty());
        }
        for id in [
            "missing-separator.png",
            "unknown|game.png",
            "gba|game.jpg",
            "gba|../game.png",
            r"gba|subdir\game.png",
            "gba|%2E%2E.png",
            "gba|subdir%2Fgame.png",
            "gba|subdir%5Cgame.png",
            "gba|game%zz.png",
            "gba|game?query.png",
        ] {
            let request = FetchRequest::scrape(id.into(), true);
            assert!(runtime.call_fetch(&ctx, &request).await.is_err(), "{id}");
        }
    }

    fn steam_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        if url.ends_with("/storesearch/") {
            assert_eq!(options.query["l"], "schinese");
            assert_eq!(options.query["cc"], "hk");
            assert!(matches!(
                options.query["term"].as_str(),
                Some("Hades" | "Steam" | "011603")
            ));
            let mut items = vec![json!({"id": 1, "type": "sub", "name": "Bundle"})];
            for id in 20..32 {
                items.push(json!({"id": id, "type": "app", "name": "Hades"}));
            }
            return Ok(response(json!({"items": items})));
        }
        if url.ends_with("/appdetails") {
            assert_eq!(options.query["appids"], "20");
            return Ok(response(json!({"20": {"success": true, "data": {
                "name": "Hades", "short_description": "<b>Lead</b><br>Follow &amp; win",
                "genres": [{"description": "Action"}], "categories": [{"description": "Action"}, {"description": "Single-player"}]
            }}})));
        }
        assert!(url.starts_with("https://www.steamgriddb.com/api/v2/"));
        let authorization = &options.headers["Authorization"];
        if authorization == "Bearer timeout" {
            return Err("plugin HTTP request failed");
        }
        if authorization == "Bearer invalid" {
            return Ok(HttpResponse {
                status: 401,
                ..response(json!({}))
            });
        }
        if authorization == "Bearer malformed" {
            return Ok(HttpResponse {
                body: b"not JSON".to_vec(),
                ..response(json!({}))
            });
        }
        assert!(authorization == "Bearer valid" || authorization == "Bearer partial");
        if url.contains("/games/steam/") {
            return Ok(response(json!({"success": true, "data": {"id": 55}})));
        }
        assert!(url.ends_with("/game/55"));
        let kind = url.split('/').rev().nth(2).unwrap();
        if authorization == "Bearer partial" && kind == "heroes" {
            return Ok(HttpResponse {
                status: 429,
                ..response(json!({}))
            });
        }
        let url_key = if kind == "grids" {
            options.query["dimensions"].as_str().unwrap()
        } else {
            kind
        };
        Ok(response(json!({"success": true, "data": [
            {"score": 1, "url": "https://cdn2.steamgriddb.com/lower"},
            {"score": 5, "url": format!("https://cdn2.steamgriddb.com/{url_key}")}
        ]})))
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

    #[tokio::test]
    async fn steam_search_fetch_enhancement_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("steam").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(steam_mock);
        ctx.settings.insert("region".into(), json!("hk"));
        let keyword = runtime.call_search(&ctx, "Hades").await.unwrap();
        assert_eq!(keyword.len(), 10);
        assert_eq!(keyword[0].id, "20");
        let numeric = runtime.call_search(&ctx, "011603").await.unwrap();
        assert_eq!(numeric[0].confidence, None);
        let direct = runtime.call_search(&ctx, "appid:20").await.unwrap();
        let poster = Some(
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/20/library_600x900.jpg",
        );
        assert_eq!(keyword[0].thumb_url.as_deref(), poster);
        assert_eq!(direct[0].thumb_url.as_deref(), poster);
        assert_eq!(direct[0].confidence, Some(1.0));
        ctx.external_ids.insert("steam".into(), "20".into());
        assert_eq!(
            runtime.call_search(&ctx, "Folder").await.unwrap()[0].id,
            "20"
        );
        assert!(runtime.call_test(&ctx).await.unwrap().ok);
        let request = all_artwork("20");
        let plain = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(plain.external_id, "20");
        assert_eq!(
            plain.metadata.summary.as_deref(),
            Some("Lead\nFollow & win")
        );
        assert_eq!(plain.metadata.tags, ["Action", "Single-player"]);
        assert_eq!(urls(&plain, "cover_p").len(), 2);
        assert!(!plain.assets.contains_key("icon"));

        ctx.settings
            .insert("steamgriddb_api_key".into(), json!("valid"));
        let enriched = runtime.call_fetch(&ctx, &request).await.unwrap();
        for (slot, expected) in [
            ("cover_p", "600x900"),
            ("cover_wide", "920x430,460x215"),
            ("hero", "heroes"),
            ("logo", "logos"),
            ("icon", "icons"),
        ] {
            assert_eq!(
                urls(&enriched, slot)[0],
                format!("https://cdn2.steamgriddb.com/{expected}")
            );
        }
        assert_eq!(&urls(&enriched, "cover_p")[1..], urls(&plain, "cover_p"));
        let test = runtime.call_test(&ctx).await.unwrap();
        assert!(
            test.ok && test.message.contains("Steam Store") && test.message.contains("SteamGridDB")
        );
        ctx.settings
            .insert("steamgriddb_api_key".into(), json!("partial"));
        let partial = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(urls(&partial, "hero"), urls(&plain, "hero"));
        assert_eq!(urls(&partial, "cover_p"), urls(&enriched, "cover_p"));
        for key in ["timeout", "invalid", "malformed"] {
            ctx.settings
                .insert("steamgriddb_api_key".into(), json!(key));
            let fallback = runtime.call_fetch(&ctx, &request).await.unwrap();
            assert_eq!(urls(&fallback, "cover_p"), urls(&plain, "cover_p"));
            let test = runtime.call_test(&ctx).await.unwrap();
            assert!(!test.ok && test.message.contains("Steam Store 连接正常"));
        }
    }

    #[tokio::test]
    async fn steam_requests_fallback_only_for_missing_localized_fields() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let mut config = ScraperConfig {
            language: Some("tchinese".into()),
            fallback_language: Some("english".into()),
            ..Default::default()
        };
        let invoke = |config: &ScraperConfig| {
            manager
                .invocation(
                    &registry,
                    registry.plugin("steam").unwrap(),
                    config,
                    BTreeMap::new(),
                    true,
                )
                .unwrap()
        };
        let (mut runtime, ctx) = invoke(&config);
        assert_eq!(ctx.language, "zh-Hant");
        assert_eq!(ctx.fallback_language.as_deref(), Some("en"));
        assert_eq!(ctx.languages, ["zh-Hant", "en"]);
        runtime.http.mock = Some(|method, url, options| {
            assert_eq!(method, "GET");
            assert!(url.ends_with("/appdetails"));
            let id = options.query["appids"].as_str().unwrap();
            let language = options.query["l"].as_str().unwrap();
            let data = match (id, language) {
                ("20", "tchinese") => {
                    json!({"name":"中文標題", "genres":[{"description":"Primary"}]})
                }
                ("20", "english") => {
                    json!({"name":"English title","short_description":"Fallback summary","genres":[{"description":"Fallback"}]})
                }
                ("21", "tchinese") => json!({"name":" ", "about_the_game":"原文簡介"}),
                ("21", "english") => {
                    json!({"name":"Fallback title","short_description":"English summary"})
                }
                ("22", "tchinese") => {
                    json!({"name":"完整","about_the_game":"原文","short_description":"簡介"})
                }
                _ => panic!("unexpected Steam request appid={id} l={language}"),
            };
            Ok(response(json!({ (id): {"success":true,"data":data} })))
        });
        let fetch = |id: &str| FetchRequest {
            id: id.into(),
            want_artwork: false,
            slots: vec![],
        };
        let payload = runtime.call_fetch(&ctx, &fetch("20")).await.unwrap();
        assert_eq!(payload.metadata.title.as_deref(), Some("中文標題"));
        assert_eq!(
            payload.metadata.summary.as_deref(),
            Some("Fallback summary")
        );
        assert_eq!(payload.metadata.tags, ["Primary"]);
        let payload = runtime.call_fetch(&ctx, &fetch("21")).await.unwrap();
        assert_eq!(payload.metadata.title.as_deref(), Some("Fallback title"));
        assert_eq!(payload.metadata.summary.as_deref(), Some("原文簡介"));
        let payload = runtime.call_fetch(&ctx, &fetch("22")).await.unwrap();
        assert_eq!(payload.metadata.summary.as_deref(), Some("簡介"));

        config.fallback_language = Some("".into());
        let (_, ctx) = invoke(&config);
        let payload = runtime.call_fetch(&ctx, &fetch("21")).await.unwrap();
        assert_eq!(payload.metadata.title, None);
        assert_eq!(payload.metadata.summary.as_deref(), Some("原文簡介"));
    }

    async fn dlsite_invocation(
        mock: http::MockTransport,
    ) -> (runtime::PluginRuntime, PluginContext) {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, ctx) = manager
            .invocation(
                &registry,
                registry.plugin("dlsite").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(mock);
        (runtime, ctx)
    }

    fn dlsite_response(method: &str, options: HttpOptions, body: Value) -> HttpResponse {
        assert_eq!(method, "GET");
        assert_eq!(options.headers["Cookie"], "adultchecked=1");
        assert!(!options.headers["User-Agent"].is_empty());
        assert!(!options.headers.contains_key("Referer"));
        HttpResponse {
            status: 200,
            headers: Default::default(),
            body: serde_json::to_vec(&body).unwrap(),
        }
    }

    #[tokio::test]
    async fn dlsite_product_maps_ids_locales_metadata_and_requested_artwork() {
        let (runtime, mut ctx) = dlsite_invocation(|method, url, options| {
            let (id, locale) = url
                .strip_prefix("https://www.dlsite.com/maniax/api/=/product.json?workno=")
                .unwrap()
                .split_once("&locale=")
                .unwrap();
            let title = match locale {
                "zh_CN" => "简体标题",
                "zh_TW" => "繁體標題",
                "en_US" => "English title",
                "ja_JP" => "日本語の題名",
                _ => panic!("unexpected locale {locale}"),
            };
            let (site, category) = match id {
                "RJ000001" | "RJ00000001" => ("maniax", "doujin"),
                "VJ000001" | "VJ00000001" => ("soft", "pc"),
                "RJ000002" => ("books", "doujin"),
                "VJ000002" => ("soft", "books"),
                "RJ000003" => return Ok(dlsite_response(method, options, json!([]))),
                _ => panic!("unexpected ID {id}"),
            };
            let row = json!([{
                "workno": id,
                "site_id": site,
                "work_category": category,
                "work_type": "ADV",
                "work_name": title,
                "maker_name": "サークル",
                "regist_date": "2026-12-20 00:00:00",
                "intro_s": if id == "RJ00000001" { "<p> 概要 &amp; 紹介 </p>" } else { "" },
                "intro": if id.starts_with("VJ") { "" } else { "<b>次の紹介</b>" },
                "introductions": "<p>別の紹介</p>",
                "genres": [{"name": "ADV"}, {"name": "ADV"}, {"name": "RPG"}],
                "image_main": {"url": "//img.dlsite.jp/cover.jpg"},
                "image_samples": [
                    {"url": "//img.dlsite.jp/sample1.jpg"},
                    {"url": "https://img.dlsite.jp/sample2.jpg"}
                ]
            }]);
            Ok(dlsite_response(method, options, row))
        })
        .await;

        for (language, expected) in [
            ("zh-CN", "简体标题"),
            ("zh_CN", "简体标题"),
            ("zh-Hans", "简体标题"),
            ("zh-TW", "繁體標題"),
            ("zh_TW", "繁體標題"),
            ("zh-Hant", "繁體標題"),
            ("en", "English title"),
            ("en-US", "English title"),
            ("ja", "日本語の題名"),
            ("ja-JP", "日本語の題名"),
        ] {
            ctx.languages = vec!["ko".into(), language.into(), "en-US".into()];
            for id in ["rj000001", "rj00000001", "vj000001", "vj00000001"] {
                let candidates = runtime.call_search(&ctx, id).await.unwrap();
                assert_eq!(candidates.len(), 1);
                assert_eq!(candidates[0].id, id.to_ascii_uppercase());
                assert_eq!(candidates[0].title, expected);
                assert_eq!(candidates[0].confidence, Some(1.0));
            }
        }

        ctx.languages = vec!["zh-Hans".into(), "en-US".into()];
        let mut request = FetchRequest::scrape("rj00000001".into(), true);
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.external_id, "RJ00000001");
        assert_eq!(payload.metadata.title.as_deref(), Some("简体标题"));
        assert_eq!(
            payload.metadata.details.original_title.as_deref(),
            Some("日本語の題名")
        );
        assert_eq!(payload.metadata.details.developers, ["サークル"]);
        assert_eq!(
            payload.metadata.details.release_date.as_deref(),
            Some("2026-12-20")
        );
        assert_eq!(payload.metadata.summary.as_deref(), Some("概要 & 紹介"));
        assert_eq!(payload.metadata.tags, ["ADV", "RPG"]);
        assert_eq!(
            urls(&payload, "cover_wide"),
            ["https://img.dlsite.jp/cover.jpg"]
        );
        assert_eq!(urls(&payload, "cover_p"), urls(&payload, "cover_wide"));
        assert_eq!(
            urls(&payload, "screenshots"),
            [
                "https://img.dlsite.jp/sample1.jpg",
                "https://img.dlsite.jp/sample2.jpg"
            ]
        );
        assert!(!payload.assets.contains_key("hero"));

        request.slots = vec!["screenshots".into(), "hero".into()];
        assert_eq!(
            runtime
                .call_fetch(&ctx, &request)
                .await
                .unwrap()
                .assets
                .keys()
                .collect::<Vec<_>>(),
            ["screenshots"]
        );
        request.want_artwork = false;
        for (id, summary) in [("RJ000001", "次の紹介"), ("VJ000001", "別の紹介")] {
            request.id = id.into();
            let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
            assert_eq!(payload.metadata.summary.as_deref(), Some(summary));
            assert!(payload.assets.is_empty());
        }

        for id in ["BJ000001", "RJ000002", "VJ000002", "RJ000003"] {
            assert!(runtime.call_search(&ctx, id).await.unwrap().is_empty());
            request.id = id.into();
            let error = runtime.call_fetch(&ctx, &request).await.unwrap_err();
            assert!(error.contains(if id.starts_with("BJ") {
                "无效的 DLsite ID"
            } else {
                "DLsite 未找到该 ID"
            }));
        }
        for id in ["RJ12345", "VJ1234567", "RJ123456789", "RJ１２３４５６"] {
            request.id = id.into();
            assert!(runtime
                .call_fetch(&ctx, &request)
                .await
                .unwrap_err()
                .contains("无效的 DLsite ID"));
        }
    }

    #[tokio::test]
    async fn dlsite_search_reads_cards_and_respects_section_scope() {
        let (mut runtime, mut ctx) = dlsite_invocation(|method, url, options| {
            let path = url.strip_prefix("https://www.dlsite.com/").unwrap();
            if path == "home/fsr/ajax/=/language/jp/work_type_category/game/keyword/RPG" {
                return Ok(dlsite_response(
                    method,
                    options,
                    json!({"search_result": "", "page_info": {}}),
                ));
            }
            let (section, route) = path.split_once('/').unwrap();
            let (category, id) = match section {
                "maniax" => ("/work_type_category/game", "RJ01799631"),
                "home" => ("/work_type_category/game", "RJ000001"),
                "pro" => ("", "VJ00000001"),
                "soft" => ("", "VJ000001"),
                _ => panic!("unexpected section {section}"),
            };
            assert_eq!(
                route,
                format!("fsr/ajax/=/language/jp{category}/keyword/%E9%9B%AA%20%2F%25~")
            );
            let card = |id, title, section| {
                format!(
                    r#"<li class="search_result" data-list_item_product_id="{id}" data-type="game">
                  <a link="https://www.dlsite.com/{section}/work/=/product_id/{id}.html">
                    <img :thumb-candidates="['//img.dlsite.jp/thumb.jpg']" alt="{title}">
                  </a>
                </li>"#
                )
            };
            let title = if section == "maniax" {
                "雪 &amp; 月 [社団]"
            } else {
                "別題"
            };
            let html = format!(
                "{}{}{}{}",
                card(id, title, section),
                card("RJ01799631", "重複", section),
                card("BJ000001", "電子書籍", section),
                card("RJ000002", "電子書籍", "books"),
            );
            Ok(dlsite_response(
                method,
                options,
                json!({
                    "search_result": html,
                    "page_info": {"page": 1}
                }),
            ))
        })
        .await;
        assert_eq!(ctx.settings["sections"], "all");
        for (scope, ids) in [
            (
                "all",
                &["RJ01799631", "RJ000001", "VJ00000001", "VJ000001"][..],
            ),
            ("all_ages", &["RJ000001", "RJ01799631", "VJ000001"][..]),
            ("r18", &["RJ01799631", "VJ00000001"][..]),
        ] {
            ctx.settings.insert("sections".into(), json!(scope));
            let results = runtime.call_search(&ctx, "雪 /%~").await.unwrap();
            assert_eq!(
                results
                    .iter()
                    .map(|row| row.id.as_str())
                    .collect::<Vec<_>>(),
                ids
            );
            if scope != "all_ages" {
                assert_eq!(results[0].title, "雪 & 月");
                assert_eq!(results[0].developers, ["社団"]);
                assert_eq!(
                    results[0].thumb_url.as_deref(),
                    Some("https://img.dlsite.jp/thumb.jpg")
                );
            }
            assert!(results[1].developers.is_empty());
        }
        assert!(runtime.call_test(&ctx).await.unwrap().ok);
        runtime.http.mock = Some(|_, _, _| Err("mock connection failure"));
        assert!(!runtime.call_test(&ctx).await.unwrap().ok);
    }

    const GETCHU_HOME: &str = "https://www.getchu.com/";
    const GETCHU_DETAIL: &str = "https://www.getchu.com/item/42/";
    const GETCHU_THUMB: &str = "https://www.getchu.com/brandnew/42/c42package_ss.jpg";
    const GETCHU_GATE: &str = r#"<h1>年齢確認</h1><form><input name="getchu_adalt_flag"></form>"#;
    const GETCHU_SEARCH_HTML: &str = r#"
<script>document.cookie = "getchu_adalt_flag=getchu.com";</script>
<UL CLASS="display">
  <!--作品ループ部分-->
  <LI><A HREF="../soft.phtml?id=42"><IMG SRC="/blank.gif"
    DATA-ORIGINAL="../brandnew/42/c42package_ss.jpg"></A>
    <A HREF="../soft.phtml?id=42" CLASS="blueb">千恋＊万花 初回限定版</A>
    <BR>発売日：2016/07/29<BR>ブランド名：<A HREF="/brand/3">ゆずソフト</A>
  </LI>
</UL>"#;
    const GETCHU_DETAIL_HTML: &str = r#"
<TABLE ID="soft_table" width="100%">
  <tr>
    <td rowspan="2"><a href="/brandnew/42/rc42package.jpg">裏面</a><IMG SRC="/brandnew/42/c42package.jpg"></td>
    <th colspan="2"><H2 ID="soft-title">千恋＊万花 初回限定版 <a href="/related">（このタイトルの関連商品）</a></H2></th>
  </tr>
  <tr>
    <th>
      <table>
        <TR><TD>ブランド：</TD><TD><a href="/brand/3">ゆずソフト</a><a href="/php/search.phtml?search_brand_id=3">（このブランドの作品一覧）</a></TD></TR>
        <tr><td>発売日：</td><td>2016/07/29</td></tr>
        <tr><td>ジャンル：</td><td>恋愛ADV</td></tr>
        <tr><td colspan="2"><table class="deadline"><tr><th>予約締切</th><td>2016/06/24</td></tr></table></td></tr>
        <tr><td>サブジャンル：</td><td><a>恋愛ADV</a>、<a>学園</a> <a href="/php/sub_genre.phtml">[一覧]</a></td></tr>
        <tr><td>カテゴリ：</td><td><a>和風</a><br><a>ファンタジー</a></td></tr>
        <tr><td>原画：</td><td>こぶいち、むりりん</td></tr>
        <tr><td>シナリオ：</td><td>天宮りつ、こぶいち</td></tr>
      </table>
    </th>
  </tr>
</TABLE>
<h3 class="tabletitle soft">作品紹介</h3>
<div class="tablebody"><div>舞台は　<b>温泉街</b>。</div><br> 出会い &amp; 物語。</div>
<h3 class="tabletitle">あらすじ</h3>
<div class="tablebody"><p>剣を抜いた少年。</p><script>hide()</script></div>
<h3 class="tabletitle">特典情報</h3><div class="tablebody">予約特典</div>
<img src="/brandnew/42/c42sample3_s.jpg">
<a href="https://www.getchu.com/brandnew/42/c42sample2.jpg"><img src="/brandnew/42/c42sample2_s.jpg"></a>
<img src="/brandnew/42/c42sample1.jpg"><a href="/brandnew/42/c42sample2.jpg">拡大</a>
"#;

    fn getchu_html(options: HttpOptions, html: &str) -> HttpResponse {
        assert_eq!(
            options.headers,
            BTreeMap::from([
                ("Cookie".into(), "getchu_adalt_flag=getchu.com".into()),
                ("User-Agent".into(), "Mozilla/5.0".into()),
                ("Referer".into(), GETCHU_HOME.into())
            ])
        );
        let (body, _, malformed) = encoding_rs::EUC_JP.encode(html);
        assert!(!malformed);
        HttpResponse {
            status: 200,
            headers: reqwest::header::HeaderMap::from_iter([(
                reqwest::header::CONTENT_TYPE,
                "text/html; charset=EUC-JP".parse().unwrap(),
            )]),
            body: body.into_owned(),
        }
    }

    fn getchu_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        match url {
            "https://www.getchu.com/php/search.phtml?genre=pc_soft&search_keyword=%C0%E9%CE%F8&gc=gc&list_count=30" => {
                let extra: String = (43..55)
                    .map(|id| format!(r#"<LI><A HREF="../soft.phtml?id={id}" CLASS="blueb">作品 {id}</A>"#))
                    .collect();
                Ok(getchu_html(options, &GETCHU_SEARCH_HTML.replace("</UL>", &(extra + "</UL>"))))
            }
            "https://www.getchu.com/php/search.phtml?genre=doujin&search_keyword=%C0%E9%CE%F8&gc=gc&list_count=30" => {
                let html = GETCHU_SEARCH_HTML.replace("<LI>", "").replace("</LI>", "");
                Ok(getchu_html(options, &html))
            }
            "https://www.getchu.com/php/search.phtml?genre=all&search_keyword=Missing&gc=gc&list_count=30" => {
                Ok(getchu_html(options, r#"<ul class="display"></ul>"#))
            }
            "https://www.getchu.com/php/search.phtml?genre=pc_soft&gc=gc" => {
                Ok(getchu_html(options, GETCHU_SEARCH_HTML))
            }
            GETCHU_DETAIL => Ok(getchu_html(options, GETCHU_DETAIL_HTML)),
            "https://www.getchu.com/item/43/" => {
                let html = GETCHU_DETAIL_HTML.replace("2016/07/29", "2027年春 予定");
                Ok(getchu_html(options, &html))
            }
            "https://www.getchu.com/item/44/" => {
                Ok(getchu_html(options, r#"<h2 id="soft-title">千恋＊万花</h2>"#))
            }
            "https://www.getchu.com/brandnew/42/c42package.jpg"
            | "https://www.getchu.com/brandnew/42/rc42package.jpg"
            | "https://www.getchu.com/brandnew/42/c42sample2.jpg" => {
                assert_eq!(options.headers, BTreeMap::from([("Referer".into(), GETCHU_DETAIL.into())]));
                Ok(HttpResponse {
                    status: if url.ends_with("/c42package.jpg") { 404 } else { 200 },
                    headers: Default::default(),
                    body: [b"\xff\xd8\xff\xe0".as_slice(), url.as_bytes()].concat(),
                })
            }
            _ => panic!("unexpected Getchu fixture request {url}"),
        }
    }

    #[tokio::test]
    async fn getchu_search_euc_jp_and_same_origin_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, config, item_id) =
            context_matching_library(dir.path(), "Game", json!({})).await;
        *manager.mock.lock().unwrap() = Some(getchu_mock);
        let result = manager
            .search_game(&item_id, "getchu", &config, Some("千恋"))
            .await
            .unwrap();
        assert_eq!(result.candidates.len(), 10);
        let first = &result.candidates[0].candidate;
        assert_eq!(first.id, "42");
        assert_eq!(first.title, "千恋＊万花");
        assert_eq!(first.aliases, ["千恋＊万花 初回限定版", "千恋＊万花"]);
        assert_eq!(first.developers, ["ゆずソフト"]);
        assert_eq!(first.year.as_deref(), Some("2016"));
        assert_eq!(first.subtitle.as_deref(), Some("2016 · ゆずソフト"));
        assert!(first.thumb_headers.is_empty());
        let query = first
            .thumb_url
            .as_deref()
            .unwrap()
            .strip_prefix("/api/v1/admin/plugins/getchu/thumb?")
            .unwrap();
        assert_eq!(
            url::form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>(),
            [
                ("url".into(), GETCHU_THUMB.into()),
                ("referer".into(), GETCHU_HOME.into())
            ]
        );
        let registry = manager.registry();
        let (runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("getchu").unwrap(),
                &config,
                BTreeMap::new(),
                true,
            )
            .unwrap();
        for term in ["getchu:42", "gc:42", "GC-42", "getchu=42", "42"] {
            let direct = runtime.call_search(&ctx, term).await.unwrap();
            assert_eq!(direct.len(), 1);
            assert_eq!(direct[0].confidence, Some(1.0));
            assert_eq!(direct[0].id, "42");
            assert_eq!(direct[0].title, "千恋＊万花");
        }
        ctx.external_ids.insert("getchu".into(), "42".into());
        assert_eq!(
            runtime.call_search(&ctx, "Folder").await.unwrap()[0].confidence,
            Some(1.0)
        );
        ctx.external_ids.clear();
        ctx.settings.insert("genre".into(), json!("doujin"));
        ctx.settings
            .insert("strip_edition_suffix".into(), json!(false));
        let doujin = runtime.call_search(&ctx, "千恋").await.unwrap();
        assert_eq!(doujin.len(), 1);
        assert_eq!(doujin[0].title, "千恋＊万花 初回限定版");
        assert_eq!(doujin[0].aliases, ["千恋＊万花 初回限定版"]);
        ctx.settings.insert("genre".into(), json!("all"));
        assert!(runtime
            .call_search(&ctx, "Missing")
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn getchu_fetch_metadata_and_download_artwork_with_referer() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, config, item_id) =
            context_matching_library(dir.path(), "Game", json!({})).await;
        *manager.mock.lock().unwrap() = Some(getchu_mock);
        let registry = manager.registry();
        let (runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("getchu").unwrap(),
                &config,
                BTreeMap::new(),
                true,
            )
            .unwrap();
        let request = all_artwork("42");
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        let meta = &payload.metadata;
        assert_eq!(meta.title.as_deref(), Some("千恋＊万花"));
        assert_eq!(
            meta.details.original_title.as_deref(),
            Some("千恋＊万花 初回限定版")
        );
        assert_eq!(meta.details.developers, ["ゆずソフト"]);
        assert_eq!(meta.details.release_date.as_deref(), Some("2016-07-29"));
        assert_eq!(
            meta.summary.as_deref(),
            Some("舞台は 温泉街。 出会い & 物語。\n\n剣を抜いた少年。")
        );
        assert_eq!(meta.tags, ["恋愛ADV", "学園", "和風", "ファンタジー"]);
        let cover = |file| json!({"url": format!("{GETCHU_HOME}brandnew/42/{file}"), "headers": {"Referer": GETCHU_DETAIL}});
        let samples = json!([cover("c42sample2.jpg"), cover("c42sample1.jpg")]);
        assert_eq!(
            serde_json::to_value(&payload.assets).unwrap(),
            json!({
                "cover_p": [cover("c42package.jpg"), cover("rc42package.jpg")],
                "hero": samples,
                "cover_wide": samples,
            })
        );
        ctx.settings
            .insert("include_staff_tags".into(), json!(true));
        ctx.settings
            .insert("strip_edition_suffix".into(), json!(false));
        let metadata_only = runtime
            .call_fetch(
                &ctx,
                &FetchRequest {
                    id: "43".into(),
                    want_artwork: false,
                    slots: request.slots.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            metadata_only.metadata.title.as_deref(),
            Some("千恋＊万花 初回限定版")
        );
        assert_eq!(
            metadata_only.metadata.details.release_date.as_deref(),
            Some("2027年春 予定")
        );
        assert_eq!(
            metadata_only.metadata.tags,
            [
                "恋愛ADV",
                "学園",
                "和風",
                "ファンタジー",
                "こぶいち",
                "むりりん",
                "天宮りつ"
            ]
        );
        assert!(metadata_only.assets.is_empty());
        let applied = manager
            .apply_game(
                &item_id,
                "getchu",
                &config,
                &request,
                ScrapeMode::ReplaceAll,
            )
            .await
            .unwrap();
        assert!(applied.warnings.is_empty());
        assert_eq!(applied.game.external_ids["getchu"], "42");
        assert_eq!(applied.game.title, "千恋＊万花");
        assert_eq!(
            applied.updated_assets,
            [AssetSlot::CoverP, AssetSlot::CoverWide, AssetSlot::Hero]
        );
        for (slot, file) in [
            (AssetSlot::CoverP, "rc42package.jpg"),
            (AssetSlot::CoverWide, "c42sample2.jpg"),
            (AssetSlot::Hero, "c42sample2.jpg"),
        ] {
            let path = &applied.game.assets[&slot];
            assert!(path.starts_with(manager.data_dir.join("meta").join(&item_id)));
            let url = format!("{GETCHU_HOME}brandnew/42/{file}");
            assert_eq!(
                fs::read(path).unwrap(),
                [b"\xff\xd8\xff\xe0".as_slice(), url.as_bytes()].concat()
            );
        }
        assert!(runtime
            .call_fetch(&ctx, &all_artwork("gc:42"))
            .await
            .unwrap_err()
            .contains("必须为纯数字"));
        assert!(runtime
            .call_fetch(&ctx, &all_artwork("44"))
            .await
            .unwrap_err()
            .contains("缺少标题或规格表"));
    }

    #[tokio::test]
    async fn getchu_connectivity_and_age_gate() {
        let dir = tempfile::tempdir().unwrap();
        let (manager, config, item_id) =
            context_matching_library(dir.path(), "Game", json!({})).await;
        *manager.mock.lock().unwrap() = Some(getchu_mock);
        assert!(manager.test_plugin("getchu", &config).await.unwrap().ok);
        *manager.mock.lock().unwrap() = Some(|method, url, options| {
            assert_eq!(method, "GET");
            assert!(matches!(
                url,
                GETCHU_DETAIL
                    | "https://www.getchu.com/php/search.phtml?genre=pc_soft&search_keyword=%C0%E9%CE%F8&gc=gc&list_count=30"
                    | "https://www.getchu.com/php/search.phtml?genre=pc_soft&gc=gc"
            ));
            Ok(getchu_html(options, GETCHU_GATE))
        });
        let Err(error) = manager
            .search_game(&item_id, "getchu", &config, Some("千恋"))
            .await
        else {
            panic!("search should reject the age gate");
        };
        assert!(error.contains("Getchu 年龄确认未通过"), "{error}");
        assert!(manager
            .apply_game(
                &item_id,
                "getchu",
                &config,
                &all_artwork("42"),
                ScrapeMode::ReplaceAll
            )
            .await
            .unwrap_err()
            .contains("Getchu 年龄确认未通过"));
        let probe = manager.test_plugin("getchu", &config).await.unwrap();
        assert!(!probe.ok);
        assert_eq!(probe.message, "Getchu 年龄确认未通过");
    }

    #[tokio::test]
    async fn explicit_details_reuse_preserves_search_and_fetch_fields() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let sources: [(&str, &str, http::MockTransport); 3] = [
            ("steam", "appid:20", |method, url, options| {
                CALLS.fetch_add(1, Ordering::Relaxed);
                steam_mock(method, url, options)
            }),
            ("dlsite", "RJ000001", |method, _, options| {
                CALLS.fetch_add(1, Ordering::Relaxed);
                Ok(dlsite_response(
                    method,
                    options,
                    json!([{
                        "workno": "RJ000001", "work_name": "繁體標題", "intro_s": "簡介",
                        "image_main": {"url": "//img.dlsite.jp/cover.jpg"}
                    }]),
                ))
            }),
            ("getchu", "42", |method, url, options| {
                CALLS.fetch_add(1, Ordering::Relaxed);
                getchu_mock(method, url, options)
            }),
        ];
        for (source, term, mock) in sources {
            let mut baseline = None;
            for reuse in [false, true] {
                let config = ScraperConfig {
                    language: Some(if source == "dlsite" { "ja" } else { "zh-Hans" }.into()),
                    fallback_language: Some(String::new()),
                    ..Default::default()
                };
                let (mut runtime, ctx) = manager
                    .invocation(
                        &registry,
                        registry.plugin(source).unwrap(),
                        &config,
                        BTreeMap::new(),
                        true,
                    )
                    .unwrap();
                runtime.http.mock = Some(mock);
                if reuse {
                    runtime.http.enable_search_reuse();
                }
                CALLS.store(0, Ordering::Relaxed);
                let candidates = runtime.call_search(&ctx, term).await.unwrap();
                let request = all_artwork(&candidates[0].id);
                let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
                assert_eq!(
                    CALLS.load(Ordering::Relaxed),
                    if reuse { 1 } else { 2 },
                    "{source}"
                );
                let output = json!([candidates, request.id, payload]);
                if reuse {
                    assert_eq!(baseline.as_ref(), Some(&output), "{source}");
                } else {
                    baseline = Some(output);
                }
            }
        }
    }

    #[tokio::test]
    async fn v1_plugin_without_batch_hook_still_fetches() {
        let (mut runtime, ctx) = dlsite_invocation(|_, _, _| unreachable!()).await;
        runtime.script = Arc::new(PluginScript::new(
            "return { search = function() return {} end, fetch = function(_, req) return { external_id = req.id } end }".into(),
        ));
        assert!(runtime
            .call_fetch_batch(&ctx, &["42".into()])
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            runtime
                .call_fetch(&ctx, &all_artwork("42"))
                .await
                .unwrap()
                .external_id,
            "42"
        );
    }

    #[tokio::test]
    async fn stage_three_loopback_job_preserves_files_and_isolates_batch_failures() {
        use crate::config::{ScanConfig, ScanMode};
        use axum::extract::State;
        use axum::http::{StatusCode, Uri};
        use std::time::{Duration, Instant};

        #[derive(Default)]
        struct Fixture {
            requests: Mutex<Vec<String>>,
            split: bool,
        }

        fn read_files(root: &Path, relative: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(root.join(relative)).unwrap() {
                let entry = entry.unwrap();
                let path = relative.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    read_files(root, &path, files);
                } else {
                    files.insert(path, fs::read(entry.path()).unwrap());
                }
            }
        }

        async fn reply(
            State(fixture): State<Arc<Fixture>>,
            uri: Uri,
            body: bytes::Bytes,
        ) -> (StatusCode, Vec<u8>) {
            let path = uri.path();
            fixture.requests.lock().unwrap().push(path.into());
            let output = match path {
                "/kana/vn" => {
                    let request: Value = serde_json::from_slice(&body).unwrap();
                    let filter = &request["filters"];
                    let ids: Vec<_> = if filter[0] == "or" {
                        filter.as_array().unwrap()[1..]
                            .iter()
                            .map(|row| row[2].as_str().unwrap())
                            .collect()
                    } else {
                        vec![filter[2].as_str().unwrap()]
                    };
                    assert_eq!(request["results"], ids.len());
                    assert!(ids.len() <= 100);
                    if fixture.split && ids.len() > 50 {
                        return (StatusCode::BAD_REQUEST, b"Too much data selected".to_vec());
                    }
                    if fixture.split && ids.len() > 25 && ids.contains(&"v1") {
                        return (StatusCode::OK, vec![b' '; 4 * 1024 * 1024 + 1]);
                    }
                    let rows: Vec<_> = ids.into_iter().rev().filter(|id| !fixture.split || *id != "v2")
                        .map(|id| {
                            let mut row = json!({
                                "id": id,
                                "title": format!("Novel {id}"),
                                "alttitle": null,
                                "description": "[b]Summary[/b]",
                                "titles": [{"lang": "ja", "title": format!("作品 {id}")}],
                                "developers": [{"name": "Studio"}],
                                "tags": [{"name": "Drama", "rating": 2, "spoiler": 0}]
                            });
                            if id == "v1" {
                                row["image"] = json!({"url": "http://t.vndb.org/image", "sexual": 0, "violence": 0});
                            }
                            if fixture.split && id == "v3" {
                                row["tags"] = json!([{"name": "Broken"}]);
                            }
                            row
                        }).collect();
                    json!({"results": rows})
                }
                "/api/appdetails" => {
                    assert!(uri.query().unwrap().contains("appids=20"));
                    json!({"20":{"success":true,"data":{"name":"Steam fixture","short_description":"Steam summary","about_the_game":"About"}}})
                }
                "/maniax/api/=/product.json" => json!([{
                    "workno": "RJ000001", "work_name": "DLsite fixture", "intro_s": "DLsite summary",
                    "image_main": {"url": "//img.dlsite.jp/cover.jpg"}
                }]),
                "/item/42/" => {
                    let html = GETCHU_DETAIL_HTML.replace("https:", "http:");
                    return (
                        StatusCode::OK,
                        encoding_rs::EUC_JP.encode(&html).0.into_owned(),
                    );
                }
                _ => return (StatusCode::OK, b"\x89PNG\r\n\x1a\nfixture".to_vec()),
            };
            (StatusCode::OK, serde_json::to_vec(&output).unwrap())
        }

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let config = ScraperConfig {
            providers: ["vndb", "steam", "dlsite", "getchu"]
                .map(str::to_owned)
                .to_vec(),
            language: Some("ja".into()),
            fallback_language: Some(String::new()),
            ..Default::default()
        };
        let library = LibraryConfig {
            content_type: Default::default(),
            platform: None,
            slug: None,
            id: "pc".into(),
            name: "PC".into(),
            paths: vec![repo.clone()],
            scan: ScanConfig {
                mode: ScanMode::Flat,
                ..Default::default()
            },
            scraper: config.clone(),
        };
        let mut items = Vec::new();
        for number in 1..=100 {
            let folder = match number {
                98 => "appid=20".into(),
                99 => "RJ000001".into(),
                100 => "getchu=42".into(),
                _ => format!("Novel {number}"),
            };
            let root = repo.join(folder);
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("game.exe"), b"game").unwrap();
            items.push(crate::catalog::compute_item_id("pc", &root));
        }

        let mut baseline: Option<(BTreeMap<_, _>, BTreeMap<_, _>)> = None;
        for (label, optimize, split) in [
            ("before", false, false),
            ("after", true, false),
            ("split", true, true),
        ] {
            let fixture = Arc::new(Fixture {
                split,
                ..Default::default()
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let router = axum::Router::new()
                .fallback(reply)
                .with_state(fixture.clone());
            let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            let data = dir.path().join(label);
            for (index, item) in items.iter().enumerate() {
                let meta = data.join("meta").join(item);
                fs::create_dir_all(&meta).unwrap();
                fs::write(
                    meta.join("meta.json"),
                    json!({
                        "schema_version": 1, "external_ids": {"vndb": format!("v{}", index + 1)}
                    })
                    .to_string(),
                )
                .unwrap();
            }
            let catalog = Arc::new(RwLock::new(crate::catalog::scan(
                std::slice::from_ref(&library),
                &data,
            )));
            let manager = Arc::new(ScraperManager::load(data.clone(), catalog).await.unwrap());
            manager.seed_test_library(&library);
            {
                let old = manager.registry();
                let mut plugins = old.plugins.clone();
                for (id, script) in [
                    ("vndb", include_str!("../../../plugins/vndb/main.lua")),
                    ("steam", include_str!("../../../plugins/steam/main.lua")),
                    ("dlsite", include_str!("../../../plugins/dlsite/main.lua")),
                    ("getchu", include_str!("../../../plugins/getchu/main.lua")),
                ] {
                    // HTTP over the loopback proxy exercises the production transport
                    // without trusting a test certificate or reaching the real services.
                    let plugin = old.plugin(id).unwrap();
                    plugins.insert(
                        id.into(),
                        Arc::new(LoadedPlugin {
                            manifest: plugin.manifest.clone(),
                            source: if optimize {
                                PluginSource::Builtin
                            } else {
                                PluginSource::External
                            },
                            script: Arc::new(PluginScript::new(script.replace("https:", "http:"))),
                        }),
                    );
                }
                *manager.registry.write().unwrap() = Arc::new(PluginRegistry {
                    plugins,
                    settings: old.settings.clone(),
                    transport: Arc::new(http::HttpTransport::new(NetworkSettings {
                        proxy_url: format!("http://{address}"),
                        ..Default::default()
                    })),
                    errors: Vec::new(),
                });
            }
            let jobs = Arc::new(jobs::ScrapeJobManager::load(manager.db.clone()).unwrap());
            let started = Instant::now();
            let id = jobs
                .start_library_job(manager, "pc".into(), items.clone(), config.clone(), None)
                .unwrap()
                .summary
                .id;
            let result = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    let snapshot = jobs.get_job(&id).unwrap();
                    if matches!(
                        snapshot.summary.status,
                        jobs::ScrapeJobStatus::Completed | jobs::ScrapeJobStatus::Failed
                    ) {
                        break snapshot;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            let elapsed = started.elapsed();
            server.abort();
            assert_eq!(result.summary.processed, 100);
            let mut report = BTreeMap::new();
            for item in result.items {
                if split && item.item_id == items[1] {
                    assert!(matches!(item.status, jobs::ScrapeItemStatus::Failed));
                    assert!(item.warnings[0].contains("VNDB 未找到该 ID"));
                } else if split && item.item_id == items[2] {
                    assert!(matches!(item.status, jobs::ScrapeItemStatus::Failed));
                    assert!(item.warnings[0].contains("Lua error"));
                } else {
                    assert!(
                        matches!(item.status, jobs::ScrapeItemStatus::Succeeded),
                        "{:?}",
                        item.warnings
                    );
                    report.insert(item.item_id.clone(), json!(item));
                }
            }
            let mut files = BTreeMap::new();
            for id in &items {
                if split && (id == &items[1] || id == &items[2]) {
                    continue;
                }
                read_files(&data.join("meta"), Path::new(id), &mut files);
            }
            let paths = fixture.requests.lock().unwrap();
            let [vndb, steam, dlsite, getchu] = [
                "/kana/vn",
                "/api/appdetails",
                "/maniax/api/=/product.json",
                "/item/42/",
            ]
            .map(|endpoint| paths.iter().filter(|path| *path == endpoint).count());
            assert_eq!(
                [vndb, steam, dlsite, getchu],
                if split {
                    [5, 1, 1, 1]
                } else if optimize {
                    [1, 1, 1, 1]
                } else {
                    [100, 2, 2, 2]
                }
            );
            assert!(files.len() > items.len() - usize::from(split) * 2);
            eprintln!("{label}: {} HTTP (VNDB {vndb}, Steam {steam}, DLsite {dlsite}, Getchu {getchu}), {} ms, {} files", paths.len(), elapsed.as_millis(), files.len());
            if let Some((before_report, before_files)) = baseline.as_ref() {
                if split {
                    for (key, value) in &files {
                        assert_eq!(before_files.get(key), Some(value));
                    }
                    for (key, value) in &report {
                        assert_eq!(before_report.get(key), Some(value));
                    }
                } else {
                    assert_eq!(before_files, &files);
                    assert_eq!(before_report, &report);
                }
            } else {
                baseline = Some((report, files));
            }
        }
    }

    fn vndb_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        if url.ends_with("/stats") {
            assert_eq!(method, "GET");
            return Ok(response(json!({"vn": 1})));
        }
        assert_eq!(method, "POST");
        assert_eq!(url, "https://api.vndb.org/kana/vn");
        let request: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
        if request["filters"][0] == "search" {
            assert!(matches!(
                request["filters"][2].as_str(),
                Some("Ever17" | "011603")
            ));
            assert_eq!(request["sort"], "searchrank");
            assert_eq!(request["results"], 10);
            assert!(request["fields"]
                .as_str()
                .unwrap()
                .contains("developers{name,original}"));
        } else {
            assert_eq!(request["filters"], json!(["id", "=", "v17"]));
            assert_eq!(request["results"], 1);
        }
        let mut row = json!({
            "id":"v17", "title":"Ever17", "alttitle":"エバーセブンティーン", "released":"2002-08-29",
            "titles":[{"lang":"en", "title":"Ever17", "official":true},
                {"lang":"ja", "title":"エバーセブンティーン", "main":true},
                {"lang":"zh-Hant", "title":"非官方"},
                {"lang":"zh-Hant", "title":"時空輪迴", "official":true}],
            "developers":[{"name":"KID","original":"キッド"},{"name":"KID","original":" "},{"original":"MAGES."}],
            "image":{"url":"https://t.vndb.org/cover","sexual":1,"violence":0}
        });
        if request["fields"].as_str().unwrap().contains("description") {
            row["description"] = json!("[b]Ever17[/b] [url=https://example.org]link[/url] [spoiler][code]text[/code][/spoiler]");
            let mut tags = vec![json!({"name":"spoiler","rating":3,"spoiler":2})];
            for i in 1..=15 {
                tags.push(json!({"name":format!("tag{i}"),"rating":i,"spoiler":0}));
            }
            row["tags"] = json!(tags);
            row["screenshots"] = json!([
                {"url":"https://t.vndb.org/small","sexual":0,"violence":1,"dims":[640,480]},
                {"url":"https://t.vndb.org/violent","sexual":0,"violence":2,"dims":[4000,3000]},
                {"url":"https://t.vndb.org/sexual","sexual":1,"violence":0,"dims":[4000,3000]},
                {"url":"https://t.vndb.org/portrait","sexual":0,"violence":0,"dims":[480,640]},
                {"url":"https://t.vndb.org/large","sexual":0,"violence":0,"dims":[1920,1080]}
            ]);
        }
        Ok(response(json!({"results":[row]})))
    }

    #[tokio::test]
    async fn vndb_search_fetch_filters_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let registry = manager.registry();
        let (mut runtime, mut ctx) = manager
            .invocation(
                &registry,
                registry.plugin("vndb").unwrap(),
                &ScraperConfig::default(),
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(vndb_mock);
        assert_eq!(ctx.settings["max_sexual_level"], json!("2"));
        ctx.settings.insert("max_sexual_level".into(), json!("0"));
        assert_eq!(
            runtime.call_search(&ctx, "Ever17").await.unwrap()[0].title,
            "Ever17"
        );
        ctx.languages = vec!["zh-Hans".into(), "zh-Hant".into(), "en".into()];
        let found = runtime.call_search(&ctx, "Ever17").await.unwrap();
        assert_eq!(found[0].id, "v17");
        assert_eq!(found[0].title, "時空輪迴");
        assert_eq!(found[0].developers, ["KID", "キッド", "MAGES."]);
        assert!(found[0].publishers.is_empty());
        assert_eq!(
            found[0].aliases,
            ["Ever17", "エバーセブンティーン", "非官方", "時空輪迴"]
        );
        assert_eq!(
            found[0].subtitle.as_deref(),
            Some("2002 · KID · エバーセブンティーン")
        );
        assert!(found[0].thumb_url.is_none());
        let numeric = runtime.call_search(&ctx, "011603").await.unwrap();
        assert_eq!(numeric[0].confidence, None);
        ctx.settings.insert("title_lang".into(), json!("ja"));
        ctx.languages = vec!["ko".into(), "en".into()];
        assert_eq!(
            runtime.call_search(&ctx, "v17").await.unwrap()[0].title,
            "エバーセブンティーン"
        );
        ctx.settings.insert("title_lang".into(), json!("en"));
        ctx.languages = vec!["ko".into(), "ja".into(), "en".into()];
        assert_eq!(
            runtime.call_search(&ctx, "v17").await.unwrap()[0].title,
            "Ever17"
        );
        ctx.external_ids.insert("vndb".into(), "17".into());
        assert_eq!(
            runtime.call_search(&ctx, "Folder").await.unwrap()[0].confidence,
            Some(1.0)
        );
        let request = all_artwork("v17");
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        let rows = runtime
            .call_fetch_batch(&ctx, &["v17".into(), "17".into()])
            .await
            .unwrap()
            .unwrap();
        let batched = runtime
            .call_fetch_with_row(&ctx, &request, &rows["v17"])
            .await
            .unwrap();
        assert_eq!(json!(payload), json!(batched));
        assert_eq!(rows["v17"], rows["17"]);
        assert_eq!(payload.metadata.title.as_deref(), Some("Ever17"));
        assert_eq!(
            payload.metadata.summary.as_deref(),
            Some("Ever17 link text")
        );
        assert_eq!(
            payload.metadata.details.developers,
            ["KID", "キッド", "MAGES."]
        );
        assert_eq!(payload.metadata.tags.len(), 12);
        assert_eq!(payload.metadata.tags[0], "tag15");
        assert!(!payload.metadata.tags.iter().any(|tag| tag == "spoiler"));
        assert!(!payload.assets.contains_key("cover_p"));
        assert_eq!(
            urls(&payload, "hero"),
            ["https://t.vndb.org/large", "https://t.vndb.org/small"]
        );
        assert_eq!(urls(&payload, "hero"), urls(&payload, "cover_wide"));
        assert!(!payload.assets.contains_key("logo"));
        assert!(!payload.assets.contains_key("icon"));
        ctx.settings.insert("max_sexual_level".into(), json!("1"));
        assert_eq!(
            urls(
                &runtime.call_fetch(&ctx, &request).await.unwrap(),
                "cover_p"
            ),
            ["https://t.vndb.org/cover"]
        );
        assert!(runtime.call_test(&ctx).await.unwrap().ok);
    }
}
#[tokio::test]
async fn scrape_inspection_uses_search_only_without_a_database() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let data = temp.path().join("data");
    let external = data.join("plugins/steam");
    for path in [
        repo.join("011603"),
        repo.join("A Good Game"),
        external.clone(),
    ] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(
        external.join("plugin.toml"),
        include_str!("../../../plugins/steam/plugin.toml"),
    )
    .unwrap();
    fs::write(
        external.join("main.lua"),
        r#"return {
                search = function(_, query)
                    assert(query == "A Good Game")
                    return {{id = "42", title = query}}
                end,
                fetch = function() error("unexpected fetch") end,
            }"#,
    )
    .unwrap();
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "pc".into(),
        name: "PC".into(),
        paths: vec![repo.clone()],
        scan: crate::config::ScanConfig {
            mode: crate::config::ScanMode::Flat,
            ..Default::default()
        },
        scraper: ScraperConfig {
            providers: vec!["steam".into()],
            ..Default::default()
        },
    };
    let dry = inspect_scrape(&data, &library, 2, false).await.unwrap();
    assert_eq!(dry["counts"]["planned"], 1);
    assert_eq!(dry["counts"]["skipped_invalid"], 1);
    assert_eq!(dry["items"][1]["candidates"], serde_json::json!([]));
    let online = inspect_scrape(&data, &library, 2, true).await.unwrap();
    assert_eq!(online["counts"]["matched"], 1);
    assert_eq!(online["items"][1]["match"]["external_id"], "42");
    assert_eq!(online["items"][1]["match"]["score"], 1.0);
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
    assert_eq!(fs::read_dir(repo.join("A Good Game")).unwrap().count(), 0);
}
