use super::*;

impl ScraperManager {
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

    pub(super) fn registry(&self) -> Arc<PluginRegistry> {
        self.registry
            .read()
            .expect("plugin registry poisoned")
            .clone()
    }

    pub async fn reload(&self) -> io::Result<()> {
        let _guard = self.mutation.lock().await;
        let old = self.registry();
        let registry = Self::load_registry(
            &self.data_dir,
            old.settings.clone(),
            old.transport.clone(),
            None,
        )
        .await?;
        *self.registry.write().expect("plugin registry poisoned") = Arc::new(registry);
        Ok(())
    }

    pub(super) async fn load_registry(
        data_dir: &Path,
        settings: PluginSettings,
        transport: Arc<http::HttpTransport>,
        providers: Option<&[String]>,
    ) -> io::Result<PluginRegistry> {
        let mut registry = PluginRegistry {
            plugins: BTreeMap::new(),
            errors: Vec::new(),
            settings,
            transport,
        };
        let requested = |id: &str| providers.is_none_or(|ids| ids.iter().any(|item| item == id));
        let external = match external_root(data_dir) {
            Ok(root) => root,
            Err(error) => {
                registry.errors.push(PluginLoadError {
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
            Self::register(&mut registry, id, PluginSource::Builtin, files).await;
        }
        if let Some(root) = external {
            for entry in fs::read_dir(&root)? {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        registry.errors.push(PluginLoadError {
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
                Self::register(&mut registry, id, PluginSource::External, files).await;
            }
        }
        Ok(registry)
    }

    async fn register(
        registry: &mut PluginRegistry,
        id: String,
        source: PluginSource,
        files: Result<(String, String), String>,
    ) {
        let result = async {
            let (manifest, script) = files?;
            let manifest = PluginManifest::parse(&manifest, Some(&id))?;
            // Each registered ID owns one script and shares its cache across hook sandboxes.
            let runtime = PluginRuntime::with_script(
                &manifest,
                Arc::new(PluginScript::new(script)),
                registry.transport.clone(),
            )?;
            runtime
                .validate_script()
                .await
                .map_err(|_| "invalid plugin script")?;
            Ok(LoadedPlugin {
                manifest,
                source,
                script: runtime.script,
            })
        }
        .await;
        match result {
            Ok(plugin) => {
                registry.plugins.insert(id, Arc::new(plugin));
            }
            Err(message) => registry.errors.push(PluginLoadError {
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

    pub(super) fn plugin_list(registry: &PluginRegistry) -> Vec<PluginInfo> {
        registry
            .plugins
            .values()
            .map(|plugin| Self::plugin_info(registry, plugin))
            .collect()
    }

    pub(crate) fn plugin_capabilities(&self) -> Vec<Value> {
        let registry = self.registry();
        registry
            .plugins
            .values()
            .map(|plugin| {
                let manifest = &plugin.manifest;
                serde_json::json!({
                    "id": manifest.id,
                    "name": manifest.name,
                    "capabilities": manifest.capabilities,
                    "supported_platforms": manifest.supported_platforms,
                    "external_id_key": manifest.external_id_key,
                    "id_patterns": manifest.id_patterns,
                    "enabled": registry.settings.effective_plugin(manifest).enabled,
                })
            })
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
    pub(super) fn list_plugins(&self) -> Vec<PluginInfo> {
        Self::plugin_list(&self.registry())
    }

    #[cfg(test)]
    pub(super) fn load_errors(&self) -> Vec<PluginLoadError> {
        self.registry().errors.clone()
    }

    pub fn has_plugin(&self, id: &str) -> bool {
        self.registry().plugins.contains_key(id)
    }

    pub async fn update_network_settings(
        &self,
        update: impl Into<UpdateNetworkSettingsRequest>,
    ) -> Result<NetworkSettings, SettingsError> {
        let update = update.into();
        let guard = self.mutation.clone().lock_owned().await;
        let mut registry = (*self.registry()).clone();
        let current = registry.settings.network();
        let network = NetworkSettings {
            proxy_url: update
                .proxy_url
                .unwrap_or_else(|| current.proxy_url.clone()),
            request_timeout_secs: update
                .request_timeout_secs
                .unwrap_or(current.request_timeout_secs),
        };
        registry
            .settings
            .update_network(network)
            .map_err(|_| SettingsError::Invalid)?;
        let network = registry.settings.network();
        if let Some(transport) = registry.transport.with_network(network) {
            registry.transport = Arc::new(transport);
        }
        let public = network.redacted();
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
}

pub(super) fn external_root(data_dir: &Path) -> io::Result<Option<PathBuf>> {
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

pub(super) fn read_external(root: &Path, dir: &Path) -> io::Result<(String, String)> {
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
