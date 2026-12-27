use std::collections::BTreeMap;
use std::io;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::catalog::format_utc;
use crate::db::{Db, DbError};

use super::manifest::{PluginManifest, PluginSettingType};

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSettings {
    pub proxy_url: String,
    pub request_timeout_secs: u64,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateNetworkSettingsRequest {
    pub proxy_url: Option<String>,
    pub request_timeout_secs: Option<u64>,
}

impl From<NetworkSettings> for UpdateNetworkSettingsRequest {
    fn from(network: NetworkSettings) -> Self {
        Self {
            proxy_url: Some(network.proxy_url),
            request_timeout_secs: Some(network.request_timeout_secs),
        }
    }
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

#[derive(Clone, Default, PartialEq, Eq)]
pub struct PluginSettings {
    network: NetworkSettings,
    plugins: BTreeMap<String, PluginSettingsEntry>,
}

impl PluginSettings {
    pub fn load(db: &Db) -> io::Result<Self> {
        let network = db
            .get_plugin_network_settings()
            .map_err(io::Error::other)?
            .map(|row| row.settings)
            .unwrap_or_default();
        network
            .validate()
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
        let plugins = db
            .list_plugin_settings()
            .map_err(io::Error::other)?
            .into_iter()
            .map(|row| (row.plugin_id, row.settings))
            .collect();
        Ok(Self { network, plugins })
    }

    pub(super) fn save_network(&self, db: &Db) -> Result<(), DbError> {
        db.upsert_plugin_network_settings(&self.network, &format_utc(SystemTime::now()))
    }

    pub(super) fn save_plugin(&self, db: &Db, id: &str) -> Result<(), DbError> {
        db.upsert_plugin_settings(id, &self.plugins[id], &format_utc(SystemTime::now()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_preserves_network_and_plugin_settings_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("arcadock.db");
        let db = Db::open(&path).unwrap();
        let mut settings = PluginSettings::load(&db).unwrap();
        let manifest =
            PluginManifest::parse(super::super::manifest::tests::MANIFEST, None).unwrap();
        assert!(settings == PluginSettings::default());
        assert_eq!(settings.network().request_timeout_secs, 15);
        settings
            .update_network(NetworkSettings {
                proxy_url: "socks5h://user:password@example.com:1080".into(),
                request_timeout_secs: 3,
            })
            .unwrap();
        settings.save_network(&db).unwrap();
        settings
            .update_plugin(
                &manifest,
                Some(false),
                BTreeMap::from([("token".into(), json!("private"))]),
            )
            .unwrap();
        settings.save_plugin(&db, &manifest.id).unwrap();
        drop(db);
        assert!(PluginSettings::load(&Db::open(&path).unwrap()).unwrap() == settings);
        assert!(!dir.path().join("plugins/settings.json").exists());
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
