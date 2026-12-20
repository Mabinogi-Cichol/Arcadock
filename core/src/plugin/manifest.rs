use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::valid_config_id;

#[derive(Clone, Deserialize, Serialize)]
pub struct PluginManifest {
    pub api_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub capabilities: Vec<PluginCapability>,
    pub external_id_key: String,
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub settings: Vec<PluginSettingSchema>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapability {
    Metadata,
    Artwork,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PluginSettingSchema {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: PluginSettingType,
    pub default: Option<Value>,
    pub description: Option<String>,
    #[serde(default)]
    pub options: Vec<PluginSelectOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSettingType {
    String,
    Secret,
    Boolean,
    Select,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PluginSelectOption {
    pub value: String,
    pub label: String,
}

impl PluginManifest {
    pub fn parse(input: &str, expected_id: Option<&str>) -> Result<Self, String> {
        let manifest: Self = toml::from_str(input).map_err(|error: toml::de::Error| {
            format!(
                "invalid plugin.toml at byte {:?}",
                error.span().map(|span| span.start)
            )
        })?;
        if manifest.api_version != 1 {
            return Err("api_version must be 1".into());
        }
        if !valid_config_id(&manifest.id) || expected_id.is_some_and(|id| id != manifest.id) {
            return Err("invalid plugin ID or directory name mismatch".into());
        }
        for (field, value) in [
            ("name", &manifest.name),
            ("version", &manifest.version),
            ("external_id_key", &manifest.external_id_key),
        ] {
            if value.trim().is_empty() {
                return Err(format!("{field} must not be blank"));
            }
        }
        if manifest.capabilities.is_empty() {
            return Err("capabilities must not be empty".into());
        }
        if manifest.allowed_hosts.is_empty()
            || !manifest
                .allowed_hosts
                .iter()
                .all(|host| valid_host_pattern(host))
        {
            return Err("allowed_hosts must contain valid domain patterns".into());
        }
        let mut keys = HashSet::new();
        for setting in &manifest.settings {
            if setting.key.trim().is_empty() || !keys.insert(&setting.key) {
                return Err("settings keys must be nonblank and unique".into());
            }
            if setting.kind == PluginSettingType::Select && setting.options.is_empty() {
                return Err(format!("select setting {:?} requires options", setting.key));
            }
            if setting
                .default
                .as_ref()
                .is_some_and(|value| !setting.accepts(value))
            {
                return Err(format!("invalid default for setting {:?}", setting.key));
            }
        }
        Ok(manifest)
    }
}

impl PluginSettingSchema {
    pub(super) fn accepts(&self, value: &Value) -> bool {
        match self.kind {
            PluginSettingType::String | PluginSettingType::Secret => value.is_string(),
            PluginSettingType::Boolean => value.is_boolean(),
            PluginSettingType::Select => value
                .as_str()
                .is_some_and(|value| self.options.iter().any(|option| option.value == value)),
        }
    }
}

fn valid_host_pattern(pattern: &str) -> bool {
    let domain = pattern.strip_prefix("*.").unwrap_or(pattern);
    domain.len() <= 253
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && matches!(url::Host::parse(domain), Ok(url::Host::Domain(_)))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) const MANIFEST: &str = r#"
api_version = 1
id = "steam"
name = "Steam"
version = "1.0"
capabilities = ["metadata", "artwork"]
external_id_key = "steam"
allowed_hosts = ["store.example.com", "*.cdn.example.com"]

[[settings]]
key = "token"
label = "Token"
type = "secret"
default = ""
"#;

    #[test]
    fn validates_manifest() {
        let manifest = PluginManifest::parse(MANIFEST, Some("steam")).unwrap();
        assert_eq!(
            manifest.capabilities,
            [PluginCapability::Metadata, PluginCapability::Artwork]
        );
        assert_eq!(manifest.settings[0].kind, PluginSettingType::Secret);
        assert!(PluginManifest::parse(MANIFEST, Some("vndb")).is_err());
        for (source, invalid) in [
            ("api_version = 1", "api_version = 2"),
            ("id = \"steam\"", "id = \"-steam\""),
            ("name = \"Steam\"", "name = \" \""),
            ("version = \"1.0\"", "version = \"\""),
            ("external_id_key = \"steam\"", "external_id_key = \"\""),
            ("[\"metadata\", \"artwork\"]", "[]"),
            ("[\"metadata\", \"artwork\"]", "[\"other\"]"),
            ("[\"store.example.com\", \"*.cdn.example.com\"]", "[]"),
            ("*.cdn.example.com", "foo.*.com"),
            ("store.example.com", "https://example.com"),
            ("store.example.com", "127.0.0.1"),
            ("store.example.com", "a..com"),
            ("type = \"secret\"", "type = \"select\""),
        ] {
            assert!(
                PluginManifest::parse(&MANIFEST.replace(source, invalid), None).is_err(),
                "{invalid}"
            );
        }
        let duplicate = format!(
            "{MANIFEST}\n{}",
            MANIFEST
                .split_once("[[settings]]")
                .map(|(_, schema)| format!("[[settings]]{schema}"))
                .unwrap()
        );
        assert!(PluginManifest::parse(&duplicate, None).is_err());
    }
}
