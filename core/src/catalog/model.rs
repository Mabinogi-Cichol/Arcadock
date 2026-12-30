use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::de::{self, value::SeqAccessDeserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::config::{LibraryConfig, LibraryContentType};
use crate::db::{StoredGame, StoredGameComponent, StoredGameMetadata};

use super::meta_io::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibrarySnapshot {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub content_type: LibraryContentType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub game_count: usize,
    pub path_count: usize,
    pub error_count: usize,
    pub total_size_bytes: u64,
    #[serde(skip)]
    pub cover_path: Option<PathBuf>,
    #[serde(skip)]
    pub cover_digest: [u8; 32],
    pub preview_covers: Vec<(String, AssetSlot)>,
}

impl LibrarySnapshot {
    pub fn new(library: &LibraryConfig, data_dir: &Path) -> Self {
        let (cover_path, cover_digest) = read_library_cover(data_dir, &library.id);
        Self {
            id: library.id.clone(),
            slug: library.slug().to_owned(),
            name: library.name.clone(),
            content_type: library.content_type,
            platform: library.platform.clone(),
            game_count: 0,
            path_count: library.paths.len(),
            error_count: 0,
            total_size_bytes: 0,
            cover_path,
            cover_digest,
            preview_covers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Directory,
    Archive,
    Rom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum AssetSlot {
    CoverP,
    CoverWide,
    Hero,
    Logo,
    Icon,
}

impl AssetSlot {
    pub const EXTENSIONS: [&str; 7] = ["png", "webp", "jpg", "jpeg", "ico", "gif", "avif"];
    pub const ALL: [Self; 5] = [
        Self::CoverP,
        Self::CoverWide,
        Self::Hero,
        Self::Logo,
        Self::Icon,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CoverP => "cover_p",
            Self::CoverWide => "cover_wide",
            Self::Hero => "hero",
            Self::Logo => "logo",
            Self::Icon => "icon",
        }
    }

    pub fn parse(slot: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.as_str() == slot)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRecord {
    pub id: String,
    pub library_id: String,
    pub folder_name: String,
    pub category_path: Vec<String>,
    pub components: Vec<GameComponent>,
    pub root_path: PathBuf,
    pub root_mtime: Option<SystemTime>,
    pub source_kind: SourceKind,
    pub inferred_platform: Option<String>,
    pub platform_override: Option<String>,
    pub platform: Option<String>,
    pub has_metadata: bool,
    pub title: String,
    pub sort_title: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub size_bytes: u64,
    pub file_count: u64,
    pub launch: LaunchConfig,
    pub steam: SteamConfig,
    pub tags: Vec<String>,
    pub details: GameMetadataFields,
    pub external_ids: BTreeMap<String, String>,
    pub assets: BTreeMap<AssetSlot, PathBuf>,
    pub screenshots: Vec<ScreenshotAsset>,
    pub(super) asset_digest: [u8; 32],
}

pub(crate) const MAX_SCREENSHOTS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotAsset {
    pub id: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameComponent {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip)]
    pub root_path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanPreviewItem {
    pub source_kind: SourceKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip)]
    pub root_path: PathBuf,
    pub relative_path: String,
    pub folder_name: String,
    pub category_path: Vec<String>,
    pub matched_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanPreviewResult {
    pub total_games: usize,
    pub ignored_count: usize,
    pub truncated: bool,
    pub duration_ms: u64,
    pub items: Vec<ScanPreviewItem>,
    pub errors: Vec<ScanError>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchConfig {
    pub exe: Option<String>,
    pub args: String,
    pub working_dir: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SteamConfig {
    pub proton: ProtonConfig,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct SteamMetadata {
    #[serde(flatten)]
    pub(crate) config: SteamConfig,
    pub(crate) tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct GameMetadataFields {
    #[serde(
        deserialize_with = "deserialize_lua_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub developers: Vec<String>,
    #[serde(
        deserialize_with = "deserialize_lua_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub publishers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
}

pub(crate) fn deserialize_lua_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct LuaVecVisitor<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for LuaVecVisitor<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a sequence, null, or an empty map")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(seq))
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            if map.next_key::<IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_type(de::Unexpected::Map, &self));
            }
            Ok(Vec::new())
        }
    }

    deserializer.deserialize_any(LuaVecVisitor(PhantomData))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtonConfig {
    pub tool: Option<String>,
    pub env: BTreeMap<String, String>,
    pub launch_options: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ScanError {
    pub library_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub path: String,
    pub reason: String,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct RawMetaFile {
    pub(crate) schema_version: u32,
    pub(crate) title: Option<String>,
    pub(crate) sort_title: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) platform: Option<String>,
    #[serde(default)]
    pub launch: LaunchConfig,
    #[serde(default)]
    pub(crate) steam: SteamMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tags: Option<Vec<String>>,
    #[serde(flatten)]
    pub(crate) details: GameMetadataFields,
    #[serde(default)]
    pub(crate) external_ids: BTreeMap<String, String>,
}

impl RawMetaFile {
    pub(crate) fn promote_tags(&mut self) -> &mut Vec<String> {
        self.tags
            .get_or_insert_with(|| std::mem::take(&mut self.steam.tags))
    }
}

impl GameRecord {
    pub fn stored_metadata(&self) -> StoredGameMetadata {
        StoredGameMetadata {
            has_metadata: self.has_metadata,
            platform_override: self.platform_override.clone(),
            title: self.title.clone(),
            sort_title: self.sort_title.clone(),
            version: self.version.clone(),
            summary: self.summary.clone(),
            launch: self.launch.clone(),
            steam: self.steam.clone(),
            tags: self.tags.clone(),
            details: self.details.clone(),
            external_ids: self.external_ids.clone(),
        }
    }

    pub fn to_stored(&self, updated_at: &str) -> StoredGame {
        StoredGame {
            id: self.id.clone(),
            library_id: self.library_id.clone(),
            folder_name: self.folder_name.clone(),
            category_path: self.category_path.clone(),
            components: self
                .components
                .iter()
                .map(|component| StoredGameComponent {
                    name: component.name.clone(),
                    kind: component.kind.clone(),
                    root_path: component.root_path.clone(),
                    size_bytes: component.size_bytes,
                    file_count: component.file_count,
                })
                .collect(),
            root_path: self.root_path.clone(),
            source_kind: self.source_kind,
            inferred_platform: self.inferred_platform.clone(),
            platform: self.platform.clone(),
            size_bytes: self.size_bytes,
            file_count: self.file_count,
            metadata: self.stored_metadata(),
            updated_at: updated_at.to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanPhase {
    #[default]
    Discovering,
    Scanning,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ScanProgress {
    pub phase: ScanPhase,
    pub scanned_dirs: usize,
    pub discovered_games: usize,
    pub cancelling: bool,
    pub processed: usize,
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_item: Option<String>,
}
