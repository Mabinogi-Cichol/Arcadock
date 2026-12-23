use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;
use serde_json::{json, Value};
use tempfile::NamedTempFile;

use crate::catalog::{self, AssetSlot, Catalog, GameRecord, RawMetaFile};
use crate::config::ScrapeMode;

use super::http::PluginHttpClient;
use super::runtime::{AssetUrls, ScrapeMetadata, ScrapePayload};
use super::ScraperManager;

#[derive(Debug)]
pub struct ApplyResult {
    pub game: GameRecord,
    pub updated_fields: Vec<String>,
    pub updated_assets: Vec<AssetSlot>,
    pub warnings: Vec<String>,
}

fn merge_meta(
    mut local: RawMetaFile,
    external_id_key: &str,
    external_id: String,
    incoming: ScrapeMetadata,
    mode: ScrapeMode,
    updated: &mut Vec<String>,
) -> RawMetaFile {
    let replace = mode == ScrapeMode::ReplaceAll;
    for (name, target, source) in [
        ("title", &mut local.title, incoming.title),
        ("sort_title", &mut local.sort_title, incoming.sort_title),
        ("summary", &mut local.summary, incoming.summary),
        ("version", &mut local.version, incoming.version),
        (
            "release_date",
            &mut local.details.release_date,
            incoming.details.release_date,
        ),
        (
            "original_title",
            &mut local.details.original_title,
            incoming.details.original_title,
        ),
    ] {
        if let Some(source) = source.filter(|value| !value.trim().is_empty()) {
            if (replace
                || target
                    .as_deref()
                    .is_none_or(|value| value.trim().is_empty()))
                && target.as_ref() != Some(&source)
            {
                *target = Some(source);
                updated.push(name.into());
            }
        }
    }
    local.promote_tags();
    let tags = local.tags.as_mut().unwrap();
    for (name, target, source) in [
        ("steam.tags", tags, incoming.tags),
        (
            "developers",
            &mut local.details.developers,
            incoming.details.developers,
        ),
        (
            "publishers",
            &mut local.details.publishers,
            incoming.details.publishers,
        ),
    ] {
        let source: Vec<_> = source
            .into_iter()
            .filter(|value| !value.trim().is_empty())
            .collect();
        if !source.is_empty()
            && (replace || target.iter().all(|value| value.trim().is_empty()))
            && *target != source
        {
            *target = source;
            updated.push(name.into());
        }
    }
    let id_count = local.external_ids.len();
    if replace {
        local.external_ids.retain(|key, _| key == external_id_key);
    }
    let removed_ids = local.external_ids.len() != id_count;
    if removed_ids {
        updated.push("external_ids".into());
    }
    let id = local.external_ids.get(external_id_key);
    if (replace || id.is_none()) && id != Some(&external_id) {
        local
            .external_ids
            .insert(external_id_key.into(), external_id);
        if !removed_ids {
            updated.push(format!("external_ids.{external_id_key}"));
        }
    }
    local
}

pub(super) fn ordinary_child_dir(parent: &Path, child: &Path) -> io::Result<()> {
    if fs::symlink_metadata(child)?.file_type().is_symlink()
        || !child.is_dir()
        || child.canonicalize()? != parent.join(child.file_name().expect("child directory name"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a local directory",
        ));
    }
    Ok(())
}

fn ensure_dir(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let child = parent.join(name);
    match fs::create_dir(&child) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    ordinary_child_dir(parent, &child)?;
    Ok(child)
}

fn asset_path(dir: &Path, slot: AssetSlot, ext: &str) -> PathBuf {
    dir.join(format!("{}.{ext}", slot.as_str()))
}

fn has_asset(dir: &Path, slot: AssetSlot) -> bool {
    AssetSlot::EXTENSIONS.iter().any(|ext| {
        fs::symlink_metadata(asset_path(dir, slot, ext)).is_ok_and(|meta| meta.is_file())
    })
}

fn check_source_overlap(target: &Path, catalog: &Catalog) -> io::Result<()> {
    let target = std::path::absolute(target)?;
    let resolved = target
        .ancestors()
        .find_map(|ancestor| {
            ancestor
                .canonicalize()
                .ok()
                .map(|path| path.join(target.strip_prefix(ancestor).unwrap()))
        })
        .unwrap_or(target);
    let target = PathBuf::from(catalog::normalize_path(&resolved));
    for source in &catalog.source_paths {
        let source = PathBuf::from(catalog::normalize_path(&std::path::absolute(source)?));
        if target.starts_with(&source) || source.starts_with(&target) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "metadata directory overlaps a game source",
            ));
        }
    }
    Ok(())
}

pub(super) async fn merge_and_write_meta(
    scraper: &ScraperManager,
    item_id: &str,
    external_id_key: &str,
    payload: ScrapePayload,
    mode: ScrapeMode,
    http: &PluginHttpClient,
) -> io::Result<ApplyResult> {
    if payload.external_id.trim().is_empty()
        || item_id.len() != 16
        || !item_id.bytes().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid item or external ID",
        ));
    }
    let data_dir = &scraper.data_dir;
    let target = data_dir.join("meta").join(item_id);
    let library_id = {
        let index = scraper.catalog.read().expect("catalog lock poisoned");
        check_source_overlap(&target, &index)?;
        index
            .get_game(item_id)
            .ok_or_else(game_left_catalog)?
            .library_id
            .clone()
    };
    fs::create_dir_all(data_dir)?;
    let data_root = data_dir.canonicalize()?;
    let meta_dir = ensure_dir(&ensure_dir(&data_root, "meta")?, item_id)?;
    let meta_path = meta_dir.join("meta.json");
    let mut warnings = Vec::new();
    let mut pending_assets = Vec::new();
    let ScrapePayload {
        assets,
        external_id,
        metadata,
    } = payload;
    if !assets.is_empty() {
        let dir = ensure_dir(&meta_dir, "assets")?;
        for (name, urls) in assets {
            let Some(slot) = AssetSlot::parse(&name) else {
                warnings.push(format!("unknown asset slot {name:?}"));
                continue;
            };
            if mode == ScrapeMode::FillMissing && has_asset(&dir, slot) {
                continue;
            }
            let urls = match urls {
                AssetUrls::Single(url) => vec![url],
                AssetUrls::Multiple(urls) => urls,
            };
            let mut failure = None;
            for url in urls {
                match http.download_image(&url).await {
                    Ok((bytes, ext)) => {
                        ordinary_child_dir(&meta_dir, &dir)?;
                        let mut temp = NamedTempFile::new_in(&dir)?;
                        temp.write_all(&bytes)?;
                        temp.flush()?;
                        pending_assets.push((slot, ext, temp));
                        failure = None;
                        break;
                    }
                    Err(reason) => failure = Some(reason),
                }
            }
            if let Some(reason) = failure {
                warnings.push(format!("{}: {reason}", slot.as_str()));
            }
        }
    }
    let lock = scraper.library_write_locks.for_library(&library_id);
    let catalog = scraper.catalog.clone();
    let db = scraper.db.clone();
    let data_dir = data_dir.clone();
    let item_id = item_id.to_owned();
    let external_id_key = external_id_key.to_owned();
    tokio::task::spawn_blocking(move || {
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut game, mut errors) = {
            let index = catalog.read().expect("catalog lock poisoned");
            let game = index
                .get_game(&item_id)
                .cloned()
                .ok_or_else(game_left_catalog)?;
            check_source_overlap(&target, &index)?;
            let path = target.join("meta.json");
            let errors: Vec<_> = index
                .scan_errors
                .iter()
                .filter(|error| {
                    error.item_id.as_deref() == Some(&item_id) && Path::new(&error.path) != path
                })
                .cloned()
                .collect();
            (game, errors)
        };
        let mut updated_fields = Vec::new();
        let meta_root = data_root.join("meta");
        ordinary_child_dir(&data_root, &meta_root)?;
        ordinary_child_dir(&meta_root, &meta_dir)?;
        let dir = meta_dir.join("assets");
        if !pending_assets.is_empty() {
            ordinary_child_dir(&meta_dir, &dir)?;
        }
        if fs::symlink_metadata(&meta_path).is_ok_and(|metadata| !metadata.is_file()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "meta.json must be a regular file",
            ));
        }
        let existing = match fs::read(&meta_path) {
            Ok(bytes) => Some(serde_json::from_slice::<Value>(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let create_meta = existing.is_none();
        let mut document = existing.unwrap_or_else(|| json!({"schema_version": 1}));
        let local = RawMetaFile::deserialize(&document)?;
        if local.schema_version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported metadata schema_version",
            ));
        }
        let local = merge_meta(
            local,
            &external_id_key,
            external_id,
            metadata,
            mode,
            &mut updated_fields,
        );
        let migrate_tags = document["tags"].is_null() != document["steam"]["tags"].is_null();
        let write_tags = migrate_tags || updated_fields.iter().any(|field| field == "steam.tags");
        if create_meta || !updated_fields.is_empty() || migrate_tags {
            // Patch only scraper-owned fields, retaining the original local configuration verbatim as JSON values.
            let mut merged = serde_json::to_value(local)?;
            if write_tags {
                document["tags"] = merged["tags"].take();
                document["steam"]["tags"] = document["tags"].clone();
            }
            for field in updated_fields.iter().filter(|field| *field != "steam.tags") {
                if let Some((section, key)) = field.split_once('.') {
                    document[section][key] = merged[section][key].take();
                } else {
                    document[field.as_str()] = merged[field.as_str()].take();
                }
            }
            let mut temp = NamedTempFile::new_in(&meta_dir)?;
            serde_json::to_writer_pretty(&mut temp, &document)?;
            temp.flush()?;
            temp.persist(&meta_path).map_err(|error| error.error)?;
        }
        let mut updated_assets = Vec::new();
        for (slot, ext, temp) in pending_assets {
            if mode == ScrapeMode::FillMissing && has_asset(&dir, slot) {
                continue;
            }
            temp.persist(asset_path(&dir, slot, ext))
                .map_err(|error| error.error)?;
            updated_assets.push(slot);
            if mode == ScrapeMode::ReplaceAll {
                for old in AssetSlot::EXTENSIONS.into_iter().filter(|old| *old != ext) {
                    let path = asset_path(&dir, slot, old);
                    if let Err(error) = fs::remove_file(&path) {
                        if error.kind() != io::ErrorKind::NotFound {
                            warnings
                                .push(format!("cannot remove {}.{old}: {error}", slot.as_str()));
                        }
                    }
                }
            }
        }
        catalog::read_game_meta(&mut game, &data_dir, &mut errors);
        db.update_game_metadata(
            &library_id,
            &item_id,
            &game.stored_metadata(),
            &errors,
            &catalog::format_utc(SystemTime::now()),
        )
        .map_err(io::Error::other)?;
        let game = catalog
            .write()
            .expect("catalog lock poisoned")
            .reload_game_meta(game, errors)
            .clone();
        Ok(ApplyResult {
            game,
            updated_fields,
            updated_assets,
            warnings,
        })
    })
    .await
    .map_err(io::Error::other)?
}

fn game_left_catalog() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "game left the catalog")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LibraryConfig, ScanConfig, ScanMode};
    use crate::db::Db;
    use serde_json::json;
    use std::sync::{Arc, RwLock};

    fn image_mock(
        method: &str,
        url: &str,
        _: super::super::http::HttpOptions,
    ) -> Result<super::super::http::HttpResponse, &'static str> {
        assert_eq!(method, "GET");
        let body = match url {
            "https://example.org/corrupt" => b"<html>".to_vec(),
            "https://example.org/jpg" => b"\xff\xd8\xff\xe0JPEG".to_vec(),
            _ => return Err("download failed"),
        };
        Ok(super::super::http::HttpResponse {
            status: 200,
            headers: Default::default(),
            body,
        })
    }

    fn payload(version: &str) -> ScrapePayload {
        serde_json::from_value(json!({
            "external_id":"20",
            "metadata":{"title":"Source title","sort_title":"Source sort","summary":"New summary","tags":["New tag"],"version":version,
                "developers":["Studio"],"publishers":["Publisher"],"release_date":"2020-01-02","original_title":"原題"},
            "assets":{
                "cover_p":["https://example.org/corrupt","https://example.org/jpg"],
                "hero":"https://example.org/fail"
            }
        })).unwrap()
    }

    #[tokio::test]
    async fn atomically_merges_replaces_assets_and_refreshes_catalog() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        let root = repo.join("Game Portable");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("game.exe"), b"game").unwrap();
        let data = fixture.path().join("data");
        let id = catalog::compute_item_id("pc", &root);
        let dir = data.join("meta").join(&id);
        let assets = dir.join("assets");
        let meta = dir.join("meta.json");
        let library = LibraryConfig {
            slug: None,
            id: "pc".into(),
            name: "PC".into(),
            paths: vec![repo],
            scan: ScanConfig {
                mode: ScanMode::Flat,
                ..Default::default()
            },
            scraper: Default::default(),
        };
        let path = data.join("arcadock.db");
        let db = Db::open(&path).unwrap();
        let index = Arc::new(RwLock::new(catalog::scan(
            std::slice::from_ref(&library),
            &data,
        )));
        let scraper = ScraperManager::new(
            data.clone(),
            index.clone(),
            db,
            Default::default(),
            Default::default(),
        );
        scraper.seed_test_library(&library);
        assert!(
            !scraper.db.list_games(Some("pc")).unwrap()[0]
                .metadata
                .has_metadata
        );
        fs::create_dir_all(&assets).unwrap();
        fs::write(&meta, json!({
            "schema_version":1,"title":"Local title","summary":" ","version":"1.2",
            "launch":{"exe":"game.exe","args":"--local","working_dir":"bin","custom":true},
            "steam":{"tags":["Local tag"],"proton":{"tool":"GE","env":{"VAR":"1"},"launch_options":"%command%","custom":"retain"}},
            "external_ids":{"steam":"10","vndb":"v17"}
        }).to_string()).unwrap();
        fs::write(assets.join("cover_p.png"), b"old cover").unwrap();
        fs::write(assets.join("hero.png"), b"old hero").unwrap();
        let etag = index.read().unwrap().etag.clone();
        let mut http =
            PluginHttpClient::new(vec!["example.org".into()], &Default::default()).unwrap();
        http.mock = Some(image_mock);

        let fill = merge_and_write_meta(
            &scraper,
            &id,
            "steam",
            payload("2.0"),
            ScrapeMode::FillMissing,
            &http,
        )
        .await
        .unwrap();
        assert_eq!(
            fill.updated_fields,
            [
                "sort_title",
                "summary",
                "release_date",
                "original_title",
                "developers",
                "publishers",
            ]
        );
        assert!(fill.updated_assets.is_empty());
        assert_eq!(fill.game.title, "Local title");
        assert_eq!(fill.game.version.as_deref(), Some("1.2"));
        assert_eq!(fill.game.tags, ["Local tag"]);
        assert_eq!(fill.game.external_ids["steam"], "10");
        assert_eq!(fill.game.external_ids["vndb"], "v17");
        let disk: serde_json::Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
        assert_eq!(disk["external_ids"], json!({"steam":"10","vndb":"v17"}));
        assert_eq!(disk["tags"], json!(["Local tag"]));
        assert_eq!(disk["steam"]["tags"], disk["tags"]);
        assert_eq!(disk["developers"], json!(["Studio"]));
        assert_eq!(disk["publishers"], json!(["Publisher"]));
        assert_eq!(disk["release_date"], "2020-01-02");
        assert_eq!(disk["original_title"], "原題");
        assert_eq!(fs::read(assets.join("cover_p.png")).unwrap(), b"old cover");

        let replace = merge_and_write_meta(
            &scraper,
            &id,
            "steam",
            payload(" "),
            ScrapeMode::ReplaceAll,
            &http,
        )
        .await
        .unwrap();
        assert_eq!(replace.updated_assets, [AssetSlot::CoverP]);
        assert_eq!(replace.warnings.len(), 1);
        assert_eq!(replace.game.title, "Source title");
        assert_eq!(replace.game.version.as_deref(), Some("1.2"));
        assert_eq!(replace.game.tags, ["New tag"]);
        assert_eq!(replace.game.launch, fill.game.launch);
        assert_eq!(replace.game.steam.proton, fill.game.steam.proton);
        assert_eq!(replace.game.external_ids["steam"], "20");
        assert!(!replace.game.external_ids.contains_key("vndb"));
        assert!(replace.updated_fields.contains(&"external_ids".into()));
        let disk: serde_json::Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
        assert_eq!(disk["external_ids"], json!({"steam":"20"}));
        assert_eq!(disk["tags"], json!(["New tag"]));
        assert_eq!(disk["steam"]["tags"], disk["tags"]);
        assert!(!assets.join("cover_p.png").exists());
        assert_eq!(
            fs::read(assets.join("cover_p.jpg")).unwrap(),
            b"\xff\xd8\xff\xe0JPEG"
        );
        assert_eq!(fs::read(assets.join("hero.png")).unwrap(), b"old hero");

        let mut version = payload("2.0");
        version.assets.clear();
        merge_and_write_meta(
            &scraper,
            &id,
            "steam",
            version,
            ScrapeMode::ReplaceAll,
            &http,
        )
        .await
        .unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&assets).unwrap().count(), 2);
        let disk: serde_json::Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
        assert_eq!(disk["version"], "2.0");
        assert_eq!(disk["launch"]["args"], "--local");
        assert_eq!(disk["launch"]["custom"], true);
        assert_eq!(disk["steam"]["proton"]["env"]["VAR"], "1");
        assert_eq!(disk["steam"]["proton"]["custom"], "retain");
        {
            let published = index.read().unwrap();
            assert_ne!(published.etag, etag);
            let game = published.get_game(&id).unwrap();
            assert_eq!(game.title, "Source title");
            let stored = Db::open(&path).unwrap().list_games(Some("pc")).unwrap();
            assert!(stored[0].metadata.has_metadata);
            assert_eq!(stored[0].metadata, game.stored_metadata());
            assert_eq!(
                published.get_game(&id).unwrap().assets[&AssetSlot::CoverP],
                assets.join("cover_p.jpg")
            );
            assert_eq!(
                published.libraries[0].preview_covers,
                [format!("/api/v1/games/{id}/assets/hero")]
            );
        }

        scraper.db.delete_library("pc").unwrap();
        let mut version = payload("3.0");
        version.assets.clear();
        assert!(merge_and_write_meta(
            &scraper,
            &id,
            "steam",
            version,
            ScrapeMode::ReplaceAll,
            &http
        )
        .await
        .is_err());
        let disk: Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
        assert_eq!(disk["version"], "3.0");
        assert_eq!(
            index
                .read()
                .unwrap()
                .get_game(&id)
                .unwrap()
                .version
                .as_deref(),
            Some("2.0")
        );
    }
}
