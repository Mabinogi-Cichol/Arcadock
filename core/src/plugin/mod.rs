pub mod http;
pub mod jobs;
pub mod manifest;
pub mod runtime;
pub mod settings;
pub mod writer;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OnceCell, OwnedMutexGuard};

use crate::catalog::{preview_library_scan, AssetSlot, Catalog, GameRecord};
use crate::config::{LibraryConfig, ScrapeMode, ScraperConfig};
use crate::db::{Db, DbError};

use manifest::{PluginManifest, PluginSettingType};
use runtime::{FetchRequest, PluginContext, PluginRuntime, PluginTestResult, SearchCandidate};
use settings::{NetworkSettings, PluginSettings, PluginSettingsEntry};
use writer::{
    build_search_queries, match_score, merge_and_write_meta, title_letters, ApplyResult,
    DEFAULT_MATCH_THRESHOLD,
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
    script: String,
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
        settings: &PluginSettings,
        config: &ScraperConfig,
        external_ids: BTreeMap<String, String>,
        require_enabled: bool,
    ) -> Result<(PluginRuntime, PluginContext), String> {
        let entry = settings.effective_plugin(&self.manifest);
        if require_enabled && !entry.enabled {
            return Err(format!("plugin {:?} is disabled", self.manifest.id));
        }
        let runtime = PluginRuntime::new(&self.manifest, self.script.clone(), settings.network())?;
        let languages = config.languages();
        let ctx = PluginContext {
            language: languages[0].clone(),
            fallback_language: languages.get(1).cloned(),
            languages,
            settings: entry.values,
            external_ids,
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
            .map(|candidate| AggregatedSearchCandidate {
                is_current: current == Some(&candidate.id),
                candidate,
                plugin_id: self.manifest.id.clone(),
                plugin_name: self.manifest.name.clone(),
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

#[derive(Clone, Default)]
struct PluginRegistry {
    plugins: BTreeMap<String, Arc<LoadedPlugin>>,
    settings: PluginSettings,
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

// Lua futures are local to the blocking worker. HTTP and timers still use the server runtime.
pub async fn run_local<F, Fut, T>(operation: F) -> Result<T, tokio::task::JoinError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T>,
    T: Send + 'static,
{
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || handle.block_on(operation())).await
}

#[derive(Clone, Default)]
pub(crate) struct LibraryWriteLocks(Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>);

impl LibraryWriteLocks {
    pub(crate) fn for_library(&self, id: &str) -> Arc<Mutex<()>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.to_owned())
            .or_default()
            .clone()
    }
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
                settings,
                ..PluginRegistry::default()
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
        let now = crate::catalog::format_utc(std::time::SystemTime::now());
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

    pub async fn initialize(self: &Arc<Self>) {
        self.initialized
            .get_or_init(|| async {
                let manager = self.clone();
                if !matches!(
                    run_local(move || async move { manager.reload().await }).await,
                    Ok(Ok(()))
                ) {
                    tracing::error!("cannot load scraper plugins");
                }
            })
            .await;
    }

    fn registry(&self) -> Arc<PluginRegistry> {
        self.registry
            .read()
            .expect("plugin registry poisoned")
            .clone()
    }

    pub async fn reload(&self) -> io::Result<()> {
        let _guard = self.mutation.lock().await;
        let registry =
            Self::load_registry(&self.data_dir, self.registry().settings.clone(), None).await?;
        *self.registry.write().expect("plugin registry poisoned") = Arc::new(registry);
        Ok(())
    }

    async fn load_registry(
        data_dir: &Path,
        settings: PluginSettings,
        providers: Option<&[String]>,
    ) -> io::Result<PluginRegistry> {
        let mut plugins = BTreeMap::new();
        let mut errors = Vec::new();
        let requested = |id: &str| providers.is_none_or(|ids| ids.iter().any(|item| item == id));
        let external = match external_root(data_dir) {
            Ok(root) => root,
            Err(error) => {
                errors.push(PluginLoadError {
                    id: "plugins".into(),
                    source: PluginSource::External,
                    message: error.to_string(),
                });
                None
            }
        };
        let builtin_ids: BTreeSet<_> = EmbeddedPlugins::iter()
            .filter_map(|name| {
                let (id, filename) = name.split_once('/')?;
                (matches!(filename, "plugin.toml" | "main.lua") && requested(id))
                    .then(|| id.to_owned())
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
                if !requested(&id) {
                    continue;
                }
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
        Ok(PluginRegistry {
            plugins,
            settings,
            errors,
        })
    }

    async fn register(
        plugins: &mut BTreeMap<String, Arc<LoadedPlugin>>,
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
                .map_err(|_| "invalid plugin script")?;
            Ok(LoadedPlugin {
                manifest,
                source,
                script,
            })
        }
        .await;
        match result {
            Ok(plugin) => {
                plugins.insert(id, Arc::new(plugin));
            }
            Err(message) => errors.push(PluginLoadError {
                id,
                source,
                message,
            }),
        }
    }

    fn plugin_info(registry: &PluginRegistry, plugin: &LoadedPlugin) -> PluginInfo {
        let mut manifest = plugin.manifest.clone();
        for schema in &mut manifest.settings {
            if schema.kind == PluginSettingType::Secret {
                schema.default = None;
                schema.options.clear();
            }
        }
        PluginInfo {
            manifest,
            source: plugin.source,
            settings: registry.settings.redacted_plugin(&plugin.manifest),
        }
    }

    fn plugin_list(registry: &PluginRegistry) -> Vec<PluginInfo> {
        registry
            .plugins
            .values()
            .map(|plugin| Self::plugin_info(registry, plugin))
            .collect()
    }

    pub fn plugin_report(&self, include_network: bool) -> Value {
        let registry = self.registry();
        let mut report = serde_json::json!({
            "plugins": Self::plugin_list(&registry),
            "errors": registry.errors,
        });
        if include_network {
            report["network"] = serde_json::json!(registry.settings.network().redacted());
        }
        report
    }

    #[cfg(test)]
    fn list_plugins(&self) -> Vec<PluginInfo> {
        Self::plugin_list(&self.registry())
    }

    #[cfg(test)]
    fn load_errors(&self) -> Vec<PluginLoadError> {
        self.registry().errors.clone()
    }

    pub fn has_plugin(&self, id: &str) -> bool {
        self.registry().plugins.contains_key(id)
    }

    pub async fn update_network_settings(
        &self,
        network: NetworkSettings,
    ) -> Result<NetworkSettings, SettingsError> {
        let guard = self.mutation.clone().lock_owned().await;
        let mut registry = (*self.registry()).clone();
        registry
            .settings
            .update_network(network)
            .map_err(|_| SettingsError::Invalid)?;
        let public = registry.settings.network().redacted();
        self.save_settings(guard, registry, PluginSettings::save_network)
            .await?;
        Ok(public)
    }

    pub async fn update_plugin_settings(
        &self,
        id: &str,
        enabled: Option<bool>,
        values: BTreeMap<String, Value>,
    ) -> Result<PluginSettingsEntry, SettingsError> {
        let guard = self.mutation.clone().lock_owned().await;
        let mut registry = (*self.registry()).clone();
        let plugin = registry
            .plugins
            .get(id)
            .ok_or(SettingsError::UnknownPlugin)?;
        registry
            .settings
            .update_plugin(&plugin.manifest, enabled, values)
            .map_err(|_| SettingsError::Invalid)?;
        let redacted = registry.settings.redacted_plugin(&plugin.manifest);
        let id = id.to_owned();
        self.save_settings(guard, registry, move |settings, db| {
            settings.save_plugin(db, &id)
        })
        .await?;
        Ok(redacted)
    }

    async fn save_settings(
        &self,
        guard: OwnedMutexGuard<()>,
        registry: PluginRegistry,
        save: impl FnOnce(&PluginSettings, &Db) -> Result<(), DbError> + Send + 'static,
    ) -> Result<(), SettingsError> {
        let db = self.db.clone();
        let snapshot = self.registry.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            save(&registry.settings, &db).map_err(|_| SettingsError::Save)?;
            *snapshot.write().expect("plugin registry poisoned") = Arc::new(registry);
            Ok(())
        })
        .await
        .map_err(|_| SettingsError::Save)?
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
        registry: &PluginRegistry,
        plugin: &LoadedPlugin,
        config: &ScraperConfig,
        external_ids: BTreeMap<String, String>,
        require_enabled: bool,
    ) -> Result<(PluginRuntime, PluginContext), String> {
        let (runtime, ctx) =
            plugin.invocation(&registry.settings, config, external_ids, require_enabled)?;
        #[cfg(test)]
        let runtime = {
            let mut runtime = runtime;
            runtime.http.mock = *self.mock.lock().unwrap();
            runtime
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

    pub async fn test_plugin(
        &self,
        id: &str,
        config: &ScraperConfig,
    ) -> Result<PluginTestResult, String> {
        let registry = self.registry();
        let (runtime, ctx) = self.invocation(
            &registry,
            registry.plugin(id)?,
            config,
            BTreeMap::new(),
            false,
        )?;
        runtime
            .call_test(&ctx)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn search_game(
        &self,
        item_id: &str,
        id: &str,
        config: &ScraperConfig,
        query: Option<&str>,
    ) -> Result<AggregatedSearchResult, String> {
        let game = self.game(item_id)?;
        let query = interactive_query(&game, query);
        let external_ids = interactive_external_ids(&game, &query);
        let registry = self.registry();
        let plugin = registry.plugin(id)?;
        let (runtime, ctx) = self.invocation(&registry, plugin, config, external_ids, true)?;
        let candidates = if query.is_empty()
            && !ctx
                .external_ids
                .contains_key(&plugin.manifest.external_id_key)
        {
            Vec::new()
        } else {
            runtime.call_search(&ctx, &query).await?
        };
        Ok(AggregatedSearchResult {
            query,
            candidates: plugin.tag_candidates(candidates, &game),
            errors: Vec::new(),
        })
    }

    pub async fn search_game_all(
        &self,
        item_id: &str,
        config: &ScraperConfig,
        query: Option<&str>,
    ) -> Result<AggregatedSearchResult, ScrapeError> {
        let game = self.game(item_id)?;
        let explicit_id = query.and_then(|term| query_id(term.trim())).is_some();
        let query = interactive_query(&game, query);
        let external_ids = interactive_external_ids(&game, &query);
        let registry = self.registry();
        let enabled = |plugin: &&Arc<LoadedPlugin>| {
            registry.settings.effective_plugin(&plugin.manifest).enabled
        };
        let mut plugins: Vec<_> = config
            .providers
            .iter()
            .filter_map(|id| registry.plugins.get(id))
            .filter(enabled)
            .collect();
        if plugins.is_empty() {
            plugins.extend(registry.plugins.values().filter(enabled));
        }

        let mut result = tokio::task::LocalSet::new()
            .run_until(async {
                let searches: Vec<_> = plugins
                    .into_iter()
                    .map(|plugin| {
                        let invocation =
                            self.invocation(&registry, plugin, config, external_ids.clone(), true);
                        let query = query.clone();
                        let external_id_key = plugin.manifest.external_id_key.clone();
                        let task = tokio::task::spawn_local(async move {
                            let (runtime, ctx) = invocation?;
                            if query.is_empty() && !ctx.external_ids.contains_key(&external_id_key)
                            {
                                Ok(Vec::new())
                            } else {
                                runtime.call_search(&ctx, &query).await
                            }
                        });
                        (plugin, task)
                    })
                    .collect();
                let mut result = AggregatedSearchResult {
                    query,
                    candidates: Vec::new(),
                    errors: Vec::new(),
                };
                for (plugin, task) in searches {
                    match task
                        .await
                        .map_err(|error| error.to_string())
                        .and_then(|result| result)
                    {
                        Ok(candidates) => result
                            .candidates
                            .extend(plugin.tag_candidates(candidates, &game)),
                        Err(message) => result.errors.push(PluginSearchError {
                            plugin_id: plugin.manifest.id.clone(),
                            plugin_name: plugin.manifest.name.clone(),
                            message,
                        }),
                    }
                }
                result
            })
            .await;
        if !explicit_id {
            let mut scored: Vec<_> = result
                .candidates
                .into_iter()
                .map(|candidate| {
                    let (score, _) = effective_score(
                        &result.query,
                        &result.query,
                        &game.category_path,
                        &candidate.candidate,
                    );
                    (score, candidate)
                })
                .collect();
            scored.sort_by(|(a, _), (b, _)| b.total_cmp(a));
            result.candidates = scored.into_iter().map(|(_, candidate)| candidate).collect();
        }
        Ok(result)
    }

    pub async fn apply_game(
        &self,
        item_id: &str,
        id: &str,
        config: &ScraperConfig,
        request: &FetchRequest,
        mode: ScrapeMode,
    ) -> Result<ApplyResult, String> {
        let _guard = self.lock_item(item_id).await;
        let game = self.game(item_id)?;
        let registry = self.registry();
        let plugin = registry.plugin(id)?;
        let (runtime, ctx) = self.invocation(&registry, plugin, config, game.external_ids, true)?;
        self.apply(item_id, plugin, &runtime, &ctx, request, mode)
            .await
            .map_err(|error| error.message)
    }

    async fn apply(
        &self,
        item_id: &str,
        plugin: &LoadedPlugin,
        runtime: &PluginRuntime,
        ctx: &PluginContext,
        request: &FetchRequest,
        mode: ScrapeMode,
    ) -> Result<ApplyResult, ScrapeError> {
        let mut payload = runtime.call_fetch(ctx, request).await?;
        payload
            .assets
            .retain(|slot, _| request.want_artwork && request.slots.contains(slot));
        merge_and_write_meta(
            self,
            item_id,
            &plugin.manifest.external_id_key,
            payload,
            mode,
            &runtime.http,
        )
        .await
        .map_err(|_| format!("{}: could not apply metadata", plugin.manifest.id).into())
    }

    pub async fn auto_scrape_game(
        &self,
        item_id: &str,
        config: &ScraperConfig,
        plugin_id: Option<&str>,
        mode: Option<ScrapeMode>,
    ) -> Result<AutoScrapeResult, ScrapeError> {
        let _guard = self.lock_item(item_id).await;
        let mut game = self.game(item_id)?;
        let prebound_ids = game.external_ids.clone();
        let queries = build_search_queries(&game.folder_name);
        let mode = mode.unwrap_or(config.default_mode);
        let providers: Vec<_> = plugin_id.map_or_else(
            || config.providers.iter().map(String::as_str).collect(),
            |id| vec![id],
        );
        let registry = self.registry();
        if let Some(id) = plugin_id {
            registry.plugin(id)?;
        }
        let mut result = AutoScrapeResult::default();
        let mut failed = false;
        for id in providers {
            if queries.is_empty() && game.external_ids.is_empty() {
                break;
            }
            let applied = async {
                let plugin = registry.plugin(id)?;
                let bound_id = prebound_ids
                    .get(&plugin.manifest.external_id_key)
                    .filter(|id| !id.trim().is_empty());
                let already_matched = result.status == AutoScrapeStatus::Succeeded;
                if bound_id.is_none() && (already_matched || queries.is_empty()) {
                    return Ok(None);
                }
                let mut external_ids = game.external_ids.clone();
                if let Some(id) = bound_id {
                    external_ids.insert(plugin.manifest.external_id_key.clone(), id.clone());
                } else {
                    external_ids.remove(&plugin.manifest.external_id_key);
                }
                let (runtime, ctx) =
                    self.invocation(&registry, plugin, config, external_ids, true)?;
                let matched = if let Some(id) = bound_id {
                    id.clone()
                } else {
                    let mut candidates = Vec::new();
                    let matched = search_best(
                        id,
                        &runtime,
                        &ctx,
                        &queries,
                        &game.category_path,
                        &mut candidates,
                    )
                    .await?;
                    let Some(matched) = matched else {
                        if let Some(candidate) =
                            candidates.iter().max_by(|a, b| a.score.total_cmp(&b.score))
                        {
                            result.warnings.push(format!(
                                "{} search: {} ({:.2}, {})",
                                id,
                                candidate.title,
                                candidate.score,
                                candidate
                                    .rejection
                                    .expect("unmatched candidates have a rejection"),
                            ));
                        }
                        return Ok(None);
                    };
                    candidates[matched].external_id.clone()
                };
                let request = FetchRequest {
                    id: matched,
                    want_artwork: true,
                    slots: AssetSlot::ALL
                        .iter()
                        .map(|slot| slot.as_str().into())
                        .collect(),
                };
                // Subsequent providers can only fill slots left by the first match.
                let mode = if already_matched {
                    ScrapeMode::FillMissing
                } else {
                    mode
                };
                let applied = self
                    .apply(item_id, plugin, &runtime, &ctx, &request, mode)
                    .await?;
                Ok::<_, ScrapeError>(Some((request.id, applied)))
            }
            .await;
            match applied {
                Ok(Some((matched, applied))) => {
                    result.status = AutoScrapeStatus::Succeeded;
                    game = applied.game.clone();
                    result.applied.push((id.into(), matched, applied));
                }
                Ok(None) => {}
                Err(error) => {
                    failed = true;
                    result.warnings.push(error.message);
                }
            }
        }
        if result.applied.is_empty() && failed {
            result.status = AutoScrapeStatus::Failed;
        }

        Ok(result)
    }
}

#[derive(Serialize)]
struct ScoredCandidate {
    provider: String,
    query: String,
    external_id: String,
    title: String,
    score: f64,
    accepted: bool,
    rejection: Option<&'static str>,
}

fn interactive_query(game: &GameRecord, query: Option<&str>) -> String {
    query
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map_or_else(
            || {
                build_search_queries(&game.folder_name)
                    .into_iter()
                    .next()
                    .unwrap_or_default()
            },
            str::to_owned,
        )
}

fn interactive_external_ids(game: &GameRecord, query: &str) -> BTreeMap<String, String> {
    if query.is_empty() {
        game.external_ids
            .iter()
            .filter(|(_, id)| !id.trim().is_empty())
            .map(|(key, id)| (key.clone(), id.clone()))
            .collect()
    } else {
        BTreeMap::new()
    }
}

fn normalize_prefix_title(title: &str) -> String {
    const HALFWIDTH_KANA: [char; 63] = [
        '。', '「', '」', '、', '・', 'ヲ', 'ァ', 'ィ', 'ゥ', 'ェ', 'ォ', 'ャ', 'ュ', 'ョ', 'ッ',
        'ー', 'ア', 'イ', 'ウ', 'エ', 'オ', 'カ', 'キ', 'ク', 'ケ', 'コ', 'サ', 'シ', 'ス', 'セ',
        'ソ', 'タ', 'チ', 'ツ', 'テ', 'ト', 'ナ', 'ニ', 'ヌ', 'ネ', 'ノ', 'ハ', 'ヒ', 'フ', 'ヘ',
        'ホ', 'マ', 'ミ', 'ム', 'メ', 'モ', 'ヤ', 'ユ', 'ヨ', 'ラ', 'リ', 'ル', 'レ', 'ロ', 'ワ',
        'ン', '\u{3099}', '\u{309a}',
    ];
    let mut normalized = String::with_capacity(title.len());
    for (index, word) in title.split_whitespace().enumerate() {
        if index > 0 {
            normalized.push(' ');
        }
        for ch in word.chars() {
            let ch = match ch {
                '！'..='～' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
                '｡'..='ﾟ' => HALFWIDTH_KANA[(ch as u32 - '｡' as u32) as usize],
                _ => ch,
            };
            // Compose kana voicing so that halfwidth and precomposed kana compare equally.
            let (plain, voiced) = match ch {
                '\u{3099}' => (
                    "ウカキクケコサシスセソタチツテトハヒフヘホワヰヱヲ",
                    "ヴガギグゲゴザジズゼゾダヂヅデドバビブベボヷヸヹヺ",
                ),
                '\u{309a}' => ("ハヒフヘホ", "パピプペポ"),
                _ => {
                    normalized.extend(ch.to_lowercase());
                    continue;
                }
            };
            if let Some(composed) = normalized
                .chars()
                .next_back()
                .and_then(|last| {
                    plain
                        .chars()
                        .zip(voiced.chars())
                        .find(|&(base, _)| base == last)
                })
                .map(|(_, composed)| composed)
            {
                normalized.pop();
                normalized.push(composed);
            } else {
                normalized.extend(ch.to_lowercase());
            }
        }
    }
    normalized
}

fn prefix_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_ascii_punctuation()
        || matches!(
            ch,
            '【' | '】' | '「' | '」' | '・' | '。' | '、' | '–' | '—' | '…'
        )
}

fn starts_with_sequel_number(tail: &str) -> bool {
    let tail = tail.trim_start();
    if tail.starts_with(char::is_numeric) {
        return true;
    }
    let numeral = tail.split(prefix_boundary).next().unwrap_or_default();
    if numeral.is_empty() {
        return false;
    }

    // Roman numerals have one group for each decimal place, in descending order.
    let mut rest = numeral.trim_start_matches('m');
    for (one, five, four, nine) in [
        ('c', 'd', "cd", "cm"),
        ('x', 'l', "xl", "xc"),
        ('i', 'v', "iv", "ix"),
    ] {
        if let Some(suffix) = rest.strip_prefix(nine).or_else(|| rest.strip_prefix(four)) {
            rest = suffix;
        } else {
            rest = rest.strip_prefix(five).unwrap_or(rest);
            for _ in 0..3 {
                if let Some(suffix) = rest.strip_prefix(one) {
                    rest = suffix;
                }
            }
        }
    }
    rest.is_empty()
}

fn is_cjk_script(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
    )
}

fn prefix_char_weight(ch: char) -> usize {
    if is_cjk_script(ch) {
        2
    } else {
        1
    }
}

fn prefix_coverage_score(primary_query: &str, candidate_name: &str) -> Option<f64> {
    let primary = normalize_prefix_title(primary_query);
    let candidate = normalize_prefix_title(candidate_name);
    let mut primary_chars = primary.char_indices().filter(|(_, ch)| !ch.is_whitespace());
    let mut matched_weight = 0;
    let mut prefix_end = 0;
    for ch in candidate.chars().filter(|ch| !ch.is_whitespace()) {
        let (offset, primary_char) = primary_chars.next()?;
        if ch != primary_char {
            return None;
        }
        matched_weight += prefix_char_weight(primary_char);
        prefix_end = offset + primary_char.len_utf8();
    }

    // Keep the separator after the last matched character for the boundary check.
    let tail = &primary[prefix_end..];
    if !tail.starts_with(prefix_boundary) || starts_with_sequel_number(tail) {
        return None;
    }

    let letters = title_letters(&candidate);
    let eligible = if candidate.is_ascii() {
        candidate.bytes().filter(u8::is_ascii_alphanumeric).count() >= 5
    } else {
        letters >= 3
    };
    let min_coverage = if letters >= 6
        && candidate
            .chars()
            .any(|ch| !ch.is_ascii() && ch.is_alphabetic() && !ch.is_numeric())
    {
        0.38
    } else {
        0.45
    };
    let tail_weight = primary_chars
        .map(|(_, ch)| prefix_char_weight(ch))
        .sum::<usize>();
    let ratio = matched_weight as f64 / (matched_weight + tail_weight) as f64;
    (eligible && ratio >= min_coverage).then_some(0.84 + 0.14 * ratio)
}

fn match_rejection(query: &str, score: f64) -> Option<&'static str> {
    let length = query.chars().filter(|ch| ch.is_alphanumeric()).count();
    if length <= 6 || (query.is_ascii() && length <= 8) {
        (score < 0.92).then_some("short_query")
    } else {
        (score < DEFAULT_MATCH_THRESHOLD).then_some("low_confidence")
    }
}

fn candidate_subtitle_prefix_score(query: &str, candidate_name: &str) -> Option<f64> {
    let query = normalize_prefix_title(query);
    let eligible = if query.is_ascii() {
        query.bytes().filter(u8::is_ascii_alphanumeric).count() >= 5
    } else {
        title_letters(&query) >= 3
    };
    let candidate = normalize_prefix_title(candidate_name);
    let tail = candidate.strip_prefix(&query)?.trim_start();
    if !eligible || !tail.starts_with(['-', ':', '~', '—', '–', '(', '[', '【']) {
        return None;
    }
    let subtitle = tail.trim_start_matches(prefix_boundary);
    (!subtitle.is_empty() && !starts_with_sequel_number(subtitle)).then_some(0.90)
}

fn creator_context_matches(category_path: &[String], candidate: &SearchCandidate) -> bool {
    fn normalize(name: &str) -> String {
        let name = normalize_prefix_title(name);
        let mut inner = name.as_str();
        while let Some(end) = writer::edge_block_end(inner.char_indices(), false) {
            if end != inner.len() {
                break;
            }
            let open = inner.chars().next().unwrap();
            let close = inner.chars().next_back().unwrap();
            inner = inner[open.len_utf8()..end - close.len_utf8()].trim();
        }
        inner.to_owned()
    }

    let creators: Vec<_> = candidate
        .developers
        .iter()
        .chain(&candidate.publishers)
        .map(|name| normalize(name))
        .collect();
    category_path.iter().any(|layer| {
        let layer = normalize(layer);
        layer
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .take(2)
            .count()
            == 2
            && creators.contains(&layer)
    })
}

fn effective_score(
    query: &str,
    primary_query: &str,
    category_path: &[String],
    candidate: &SearchCandidate,
) -> (f64, bool) {
    let title_score = std::iter::once(&candidate.title)
        .chain(&candidate.aliases)
        .map(|name| {
            match_score(query, name)
                .max(prefix_coverage_score(primary_query, name).unwrap_or(0.0))
                .max(candidate_subtitle_prefix_score(query, name).unwrap_or(0.0))
        })
        .fold(0.0, f64::max);
    let creator_match = title_score >= 0.65 && creator_context_matches(category_path, candidate);
    (
        title_score + if creator_match { 0.25 } else { 0.0 },
        creator_match,
    )
}

fn query_id(query: &str) -> Option<(&'static str, &str)> {
    let is_digits =
        |digits: &str| !digits.is_empty() && digits.bytes().all(|ch| ch.is_ascii_digit());
    if query.strip_prefix(['v', 'V']).is_some_and(is_digits) {
        return Some(("vndb", query));
    }
    let (prefix, digits) = query.split_once([':', '='])?;
    let digits = digits.trim();
    (prefix.trim_end().eq_ignore_ascii_case("appid") && is_digits(digits))
        .then_some(("steam", digits))
}

async fn search_best(
    provider: &str,
    runtime: &PluginRuntime,
    ctx: &PluginContext,
    queries: &[String],
    category_path: &[String],
    scored: &mut Vec<ScoredCandidate>,
) -> Result<Option<usize>, String> {
    let Some(primary_query) = queries.first() else {
        return Ok(None);
    };
    for query in queries {
        let start = scored.len();
        for candidate in runtime.call_search(ctx, query).await? {
            let (mut score, creator_match) =
                effective_score(query, primary_query, category_path, &candidate);
            let explicit = query_id(query).is_some_and(|(source, id)| {
                source == provider && id.eq_ignore_ascii_case(&candidate.id)
            });
            let mut rejection = if explicit || creator_match {
                None
            } else {
                match_rejection(query, score)
            };
            if explicit {
                score = score.max(1.0);
            }
            if candidate.id.trim().is_empty() || candidate.title.trim().is_empty() {
                rejection = Some("invalid_candidate");
            }
            scored.push(ScoredCandidate {
                provider: provider.into(),
                query: query.clone(),
                external_id: candidate.id,
                title: candidate.title,
                score,
                accepted: false,
                rejection,
            });
        }
        if let Some((offset, best)) = scored[start..]
            .iter_mut()
            .enumerate()
            .filter(|(_, candidate)| candidate.rejection.is_none())
            .max_by(|(_, a), (_, b)| {
                a.score
                    .total_cmp(&b.score)
                    .then_with(|| b.external_id.cmp(&a.external_id))
            })
        {
            best.accepted = true;
            for candidate in &mut scored[start..] {
                if !candidate.accepted && candidate.rejection.is_none() {
                    candidate.rejection = Some("lower_rank");
                }
            }
            return Ok(Some(start + offset));
        }
    }
    Ok(None)
}

#[cfg(test)]
#[test]
fn prefix_coverage_aligns_different_internal_spacing() {
    let primary = "裏教師～背徳の淫悦授業～ インモラルエディション";
    let score = prefix_coverage_score(primary, "裏教師 ～背徳の淫悦授業～").unwrap();
    assert_eq!(
        Some(score),
        prefix_coverage_score(primary, "裏教師～背徳の淫悦授業～")
    );
    assert_eq!(
        prefix_coverage_score(
            "裏教師～背徳の淫悦授業～追加内容",
            "裏教師 ～背徳の淫悦授業～"
        ),
        None
    );

    let score = prefix_coverage_score(
        "牝教師 ～淫辱の教室～ 追加収録と 未公開資料の同梱版",
        "牝教師～淫辱の教室～",
    )
    .unwrap();
    assert!((0.84 + 0.14 * 0.38..0.84 + 0.14 * 0.45).contains(&score));
    assert_eq!(
        prefix_coverage_score("ABCDEF 未公開資料の同梱版", "ABCDEF"),
        None
    );
    assert_eq!(
        prefix_coverage_score("幻想物語 未公開資料の同梱版", "幻想物語"),
        None
    );
}

#[cfg(test)]
#[test]
fn prefix_coverage_requires_a_complete_title_and_rejects_sequel_numbers() {
    for (primary, title) in [
        ("Ｌｏｎｇ　 Ｔｉｔｌｅ： إصدار خاص", "long title"),
        ("ｶﾞｰﾃﾞﾝ　未知", "ガーデン"),
        ("幻想世界完整作品名 任意未知发行后缀", "幻想世界完整作品名"),
        (
            "Long Official Title: Невідомий додаток",
            "Long Official Title",
        ),
        ("Long Title: Civil", "Long Title"),
    ] {
        let score = prefix_coverage_score(primary, title).unwrap();
        assert!((0.90..0.98).contains(&score), "{primary}: {score}");
    }
    for (primary, title) in [
        ("裏教師2", "裏教師"),
        ("裏教師 2", "裏教師"),
        ("裏教師 II", "裏教師"),
        ("裏 教師 2", "裏教師"),
        ("裏教師 II", "裏 教師"),
        ("裏教師 III～副題～", "裏教師"),
        ("裏教師　ＩＶ", "裏教師"),
        ("裏教師 V: 補足", "裏教師"),
        ("裏教師 VI", "裏教師"),
        ("裏教師 ２", "裏教師"),
        ("裏教師追加内容", "裏教師"),
        ("ABCD Unknown", "ABCD"),
        ("作品 未知", "作品"),
        ("Title a very long unrelated suffix", "Title"),
        ("UKIE", "Yukie"),
    ] {
        assert_eq!(prefix_coverage_score(primary, title), None, "{primary}");
    }

    let primary = "牝教師2 ～淫従の螺旋～ 任意後綴";
    assert_eq!(prefix_coverage_score(primary, "牝教師"), None);
    assert!(
        prefix_coverage_score(primary, "牝教師2 ～淫従の螺旋～").unwrap()
            > prefix_coverage_score(primary, "牝教師2 ～淫従の螺旋").unwrap_or_default()
    );
    let primary = "Long Official Title: Subtitle Unknown";
    assert!(
        prefix_coverage_score(primary, "Long Official Title: Subtitle").unwrap()
            > prefix_coverage_score(primary, "Long Official Title").unwrap()
    );

    let score = prefix_coverage_score("堕ちる人妻 Animation", "堕ちる人妻").unwrap();
    assert!(score >= 0.90, "堕ちる人妻 Animation: {score}");
    assert_eq!(
        prefix_coverage_score("堕ちる人妻 Complete Edition", "堕ちる人妻"),
        None
    );
    assert_eq!(
        prefix_coverage_score("恋する A Very Long Unrelated English Suffix", "恋する"),
        None
    );
}

#[cfg(test)]
#[tokio::test]
async fn rejects_short_fuzzy_matches_and_scores_fallback_with_primary_query() {
    assert_eq!(match_rejection("UKIE", 0.80), Some("short_query"));
    let manifest =
        PluginManifest::parse(include_str!("../../../plugins/vndb/plugin.toml"), None).unwrap();
    let runtime = PluginRuntime::new(
        &manifest,
        r#"return {search = function(_, query)
            if query == "UKIE" then
                return {{id = "v1", title = "Yukie", confidence = 1, developers = {"Studio"}}}
            end
            if query == "妻蜜ねぶり" then
                return {{id = "v2", title = "Localized title", aliases = {"妻蜜ねぶり～蒸れた柔肌に恋して…～"}}}
            end
            return {}
        end}"#
            .into(),
        &NetworkSettings::default(),
    )
    .unwrap();
    let mut candidates = Vec::new();
    let ctx = PluginContext::default();
    assert_eq!(
        search_best(
            "vndb",
            &runtime,
            &ctx,
            &["UKIE".into()],
            &[],
            &mut candidates
        )
        .await
        .unwrap(),
        None
    );
    assert_eq!(candidates[0].score, 0.8);
    assert_eq!(candidates[0].rejection, Some("short_query"));
    let matched = search_best(
        "vndb",
        &runtime,
        &ctx,
        &["UKIE".into()],
        &["Studio".into()],
        &mut candidates,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(candidates[matched].score, 1.05);
    assert!(candidates[matched].accepted);
    let queries = build_search_queries("妻蜜ねぶり～蒸れた柔肌に恋して…～ 任意后缀");
    let matched = search_best("vndb", &runtime, &ctx, &queries, &[], &mut candidates)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(candidates[matched].query, "妻蜜ねぶり");
    let score = candidates[matched].score;
    assert!((0.92..0.98).contains(&score));
    assert!(candidates[matched].accepted);
}

pub async fn inspect_scrape(
    data_dir: &Path,
    library: &LibraryConfig,
    limit: usize,
    online: bool,
) -> io::Result<Value> {
    let start = std::time::Instant::now();
    let preview = preview_library_scan(&library.paths, &library.scan, limit);
    let mut providers = Vec::new();
    let mut load_errors = Vec::new();
    if online && !preview.items.is_empty() {
        // Plugin settings are persisted in SQLite. Inspection uses manifest defaults.
        let registry = ScraperManager::load_registry(
            data_dir,
            PluginSettings::default(),
            Some(&library.scraper.providers),
        )
        .await?;
        for id in &library.scraper.providers {
            let invocation = registry.plugin(id).and_then(|plugin| {
                plugin.invocation(&registry.settings, &library.scraper, BTreeMap::new(), true)
            });
            providers.push((id, invocation));
        }
        load_errors = registry.errors;
    }
    let mut counts = BTreeMap::from([
        ("planned", 0),
        ("skipped_invalid", 0),
        ("matched", 0),
        ("unmatched", 0),
        ("rejected", 0),
        ("error", 0),
    ]);
    let mut items = Vec::new();
    for item in preview.items {
        let queries = build_search_queries(&item.folder_name);
        let mut candidates = Vec::new();
        let mut matched = None;
        let mut errors = Vec::new();
        let (status, reason) = if queries.is_empty() {
            ("skipped_invalid", Some("invalid_query"))
        } else if !online {
            ("planned", None)
        } else {
            for (id, invocation) in &providers {
                match invocation {
                    Ok((runtime, ctx)) => {
                        match search_best(
                            id,
                            runtime,
                            ctx,
                            &queries,
                            &item.category_path,
                            &mut candidates,
                        )
                        .await
                        {
                            Ok(found) => matched = matched.or(found),
                            Err(error) => errors.push(error),
                        }
                    }
                    Err(error) => errors.push(format!("{id} search setup: {error}")),
                }
            }
            if matched.is_some() {
                ("matched", None)
            } else if !errors.is_empty() {
                ("error", Some("provider_error"))
            } else if let Some(candidate) =
                candidates.iter().max_by(|a, b| a.score.total_cmp(&b.score))
            {
                ("rejected", candidate.rejection)
            } else if providers.is_empty() {
                ("unmatched", Some("no_providers"))
            } else {
                ("unmatched", Some("no_candidates"))
            }
        };
        *counts.get_mut(status).expect("known inspect status") += 1;
        items.push(serde_json::json!({
            "folder_name": item.folder_name,
            "category_path": item.category_path,
            "queries": queries,
            "status": status,
            "reason": reason,
            "match": matched.map(|index| &candidates[index]),
            "candidates": candidates,
            "errors": errors,
        }));
    }
    Ok(serde_json::json!({
        "library": library.id,
        "online": online,
        "use_standard_package_layout": library.scan.use_standard_package_layout,
        "providers": library.scraper.providers,
        "total": preview.total_games,
        "processed": items.len(),
        "truncated": preview.truncated,
        "duration_ms": start.elapsed().as_millis(),
        "counts": counts,
        "items": items,
        "scan_errors": preview.errors,
        "plugin_load_errors": load_errors,
    }))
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

    #[test]
    fn subtitle_prefix_requires_a_delimiter_a_full_title_and_a_non_sequel() {
        for name in [
            "Discipline -The Record of a Crusade-",
            "ＤＩＳＣＩＰＬＩＮＥ：The Record of a Crusade",
            "Discipline【The Record of a Crusade】",
        ] {
            assert_eq!(
                candidate_subtitle_prefix_score("Discipline", name),
                Some(0.90)
            );
        }
        for (query, name) in [
            ("Discipline", "Discipline LS"),
            ("Discipline", "Disciplines - A Story"),
            ("Long Game", "Long Game 2"),
            ("Long Game", "Long Game II"),
            ("Long Game", "Long Game - 2"),
            ("Long Game", "Long Game: (II)"),
            ("Game", "Game 2"),
            ("Game", "Game II"),
            ("Game", "Game: A Story"),
            ("物語", "物語：異聞"),
        ] {
            assert_eq!(candidate_subtitle_prefix_score(query, name), None, "{name}");
        }
        assert_eq!(
            candidate_subtitle_prefix_score("幻想録", "幻想録 ～異聞～"),
            Some(0.90)
        );
    }

    #[test]
    fn creator_context_normalizes_both_sides_and_requires_a_full_name() {
        let candidate: SearchCandidate = serde_json::from_value(json!({
            "id":"v1", "title":"Yukie",
            "developers":["Empress", "A", "B C"],
            "publishers":["【 Ｓｏｍｅ　　Ｐｕｂｌｉｓｈｅｒ 】", "（ｅｍｐｒｅｓｓ）"]
        }))
        .unwrap();
        for layer in ["Empress", "［（ｅｍｐｒｅｓｓ）］", "sOmE   pUbLiShEr"] {
            assert!(creator_context_matches(
                &["Other".into(), layer.into()],
                &candidate
            ));
        }
        for layer in ["A", "(Ａ)", "B", "B   ", "Empress Works", "(Empress]"] {
            assert!(!creator_context_matches(&[layer.into()], &candidate));
        }
        assert_eq!(
            effective_score("UKIE", "UKIE", &["Empress".into()], &candidate),
            (1.05, true)
        );
        assert_eq!(
            effective_score("Unrelated", "Unrelated", &["Empress".into()], &candidate),
            (match_score("Unrelated", "Yukie"), false)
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
        ctx.settings.insert("title_lang".into(), json!("en"));
        ctx.languages = vec!["ko".into(), "ja".into(), "en".into()];
        assert_eq!(
            runtime.call_search(&ctx, "v17").await.unwrap()[0].title,
            "エバーセブンティーン"
        );
        ctx.languages = vec!["ko".into(), "en".into()];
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
