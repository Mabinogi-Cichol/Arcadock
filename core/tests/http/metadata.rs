use super::common::*;
use arcadock::{build_app, compute_item_id, load_from_cli, CliArgs, Db, ScraperConfig};
use axum::http::{header, StatusCode as Status};
use serde_json::{json, Value};
use std::fs;
use std::io;

#[tokio::test]
async fn m1_executables_are_authorized_sorted_and_limited() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink as symlink_file;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file;

    let fixture = AdminFixture::new();
    let bin = mkdir(&fixture.root, "bin");
    for name in ["z.EXE", "a.cmd", "ignore.txt"] {
        fs::write(fixture.root.join(name), "").unwrap();
    }
    fs::write(bin.join("a.BAT"), "").unwrap();
    fs::write(mkdir(&bin, "sub").join("start.Sh"), "").unwrap();
    let outside = fixture.temp.path().join("outside.exe");
    fs::write(&outside, "").unwrap();
    if let Err(error) = symlink_file(outside, fixture.root.join("linked.exe")) {
        assert!(
            cfg!(windows)
                && (error.raw_os_error() == Some(1314)
                    || error.kind() == io::ErrorKind::PermissionDenied),
            "{error}"
        );
        eprintln!("skipping executable symlink fixture requiring Windows privileges: {error}");
    }
    let url = fixture.edit_url("executables");
    let router = fixture.router(true, false);
    let setup = Client::new(&router).post(SETUP, SETUP_ADMIN).await;
    assert_eq!(setup.status(), Status::CREATED);
    for token in [None, Some("Bearer wrong")] {
        assert_error(
            Client::new(&router).with_auth(token).get(&url).await,
            Status::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;
    }
    assert_error(
        Client::new(&fixture.router(false, false))
            .admin()
            .get(&url)
            .await,
        Status::UNAUTHORIZED,
        "UNAUTHORIZED",
    )
    .await;
    let admin = Client::new(&router).admin();
    let response = admin.get(&url).await;
    let json = ok(response).await;
    assert_eq!(
        json["executables"],
        json!([
            {"path": "a.cmd", "working_dir": ""},
            {"path": "z.EXE", "working_dir": ""},
            {"path": "bin/a.BAT", "working_dir": "bin"},
            {"path": "bin/sub/start.Sh", "working_dir": "bin/sub"},
        ])
    );
    for i in 0..100 {
        fs::write(bin.join(format!("candidate-{i:03}.exe")), "").unwrap();
    }
    let response = admin.get(&url).await;
    let json = ok(response).await;
    let executables = json["executables"].as_array().unwrap();
    assert_eq!(executables.len(), 100);
    assert_eq!(executables[99]["path"], "bin/candidate-096.exe");
}

#[tokio::test]
async fn m2_saves_meta_and_immediately_updates_detail_and_etag() {
    let fixture = AdminFixture::new();
    fs::write(fixture.root.join("launch.exe"), "source").unwrap();
    mkdir(fixture.temp.path(), "repo/also-installed");
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let before = admin.get(GAMES).await.headers()[header::ETAG].clone();
    let response = admin.put(&fixture.edit_url("meta"), r#"{"schema_version":5,"title":"Updated","sort_title":"A Game","launch":{"exe":"launch.exe"}}"#).await;
    let updated = ok(response).await;
    assert_eq!(updated["title"], "Updated");
    assert_eq!(updated["launch"]["exe"], "launch.exe");
    assert_eq!(updated["file_count"], 1);
    let meta = fixture.meta_dir();
    let saved: Value = serde_json::from_slice(&fs::read(meta.join("meta.json")).unwrap()).unwrap();
    assert_eq!(saved["schema_version"], 1);
    let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
    let indexed = db
        .list_games(Some("local"))
        .unwrap()
        .into_iter()
        .find(|game| game.id == fixture.id)
        .unwrap()
        .metadata;
    assert!(indexed.has_metadata);
    assert_eq!(indexed.title, saved["title"].as_str().unwrap());
    assert_eq!(indexed.sort_title, saved["sort_title"].as_str().unwrap());
    assert_eq!(json!(indexed.launch), saved["launch"]);
    assert!(!meta.join("meta.json.tmp").exists());
    assert_eq!(admin.read(&fixture.public_url("")).await, updated);
    let response = admin.get(GAMES).await;
    let updated_etag = response.headers()[header::ETAG].clone();
    assert_ne!(updated_etag, before);
    assert_eq!(ok(response).await["games"][0]["id"], fixture.id);
    let response = admin.post(RESCAN, "").await;
    assert_eq!(
        scoped_etag(ok(response).await["etag"].as_str().unwrap(), "all"),
        updated_etag.to_str().unwrap()
    );
    assert_eq!(
        fs::read(fixture.root.join("launch.exe")).unwrap(),
        b"source"
    );
    assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 1);

    let config = load_from_cli(CliArgs {
        config: Some(fixture.config_path.clone()),
        data_dir: Some(fixture.root.join("nested-data")),
        admin_token: Some("fixture-token".into()),
        ..Default::default()
    })
    .unwrap();
    let router = build_app(scanned_state(config));
    let response = Client::new(&router)
        .admin()
        .put(&fixture.edit_url("meta"), "{}")
        .await;
    assert_error(response, Status::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR").await;
    assert!(!fixture.root.join("nested-data/meta").exists());
}

#[tokio::test]
async fn metadata_edit_waits_for_same_library_scan_to_publish() {
    let fixture = AdminFixture::new();
    let state = fixture.state(true, false);
    let scan_state = state.clone();
    let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let scan = tokio::task::spawn_blocking(move || {
        let lock = scan_state.library_write_lock("local");
        let _guard = lock.lock().unwrap();
        let library = db.get_library("local").unwrap().unwrap().config;
        locked_tx.send(()).unwrap();
        release_rx.blocking_recv().unwrap();
        scan_state.scan_library(&library).unwrap();
    });
    locked_rx.await.unwrap();
    let edit_url = fixture.edit_url("meta");
    let mut edit = tokio::spawn(async move {
        Client::new(&build_app(state))
            .admin()
            .put(&edit_url, r#"{"title":"After scan"}"#)
            .await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut edit)
            .await
            .is_err()
    );
    assert!(!fixture.meta_dir().join("meta.json").exists());

    release_tx.send(()).unwrap();
    scan.await.unwrap();
    assert_eq!(edit.await.unwrap().status(), Status::OK);
    let restarted = fixture.state(true, false);
    assert_eq!(
        restarted
            .read_catalog()
            .get_game(&fixture.id)
            .unwrap()
            .title,
        "After scan"
    );
}

#[tokio::test]
async fn m3_rejects_unsafe_launch_paths_before_writing() {
    let fixture = AdminFixture::new();
    let admin = fixture.admin();
    let response = admin
        .put(
            &fixture.edit_url("meta"),
            r#"{"launch":{"exe":"../secret.exe"}}"#,
        )
        .await;
    assert_error(response, Status::BAD_REQUEST, "INVALID_META").await;
    assert!(!fixture.data.join("meta").exists());
}

#[tokio::test]
async fn m4_repairs_bad_meta_and_clears_game_scan_error() {
    let fixture = AdminFixture::new();
    let broken = mkdir(fixture.temp.path(), "repo/other-broken");
    let other_id = compute_item_id("local", &broken);
    let other_meta = mkdir(&fixture.data.join("meta"), &other_id);
    fs::write(other_meta.join("meta.json"), "{broken").unwrap();
    fs::create_dir_all(fixture.meta_dir()).unwrap();
    fs::write(fixture.meta_dir().join("meta.json"), "{broken").unwrap();
    let router = fixture.router(true, false);
    let overview = "/api/v1/admin/overview";
    let admin = Client::new(&router).admin();
    assert_eq!(
        admin.read(overview).await["scan_errors"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let response = admin
        .put(&fixture.edit_url("meta"), r#"{"title":"Repaired"}"#)
        .await;
    assert_eq!(ok(response).await["title"], "Repaired");
    let body = admin.read(overview).await;
    assert_eq!(body["scan_errors"].as_array().unwrap().len(), 1);
    assert_eq!(body["scan_errors"][0]["item_id"], other_id);
    let body = admin.read(LIBRARIES).await;
    assert_eq!(body["libraries"][0]["error_count"], 1);
    let restarted = fixture.state(true, false);
    assert_eq!(restarted.read_catalog().scan_errors.len(), 1);
    assert_eq!(restarted.read_catalog().libraries[0].error_count, 1);
}

#[tokio::test]
async fn m5_uploads_and_replaces_images_with_size_and_format_validation() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let url = fixture.edit_url("assets/cover_p");
    let admin = Client::new(&router).admin();
    assert_not_found(admin.put(&fixture.edit_url("assets/invalid"), IMAGE).await).await;
    assert_error(
        admin.put(&url, "invalid").await,
        Status::BAD_REQUEST,
        "INVALID_IMAGE",
    )
    .await;
    let mut max_image = vec![0; MAX_IMAGE_BYTES + 1];
    max_image[..IMAGE.len()].copy_from_slice(IMAGE);
    assert_error(
        admin.put(&url, max_image.clone()).await,
        Status::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    )
    .await;
    max_image.pop();
    assert!(!fixture.data.join("meta").exists());

    let public = fixture.public_url("/assets/cover_p");
    let assets = fixture.meta_dir().join("assets");
    let mut etag = admin.get(GAMES).await.headers()[header::ETAG].clone();
    for (ext, image) in [
        ("png", max_image.as_slice()),
        ("jpg", &b"\xff\xd8\xffjpeg"[..]),
        ("webp", &b"RIFF\x00\x00\x00\x00WEBP"[..]),
    ] {
        let response = admin.put(&url, image.to_vec()).await;
        assert_eq!(ok(response).await, json!({"assets":{"cover_p":public}}));
        assert_eq!(
            fs::read(assets.join(format!("cover_p.{ext}"))).unwrap(),
            image
        );
        assert_eq!(fs::read_dir(&assets).unwrap().count(), 1);
        let current = admin.get(GAMES).await.headers()[header::ETAG].clone();
        assert_ne!(current, etag);
        etag = current;
    }
    assert_eq!(
        body_bytes(admin.get(&public).await).await,
        b"RIFF\x00\x00\x00\x00WEBP".as_slice()
    );
}

#[tokio::test]
async fn m6_deletes_assets_and_updates_etag_idempotently() {
    let fixture = AdminFixture::new();
    let images = mkdir(&fixture.meta_dir(), "assets");
    fs::write(images.join("logo.png"), IMAGE).unwrap();
    fs::write(images.join("logo.jpeg"), b"\xff\xd8\xff").unwrap();
    fs::write(images.join("icon.png"), IMAGE).unwrap();
    let admin = fixture.admin();
    let before = admin.get(GAMES).await.headers()[header::ETAG].clone();
    let url = fixture.edit_url("assets/logo");
    let expected = json!({"assets":{"icon":fixture.public_url("/assets/icon")}});
    let first = admin.delete(&url).await;
    assert_eq!(ok(first).await, expected);
    let after = admin.get(GAMES).await.headers()[header::ETAG].clone();
    assert_ne!(before, after);
    assert_not_found(admin.get(&fixture.public_url("/assets/logo")).await).await;
    let second = admin.delete(&url).await;
    assert_eq!(ok(second).await, expected);
    assert_eq!(admin.get(GAMES).await.headers()[header::ETAG], after);
    assert_eq!(fs::read_dir(images).unwrap().count(), 1);
}

#[tokio::test]
async fn metadata_api_reports_authoritative_languages_and_plugins() {
    let fixture = AdminFixture::new();
    let state = fixture.state(true, false);
    state.scraper.reload().await.unwrap();
    let router = build_app(state);
    let url = "/api/v1/meta";
    let admin = Client::new(&router).admin();
    let body = admin.read(url).await;
    assert_eq!(
        body["languages"],
        json!([
            "zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "fr", "es", "es-419", "ru", "pt-BR",
            "pt", "it", "pl", "tr", "nl", "uk", "th", "vi", "id"
        ])
    );
    assert_eq!(body["default_plugins"], json!(["steam", "vndb"]));
    let platforms = body["platforms"].as_array().unwrap();
    assert_eq!(platforms.len(), 32);
    assert_eq!(
        platforms
            .iter()
            .map(|platform| platform["id"].as_str().unwrap())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        32
    );
    assert!(platforms.iter().all(|platform| {
        ["id", "name", "short_name", "family"].iter().all(|field| {
            platform[*field]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        })
    }));
    assert!(platforms.contains(&json!({
        "id": "switch",
        "name": "Nintendo Switch",
        "short_name": "Switch",
        "family": "nintendo",
    })));
    let plugins = body["plugins"].as_array().unwrap();
    let steam = plugins
        .iter()
        .find(|plugin| plugin["id"] == "steam")
        .unwrap();
    assert_eq!(
        *steam,
        json!({
            "id": "steam",
            "name": "Steam",
            "enabled": true,
            "capabilities": ["metadata", "artwork"],
            "supported_platforms": [],
            "external_id_key": "steam",
            "id_patterns": [{"prefix": "appid", "separators": [":", "="], "include_prefix": false}],
        })
    );
    let vndb = plugins
        .iter()
        .find(|plugin| plugin["id"] == "vndb")
        .unwrap();
    assert_eq!(
        vndb["id_patterns"],
        json!([{"prefix": "v", "include_prefix": true}])
    );
    expect_status(admin.put(url, "{}").await, Status::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn system_settings_api_validates_persists_and_resolves_languages() {
    let fixture = Fixture::new("Language Game");
    let cookie = fixture.setup_admin_cookie().await;
    let path = SETTINGS;
    let guest = Client::new(&fixture.router());
    let update = |cookie, body| guest.with_cookie(cookie).put(path, body);
    let client = guest.cookie(&cookie);
    let read = || client.get(path);
    let resolve = |config| {
        fixture
            .state
            .resolve_scraper_config(config)
            .unwrap()
            .languages()
    };

    let valid = r#"{"metadata_language":"JAPANESE","metadata_fallback_language":"TCHINESE"}"#;
    expect_status(guest.get(path).await, Status::UNAUTHORIZED);
    expect_status(update(None, valid).await, Status::UNAUTHORIZED);
    assert_eq!(
        ok(read().await).await,
        json!({"metadata_language":"zh-Hans","metadata_fallback_language":"en"})
    );
    assert_eq!(resolve(ScraperConfig::default()), ["zh-Hans", "en"]);

    for invalid in [
        r#"{"metadata_language":"","metadata_fallback_language":"en"}"#,
        r#"{"metadata_language":"ja","metadata_fallback_language":"xx"}"#,
        r#"{"metadata_language":"ja","metadata_fallback_language":"en","theme":"dark"}"#,
    ] {
        expect_status(update(Some(&cookie), invalid).await, Status::BAD_REQUEST);
    }
    let expected = json!({"metadata_language":"ja","metadata_fallback_language":"zh-Hant"});
    assert_eq!(ok(update(Some(&cookie), valid).await).await, expected);
    assert_eq!(ok(read().await).await, expected);
    let reopened = Db::open(&fixture.state.config.data_dir.join("arcadock.db")).unwrap();
    assert_eq!(json!(reopened.system_settings().unwrap()), expected);

    assert_eq!(resolve(ScraperConfig::default()), ["ja", "zh-Hant"]);
    let config = ScraperConfig {
        language: Some("ko".into()),
        ..Default::default()
    };
    assert_eq!(resolve(config), ["ko", "zh-Hant"]);
    let config = ScraperConfig {
        fallback_language: Some("en".into()),
        ..Default::default()
    };
    assert_eq!(resolve(config), ["ja", "en"]);
    for fallback in ["", "TCHINESE"] {
        let config = ScraperConfig {
            language: Some("zh-Hant".into()),
            fallback_language: Some(fallback.into()),
            ..Default::default()
        };
        assert_eq!(resolve(config), ["zh-Hant"]);
    }

    for fallback in [" KOREANA ", ""] {
        let body = json!({"metadata_language":"ko","metadata_fallback_language":fallback});
        let response = client.put(path, body.to_string()).await;
        assert_eq!(
            ok(response).await,
            json!({"metadata_language":"ko","metadata_fallback_language":""})
        );
        assert_eq!(resolve(ScraperConfig::default()), ["ko"]);
    }
}

#[tokio::test]
async fn preferences_api_saves_only_theme_after_migrating_legacy_admin_languages() {
    let fixture = Fixture::new("Legacy Preferences");
    let cookie = fixture.setup_admin_cookie().await;
    let db_path = fixture.state.config.data_dir.join("arcadock.db");
    let raw = rusqlite::Connection::open(&db_path).unwrap();
    raw.execute("DELETE FROM app_meta WHERE key = 'system_settings'", [])
        .unwrap();
    raw.execute(
        "UPDATE users SET preferences_json = ?1 WHERE username = 'admin'",
        [r#"{"theme":"light","metadata_language":"japanese","metadata_fallback_language":"tchinese"}"#],
    ).unwrap();

    let state = scanned_state((*fixture.state.config).clone());
    let router = build_app(state);
    let read = |url| Client::new(&router).cookie(&cookie).get(url);
    let expected = json!({"metadata_language":"ja","metadata_fallback_language":"zh-Hant"});
    assert_eq!(ok(read(SETTINGS).await).await, expected);
    assert_eq!(
        ok(read(ME).await).await["user"]["preferences"],
        json!({"theme":"light"})
    );

    let path = "/api/v1/auth/preferences";
    let update = |cookie, body| Client::new(&router).with_cookie(cookie).put(path, body);
    let valid = r#"{"theme":"dark"}"#;
    expect_status(update(None, valid).await, Status::UNAUTHORIZED);
    for invalid in [
        r#"{"theme":"blue"}"#,
        r#"{"theme":"light","metadata_language":"ja"}"#,
        "{}",
    ] {
        expect_status(update(Some(&cookie), invalid).await, Status::BAD_REQUEST);
    }

    let updated = ok(update(Some(&cookie), valid).await).await;
    assert_eq!(updated["user"]["preferences"], json!({"theme":"dark"}));
    for path in ["/api/v1/auth/status", ME] {
        assert_eq!(
            ok(read(path).await).await["user"]["preferences"],
            json!({"theme":"dark"})
        );
    }
    let list = ok(read(USERS).await).await;
    assert_eq!(list["users"][0]["preferences"], json!({"theme":"dark"}));
    let saved: String = raw
        .query_row(
            "SELECT preferences_json FROM users WHERE username = 'admin'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap(),
        json!({"theme":"dark"})
    );
    let reopened = Db::open(&db_path).unwrap();
    assert_eq!(json!(reopened.system_settings().unwrap()), expected);
}
