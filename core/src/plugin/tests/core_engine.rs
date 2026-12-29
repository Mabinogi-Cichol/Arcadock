use super::*;
use super::{
    dlsite::{dlsite_invocation, dlsite_response},
    getchu::getchu_mock,
    steam::steam_mock,
};

#[tokio::test]
async fn network_settings_patch_preserves_credentials_until_explicitly_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let proxy = "http://user:password@example.com:8080";
    let full = serde_json::from_value::<UpdateNetworkSettingsRequest>(json!({
        "proxy_url": proxy,
        "request_timeout_secs": 20,
    }))
    .unwrap();
    manager.update_network_settings(full).await.unwrap();

    let timeout = serde_json::from_value::<UpdateNetworkSettingsRequest>(json!({
        "request_timeout_secs": 30,
    }))
    .unwrap();
    let public = manager.update_network_settings(timeout).await.unwrap();
    assert_eq!(public.proxy_url, "http://example.com:8080/");
    assert_eq!(public.request_timeout_secs, 30);
    let stored = PluginSettings::load(&manager.db).unwrap();
    assert_eq!(stored.network().proxy_url, proxy);
    assert_eq!(stored.network().request_timeout_secs, 30);
    assert_eq!(manager.registry().transport.network().proxy_url, proxy);
    assert_eq!(
        manager.registry().transport.network().request_timeout_secs,
        30
    );

    let clear = serde_json::from_value::<UpdateNetworkSettingsRequest>(json!({
        "proxy_url": "",
    }))
    .unwrap();
    let public = manager.update_network_settings(clear).await.unwrap();
    assert_eq!(public.proxy_url, "");
    assert_eq!(public.request_timeout_secs, 30);
    let stored = PluginSettings::load(&manager.db).unwrap();
    assert_eq!(stored.network().proxy_url, "");
    assert_eq!(stored.network().request_timeout_secs, 30);
    assert_eq!(manager.registry().transport.network().proxy_url, "");
}

#[tokio::test]
async fn tagged_candidates_proxy_referer_and_hide_request_headers() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, _, id) =
        context_matching_library(dir.path(), "Game", json!({"steam": "42"})).await;
    let registry = manager.registry();
    let plugin = registry.plugin("steam").unwrap();
    let game = manager.game(&id).unwrap();
    let url = "https://cdn.akamai.steamstatic.com/image?size=2&tag=a+b";
    let referer = "https://store.steampowered.com/app/42?q=a%20b";
    let candidates = serde_json::from_value(json!([
        {"id": "42", "title": "Proxy", "thumb_url": url,
         "thumb_headers": {"rEfErEr": referer, "Cookie": "private"}},
        {"id": "43", "title": "Plain", "thumb_url": url},
        {"id": "44", "title": "Other header", "thumb_url": url,
         "thumb_headers": {"Cookie": "private"}},
        {"id": "45", "title": "Empty URL", "thumb_url": "", "thumb_headers": {"Referer": referer}}
    ]))
    .unwrap();
    let tagged = plugin.tag_candidates(candidates, &game);
    assert!(tagged[0].is_current);
    let proxy = tagged[0].candidate.thumb_url.as_deref().unwrap();
    let query = proxy
        .strip_prefix("/api/v1/admin/plugins/steam/thumb?")
        .unwrap();
    assert_eq!(
        url::form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>(),
        [
            ("url".into(), url.into()),
            ("referer".into(), referer.into())
        ]
    );
    assert_eq!(tagged[1].candidate.thumb_url.as_deref(), Some(url));
    assert_eq!(tagged[2].candidate.thumb_url.as_deref(), Some(url));
    assert_eq!(tagged[3].candidate.thumb_url.as_deref(), Some(""));
    for tagged in tagged {
        assert!(tagged.candidate.thumb_headers.is_empty());
        assert!(serde_json::to_value(tagged)
            .unwrap()
            .get("thumb_headers")
            .is_none());
    }
}

#[tokio::test]
async fn writer_downloads_artwork_with_asset_headers() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, _, id) = context_matching_library(dir.path(), "Game", json!({})).await;
    *manager.mock.lock().unwrap() = Some(|method, url, options| {
        assert_eq!(method, "GET");
        assert_eq!(url, "https://cdn.akamai.steamstatic.com/cover");
        assert_eq!(
            options.headers,
            BTreeMap::from([("Referer".into(), "https://store.steampowered.com/".into())])
        );
        Ok(HttpResponse {
            status: 200,
            headers: Default::default(),
            body: b"\xff\xd8\xff\xe0JPEG".to_vec(),
        })
    });
    let payload = serde_json::from_value(json!({
        "external_id": "42",
        "assets": {"cover_p": {
            "url": "https://cdn.akamai.steamstatic.com/cover",
            "headers": {"Referer": "https://store.steampowered.com/"}
        }}
    }))
    .unwrap();
    let applied = merge_and_write_meta(
        &manager,
        &id,
        "steam",
        payload,
        ScrapeMode::ReplaceAll,
        &manager.plugin_http_client("steam").unwrap().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(applied.updated_assets, [AssetSlot::CoverP]);
    assert_eq!(
        fs::read(&applied.game.assets[&AssetSlot::CoverP]).unwrap(),
        b"\xff\xd8\xff\xe0JPEG"
    );
}

#[tokio::test]
async fn loads_embedded_plugins_and_reloads_valid_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let builtin = manager.list_plugins();
    assert!(
        manager.load_errors().is_empty(),
        "{}",
        serde_json::to_string(&manager.load_errors()).unwrap()
    );
    assert_eq!(
        builtin
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .collect::<Vec<_>>(),
        [
            "bangumi",
            "dlsite",
            "getchu",
            "gog",
            "hasheous",
            "libretro",
            "nintendo-switch",
            "steam",
            "vndb"
        ]
    );
    assert!(builtin
        .iter()
        .all(|plugin| matches!(plugin.source, PluginSource::Builtin)));
    let steam = dir.path().join("plugins/steam");
    let vndb = dir.path().join("plugins/vndb");
    let broken = dir.path().join("plugins/broken");
    for path in [&steam, &vndb, &broken] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(
        steam.join("plugin.toml"),
        include_str!("../../../../plugins/steam/plugin.toml")
            .replace("name = \"Steam\"", "name = \"External Steam\""),
    )
    .unwrap();
    fs::write(
        steam.join("main.lua"),
        "return {search=function() end, fetch=function() end}",
    )
    .unwrap();
    fs::write(
        vndb.join("plugin.toml"),
        include_str!("../../../../plugins/vndb/plugin.toml"),
    )
    .unwrap();
    fs::write(vndb.join("main.lua"), "return {search=1}").unwrap();
    fs::write(broken.join("plugin.toml"), "invalid").unwrap();
    fs::write(broken.join("main.lua"), "return {}").unwrap();
    manager.reload().await.unwrap();
    let plugins: BTreeMap<_, _> = manager
        .list_plugins()
        .into_iter()
        .map(|plugin| (plugin.manifest.id.clone(), plugin))
        .collect();
    assert_eq!(plugins["steam"].manifest.name, "External Steam");
    assert!(matches!(plugins["steam"].source, PluginSource::External));
    assert!(matches!(plugins["vndb"].source, PluginSource::Builtin));
    assert!(matches!(plugins["dlsite"].source, PluginSource::Builtin));
    assert!(matches!(plugins["getchu"].source, PluginSource::Builtin));
    assert_eq!(
        manager
            .load_errors()
            .iter()
            .map(|error| error.id.as_str())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["broken", "vndb"])
    );
}

#[tokio::test]
async fn auto_applies_matches_and_serializes_same_item_writes() {
    use crate::config::{LibraryConfig, ScanConfig, ScanMode};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let root = repo.join("Hades (v2.0)");
    let unmatched = repo.join("Unrelated");
    let japanese = repo.join("俺嫁！？");
    for path in [&root, &unmatched, &japanese] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("game.exe"), b"game").unwrap();
    }
    let data = dir.path().join("data");
    let external = data.join("plugins/steam");
    fs::create_dir_all(&external).unwrap();
    fs::write(
        external.join("plugin.toml"),
        include_str!("../../../../plugins/steam/plugin.toml"),
    )
    .unwrap();
    fs::write(external.join("main.lua"), r#"
            return {
                search = function(ctx, query)
                    assert(ctx.external_ids.steam == nil)
                    if query == "俺嫁！？" then
                        return {
                            {id = "124", title = "Other Game", confidence = 0.99},
                            {id = "125", title = "My Bride", aliases = {"俺嫁！？"}},
                        }
                    end
                    assert(query == "Hades" or query == "Unrelated")
                    return {{id = "123", title = "Hades"}}
                end,
                fetch = function(ctx, req)
                    if req.id == "125" then
                        return { external_id = req.id, metadata = { title = "My Bride" } }
                    end
                    assert(req.id == "123")
                    return { external_id = req.id, metadata = { title = "Hades", summary = "Description" } }
                end
            }
        "#).unwrap();
    let config = ScraperConfig {
        providers: vec!["steam".into()],
        ..Default::default()
    };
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
        scraper: config.clone(),
    };
    let catalog = Arc::new(RwLock::new(crate::catalog::scan(
        std::slice::from_ref(&library),
        &data,
    )));
    let manager = ScraperManager::load(data, catalog.clone()).await.unwrap();
    manager.seed_test_library(&library);
    let item_id = crate::catalog::compute_item_id("pc", &root);
    let unmatched = crate::catalog::compute_item_id("pc", &unmatched);
    let japanese = crate::catalog::compute_item_id("pc", &japanese);
    let result = manager
        .auto_scrape_game(&japanese, &config, Some("steam"), None)
        .await
        .unwrap();
    assert_eq!(result.status, AutoScrapeStatus::Succeeded);
    assert_eq!(result.applied[0].1, "125");
    assert_eq!(manager.game(&japanese).unwrap().title, "My Bride");
    assert_eq!(
        manager
            .auto_scrape_game(&unmatched, &config, None, None)
            .await
            .unwrap()
            .status,
        AutoScrapeStatus::Unmatched
    );
    assert!(
        !catalog
            .read()
            .unwrap()
            .get_game(&unmatched)
            .unwrap()
            .has_metadata
    );
    let lock = manager.lock_item(&item_id).await;
    let mut pending = std::pin::pin!(manager.auto_scrape_game(&item_id, &config, None, None));
    assert!(
        tokio::time::timeout(std::time::Duration::ZERO, &mut pending)
            .await
            .is_err()
    );
    drop(lock);
    let result = pending.await.unwrap();
    assert_eq!(result.status, AutoScrapeStatus::Succeeded);
    assert_eq!(result.applied[0].1, "123");
    assert_eq!(manager.game(&item_id).unwrap().external_ids["steam"], "123");
    assert_eq!(
        manager
            .auto_scrape_game(&item_id, &config, Some("steam"), None)
            .await
            .unwrap()
            .status,
        AutoScrapeStatus::Succeeded
    );
}

#[tokio::test]
async fn transport_errors_are_optional_for_all_http_entry_points() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let mut runtime = PluginRuntime::new(
            &manager.registry().plugin("steam").unwrap().manifest,
            r#"return {
                search = function(ctx, query)
                    local url = "https://store.steampowered.com/api/storesearch/"
                    local options = {allow_error = query == "optional"}
                    for _, name in ipairs({"get", "post"}) do
                        local response = arcadock.http[name](url, options)
                        assert(response.status == 0 and response.error == "mock timeout")
                        assert(response.body == "" and next(response.headers) == nil)
                    end
                    local response = arcadock.http.request({method = "GET", url = url, allow_error = true})
                    assert(response.status == 0 and response.error == "mock timeout")
                    return {}
                end
            }"#.into(),
            manager.registry().settings.network(),
        ).unwrap();
    runtime.http.mock = Some(|_, _, _| Err("mock timeout"));
    let ctx = PluginContext::default();
    assert!(runtime
        .call_search(&ctx, "optional")
        .await
        .unwrap()
        .is_empty());
    assert!(runtime
        .call_search(&ctx, "strict")
        .await
        .unwrap_err()
        .to_string()
        .contains("mock timeout"));
}

#[tokio::test]
async fn explicit_details_reuse_preserves_search_and_fetch_fields() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let sources: [(&str, &str, http::MockTransport); 3] = [
        ("steam", "appid:20", |method, url, options| {
            CALLS.fetch_add(1, Ordering::Relaxed);
            steam_mock(method, url, options)
        }),
        ("dlsite", "RJ000001", |method, _, options| {
            CALLS.fetch_add(1, Ordering::Relaxed);
            Ok(dlsite_response(
                method,
                options,
                json!([{
                    "workno": "RJ000001", "work_name": "繁體標題", "intro_s": "簡介",
                    "image_main": {"url": "//img.dlsite.jp/cover.jpg"}
                }]),
            ))
        }),
        ("getchu", "42", |method, url, options| {
            CALLS.fetch_add(1, Ordering::Relaxed);
            getchu_mock(method, url, options)
        }),
    ];
    for (source, term, mock) in sources {
        let mut baseline = None;
        for reuse in [false, true] {
            let config = ScraperConfig {
                language: Some(if source == "dlsite" { "ja" } else { "zh-Hans" }.into()),
                fallback_language: Some(String::new()),
                ..Default::default()
            };
            let (mut runtime, ctx) = manager
                .invocation(
                    &registry,
                    registry.plugin(source).unwrap(),
                    &config,
                    BTreeMap::new(),
                    true,
                )
                .unwrap();
            runtime.http.mock = Some(mock);
            if reuse {
                runtime.http.enable_search_reuse();
            }
            CALLS.store(0, Ordering::Relaxed);
            let candidates = runtime.call_search(&ctx, term).await.unwrap();
            let request = all_artwork(&candidates[0].id);
            let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
            assert_eq!(
                CALLS.load(Ordering::Relaxed),
                if reuse { 1 } else { 2 },
                "{source}"
            );
            let output = json!([candidates, request.id, payload]);
            if reuse {
                assert_eq!(baseline.as_ref(), Some(&output), "{source}");
            } else {
                baseline = Some(output);
            }
        }
    }
}

#[tokio::test]
async fn v1_plugin_without_batch_hook_still_fetches() {
    let (mut runtime, ctx) = dlsite_invocation(|_, _, _| unreachable!()).await;
    runtime.script = Arc::new(PluginScript::new(
            "return { search = function() return {} end, fetch = function(_, req) return { external_id = req.id } end }".into(),
        ));
    assert!(runtime
        .call_fetch_batch(&ctx, &["42".into()])
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        runtime
            .call_fetch(&ctx, &all_artwork("42"))
            .await
            .unwrap()
            .external_id,
        "42"
    );
}

#[tokio::test]
async fn scrape_inspection_uses_search_only_without_a_database() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let data = temp.path().join("data");
    let external = data.join("plugins/steam");
    for path in [
        repo.join("011603"),
        repo.join("A Good Game"),
        external.clone(),
    ] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(
        external.join("plugin.toml"),
        include_str!("../../../../plugins/steam/plugin.toml"),
    )
    .unwrap();
    fs::write(
        external.join("main.lua"),
        r#"return {
                search = function(_, query)
                    assert(query == "A Good Game")
                    return {{id = "42", title = query}}
                end,
                fetch = function() error("unexpected fetch") end,
            }"#,
    )
    .unwrap();
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "pc".into(),
        name: "PC".into(),
        paths: vec![repo.clone()],
        scan: crate::config::ScanConfig {
            mode: crate::config::ScanMode::Flat,
            ..Default::default()
        },
        scraper: ScraperConfig {
            providers: vec!["steam".into()],
            ..Default::default()
        },
    };
    let dry = inspect_scrape(&data, &library, 2, false).await.unwrap();
    assert_eq!(dry["counts"]["planned"], 1);
    assert_eq!(dry["counts"]["skipped_invalid"], 1);
    assert_eq!(dry["items"][1]["candidates"], serde_json::json!([]));
    let online = inspect_scrape(&data, &library, 2, true).await.unwrap();
    assert_eq!(online["counts"]["matched"], 1);
    assert_eq!(online["items"][1]["match"]["external_id"], "42");
    assert_eq!(online["items"][1]["match"]["score"], 1.0);
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
    assert_eq!(fs::read_dir(repo.join("A Good Game")).unwrap().count(), 0);
}
