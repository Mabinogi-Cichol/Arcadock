use super::*;
use crate::config::{LibraryConfig, ScanConfig, ScanMode};
use crate::db::Db;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::time::Duration;
use tokio::sync::{oneshot, Notify};

type DownloadGate = (oneshot::Sender<()>, mpsc::Receiver<()>);
static DOWNLOAD_GATE: Mutex<Option<DownloadGate>> = Mutex::new(None);
static FAST_DOWNLOADED: Notify = Notify::const_new();
static RACE_GATE: Mutex<Option<DownloadGate>> = Mutex::new(None);
static CACHE_REQUESTS: AtomicUsize = AtomicUsize::new(0);
static FAILED_REQUESTS: AtomicUsize = AtomicUsize::new(0);

fn gate_download(gate: &Mutex<Option<DownloadGate>>) -> (oneshot::Receiver<()>, mpsc::Sender<()>) {
    let (started, observed) = oneshot::channel();
    let (release, wait) = mpsc::channel();
    *gate.lock().unwrap() = Some((started, wait));
    (observed, release)
}

fn image_mock(
    method: &str,
    url: &str,
    options: super::super::http::HttpOptions,
) -> Result<super::super::http::HttpResponse, &'static str> {
    assert_eq!(method, "GET");
    let body = match url {
        "https://example.org/corrupt" => b"<html>".to_vec(),
        "https://example.org/cache-corrupt" => {
            FAILED_REQUESTS.fetch_add(1, Ordering::Relaxed);
            b"<html>".to_vec()
        }
        "https://example.org/cache-image" => {
            CACHE_REQUESTS.fetch_add(1, Ordering::Relaxed);
            let referer = options
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("referer"))
                .unwrap()
                .1;
            [b"\xff\xd8\xff".as_slice(), referer.as_bytes()].concat()
        }
        "https://example.org/slow" | "https://example.org/race" => {
            let gate = if url.ends_with("/slow") {
                &DOWNLOAD_GATE
            } else {
                &RACE_GATE
            };
            let (started, wait) = gate.lock().unwrap().take().unwrap();
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            b"\x89PNG\r\n\x1a\nslow".to_vec()
        }
        "https://example.org/fast" => {
            FAST_DOWNLOADED.notify_one();
            b"\x89PNG\r\n\x1a\nfast".to_vec()
        }
        "https://example.org/jpg" => b"\xff\xd8\xff\xe0JPEG".to_vec(),
        "https://example.org/protected-jpg" => {
            assert_eq!(options.headers["Referer"], "https://example.org/");
            b"\xff\xd8\xff\xe0JPEG".to_vec()
        }
        "https://example.org/gif" => b"GIF89a".to_vec(),
        "https://example.org/oversize" => {
            let mut body = vec![0; super::super::http::MAX_IMAGE_BYTES + 1];
            body[..3].copy_from_slice(b"\xff\xd8\xff");
            body
        }
        _ => {
            let Ok(number) = url.rsplit('/').next().unwrap_or_default().parse::<u8>() else {
                return Err("download failed");
            };
            assert!(
                number <= 16,
                "URL beyond the screenshot limit should not be downloaded"
            );
            [b"\x89PNG\r\n\x1a\n".as_slice(), &[number]].concat()
        }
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

#[test]
fn staging_rejects_the_sum_of_published_files_including_shared_images() {
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().canonicalize().unwrap().join("assets");
    fs::create_dir(&dir).unwrap();
    let image = Arc::new((vec![0; MAX_IMAGE_BYTES].into_boxed_slice(), "png"));
    let results = (0..=MAX_SCREENSHOTS)
        .map(|_| Downloaded::Image(None, image.clone()))
        .collect();
    let error = stage_artwork(&dir, results).err().unwrap();
    assert_eq!(error.to_string(), "scrape artwork staging limit exceeded");
    assert!(fs::read_dir(dir).unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn out_of_order_downloads_stage_in_source_order_without_numbering_failures() {
    let mut http = PluginHttpClient::new(vec!["example.org".into()], &Default::default()).unwrap();
    http.mock = Some(image_mock);
    let (started, release) = gate_download(&DOWNLOAD_GATE);
    let requests = ["slow", "corrupt", "fast"]
        .map(|name| Artwork::Screenshot(AssetSource::Url(format!("https://example.org/{name}"))));
    let downloads = download_artwork(requests.into(), &http);
    let release_slow = async {
        started.await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), FAST_DOWNLOADED.notified())
            .await
            .unwrap();
        release.send(()).unwrap();
    };
    let (results, ()) = tokio::join!(downloads, release_slow);
    let results = results.unwrap();
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().canonicalize().unwrap().join("assets");
    fs::create_dir(&dir).unwrap();
    let (temp, count) = stage_artwork(&dir, results).unwrap().screenshots.unwrap();
    assert_eq!(count, 2);
    assert!(fs::read(temp.path().join("new/01.png"))
        .unwrap()
        .ends_with(b"slow"));
    assert!(fs::read(temp.path().join("new/02.png"))
        .unwrap()
        .ends_with(b"fast"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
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
        content_type: Default::default(),
        platform: None,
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
    let mut http = PluginHttpClient::new(vec!["example.org".into()], &Default::default()).unwrap();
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
            [(id.clone(), AssetSlot::Hero)]
        );
    }

    let gallery = |urls: Vec<AssetSource>| ScrapePayload {
        assets: [("screenshots".into(), AssetUrls::Multiple(urls))].into(),
        ..payload("2.0")
    };
    let ordered = vec![
        AssetSource::Url("https://example.org/1".into()),
        AssetSource::Url("https://example.org/1".into()),
        AssetSource::WithHeaders {
            url: "https://example.org/protected-jpg".into(),
            headers: [("Referer".into(), "https://example.org/".into())].into(),
        },
    ];
    let filled = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        gallery(ordered),
        ScrapeMode::FillMissing,
        &http,
    )
    .await
    .unwrap();
    assert_eq!(filled.updated_screenshots, 2);
    assert!(filled.updated_assets.is_empty());
    assert_eq!(filled.game.screenshots[0].id, "01");
    assert_eq!(
        fs::read(&filled.game.screenshots[0].path).unwrap().last(),
        Some(&1)
    );
    assert_eq!(filled.game.screenshots[1].path.extension().unwrap(), "jpg");

    let skipped = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        gallery(vec![AssetSource::Url("https://example.org/17".into())]),
        ScrapeMode::FillMissing,
        &http,
    )
    .await
    .unwrap();
    assert_eq!(skipped.updated_screenshots, 0);
    assert_eq!(skipped.game.screenshots, filled.game.screenshots);

    let failed = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        gallery(
            ["fail", "corrupt", "gif", "oversize"]
                .into_iter()
                .map(|name| AssetSource::Url(format!("https://example.org/{name}")))
                .collect(),
        ),
        ScrapeMode::ReplaceAll,
        &http,
    )
    .await
    .unwrap();
    assert_eq!(failed.updated_screenshots, 0);
    assert_eq!(failed.warnings.len(), 4);
    assert_eq!(failed.game.screenshots, filled.game.screenshots);

    let mut omitted = payload("2.0");
    omitted.assets.clear();
    let omitted = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        omitted,
        ScrapeMode::ReplaceAll,
        &http,
    )
    .await
    .unwrap();
    assert_eq!(omitted.updated_screenshots, 0);
    assert_eq!(omitted.game.screenshots, filled.game.screenshots);

    let many = std::iter::once("https://example.org/1".to_owned())
        .chain((1..=17).map(|number| format!("https://example.org/{number}")))
        .map(AssetSource::Url)
        .collect();
    let replaced = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        gallery(many),
        ScrapeMode::ReplaceAll,
        &http,
    )
    .await
    .unwrap();
    assert_eq!(replaced.updated_screenshots, 16);
    assert!(!filled.game.screenshots[1].path.exists());
    for (index, asset) in replaced.game.screenshots.iter().enumerate() {
        assert_eq!(asset.id, format!("{:02}", index + 1));
        assert_eq!(
            fs::read(&asset.path).unwrap().last(),
            Some(&((index + 1) as u8))
        );
    }

    let artwork = ScrapePayload {
            assets: serde_json::from_value(json!({
                "hero": [
                    "https://example.org/cache-corrupt",
                    {"url": "https://example.org/cache-image", "headers": {"Referer": "https://a.example/"}}
                ],
                "cover_wide": [
                    "https://example.org/cache-corrupt",
                    {"url": "https://example.org/cache-image", "headers": {"referer": "https://a.example/"}}
                ],
                "icon": {"url": "https://example.org/cache-image", "headers": {"Referer": "https://b.example/"}}
            })).unwrap(),
            ..payload("2.0")
        };
    let applied = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        artwork,
        ScrapeMode::ReplaceAll,
        &http,
    )
    .await
    .unwrap();
    assert_eq!(CACHE_REQUESTS.load(Ordering::Relaxed), 2);
    assert_eq!(FAILED_REQUESTS.load(Ordering::Relaxed), 2);
    assert!(applied.warnings.is_empty());
    let hero = fs::read(&applied.game.assets[&AssetSlot::Hero]).unwrap();
    assert_eq!(
        hero,
        fs::read(&applied.game.assets[&AssetSlot::CoverWide]).unwrap()
    );
    assert!(hero.ends_with(b"https://a.example/"));
    assert!(fs::read(&applied.game.assets[&AssetSlot::Icon])
        .unwrap()
        .ends_with(b"https://b.example/"));

    let delayed_payload = || ScrapePayload {
        assets: [(
            "hero".into(),
            AssetUrls::Single(AssetSource::Url("https://example.org/race".into())),
        )]
        .into(),
        ..payload("3.0")
    };
    let (started, release) = gate_download(&RACE_GATE);
    let apply = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        delayed_payload(),
        ScrapeMode::ReplaceAll,
        &http,
    );
    let edit = async {
        started.await.unwrap();
        let lock = scraper.library_write_locks.for_library("pc");
        let _guard = lock.lock().unwrap();
        let mut document: Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
        document["title"] = json!("Updated manually");
        fs::write(&meta, serde_json::to_vec(&document).unwrap()).unwrap();
        fs::write(assets.join("hero.jpg"), b"manual art").unwrap();
        release.send(()).unwrap();
    };
    let (applied, ()) = tokio::join!(apply, edit);
    assert!(applied.is_err());
    let disk: Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
    assert_eq!(disk["title"], "Updated manually");
    assert_eq!(fs::read(assets.join("hero.jpg")).unwrap(), b"manual art");

    let (started, release) = gate_download(&RACE_GATE);
    let apply = merge_and_write_meta(
        &scraper,
        &id,
        "steam",
        delayed_payload(),
        ScrapeMode::ReplaceAll,
        &http,
    );
    let delete = async {
        started.await.unwrap();
        let lock = scraper.library_write_locks.for_library("pc");
        let _guard = lock.lock().unwrap();
        scraper.db.delete_library("pc").unwrap();
        index.write().unwrap().remove_library("pc", Vec::new());
        release.send(()).unwrap();
    };
    let (applied, ()) = tokio::join!(apply, delete);
    assert_eq!(applied.unwrap_err().kind(), io::ErrorKind::NotFound);
    let disk: Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
    assert_eq!(disk["version"], "2.0");
    assert!(!assets.join("hero.png").exists());
    assert!(index.read().unwrap().get_game(&id).is_none());
}
