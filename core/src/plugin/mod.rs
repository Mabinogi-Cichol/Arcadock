use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OnceCell, OwnedMutexGuard};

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
}

#[cfg(test)]
mod tests;
