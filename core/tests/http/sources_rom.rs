use super::common::*;
use arcadock::{build_app, compute_item_id, Db};
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, StatusCode as Status};
use serde_json::{json, Value};
use std::fs;
use tower::ServiceExt;

#[tokio::test]
async fn categorized_games_and_component_downloads_use_the_scan_index() {
    let fixture = AdminFixture::new();
    let game = mkdir(fixture.temp.path(), "collection/PC/RPG/Series/Moon");
    fs::write(mkdir(&game, "base").join("game.exe"), b"game").unwrap();
    fs::write(mkdir(&game, "patch").join("update.bin"), b"update").unwrap();
    fs::write(
        mkdir(fixture.temp.path(), "collection/PC/RPGs/Other").join("other.exe"),
        [],
    )
    .unwrap();
    fs::write(
        &fixture.config_path,
        "[[libraries]]\nid = 'local'\nname = 'Games'\npaths = ['collection']\n[libraries.scan]\nuse_standard_package_layout = true\n",
    )
    .unwrap();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let all = admin.get(GAMES).await;
    let all_tag = all.headers()[header::ETAG].clone();
    assert_eq!(ok(all).await["games"].as_array().unwrap().len(), 2);

    let filtered_url = format!("{GAMES}?category=%20//pC//rPg/%20");
    let filtered = admin.get(&filtered_url).await;
    let filtered_tag = filtered.headers()[header::ETAG].clone();
    assert_ne!(all_tag, filtered_tag);
    let id = compute_item_id("local", &game);
    let body = ok(filtered).await;
    let games = body["games"].as_array().unwrap();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0]["id"], id);
    assert_eq!(games[0]["category_path"], json!(["PC", "RPG", "Series"]));
    for (category, tag, status) in [
        ("PC/RPG", &filtered_tag, Status::NOT_MODIFIED),
        ("PC/RPG", &all_tag, Status::OK),
        ("PC/RPGs", &filtered_tag, Status::OK),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::get(format!("{GAMES}?category={category}"))
                    .header(header::AUTHORIZATION, TOKEN)
                    .header(header::IF_NONE_MATCH, tag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }

    let url = format!("{GAMES}/{id}");
    let detail = admin.read(&url).await;
    assert_eq!(detail["category_path"], games[0]["category_path"]);
    assert_eq!(
        detail["components"],
        json!([
            {"name":"base","kind":"base","size_bytes":4,"file_count":1},
            {"name":"patch","kind":"patch","size_bytes":6,"file_count":1}
        ])
    );

    let download = format!("{url}/download");
    let response = admin.get(&format!("{download}?component=patch")).await;
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"Moon-patch.zip\"; filename*=UTF-8''Moon-patch.zip"
    );
    assert_archive(&archive_bytes(response).await, &[("update.bin", b"update")]);
    let whole = admin.get(&format!("{download}?component=%20")).await;
    assert_archive(
        &archive_bytes(whole).await,
        &[("base/game.exe", b"game"), ("patch/update.bin", b"update")],
    );
    for name in ["missing", "../other", "base/game.exe", "PATCH"] {
        assert_not_found(admin.get(&format!("{download}?component={name}")).await).await;
    }
}

#[tokio::test]
async fn archive_sources_extend_list_detail_and_scan_preview() {
    let fixture = archive_source_fixture();
    let admin = fixture.admin();
    let list = admin.read(GAMES).await;
    let games = list["games"].as_array().unwrap();
    assert_eq!(games.len(), 4);
    let preview = ok(admin
        .post(
            &format!("{ADMIN_LIBRARIES}/scan-preview"),
            r#"{"paths":["repo"],"scan":{"use_standard_package_layout":true}}"#,
        )
        .await)
    .await;
    assert_eq!(preview["total_games"], 4);
    for (path, folder, kind, format, file) in [
        ("original", "original", "directory", None, None),
        (
            "白色相簿2.7z",
            "白色相簿2",
            "archive",
            Some("7z"),
            Some("白色相簿2.7z"),
        ),
        (
            "Wrapped",
            "Wrapped",
            "archive",
            Some("tar.gz"),
            Some("Payload.TAR.GZ"),
        ),
        ("Game.part1.rar", "Game", "archive", Some("rar"), None),
    ] {
        let id = compute_item_id("local", &fixture.temp.path().join("repo").join(path));
        let item = games.iter().find(|item| item["id"] == id).unwrap();
        let detail = admin.read(&format!("{GAMES}/{id}")).await;
        for record in [item, &detail] {
            assert_eq!(record["source_kind"], kind);
            assert_eq!(record["folder_name"], folder);
            assert_eq!(
                record.get("archive_format"),
                format.map(Value::from).as_ref()
            );
        }
        assert_eq!(
            detail.get("source_file_name"),
            file.map(Value::from).as_ref()
        );
        assert!(item.get("source_file_name").is_none());
        let preview_item = preview["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["relative_path"] == path)
            .unwrap();
        assert_eq!(preview_item["source_kind"], kind);

        match path {
            "original" => {
                assert_eq!(
                    detail["components"],
                    json!([
                        {"name":"archive","kind":"archive","size_bytes":8,"file_count":1},
                    ])
                );
                let download = admin
                    .get(&format!("{GAMES}/{id}/download?component=archive"))
                    .await;
                assert_archive(&archive_bytes(download).await, &[("data.bin", b"dir data")]);
            }
            "Game.part1.rar" => assert_eq!(
                detail["components"],
                json!([
                    {"name":"Game.part1.rar","kind":"volume","size_bytes":16,"file_count":1},
                    {"name":"Game.part2.rar","kind":"volume","size_bytes":16,"file_count":1},
                ])
            ),
            _ => assert_eq!(detail["components"], json!([])),
        }
        if kind == "archive" {
            let url = format!("/api/v1/admin/games/{id}/executables");
            assert_eq!(admin.read(&url).await, json!({"executables": []}));
        }
    }
}

#[tokio::test]
async fn rom_platform_filters_scope_etags_and_metadata_overrides_restore_inference() {
    let fixture = rom_source_fixture();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let url = |platform: &str| format!("{GAMES}?platform={platform}");
    let switch = admin.get(&url("SWITCH")).await;
    let switch_etag = switch.headers()[header::ETAG].clone();
    let games = ok(switch).await;
    let switch_games = games["games"].as_array().unwrap();
    assert_eq!(switch_games.len(), 1);
    assert_eq!(switch_games[0]["platform"], "switch");
    assert_eq!(switch_games[0]["rom_format"], "nsp");
    let wrapped_id = switch_games[0]["id"].as_str().unwrap();
    let unassigned = admin.get(&url("Unassigned")).await;
    let unassigned_etag = unassigned.headers()[header::ETAG].clone();
    let unassigned = ok(unassigned).await;
    let unassigned = unassigned["games"].as_array().unwrap();
    assert_eq!(unassigned.len(), 1);
    assert_eq!(unassigned[0]["folder_name"], "Loose");
    assert_eq!(unassigned[0]["rom_format"], "zip");
    assert!(unassigned[0].get("platform").is_none());
    assert_ne!(switch_etag, unassigned_etag);
    assert_ne!(admin.get(GAMES).await.headers()[header::ETAG], switch_etag);
    for (platform, etag, status) in [
        ("switch", &switch_etag, Status::NOT_MODIFIED),
        ("gba", &switch_etag, Status::OK),
        ("NoNe", &unassigned_etag, Status::NOT_MODIFIED),
    ] {
        let request = Request::get(url(platform))
            .header(header::AUTHORIZATION, TOKEN)
            .header(header::IF_NONE_MATCH, etag)
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status, "{platform}");
        if platform == "gba" {
            let games = ok(response).await;
            assert_eq!(games["games"].as_array().unwrap().len(), 1);
            assert_eq!(games["games"][0]["platform"], "gba");
            assert_eq!(games["games"][0]["rom_format"], "gba");
        }
    }

    let ps3 = admin.read(&url("ps3")).await;
    assert_eq!(ps3["games"][0]["source_kind"], "directory");
    assert!(ps3["games"][0].get("rom_format").is_none());
    for id in [wrapped_id, ps3["games"][0]["id"].as_str().unwrap()] {
        let path = format!("/api/v1/admin/games/{id}/executables");
        assert_eq!(admin.read(&path).await, json!({"executables": []}));
    }

    let meta_url = format!("/api/v1/admin/games/{wrapped_id}/meta");
    let detail_url = format!("{GAMES}/{wrapped_id}");
    let meta_path = fixture.data.join("meta").join(wrapped_id).join("meta.json");
    for clear in [Value::Null, json!("  ")] {
        let detail = ok(admin.put(&meta_url, r#"{"platform":" GBA "}"#).await).await;
        assert_eq!(detail["platform"], "gba");
        assert_eq!(detail["platform_override"], "gba");
        assert_eq!(admin.read(&detail_url).await, detail);
        assert_eq!(admin.read(&url("switch")).await["games"], json!([]));
        let stored = fs::read(&meta_path).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&stored).unwrap()["platform"],
            "gba"
        );
        assert_error(
            admin.put(&meta_url, r#"{"platform":"unknown"}"#).await,
            Status::BAD_REQUEST,
            "INVALID_META",
        )
        .await;
        assert_eq!(fs::read(&meta_path).unwrap(), stored);

        let detail = ok(admin
            .put(&meta_url, json!({"platform": clear}).to_string())
            .await)
        .await;
        assert_eq!(detail["platform"], "switch");
        assert!(detail.get("platform_override").is_none());
        assert_eq!(admin.read(&detail_url).await, detail);
        let stored: Value = serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        assert!(stored.get("platform").is_none());
    }
}

#[tokio::test]
async fn library_scan_settings_persist_and_trigger_a_scan_without_path_changes() {
    let fixture = AdminFixture::new();
    mkdir(fixture.temp.path(), "extra/Group/Moon");
    let router = fixture.router(true, false);
    let url = format!("{ADMIN_LIBRARIES}/extra");
    for (method, path, payload, status, mode) in [
        (
            "POST",
            ADMIN_LIBRARIES,
            r#"{"id":"extra","name":"Extra","paths":["extra"],"scan":{"mode":"flat"}}"#,
            Status::CREATED,
            "flat",
        ),
        (
            "PUT",
            url.as_str(),
            r#"{"name":"Extra","paths":["extra"],"scan":{"mode":"fixed_depth","depth":2}}"#,
            Status::OK,
            "fixed_depth",
        ),
        (
            "PUT",
            url.as_str(),
            r#"{"name":"Renamed","paths":["extra"]}"#,
            Status::OK,
            "fixed_depth",
        ),
    ] {
        let response = Client::new(&router)
            .admin()
            .send(method, path, payload)
            .await;
        let body = json_body(response, status).await;
        assert_eq!(body["libraries"][1]["scan"]["mode"], mode);
        let db = Db::open(&fixture.data.join("arcadock.db")).unwrap();
        let saved = db.get_library("extra").unwrap().unwrap().config;
        assert_eq!(json!(saved.scan.mode), mode);
        if mode == "fixed_depth" {
            assert_eq!(saved.scan.depth, Some(2));
        }
        for attempt in 0..100 {
            let response = Client::new(&router).admin().get(ADMIN_LIBRARIES).await;
            let body = ok(response).await;
            let library = &body["libraries"][1];
            assert_eq!(library["scan"]["mode"], mode);
            if library["scanning"] == false {
                let query = format!("{GAMES}?library=extra");
                let games = ok(Client::new(&router).admin().get(&query).await).await;
                let expected = if mode == "flat" { "Group" } else { "Moon" };
                assert_eq!(games["games"][0]["folder_name"], expected);
                break;
            }
            assert!(attempt < 99, "background scan did not finish");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn rom_library_crud_rescans_when_content_type_or_platform_changes() {
    let fixture = AdminFixture::new();
    for path in ["mixed", "fixed"] {
        fs::write(mkdir(fixture.temp.path(), path).join("Game.zip"), b"rom").unwrap();
    }
    let state = fixture.state(true, false);
    let admin = Client::new(&build_app(state.clone())).admin();
    for (id, payload, platform) in [
        (
            "mixed",
            r#"{"id":"mixed","name":"Mixed","paths":["mixed"],"content_type":"rom"}"#,
            None,
        ),
        (
            "fixed",
            r#"{"id":"fixed","name":"Fixed","paths":["fixed"],"content_type":"rom","platform":" Switch "}"#,
            Some("switch"),
        ),
    ] {
        json_body(admin.post(ADMIN_LIBRARIES, payload).await, Status::CREATED).await;
        wait_for_library_scan(&state, id).await;
        for route in [LIBRARIES, ADMIN_LIBRARIES] {
            let list = admin.read(route).await;
            let library = list["libraries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|lib| lib["id"] == id)
                .unwrap();
            assert_eq!(library["content_type"], "rom");
            assert_eq!(library.get("platform").and_then(Value::as_str), platform);
        }
        let games = admin.read(&format!("{GAMES}?library={id}")).await;
        assert_eq!(games["games"][0]["source_kind"], "rom");
        assert_eq!(
            games["games"][0].get("platform").and_then(Value::as_str),
            platform
        );
    }

    let url = format!("{ADMIN_LIBRARIES}/fixed");
    for (payload, content_type, platform, source_kind, game_platform) in [
        (json!({}), "rom", Some("switch"), "rom", Some("switch")),
        (json!({"platform": null}), "rom", None, "rom", None),
        (
            json!({"platform": " GBA "}),
            "rom",
            Some("gba"),
            "rom",
            Some("gba"),
        ),
        (json!({"content_type": "rom"}), "rom", None, "rom", None),
        (
            json!({"platform": "switch"}),
            "rom",
            Some("switch"),
            "rom",
            Some("switch"),
        ),
        (
            json!({"content_type": "pc"}),
            "pc",
            None,
            "archive",
            Some("pc"),
        ),
        (json!({"content_type": "rom"}), "rom", None, "rom", None),
    ] {
        let mut payload = payload;
        payload["name"] = json!("Renamed");
        payload["paths"] = json!(["fixed"]);
        ok(admin.put(&url, payload.to_string()).await).await;
        wait_for_library_scan(&state, "fixed").await;
        for route in [&url, &format!("{LIBRARIES}/fixed")] {
            let detail = admin.read(route).await;
            let lib = &detail["library"];
            assert_eq!(lib["content_type"], content_type, "{payload}");
            assert_eq!(
                lib.get("platform").and_then(Value::as_str),
                platform,
                "{payload}"
            );
        }
        let games = admin.read(&format!("{GAMES}?library=fixed")).await;
        assert_eq!(games["games"][0]["source_kind"], source_kind, "{payload}");
        assert_eq!(
            games["games"][0].get("platform").and_then(Value::as_str),
            game_platform,
            "{payload}"
        );
    }
    ok(admin.delete(&url).await).await;
    assert_not_found(admin.get(&url).await).await;
}

#[tokio::test]
async fn rom_scan_preview_normalizes_and_validates_platform() {
    let fixture = AdminFixture::new();
    fs::write(
        mkdir(fixture.temp.path(), "preview").join("Game.zip"),
        b"rom",
    )
    .unwrap();
    let admin = fixture.admin();
    let url = format!("{ADMIN_LIBRARIES}/scan-preview");
    for (payload, kind, platform) in [
        (
            r#"{"paths":["preview"],"platform":" Switch "}"#,
            "rom",
            Some("switch"),
        ),
        (
            r#"{"paths":["preview"],"content_type":"rom","platform":"  "}"#,
            "rom",
            None,
        ),
        (
            r#"{"paths":["preview"],"content_type":"rom","platform":" PC "}"#,
            "archive",
            Some("pc"),
        ),
    ] {
        let preview = ok(admin.post(&url, payload).await).await;
        assert_eq!(preview["total_games"], 1);
        let item = &preview["items"][0];
        assert_eq!(item["source_kind"], kind);
        assert_eq!(item.get("platform").and_then(Value::as_str), platform);
    }
    assert_error(
        admin
            .post(
                &url,
                r#"{"paths":["preview"],"content_type":"rom","platform":"unknown"}"#,
            )
            .await,
        Status::BAD_REQUEST,
        "INVALID_LIBRARY",
    )
    .await;
}

#[tokio::test]
async fn scan_preview_resolves_relative_paths_and_validates_requests() {
    let fixture = AdminFixture::new();
    fs::write(
        mkdir(fixture.temp.path(), "preview/RPG/Moon").join("game.exe"),
        [],
    )
    .unwrap();
    let router = fixture.router(true, false);
    let url = format!("{ADMIN_LIBRARIES}/scan-preview");
    let payload = r#"{"paths":["preview"]}"#;
    let admin = Client::new(&router).admin();
    let response = admin.post(&url, payload).await;
    let preview = ok(response).await;
    assert_eq!(preview["total_games"], 1);
    assert_eq!(preview["truncated"], false);
    assert_eq!(preview["errors"], json!([]));
    assert_eq!(preview["items"][0]["relative_path"], "RPG/Moon");
    assert_eq!(preview["items"][0]["category_path"], json!(["RPG"]));
    let games = admin.read(GAMES).await;
    assert_eq!(games["games"][0]["folder_name"], "original");

    for (payload, field) in [
        (
            r#"{"paths":["preview"],"scan":{"mode":"fixed_depth"}}"#,
            "depth",
        ),
        (
            r#"{"paths":["preview"],"scan":{"force_game_paths":["RPG/../Moon"]}}"#,
            "force_game_paths",
        ),
        (r#"{"paths":[]}"#, "paths"),
        (r#"{"paths":["  "]}"#, "paths"),
    ] {
        let response = admin.post(&url, payload).await;
        let error = json_body(response, Status::BAD_REQUEST).await;
        assert!(error["error"]["message"].as_str().unwrap().contains(field));
    }
}
