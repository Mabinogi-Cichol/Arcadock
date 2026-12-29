use super::*;

fn vndb_mock(method: &str, url: &str, options: HttpOptions) -> Result<HttpResponse, &'static str> {
    if url.ends_with("/stats") {
        assert_eq!(method, "GET");
        return Ok(response(json!({"vn": 1})));
    }
    assert_eq!(method, "POST");
    assert_eq!(url, "https://api.vndb.org/kana/vn");
    let request: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
    if request["filters"][0] == "search" {
        assert!(matches!(
            request["filters"][2].as_str(),
            Some("Ever17" | "011603")
        ));
        assert_eq!(request["sort"], "searchrank");
        assert_eq!(request["results"], 10);
        assert!(request["fields"]
            .as_str()
            .unwrap()
            .contains("developers{name,original}"));
    } else {
        assert_eq!(request["filters"], json!(["id", "=", "v17"]));
        assert_eq!(request["results"], 1);
    }
    let mut row = json!({
        "id":"v17", "title":"Ever17", "alttitle":"エバーセブンティーン", "released":"2002-08-29",
        "titles":[{"lang":"en", "title":"Ever17", "official":true},
            {"lang":"ja", "title":"エバーセブンティーン", "main":true},
            {"lang":"zh-Hant", "title":"非官方"},
            {"lang":"zh-Hant", "title":"時空輪迴", "official":true}],
        "developers":[{"name":"KID","original":"キッド"},{"name":"KID","original":" "},{"original":"MAGES."}],
        "image":{"url":"https://t.vndb.org/cover","sexual":1,"violence":0}
    });
    if request["fields"].as_str().unwrap().contains("description") {
        row["description"] = json!("[b]Ever17[/b] [url=https://example.org]link[/url] [spoiler][code]text[/code][/spoiler]");
        let mut tags = vec![json!({"name":"spoiler","rating":3,"spoiler":2})];
        for i in 1..=15 {
            tags.push(json!({"name":format!("tag{i}"),"rating":i,"spoiler":0}));
        }
        row["tags"] = json!(tags);
        row["screenshots"] = json!([
            {"url":"https://t.vndb.org/small","sexual":0,"violence":1,"dims":[640,480]},
            {"url":"https://t.vndb.org/violent","sexual":0,"violence":2,"dims":[4000,3000]},
            {"url":"https://t.vndb.org/sexual","sexual":1,"violence":0,"dims":[4000,3000]},
            {"url":"https://t.vndb.org/portrait","sexual":0,"violence":0,"dims":[480,640]},
            {"url":"https://t.vndb.org/large","sexual":0,"violence":0,"dims":[1920,1080]}
        ]);
    }
    Ok(response(json!({"results":[row]})))
}

#[tokio::test]
async fn vndb_search_fetch_filters_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("vndb").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(vndb_mock);
    assert_eq!(ctx.settings["max_sexual_level"], json!("2"));
    ctx.settings.insert("max_sexual_level".into(), json!("0"));
    assert_eq!(
        runtime.call_search(&ctx, "Ever17").await.unwrap()[0].title,
        "Ever17"
    );
    ctx.languages = vec!["zh-Hans".into(), "zh-Hant".into(), "en".into()];
    let found = runtime.call_search(&ctx, "Ever17").await.unwrap();
    assert_eq!(found[0].id, "v17");
    assert_eq!(found[0].title, "時空輪迴");
    assert_eq!(found[0].developers, ["KID", "キッド", "MAGES."]);
    assert!(found[0].publishers.is_empty());
    assert_eq!(
        found[0].aliases,
        ["Ever17", "エバーセブンティーン", "非官方", "時空輪迴"]
    );
    assert_eq!(
        found[0].subtitle.as_deref(),
        Some("2002 · KID · エバーセブンティーン")
    );
    assert!(found[0].thumb_url.is_none());
    let numeric = runtime.call_search(&ctx, "011603").await.unwrap();
    assert_eq!(numeric[0].confidence, None);
    ctx.settings.insert("title_lang".into(), json!("ja"));
    ctx.languages = vec!["ko".into(), "en".into()];
    assert_eq!(
        runtime.call_search(&ctx, "v17").await.unwrap()[0].title,
        "エバーセブンティーン"
    );
    ctx.settings.insert("title_lang".into(), json!("en"));
    ctx.languages = vec!["ko".into(), "ja".into(), "en".into()];
    assert_eq!(
        runtime.call_search(&ctx, "v17").await.unwrap()[0].title,
        "Ever17"
    );
    ctx.external_ids.insert("vndb".into(), "17".into());
    assert_eq!(
        runtime.call_search(&ctx, "Folder").await.unwrap()[0].confidence,
        Some(1.0)
    );
    let request = all_artwork("v17");
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    let rows = runtime
        .call_fetch_batch(&ctx, &["v17".into(), "17".into()])
        .await
        .unwrap()
        .unwrap();
    let batched = runtime
        .call_fetch_with_row(&ctx, &request, &rows["v17"])
        .await
        .unwrap();
    assert_eq!(json!(payload), json!(batched));
    assert_eq!(rows["v17"], rows["17"]);
    assert_eq!(payload.metadata.title.as_deref(), Some("Ever17"));
    assert_eq!(
        payload.metadata.summary.as_deref(),
        Some("Ever17 link text")
    );
    assert_eq!(
        payload.metadata.details.developers,
        ["KID", "キッド", "MAGES."]
    );
    assert_eq!(payload.metadata.tags.len(), 12);
    assert_eq!(payload.metadata.tags[0], "tag15");
    assert!(!payload.metadata.tags.iter().any(|tag| tag == "spoiler"));
    assert!(!payload.assets.contains_key("cover_p"));
    assert_eq!(
        urls(&payload, "hero"),
        ["https://t.vndb.org/large", "https://t.vndb.org/small"]
    );
    assert_eq!(urls(&payload, "hero"), urls(&payload, "cover_wide"));
    assert!(!payload.assets.contains_key("logo"));
    assert!(!payload.assets.contains_key("icon"));
    ctx.settings.insert("max_sexual_level".into(), json!("1"));
    assert_eq!(
        urls(
            &runtime.call_fetch(&ctx, &request).await.unwrap(),
            "cover_p"
        ),
        ["https://t.vndb.org/cover"]
    );
    assert!(runtime.call_test(&ctx).await.unwrap().ok);
}
