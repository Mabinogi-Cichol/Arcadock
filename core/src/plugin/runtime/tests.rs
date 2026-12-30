use super::*;

#[test]
fn lua_candidate_and_metadata_arrays_accept_empty_tables_and_null() {
    let lua = mlua::Lua::new();
    lua.globals().set("null", lua.null()).unwrap();

    for (input, expected) in [
        ("{}", &[][..]),
        ("nil", &[]),
        ("null", &[]),
        ("{'one', 'two'}", &["one", "two"]),
    ] {
        let value: Value = lua
            .load(format!("return {{id = '1', title = 'Game', platforms = {input}, aliases = {input}, developers = {input}, publishers = {input}, tags = {input}}}"))
            .eval()
            .unwrap();
        let candidate: SearchCandidate = lua.from_value(value.clone()).unwrap();
        for field in [
            candidate.platforms,
            candidate.aliases,
            candidate.developers,
            candidate.publishers,
        ] {
            assert_eq!(field, expected, "input {input}");
        }
        let metadata: ScrapeMetadata = lua.from_value(value).unwrap();
        for field in [
            metadata.tags,
            metadata.details.developers,
            metadata.details.publishers,
        ] {
            assert_eq!(field, expected, "input {input}");
        }
    }
}

#[test]
fn lua_candidate_and_metadata_arrays_reject_nonempty_maps() {
    let lua = mlua::Lua::new();
    for field in ["platforms", "aliases", "developers", "publishers", "tags"] {
        let value: Value = lua
            .load(format!(
                "return {{id = '1', title = 'Game', {field} = {{foo = 'bar'}}}}"
            ))
            .eval()
            .unwrap();
        if field != "tags" {
            let error = lua
                .from_value::<SearchCandidate>(value.clone())
                .unwrap_err();
            assert!(
                error.to_string().contains("invalid type: map"),
                "{field}: {error}"
            );
        }
        if matches!(field, "tags" | "developers" | "publishers") {
            let error = lua.from_value::<ScrapeMetadata>(value).unwrap_err();
            assert!(
                error.to_string().contains("invalid type: map"),
                "{field}: {error}"
            );
        }
    }
}

#[test]
fn lua_asset_slots_accept_empty_tables_and_null_but_reject_nonempty_maps() {
    let lua = mlua::Lua::new();
    lua.globals().set("null", lua.null()).unwrap();
    for input in ["{}", "null"] {
        let value = lua
            .load(format!(
                "return {{external_id = '1', assets = {{screenshots = {input}}}}}"
            ))
            .eval()
            .unwrap();
        let payload: ScrapePayload = lua.from_value(value).unwrap();
        assert!(
            matches!(&payload.assets["screenshots"], AssetUrls::Multiple(urls) if urls.is_empty())
        );
    }
    let value = lua
        .load("return {external_id = '1', assets = {screenshots = {foo = 'bar'}}}")
        .eval()
        .unwrap();
    assert!(lua.from_value::<ScrapePayload>(value).is_err());
}

#[tokio::test]
async fn hook_errors_retain_provider_stage_and_status_without_credentials() {
    let manifest =
        PluginManifest::parse(include_str!("../../../../plugins/steam/plugin.toml"), None).unwrap();
    let mut runtime = PluginRuntime::new(
            &manifest,
            r#"return { search = function(ctx)
                arcadock.http.get("https://store.steampowered.com/search")
                error(ctx.settings.steamgriddb_api_key .. " proxy-secret https://example.com/?token=query-secret")
            end }"#.into(),
            &NetworkSettings { proxy_url: "http://user:proxy-secret@example.com".into(), ..Default::default() },
        ).unwrap();
    runtime.http.mock = Some(|_, _, _| {
        Ok(super::super::http::HttpResponse {
            status: 401,
            headers: Default::default(),
            body: Vec::new(),
        })
    });
    let ctx = PluginContext {
        settings: BTreeMap::from([("steamgriddb_api_key".into(), "api-secret".into())]),
        ..PluginContext::default()
    };
    let error = runtime.call_search(&ctx, "Example").await.unwrap_err();
    assert!(error.contains("steam search HTTP 401 ("));
    assert!(error.contains(" ms)"));
    assert!(error.contains("[redacted]"));
    assert!(!error.contains("secret"));
}

fn runtime(script: &str) -> PluginRuntime {
    let manifest = PluginManifest::parse(super::super::manifest::tests::MANIFEST, None).unwrap();
    PluginRuntime::new(&manifest, script.into(), &NetworkSettings::default()).unwrap()
}

#[test]
fn cache_is_shared_across_sandboxes_and_isolated_by_plugin() {
    let runtime = runtime("");
    let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
    lua.load(r#"arcadock.cache.set("token", "value", 60)"#)
        .exec()
        .unwrap();
    let next = runtime.sandbox(Default::default(), &runtime.http).unwrap();
    let manifest = PluginManifest::parse(
        &super::super::manifest::tests::MANIFEST.replace("steam", "vndb"),
        None,
    )
    .unwrap();
    let other = PluginRuntime::new(&manifest, String::new(), &NetworkSettings::default()).unwrap();
    let isolated = other.sandbox(Default::default(), &other.http).unwrap();
    let get = r#"return arcadock.cache.get("token")"#;
    assert_eq!(next.load(get).eval::<String>().unwrap(), "value");
    assert!(isolated.load(get).eval::<Value>().unwrap().is_nil());

    next.load(r#"arcadock.cache.delete("token")"#)
        .exec()
        .unwrap();
    assert!(lua.load(get).eval::<Value>().unwrap().is_nil());

    lua.load(r#"arcadock.cache.set("token", "value", 1)"#)
        .exec()
        .unwrap();
    runtime.script.cache.lock().unwrap()[0].written_at -= Duration::from_secs(1);
    assert!(next.load(get).eval::<Value>().unwrap().is_nil());
    assert!(runtime.script.cache.lock().unwrap().is_empty());
}

#[test]
fn cache_enforces_lua_types_and_size_limits() {
    let runtime = runtime("");
    let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
    for args in [
        r#"1, "value", 1"#,
        r#""key", 1, 1"#,
        r#""key", "value", "1""#,
        r#""key", "value", 0"#,
        r#""key", "value", -1"#,
        r#""key", "value", 1.5"#,
        r#""key", string.rep("a", 2 * 1024 * 1024 + 1), 1"#,
    ] {
        assert!(
            lua.load(format!("arcadock.cache.set({args})"))
                .exec()
                .is_err(),
            "{args}"
        );
    }
    lua.load(
        r#"
            local cache = arcadock.cache
            for i = 1, 65 do cache.set(tostring(i), string.rep("a", 16384), 60) end
            assert(cache.get("1") == nil)
            assert(#cache.get("2") == 16384)
            assert(#cache.get("65") == 16384)
        "#,
    )
    .exec()
    .unwrap();
    assert_eq!(runtime.script.cache.lock().unwrap().len(), 64);
}

#[test]
fn cache_keeps_large_directories_and_evicts_in_fifo_order() {
    let runtime = runtime("");
    let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
    lua.load(
        r#"
            local cache = arcadock.cache
            local directory = string.rep("a", 2 * 1024 * 1024 - 1)
            cache.set("a", directory, 1800)
            cache.set("b", directory, 1800)
            assert(cache.get("a") == directory)
            assert(cache.get("b") == directory)
            cache.set("c", "x", 1800)
            assert(cache.get("a") == nil)
            assert(cache.get("b") == directory)
            assert(cache.get("c") == "x")
            cache.set("b", directory, 1800)
            cache.set("d", directory, 1800)
            assert(cache.get("c") == nil)
            assert(cache.get("b") == directory and cache.get("d") == directory)
        "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn sandbox_encoding_handles_euc_jp_and_raw_bytes() {
    let runtime = runtime("return {}");
    let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
    lua.load(
            r#"
local encoding = arcadock.encoding
local bytes = string.char(0xC0, 0xE9, 0xCE, 0xF8)
assert(encoding.encode("千恋", " EUC-JP ") == bytes)
assert(encoding.decode(bytes, "euc-jp") == "千恋")
assert(encoding.percent_encode(bytes) == "%C0%E9%CE%F8")
assert(encoding.percent_encode("Az09-._~ /+%*" .. string.char(0, 255)) == "Az09-._~%20%2F%2B%25%2A%00%FF")
"#,
        )
        .exec()
        .unwrap();
    for operation in ["decode", "encode"] {
        for label in [r#""unknown-encoding""#, "string.char(255)"] {
            let error = lua
                .load(format!(r#"arcadock.encoding.{operation}("test", {label})"#))
                .exec()
                .unwrap_err();
            assert!(error
                .to_string()
                .contains("unknown or invalid encoding label"));
        }
    }
}

#[tokio::test]
async fn fetch_accepts_plain_urls_and_asset_objects() {
    let runtime = runtime(
        r#"
return { fetch = function()
    return {
        external_id = "42",
        assets = {
            cover_p = "https://example.com/cover",
            hero = {"https://example.com/hero", {url = "https://example.com/fallback"}},
            icon = {url = "https://example.com/icon", headers = {Referer = "https://example.com/"}},
        },
    }
end }
"#,
    );
    let payload = runtime
        .call_fetch(
            &PluginContext::default(),
            &FetchRequest {
                id: "42".into(),
                want_artwork: true,
                slots: Vec::new(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        &payload.assets["cover_p"],
        AssetUrls::Single(AssetSource::Url(url)) if url == "https://example.com/cover"
    ));
    assert!(matches!(
        &payload.assets["hero"],
        AssetUrls::Multiple(sources) if matches!(
            sources.as_slice(),
            [AssetSource::Url(url), AssetSource::WithHeaders { url: fallback, headers }]
                if url == "https://example.com/hero"
                    && fallback == "https://example.com/fallback" && headers.is_empty()
        )
    ));
    assert!(matches!(
        &payload.assets["icon"],
        AssetUrls::Single(AssetSource::WithHeaders { url, headers })
            if url == "https://example.com/icon" && headers["Referer"] == "https://example.com/"
    ));
}

#[tokio::test]
async fn reuses_bytecode_across_runtimes_with_fresh_module_state() {
    let mut first = runtime(
        r#"
local calls = 0
return {
    search = function(_, query)
        calls = calls + 1
        return {{id = query, title = tostring(calls)}}
    end,
    fetch = function(_, req)
        calls = calls + 1
        return {external_id = req.id, metadata = {title = tostring(calls)}}
    end,
}
"#,
    );
    let ctx = PluginContext::default();
    let before = first.call_search(&ctx, "game").await.unwrap();
    assert_eq!((&before[0].id[..], &before[0].title[..]), ("game", "1"));
    let script = Arc::get_mut(&mut first.script).unwrap();
    assert!(script.bytecode.get().is_some());
    // An attempted text compilation on a cache hit would now fail.
    script.source = "invalid Lua @".into();
    let manifest = PluginManifest::parse(super::super::manifest::tests::MANIFEST, None).unwrap();
    let second = PluginRuntime::with_script(
        &manifest,
        first.script.clone(),
        Arc::new(HttpTransport::new(NetworkSettings::default())),
    )
    .unwrap();

    let after = second.call_search(&ctx, "game").await.unwrap();
    assert_eq!((&after[0].id[..], &after[0].title[..]), ("game", "1"));
    let payload = second
        .call_fetch(
            &ctx,
            &FetchRequest {
                id: "game".into(),
                want_artwork: false,
                slots: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(payload.external_id, "game");
    assert_eq!(payload.metadata.title.as_deref(), Some("1"));
}

#[tokio::test]
async fn sandbox_removes_forbidden_globals_and_limits_memory() {
    let ctx = PluginContext::default();
    let script = r#"
assert(io == nil and os == nil and package == nil and debug == nil)
assert(loadfile == nil and dofile == nil)
assert(load == nil and require == nil and pcall == nil and xpcall == nil)
assert(coroutine.create == nil and coroutine.wrap == nil and setmetatable == nil)
return { test = function() return { ok = true, message = "sandbox" } end }
"#;
    assert!(runtime(script).call_test(&ctx).await.unwrap().ok);
    let script = r#"return { test = function() return string.rep("x", 33 * 1024 * 1024) end }"#;
    assert!(matches!(
        runtime(script).call_test(&ctx).await,
        Err(mlua::Error::MemoryError(_))
    ));
}

#[tokio::test]
async fn parses_hooks_and_supports_json_and_html() {
    let runtime = runtime(
        r#"
return {
    search = function(ctx, query)
        local obj = arcadock.json.decode(arcadock.json.encode({ id = query }))
        assert(ctx.language == "zh-Hans" and ctx.fallback_language == "en")
        assert(#ctx.languages == 2 and ctx.languages[1] == "zh-Hans" and ctx.languages[2] == "en")
        return {{ id = obj.id, title = "Game", confidence = 0.9 }}
    end,
    fetch = function(_, req)
        assert(req.want_artwork and req.slots[1] == "cover_p")
        return {
            external_id = req.id,
            metadata = { summary = arcadock.html.strip_tags(
                '<p>A &amp; B<br>Line &#x32;</p><SCRIPT>if (a < b) f()</SCRIPT><style>ignore</style>last\nline') },
            assets = { cover_p = "https://example.com/image", hero = {"https://example.com/hero"} },
        }
    end,
}
"#,
    );
    let ctx = PluginContext {
        language: "zh-Hans".into(),
        fallback_language: Some("en".into()),
        languages: vec!["zh-Hans".into(), "en".into()],
        ..PluginContext::default()
    };
    let candidates = runtime.call_search(&ctx, "42").await.unwrap();
    assert_eq!(candidates[0].id, "42");
    assert_eq!(candidates[0].confidence, Some(0.9));
    let req = FetchRequest {
        id: "42".into(),
        want_artwork: true,
        slots: vec!["cover_p".into()],
    };
    let payload = runtime.call_fetch(&ctx, &req).await.unwrap();
    assert_eq!(payload.external_id, "42");
    assert_eq!(
        payload.metadata.summary.as_deref(),
        Some("A & B\nLine 2\nlast\nline")
    );
    assert!(matches!(&payload.assets["cover_p"], AssetUrls::Single(_)));
    assert!(matches!(&payload.assets["hero"], AssetUrls::Multiple(_)));
    assert!(runtime
        .call_test(&ctx)
        .await
        .unwrap_err()
        .to_string()
        .contains("does not implement test"));
}

#[tokio::test]
async fn interrupts_cpu_bound_hooks_and_module_initialization() {
    for script in [
        "while true do end",
        "return { test = function() while true do end end }",
    ] {
        let mut runtime = runtime(script);
        runtime.timeout = Duration::from_millis(30);
        let error = runtime
            .call_test(&PluginContext::default())
            .await
            .unwrap_err();
        assert!(error.to_string().contains(TIMEOUT_MESSAGE));
    }
}
