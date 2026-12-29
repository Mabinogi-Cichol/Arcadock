use super::common::*;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, StatusCode as Status};
use serde_json::json;
use std::fs;
use tower::ServiceExt;

#[tokio::test]
async fn r1_lists_libraries_in_config_order() {
    let fixture = Fixture::new("Moon Folder");
    let cookie = fixture.setup_admin_cookie().await;
    let client = Client::new(&fixture.router()).cookie(&cookie);
    let body = client.read(LIBRARIES).await;
    let rows = body["libraries"].as_array().unwrap();
    assert_eq!(body.as_object().unwrap().len(), 1);
    assert_eq!(rows.len(), 2);
    for (row, id, games, paths, errors, covers) in [
        (
            &rows[0],
            "pc",
            2,
            2,
            2,
            vec![fixture.url("/assets/cover_p")],
        ),
        (&rows[1], "indie", 1, 1, 0, vec![]),
    ] {
        assert_library_row(row, id, [games, paths, errors], &covers);
    }
}

#[tokio::test]
async fn r2_reports_scan_state_and_errors() {
    let fixture = Fixture::new("Moon Folder");
    let guest = Client::new(&fixture.router());
    let health = guest.read("/api/v1/health").await;
    assert_eq!(health, json!({"status": "ok", "initialized": false}));

    let cookie = fixture.setup_admin_cookie().await;
    let health = guest.read("/api/v1/health").await;
    assert_eq!(health, json!({"status": "ok", "initialized": true}));

    let response = guest.cookie(&cookie).get("/api/v1/admin/overview").await;
    let body = ok(response).await;
    let catalog = fixture.state.read_catalog();
    assert_eq!(body["library_count"], 2);
    assert_eq!(body["game_count"], 3);
    assert_eq!(body["scanned_at"], catalog.scanned_at);
    assert_eq!(body["etag"], catalog.etag);
    assert_eq!(body["legacy_token_configured"], false);
    let errors = body["scan_errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(errors.iter().any(|e| e["library_id"] == "pc"
        && e["path"].as_str().unwrap().ends_with("offline")
        && e["item_id"].is_null()
        && e["item_title"] == "offline"));
    assert!(errors.iter().any(|e| e["library_id"] == "pc"
        && e["path"].as_str().unwrap().ends_with("meta.json")
        && e["item_id"].is_string()
        && e["item_title"] == "Broken"));
    for error in errors {
        assert!(!error["reason"].as_str().unwrap().is_empty());
    }
}

#[tokio::test]
async fn r3_filters_games_and_only_exposes_public_fields() {
    let fixture = Fixture::new("Moon Folder");
    let cookie = fixture.setup_admin_cookie().await;
    for (query, titles) in [
        ("", &["Night Lake", "Broken", "Ridge"][..]),
        ("?library=pc", &["Night Lake", "Broken"]),
        ("?library=%20indie%20", &["Ridge"]),
        ("?q=nIgHt", &["Night Lake"]),
        ("?q=moOn%20fOlD", &["Night Lake"]),
        ("?q=DECK%20vER", &["Night Lake"]),
        ("?library=pc&q=%20DECK%20", &["Night Lake"]),
        ("?library=indie&q=deck", &[]),
        ("?library=%20&q=%20", &["Night Lake", "Broken", "Ridge"]),
    ] {
        let response = Client::new(&fixture.router())
            .cookie(&cookie)
            .get(&format!("{GAMES}{query}"))
            .await;
        let body = ok(response).await;
        let games = body["games"].as_array().unwrap();
        let actual: Vec<_> = games
            .iter()
            .map(|game| game["title"].as_str().unwrap())
            .collect();
        assert_eq!(actual, titles, "{query}");
        if actual.first() == Some(&"Night Lake") {
            fields(
                &games[0],
                [
                    ("/id", json!(fixture.id)),
                    ("/library_id", json!("pc")),
                    ("/folder_name", json!("Moon Folder")),
                    ("/source_kind", json!("directory")),
                    ("/platform", json!("pc")),
                    ("/title", json!("Night Lake")),
                    ("/version", json!("1.0")),
                    ("/size_bytes", json!(0)),
                    ("/file_count", json!(0)),
                    ("/category_path", json!([])),
                    ("/has_metadata", json!(true)),
                    ("/tags", json!(["Deck Verified"])),
                    ("/assets", json!({"cover_p":fixture.url("/assets/cover_p")})),
                ],
            );
            assert_eq!(games[0].as_object().unwrap().len(), 13);
        }
    }
    assert_not_found(
        Client::new(&fixture.router())
            .cookie(&cookie)
            .get(&format!("{GAMES}?library=unknown"))
            .await,
    )
    .await;
    let response = Client::new(&fixture.router())
        .cookie(&cookie)
        .get(&format!("{GAMES}?q=a&q=b"))
        .await;
    assert_eq!(
        json_body(response, Status::BAD_REQUEST).await["error"]["code"],
        "BAD_REQUEST"
    );
}

#[tokio::test]
async fn r4_negotiates_etag_and_preserves_cache_headers() {
    let fixture = Fixture::new("Moon Folder");
    let cookie = fixture.setup_admin_cookie().await;
    let initial = Client::new(&fixture.router())
        .cookie(&cookie)
        .get(GAMES)
        .await;
    assert_eq!(initial.status(), Status::OK);
    assert_eq!(
        initial.headers()[header::CACHE_CONTROL],
        "private, no-cache"
    );
    assert_eq!(initial.headers()[header::VARY], "Cookie");
    let etag = initial.headers()[header::ETAG].to_str().unwrap();
    let expected_etag = scoped_etag(&fixture.state.read_catalog().etag, "all");
    assert_eq!(etag, expected_etag);

    for (values, status) in [
        (vec![etag.to_owned()], Status::NOT_MODIFIED),
        (vec![format!("W/{etag}")], Status::NOT_MODIFIED),
        (
            vec![format!("\"old,tag\", W/{etag}, \"older\"")],
            Status::NOT_MODIFIED,
        ),
        (
            vec!["\"old\"".to_owned(), etag.to_owned()],
            Status::NOT_MODIFIED,
        ),
        (vec!["*".to_owned()], Status::NOT_MODIFIED),
        (vec!["W/\"*,old\"".to_owned()], Status::OK),
    ] {
        let mut request = Request::get(format!("{GAMES}?library=indie"))
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        for value in values {
            request
                .headers_mut()
                .append(header::IF_NONE_MATCH, value.parse().unwrap());
        }
        let response = fixture.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(response.headers()[header::ETAG], etag);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-cache"
        );
        assert_eq!(response.headers()[header::VARY], "Cookie");
        if status == Status::NOT_MODIFIED {
            assert!(body_bytes(response).await.is_empty());
        } else {
            assert_eq!(
                json_body(response, status).await["games"][0]["title"],
                "Ridge"
            );
        }
    }
}

#[tokio::test]
async fn r5_returns_complete_game_detail_or_json_404() {
    let fixture = Fixture::new("Moon Folder");
    let cookie = fixture.setup_admin_cookie().await;
    let client = Client::new(&fixture.router()).cookie(&cookie);
    let game = client.read(&fixture.url("")).await;
    fields(
        &game,
        [
            ("/id", json!(fixture.id)),
            ("/library_id", json!("pc")),
            ("/folder_name", json!("Moon Folder")),
            ("/source_kind", json!("directory")),
            ("/has_metadata", json!(true)),
            ("/title", json!("Night Lake")),
            ("/sort_title", json!("A Lake")),
            ("/version", json!("1.0")),
            ("/summary", json!("A game")),
            ("/size_bytes", json!(0)),
            ("/file_count", json!(0)),
            ("/download_url", json!(fixture.url("/download"))),
            ("/category_path", json!([])),
            ("/components", json!([])),
            ("/platform", json!("pc")),
            (
                "/launch",
                json!({"exe":"bin/run.exe","args":"","working_dir":"bin"}),
            ),
            ("/steam/tags", json!(["Deck Verified"])),
            ("/steam/proton/tool", json!("proton_experimental")),
            ("/steam/proton/env", json!({})),
            ("/steam/proton/launch_options", json!("")),
            ("/external_ids", json!({"steam":"42"})),
            ("/assets", json!({"cover_p":fixture.url("/assets/cover_p")})),
            ("/screenshots", json!([])),
        ],
    );
    assert_eq!(game.as_object().unwrap().len(), 20);
    assert_eq!(game["steam"].as_object().unwrap().len(), 2);
    assert_eq!(game["steam"]["proton"].as_object().unwrap().len(), 3);
    assert_not_found(client.get("/api/v1/games/missing").await).await;
}

#[tokio::test]
async fn r6_serves_asset_bytes_and_range_with_cache_headers() {
    let fixture = Fixture::new("Moon Folder");
    let cookie = fixture.setup_admin_cookie().await;
    let url = fixture.url("/assets/cover_p");
    let response = Client::new(&fixture.router())
        .cookie(&cookie)
        .get(&url)
        .await;
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, max-age=300"
    );
    assert_eq!(response.headers()[header::VARY], "Cookie");
    assert_eq!(
        response.headers()[header::CONTENT_LENGTH],
        IMAGE.len().to_string()
    );
    assert!(response.headers().contains_key(header::LAST_MODIFIED));
    assert_eq!(body_bytes(response).await.as_ref(), IMAGE);

    let request = Request::get(url)
        .header(header::COOKIE, &cookie)
        .header(header::RANGE, "bytes=0-3")
        .body(Body::empty())
        .unwrap();
    let response = fixture.router().oneshot(request).await.unwrap();
    assert_eq!(response.status(), Status::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, max-age=300"
    );
    assert_eq!(response.headers()[header::VARY], "Cookie");
    assert_eq!(body_bytes(response).await.as_ref(), &IMAGE[..4]);
}

#[tokio::test]
async fn r7_rejects_invalid_missing_and_non_file_assets() {
    let fixture = Fixture::new("Moon Folder");
    let cookie = fixture.setup_admin_cookie().await;
    for url in [
        fixture.url("/assets/not_a_slot"),
        fixture.url("/assets/%FF"),
        fixture.url("/assets/hero"),
        "/api/v1/games/missing/assets/cover_p".to_owned(),
    ] {
        assert_not_found(
            Client::new(&fixture.router())
                .cookie(&cookie)
                .get(&url)
                .await,
        )
        .await;
    }
    let url = fixture.url("/assets/cover_p");
    fs::remove_file(&fixture.cover).unwrap();
    assert_not_found(
        Client::new(&fixture.router())
            .cookie(&cookie)
            .get(&url)
            .await,
    )
    .await;
    fs::create_dir(&fixture.cover).unwrap();
    assert_not_found(
        Client::new(&fixture.router())
            .cookie(&cookie)
            .get(&url)
            .await,
    )
    .await;
}
