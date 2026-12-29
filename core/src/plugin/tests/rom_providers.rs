use super::*;

const LIBRETRO_GBA: &str = "https://thumbnails.libretro.com/Nintendo%20-%20Game%20Boy%20Advance";
const LIBRETRO_MINISH_USA: &str =
    "Legend%20of%20Zelda%2C%20The%20-%20The%20Minish%20Cap%20%28USA%29.png";

fn libretro_mock(
    method: &str,
    url: &str,
    _options: HttpOptions,
) -> Result<HttpResponse, &'static str> {
    assert_eq!(method, "GET");
    assert_eq!(url, format!("{LIBRETRO_GBA}/Named_Boxarts/"));
    let mut index = format!(
        r#"<a href="{LIBRETRO_MINISH_USA}">Legend of Zelda, The - The Minish Cap (USA).png</a>"#
    );
    for region in [
        "Europe",
        "Japan",
        "Taiwan",
        "China",
        "World",
        "Hong%20Kong",
        "Asia",
    ] {
        index.push_str(&format!(
                r#"<a href="Legend%20of%20Zelda%2C%20The%20-%20The%20Minish%20Cap%20%28{region}%29%20%5BRev%201%5D.png">game</a>"#
            ));
    }
    index.push_str(
        r#"
<a href="Minish%20Cap%20%28Europe%29.png">exact</a>
<a href="Minish%20Caps%20%28China%29.png">substring</a>
<a href="Minish%20Capsule%20%28Europe%29.png">lower-ranked substring</a>
<a href="https://thumbnails.libretro.com/Minish%20Cap.png">absolute</a>
<a href="//thumbnails.libretro.com/Minish%20Cap.png">protocol relative</a>
<a href="subdir/Minish%20Cap.png">subdirectory</a>
<a href="subdir%2fMinish%20Cap.png">encoded subdirectory</a>
<a href="Minish%20Cap.png/">directory</a>
<a href="Minish%20Cap.jpg">other extension</a>
<a href="%E5%A1%9E%E7%88%BE%E9%81%94%20&amp;%20%E5%B8%BD%E5%AD%90%20%5BTaiwan%5D.png">中文</a>
"#,
    );
    Ok(HttpResponse {
        status: 200,
        headers: Default::default(),
        body: index.into_bytes(),
    })
}

#[tokio::test]
async fn hasheous_search_fetch_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("hasheous").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    ctx.platform = Some("nes".into());
    runtime.http.mock = Some(|_, url, _| panic!("unexpected HTTP request: {url}"));
    for query in [
        "Super Mario Bros.",
        "crc:1234567",
        "crc:123456789",
        "crc:1234567g",
    ] {
        assert!(runtime.call_search(&ctx, query).await.unwrap().is_empty());
    }

    runtime.http.mock = Some(|method, url, _| {
        assert_eq!(method, "GET");
        let (status, body) = match url {
            "https://hasheous.org/api/v1/Lookup/ByHash/crc/D445F698?returnAllSources=true" => (
                200,
                json!({
                    "id": 42,
                    "name": "Super Mario Bros.",
                    "publisher": { "name": "Nintendo" },
                    "attributes": [
                        { "attributeName": "AIDescription", "value": "# Overview\nA **classic** platformer.\n## Gameplay\nPlay as *Mario*." },
                        { "attributeName": "Logo", "value": "518097" }
                    ]
                }),
            ),
            "https://hasheous.org/api/v1/Lookup/ByHash/crc/00000000?returnAllSources=true" => {
                (404, json!({ "name": "Not found" }))
            }
            "https://hasheous.org/api/v1/Healthcheck" => (200, json!(null)),
            _ => panic!("unexpected HTTP request: {url}"),
        };
        Ok(HttpResponse {
            status,
            headers: Default::default(),
            body: body.to_string().into_bytes(),
        })
    });
    ctx.rom_file = Some(runtime::RomFileHint {
        file_name: "Super Mario Bros.nes".into(),
        file_size: 40976,
        crc32: "d445f698".into(),
    });
    let candidates = runtime
        .call_search(&ctx, "Super Mario Bros.")
        .await
        .unwrap();
    let logo = "https://hasheous.org/api/v1/images/518097";
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, "D445F698");
    assert_eq!(candidates[0].title, "Super Mario Bros.");
    assert_eq!(candidates[0].confidence, Some(1.0));
    assert_eq!(candidates[0].thumb_url.as_deref(), Some(logo));

    ctx.external_ids
        .insert("hasheous".into(), "00000000".into());
    assert!(runtime.call_search(&ctx, "Mario").await.unwrap().is_empty());
    let candidates = runtime.call_search(&ctx, "crc = d445f698").await.unwrap();
    assert_eq!(candidates[0].id, "D445F698");

    let mut request = FetchRequest::scrape("d445f698".into(), true);
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, "D445F698");
    assert_eq!(payload.metadata.title.as_deref(), Some("Super Mario Bros."));
    assert_eq!(
        payload.metadata.summary.as_deref(),
        Some("Overview\nA classic platformer.\nGameplay\nPlay as Mario.")
    );
    assert_eq!(payload.metadata.details.publishers, ["Nintendo"]);
    assert_eq!(payload.assets.len(), 2);
    assert_eq!(urls(&payload, "cover_p"), [logo]);
    assert_eq!(urls(&payload, "logo"), [logo]);
    request.slots = vec!["logo".into()];
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.assets.len(), 1);
    assert_eq!(urls(&payload, "logo"), [logo]);
    request.want_artwork = false;
    assert!(runtime
        .call_fetch(&ctx, &request)
        .await
        .unwrap()
        .assets
        .is_empty());

    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(status.ok);
    assert_eq!(status.message, "Hasheous 服务连接正常");
}

#[tokio::test]
async fn libretro_search_fetch_and_connectivity() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let plugin = registry.plugin("libretro").unwrap();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            plugin,
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(libretro_mock);
    ctx.platform = Some("gba".into());
    assert_eq!(ctx.settings["region_priority"], "auto");

    for (language, priority, first) in [
        ("zh-Hans", "auto", "China"),
        ("zh-Hant", "auto", "China"),
        ("ja", "auto", "Japan"),
        ("en", "auto", "USA"),
        ("en", "zh", "China"),
        ("en", "jp", "Japan"),
        ("zh-Hant", "us", "USA"),
        ("ja", "eu", "Europe"),
    ] {
        ctx.language = language.into();
        ctx.settings
            .insert("region_priority".into(), json!(priority));
        let results = runtime
            .call_search(&ctx, "The Legend of Zelda Minish Cap")
            .await
            .unwrap();
        assert_eq!(results.len(), 8);
        assert_eq!(results[0].subtitle.as_deref(), Some(first));
        assert_eq!(results[0].title, "Legend of Zelda, The - The Minish Cap");
    }

    ctx.settings.insert("region_priority".into(), json!("zh"));
    let results = runtime.call_search(&ctx, "Minish Cap").await.unwrap();
    assert_eq!(results.len(), 10);
    assert_eq!(results[0].title, "Minish Cap");
    let regions: Vec<_> = results[1..9]
        .iter()
        .map(|game| game.subtitle.as_deref().unwrap())
        .collect();
    assert_eq!(
        regions,
        [
            "China",
            "Taiwan",
            "Hong Kong",
            "Asia",
            "Japan",
            "USA",
            "World",
            "Europe"
        ]
    );
    assert_eq!(results[9].title, "Minish Caps");
    let game = &results[6];
    let cover = format!("{LIBRETRO_GBA}/Named_Boxarts/{LIBRETRO_MINISH_USA}");
    assert_eq!(game.id, format!("gba|{LIBRETRO_MINISH_USA}"));
    assert_eq!(game.thumb_url.as_deref(), Some(cover.as_str()));
    assert_eq!(game.platforms, ["gba"]);

    let localized = runtime.call_search(&ctx, "塞爾達 帽子").await.unwrap();
    assert_eq!(localized.len(), 1);
    assert_eq!(localized[0].title, "塞爾達 & 帽子");
    assert_eq!(localized[0].subtitle.as_deref(), Some("Taiwan"));
    assert!(localized[0].id.contains("%20&%20"));
    assert!(runtime
        .call_search(&ctx, "unmatched")
        .await
        .unwrap()
        .is_empty());

    let mut request = FetchRequest::scrape(game.id.clone(), true);
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.external_id, game.id);
    assert_eq!(payload.metadata.title.as_deref(), Some(game.title.as_str()));
    assert_eq!(payload.assets.len(), 2);
    assert_eq!(urls(&payload, "cover_p"), [cover]);
    assert_eq!(
        urls(&payload, "screenshots"),
        ["Named_Snaps", "Named_Titles"]
            .map(|folder| format!("{LIBRETRO_GBA}/{folder}/{LIBRETRO_MINISH_USA}"))
    );
    request.slots = vec!["screenshots".into()];
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    assert_eq!(payload.assets.len(), 1);
    assert!(payload.assets.contains_key("screenshots"));
    request.want_artwork = false;
    assert!(runtime
        .call_fetch(&ctx, &request)
        .await
        .unwrap()
        .assets
        .is_empty());

    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(status.ok);
    assert_eq!(status.message, "Libretro Thumbnails 连接正常");
    runtime.http.mock = Some(|method, url, _| {
        let mut response = libretro_mock(method, url, HttpOptions::default())?;
        response.status = 503;
        Ok(response)
    });
    let status = runtime.call_test(&ctx).await.unwrap();
    assert!(!status.ok);
    assert_eq!(status.message, "Libretro Thumbnails HTTP 503");
}

#[tokio::test]
async fn libretro_rejects_invalid_platforms_and_filenames_without_http() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), manager_catalog())
        .await
        .unwrap();
    let registry = manager.registry();
    let (mut runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("libretro").unwrap(),
            &ScraperConfig::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    runtime.http.mock = Some(|_, _, _| panic!("invalid input reached Libretro CDN"));
    for platform in [
        None,
        Some("pc"),
        Some("dos"),
        Some("switch"),
        Some("unknown"),
    ] {
        ctx.platform = platform.map(str::to_owned);
        assert!(runtime
            .call_search(&ctx, "Minish Cap")
            .await
            .unwrap()
            .is_empty());
    }
    for id in [
        "missing-separator.png",
        "unknown|game.png",
        "gba|game.jpg",
        "gba|../game.png",
        r"gba|subdir\game.png",
        "gba|%2E%2E.png",
        "gba|subdir%2Fgame.png",
        "gba|subdir%5Cgame.png",
        "gba|game%zz.png",
        "gba|game?query.png",
    ] {
        let request = FetchRequest::scrape(id.into(), true);
        assert!(runtime.call_fetch(&ctx, &request).await.is_err(), "{id}");
    }
}
