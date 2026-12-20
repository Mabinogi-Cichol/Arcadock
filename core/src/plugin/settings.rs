use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use super::manifest::{PluginManifest, PluginSettingType};

const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSettings {
    pub proxy_url: String,
    pub request_timeout_secs: u64,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            proxy_url: String::new(),
            request_timeout_secs: 15,
        }
    }
}

impl NetworkSettings {
    pub(super) fn redacted(&self) -> Self {
        let mut network = self.clone();
        if let Ok(mut url) = Url::parse(&network.proxy_url) {
            if !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                url.set_username("").expect("proxy URL has a host");
                url.set_password(None).expect("proxy URL has a host");
                url.set_query(None);
                url.set_fragment(None);
                network.proxy_url = url.to_string();
            }
        }
        network
    }

    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if !(3..=60).contains(&self.request_timeout_secs) {
            return Err("request_timeout_secs must be between 3 and 60");
        }
        if !self.proxy_url.is_empty() {
            let url = Url::parse(&self.proxy_url).map_err(|_| "invalid proxy_url")?;
            if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") || !url.has_host() {
                return Err("proxy_url must be an HTTP, HTTPS, SOCKS5 or SOCKS5H URL");
            }
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginSettingsEntry {
    pub enabled: bool,
    pub values: BTreeMap<String, Value>,
}

impl Default for PluginSettingsEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            values: BTreeMap::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSettings {
    schema_version: u32,
    #[serde(default)]
    network: NetworkSettings,
    #[serde(default)]
    plugins: BTreeMap<String, PluginSettingsEntry>,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            network: NetworkSettings::default(),
            plugins: BTreeMap::new(),
        }
    }
}

impl PluginSettings {
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let file = match File::open(settings_path(data_dir)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let settings: Self = serde_json::from_reader(file).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "invalid plugin settings JSON")
        })?;
        if settings.schema_version != SCHEMA_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported plugin settings schema_version",
            ));
        }
        settings
            .network
            .validate()
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
        Ok(settings)
    }

    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        let path = settings_path(data_dir);
        let parent = path.parent().expect("settings path has a parent");
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.flush()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn network(&self) -> &NetworkSettings {
        &self.network
    }

    pub fn update_network(&mut self, network: NetworkSettings) -> Result<(), &'static str> {
        network.validate()?;
        self.network = network;
        Ok(())
    }

    pub fn update_plugin(
        &mut self,
        manifest: &PluginManifest,
        enabled: Option<bool>,
        values: BTreeMap<String, Value>,
    ) -> Result<(), String> {
        for (key, value) in &values {
            let schema = manifest
                .settings
                .iter()
                .find(|schema| schema.key == *key)
                .ok_or_else(|| format!("unknown plugin setting {key:?}"))?;
            if !schema.accepts(value)
                && !(schema.kind == PluginSettingType::Secret
                    && (value.is_null() || value == &json!({"clear": true})))
            {
                return Err(format!("invalid value for plugin setting {key:?}"));
            }
        }
        let entry = self.plugins.entry(manifest.id.clone()).or_default();
        if let Some(enabled) = enabled {
            entry.enabled = enabled;
        }
        for (key, value) in values {
            match value {
                Value::Null => {}
                Value::Object(_) => {
                    entry.values.insert(key, Value::String(String::new()));
                }
                _ => {
                    entry.values.insert(key, value);
                }
            }
        }
        Ok(())
    }

    pub fn effective_plugin(&self, manifest: &PluginManifest) -> PluginSettingsEntry {
        let stored = self.plugins.get(&manifest.id);
        PluginSettingsEntry {
            enabled: stored.is_none_or(|entry| entry.enabled),
            values: manifest
                .settings
                .iter()
                .filter_map(|schema| {
                    stored
                        .and_then(|entry| entry.values.get(&schema.key))
                        .or(schema.default.as_ref())
                        .map(|value| (schema.key.clone(), value.clone()))
                })
                .collect(),
        }
    }

    pub fn redacted_plugin(&self, manifest: &PluginManifest) -> PluginSettingsEntry {
        let mut entry = self.effective_plugin(manifest);
        for schema in &manifest.settings {
            if schema.kind == PluginSettingType::Secret {
                let has_value = entry
                    .values
                    .get(&schema.key)
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.is_empty());
                entry
                    .values
                    .insert(schema.key.clone(), json!({ "has_value": has_value }));
            }
        }
        entry
    }
}

fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins").join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_defaults_and_atomically_replaces_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = PluginSettings::load(dir.path()).unwrap();
        assert!(settings == PluginSettings::default());
        assert_eq!(settings.network().request_timeout_secs, 15);
        settings.save(dir.path()).unwrap();
        settings
            .update_network(NetworkSettings {
                proxy_url: "socks5h://user:password@example.com:1080".into(),
                request_timeout_secs: 3,
            })
            .unwrap();
        settings.save(dir.path()).unwrap();
        assert!(PluginSettings::load(dir.path()).unwrap() == settings);
        assert_eq!(fs::read_dir(dir.path().join("plugins")).unwrap().count(), 1);
        assert!(settings
            .update_network(NetworkSettings {
                proxy_url: "ftp://example.com".into(),
                request_timeout_secs: 3,
            })
            .is_err());
        assert!(settings
            .update_network(NetworkSettings {
                request_timeout_secs: 61,
                ..NetworkSettings::default()
            })
            .is_err());
    }

    #[test]
    fn preserves_updates_clears_and_redacts_secrets() {
        let manifest =
            PluginManifest::parse(super::super::manifest::tests::MANIFEST, None).unwrap();
        let mut settings = PluginSettings::default();
        let values = |value| BTreeMap::from([("token".into(), value)]);
        assert_eq!(
            settings.redacted_plugin(&manifest).values["token"],
            json!({"has_value": false})
        );
        settings
            .update_plugin(&manifest, None, values(json!("private")))
            .unwrap();
        settings
            .update_plugin(&manifest, Some(false), BTreeMap::new())
            .unwrap();
        settings
            .update_plugin(&manifest, None, values(Value::Null))
            .unwrap();
        assert_eq!(
            settings.effective_plugin(&manifest).values["token"],
            "private"
        );
        let view = settings.redacted_plugin(&manifest);
        assert!(!view.enabled);
        assert_eq!(view.values["token"], json!({"has_value": true}));
        assert!(!serde_json::to_string(&view).unwrap().contains("private"));
        for clear in [json!(""), json!({"clear": true})] {
            settings
                .update_plugin(&manifest, None, values(json!("private")))
                .unwrap();
            settings
                .update_plugin(&manifest, None, values(clear))
                .unwrap();
            assert_eq!(settings.effective_plugin(&manifest).values["token"], "");
            assert_eq!(
                settings.redacted_plugin(&manifest).values["token"],
                json!({"has_value": false})
            );
        }
    }
}
