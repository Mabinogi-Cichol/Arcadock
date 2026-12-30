use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn bangumi_search_filters_by_platform_and_retries_only_when_empty() {
    static REQUESTS: AtomicUsize = AtomicUsize::new(0);

    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("bangumi").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    ctx.platform = Some("3ds".into());
    runtime.http.mock = Some(|method, url, options| {
        assert_eq!(method, "POST");
        assert_eq!(url, "https://api.bgm.tv/v0/search/subjects?limit=10");
        let body: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
        match REQUESTS.fetch_add(1, Ordering::Relaxed) {
            0 => {
                assert_eq!(
                    body,
                    json!({"keyword": "Filtered", "filter": {"type": [4], "nsfw": false, "meta_tags": ["3DS"]}})
                );
                Ok(response(json!({"data": [{
                    "id": 134629, "name": "Filtered", "platform": "游戏",
                    "meta_tags": ["3DS", "NS", "Switch", "PC", "RPG", "游戏"]
                }]})))
            }
            1 => {
                assert_eq!(
                    body,
                    json!({"keyword": "Fallback", "filter": {"type": [4], "nsfw": false, "meta_tags": ["3DS"]}})
                );
                Ok(response(json!({"data": []})))
            }
            2 => {
                assert_eq!(
                    body,
                    json!({"keyword": "Fallback", "filter": {"type": [4], "nsfw": false}})
                );
                Ok(response(json!({"data": [
                    {"id": 1342, "name": "Fallback", "meta_tags": ["Android", "PS2", "iOS"]},
                    {"id": 717, "name": "Unknown platform", "meta_tags": ["RPG", "游戏"]}
                ]})))
            }
            _ => panic!("unexpected Bangumi request: {body}"),
        }
    });

    let filtered = runtime.call_search(&ctx, "Filtered").await.unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, "134629");
    assert_eq!(filtered[0].platforms, ["3ds", "switch", "pc"]);

    let fallback = runtime.call_search(&ctx, "Fallback").await.unwrap();
    assert_eq!(fallback.len(), 2);
    assert_eq!(fallback[0].id, "1342");
    assert_eq!(fallback[0].platforms, ["ps2"]);
    assert!(fallback[1].platforms.is_empty());
    assert_eq!(
        matcher::effective_score(
            "Fallback",
            "Fallback",
            &[],
            ctx.platform.as_deref(),
            &fallback[0]
        ),
        (1.0 - 0.32, false)
    );
    assert_eq!(REQUESTS.load(Ordering::Relaxed), 3);
}

fn bangumi_mock(
    method: &str,
    url: &str,
    options: HttpOptions,
) -> Result<HttpResponse, &'static str> {
    assert_eq!(
        options.headers["User-Agent"],
        "Arcadock/0.1 (https://github.com/arcadock)"
    );
    let auth = options.headers.get("Authorization").map(String::as_str);
    let subject = json!({
        "id": 716, "name": "日本語の題名", "name_cn": "中文译名",
        "date": "2008-04-01", "summary": "  简介\n",
        "images": {"large": "https://lain.bgm.tv/large", "common": "https://lain.bgm.tv/common"},
        "meta_tags": ["冒险", "剧情"], "tags": [{"name": "剧情"}, {"name": "单人"}],
        "infobox": [
            {"key": "开发", "value": "Studio"},
            {"key": "开发商", "value": [{"v": "Co-studio"}]},
            {"key": "发行", "value": [{"v": "Publisher A"}, {"v": "Publisher B"}]},
            {"key": "发行商", "value": "Publisher C"}
        ]
    });
    match (method, url) {
        ("POST", "https://api.bgm.tv/v0/search/subjects?limit=10") => {
            assert_eq!(options.headers["Content-Type"], "application/json");
            let body: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
            let mut expected = json!({"keyword": "Game", "filter": {"type": [4]}});
            match auth {
                None => expected["filter"]["nsfw"] = json!(false),
                Some("Bearer valid") => {}
                _ => panic!("unexpected search credentials"),
            }
            assert_eq!(body, expected);
            Ok(response(json!({"data": [subject]})))
        }
        ("GET", "https://api.bgm.tv/v0/subjects/716") => {
            assert!(auth.is_none());
            Ok(response(subject))
        }
        ("GET", "https://api.bgm.tv/v0/subjects/717") => {
            assert!(auth.is_none());
            Ok(response(json!({"id": 717, "name": "Sparse subject"})))
        }
        ("GET", "https://api.bgm.tv/v0/me") => {
            let mut result = response(json!({}));
            match auth {
                Some("Bearer valid") => {}
                Some("Bearer expired") => result.status = 401,
                _ => panic!("expected connectivity test credentials"),
            }
            Ok(result)
        }
        _ => panic!("unexpected Bangumi request: {method} {url}"),
    }
}

#[tokio::test]
async fn bangumi_search_fetch_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("bangumi").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(bangumi_mock);

    ctx.language = "zh-Hans".into();
    let keyword = runtime.call_search(&ctx, "Game").await.unwrap();
    assert_eq!(keyword.len(), 1);
    assert_eq!(keyword[0].id, "716");
    assert_eq!(keyword[0].title, "中文译名");
    assert_eq!(keyword[0].aliases, ["日本語の題名"]);
    assert_eq!(keyword[0].year.as_deref(), Some("2008"));
    assert_eq!(
        keyword[0].thumb_url.as_deref(),
        Some("https://lain.bgm.tv/common")
    );
    assert_eq!(keyword[0].confidence, None);
    ctx.language = "zh-Hant".into();
    for query in ["bgm:716", "bgm=716"] {
        let direct = runtime.call_search(&ctx, query).await.unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].id, "716");
        assert_eq!(direct[0].title, "中文译名");
        assert_eq!(direct[0].confidence, Some(1.0));
    }
    ctx.language = "ja".into();
    ctx.external_ids.insert("bangumi".into(), "716".into());
    let saved = runtime.call_search(&ctx, "Game").await.unwrap();
    assert_eq!(saved[0].title, "日本語の題名");
    assert_eq!(saved[0].aliases, ["中文译名"]);
    assert_eq!(saved[0].confidence, Some(1.0));

    ctx.language = "zh-Hans".into();
    let mut request = all_artwork("716");
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, "716");
    assert_eq!(payload.metadata.title.as_deref(), Some("中文译名"));
    assert_eq!(
        payload.metadata.details.original_title.as_deref(),
        Some("日本語の題名")
    );
    assert_eq!(
        payload.metadata.details.release_date.as_deref(),
        Some("2008-04-01")
    );
    assert_eq!(payload.metadata.summary.as_deref(), Some("简介"));
    assert_eq!(payload.metadata.details.developers, ["Studio", "Co-studio"]);
    assert_eq!(
        payload.metadata.details.publishers,
        ["Publisher A", "Publisher B", "Publisher C"]
    );
    assert_eq!(payload.metadata.tags, ["冒险", "剧情", "单人"]);
    assert_eq!(
        urls(&payload, "cover_p"),
        ["https://lain.bgm.tv/large", "https://lain.bgm.tv/common"]
    );
    assert_eq!(payload.assets.len(), 1);
    request.slots = vec!["hero".into()];
    assert!(runtime
        .call_fetch(&ctx, &request)
        .await
        .unwrap()
        .assets
        .is_empty());

    let sparse = runtime.call_fetch(&ctx, &all_artwork("717")).await.unwrap();
    assert_eq!(sparse.metadata.title.as_deref(), Some("Sparse subject"));
    assert!(sparse.metadata.details.developers.is_empty());
    assert!(sparse.metadata.details.publishers.is_empty());
    assert!(sparse.metadata.tags.is_empty());

    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(status.ok);
    assert_eq!(status.message, "Bangumi 连接正常");
    ctx.external_ids.clear();
    ctx.settings.insert("access_token".into(), json!("valid"));
    ctx.settings.insert("include_nsfw".into(), json!(true));
    assert_eq!(runtime.call_search(&ctx, "Game").await.unwrap().len(), 1);
    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(status.ok);
    assert_eq!(status.message, "Bangumi 连接与 Access Token 校验正常");
    ctx.settings.insert("access_token".into(), json!("expired"));
    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(!status.ok);
    assert_eq!(status.message, "Bangumi Access Token 无效或已过期");
}
