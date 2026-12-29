use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::catalog::{GameMetadataFields, LaunchConfig, SourceKind, SteamConfig};
use crate::config::LibraryConfig;
use crate::plugin::settings::{NetworkSettings, PluginSettingsEntry};

#[derive(Debug, PartialEq, Eq)]
pub struct StoredLibrary {
    pub config: LibraryConfig,
    pub scan: LibraryScanStats,
    pub updated_at: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct LibraryScanStats {
    pub game_count: u64,
    pub error_count: u64,
    pub total_size_bytes: u64,
    pub last_scanned_at: Option<String>,
    pub last_duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGameComponent {
    pub name: String,
    pub kind: Option<String>,
    pub root_path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredGame {
    pub id: String,
    pub library_id: String,
    pub folder_name: String,
    pub category_path: Vec<String>,
    pub components: Vec<StoredGameComponent>,
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub inferred_platform: Option<String>,
    pub platform: Option<String>,
    pub size_bytes: u64,
    pub file_count: u64,
    pub metadata: StoredGameMetadata,
    pub updated_at: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct StoredGameMetadata {
    pub has_metadata: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_override: Option<String>,
    pub title: String,
    pub sort_title: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub launch: LaunchConfig,
    pub steam: SteamConfig,
    pub tags: Vec<String>,
    pub details: GameMetadataFields,
    pub external_ids: BTreeMap<String, String>,
}

pub struct StoredNetworkSettings {
    pub settings: NetworkSettings,
    #[cfg(test)]
    pub updated_at: String,
}

pub struct StoredPluginSettings {
    pub plugin_id: String,
    pub settings: PluginSettingsEntry,
    #[cfg(test)]
    pub updated_at: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredJob {
    pub id: String,
    pub job_type: String,
    pub library_id: String,
    pub status: String,
    pub total: u64,
    pub processed: u64,
    pub created_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredJobItem {
    pub item_id: String,
    pub status: String,
    pub warnings: Vec<String>,
}
