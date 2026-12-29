use super::common::*;
use arcadock::{build_app, compute_item_id, load_index, normalize_path, ConfigSource, Db};
use axum::http::{header, StatusCode as Status};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};
use std::fs;
use std::path::Path as FsPath;

#[tokio::test]
async fn console_routes_require_admin_and_report_config_mode() {
    let fixture = AdminFixture::new();
    let uninit = fixture.router(false, false);
    let health = ok(Client::new(&uninit).get("/api/v1/health").await).await;
    assert_eq!(health, json!({"status": "ok", "initialized": false}));
    assert_error(
        Client::new(&uninit).get(SESSION).await,
        Status::SERVICE_UNAVAILABLE,
        "SETUP_REQUIRED",
    )
    .await;

    let router = fixture.router(true, false);
    let setup_res = Client::new(&router).post(SETUP, SETUP_ADMIN).await;
    assert_eq!(setup_res.status(), Status::CREATED);
    let health = ok(Client::new(&router).get("/api/v1/health").await).await;
    assert_eq!(health, json!({"status": "ok", "initialized": true}));
    let library_url = format!("{ADMIN_LIBRARIES}/local");
    for (method, url) in [
        ("GET", SESSION),
        ("GET", ADMIN_LIBRARIES),
        ("POST", ADMIN_LIBRARIES),
        ("PUT", &library_url),
        ("DELETE", &library_url),
        ("GET", ADMIN_DIRS),
    ] {
        assert_error(
            Client::new(&router).send(method, url, "").await,
            Status::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;
    }

    for (router, mode, writable) in [
        (router, "file", true),
        (fixture.router(true, true), "single_repo", false),
    ] {
        let response = Client::new(&router).admin().get(SESSION).await;
        assert_eq!(
            ok(response).await,
            json!({
                "authenticated": true,
                "config_mode": mode,
                "config_writable": writable,
                "data_dir": fixture.data.to_string_lossy(),
            })
        );
    }
}

#[tokio::test]
async fn admin_library_health_is_probed_separately_and_cached_until_an_edit() {
    let fixture = AdminFixture::new();
    fs::write(fixture.root.join("game.exe"), []).unwrap();
    fs::write(fixture.temp.path().join("file"), "fixture").unwrap();
    fs::write(
        &fixture.config_path,
        "[[libraries]]\nid = 'local'\nname = 'Games'\npaths = ['repo', 'offline', 'file']",
    )
    .unwrap();
    let state = fixture.state(true, false);
    let router = build_app(state.clone());
    let admin = Client::new(&router).admin();
    let body = admin.read(ADMIN_LIBRARIES).await;
    assert_eq!(body["config_mode"], "file");
    assert_eq!(body["config_writable"], true);
    let library = &body["libraries"][0];
    assert_eq!(library["id"], "local");
    assert_eq!(library["name"], "Games");
    assert_eq!(library["game_count"], 1);
    assert_eq!(library["error_count"], 2);
    let detail = format!("{ADMIN_LIBRARIES}/local");
    let health = format!("{ADMIN_LIBRARIES}/health");
    let unknown = |raw: &str| {
        json!({
            "raw": fixture.temp.path().join(raw).to_string_lossy(),
            "resolved": fixture.temp.path().join(raw).to_string_lossy(),
            "checked": false,
            "status": "unknown",
            "exists": false,
            "is_dir": false,
            "readable": false,
        })
    };
    assert_eq!(
        library["paths"],
        json!(["repo", "offline", "file"].map(unknown))
    );
    assert_eq!(
        admin.read(&detail).await["library"]["paths"],
        library["paths"]
    );

    let probed = admin.read(&health).await;
    assert_eq!(probed["libraries"][0]["id"], "local");
    for (index, raw, exists, is_dir) in [
        (0, "repo", true, true),
        (1, "offline", false, false),
        (2, "file", true, false),
    ] {
        let mut expected = unknown(raw);
        expected["checked"] = json!(true);
        expected["status"] = json!(if is_dir { "online" } else { "offline" });
        expected["exists"] = json!(exists);
        expected["is_dir"] = json!(is_dir);
        expected["readable"] = json!(is_dir);
        assert_eq!(probed["libraries"][0]["paths"][index], expected);
    }
    fs::remove_file(fixture.temp.path().join("file")).unwrap();
    let cached = admin.read(&detail).await;
    assert_eq!(cached["library"]["paths"], probed["libraries"][0]["paths"]);
    assert_eq!(
        admin.read(ADMIN_LIBRARIES).await["libraries"][0]["paths"],
        cached["library"]["paths"]
    );

    let updated = ok(admin
        .send(
            "PUT",
            &detail,
            r#"{"name":"Renamed","paths":["repo","offline","file"]}"#,
        )
        .await)
    .await;
    assert_eq!(updated["libraries"][0]["paths"], library["paths"]);
    let extra = r#"{"id":"extra","name":"Health","paths":["repo"]}"#;
    let created = json_body(admin.post(ADMIN_LIBRARIES, extra).await, Status::CREATED).await;
    assert_eq!(created["libraries"][1]["slug"], "health-2");
    assert_eq!(created["libraries"][1]["paths"][0], unknown("repo"));
    wait_for_library_scan(&state, "extra").await;
    let refreshed = admin.read(&health).await;
    assert_eq!(refreshed["libraries"][0]["paths"][2]["exists"], false);
    assert_eq!(refreshed["libraries"][1]["paths"][0]["status"], "online");
    let extra_url = format!("{ADMIN_LIBRARIES}/extra");
    let deleted = ok(admin.send("DELETE", &extra_url, "").await).await;
    assert_eq!(deleted["libraries"].as_array().unwrap().len(), 1);
    let recreated = json_body(admin.post(ADMIN_LIBRARIES, extra).await, Status::CREATED).await;
    assert_eq!(recreated["libraries"][1]["paths"][0], unknown("repo"));
    wait_for_library_scan(&state, "extra").await;
}

#[tokio::test]
async fn library_writes_persist_and_immediately_replace_the_public_catalog() {
    let fixture = AdminFixture::new();
    let added = mkdir(fixture.temp.path(), "second/added");
    let updated = mkdir(fixture.temp.path(), "third/updated");
    fs::write(added.join("game.exe"), []).unwrap();
    fs::write(updated.join("game.exe"), []).unwrap();
    let added_id = compute_item_id("extra", &added);
    let updated_id = compute_item_id("extra", &updated);
    let meta = mkdir(&fixture.data.join("meta"), &updated_id).join("meta.json");
    fs::write(&meta, r#"{"schema_version":1,"title":"Retained metadata"}"#).unwrap();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let url = format!("{ADMIN_LIBRARIES}/extra");
    for (method, path, payload, status, library_count, game_id) in [
        (
            "POST",
            ADMIN_LIBRARIES,
            r#"{"id":"extra","name":"Added","paths":["second","second"]}"#,
            Status::CREATED,
            2,
            Some(added_id.as_str()),
        ),
        (
            "PUT",
            &url,
            r#"{"name":"Updated","paths":["third"]}"#,
            Status::OK,
            2,
            Some(updated_id.as_str()),
        ),
        ("DELETE", &url, "", Status::OK, 1, None),
    ] {
        let response = admin.send(method, path, payload).await;
        let body = json_body(response, status).await;
        assert_eq!(body["config_mode"], "file");
        assert_eq!(body["config_writable"], true);
        assert_eq!(body["library_count"], library_count);
        assert!(body["scanned_at"].as_str().unwrap().ends_with('Z'));
        assert!(body["duration_ms"].as_u64().is_some());
        assert_eq!(body["scan_errors"], json!([]));
        assert_eq!(body["libraries"].as_array().unwrap().len(), library_count);
        if method == "POST" {
            assert_eq!(body["libraries"][1]["name"], "Added");
            assert_eq!(body["libraries"][1]["paths"].as_array().unwrap().len(), 1);
            assert_eq!(
                body["libraries"][1]["paths"][0]["raw"],
                fixture
                    .temp
                    .path()
                    .join("second")
                    .to_string_lossy()
                    .as_ref()
            );
            wait_for_library_scan_via_api(router.clone(), "extra").await;
        } else if method == "PUT" {
            assert_eq!(body["libraries"][1]["id"], "extra");
            assert_eq!(body["libraries"][1]["name"], "Updated");
            assert_eq!(
                body["libraries"][1]["paths"][0]["raw"],
                fixture.temp.path().join("third").to_string_lossy().as_ref()
            );
            wait_for_library_scan_via_api(router.clone(), "extra").await;
        }
        let persisted = fixture.router(true, false);
        for instance in [router.clone(), persisted] {
            let response = Client::new(&instance).admin().get(GAMES).await;
            let games = ok(response).await;
            let games = games["games"].as_array().unwrap();
            assert_eq!(games.len(), library_count);
            for id in [&added_id, &updated_id] {
                assert_eq!(
                    games.iter().any(|game| game["id"] == id.as_str()),
                    game_id == Some(id.as_str()),
                );
            }
        }
        let response = admin.get(GAMES).await;
        let latest_etag = response.headers()[header::ETAG].clone();
        if method == "DELETE" {
            assert_eq!(
                latest_etag,
                scoped_etag(body["etag"].as_str().unwrap(), "all")
            );
        }
    }
    assert!(added.is_dir());
    assert!(updated.is_dir());
    assert!(meta.is_file());
}

#[tokio::test]
async fn invalid_library_writes_leave_config_and_index_intact() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let before = fs::read(&fixture.config_path).unwrap();
    let admin = Client::new(&router).admin();
    let etag = admin.get(GAMES).await.headers()[header::ETAG].clone();
    let local = format!("{ADMIN_LIBRARIES}/local");
    let missing = format!("{ADMIN_LIBRARIES}/missing");
    for (method, url, payload, status, code) in [
        (
            "POST",
            ADMIN_LIBRARIES,
            r#"{"id":"local","name":"","paths":[]}"#,
            Status::CONFLICT,
            "LIBRARY_EXISTS",
        ),
        (
            "POST",
            ADMIN_LIBRARIES,
            r#"{"id":"Invalid","name":"Games","paths":["repo"]}"#,
            Status::BAD_REQUEST,
            "INVALID_LIBRARY",
        ),
        (
            "POST",
            ADMIN_LIBRARIES,
            r#"{"id":"extra","name":"  ","paths":["repo"]}"#,
            Status::BAD_REQUEST,
            "INVALID_LIBRARY",
        ),
        (
            "PUT",
            &local,
            r#"{"name":"Games","paths":["  "]}"#,
            Status::BAD_REQUEST,
            "INVALID_LIBRARY",
        ),
        (
            "PUT",
            &local,
            r#"{"name":"Games","paths":[]}"#,
            Status::BAD_REQUEST,
            "INVALID_LIBRARY",
        ),
        (
            "PUT",
            &missing,
            r#"{"name":"Games","paths":["repo"]}"#,
            Status::NOT_FOUND,
            "NOT_FOUND",
        ),
        ("DELETE", &missing, "", Status::NOT_FOUND, "NOT_FOUND"),
        (
            "DELETE",
            &local,
            "",
            Status::BAD_REQUEST,
            "LAST_LIBRARY_FORBIDDEN",
        ),
    ] {
        assert_error(admin.send(method, url, payload).await, status, code).await;
    }
    assert_eq!(fs::read(&fixture.config_path).unwrap(), before);
    assert_eq!(admin.get(GAMES).await.headers()[header::ETAG], etag);
}

#[tokio::test]
async fn deleted_toml_library_stays_deleted_after_restart() {
    let fixture = AdminFixture::new();
    let mut config = fs::read_to_string(&fixture.config_path).unwrap();
    config.push_str("[[libraries]]\nid = 'keep'\nname = 'Keep'\npaths = ['second']\n");
    mkdir(fixture.temp.path(), "second");
    fs::write(&fixture.config_path, &config).unwrap();

    let state = fixture.state(true, false);
    assert!(state.read_catalog().get_game(&fixture.id).is_some());
    let response = Client::new(&build_app(state))
        .admin()
        .delete(&format!("{ADMIN_LIBRARIES}/local"))
        .await;
    assert_eq!(response.status(), Status::OK);
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), config);

    let restarted = fixture.state(true, false);
    let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
    assert!(db.libraries_seeded().unwrap());
    assert!(db.get_library("local").unwrap().is_none());
    assert_eq!(restarted.read_catalog().libraries[0].id, "keep");
    assert!(restarted.read_catalog().get_game(&fixture.id).is_none());
}

#[test]
fn restart_reads_sqlite_without_sources_or_meta_and_recovers_after_db_removal() {
    let fixture = AdminFixture::new();
    let config = fs::read_to_string(&fixture.config_path)
        .unwrap()
        .replace("paths = ['repo']", "paths = ['repo', 'missing']");
    fs::write(&fixture.config_path, config).unwrap();
    let cover = mkdir(&fixture.data.join("libraries"), "local").join("cover.png");
    let poster = mkdir(&fixture.meta_dir(), "assets").join("cover_p.png");
    fs::write(&cover, IMAGE).unwrap();
    fs::write(&poster, IMAGE).unwrap();
    let meta = fixture.meta_dir().join("meta.json");
    fs::write(
        &meta,
        r#"{
        "schema_version":1, "title":"Night Lake", "sort_title":"Lake",
        "version":"1.2", "summary":"A game",
        "launch":{"exe":"game.exe","args":"--windowed"},
        "steam":{"tags":["Deck"], "proton":{"tool":"GE"}},
        "external_ids":{"steam":"42"}
    }"#,
    )
    .unwrap();

    let state = fixture.state(true, false);
    let initial = state.read_catalog().clone();
    let config = state.config.clone();
    drop(state);
    let offline = fixture.temp.path().join("offline");
    let source = fixture.root.parent().unwrap();
    let saved_meta = meta.with_extension("saved");
    fs::rename(source, &offline).unwrap();
    fs::rename(&meta, &saved_meta).unwrap();

    let (db, restarted, pending) = load_index(&config).unwrap();
    assert!(pending.is_empty());
    assert_eq!(restarted.etag, initial.etag);
    assert_eq!(restarted.scan_errors, initial.scan_errors);
    assert_eq!(restarted.scan_errors.len(), 1);
    assert_eq!(restarted.scanned_at, initial.scanned_at);
    assert_eq!(restarted.duration_ms, initial.duration_ms);
    assert_eq!(restarted.source_paths, initial.source_paths);
    assert_eq!(restarted.libraries, initial.libraries);
    let game = restarted.get_game(&fixture.id).unwrap();
    assert_eq!(game.title, "Night Lake");
    assert_eq!(game.assets.len(), 1);
    assert!(game
        .assets
        .iter()
        .any(|(slot, path)| slot.as_str() == "cover_p" && path == &poster));
    assert_eq!(restarted.libraries[0].cover_path.as_ref(), Some(&cover));
    assert_eq!(restarted.libraries[0].preview_covers.len(), 1);
    drop(db);

    fs::rename(&offline, source).unwrap();
    fs::rename(&saved_meta, &meta).unwrap();
    fs::remove_file(fixture.data.join("arcadock.db")).unwrap();
    let (db, catalog, pending) = load_index(&config).unwrap();
    assert!(catalog.games.is_empty());
    assert_eq!(pending, ["local"]);
    drop(db);
    let recovered = scanned_state((*config).clone());
    let recovered = recovered.read_catalog();
    assert_eq!(recovered.etag, initial.etag);
    assert_eq!(
        recovered.get_game(&fixture.id).unwrap().stored_metadata(),
        initial.get_game(&fixture.id).unwrap().stored_metadata()
    );
    assert_eq!(recovered.libraries, initial.libraries);
    assert_eq!(fs::read(cover).unwrap(), IMAGE);
    assert_eq!(fs::read(poster).unwrap(), IMAGE);
}

#[test]
fn cli_path_override_marks_only_default_pending() {
    let fixture = AdminFixture::new();
    let file_state = fixture.state(true, false);
    let first = fixture.state(true, true);
    let mut config = (*first.config).clone();
    let replacement = mkdir(fixture.temp.path(), "replacement");
    config.source = ConfigSource::SingleRepo(replacement.clone());
    let (db, _, pending) = load_index(&config).unwrap();
    assert_eq!(pending, ["default"]);
    assert_eq!(
        db.get_library("default").unwrap().unwrap().config.paths,
        [replacement]
    );
    assert!(db
        .get_library("local")
        .unwrap()
        .unwrap()
        .scan
        .last_scanned_at
        .is_some());
    drop((file_state, first, db));

    let state = scanned_state(config);
    let catalog = state.read_catalog();
    assert_eq!(catalog.games.len(), 1);
    assert_eq!(catalog.games[0].library_id, "local");
}

#[tokio::test]
async fn library_writes_use_sqlite_without_reopening_toml() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let invalid = "admin_token = 'fixture-token' junk";
    fs::write(&fixture.config_path, invalid).unwrap();
    let response = Client::new(&router)
        .admin()
        .post(
            ADMIN_LIBRARIES,
            r#"{"id":"extra","name":"Games","paths":["repo"]}"#,
        )
        .await;
    assert_eq!(response.status(), Status::CREATED);
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), invalid);
}

#[tokio::test]
async fn single_repo_library_routes_are_read_only() {
    let fixture = AdminFixture::new();
    fs::write(fixture.root.join("game.exe"), []).unwrap();
    let router = fixture.router(true, true);
    let admin = Client::new(&router).admin();
    let response = admin.get(ADMIN_LIBRARIES).await;
    let body = ok(response).await;
    assert_eq!(body["config_mode"], "single_repo");
    assert_eq!(body["config_writable"], false);
    assert_eq!(body["libraries"][0]["id"], "default");
    assert_eq!(body["libraries"][0]["game_count"], 1);
    assert_eq!(
        body["libraries"][0]["paths"][0]["raw"],
        fixture.temp.path().join("repo").to_string_lossy().as_ref()
    );
    for (method, url) in [
        ("POST", ADMIN_LIBRARIES),
        ("PUT", "/api/v1/admin/libraries/default"),
        ("DELETE", "/api/v1/admin/libraries/default"),
    ] {
        assert_error(
            admin.send(method, url, "").await,
            Status::CONFLICT,
            "CONFIG_READONLY",
        )
        .await;
    }
}

async fn browse_as_admin(router: Router, path: &FsPath) -> Response {
    let encoded: String = path
        .to_str()
        .unwrap()
        .bytes()
        .map(|byte| format!("%{byte:02X}"))
        .collect();
    Client::new(&router)
        .admin()
        .get(&format!("{ADMIN_DIRS}?path={encoded}"))
        .await
}

#[tokio::test]
async fn directory_browser_returns_roots_and_rejects_missing_or_file_paths() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let empty = format!("{ADMIN_DIRS}?path=");
    for url in [ADMIN_DIRS, &empty] {
        let response = Client::new(&router).admin().get(url).await;
        let body = ok(response).await;
        assert_eq!(body["current"], Value::Null);
        assert_eq!(body["parent"], Value::Null);
        let roots = body["entries"].as_array().unwrap();
        #[cfg(unix)]
        assert_eq!(
            roots,
            &[json!({"name": "/", "path": "/", "readable": true})]
        );
        #[cfg(windows)]
        {
            let drive = fixture.temp.path().ancestors().last().unwrap();
            assert!(roots
                .iter()
                .any(|root| root["path"] == drive.to_string_lossy().as_ref()));
        }
    }
    for path in [
        fixture.temp.path().join("missing"),
        fixture.config_path.clone(),
        fixture.config_path.join("child"),
    ] {
        assert_error(
            browse_as_admin(router.clone(), &path).await,
            Status::NOT_FOUND,
            "DIR_NOT_FOUND",
        )
        .await;
    }
}

#[tokio::test]
async fn directory_browser_sorts_and_limits_regular_subdirectories() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink as symlink_dir;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_dir;

    let fixture = AdminFixture::new();
    let folder = mkdir(fixture.temp.path(), "browse here");
    for index in (0..502).rev() {
        mkdir(&folder, &format!("dir-{index:03}"));
    }
    fs::write(folder.join("a-file"), b"fixture").unwrap();
    let link = folder.join("a-link");
    if let Err(error) = symlink_dir(folder.join("dir-000"), &link) {
        assert!(
            cfg!(windows) && error.raw_os_error() == Some(1314),
            "{error}"
        );
        eprintln!("skipping directory symlink fixture: {error}");
    }
    let response = browse_as_admin(fixture.router(true, false), &folder).await;
    let body = ok(response).await;
    let current = normalize_path(&folder);
    assert_eq!(body["current"], current);
    assert_eq!(
        body["parent"],
        FsPath::new(&current)
            .parent()
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 500);
    for (index, entry) in entries.iter().enumerate() {
        let name = format!("dir-{index:03}");
        assert_eq!(entry["name"], name);
        assert_eq!(
            entry["path"],
            FsPath::new(&current).join(name).to_string_lossy().as_ref()
        );
        assert_eq!(entry["readable"], true);
    }
}

#[tokio::test]
async fn library_cover_lifecycle_validation_and_authorization() {
    let fixture = Fixture::new("Moon Folder");
    let admin_cookie = fixture.setup_admin_cookie().await;

    let guest = Client::new(&fixture.router());
    let admin = guest.cookie(&admin_cookie);
    create_user(&admin, "viewer", "viewer-password-1", &["indie"]).await;
    let cookie = login(&guest, "viewer", "viewer-password-1").await;
    let viewer = guest.cookie(&cookie);
    let admin_cover_url = "/api/v1/admin/libraries/pc/cover";
    let public_cover_url = "/api/v1/libraries/pc/cover";

    // No cover yet -> 404.
    assert_not_found(admin.get(public_cover_url).await).await;

    // Invalid image -> 400 INVALID_IMAGE.
    assert_error(
        admin.put(admin_cover_url, "not-an-image").await,
        Status::BAD_REQUEST,
        "INVALID_IMAGE",
    )
    .await;

    // Non-existent library -> 404.
    assert_not_found(
        admin
            .put("/api/v1/admin/libraries/missing/cover", IMAGE)
            .await,
    )
    .await;

    // Non-admin cannot upload/delete cover or rescan library.
    for (method, url) in [
        ("PUT", admin_cover_url),
        ("DELETE", admin_cover_url),
        ("POST", "/api/v1/admin/libraries/pc/rescan"),
    ] {
        assert_error(
            viewer.send(method, url, IMAGE).await,
            Status::FORBIDDEN,
            "FORBIDDEN",
        )
        .await;
    }

    // Upload PNG cover -> GET serves image with private cache headers.
    let before_etag = admin.get(GAMES).await.headers()[header::ETAG].clone();
    let upload = admin.put(admin_cover_url, IMAGE).await;
    let upload_body = ok(upload).await;
    let cover_url = upload_body["cover_url"].as_str().unwrap().to_owned();
    assert!(cover_url.starts_with("/api/v1/libraries/pc/cover?v="));
    let after_etag = admin.get(GAMES).await.headers()[header::ETAG].clone();
    assert_ne!(before_etag, after_etag);

    let cover_res = admin.get(&cover_url).await;
    assert_eq!(cover_res.status(), Status::OK);
    assert_eq!(cover_res.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        cover_res.headers()[header::CACHE_CONTROL],
        "private, max-age=300"
    );
    assert_eq!(cover_res.headers()[header::VARY], "Cookie");
    assert_eq!(body_bytes(cover_res).await.as_ref(), IMAGE);

    // Unauthorized user probing pc cover receives 404.
    assert_not_found(viewer.get(public_cover_url).await).await;

    // Replace with WebP cleans up old cover.png.
    let webp = b"RIFF\x00\x00\x00\x00WEBP";
    let replace = admin.put(admin_cover_url, webp.as_slice()).await;
    let cover_url_2 = ok(replace).await["cover_url"].as_str().unwrap().to_owned();
    assert_ne!(cover_url, cover_url_2);
    let dir = fixture.state.config.data_dir.join("libraries/pc");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(dir.join("cover.webp").is_file());

    // Delete is idempotent and clears cover_url.
    for _ in 0..2 {
        assert_eq!(
            ok(admin.delete(admin_cover_url).await).await,
            json!({"cover_url": null})
        );
    }
    assert_not_found(admin.get(public_cover_url).await).await;
}
