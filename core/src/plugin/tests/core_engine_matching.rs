use super::*;

fn discipline_vndb_mock(options: HttpOptions) -> HttpResponse {
    let request: Value = serde_json::from_str(&options.body.unwrap()).unwrap();
    let rows = [
        json!({"id":"v31935","title":"Discipline","developers":[{"name":"Other"}]}),
        json!({"id":"v1793","title":"Discipline LS","developers":[{"name":"Empress"}]}),
        json!({"id":"v114","title":"Discipline -The Record of a Crusade-","developers":[{"name":"Empress"}]}),
    ];
    let filters = &request["filters"];
    let results = if filters[0] == "search" {
        assert_eq!(filters, &json!(["search", "=", "DISCIPLINE"]));
        rows.to_vec()
    } else {
        assert_eq!(filters[0], "id");
        vec![rows
            .into_iter()
            .find(|row| row["id"] == filters[2])
            .unwrap()]
    };
    response(json!({"results":results}))
}

#[tokio::test]
async fn interactive_search_ranks_with_context_and_keeps_current_bindings_visible() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, config, id) = context_matching_library(
        dir.path(),
        "DISCIPLINE",
        json!({"vndb":"v31935","steam":"9"}),
    )
    .await;
    *manager.mock.lock().unwrap() = Some(|_, url, options| {
        if url == "https://api.vndb.org/kana/vn" {
            return Ok(discipline_vndb_mock(options));
        }
        assert!(url.ends_with("/storesearch/"));
        assert_eq!(options.query["term"], "DISCIPLINE");
        Ok(response(json!({"items":[
            {"type":"app","id":9,"name":"Discipline"},
            {"type":"app","id":8,"name":"Discipline"}
        ]})))
    });
    let result = manager.search_game_all(&id, &config, None).await.unwrap();
    assert!(result.errors.is_empty());
    assert_eq!(result.query, "DISCIPLINE");
    assert_eq!(
        result
            .candidates
            .iter()
            .map(|entry| (entry.candidate.id.as_str(), entry.is_current))
            .collect::<Vec<_>>(),
        [
            ("v114", false),
            ("v1793", false),
            ("v31935", true),
            ("9", true),
            ("8", false)
        ]
    );
    for (entry, expected) in result
        .candidates
        .iter()
        .zip([1.15, 1.0833333333333333, 1.0])
    {
        let (score, _) = effective_score(
            "DISCIPLINE",
            "DISCIPLINE",
            &["Empress".into()],
            None,
            &entry.candidate,
        );
        assert!((score - expected).abs() < 1e-9);
    }
    let single = manager
        .search_game(&id, "vndb", &config, None)
        .await
        .unwrap();
    assert_eq!(single.candidates.len(), 3);
    assert!(single.candidates[0].is_current);
    let explicit = manager
        .search_game(&id, "vndb", &config, Some(" V114 "))
        .await
        .unwrap();
    assert_eq!(explicit.candidates.len(), 1);
    assert_eq!(explicit.candidates[0].candidate.id, "v114");
    assert!(!explicit.candidates[0].is_current);

    let hash = tempfile::tempdir().unwrap();
    let (manager, config, id) = context_matching_library(
        hash.path(),
        "abcdef0123456789abcdef0123456789",
        json!({"vndb":"v114","steam":" "}),
    )
    .await;
    *manager.mock.lock().unwrap() = Some(|_, url, options| {
        assert_eq!(url, "https://api.vndb.org/kana/vn");
        Ok(discipline_vndb_mock(options))
    });
    let result = manager.search_game_all(&id, &config, None).await.unwrap();
    assert!(result.errors.is_empty());
    assert!(result.query.is_empty());
    assert_eq!(result.candidates.len(), 1);
    assert!(result.candidates[0].is_current);
}

#[tokio::test]
async fn auto_scrape_only_uses_prebound_providers_after_a_match() {
    for (ids, mode, count) in [
        (json!({}), ScrapeMode::FillMissing, 1),
        (json!({"steam":" "}), ScrapeMode::FillMissing, 1),
        (json!({"steam":"9"}), ScrapeMode::FillMissing, 2),
        (json!({"steam":"9"}), ScrapeMode::ReplaceAll, 2),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (manager, config, id) = context_matching_library(dir.path(), "DISCIPLINE", ids).await;
        *manager.mock.lock().unwrap() = Some(|_, url, options| {
            if url == "https://api.vndb.org/kana/vn" {
                return Ok(discipline_vndb_mock(options));
            }
            if url.ends_with("/appdetails") {
                assert_eq!(options.query["appids"], "9");
                return Ok(response(json!({"9":{"success":true,"data":{
                    "name":"Other title","short_description":"Supplemental summary"
                }}})));
            }
            assert!(url.starts_with("https://shared.akamai.steamstatic.com/"));
            Ok(HttpResponse {
                status: 200,
                headers: Default::default(),
                body: b"\xff\xd8\xff\xe0JPEG".to_vec(),
            })
        });
        let result = manager
            .auto_scrape_game(&id, &config, None, Some(mode))
            .await
            .unwrap();
        assert_eq!(result.status, AutoScrapeStatus::Succeeded);
        assert!(result.warnings.is_empty());
        assert_eq!(result.applied.len(), count);
        assert_eq!(result.applied[0].1, "v114");
        let game = manager.game(&id).unwrap();
        assert_eq!(game.title, "Discipline -The Record of a Crusade-");
        assert_eq!(game.external_ids["vndb"], "v114");
        if count == 2 {
            assert_eq!(result.applied[1].1, "9");
            assert_eq!(game.external_ids["steam"], "9");
            assert_eq!(game.summary.as_deref(), Some("Supplemental summary"));
        }
    }
}

#[tokio::test]
async fn rom_scraping_passes_source_context_and_prefers_matching_platform() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("0045 - Game (Japan).nsp"), b"123456789").unwrap();
    let data = dir.path().join("data");
    let external = data.join("plugins/fixture");
    fs::create_dir_all(&external).unwrap();
    fs::write(
        external.join("plugin.toml"),
        manifest::tests::MANIFEST
            .replace("id = \"steam\"", "id = \"fixture\"")
            .replace(
                "external_id_key = \"steam\"",
                "external_id_key = \"fixture\"",
            )
            .replace(
                "allowed_hosts",
                "supported_platforms = [\"Switch\"]\nneeds_rom_hash = true\nallowed_hosts",
            ),
    )
    .unwrap();
    fs::write(
        external.join("main.lua"),
        r#"local function assert_rom(ctx)
                assert(ctx.platform == "switch" and ctx.source_kind == "rom")
            end
            return {
                test = function(ctx)
                    assert(ctx.platform == nil and ctx.source_kind == nil and ctx.rom_file == nil)
                    return {ok = true, message = "ok"}
                end,
                search = function(ctx, query)
                    assert_rom(ctx)
                    assert(query == "Game")
                    return {
                        {id = "1", title = "Game", platforms = {"ps2"}},
                        {id = "2", title = "Game", platforms = {"SWITCH"}},
                    }
                end,
                fetch = function(ctx, req)
                    assert_rom(ctx)
                    assert(ctx.rom_file.file_name == "0045 - Game (Japan).nsp")
                    assert(ctx.rom_file.file_size == 9 and ctx.rom_file.crc32 == "CBF43926")
                    assert(req.id == "2")
                    return {external_id = req.id, metadata = {title = "Game"}}
                end,
            }"#,
    )
    .unwrap();
    for (provider, platform) in [("wrong-platform", "3ds"), ("without-hash", "switch")] {
        let plugin_dir = data.join("plugins").join(provider);
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join("plugin.toml"),
            format!(
                "supported_platforms = [\"{platform}\"]\n{}",
                manifest::tests::MANIFEST.replace("steam", provider)
            ),
        )
        .unwrap();
        fs::write(
            plugin_dir.join("main.lua"),
            r#"return {
                search = function(ctx)
                    assert(ctx.rom_file == nil)
                    return {{id = "1", title = "Different Title"}}
                end,
                fetch = function(ctx, req)
                    assert(ctx.rom_file == nil)
                    return {external_id = req.id, metadata = {title = "Game"}}
                end,
            }"#,
        )
        .unwrap();
    }
    let library = LibraryConfig {
        id: "rom".into(),
        name: "ROM".into(),
        slug: None,
        content_type: crate::config::LibraryContentType::Rom,
        platform: Some("switch".into()),
        paths: vec![repo],
        scan: Default::default(),
        scraper: ScraperConfig {
            providers: vec![
                "wrong-platform".into(),
                "without-hash".into(),
                "fixture".into(),
            ],
            ..Default::default()
        },
    };
    let catalog = crate::catalog::scan(std::slice::from_ref(&library), &data);
    assert_eq!(catalog.games.len(), 1);
    let id = catalog.games[0].id.clone();
    let manager = ScraperManager::load(data.clone(), Arc::new(RwLock::new(catalog)))
        .await
        .unwrap();
    manager.seed_test_library(&library);
    let capabilities = manager.plugin_capabilities();
    for (plugin, platforms) in [
        ("fixture", json!(["switch"])),
        ("bangumi", json!([])),
        ("steam", json!([])),
        ("vndb", json!(["pc"])),
        ("dlsite", json!(["pc"])),
        ("getchu", json!(["pc"])),
    ] {
        let capability = capabilities
            .iter()
            .find(|entry| entry["id"] == plugin)
            .unwrap();
        assert_eq!(capability["supported_platforms"], platforms, "{plugin}");
    }
    let config = &library.scraper;
    assert!(manager.test_plugin("fixture", config).await.unwrap().ok);
    let single = manager
        .search_game(&id, "fixture", config, Some("Game"))
        .await
        .unwrap();
    assert_eq!(single.candidates.len(), 2);
    let all = manager
        .search_game_all(&id, config, Some("Game"))
        .await
        .unwrap();
    assert!(all.errors.is_empty());
    assert_eq!(all.candidates[0].candidate.id, "2");
    assert_eq!(all.candidates.len(), 3);

    let single = manager
        .search_game(&id, "wrong-platform", config, Some("Game"))
        .await
        .unwrap();
    assert_eq!(single.candidates.len(), 1);
    let forced = manager
        .auto_scrape_game(&id, config, Some("wrong-platform"), None)
        .await
        .unwrap();
    assert_eq!(forced.warnings.len(), 1);
    assert!(forced.warnings[0].starts_with("wrong-platform search: Different Title"));

    let report = inspect_scrape(&data, &library, 1, true).await.unwrap();
    let item = &report["items"][0];
    assert_eq!(item["status"], "matched", "{item}");
    assert_eq!(item["match"]["external_id"], "2");
    let result = manager
        .auto_scrape_game(&id, config, None, None)
        .await
        .unwrap();
    assert_eq!(
        result.status,
        AutoScrapeStatus::Succeeded,
        "{:?}",
        result.warnings
    );
    assert_eq!(result.applied[0].1, "2");
    assert_eq!(result.warnings.len(), 1);
    assert!(result.warnings[0].starts_with("without-hash search: Different Title"));

    manager
        .apply_game(
            &id,
            "wrong-platform",
            config,
            &FetchRequest::scrape("1".into(), false),
            ScrapeMode::FillMissing,
        )
        .await
        .unwrap();
    let bound_sources = ScraperConfig {
        providers: vec!["wrong-platform".into()],
        ..config.clone()
    };
    let bound = manager
        .auto_scrape_game(&id, &bound_sources, None, None)
        .await
        .unwrap();
    assert_eq!(bound.applied[0].0, "wrong-platform");

    manager
        .apply_game(
            &id,
            "fixture",
            config,
            &FetchRequest::scrape("2".into(), false),
            ScrapeMode::ReplaceAll,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn auto_scrape_and_inspect_agree_on_cross_subtitle_matches() {
    use crate::config::{ScanConfig, ScanMode};

    let folder = "陰陽騎士トワコ Animation";
    let title = "陰陽騎士トワコ～蛇神の淫魔調教～";
    let expected_score = 0.76 + 0.10 * (14.0 / 23.0) + 0.25;
    for ambiguous in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let root = repo.join("GAL").join("Lilith").join(folder);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("game.exe"), b"game").unwrap();
        let data = dir.path().join("data");
        let external = data.join("plugins/vndb");
        fs::create_dir_all(&external).unwrap();
        fs::write(
            external.join("plugin.toml"),
            include_str!("../../../../plugins/vndb/plugin.toml"),
        )
        .unwrap();
        fs::write(
                external.join("main.lua"),
                format!(
                    r#"return {{
                        search = function(_, query)
                            assert(query == "{folder}")
                            local candidates = {{
                                {{id = "v13015", title = "{title}", developers = {{"Black Lilith"}}}},
                            }}
                            if {ambiguous} then
                                candidates[2] = {{id = "v99999", title = "陰陽騎士トワコ～外伝～", developers = {{"Black Lilith"}}}}
                            end
                            return candidates
                        end,
                        fetch = function(_, req)
                            assert(not {ambiguous} and req.id == "v13015")
                            return {{external_id = req.id, metadata = {{title = "{title}"}}}}
                        end,
                    }}"#
                ),
            )
            .unwrap();
        let library = LibraryConfig {
            content_type: Default::default(),
            platform: None,
            slug: None,
            id: "pc".into(),
            name: "PC".into(),
            paths: vec![repo],
            scan: ScanConfig {
                mode: ScanMode::FixedDepth,
                depth: Some(3),
                ..Default::default()
            },
            scraper: ScraperConfig {
                providers: vec!["vndb".into()],
                ..Default::default()
            },
        };
        let id = crate::catalog::compute_item_id(&library.id, &root);
        let catalog = Arc::new(RwLock::new(crate::catalog::scan(
            std::slice::from_ref(&library),
            &data,
        )));
        let manager = ScraperManager::load(data.clone(), catalog).await.unwrap();
        manager.seed_test_library(&library);

        let report = inspect_scrape(&data, &library, 2, true).await.unwrap();
        assert_eq!(report["processed"], 1);
        let item = &report["items"][0];
        assert_eq!(item["category_path"], json!(["GAL", "Lilith"]));
        let candidates = item["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), if ambiguous { 2 } else { 1 });
        for candidate in candidates {
            let score = candidate["score"].as_f64().unwrap();
            assert!((score - expected_score).abs() < 1e-12, "{candidate}");
        }

        let meta = data.join("meta").join(&id).join("meta.json");
        assert!(!meta.try_exists().unwrap());
        let result = manager
            .auto_scrape_game(&id, &library.scraper, None, None)
            .await
            .unwrap();
        if ambiguous {
            assert_eq!(item["status"], "rejected");
            assert_eq!(item["reason"], "ambiguous_match");
            assert!(item["match"].is_null());
            assert_eq!(candidates[0]["external_id"], "v13015");
            assert_eq!(candidates[1]["external_id"], "v99999");
            for candidate in candidates {
                assert_eq!(candidate["rejection"], "ambiguous_match");
                assert_eq!(candidate["accepted"], false);
            }
            assert_eq!(result.status, AutoScrapeStatus::Unmatched);
            assert!(result.applied.is_empty());
            assert!(!meta.try_exists().unwrap());
        } else {
            assert_eq!(item["status"], "matched");
            assert_eq!(item["match"]["external_id"], "v13015");
            assert_eq!(result.status, AutoScrapeStatus::Succeeded);
            assert_eq!(result.applied.len(), 1);
            assert_eq!(result.applied[0].1, "v13015");
            let persisted: Value = serde_json::from_slice(&fs::read(meta).unwrap()).unwrap();
            assert_eq!(persisted["external_ids"]["vndb"], "v13015");
        }
    }
}

#[tokio::test]
async fn custom_manifest_marks_explicit_ids_for_matching() {
    let manifest = PluginManifest::parse(
        &manifest::tests::MANIFEST
            .replace("steam", "virtual")
            .replace(
                "[[settings]]",
                "id_patterns = [{ prefix = \"game\", separators = [\"#\"] }]\n[[settings]]",
            ),
        Some("virtual"),
    )
    .unwrap();
    let runtime = PluginRuntime::new(
        &manifest,
        r#"return {
                search = function() return {{ id = "123", title = "Unrelated Title" }} end,
                fetch = function() end,
            }"#
        .into(),
        &NetworkSettings::default(),
    )
    .unwrap();
    let titles = ["title".into()];
    let explicit = unique_embedded_id("GAME # 123", [&manifest]);
    let queries = provider_queries("virtual", explicit.as_ref(), &titles);
    assert_eq!(queries, [("GAME # 123", Some("123")), ("title", None)]);
    assert!(unique_embedded_id("game#123beta", [&manifest]).is_none());
    let mut scored = Vec::new();
    let matched = search_best(
        "virtual",
        &runtime,
        &PluginContext::default(),
        &queries,
        &[],
        &mut scored,
    )
    .await
    .unwrap();
    assert_eq!(matched, Some(0));
    assert!(scored[0].accepted);
    assert_eq!(scored[0].score, 1.0);
}

#[test]
fn embedded_ids_require_boundaries_lengths_and_global_uniqueness() {
    let manifest = PluginManifest::parse(
        &manifest::tests::MANIFEST.replace(
            "[[settings]]",
            r#"id_patterns = [
                    { prefix = "rj", include_prefix = true, digit_lengths = [6, 8] },
                    { prefix = "vj", include_prefix = true, digit_lengths = [6, 8] }
                ]
                [[settings]]"#,
        ),
        Some("steam"),
    )
    .unwrap();
    let raw = "[rj123456] Game (RJ123456)";
    let explicit = unique_embedded_id(raw, [&manifest]).unwrap();
    assert_eq!(explicit.query, "RJ123456");
    let titles = build_search_queries(raw);
    assert_eq!(
        provider_queries("steam", Some(&explicit), &titles),
        [("RJ123456", Some("RJ123456")), ("Game", None)]
    );
    for query in [
        "XRJ123456",
        "Title_RJ123456",
        "RJ123456_suffix",
        "RJ123456beta",
        "界RJ123456",
        "RJ123456図",
        "RJ１２３４５６",
        "RJ12345",
        "RJ1234567",
        "RJ123456789",
    ] {
        assert!(unique_embedded_id(query, [&manifest]).is_none(), "{query}");
    }
    assert_eq!(
        unique_embedded_id("Title (vJ01234567)", [&manifest])
            .unwrap()
            .query,
        "VJ01234567"
    );
    let ambiguous = "[RJ123456] Game (vj01234567)";
    let titles = build_search_queries(ambiguous);
    let explicit = unique_embedded_id(ambiguous, [&manifest]);
    assert_eq!(
        provider_queries("steam", explicit.as_ref(), &titles),
        [("Game", None)]
    );

    let vndb =
        PluginManifest::parse(include_str!("../../../../plugins/vndb/plugin.toml"), None).unwrap();
    assert!(unique_embedded_id("RJ123456 (v114)", [&manifest, &vndb]).is_none());
}

#[tokio::test]
async fn embedded_ids_drive_auto_interactive_and_inspect_searches() {
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path().join("repo");
    let direct = repo.join("[xj123456] Direct Game");
    let ambiguous = repo.join("[XJ123456] Ambiguous Game (YJ01234567)");
    for root in [&direct, &ambiguous] {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("game.exe"), "game").unwrap();
    }
    let data = fixture.path().join("data");
    let plugin = data.join("plugins/virtual");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.toml"),
        manifest::tests::MANIFEST
            .replace("steam", "virtual")
            .replace(
                "[[settings]]",
                r#"id_patterns = [
                    { prefix = "xj", include_prefix = true, digit_lengths = [6, 8] },
                    { prefix = "yj", include_prefix = true, digit_lengths = [6, 8] }
                ]
                [[settings]]"#,
            ),
    )
    .unwrap();
    fs::write(
        plugin.join("main.lua"),
        r#"return {
                search = function(_, query)
                    if query == "XJ123456" then
                        return {{ id = "XJ123456", title = "Unrelated Title" }}
                    end
                    assert(query == "Ambiguous Game", query)
                    return {{ id = "XJ999999", title = query }}
                end,
                fetch = function(_, request)
                    assert(request.slots[6] == "screenshots")
                    return {external_id = request.id, metadata = {}}
                end,
            }"#,
    )
    .unwrap();
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "pc".into(),
        name: "PC".into(),
        paths: vec![repo],
        scan: crate::config::ScanConfig {
            mode: crate::config::ScanMode::Flat,
            ..Default::default()
        },
        scraper: ScraperConfig {
            providers: vec!["virtual".into()],
            ..Default::default()
        },
    };
    let catalog = Arc::new(RwLock::new(crate::catalog::scan(
        std::slice::from_ref(&library),
        &data,
    )));
    let manager = ScraperManager::load(data.clone(), catalog).await.unwrap();
    manager.seed_test_library(&library);
    let report = inspect_scrape(&data, &library, 10, true).await.unwrap();
    for (root, expected) in [(&direct, "XJ123456"), (&ambiguous, "XJ999999")] {
        let id = crate::catalog::compute_item_id(&library.id, root);
        let inspected = report["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["folder_name"] == root.file_name().unwrap().to_str().unwrap())
            .unwrap();
        assert_eq!(inspected["match"]["external_id"], expected);
        let applied = manager
            .auto_scrape_game(&id, &library.scraper, None, None)
            .await
            .unwrap();
        assert_eq!(applied.status, AutoScrapeStatus::Succeeded);
        assert_eq!(applied.applied[0].1, expected);
    }
    let id = crate::catalog::compute_item_id(&library.id, &ambiguous);
    let query = Some("Identify (xJ123456)");
    for result in [
        manager
            .search_game(&id, "virtual", &library.scraper, query)
            .await
            .unwrap(),
        manager
            .search_game_all(&id, &library.scraper, query)
            .await
            .unwrap(),
    ] {
        assert_eq!(result.query, "XJ123456");
        assert_eq!(result.candidates[0].candidate.id, "XJ123456");
    }
}
