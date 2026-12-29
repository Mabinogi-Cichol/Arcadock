use super::*;

fn gog_mock(method: &str, url: &str, options: HttpOptions) -> Result<HttpResponse, &'static str> {
    assert_eq!(method, "GET");
    let query = options.query;
    match url {
        "https://catalog.gog.com/v1/catalog" => {
            assert_eq!(query["productType"], "in:game,pack");
            match (
                query["query"].as_str().unwrap(),
                query["limit"].as_u64().unwrap(),
            ) {
                ("Witcher", 1) => {
                    assert_eq!(query["locale"], "ja-JP");
                    let mut result = response(json!({}));
                    match query["countryCode"].as_str().unwrap() {
                        "CN" => {}
                        "JP" => result.status = 503,
                        country => panic!("unexpected GOG country: {country}"),
                    }
                    Ok(result)
                }
                ("Witcher" | "the_witcher", 10) => {
                    assert_eq!(query["countryCode"], "CN");
                    assert_eq!(query["locale"], "zh-Hans");
                    Ok(response(json!({"products": [
                        {"id": 1, "title": "Another game", "releaseDate": "2015-05-18",
                         "coverVertical": "//images.gog-statics.com/other"},
                        {"id": 1207658930, "title": "巫师", "slug": "the_witcher_2", "releaseDate": "2012.04.17",
                         "developers": ["Studio"], "publishers": ["Publisher"],
                         "coverVertical": "//images.gog-statics.com/poster",
                         "coverHorizontal": "//images.gog-statics.com/wide"}
                    ]})))
                }
                _ => panic!("unexpected GOG Catalog query: {query:?}"),
            }
        }
        "https://api.gog.com/products/1207658930" => {
            assert_eq!(query["expand"], "description,screenshots");
            match query["locale"].as_str().unwrap() {
                "zh-Hans" => Ok(response(json!({
                    "id": 1207658930, "title": "巫师", "slug": "the_witcher",
                    "description": {"lead": " <p> </p> ", "full": ""},
                    "genres": [{"name": "角色扮演"}, {"name": "角色扮演"}, {"name": "冒险"}],
                    "images": {
                        "background": "//images-1.gog-statics.com/hero",
                        "logo": "//images-2.gog-statics.com/logo",
                        "logo2x": "//images-2.gog-statics.com/logo2x",
                        "icon": "//images-3.gog-statics.com/icon",
                        "sidebarIcon2x": "//images-3.gog-statics.com/sidebar"
                    },
                    "screenshots": (0_u8..18).map(|index| json!({
                        "formatted_images": [
                            {"image_url": ""},
                            {"image_url": format!("//images-4.gog-statics.com/{}", index.saturating_sub(1))}
                        ]
                    })).collect::<Vec<_>>()
                }))),
                "en-US" => Ok(response(json!({
                    "id": 1207658930, "title": "The Witcher",
                    "description": {"full": "  <p>A <b>monster hunter</b>.</p>  "}
                }))),
                language => panic!("unexpected GOG product locale: {language}"),
            }
        }
        _ => panic!("unexpected GOG URL: {url}"),
    }
}

#[tokio::test]
async fn gog_search_fetch_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("gog").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(gog_mock);
    ctx.language = "zh-Hans".into();
    let results = runtime.call_search(&ctx, "Witcher").await.unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].year.as_deref(), Some("2015"));
    let game = &results[1];
    assert_eq!(game.id, "1207658930");
    assert_eq!(game.title, "巫师");
    assert_eq!(game.aliases, ["the witcher 2"]);
    assert_eq!(game.year.as_deref(), Some("2012"));
    assert_eq!(game.developers, ["Studio"]);
    assert_eq!(game.publishers, ["Publisher"]);
    assert_eq!(
        game.thumb_url.as_deref(),
        Some("https://images.gog-statics.com/poster")
    );

    for query in ["gog:1207658930", "gog=1207658930", "Witcher"] {
        if query == "Witcher" {
            ctx.external_ids.insert("gog".into(), game.id.clone());
        }
        let results = runtime.call_search(&ctx, query).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, game.id);
        assert_eq!(results[0].title, "巫师");
        assert_eq!(
            results[0].thumb_url.as_deref(),
            Some("https://images-3.gog-statics.com/icon")
        );
        assert_eq!(results[0].confidence, Some(1.0));
    }

    ctx.fallback_language = Some("en".into());
    let mut request = all_artwork(&game.id);
    request.slots.push("screenshots".into());
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, game.id);
    assert_eq!(payload.metadata.title.as_deref(), Some("巫师"));
    assert_eq!(
        payload.metadata.summary.as_deref(),
        Some("A monster hunter.")
    );
    assert_eq!(
        payload.metadata.details.release_date.as_deref(),
        Some("2012-04-17")
    );
    assert_eq!(payload.metadata.details.developers, ["Studio"]);
    assert_eq!(payload.metadata.details.publishers, ["Publisher"]);
    assert_eq!(payload.metadata.tags, ["角色扮演", "冒险"]);
    for (slot, url) in [
        ("cover_p", "https://images.gog-statics.com/poster"),
        ("cover_wide", "https://images.gog-statics.com/wide"),
        ("hero", "https://images-1.gog-statics.com/hero"),
        ("logo", "https://images-2.gog-statics.com/logo2x"),
        ("icon", "https://images-3.gog-statics.com/icon"),
    ] {
        assert_eq!(urls(&payload, slot), [url]);
    }
    assert_eq!(payload.assets.len(), 6);
    assert_eq!(
        urls(&payload, "screenshots"),
        (0..16)
            .map(|index| format!("https://images-4.gog-statics.com/{index}"))
            .collect::<Vec<_>>()
    );
    request.slots = vec!["hero".into()];
    assert_eq!(
        runtime
            .call_fetch(&ctx, &request)
            .await
            .unwrap()
            .assets
            .len(),
        1
    );
    request.want_artwork = false;
    assert!(runtime
        .call_fetch(&ctx, &request)
        .await
        .unwrap()
        .assets
        .is_empty());
    request.id = "invalid".into();
    assert!(runtime.call_fetch(&ctx, &request).await.is_err());

    ctx.language = "ja".into();
    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(status.ok);
    assert_eq!(status.message, "GOG Catalog 连接正常");
    ctx.settings.insert("country_code".into(), json!("JP"));
    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(!status.ok);
    assert_eq!(status.message, "GOG Catalog HTTP 503");
}
