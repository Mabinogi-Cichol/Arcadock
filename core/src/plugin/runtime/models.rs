use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::catalog::{deserialize_lua_vec, GameMetadataFields};

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct PluginContext {
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_language: Option<String>,
    pub languages: Vec<String>,
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub external_ids: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<crate::catalog::SourceKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rom_file: Option<RomFileHint>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RomFileHint {
    pub file_name: String,
    pub file_size: u64,
    pub crc32: String,
}

impl PluginContext {
    pub(in crate::plugin) fn with_source(
        mut self,
        platform: Option<String>,
        source_kind: crate::catalog::SourceKind,
    ) -> Self {
        self.platform = platform;
        self.source_kind = Some(source_kind);
        self
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SearchCandidate {
    pub id: String,
    pub title: String,
    #[serde(
        default,
        deserialize_with = "deserialize_lua_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub platforms: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_lua_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub aliases: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_lua_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub developers: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_lua_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub publishers: Vec<String>,
    pub subtitle: Option<String>,
    pub thumb_url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub thumb_headers: BTreeMap<String, String>,
    pub year: Option<String>,
    pub confidence: Option<f64>,
}

#[derive(Deserialize, Serialize)]
pub struct FetchRequest {
    pub id: String,
    pub want_artwork: bool,
    pub slots: Vec<String>,
}

impl FetchRequest {
    pub(crate) fn scrape(id: String, want_artwork: bool) -> Self {
        Self {
            id,
            want_artwork,
            slots: crate::catalog::AssetSlot::ALL
                .iter()
                .map(|slot| slot.as_str().into())
                .chain(std::iter::once("screenshots".into()))
                .collect(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ScrapePayload {
    pub external_id: String,
    #[serde(default)]
    pub metadata: ScrapeMetadata,
    #[serde(default)]
    pub assets: BTreeMap<String, AssetUrls>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum AssetUrls {
    Single(AssetSource),
    Multiple(#[serde(deserialize_with = "deserialize_lua_vec")] Vec<AssetSource>),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum AssetSource {
    Url(String),
    WithHeaders {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

impl AssetSource {
    pub(in crate::plugin) fn into_request(self) -> (String, BTreeMap<String, String>) {
        match self {
            Self::Url(url) => (url, BTreeMap::new()),
            Self::WithHeaders { url, headers } => (url, headers),
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct ScrapeMetadata {
    pub title: Option<String>,
    pub sort_title: Option<String>,
    pub summary: Option<String>,
    #[serde(default, deserialize_with = "deserialize_lua_vec")]
    pub tags: Vec<String>,
    pub version: Option<String>,
    #[serde(flatten)]
    pub details: GameMetadataFields,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PluginTestResult {
    pub ok: bool,
    pub message: String,
}
