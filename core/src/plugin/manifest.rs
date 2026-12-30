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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub needs_rom_hash: bool,
    pub external_id_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub id_patterns: Vec<IdPattern>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reuse_search_http: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub batch_fetch: bool,
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub settings: Vec<PluginSettingSchema>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IdPattern {
    prefix: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    separators: Vec<char>,
    #[serde(default)]
    include_prefix: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    digit_lengths: Vec<usize>,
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
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_label: Option<String>,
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
    pub(super) fn supports_platform(&self, platform: Option<&str>) -> bool {
        self.supported_platforms.is_empty()
            || platform.is_some_and(|platform| {
                self.supported_platforms
                    .iter()
                    .any(|supported| supported.eq_ignore_ascii_case(platform))
            })
    }

    pub fn parse(input: &str, expected_id: Option<&str>) -> Result<Self, String> {
        let mut manifest: Self = toml::from_str(input).map_err(|error: toml::de::Error| {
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
        for platform in &mut manifest.supported_platforms {
            platform.make_ascii_lowercase();
            if !crate::catalog::valid_platform_id(platform) {
                return Err(format!("invalid supported_platforms ID {platform:?}"));
            }
        }
        let mut platforms = HashSet::new();
        manifest
            .supported_platforms
            .retain(|platform| platforms.insert(platform.clone()));
        if manifest.allowed_hosts.is_empty()
            || !manifest
                .allowed_hosts
                .iter()
                .all(|host| valid_host_pattern(host))
        {
            return Err("allowed_hosts must contain valid domain patterns".into());
        }
        if manifest.id_patterns.iter().any(|pattern| {
            pattern.prefix.is_empty()
                || !pattern.prefix.bytes().all(|b| b.is_ascii_alphanumeric())
                || pattern
                    .separators
                    .iter()
                    .any(|ch| !ch.is_ascii_punctuation())
                || pattern.digit_lengths.contains(&0)
                || (pattern.include_prefix && !pattern.separators.is_empty())
        }) {
            return Err("id_patterns require an ASCII alphanumeric prefix and optional punctuation separators; digit_lengths must be positive and include_prefix requires no separators".into());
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
            if setting.help_url.as_ref().is_some_and(|url| {
                !url::Url::parse(url).is_ok_and(|url| {
                    url.scheme() == "https" && url.host_str().is_some_and(|host| !host.is_empty())
                })
            }) {
                return Err(format!("invalid help_url for setting {:?}", setting.key));
            }
        }
        Ok(manifest)
    }

    pub(super) fn accepts_batch_id(&self, id: &str) -> bool {
        if self.id_patterns.is_empty() {
            return !id.trim().is_empty();
        }
        self.id_patterns.iter().any(|pattern| {
            // Stored IDs may contain the declared prefix or just the digits.
            let digits = if pattern.include_prefix {
                id.strip_prefix(&pattern.prefix).unwrap_or(id)
            } else {
                id
            };
            pattern.valid_digit_length(digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
        })
    }

    pub(super) fn embedded_ids<'a>(
        &'a self,
        text: &'a str,
    ) -> impl Iterator<Item = (String, String)> + 'a {
        text.char_indices()
            .filter(|(start, _)| !text[..*start].chars().next_back().is_some_and(word_char))
            .flat_map(move |(start, _)| {
                self.id_patterns
                    .iter()
                    .filter_map(move |pattern| pattern.match_start(&text[start..]))
            })
    }
}

fn word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl IdPattern {
    fn valid_digit_length(&self, len: usize) -> bool {
        len > 0 && (self.digit_lengths.is_empty() || self.digit_lengths.contains(&len))
    }

    fn match_start(&self, text: &str) -> Option<(String, String)> {
        let prefix = text.get(..self.prefix.len())?;
        if !prefix.eq_ignore_ascii_case(&self.prefix) {
            return None;
        }
        let rest = &text[prefix.len()..];
        let digits = if self.separators.is_empty() {
            rest
        } else {
            rest.trim_start()
                .strip_prefix(self.separators.as_slice())?
                .trim_start()
        };
        let len = digits.bytes().take_while(u8::is_ascii_digit).count();
        if !self.valid_digit_length(len) || digits[len..].chars().next().is_some_and(word_char) {
            return None;
        }
        let id = &digits[..len];
        if self.include_prefix {
            let id = format!("{}{id}", prefix.to_ascii_uppercase());
            Some((id.clone(), id))
        } else {
            let query = &text[..text.len() - digits.len() + len];
            Some((query.to_owned(), id.to_owned()))
        }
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
    fn batch_capabilities_are_optional_in_v1_manifests() {
        let legacy = PluginManifest::parse(MANIFEST, None).unwrap();
        assert!(!legacy.reuse_search_http);
        assert!(!legacy.batch_fetch);
        assert!(legacy.accepts_batch_id("opaque-id"));
        assert!(!legacy.accepts_batch_id(" "));
        let legacy = serde_json::to_value(legacy).unwrap();
        assert!(legacy.get("reuse_search_http").is_none());
        assert!(legacy.get("batch_fetch").is_none());

        let declared = PluginManifest::parse(
            &format!(
                "reuse_search_http = true\nbatch_fetch = true\n\
                 id_patterns = [{{ prefix = \"x\", include_prefix = true, digit_lengths = [2] }}]\n{MANIFEST}"
            ),
            None,
        )
        .unwrap();
        for id in ["x42", "42"] {
            assert!(declared.accepts_batch_id(id), "{id}");
        }
        for id in ["", "x", "x1", "42!", "y42", "X42"] {
            assert!(!declared.accepts_batch_id(id), "{id}");
        }
        let declared = serde_json::to_value(declared).unwrap();
        assert_eq!(declared["reuse_search_http"], true);
        assert_eq!(declared["batch_fetch"], true);
    }

    #[test]
    fn supports_platform_respects_manifest_scope() {
        let mut manifest = PluginManifest::parse(MANIFEST, None).unwrap();
        assert!(manifest.supports_platform(None));
        assert!(manifest.supports_platform(Some("switch")));
        manifest.supported_platforms = vec!["switch".into()];
        assert!(manifest.supports_platform(Some("SWITCH")));
        assert!(!manifest.supports_platform(Some("swit")));
        assert!(!manifest.supports_platform(Some("3ds")));
        assert!(!manifest.supports_platform(None));
    }

    #[test]
    fn validates_supported_platforms_for_v1_manifests() {
        let legacy = PluginManifest::parse(MANIFEST, None).unwrap();
        assert!(legacy.supported_platforms.is_empty());
        assert!(serde_json::to_value(legacy)
            .unwrap()
            .get("supported_platforms")
            .is_none());
        let parse = |platforms| {
            PluginManifest::parse(
                &format!("supported_platforms = {platforms}\n{MANIFEST}"),
                None,
            )
        };
        let manifest = parse(r#"["PC", "Switch", "pc"]"#).unwrap();
        assert_eq!(manifest.api_version, 1);
        assert_eq!(manifest.supported_platforms, ["pc", "switch"]);
        for platforms in [r#"["pc", "unknown-platform"]"#, r#"[" pc"]"#, r#"[""]"#] {
            assert!(parse(platforms)
                .err()
                .unwrap()
                .contains("supported_platforms"));
        }
    }

    #[test]
    fn validates_setting_help_url() {
        let legacy = PluginManifest::parse(MANIFEST, None).unwrap();
        assert!(!legacy.settings[0].required);
        assert!(legacy.settings[0].help_url.is_none());
        assert!(legacy.settings[0].help_label.is_none());

        let parse = |url| {
            PluginManifest::parse(
                &format!(
                    "{MANIFEST}\nrequired = true\nhelp_url = \"{url}\"\nhelp_label = \"Get token\""
                ),
                None,
            )
        };
        let url = "https://example.com/token";
        let manifest = parse(url).unwrap();
        let setting = &manifest.settings[0];
        assert!(setting.required);
        assert_eq!(setting.help_url.as_deref(), Some(url));
        assert_eq!(setting.help_label.as_deref(), Some("Get token"));
        for url in [
            "http://example.com",
            "javascript:alert(1)",
            "",
            "https://",
            "https://[broken",
        ] {
            assert!(parse(url).err().unwrap().contains("help_url"), "{url:?}");
        }
    }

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
