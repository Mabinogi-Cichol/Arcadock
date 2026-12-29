use super::common::*;
use arcadock::{build_app, compute_item_id, Db};
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, StatusCode as Status};
use axum::response::IntoResponse;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use tower::ServiceExt;

const ADMIN_PLUGINS: &str = "/api/v1/admin/plugins";
const SCRAPE_JOBS: &str = "/api/v1/admin/scrape/jobs";

#[tokio::test]
async fn scraper_routes_enforce_auth_admin_and_csrf() {
    let fixture = Fixture::new("Scrape permissions");
    let admin = fixture.setup_admin_cookie().await;
    let guest = Client::new(&fixture.router());
    create_user(&guest.cookie(&admin), "viewer", "viewer-password-1", &[]).await;
    let user = login(&guest, "viewer", "viewer-password-1").await;
    let game = format!("/api/v1/admin/games/{}/scrape", fixture.id);
    for (method, path) in [
        ("GET", ADMIN_PLUGINS.to_owned()),
        ("PUT", format!("{ADMIN_PLUGINS}/settings")),
        ("PUT", format!("{ADMIN_PLUGINS}/steam")),
        ("POST", format!("{ADMIN_PLUGINS}/steam/test")),
        ("POST", format!("{ADMIN_PLUGINS}/reload")),
        ("POST", format!("{game}/search")),
        ("POST", format!("{game}/apply")),
        ("POST", format!("{game}/auto")),
        ("POST", format!("{ADMIN_LIBRARIES}/pc/scrape")),
        ("GET", SCRAPE_JOBS.to_owned()),
        ("GET", format!("{SCRAPE_JOBS}/example")),
        ("POST", format!("{SCRAPE_JOBS}/example/cancel")),
    ] {
        for (cookie, status, code) in [
            (None, Status::UNAUTHORIZED, "UNAUTHORIZED"),
            (Some(user.as_str()), Status::FORBIDDEN, "FORBIDDEN"),
        ] {
            assert_error(
                guest.with_cookie(cookie).send(method, &path, "{}").await,
                status,
                code,
            )
            .await;
        }
        if method != "GET" {
            let response = fixture
                .router()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(&path)
                        .header(header::COOKIE, &admin)
                        .header("sec-fetch-site", "cross-site")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_error(response, Status::FORBIDDEN, "CSRF_REJECTED").await;
        }
    }
}

#[tokio::test]
async fn scraper_settings_redact_credentials_and_survive_reload() {
    let fixture = AdminFixture::new();
    let admin = fixture.admin();
    let send = |method, path, body| admin.send(method, path, body);
    let initial = ok(send("GET", ADMIN_PLUGINS, "").await).await;
    assert_eq!(
        initial["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|plugin| plugin["manifest"]["id"].as_str().unwrap())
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
    assert_eq!(initial["errors"], json!([]));
    assert_eq!(initial["network"]["request_timeout_secs"], 15);
    let network_url = "/api/v1/admin/plugins/settings";
    for invalid in [
        r#"{"proxy_url":"ftp://bad.example"}"#,
        r#"{"request_timeout_secs":61}"#,
    ] {
        assert_error(
            send("PUT", network_url, invalid).await,
            Status::BAD_REQUEST,
            "BAD_REQUEST",
        )
        .await;
    }
    let network = ok(send("PUT", network_url,
        r#"{"proxy_url":"http://proxy-login:proxy-password@example.com:8080?auth=private","request_timeout_secs":9}"#,
    ).await).await;
    assert_eq!(network["network"]["proxy_url"], "http://example.com:8080/");
    assert_eq!(network["network"]["request_timeout_secs"], 9);
    let settings = |value: &Value| value["settings"]["values"]["steamgriddb_api_key"].clone();
    const STEAM: &str = "/api/v1/admin/plugins/steam";
    for (request, has_value) in [
        (
            r#"{"values":{"steamgriddb_api_key":"private-steam-key"}}"#,
            true,
        ),
        (r#"{"enabled":false}"#, true),
        (
            r#"{"enabled":true,"values":{"steamgriddb_api_key":null}}"#,
            true,
        ),
    ] {
        let result = ok(send("PUT", STEAM, request).await).await;
        assert_eq!(settings(&result), json!({ "has_value": has_value }));
        assert!(!result.to_string().contains("private-steam-key"));
    }
    assert_not_found(send("PUT", "/api/v1/admin/plugins/missing", "{}").await).await;
    let reloaded = ok(send("POST", "/api/v1/admin/plugins/reload", "").await).await;
    let steam = reloaded["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|plugin| plugin["manifest"]["id"] == "steam")
        .unwrap();
    assert_eq!(settings(steam), json!({"has_value":true}));
    assert_eq!(reloaded["errors"], json!([]));
    assert!(!reloaded.to_string().contains("private-steam-key"));
    let listing = ok(send("GET", ADMIN_PLUGINS, "").await).await;
    assert_eq!(listing["network"], network["network"]);
    let result = ok(send("PUT", STEAM, r#"{"values":{"steamgriddb_api_key":""}}"#).await).await;
    assert_eq!(settings(&result), json!({"has_value":false}));
}

#[tokio::test]
async fn admin_libraries_validates_preserves_and_persists_scraper_config() {
    let fixture = AdminFixture::new();
    let admin = fixture.admin();
    let send = |method, path, body| admin.send(method, path, body);
    let created = json_body(
        send(
            "POST",
            ADMIN_LIBRARIES,
            r#"{
        "id":"vn","name":"VN","paths":["repo"],
        "scraper":{"enabled":false,"providers":["vndb","vndb"],"language":" japanese "}
    }"#,
        )
        .await,
        Status::CREATED,
    )
    .await;
    let expected = json!({"enabled":false, "providers":["vndb"], "language":"ja", "fallback_language":null, "default_mode":"fill_missing"});
    assert_eq!(created["libraries"][1]["scraper"], expected);
    assert_error(
        send(
            "PUT",
            "/api/v1/admin/libraries/vn",
            r#"{"name":"VN","paths":["repo"],"scraper":{"providers":[]}}"#,
        )
        .await,
        Status::BAD_REQUEST,
        "INVALID_SCRAPER_CONFIG",
    )
    .await;
    let preserve = ok(send(
        "PUT",
        "/api/v1/admin/libraries/vn",
        r#"{"name":"VN renamed","paths":["repo"]}"#,
    )
    .await)
    .await;
    assert_eq!(preserve["libraries"][1]["scraper"], expected);
    let update = ok(send("PUT", "/api/v1/admin/libraries/vn",
        r#"{"name":"VN","paths":["repo"],"scraper":{"providers":["vndb","steam"],"default_mode":"replace_all"}}"#).await).await;
    assert_eq!(
        update["libraries"][1]["scraper"]["providers"],
        json!(["vndb", "steam"])
    );
    let get = ok(send("GET", ADMIN_LIBRARIES, "").await).await;
    assert_eq!(
        get["libraries"][1]["scraper"],
        update["libraries"][1]["scraper"]
    );
    assert_eq!(
        get["libraries"][1]["scraper"]["default_mode"],
        "replace_all"
    );
}

fn scraper_override(fixture: &AdminFixture, source: &str) {
    let dir = mkdir(&fixture.data, "plugins/steam");
    fs::write(
        dir.join("plugin.toml"),
        include_str!("../../../plugins/steam/plugin.toml"),
    )
    .unwrap();
    fs::write(dir.join("main.lua"), source).unwrap();
}

fn scraper_mock_response(status: u16, body: Value) -> impl IntoResponse {
    (Status::from_u16(status).unwrap(), Json(body))
}

async fn mock_proxy(fixture: &AdminFixture, app: Router) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
    db.upsert_plugin_network_settings(
        &serde_json::from_value(json!({"proxy_url":format!("http://{address}")})).unwrap(),
        "2026-12-24T00:00:00Z",
    )
    .unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })
}

fn redirect_vndb_to_proxy(fixture: &AdminFixture) {
    let dir = mkdir(&fixture.data, "plugins/vndb");
    fs::write(
        dir.join("plugin.toml"),
        include_str!("../../../plugins/vndb/plugin.toml"),
    )
    .unwrap();
    let source = include_str!("../../../plugins/vndb/main.lua")
        .replace("https://api.vndb.org/", "http://api.vndb.org/");
    fs::write(dir.join("main.lua"), source).unwrap();
}

#[tokio::test]
async fn scans_auto_scrape_only_games_without_metadata_in_fill_missing_mode() {
    let fixture = AdminFixture::new();
    fixture.scraper_config("default_mode = 'replace_all'\n");
    fixture.seed_title("Already filled");
    scraper_override(
        &fixture,
        r#"
        return {
            search = function(_, query) return {{id="123", title=query}} end,
            fetch = function(_, req)
                return {external_id=req.id, metadata={title="Steam title"}}
            end
        }
        "#,
    );
    redirect_vndb_to_proxy(&fixture);
    let proxy = Router::new().fallback(
        |url: axum::http::Uri, Json(request): Json<Value>| async move {
            assert_eq!(url.to_string(), "http://api.vndb.org/kana/vn");

            let title = if request["filters"][0] == "search" {
                request["filters"][2].as_str().unwrap()
            } else {
                "VNDB title"
            };
            scraper_mock_response(
                200,
                json!({"results":[{"id":"v17","title":title,"description":"VNDB summary"}]}),
            )
        },
    );
    let _proxy = mock_proxy(&fixture, proxy).await;
    let state = fixture.state(true, false);
    state.scraper.initialize().await;
    let router = build_app(state.clone());
    let rescan = || {
        Client::new(&router)
            .admin()
            .post("/api/v1/admin/rescan", "")
    };
    expect_status(rescan().await, Status::OK);
    assert!(state.scrape_jobs.list_jobs().is_empty());

    for (index, folder) in ["Background scan", "Full rescan"].into_iter().enumerate() {
        let root = mkdir(fixture.root.parent().unwrap(), folder);
        let item_id = compute_item_id("local", &root);
        if index == 0 {
            let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
            let library = db.get_library("local").unwrap().unwrap().config;
            db.update_library_config(&library, true, "2026-12-24T00:00:00Z")
                .unwrap();
            state.spawn_library_scans(vec!["local".into()]);
            wait_for_library_scan(&state, "local").await;
        } else {
            expect_status(rescan().await, Status::OK);
        }
        let jobs = state.scrape_jobs.list_jobs();
        assert_eq!(jobs.len(), index + 1);
        assert_eq!(jobs[0].total, 1);
        let detail = format!("{SCRAPE_JOBS}/{}", jobs[0].id);
        let job = wait_for_scrape_job(&router, &detail, "completed").await;
        assert_eq!(job["items"][0]["item_id"], item_id);
        assert_eq!(job["items"][0]["status"], "succeeded");
        let catalog = state.read_catalog();
        let game = catalog.get_game(&item_id).unwrap();
        assert!(game.has_metadata);
        assert_eq!(game.title, "Steam title");
        assert_eq!(game.summary, None);
        assert_eq!(
            game.external_ids,
            BTreeMap::from([("steam".into(), "123".into())])
        );
        assert_eq!(
            catalog.get_game(&fixture.id).unwrap().title,
            "Already filled"
        );
    }
    expect_status(rescan().await, Status::OK);
    assert_eq!(state.scrape_jobs.list_jobs().len(), 2);
}

#[tokio::test]
async fn rescan_library_supports_incremental_fill_missing_replace_all_and_rejects_invalid_mode() {
    let fixture = AdminFixture::new();
    fixture.scraper_config("providers = ['steam']\n");
    fixture.seed_title("Already filled");
    let unscraped_root = mkdir(fixture.root.parent().unwrap(), "New Game");
    let unscraped_id = compute_item_id("local", &unscraped_root);
    scraper_override(
        &fixture,
        r#"
        return {
            search = function(_, query) return {{id="123", title=query}} end,
            fetch = function(_, req)
                return {external_id=req.id, metadata={title="Scraped title", summary="Scraped summary"}}
            end
        }
        "#,
    );
    let state = fixture.state(true, false);

    state.scraper.initialize().await;
    let router = build_app(state.clone());

    let admin = Client::new(&router).admin();
    let url = "/api/v1/admin/libraries/local/rescan";
    expect_status(
        admin.post(url, r#"{"mode":"unknown"}"#).await,
        Status::BAD_REQUEST,
    );
    for (mode, payload, total, title, summary) in [
        ("incremental", "", 1, "Already filled", None),
        (
            "fill_missing",
            r#"{"mode":"fill_missing"}"#,
            2,
            "Already filled",
            Some("Scraped summary"),
        ),
        (
            "replace_all",
            r#"{"mode":"replace_all"}"#,
            2,
            "Scraped title",
            Some("Scraped summary"),
        ),
    ] {
        let accepted = json_body(admin.post(url, payload).await, Status::ACCEPTED).await;
        assert_eq!(accepted.as_object().unwrap().len(), 5);
        assert_eq!(accepted["mode"], mode);
        assert_eq!(accepted["library_id"], "local");
        assert_eq!(accepted["scanning"], true);
        assert_eq!(accepted["accepted"], true);
        assert!(accepted.get("scrape_job_id").unwrap().is_null());
        wait_for_library_scan(&state, "local").await;
        let job = state.scrape_jobs.list_jobs().remove(0);
        assert_eq!(job.total, total);
        wait_for_scrape_job(&router, &format!("{SCRAPE_JOBS}/{}", job.id), "completed").await;
        let catalog = state.read_catalog();
        let existing = catalog.get_game(&fixture.id).unwrap();
        assert_eq!(existing.title, title, "{mode}");
        assert_eq!(existing.summary.as_deref(), summary, "{mode}");
        assert_eq!(
            catalog.get_game(&unscraped_id).unwrap().title,
            "Scraped title"
        );
    }
}

#[tokio::test]
async fn scraper_game_search_apply_auto_and_test_use_mock_http() {
    let fixture = AdminFixture::new();
    let cleaned = mkdir(fixture.root.parent().unwrap(), "Moon (v1.2)");
    let cleaned_id = compute_item_id("local", &cleaned);
    scraper_override(
        &fixture,
        r#"
        local function get(path)
            local response = arcadock.http.get("http://store.steampowered.com/" .. path)
            return arcadock.json.decode(response.body)
        end
        return {
            search = function(ctx, query)
                return {{id=get("search").id, title=query, subtitle=ctx.settings.steamgriddb_api_key}}
            end,
            fetch = function(ctx, request)
                return {external_id=request.id, metadata={title=get("fetch").title,
                    summary=ctx.settings.steamgriddb_api_key}}
            end,
            test = function(ctx)
                return {ok=get("test").ok, message=ctx.settings.steamgriddb_api_key}
            end
        }
    "#,
    );
    let proxy = Router::new().fallback(|url: axum::http::Uri| async move {
        scraper_mock_response(
            200,
            if url.path().ends_with("/search") {
                json!({"id":"123"})
            } else if url.path().ends_with("/fetch") {
                json!({"title":"Fetched"})
            } else {
                assert!(url.path().ends_with("/test"));
                json!({"ok":true})
            },
        )
    });
    let _proxy = mock_proxy(&fixture, proxy).await;
    let state = fixture.state(true, false);
    let router = build_app(state);
    let admin = Client::new(&router).admin();
    let send = |method, path, body| admin.send(method, path, body);
    expect_status(
        send(
            "PUT",
            "/api/v1/admin/plugins/steam",
            r#"{"values":{"steamgriddb_api_key":"private-test-secret"}}"#,
        )
        .await,
        Status::OK,
    );
    let test = ok(send("POST", "/api/v1/admin/plugins/steam/test", "").await).await;
    assert_eq!(test["ok"], true);
    assert_eq!(test["message"], "[redacted]");
    assert!(test["duration_ms"].is_u64());

    let search_path = format!("/api/v1/admin/games/{cleaned_id}/scrape/search");
    let search = ok(send("POST", &search_path, r#"{"plugin_id":"steam"}"#).await).await;
    assert_eq!(search["query"], "Moon");
    assert_eq!(search["candidates"][0]["id"], "123");
    assert_eq!(search["candidates"][0]["subtitle"], "[redacted]");
    assert_eq!(search["candidates"][0]["plugin_id"], "steam");
    assert_eq!(search["candidates"][0]["plugin_name"], "Steam");
    assert_eq!(search["errors"], json!([]));
    let path = fixture.edit_url("scrape/apply");
    let apply = ok(send(
        "POST",
        &path,
        r#"{"plugin_id":"steam","external_id":"456","mode":"replace_all","want_artwork":false}"#,
    )
    .await)
    .await;
    assert_eq!(apply["game"]["title"], "Fetched");
    assert_eq!(apply["game"]["summary"], "[redacted]");
    assert_eq!(apply["game"]["external_ids"]["steam"], "456");
    assert_eq!(apply["updated_assets"], json!([]));
    assert!(apply["updated_fields"]
        .as_array()
        .unwrap()
        .contains(&json!("title")));
    let path = format!("/api/v1/admin/games/{cleaned_id}/scrape/auto");
    let auto = ok(send("POST", &path, r#"{"plugin_id":"steam"}"#).await).await;
    assert_eq!(auto["status"], "succeeded");
    assert_eq!(auto["plugin_id"], "steam");
    assert_eq!(auto["matched_id"], "123");
    assert_eq!(auto["game"]["external_ids"]["steam"], "123");
}

#[tokio::test]
async fn scraper_game_search_aggregates_sources_in_provider_order_and_keeps_partial_results() {
    let fixture = AdminFixture::new();
    let mut config = fs::read_to_string(&fixture.config_path).unwrap();
    config.push_str("[libraries.scraper]\nproviders = ['vndb', 'steam']\n");
    fs::write(&fixture.config_path, &config).unwrap();
    scraper_override(
        &fixture,
        r#"
        return {
            search = function(_, query)
                if query == "Broken" then error("source temporarily unavailable") end
                return {{id="123", title=query}}
            end,
            fetch = function() end
        }
        "#,
    );
    redirect_vndb_to_proxy(&fixture);
    let proxy = Router::new().fallback(|url: axum::http::Uri| async move {
        assert_eq!(url.to_string(), "http://api.vndb.org/kana/vn");
        scraper_mock_response(200, json!({"results":[{"id":"v17","title":"VNDB title"}]}))
    });
    let _proxy = mock_proxy(&fixture, proxy).await;
    let state = fixture.state(true, false);
    let router = build_app(state);
    let path = fixture.edit_url("scrape/search");
    let admin = Client::new(&router).admin();
    let search = |body| admin.post(&path, body);

    let both = ok(search(r#"{"query":"  Moon  "}"#).await).await;
    assert_eq!(both["query"], "Moon");
    let candidates = both["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["id"], "123");
    assert_eq!(candidates[0]["title"], "Moon");
    assert_eq!(candidates[0]["plugin_id"], "steam");
    assert_eq!(candidates[0]["plugin_name"], "Steam");
    assert_eq!(candidates[1]["id"], "v17");
    assert_eq!(candidates[1]["plugin_id"], "vndb");
    assert_eq!(candidates[1]["plugin_name"], "VNDB");
    assert_eq!(both["errors"], json!([]));

    let partial = ok(search(r#"{"query":"Broken"}"#).await).await;
    assert_eq!(partial["candidates"], json!([candidates[1]]));
    let errors = partial["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["plugin_id"], "steam");
    assert_eq!(errors[0]["plugin_name"], "Steam");
    assert!(errors[0]["message"]
        .as_str()
        .unwrap()
        .contains("source temporarily unavailable"));

    fs::write(
        &fixture.config_path,
        config.replace("['vndb', 'steam']", "['vndb']"),
    )
    .unwrap();
    expect_status(
        admin
            .put("/api/v1/admin/plugins/vndb", r#"{"enabled":false}"#)
            .await,
        Status::OK,
    );
    let fallback = ok(search("{}").await).await;
    assert_eq!(fallback["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(fallback["candidates"][0]["plugin_id"], "steam");
    assert_eq!(fallback["errors"], json!([]));
}

#[tokio::test]
async fn scrape_jobs_retry_real_statuses_and_support_conflict_and_cancel() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static PHASE: AtomicUsize = AtomicUsize::new(0);
    let fixture = AdminFixture::new();
    scraper_override(
        &fixture,
        r#"
        return {
            search = function(ctx, query)
                local response = arcadock.http.get("http://store.steampowered.com/search")
                if response.status ~= 200 then error("source temporarily unavailable") end
                return {{id="123",title=query}}
            end,
            fetch = function(ctx, request)
                local response = arcadock.http.get("http://store.steampowered.com/fetch")
                if response.status ~= 200 then error("try again: HTTP 429") end
                return {external_id=request.id, metadata={title="scraped"}}
            end,
        }
    "#,
    );
    let proxy = Router::new().fallback(|| async move {
        let attempt = ATTEMPTS.fetch_add(1, SeqCst);
        let status = match PHASE.load(SeqCst) {
            1 => 429,
            2 => 503,
            3 => 400,
            _ if attempt == 0 => 429,
            _ if attempt == 1 => 503,
            _ => 200,
        };
        scraper_mock_response(status, json!({}))
    });
    let _proxy = mock_proxy(&fixture, proxy).await;
    let state = fixture.state(true, false);
    let router = build_app(state.clone());
    let admin = Client::new(&router).admin();
    let send = |method, path, body| admin.send(method, path, body);
    let start = "/api/v1/admin/libraries/local/scrape";
    let steam_only = r#"{"plugin_ids":["steam"]}"#;
    let created = json_body(send("POST", start, steam_only).await, Status::ACCEPTED).await;
    let first = created["job"]["id"].as_str().unwrap();
    let detail = format!("{SCRAPE_JOBS}/{first}");
    let completed = wait_for_scrape_job(&router, &detail, "completed").await;
    assert_eq!(ATTEMPTS.load(SeqCst), 4);
    assert_eq!(completed["items"][0]["status"], "succeeded");
    let item_id = completed["items"][0]["item_id"].as_str().unwrap();
    assert_eq!(
        completed["items"][0]["item_title"],
        state.read_catalog().get_game(item_id).unwrap().title
    );

    PHASE.store(1, SeqCst);
    let created = json_body(send("POST", start, steam_only).await, Status::ACCEPTED).await;
    let second = created["job"]["id"].as_str().unwrap();
    assert_error(
        send("POST", start, steam_only).await,
        Status::CONFLICT,
        "CONFLICT",
    )
    .await;
    let list = ok(send("GET", SCRAPE_JOBS, "").await).await;
    assert_eq!(list["jobs"][0]["id"], second);
    assert_eq!(list["jobs"][1]["id"], first);
    assert!(list["jobs"][0].get("items").is_none());
    let detail = format!("{SCRAPE_JOBS}/{second}");
    let cancel = format!("{detail}/cancel");
    let cancelled = ok(send("POST", &cancel, "").await).await;
    assert_eq!(cancelled["job"]["id"], second);
    let terminal = wait_for_scrape_job(&router, &detail, "cancelled").await;
    assert!(terminal["items"].as_array().unwrap().len() <= 1);

    for (phase, attempts) in [(2, 3), (3, 1)] {
        PHASE.store(phase, SeqCst);
        ATTEMPTS.store(0, SeqCst);
        let created = json_body(send("POST", start, steam_only).await, Status::ACCEPTED).await;
        let id = created["job"]["id"].as_str().unwrap();
        let failed =
            wait_for_scrape_job(&router, &format!("{SCRAPE_JOBS}/{id}"), "completed").await;
        assert_eq!(failed["items"][0]["status"], "failed");
        assert_eq!(ATTEMPTS.load(SeqCst), attempts);
    }
    state
        .catalog
        .write()
        .unwrap()
        .remove_library("local", Vec::new());
    let removed = ok(send("GET", &format!("{SCRAPE_JOBS}/{first}"), "").await).await;
    assert_eq!(removed["job"]["items"][0]["item_title"], "已移除的游戏");
}
