use super::*;

pub(super) async fn dlsite_invocation(
    mock: http::MockTransport,
) -> (runtime::PluginRuntime, PluginContext) {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, ctx) = manager
        .invocation(
            &registry,
            registry.plugin("dlsite").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(mock);
    (runtime, ctx)
}

pub(super) fn dlsite_response(method: &str, options: HttpOptions, body: Value) -> HttpResponse {
    assert_eq!(method, "GET");
    assert_eq!(options.headers["Cookie"], "adultchecked=1");
    assert!(!options.headers["User-Agent"].is_empty());
    assert!(!options.headers.contains_key("Referer"));
    HttpResponse {
        status: 200,
        headers: Default::default(),
        body: serde_json::to_vec(&body).unwrap(),
    }
}

#[tokio::test]
async fn dlsite_product_maps_ids_locales_metadata_and_requested_artwork() {
    let (runtime, mut ctx) = dlsite_invocation(|method, url, options| {
        let (id, locale) = url
            .strip_prefix("https://www.dlsite.com/maniax/api/=/product.json?workno=")
            .unwrap()
            .split_once("&locale=")
            .unwrap();
        let title = match locale {
            "zh_CN" => "简体标题",
            "zh_TW" => "繁體標題",
            "en_US" => "English title",
            "ja_JP" => "日本語の題名",
            _ => panic!("unexpected locale {locale}"),
        };
        let (site, category) = match id {
            "RJ000001" | "RJ00000001" => ("maniax", "doujin"),
            "VJ000001" | "VJ00000001" => ("soft", "pc"),
            "RJ000002" => ("books", "doujin"),
            "VJ000002" => ("soft", "books"),
            "RJ000003" => return Ok(dlsite_response(method, options, json!([]))),
            _ => panic!("unexpected ID {id}"),
        };
        let row = json!([{
            "workno": id,
            "site_id": site,
            "work_category": category,
            "work_type": "ADV",
            "work_name": title,
            "maker_name": "サークル",
            "regist_date": "2026-12-20 00:00:00",
            "intro_s": if id == "RJ00000001" { "<p> 概要 &amp; 紹介 </p>" } else { "" },
            "intro": if id.starts_with("VJ") { "" } else { "<b>次の紹介</b>" },
            "introductions": "<p>別の紹介</p>",
            "genres": [{"name": "ADV"}, {"name": "ADV"}, {"name": "RPG"}],
            "image_main": {"url": "//img.dlsite.jp/cover.jpg"},
            "image_samples": [
                {"url": "//img.dlsite.jp/sample1.jpg"},
                {"url": "https://img.dlsite.jp/sample2.jpg"}
            ]
        }]);
        Ok(dlsite_response(method, options, row))
    })
    .await;

    for (language, expected) in [
        ("zh-CN", "简体标题"),
        ("zh_CN", "简体标题"),
        ("zh-Hans", "简体标题"),
        ("zh-TW", "繁體標題"),
        ("zh_TW", "繁體標題"),
        ("zh-Hant", "繁體標題"),
        ("en", "English title"),
        ("en-US", "English title"),
        ("ja", "日本語の題名"),
        ("ja-JP", "日本語の題名"),
    ] {
        ctx.languages = vec!["ko".into(), language.into(), "en-US".into()];
        for id in ["rj000001", "rj00000001", "vj000001", "vj00000001"] {
            let candidates = runtime.call_search(&ctx, id).await.unwrap();
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].id, id.to_ascii_uppercase());
            assert_eq!(candidates[0].title, expected);
            assert_eq!(candidates[0].confidence, Some(1.0));
        }
    }

    ctx.languages = vec!["zh-Hans".into(), "en-US".into()];
    let mut request = FetchRequest::scrape("rj00000001".into(), true);
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, "RJ00000001");
    assert_eq!(payload.metadata.title.as_deref(), Some("简体标题"));
    assert_eq!(
        payload.metadata.details.original_title.as_deref(),
        Some("日本語の題名")
    );
    assert_eq!(payload.metadata.details.developers, ["サークル"]);
    assert_eq!(
        payload.metadata.details.release_date.as_deref(),
        Some("2026-12-20")
    );
    assert_eq!(payload.metadata.summary.as_deref(), Some("概要 & 紹介"));
    assert_eq!(payload.metadata.tags, ["ADV", "RPG"]);
    assert_eq!(
        urls(&payload, "cover_wide"),
        ["https://img.dlsite.jp/cover.jpg"]
    );
    assert_eq!(urls(&payload, "cover_p"), urls(&payload, "cover_wide"));
    assert_eq!(
        urls(&payload, "screenshots"),
        [
            "https://img.dlsite.jp/sample1.jpg",
            "https://img.dlsite.jp/sample2.jpg"
        ]
    );
    assert!(!payload.assets.contains_key("hero"));

    request.slots = vec!["screenshots".into(), "hero".into()];
    assert_eq!(
        runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .keys()
            .collect::<Vec<_>>(),
        ["screenshots"]
    );
    request.want_artwork = false;
    for (id, summary) in [("RJ000001", "次の紹介"), ("VJ000001", "別の紹介")] {
        request.id = id.into();
        let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
        assert_eq!(payload.metadata.summary.as_deref(), Some(summary));
        assert!(payload.assets.is_empty());
    }

    for id in ["BJ000001", "RJ000002", "VJ000002", "RJ000003"] {
        assert!(runtime.call_search(&ctx, id).await.unwrap().is_empty());
        request.id = id.into();
        let error = runtime.call_fetch(&ctx, &request).await.unwrap_err();
        assert!(error.contains(if id.starts_with("BJ") {
            "无效的 DLsite ID"
        } else {
            "DLsite 未找到该 ID"
        }));
    }
    for id in ["RJ12345", "VJ1234567", "RJ123456789", "RJ１２３４５６"] {
        request.id = id.into();
        assert!(runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap_err()
            .contains("无效的 DLsite ID"));
    }
}

#[tokio::test]
async fn dlsite_search_reads_cards_and_respects_section_scope() {
    let (mut runtime, mut ctx) = dlsite_invocation(|method, url, options| {
        let path = url.strip_prefix("https://www.dlsite.com/").unwrap();
        if path == "home/fsr/ajax/=/language/jp/work_type_category/game/keyword/RPG" {
            return Ok(dlsite_response(
                method,
                options,
                json!({"search_result": "", "page_info": {}}),
            ));
        }
        let (section, route) = path.split_once('/').unwrap();
        let (category, id) = match section {
            "maniax" => ("/work_type_category/game", "RJ01799631"),
            "home" => ("/work_type_category/game", "RJ000001"),
            "pro" => ("", "VJ00000001"),
            "soft" => ("", "VJ000001"),
            _ => panic!("unexpected section {section}"),
        };
        assert_eq!(
            route,
            format!("fsr/ajax/=/language/jp{category}/keyword/%E9%9B%AA%20%2F%25~")
        );
        let card = |id, title, section| {
            format!(
                r#"<li class="search_result" data-list_item_product_id="{id}" data-type="game">
                  <a link="https://www.dlsite.com/{section}/work/=/product_id/{id}.html">
                    <img :thumb-candidates="['//img.dlsite.jp/thumb.jpg']" alt="{title}">
                  </a>
                </li>"#
            )
        };
        let title = if section == "maniax" {
            "雪 &amp; 月 [社団]"
        } else {
            "別題"
        };
        let html = format!(
            "{}{}{}{}",
            card(id, title, section),
            card("RJ01799631", "重複", section),
            card("BJ000001", "電子書籍", section),
            card("RJ000002", "電子書籍", "books"),
        );
        Ok(dlsite_response(
            method,
            options,
            json!({
                "search_result": html,
                "page_info": {"page": 1}
            }),
        ))
    })
    .await;
    assert_eq!(ctx.settings["sections"], "all");
    for (scope, ids) in [
        (
            "all",
            &["RJ01799631", "RJ000001", "VJ00000001", "VJ000001"][..],
        ),
        ("all_ages", &["RJ000001", "RJ01799631", "VJ000001"][..]),
        ("r18", &["RJ01799631", "VJ00000001"][..]),
    ] {
        ctx.settings.insert("sections".into(), json!(scope));
        let results = runtime.call_search(&ctx, "雪 /%~").await.unwrap();
        assert_eq!(
            results
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ids
        );
        if scope != "all_ages" {
            assert_eq!(results[0].title, "雪 & 月");
            assert_eq!(results[0].developers, ["社団"]);
            assert_eq!(
                results[0].thumb_url.as_deref(),
                Some("https://img.dlsite.jp/thumb.jpg")
            );
        }
        assert!(results[1].developers.is_empty());
    }
    assert!(runtime.call_test(&ctx).await.unwrap().ok);
    runtime.http.mock = Some(|_, _, _| Err("mock connection failure"));
    assert!(!runtime.call_test(&ctx).await.unwrap().ok);
}
