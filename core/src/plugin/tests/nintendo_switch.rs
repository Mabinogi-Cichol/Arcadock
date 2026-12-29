use super::*;

fn nintendo_switch_mock(
    method: &str,
    url: &str,
    options: HttpOptions,
) -> Result<HttpResponse, &'static str> {
    assert_eq!(method, "GET");
    let body = match url {
        "https://raw.githubusercontent.com/blawar/titledb/master/CN.zh.json" => json!({
            "70010000026376": {
                "id": "0100EB40103EA000", "nsuId": 70010000026376u64,
                "name": "Switch 游戏", "description": "国行简介",
                "publisher": "国行发行", "developer": "国行开发",
                "category": ["其他"], "releaseDate": 20201104,
                "bannerUrl": "https://img-eshop.cdn.nintendo.net/i/banner.jpg",
                "iconUrl": "https://img-eshop.cdn.nintendo.net/i/icon.jpg",
                "screenshots": (0..18).map(|i| format!(
                    "https://img-eshop.cdn.nintendo.net/i/{i}.jpg"
                )).collect::<Vec<_>>()
            }
        }),
        "https://www.nintendo.com/hk/data/json/switch_software.json" => json!([
            {
                "title": "Switch 遊戲", "title_sc": "Switch 游戏",
                "maker_publisher": "任天堂", "release_date": "2022.6.24",
                "category": "動作", "category_sc": "动作",
                "link": "https://store.nintendo.com.hk/70010000050752",
                "thumb_img": "70010000050752.jpeg", "thumb_img_sc": "switch-sc.jpeg"
            },
            {
                "title": "Switch 重複",
                "link": "https://store.nintendo.com.hk/70010000026376?lang=zh"
            },
            { "title": "Switch 無識別碼" }
        ]),
        "https://search.nintendo.jp/nintendo_soft/search.json" => {
            assert_eq!(options.query["opt_hard"], "1_HAC");
            let query = options.query["q"].as_str().unwrap();
            if query == "zelda" {
                assert_eq!(options.query["limit"], 1);
                return Ok(response(json!({})));
            }
            assert_eq!(options.query["limit"], 10);
            if query == "游戏" {
                return Err("fixture transport failure");
            }
            assert!(matches!(query, "Switch" | "70010000084617"));
            json!({
                "result": { "items": [{
                    "id": "70010000084617", "title": "スイッチ",
                    "maker": "任天堂", "pdate": "2024-06-21 15:00:00",
                    "genre": ["アクション"], "text": "日本語の紹介", "iurl": "jp-cover"
                }] }
            })
        }
        _ => panic!("unexpected Nintendo Switch URL: {url}"),
    };
    Ok(response(body))
}

#[tokio::test]
async fn nintendo_switch_search_fetch_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("nintendo-switch").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(nintendo_switch_mock);
    ctx.language = "zh-Hans".into();
    let results = runtime.call_search(&ctx, "0100eb40103ea000").await.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].id, "cn:70010000026376");
    assert_eq!(results[0].confidence, Some(1.0));

    let nsuid_results = runtime
        .call_search(&ctx, "nsuid:70010000026376")
        .await
        .unwrap();
    assert_eq!(nsuid_results.len(), 1);
    assert_eq!(nsuid_results[0].id, "70010000026376");
    assert_eq!(nsuid_results[0].confidence, Some(1.0));
    let bare_payload = runtime
        .call_fetch(&ctx, &all_artwork(&nsuid_results[0].id))
        .await
        .unwrap();
    assert_eq!(bare_payload.external_id, "cn:70010000026376");

    let mut request = all_artwork(&results[0].id);
    request.slots.push("screenshots".into());
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, "cn:70010000026376");
    assert_eq!(payload.metadata.summary.as_deref(), Some("国行简介"));
    assert_eq!(
        payload.metadata.details.release_date.as_deref(),
        Some("2020-11-04")
    );
    assert_eq!(payload.metadata.details.developers, ["国行开发"]);
    assert_eq!(payload.metadata.details.publishers, ["国行发行"]);
    assert_eq!(payload.metadata.tags, ["其他"]);
    for slot in ["cover_wide", "hero"] {
        assert_eq!(
            urls(&payload, slot),
            ["https://img-eshop.cdn.nintendo.net/i/banner.jpg"]
        );
    }
    for slot in ["cover_p", "icon"] {
        assert_eq!(
            urls(&payload, slot),
            ["https://img-eshop.cdn.nintendo.net/i/icon.jpg"]
        );
    }
    assert_eq!(
        urls(&payload, "screenshots"),
        (0..16)
            .map(|index| format!("https://img-eshop.cdn.nintendo.net/i/{index}.jpg"))
            .collect::<Vec<_>>()
    );

    let results = runtime.call_search(&ctx, "游戏").await.unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].id, "cn:70010000026376");
    assert_eq!(results[1].id, "hk:70010000050752");
    assert_eq!(results[1].title, "Switch 游戏");
    assert_eq!(
        results[1].thumb_url.as_deref(),
        Some("https://www.nintendo.com/hk/switch/img/switch-sc.jpeg")
    );

    ctx.language = "zh-Hant".into();
    let results = runtime.call_search(&ctx, "Switch").await.unwrap();
    assert_eq!(
        results
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        [
            "hk:70010000050752",
            "hk:70010000026376",
            "jp:70010000084617"
        ]
    );
    assert_eq!(results[0].title, "Switch 遊戲");
    assert_eq!(results[0].year.as_deref(), Some("2022"));
    for query in ["nsuid:70010000050752", "nsuid=70010000050752"] {
        let direct = runtime.call_search(&ctx, query).await.unwrap();
        assert_eq!(direct[0].id, "70010000050752");
        assert_eq!(direct[0].confidence, Some(1.0));
    }
    request.id = "70010000050752".into();
    request.slots = vec!["cover_p".into()];
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, results[0].id);
    assert_eq!(payload.metadata.title.as_deref(), Some("Switch 遊戲"));
    assert_eq!(
        payload.metadata.details.release_date.as_deref(),
        Some("2022-06-24")
    );
    assert_eq!(payload.metadata.tags, ["動作"]);
    assert_eq!(payload.assets.len(), 1);
    assert_eq!(
        urls(&payload, "cover_p"),
        ["https://www.nintendo.com/hk/switch/img/70010000050752.jpeg"]
    );

    ctx.language = "ja".into();
    let results = runtime.call_search(&ctx, "Switch").await.unwrap();
    assert_eq!(results[0].id, "jp:70010000084617");
    assert_eq!(results[0].title, "スイッチ");
    let cover = "https://img-eshop.cdn.nintendo.net/i/jp-cover.jpg";
    assert_eq!(results[0].thumb_url.as_deref(), Some(cover));
    ctx.settings.insert("region".into(), json!("cn"));
    let overridden = runtime.call_search(&ctx, "Switch").await.unwrap();
    assert_eq!(overridden[0].id, "cn:70010000026376");

    ctx.external_ids
        .insert("nintendo_switch".into(), results[0].id.clone());
    let direct = runtime.call_search(&ctx, "Folder").await.unwrap();
    assert_eq!(direct[0].id, results[0].id);
    assert_eq!(direct[0].confidence, Some(1.0));
    request.id = results[0].id.clone();
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.metadata.summary.as_deref(), Some("日本語の紹介"));
    assert_eq!(
        payload.metadata.details.release_date.as_deref(),
        Some("2024-06-21")
    );
    assert_eq!(payload.metadata.details.publishers, ["任天堂"]);
    assert_eq!(payload.metadata.tags, ["アクション"]);
    assert_eq!(urls(&payload, "cover_p"), [cover]);
    request.want_artwork = false;
    assert!(runtime
        .call_fetch(&ctx, &request)
        .await
        .unwrap()
        .assets
        .is_empty());

    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(status.ok);
    assert_eq!(status.message, "Switch 官方搜索接口连接正常");
    runtime.http.mock = Some(|method, url, options| {
        let mut result = nintendo_switch_mock(method, url, options)?;
        result.status = 503;
        Ok(result)
    });
    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(!status.ok);
    assert_eq!(status.message, "Switch 官方搜索 HTTP 503");
}
