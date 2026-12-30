use super::*;
use crate::catalog::{GameComponent, SourceKind};
use runtime::RomFileHint;
use std::io::Read;

pub(super) const PROVIDER_BATCH_SIZE: usize = 100;
const ROM_HASH_MAX_BYTES: u64 = 64 * 1024 * 1024;

async fn rom_file_hint(
    source_kind: SourceKind,
    path: &Path,
    components: &[GameComponent],
) -> Result<Option<RomFileHint>, String> {
    if source_kind != SourceKind::Rom || !components.is_empty() {
        return Ok(None);
    }
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || hash_rom_file(&path))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("cannot read ROM fingerprint: {error}"))
}

fn hash_rom_file(path: &Path) -> io::Result<Option<RomFileHint>> {
    if matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst")
    ) {
        return Ok(None);
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > ROM_HASH_MAX_BYTES {
        return Ok(None);
    }
    let file = fs::File::open(path)?;
    let mut reader = file.take(ROM_HASH_MAX_BYTES + 1);
    let mut hasher = crc32fast::Hasher::new();
    let mut buffer = [0; 64 * 1024];
    let mut file_size = 0;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file_size += read as u64;
        if file_size > ROM_HASH_MAX_BYTES {
            return Ok(None);
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Some(RomFileHint {
        file_name: path.file_name().unwrap().to_string_lossy().into_owned(),
        file_size,
        crc32: format!("{:08X}", hasher.finalize()),
    }))
}

pub(super) struct ProviderBatch {
    provider: String,
    registry: Arc<PluginRegistry>,
    bindings: BTreeMap<String, String>,
    rows: BTreeMap<String, Value>,
}

impl ProviderBatch {
    pub(super) async fn fetch(mut self, runtime: PluginRuntime, ctx: PluginContext) -> Self {
        let ids: Vec<_> = self
            .bindings
            .values()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut pending = vec![ids.as_slice()];
        while let Some(ids) = pending.pop() {
            match runtime.call_fetch_batch(&ctx, ids).await {
                Ok(Some(rows)) => self.rows.extend(rows),
                Ok(None) => break,
                Err(error)
                    if ids.len() > 1
                        && (error.contains("exceeds its size limit")
                            || error.contains("memory error")) =>
                {
                    let (first, second) = ids.split_at(ids.len() / 2);
                    pending.extend([second, first]);
                }
                Err(error) => {
                    tracing::debug!(source = %self.provider, %error, "batch fetch fell back to single requests")
                }
            }
        }
        self
    }

    fn row(&self, registry: &Arc<PluginRegistry>, item_id: &str, bound_id: &str) -> Option<&Value> {
        if Arc::ptr_eq(registry, &self.registry) && self.bindings.get(item_id)?.as_str() == bound_id
        {
            return self.rows.get(bound_id);
        }
        None
    }
}

impl ScraperManager {
    pub(super) fn plan_provider_batches(
        &self,
        config: &ScraperConfig,
        items: &[String],
    ) -> Vec<(ProviderBatch, PluginRuntime, PluginContext)> {
        let registry = self.registry();
        let mut seen = BTreeSet::new();
        config
            .providers
            .iter()
            .filter(|id| seen.insert(*id))
            .filter_map(|provider| {
                let plugin = registry.plugins.get(provider)?;
                let manifest = &plugin.manifest;
                // Bundled batch hooks perform context-independent transport queries.
                if !manifest.batch_fetch || !matches!(plugin.source, PluginSource::Builtin) {
                    return None;
                }
                let bindings: BTreeMap<_, _> = {
                    let catalog = self.catalog.read().expect("catalog lock poisoned");
                    items
                        .iter()
                        .filter_map(|item| {
                            let id = catalog
                                .get_game(item)?
                                .external_ids
                                .get(&manifest.external_id_key)?;
                            manifest
                                .accepts_batch_id(id)
                                .then(|| (item.clone(), id.clone()))
                        })
                        .collect()
                };
                if bindings.len() < 2 {
                    return None;
                }
                let (runtime, ctx) = self
                    .invocation(&registry, plugin, config, BTreeMap::new(), true)
                    .ok()?;
                Some((
                    ProviderBatch {
                        provider: provider.clone(),
                        registry: registry.clone(),
                        bindings,
                        rows: BTreeMap::new(),
                    },
                    runtime,
                    ctx,
                ))
            })
            .collect()
    }

    pub(super) fn game(&self, id: &str) -> Result<GameRecord, String> {
        self.catalog
            .read()
            .expect("catalog lock poisoned")
            .get_game(id)
            .cloned()
            .ok_or_else(|| format!("unknown game {id:?}"))
    }

    pub(super) fn invocation(
        &self,
        registry: &PluginRegistry,
        plugin: &LoadedPlugin,
        config: &ScraperConfig,
        external_ids: BTreeMap<String, String>,
        require_enabled: bool,
    ) -> Result<(PluginRuntime, PluginContext), String> {
        let (runtime, ctx) = plugin.invocation(registry, config, external_ids, require_enabled)?;
        #[cfg(test)]
        let runtime = {
            let mut runtime = runtime;
            runtime.http.mock = *self.mock.lock().unwrap();
            runtime
        };
        Ok((runtime, ctx))
    }

    pub(super) async fn lock_item(&self, item_id: &str) -> OwnedMutexGuard<()> {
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
        let start = std::time::Instant::now();
        let guard = lock.lock_owned().await;
        tracing::debug!(
            lock_wait_ms = start.elapsed().as_millis(),
            "scrape item lock acquired"
        );
        guard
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
        let registry = self.registry();
        let plugin = registry.plugin(id)?;
        let explicit = unique_embedded_id(
            interactive_input(&game, query),
            registry
                .plugins
                .values()
                .filter(|plugin| registry.settings.effective_plugin(&plugin.manifest).enabled)
                .map(|plugin| &plugin.manifest),
        );
        let query = explicit
            .filter(|matched| matched.manifest.id == id)
            .map_or_else(|| interactive_query(&game, query), |matched| matched.query);
        let external_ids = interactive_external_ids(&game, &query);
        let (runtime, ctx) = self.invocation(&registry, plugin, config, external_ids, true)?;
        let mut ctx = ctx.with_source(game.platform.clone(), game.source_kind);
        let candidates = if query.is_empty()
            && !ctx
                .external_ids
                .contains_key(&plugin.manifest.external_id_key)
        {
            Vec::new()
        } else {
            if plugin.manifest.needs_rom_hash {
                ctx.rom_file =
                    rom_file_hint(game.source_kind, &game.root_path, &game.components).await?;
            }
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

        plugins.retain(|plugin| {
            plugin.manifest.supports_platform(game.platform.as_deref())
                || game
                    .external_ids
                    .get(&plugin.manifest.external_id_key)
                    .is_some_and(|id| !id.trim().is_empty())
        });
        let explicit = unique_embedded_id(
            interactive_input(&game, query),
            plugins.iter().map(|plugin| &plugin.manifest),
        );
        let explicit_id = explicit.is_some();
        if let Some(matched) = &explicit {
            plugins.retain(|plugin| plugin.manifest.id == matched.manifest.id);
        }
        let query =
            explicit.map_or_else(|| interactive_query(&game, query), |matched| matched.query);
        let external_ids = interactive_external_ids(&game, &query);
        let rom_file = if plugins.iter().any(|plugin| {
            plugin.manifest.needs_rom_hash
                && (!query.is_empty()
                    || external_ids.contains_key(&plugin.manifest.external_id_key))
        }) {
            rom_file_hint(game.source_kind, &game.root_path, &game.components).await?
        } else {
            None
        };

        let mut result = tokio::task::LocalSet::new()
            .run_until(async {
                let searches: Vec<_> = plugins
                    .into_iter()
                    .map(|plugin| {
                        let invocation = self
                            .invocation(&registry, plugin, config, external_ids.clone(), true)
                            .map(|(runtime, ctx)| {
                                let mut ctx =
                                    ctx.with_source(game.platform.clone(), game.source_kind);
                                if plugin.manifest.needs_rom_hash {
                                    ctx.rom_file = rom_file.clone();
                                }
                                (runtime, ctx)
                            });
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
                        game.platform.as_deref(),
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
        let mut ctx = ctx.with_source(game.platform.clone(), game.source_kind);
        if plugin.manifest.needs_rom_hash {
            ctx.rom_file =
                rom_file_hint(game.source_kind, &game.root_path, &game.components).await?;
        }
        let payload = runtime.call_fetch(&ctx, request).await?;
        self.apply(item_id, plugin, &runtime, request, payload, mode)
            .await
            .map_err(|error| error.message)
    }

    async fn apply(
        &self,
        item_id: &str,
        plugin: &LoadedPlugin,
        runtime: &PluginRuntime,
        request: &FetchRequest,
        mut payload: runtime::ScrapePayload,
        mode: ScrapeMode,
    ) -> Result<ApplyResult, ScrapeError> {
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
        self.auto_scrape_with_batch(item_id, config, plugin_id, mode, &[], None)
            .await
    }

    pub(super) async fn auto_scrape_with_batch(
        &self,
        item_id: &str,
        config: &ScraperConfig,
        plugin_id: Option<&str>,
        mode: Option<ScrapeMode>,
        batches: &[ProviderBatch],
        cancelled: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<AutoScrapeResult, ScrapeError> {
        let started = std::time::Instant::now();
        let _guard = self.lock_item(item_id).await;
        let mut game = self.game(item_id)?;
        let prebound_ids = game.external_ids.clone();
        let mode = mode.unwrap_or(config.default_mode);
        let mut providers: Vec<_> = plugin_id.map_or_else(
            || config.providers.iter().map(String::as_str).collect(),
            |id| vec![id],
        );
        let registry = self.registry();
        if let Some(id) = plugin_id {
            registry.plugin(id)?;
        }
        let explicit = unique_embedded_id(
            &game.folder_name,
            providers
                .iter()
                .filter_map(|id| registry.plugins.get(*id))
                .filter(|plugin| {
                    registry.settings.effective_plugin(&plugin.manifest).enabled
                        && (plugin_id.is_some()
                            || plugin.manifest.supports_platform(game.platform.as_deref())
                            || prebound_ids
                                .get(&plugin.manifest.external_id_key)
                                .is_some_and(|id| !id.trim().is_empty()))
                })
                .map(|plugin| &plugin.manifest),
        );
        if let Some(matched) = &explicit {
            let index = providers
                .iter()
                .position(|id| *id == matched.manifest.id)
                .expect("explicit match came from a configured provider");
            let provider = providers.remove(index);
            providers.insert(0, provider);
        }
        let queries = build_search_queries(&game.folder_name);
        let mut result = AutoScrapeResult::default();
        let mut failed = false;
        let rom_file = OnceCell::new();
        for id in providers {
            if cancelled.is_some_and(|signal| *signal.borrow()) {
                break;
            }
            if queries.is_empty() && explicit.is_none() && game.external_ids.is_empty() {
                break;
            }
            let provider_started = std::time::Instant::now();
            let applied = async {
                let plugin = registry.plugin(id)?;
                let bound_id = prebound_ids
                    .get(&plugin.manifest.external_id_key)
                    .filter(|id| !id.trim().is_empty());
                if plugin_id.is_none()
                    && bound_id.is_none()
                    && !plugin.manifest.supports_platform(game.platform.as_deref())
                {
                    return Ok(None);
                }
                let already_matched = result.status == AutoScrapeStatus::Succeeded;
                let queries = provider_queries(id, explicit.as_ref(), &queries);
                if bound_id.is_none() && (already_matched || queries.is_empty()) {
                    return Ok(None);
                }
                let mut external_ids = game.external_ids.clone();
                if let Some(id) = bound_id {
                    external_ids.insert(plugin.manifest.external_id_key.clone(), id.clone());
                } else {
                    external_ids.remove(&plugin.manifest.external_id_key);
                }
                let (mut runtime, ctx) =
                    self.invocation(&registry, plugin, config, external_ids, true)?;
                let mut ctx = ctx.with_source(game.platform.clone(), game.source_kind);
                if plugin.manifest.needs_rom_hash {
                    ctx.rom_file = rom_file
                        .get_or_init(|| {
                            rom_file_hint(game.source_kind, &game.root_path, &game.components)
                        })
                        .await
                        .clone()?;
                }
                if bound_id.is_none()
                    && matches!(plugin.source, PluginSource::Builtin)
                    && plugin.manifest.reuse_search_http
                    && explicit
                        .as_ref()
                        .is_some_and(|matched| matched.manifest.id == id)
                {
                    runtime.http.enable_search_reuse();
                }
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
                let request = FetchRequest::scrape(matched, true);
                // Subsequent providers can only fill slots left by the first match.
                let mode = if already_matched {
                    ScrapeMode::FillMissing
                } else {
                    mode
                };
                let row = batches
                    .iter()
                    .find(|batch| batch.provider == id)
                    .and_then(|batch| batch.row(&registry, item_id, bound_id?));
                let payload = match row {
                    Some(row) => runtime.call_fetch_with_row(&ctx, &request, row).await?,
                    None => runtime.call_fetch(&ctx, &request).await?,
                };
                let applied = self
                    .apply(item_id, plugin, &runtime, &request, payload, mode)
                    .await?;
                Ok::<_, ScrapeError>(Some((request.id, applied)))
            }
            .await;
            tracing::debug!(
                source = id,
                elapsed_ms = provider_started.elapsed().as_millis(),
                "scrape provider summary"
            );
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

        tracing::debug!(elapsed_ms = started.elapsed().as_millis(), status = ?result.status,
            "scrape item summary");
        Ok(result)
    }
}

#[derive(Serialize)]
pub(super) struct ScoredCandidate {
    pub(super) provider: String,
    pub(super) query: String,
    pub(super) external_id: String,
    pub(super) title: String,
    pub(super) score: f64,
    pub(super) accepted: bool,
    pub(super) rejection: Option<&'static str>,
}

fn interactive_input<'a>(game: &'a GameRecord, query: Option<&'a str>) -> &'a str {
    query
        .filter(|query| !query.trim().is_empty())
        .unwrap_or(&game.folder_name)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fingerprints_small_single_file_roms() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("game.gba");
        fs::write(&path, b"123456789").unwrap();
        let hint = rom_file_hint(SourceKind::Rom, &path, &[])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(hint.file_name, "game.gba");
        assert_eq!(hint.file_size, 9);
        assert_eq!(hint.crc32, "CBF43926");
        assert!(rom_file_hint(SourceKind::Archive, &path, &[])
            .await
            .unwrap()
            .is_none());
        assert!(rom_file_hint(SourceKind::Rom, directory.path(), &[])
            .await
            .unwrap()
            .is_none());

        for extension in ["ZIP", "7z", "rar", "tar", "gz", "xz", "bz2", "zst"] {
            let archive = path.with_extension(extension);
            fs::write(&archive, b"123456789").unwrap();
            assert!(hash_rom_file(&archive).unwrap().is_none(), "{extension}");
        }

        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(ROM_HASH_MAX_BYTES + 1).unwrap();
        assert!(rom_file_hint(SourceKind::Rom, &path, &[])
            .await
            .unwrap()
            .is_none());
    }
}
