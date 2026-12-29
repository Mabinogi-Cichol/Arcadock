use super::*;

pub(super) fn steam_mock(
    method: &str,
    url: &str,
    options: HttpOptions,
) -> Result<HttpResponse, &'static str> {
    assert_eq!(method, "GET");
    if url.ends_with("/storesearch/") {
        assert_eq!(options.query["l"], "schinese");
        assert_eq!(options.query["cc"], "hk");
        assert!(matches!(
            options.query["term"].as_str(),
            Some("Hades" | "Steam" | "011603")
        ));
        let mut items = vec![json!({"id": 1, "type": "sub", "name": "Bundle"})];
        for id in 20..32 {
            items.push(json!({"id": id, "type": "app", "name": "Hades"}));
        }
        return Ok(response(json!({"items": items})));
    }
    if url.ends_with("/appdetails") {
        assert_eq!(options.query["appids"], "20");
        return Ok(response(json!({"20": {"success": true, "data": {
            "name": "Hades", "short_description": "<b>Lead</b><br>Follow &amp; win",
            "genres": [{"description": "Action"}], "categories": [{"description": "Action"}, {"description": "Single-player"}]
        }}})));
    }
    assert!(url.starts_with("https://www.steamgriddb.com/api/v2/"));
    let authorization = &options.headers["Authorization"];
    if authorization == "Bearer timeout" {
        return Err("plugin HTTP request failed");
    }
    if authorization == "Bearer invalid" {
        return Ok(HttpResponse {
            status: 401,
            ..response(json!({}))
        });
    }
    if authorization == "Bearer malformed" {
        return Ok(HttpResponse {
            body: b"not JSON".to_vec(),
            ..response(json!({}))
        });
    }
    assert!(authorization == "Bearer valid" || authorization == "Bearer partial");
    if url.contains("/games/steam/") {
        return Ok(response(json!({"success": true, "data": {"id": 55}})));
    }
    assert!(url.ends_with("/game/55"));
    let kind = url.split('/').rev().nth(2).unwrap();
    if authorization == "Bearer partial" && kind == "heroes" {
        return Ok(HttpResponse {
            status: 429,
            ..response(json!({}))
        });
    }
    let url_key = if kind == "grids" {
        options.query["dimensions"].as_str().unwrap()
    } else {
        kind
    };
    Ok(response(json!({"success": true, "data": [
        {"score": 1, "url": "https://cdn2.steamgriddb.com/lower"},
        {"score": 5, "url": format!("https://cdn2.steamgriddb.com/{url_key}")}
    ]})))
}

#[tokio::test]
async fn steam_search_fetch_enhancement_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("steam").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(steam_mock);
    ctx.settings.insert("region".into(), json!("hk"));
    let keyword = runtime.call_search(&ctx, "Hades").await.unwrap();
    assert_eq!(keyword.len(), 10);
    assert_eq!(keyword[0].id, "20");
    let numeric = runtime.call_search(&ctx, "011603").await.unwrap();
    assert_eq!(numeric[0].confidence, None);
    let direct = runtime.call_search(&ctx, "appid:20").await.unwrap();
    let poster = Some(
        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/20/library_600x900.jpg",
    );
    assert_eq!(keyword[0].thumb_url.as_deref(), poster);
    assert_eq!(direct[0].thumb_url.as_deref(), poster);
    assert_eq!(direct[0].confidence, Some(1.0));
    ctx.external_ids.insert("steam".into(), "20".into());
    assert_eq!(
        runtime.call_search(&ctx, "Folder").await.unwrap()[0].id,
        "20"
    );
    assert!(runtime.call_test(&ctx).await.unwrap().ok);
    let request = all_artwork("20");
    let plain = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(plain.external_id, "20");
    assert_eq!(
        plain.metadata.summary.as_deref(),
        Some("Lead\nFollow & win")
    );
    assert_eq!(plain.metadata.tags, ["Action", "Single-player"]);
    assert_eq!(urls(&plain, "cover_p").len(), 2);
    assert!(!plain.assets.contains_key("icon"));

    ctx.settings
        .insert("steamgriddb_api_key".into(), json!("valid"));
    let enriched = runtime.call_fetch(&ctx, &request).await.unwrap();
    for (slot, expected) in [
        ("cover_p", "600x900"),
        ("cover_wide", "920x430,460x215"),
        ("hero", "heroes"),
        ("logo", "logos"),
        ("icon", "icons"),
    ] {
        assert_eq!(
            urls(&enriched, slot)[0],
            format!("https://cdn2.steamgriddb.com/{expected}")
        );
    }
    assert_eq!(&urls(&enriched, "cover_p")[1..], urls(&plain, "cover_p"));
    let test = runtime.call_test(&ctx).await.unwrap();
    assert!(
        test.ok && test.message.contains("Steam Store") && test.message.contains("SteamGridDB")
    );
    ctx.settings
        .insert("steamgriddb_api_key".into(), json!("partial"));
    let partial = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(urls(&partial, "hero"), urls(&plain, "hero"));
    assert_eq!(urls(&partial, "cover_p"), urls(&enriched, "cover_p"));
    for key in ["timeout", "invalid", "malformed"] {
        ctx.settings
            .insert("steamgriddb_api_key".into(), json!(key));
        let fallback = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(urls(&fallback, "cover_p"), urls(&plain, "cover_p"));
        let test = runtime.call_test(&ctx).await.unwrap();
        assert!(!test.ok && test.message.contains("Steam Store 连接正常"));
    }
}

#[tokio::test]
async fn steam_requests_fallback_only_for_missing_localized_fields() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let mut config = ScraperConfig {
        language: Some("tchinese".into()),
        fallback_language: Some("english".into()),
        ..Default::default()
    };
    let invoke = |config: &ScraperConfig| {
        manager
            .invocation(
                &registry,
                registry.plugin("steam").unwrap(),
                config,
                BTreeMap::new(),
                true,
            )
            .unwrap()
    };
    let (mut runtime, ctx) = invoke(&config);
    assert_eq!(ctx.language, "zh-Hant");
    assert_eq!(ctx.fallback_language.as_deref(), Some("en"));
    assert_eq!(ctx.languages, ["zh-Hant", "en"]);
    runtime.http.mock = Some(|method, url, options| {
        assert_eq!(method, "GET");
        assert!(url.ends_with("/appdetails"));
        let id = options.query["appids"].as_str().unwrap();
        let language = options.query["l"].as_str().unwrap();
        let data = match (id, language) {
            ("20", "tchinese") => {
                json!({"name":"中文標題", "genres":[{"description":"Primary"}]})
            }
            ("20", "english") => {
                json!({"name":"English title","short_description":"Fallback summary","genres":[{"description":"Fallback"}]})
            }
            ("21", "tchinese") => json!({"name":" ", "about_the_game":"原文簡介"}),
            ("21", "english") => {
                json!({"name":"Fallback title","short_description":"English summary"})
            }
            ("22", "tchinese") => {
                json!({"name":"完整","about_the_game":"原文","short_description":"簡介"})
            }
            _ => panic!("unexpected Steam request appid={id} l={language}"),
        };
        Ok(response(json!({ (id): {"success":true,"data":data} })))
    });
    let fetch = |id: &str| FetchRequest {
        id: id.into(),
        want_artwork: false,
        slots: vec![],
    };
    let payload = runtime.call_fetch(&ctx, &fetch("20")).await.unwrap();
    assert_eq!(payload.metadata.title.as_deref(), Some("中文標題"));
    assert_eq!(
        payload.metadata.summary.as_deref(),
        Some("Fallback summary")
    );
    assert_eq!(payload.metadata.tags, ["Primary"]);
    let payload = runtime.call_fetch(&ctx, &fetch("21")).await.unwrap();
    assert_eq!(payload.metadata.title.as_deref(), Some("Fallback title"));
    assert_eq!(payload.metadata.summary.as_deref(), Some("原文簡介"));
    let payload = runtime.call_fetch(&ctx, &fetch("22")).await.unwrap();
    assert_eq!(payload.metadata.summary.as_deref(), Some("簡介"));

    config.fallback_language = Some("".into());
    let (_, ctx) = invoke(&config);
    let payload = runtime.call_fetch(&ctx, &fetch("21")).await.unwrap();
    assert_eq!(payload.metadata.title, None);
    assert_eq!(payload.metadata.summary.as_deref(), Some("原文簡介"));
}
