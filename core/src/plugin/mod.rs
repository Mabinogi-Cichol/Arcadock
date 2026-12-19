// The host is connected to the server in a later stage.
#![allow(dead_code)]

pub mod http;
pub mod manifest;
pub mod runtime;
pub mod settings;
pub mod writer;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use crate::catalog::{AssetSlot, Catalog, GameRecord};
use crate::config::{ScrapeMode, ScraperConfig};

use manifest::PluginManifest;
use runtime::{FetchRequest, PluginContext, PluginRuntime, PluginTestResult, SearchCandidate};
use settings::{NetworkSettings, PluginSettings, PluginSettingsEntry};
use writer::{
    clean_search_query, match_score, merge_and_write_meta, ApplyResult, DEFAULT_MATCH_THRESHOLD,
};

#[derive(rust_embed::RustEmbed)]
#[folder = "../plugins"]
struct EmbeddedPlugins;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSource {
    Builtin,
    External,
}

#[derive(Serialize)]
pub struct PluginLoadError {
    pub id: String,
    pub source: PluginSource,
    pub message: String,
}

#[derive(Serialize)]
pub struct PluginInfo<'a> {
    pub manifest: &'a PluginManifest,
    pub source: PluginSource,
    pub settings: PluginSettingsEntry,
}

struct LoadedPlugin {
    manifest: PluginManifest,
    source: PluginSource,
    script: String,
}

pub struct SearchResult {
    pub query: String,
    pub candidates: Vec<SearchCandidate>,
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

pub struct ScraperManager {
    data_dir: PathBuf,
    catalog: Arc<RwLock<Catalog>>,
    plugins: BTreeMap<String, LoadedPlugin>,
    settings: PluginSettings,
    errors: Vec<PluginLoadError>,
    item_locks: Mutex<BTreeMap<String, Weak<AsyncMutex<()>>>>,
}

impl ScraperManager {
    pub async fn load(data_dir: PathBuf, catalog: Arc<RwLock<Catalog>>) -> io::Result<Self> {
        let mut manager = Self {
            data_dir,
            catalog,
            plugins: BTreeMap::new(),
            settings: PluginSettings::default(),
            errors: Vec::new(),
            item_locks: Mutex::default(),
        };
        manager.reload().await?;
        Ok(manager)
    }

    pub async fn reload(&mut self) -> io::Result<()> {
        let mut plugins = BTreeMap::new();
        let mut errors = Vec::new();
        let (external, settings) = match external_root(&self.data_dir) {
            Ok(root) => (root, PluginSettings::load(&self.data_dir)?),
            Err(error) => {
                errors.push(PluginLoadError {
                    id: "plugins".into(),
                    source: PluginSource::External,
                    message: error.to_string(),
                });
                (None, PluginSettings::default())
            }
        };
        let builtin_ids: BTreeSet<_> = EmbeddedPlugins::iter()
            .filter_map(|name| {
                let (id, filename) = name.split_once('/')?;
                matches!(filename, "plugin.toml" | "main.lua").then(|| id.to_owned())
            })
            .collect();
        for id in builtin_ids {
            let files = (|| {
                let read = |name| {
                    let path = format!("{id}/{name}");
                    let file =
                        EmbeddedPlugins::get(&path).ok_or_else(|| format!("missing {name}"))?;
                    String::from_utf8(file.data.into_owned()).map_err(|error| error.to_string())
                };
                Ok((read("plugin.toml")?, read("main.lua")?))
            })();
            Self::register(
                &mut plugins,
                &mut errors,
                &settings,
                id,
                PluginSource::Builtin,
                files,
            )
            .await;
        }
        if let Some(root) = external {
            for entry in fs::read_dir(&root)? {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        errors.push(PluginLoadError {
                            id: "plugins".into(),
                            source: PluginSource::External,
                            message: error.to_string(),
                        });
                        continue;
                    }
                };
                let id = entry.file_name().to_string_lossy().into_owned();
                let dir = entry.path();
                let files = match entry.file_type() {
                    Ok(kind) if kind.is_dir() && !kind.is_symlink() => read_external(&root, &dir),
                    Ok(_) => continue,
                    Err(error) => Err(error),
                }
                .map_err(|error| error.to_string());
                Self::register(
                    &mut plugins,
                    &mut errors,
                    &settings,
                    id,
                    PluginSource::External,
                    files,
                )
                .await;
            }
        }
        self.plugins = plugins;
        self.settings = settings;
        self.errors = errors;
        Ok(())
    }

    async fn register(
        plugins: &mut BTreeMap<String, LoadedPlugin>,
        errors: &mut Vec<PluginLoadError>,
        settings: &PluginSettings,
        id: String,
        source: PluginSource,
        files: Result<(String, String), String>,
    ) {
        let result = async {
            let (manifest, script) = files?;
            let manifest = PluginManifest::parse(&manifest, Some(&id))?;
            let runtime = PluginRuntime::new(&manifest, script.clone(), settings.network())?;
            runtime
                .validate_script()
                .await
                .map_err(|error| error.to_string())?;
            Ok(LoadedPlugin {
                manifest,
                source,
                script,
            })
        }
        .await;
        match result {
            Ok(plugin) => {
                plugins.insert(id, plugin);
            }
            Err(message) => errors.push(PluginLoadError {
                id,
                source,
                message,
            }),
        }
    }

    pub fn list_plugins(&self) -> Vec<PluginInfo<'_>> {
        self.plugins
            .values()
            .map(|plugin| PluginInfo {
                manifest: &plugin.manifest,
                source: plugin.source,
                settings: self.settings.redacted_plugin(&plugin.manifest),
            })
            .collect()
    }

    pub fn load_errors(&self) -> &[PluginLoadError] {
        &self.errors
    }

    pub fn get_settings(&self) -> &NetworkSettings {
        self.settings.network()
    }

    pub fn update_network_settings(&mut self, network: NetworkSettings) -> Result<(), String> {
        let mut settings = self.settings.clone();
        settings.update_network(network)?;
        self.save_settings(settings)
    }

    pub fn update_plugin_settings(
        &mut self,
        id: &str,
        enabled: Option<bool>,
        values: BTreeMap<String, Value>,
    ) -> Result<PluginSettingsEntry, String> {
        let manifest = &self.plugin(id)?.manifest;
        let mut settings = self.settings.clone();
        settings.update_plugin(manifest, enabled, values)?;
        let redacted = settings.redacted_plugin(manifest);
        self.save_settings(settings)?;
        Ok(redacted)
    }

    fn save_settings(&mut self, settings: PluginSettings) -> Result<(), String> {
        external_root(&self.data_dir).map_err(|error| error.to_string())?;
        settings
            .save(&self.data_dir)
            .map_err(|error| error.to_string())?;
        self.settings = settings;
        Ok(())
    }

    fn plugin(&self, id: &str) -> Result<&LoadedPlugin, String> {
        self.plugins
            .get(id)
            .ok_or_else(|| format!("unknown plugin {id:?}"))
    }

    fn game(&self, id: &str) -> Result<GameRecord, String> {
        self.catalog
            .read()
            .expect("catalog lock poisoned")
            .get_game(id)
            .cloned()
            .ok_or_else(|| format!("unknown game {id:?}"))
    }

    fn invocation(
        &self,
        plugin: &LoadedPlugin,
        language: &str,
        external_ids: BTreeMap<String, String>,
        require_enabled: bool,
    ) -> Result<(PluginRuntime, PluginContext), String> {
        let settings = self.settings.effective_plugin(&plugin.manifest);
        if require_enabled && !settings.enabled {
            return Err(format!("plugin {:?} is disabled", plugin.manifest.id));
        }
        let runtime = PluginRuntime::new(
            &plugin.manifest,
            plugin.script.clone(),
            self.settings.network(),
        )?;
        let ctx = PluginContext {
            language: language.into(),
            settings: settings.values,
            external_ids,
        };
        Ok((runtime, ctx))
    }

    async fn lock_item(&self, item_id: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.item_locks.lock().expect("item lock table poisoned");
            locks.retain(|_, lock| lock.strong_count() > 0);
            locks
                .get(item_id)
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| {
                    let lock = Arc::new(AsyncMutex::new(()));
                    locks.insert(item_id.into(), Arc::downgrade(&lock));
                    lock
                })
        };
        lock.lock_owned().await
    }

    pub async fn test_plugin(&self, id: &str, language: &str) -> Result<PluginTestResult, String> {
        let (runtime, ctx) = self.invocation(self.plugin(id)?, language, BTreeMap::new(), false)?;
        runtime
            .call_test(&ctx)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn search_game(
        &self,
        item_id: &str,
        id: &str,
        language: &str,
        query: Option<&str>,
    ) -> Result<SearchResult, String> {
        let game = self.game(item_id)?;
        let query = query
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .map_or_else(|| clean_search_query(&game.folder_name), str::to_owned);
        let (runtime, ctx) =
            self.invocation(self.plugin(id)?, language, game.external_ids, true)?;
        let candidates = runtime
            .call_search(&ctx, &query)
            .await
            .map_err(|error| error.to_string())?;
        Ok(SearchResult { query, candidates })
    }

    pub async fn apply_game(
        &self,
        item_id: &str,
        id: &str,
        language: &str,
        request: &FetchRequest,
        mode: ScrapeMode,
    ) -> Result<ApplyResult, String> {
        let _guard = self.lock_item(item_id).await;
        let game = self.game(item_id)?;
        let plugin = self.plugin(id)?;
        let (runtime, ctx) = self.invocation(plugin, language, game.external_ids, true)?;
        self.apply(item_id, plugin, &runtime, &ctx, request, mode)
            .await
    }

    async fn apply(
        &self,
        item_id: &str,
        plugin: &LoadedPlugin,
        runtime: &PluginRuntime,
        ctx: &PluginContext,
        request: &FetchRequest,
        mode: ScrapeMode,
    ) -> Result<ApplyResult, String> {
        let mut payload = runtime
            .call_fetch(ctx, request)
            .await
            .map_err(|error| error.to_string())?;
        payload
            .assets
            .retain(|slot, _| request.want_artwork && request.slots.contains(slot));
        merge_and_write_meta(
            &self.data_dir,
            &self.catalog,
            item_id,
            &plugin.manifest.external_id_key,
            payload,
            mode,
            &runtime.http,
        )
        .await
        .map_err(|error| error.to_string())
    }

    pub async fn auto_scrape_game(
        &self,
        item_id: &str,
        config: &ScraperConfig,
        plugin_id: Option<&str>,
        mode: Option<ScrapeMode>,
    ) -> Result<AutoScrapeResult, String> {
        let _guard = self.lock_item(item_id).await;
        let mut game = self.game(item_id)?;
        let query = clean_search_query(&game.folder_name);
        let mode = mode.unwrap_or(config.default_mode);
        let providers: Vec<_> = plugin_id.map_or_else(
            || config.providers.iter().map(String::as_str).collect(),
            |id| vec![id],
        );
        if let Some(id) = plugin_id {
            self.plugin(id)?;
        }
        let mut result = AutoScrapeResult::default();
        let mut searched = false;
        for id in providers {
            let applied = async {
                let plugin = self.plugin(id)?;
                let (runtime, ctx) =
                    self.invocation(plugin, &config.language, game.external_ids.clone(), true)?;
                let matched = match ctx.external_ids.get(&plugin.manifest.external_id_key) {
                    Some(id) if !id.trim().is_empty() => Some(id.clone()),
                    _ => runtime
                        .call_search(&ctx, &query)
                        .await
                        .map_err(|error| error.to_string())?
                        .into_iter()
                        .map(|candidate| (match_score(&query, &candidate.title), candidate.id))
                        .filter(|(score, _)| *score >= DEFAULT_MATCH_THRESHOLD)
                        .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
                        .map(|(_, id)| id),
                };
                let Some(matched) = matched else {
                    return Ok(None);
                };
                let request = FetchRequest {
                    id: matched,
                    want_artwork: true,
                    slots: AssetSlot::ALL
                        .iter()
                        .map(|slot| slot.as_str().into())
                        .collect(),
                };
                let applied = self
                    .apply(item_id, plugin, &runtime, &ctx, &request, mode)
                    .await?;
                Ok::<_, String>(Some((request.id, applied)))
            }
            .await;
            match applied {
                Ok(Some((matched, applied))) => {
                    result.status = AutoScrapeStatus::Succeeded;
                    game = applied.game.clone();
                    result.applied.push((id.into(), matched, applied));
                    if mode == ScrapeMode::ReplaceAll {
                        break;
                    }
                }
                Ok(None) => searched = true,
                Err(error) if plugin_id.is_some() => return Err(error),
                Err(error) => result.warnings.push(format!("{id}: {error}")),
            }
        }
        if result.applied.is_empty() && !searched && !result.warnings.is_empty() {
            result.status = AutoScrapeStatus::Failed;
        }
        Ok(result)
    }
}

fn external_root(data_dir: &Path) -> io::Result<Option<PathBuf>> {
    let root = data_dir.join("plugins");
    match fs::symlink_metadata(&root) {
        Ok(_) => {
            let data_dir = data_dir.canonicalize()?;
            let root = data_dir.join("plugins");
            writer::ordinary_child_dir(&data_dir, &root)?;
            Ok(Some(root))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_external(root: &Path, dir: &Path) -> io::Result<(String, String)> {
    writer::ordinary_child_dir(root, dir)?;
    let read = |name: &str| {
        let path = dir.join(name);
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name} must be a regular file"),
            ));
        }
        fs::read_to_string(path)
    };
    Ok((read("plugin.toml")?, read("main.lua")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HttpOptions, HttpResponse};
    use serde_json::json;

    fn manager_catalog() -> Arc<RwLock<Catalog>> {
        Arc::new(RwLock::new(crate::catalog::empty_from_config(
            &[],
            Path::new("."),
        )))
    }

    #[tokio::test]
    async fn loads_embedded_plugins_and_reloads_valid_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let mut manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let builtin = manager.list_plugins();
        assert!(
            manager.load_errors().is_empty(),
            "{}",
            serde_json::to_string(manager.load_errors()).unwrap()
        );
        assert_eq!(
            builtin
                .iter()
                .map(|plugin| plugin.manifest.id.as_str())
                .collect::<Vec<_>>(),
            ["steam", "vndb"]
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
        let plugins = manager.list_plugins();
        assert_eq!(plugins[0].manifest.name, "External Steam");
        assert!(matches!(plugins[0].source, PluginSource::External));
        assert!(matches!(plugins[1].source, PluginSource::Builtin));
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
        for path in [&root, &unmatched] {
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
                    assert(query == "Hades" or query == "Unrelated")
                    return {{id = "123", title = "Hades"}}
                end,
                fetch = function(ctx, req)
                    assert(req.id == "123")
                    return { external_id = req.id, metadata = { title = "Hades", summary = "Description" } }
                end
            }
        "#).unwrap();
        let config = ScraperConfig::default();
        let catalog = Arc::new(RwLock::new(crate::catalog::scan(
            &[LibraryConfig {
                id: "pc".into(),
                name: "PC".into(),
                paths: vec![repo],
                scan: ScanConfig {
                    mode: ScanMode::Flat,
                    ..Default::default()
                },
                scraper: config.clone(),
            }],
            &data,
        )));
        let manager = ScraperManager::load(data, catalog.clone()).await.unwrap();
        let item_id = crate::catalog::compute_item_id("pc", &root);
        let unmatched = crate::catalog::compute_item_id("pc", &unmatched);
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
            &manager.plugin("steam").unwrap().manifest,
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
            manager.get_settings(),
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

    fn steam_mock(
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        if url.ends_with("/storesearch/") {
            assert_eq!(options.query["l"], "schinese");
            assert_eq!(options.query["cc"], "hk");
            assert!(options.query["term"] == "Hades" || options.query["term"] == "Steam");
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

    fn urls<'a>(payload: &'a runtime::ScrapePayload, slot: &str) -> &'a [String] {
        match &payload.assets[slot] {
            runtime::AssetUrls::Multiple(urls) => urls,
            runtime::AssetUrls::Single(_) => panic!("expected ordered URL candidates"),
        }
    }

    #[tokio::test]
    async fn steam_search_fetch_enhancement_and_connectivity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ScraperManager::load(dir.path().into(), manager_catalog())
            .await
            .unwrap();
        let (mut runtime, mut ctx) = manager
            .invocation(
                manager.plugin("steam").unwrap(),
                "schinese",
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(steam_mock);
        ctx.settings.insert("region".into(), json!("hk"));
        let keyword = runtime.call_search(&ctx, "Hades").await.unwrap();
        assert_eq!(keyword.len(), 10);
        assert_eq!(keyword[0].id, "20");
        assert_eq!(
            runtime.call_search(&ctx, "20").await.unwrap()[0].confidence,
            Some(1.0)
        );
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

        ctx.settings.insert("use_steamgriddb".into(), json!(true));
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
            assert_eq!(request["filters"], json!(["search", "=", "Ever17"]));
            assert_eq!(request["sort"], "searchrank");
            assert_eq!(request["results"], 10);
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
        let (mut runtime, mut ctx) = manager
            .invocation(
                manager.plugin("vndb").unwrap(),
                "schinese",
                BTreeMap::new(),
                true,
            )
            .unwrap();
        runtime.http.mock = Some(vndb_mock);
        let found = runtime.call_search(&ctx, "Ever17").await.unwrap();
        assert_eq!(found[0].id, "v17");
        assert_eq!(found[0].title, "時空輪迴");
        assert_eq!(
            found[0].subtitle.as_deref(),
            Some("2002 · エバーセブンティーン")
        );
        assert!(found[0].thumb_url.is_none());
        ctx.settings.insert("title_lang".into(), json!("en"));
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
        assert_eq!(
            payload.metadata.summary.as_deref(),
            Some("Ever17 link text")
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
