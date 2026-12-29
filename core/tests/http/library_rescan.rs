use super::common::*;
use arcadock::build_app;
use axum::http::{header, StatusCode as Status};
use serde_json::json;
use std::fs;

#[tokio::test]
async fn a3_rescan_uses_database_config_and_replaces_catalog() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let before = admin.get(GAMES).await.headers()[header::ETAG].clone();
    mkdir(fixture.temp.path(), "repo/new");
    fixture.write_config("updated");
    let response = Client::new(&router)
        .bearer("bEaReR   fixture-token")
        .post(RESCAN, "")
        .await;
    let summary = ok(response).await;
    assert_eq!(summary["library_count"], 1);
    assert_eq!(summary["game_count"], 2);
    assert!(summary["scanned_at"].as_str().unwrap().ends_with('Z'));
    assert!(summary["duration_ms"].as_u64().is_some());
    assert_eq!(summary["scan_errors"], json!([]));
    let response = admin.get(GAMES).await;
    assert_ne!(response.headers()[header::ETAG], before);
    assert_eq!(
        response.headers()[header::ETAG],
        scoped_etag(summary["etag"].as_str().unwrap(), "all")
    );
    let games = ok(response).await;
    assert_eq!(games["games"][0]["title"], "new");
    assert_eq!(games["games"][1]["library_id"], "local");
}

#[tokio::test]
async fn a4_rescan_does_not_reopen_toml() {
    let fixture = AdminFixture::new();
    let admin = fixture.admin();
    let original = admin.get(GAMES).await;
    let etag = original.headers()[header::ETAG].clone();
    let original = body_bytes(original).await;
    fs::write(&fixture.config_path, "admin_token = 'fixture-token' junk").unwrap();

    let response = admin.post(RESCAN, "").await;
    assert_eq!(response.status(), Status::OK);
    let response = admin.get(GAMES).await;
    assert_eq!(response.headers()[header::ETAG], etag);
    assert_eq!(body_bytes(response).await, original);
}

#[tokio::test]
async fn a5_rescan_reloads_single_repo() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, true);
    fs::write(
        mkdir(fixture.temp.path(), "repo/another").join("game.exe"),
        [],
    )
    .unwrap();
    fs::remove_dir(&fixture.root).unwrap();
    let admin = Client::new(&router).admin();
    let response = admin.post(RESCAN, "").await;
    assert_eq!(ok(response).await["game_count"], 1);
    let games = admin.read(GAMES).await;
    assert_eq!(games["games"][0]["folder_name"], "another");
    assert_eq!(games["games"][0]["library_id"], "default");
}

#[tokio::test]
async fn rescan_single_library_supports_file_and_single_repo_modes() {
    let fixture = AdminFixture::new();
    let second = mkdir(fixture.temp.path(), "second");
    fs::write(mkdir(&second, "Keep").join("game.exe"), []).unwrap();
    fs::write(fixture.root.join("game.exe"), []).unwrap();
    fs::write(
        &fixture.config_path,
        "[[libraries]]\nid = 'local'\nname = 'Local'\npaths = ['repo']\n[[libraries]]\nid = 'extra'\nname = 'Extra'\npaths = ['second']\n",
    )
    .unwrap();
    let state = fixture.state(true, false);
    let router = build_app(state.clone());

    // Missing library returns 404.
    let admin = Client::new(&router).admin();
    assert_not_found(
        admin
            .post("/api/v1/admin/libraries/missing/rescan", "")
            .await,
    )
    .await;

    // Add games in both libraries, only rescan `local`.
    let added_local = mkdir(fixture.temp.path(), "repo/added-local");
    fs::write(added_local.join("game.exe"), [0u8; 64]).unwrap();
    fs::write(mkdir(&second, "NotScannedYet").join("game.exe"), []).unwrap();
    let res = admin.post("/api/v1/admin/libraries/local/rescan", "").await;
    let body = json_body(res, Status::ACCEPTED).await;
    assert_eq!(body["library_id"], "local");
    wait_for_library_scan(&state, "local").await;
    {
        let catalog = state.read_catalog();
        let local = catalog.get_library("local").unwrap();
        assert_eq!(local.game_count, 2);
        assert_eq!(local.total_size_bytes, 64);
        assert_eq!(catalog.get_library("extra").unwrap().game_count, 1);
    }

    let single_state = fixture.state(true, true);
    let single_res = Client::new(&build_app(single_state.clone()))
        .admin()
        .post("/api/v1/admin/libraries/default/rescan", "")
        .await;
    let single_body = json_body(single_res, Status::ACCEPTED).await;
    assert_eq!(single_body["library_id"], "default");
    wait_for_library_scan(&single_state, "default").await;
    let catalog = single_state.read_catalog();
    let library = catalog.get_library("default").unwrap();
    assert_eq!(library.game_count, 2);
    assert_eq!(library.total_size_bytes, 64);
}

#[tokio::test]
async fn rescan_returns_before_scan_and_rejects_duplicates_across_slug_and_id() {
    let fixture = AdminFixture::new();
    let state = fixture.state(true, false);
    let library_lock = state.library_write_lock("local");
    let (locked, ready) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let blocker = std::thread::spawn(move || {
        let _guard = library_lock.lock().unwrap();
        locked.send(()).unwrap();
        let _ = released.recv();
    });
    ready.await.unwrap();
    let router = build_app(state.clone());
    let admin = Client::new(&router).admin();
    let request = |url| admin.post(url, "");
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        request("/api/v1/admin/libraries/games/rescan"),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), Status::ACCEPTED);
    expect_status(
        request("/api/v1/admin/libraries/local/rescan").await,
        Status::CONFLICT,
    );
    for url in ["/api/v1/libraries/games", "/api/v1/admin/libraries/games"] {
        let detail = admin.read(url).await;
        assert_eq!(detail["library"]["id"], "local");
        assert_eq!(detail["library"]["scanning"], true);
    }
    assert!(state.scrape_jobs.list_jobs().is_empty());
    release.send(()).unwrap();
    blocker.join().unwrap();
    wait_for_library_scan(&state, "local").await;
    let response = admin.get("/api/v1/libraries/local").await;
    assert_eq!(ok(response).await["library"]["scanning"], false);
}

#[tokio::test]
async fn library_slugs_are_unique_validated_and_resolve_on_edit_and_read() {
    let fixture = AdminFixture::new();
    let state = fixture.state(true, false);
    let router = build_app(state.clone());
    let admin = Client::new(&router).admin();
    let send = |method, path, body| admin.send(method, path, body);
    for (id, expected) in [
        ("another", "games-2"),
        ("third", "games-3"),
        ("symbols", "symbols"),
        ("preview", "scan-preview-2"),
    ] {
        let name = match id {
            "symbols" => "!!!",
            "preview" => "Scan Preview",
            _ => "Games",
        };
        let response = send(
            "POST",
            ADMIN_LIBRARIES,
            json!({"id":id,"name":name,"paths":["repo"]}).to_string(),
        )
        .await;
        let body = json_body(response, Status::CREATED).await;
        assert_eq!(
            body["libraries"].as_array().unwrap().last().unwrap()["slug"],
            expected
        );
        wait_for_library_scan(&state, id).await;
    }
    for slug in ["games", "local", "scan-preview", "../unsafe", ""] {
        let body = json!({"name":"Games","paths":["repo"],"slug":slug}).to_string();
        let response = send("PUT", "/api/v1/admin/libraries/games-2", body).await;
        assert_eq!(response.status(), Status::BAD_REQUEST);
    }
    let body = json!({"name":"Games","paths":["repo"],"slug":"indie-games"}).to_string();
    let response = send("PUT", "/api/v1/admin/libraries/games-2", body).await;
    assert_eq!(response.status(), Status::OK);
    for key in ["another", "indie-games"] {
        let response = admin.get(&format!("/api/v1/libraries/{key}")).await;
        let detail = ok(response).await;
        assert_eq!(detail["library"]["id"], "another");
        assert_eq!(detail["library"]["slug"], "indie-games");
    }
    let by_id = admin.get("/api/v1/games?library=another").await;
    let by_slug = admin.get("/api/v1/games?library=indie-games").await;
    assert_eq!(ok(by_id).await, ok(by_slug).await);
    let response = send(
        "DELETE",
        "/api/v1/admin/libraries/indie-games",
        String::new(),
    )
    .await;
    assert_eq!(response.status(), Status::OK);
    assert_not_found(admin.get("/api/v1/libraries/another").await).await;
}

#[tokio::test]
async fn create_library_generates_internal_id_when_omitted_or_blank() {
    let fixture = AdminFixture::new();
    let dir_a = mkdir(fixture.temp.path(), "auto-a");
    fs::write(mkdir(&dir_a, "GameA").join("game.exe"), []).unwrap();
    let dir_b = mkdir(fixture.temp.path(), "auto-b");
    fs::write(mkdir(&dir_b, "GameB").join("game.exe"), []).unwrap();
    let router = fixture.router(true, false);

    // Omit `id` completely.
    let admin = Client::new(&router).admin();
    let body_a = json_body(
        admin
            .post(
                "/api/v1/admin/libraries",
                json!({ "name": "独立游戏", "paths": ["auto-a"] }).to_string(),
            )
            .await,
        Status::CREATED,
    )
    .await;
    let libs_a = body_a["libraries"].as_array().unwrap();
    let created_a = libs_a
        .iter()
        .find(|lib| lib["name"] == "独立游戏")
        .expect("created library should exist");
    let id_a = created_a["id"].as_str().unwrap().to_owned();
    assert!(id_a.starts_with("lib_"));
    assert_eq!(id_a.len(), 16);

    // Blank `id` also auto-generates a distinct ID.
    let body_b = json_body(
        admin
            .post(
                "/api/v1/admin/libraries",
                json!({ "id": "   ", "name": "复古怀旧", "paths": ["auto-b"] }).to_string(),
            )
            .await,
        Status::CREATED,
    )
    .await;
    let libs_b = body_b["libraries"].as_array().unwrap();
    let created_b = libs_b
        .iter()
        .find(|lib| lib["name"] == "复古怀旧")
        .expect("second created library should exist");
    let id_b = created_b["id"].as_str().unwrap().to_owned();
    assert!(id_b.starts_with("lib_"));
    assert_eq!(id_b.len(), 16);
    assert_ne!(id_a, id_b);

    for target_id in [&id_a, &id_b] {
        let mut finished = false;
        for _ in 0..100 {
            let res = admin.get(LIBRARIES).await;
            let libs = ok(res).await;
            if let Some(lib) = libs["libraries"]
                .as_array()
                .and_then(|arr| arr.iter().find(|item| item["id"] == target_id.as_str()))
            {
                if lib["scanning"] == false {
                    assert_eq!(lib["game_count"], 1);
                    finished = true;
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(finished, "background scan did not finish for {target_id}");
    }
}
