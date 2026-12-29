use super::getchu::GETCHU_DETAIL_HTML;
use super::*;

#[tokio::test]
async fn stage_three_loopback_job_preserves_files_and_isolates_batch_failures() {
    use crate::config::{ScanConfig, ScanMode};
    use axum::extract::State;
    use axum::http::{StatusCode, Uri};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Fixture {
        requests: Mutex<Vec<String>>,
        split: bool,
    }

    fn read_files(root: &Path, relative: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(root.join(relative)).unwrap() {
            let entry = entry.unwrap();
            let path = relative.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                read_files(root, &path, files);
            } else {
                files.insert(path, fs::read(entry.path()).unwrap());
            }
        }
    }

    async fn reply(
        State(fixture): State<Arc<Fixture>>,
        uri: Uri,
        body: bytes::Bytes,
    ) -> (StatusCode, Vec<u8>) {
        let path = uri.path();
        fixture.requests.lock().unwrap().push(path.into());
        let output = match path {
            "/kana/vn" => {
                let request: Value = serde_json::from_slice(&body).unwrap();
                let filter = &request["filters"];
                let ids: Vec<_> = if filter[0] == "or" {
                    filter.as_array().unwrap()[1..]
                        .iter()
                        .map(|row| row[2].as_str().unwrap())
                        .collect()
                } else {
                    vec![filter[2].as_str().unwrap()]
                };
                assert_eq!(request["results"], ids.len());
                assert!(ids.len() <= 100);
                if fixture.split && ids.len() > 50 {
                    return (StatusCode::BAD_REQUEST, b"Too much data selected".to_vec());
                }
                if fixture.split && ids.len() > 25 && ids.contains(&"v1") {
                    return (StatusCode::OK, vec![b' '; 4 * 1024 * 1024 + 1]);
                }
                let rows: Vec<_> = ids.into_iter().rev().filter(|id| !fixture.split || *id != "v2")
                        .map(|id| {
                            let mut row = json!({
                                "id": id,
                                "title": format!("Novel {id}"),
                                "alttitle": null,
                                "description": "[b]Summary[/b]",
                                "titles": [{"lang": "ja", "title": format!("作品 {id}")}],
                                "developers": [{"name": "Studio"}],
                                "tags": [{"name": "Drama", "rating": 2, "spoiler": 0}]
                            });
                            if id == "v1" {
                                row["image"] = json!({"url": "http://t.vndb.org/image", "sexual": 0, "violence": 0});
                            }
                            if fixture.split && id == "v3" {
                                row["tags"] = json!([{"name": "Broken"}]);
                            }
                            row
                        }).collect();
                json!({"results": rows})
            }
            "/api/appdetails" => {
                assert!(uri.query().unwrap().contains("appids=20"));
                json!({"20":{"success":true,"data":{"name":"Steam fixture","short_description":"Steam summary","about_the_game":"About"}}})
            }
            "/maniax/api/=/product.json" => json!([{
                "workno": "RJ000001", "work_name": "DLsite fixture", "intro_s": "DLsite summary",
                "image_main": {"url": "//img.dlsite.jp/cover.jpg"}
            }]),
            "/item/42/" => {
                let html = GETCHU_DETAIL_HTML.replace("https:", "http:");
                return (
                    StatusCode::OK,
                    encoding_rs::EUC_JP.encode(&html).0.into_owned(),
                );
            }
            _ => return (StatusCode::OK, b"\x89PNG\r\n\x1a\nfixture".to_vec()),
        };
        (StatusCode::OK, serde_json::to_vec(&output).unwrap())
    }

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let config = ScraperConfig {
        providers: ["vndb", "steam", "dlsite", "getchu"]
            .map(str::to_owned)
            .to_vec(),
        language: Some("ja".into()),
        fallback_language: Some(String::new()),
        ..Default::default()
    };
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "pc".into(),
        name: "PC".into(),
        paths: vec![repo.clone()],
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..Default::default()
        },
        scraper: config.clone(),
    };
    let mut items = Vec::new();
    for number in 1..=100 {
        let folder = match number {
            98 => "appid=20".into(),
            99 => "RJ000001".into(),
            100 => "getchu=42".into(),
            _ => format!("Novel {number}"),
        };
        let root = repo.join(folder);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("game.exe"), b"game").unwrap();
        items.push(crate::catalog::compute_item_id("pc", &root));
    }

    let mut baseline: Option<(BTreeMap<_, _>, BTreeMap<_, _>)> = None;
    for (label, optimize, split) in [
        ("before", false, false),
        ("after", true, false),
        ("split", true, true),
    ] {
        let fixture = Arc::new(Fixture {
            split,
            ..Default::default()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = axum::Router::new()
            .fallback(reply)
            .with_state(fixture.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let data = dir.path().join(label);
        for (index, item) in items.iter().enumerate() {
            let meta = data.join("meta").join(item);
            fs::create_dir_all(&meta).unwrap();
            fs::write(
                meta.join("meta.json"),
                json!({
                    "schema_version": 1, "external_ids": {"vndb": format!("v{}", index + 1)}
                })
                .to_string(),
            )
            .unwrap();
        }
        let catalog = Arc::new(RwLock::new(crate::catalog::scan(
            std::slice::from_ref(&library),
            &data,
        )));
        let manager = Arc::new(ScraperManager::load(data.clone(), catalog).await.unwrap());
        manager.seed_test_library(&library);
        {
            let old = manager.registry();
            let mut plugins = old.plugins.clone();
            for (id, script) in [
                ("vndb", include_str!("../../../../plugins/vndb/main.lua")),
                ("steam", include_str!("../../../../plugins/steam/main.lua")),
                (
                    "dlsite",
                    include_str!("../../../../plugins/dlsite/main.lua"),
                ),
                (
                    "getchu",
                    include_str!("../../../../plugins/getchu/main.lua"),
                ),
            ] {
                // HTTP over the loopback proxy exercises the production transport
                // without trusting a test certificate or reaching the real services.
                let plugin = old.plugin(id).unwrap();
                plugins.insert(
                    id.into(),
                    Arc::new(LoadedPlugin {
                        manifest: plugin.manifest.clone(),
                        source: if optimize {
                            PluginSource::Builtin
                        } else {
                            PluginSource::External
                        },
                        script: Arc::new(PluginScript::new(script.replace("https:", "http:"))),
                    }),
                );
            }
            *manager.registry.write().unwrap() = Arc::new(PluginRegistry {
                plugins,
                settings: old.settings.clone(),
                transport: Arc::new(http::HttpTransport::new(NetworkSettings {
                    proxy_url: format!("http://{address}"),
                    ..Default::default()
                })),
                errors: Vec::new(),
            });
        }
        let jobs = Arc::new(jobs::ScrapeJobManager::load(manager.db.clone()).unwrap());
        let started = Instant::now();
        let id = jobs
            .start_library_job(manager, "pc".into(), items.clone(), config.clone(), None)
            .unwrap()
            .summary
            .id;
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let snapshot = jobs.get_job(&id).unwrap();
                if matches!(
                    snapshot.summary.status,
                    jobs::ScrapeJobStatus::Completed | jobs::ScrapeJobStatus::Failed
                ) {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let elapsed = started.elapsed();
        server.abort();
        assert_eq!(result.summary.processed, 100);
        let mut report = BTreeMap::new();
        for item in result.items {
            if split && item.item_id == items[1] {
                assert!(matches!(item.status, jobs::ScrapeItemStatus::Failed));
                assert!(item.warnings[0].contains("VNDB 未找到该 ID"));
            } else if split && item.item_id == items[2] {
                assert!(matches!(item.status, jobs::ScrapeItemStatus::Failed));
                assert!(item.warnings[0].contains("Lua error"));
            } else {
                assert!(
                    matches!(item.status, jobs::ScrapeItemStatus::Succeeded),
                    "{:?}",
                    item.warnings
                );
                report.insert(item.item_id.clone(), json!(item));
            }
        }
        let mut files = BTreeMap::new();
        for id in &items {
            if split && (id == &items[1] || id == &items[2]) {
                continue;
            }
            read_files(&data.join("meta"), Path::new(id), &mut files);
        }
        let paths = fixture.requests.lock().unwrap();
        let [vndb, steam, dlsite, getchu] = [
            "/kana/vn",
            "/api/appdetails",
            "/maniax/api/=/product.json",
            "/item/42/",
        ]
        .map(|endpoint| paths.iter().filter(|path| *path == endpoint).count());
        assert_eq!(
            [vndb, steam, dlsite, getchu],
            if split {
                [5, 1, 1, 1]
            } else if optimize {
                [1, 1, 1, 1]
            } else {
                [100, 2, 2, 2]
            }
        );
        assert!(files.len() > items.len() - usize::from(split) * 2);
        eprintln!("{label}: {} HTTP (VNDB {vndb}, Steam {steam}, DLsite {dlsite}, Getchu {getchu}), {} ms, {} files", paths.len(), elapsed.as_millis(), files.len());
        if let Some((before_report, before_files)) = baseline.as_ref() {
            if split {
                for (key, value) in &files {
                    assert_eq!(before_files.get(key), Some(value));
                }
                for (key, value) in &report {
                    assert_eq!(before_report.get(key), Some(value));
                }
            } else {
                assert_eq!(before_files, &files);
                assert_eq!(before_report, &report);
            }
        } else {
            baseline = Some((report, files));
        }
    }
}

#[tokio::test]
async fn cancelling_a_scrape_job_drops_an_in_flight_http_request() {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, BufReader};

    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path().join("repo");
    let root = repo.join("Example Game");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("game.exe"), b"game").unwrap();
    let mut library = crate::config::single_library(&repo);
    library.scraper.providers = vec!["steam".into()];

    let data = fixture.path().join("data");
    let catalog = crate::catalog::scan(std::slice::from_ref(&library), &data);
    let item = catalog.games[0].id.clone();
    let manager = Arc::new(
        ScraperManager::load(data, Arc::new(RwLock::new(catalog)))
            .await
            .unwrap(),
    );
    manager.seed_test_library(&library);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (started, request_started) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;

        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        loop {
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            line.clear();
        }
        started.send(()).unwrap();
        // Hold the request open without a response. Cancelling must close the connection.
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    });

    let old = manager.registry();
    let steam = old.plugin("steam").unwrap();
    let mut plugins = old.plugins.clone();
    plugins.insert(
        "steam".into(),
        Arc::new(LoadedPlugin {
            manifest: steam.manifest.clone(),
            source: PluginSource::External,
            script: Arc::new(PluginScript::new(
                r#"
            return {
                search = function()
                    arcadock.http.get("http://store.steampowered.com/slow")
                    error("the fixture must never respond")
                end
            }
        "#
                .into(),
            )),
        }),
    );
    *manager.registry.write().unwrap() = Arc::new(PluginRegistry {
        plugins,
        settings: old.settings.clone(),
        transport: Arc::new(http::HttpTransport::new(NetworkSettings {
            proxy_url: format!("http://{address}"),
            ..Default::default()
        })),
        errors: Vec::new(),
    });
    let db = manager.db.clone();
    let jobs = Arc::new(jobs::ScrapeJobManager::load(db.clone()).unwrap());
    let id = jobs
        .start_library_job(manager, library.id, vec![item], library.scraper, None)
        .unwrap()
        .summary
        .id;
    tokio::time::timeout(Duration::from_secs(5), request_started)
        .await
        .unwrap()
        .unwrap();

    jobs.cancel_job(&id).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = jobs.get_job(&id).unwrap();
            if matches!(snapshot.summary.status, jobs::ScrapeJobStatus::Cancelled) {
                assert_eq!(snapshot.summary.processed, 0);
                assert!(snapshot.items.is_empty());
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        server.await.unwrap();
    })
    .await
    .expect("job persisted cancellation and released its HTTP request");
    let stored = db.get_job(&id).unwrap().unwrap();
    assert_eq!(stored.status, "cancelled");
    assert!(stored.finished_at.is_some());
}
