use super::common::*;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{header, StatusCode as Status};
use serde_json::{json, Value};
use std::net::SocketAddr;
use tower::ServiceExt;

#[tokio::test]
async fn a1_admin_unconfigured_token_allows_cookie_admin() {
    let fixture = AdminFixture::new();
    let router = fixture.router(false, false);
    let admin = Client::new(&router).admin();
    assert_error(
        admin.post(RESCAN, "").await,
        Status::SERVICE_UNAVAILABLE,
        "SETUP_REQUIRED",
    )
    .await;
    let setup = Client::new(&router).post(SETUP, SETUP_ADMIN).await;
    assert_eq!(setup.status(), Status::CREATED);
    let cookie = cookie_pair_from_response(&setup);
    let rescan_res = Client::new(&router).cookie(&cookie).post(RESCAN, "").await;
    assert_eq!(rescan_res.status(), Status::OK);
    assert_error(
        admin.post(RESCAN, "").await,
        Status::UNAUTHORIZED,
        "UNAUTHORIZED",
    )
    .await;
}

#[tokio::test]
async fn a2_admin_rejects_missing_or_invalid_credentials() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let setup = Client::new(&router).post(SETUP, SETUP_ADMIN).await;
    assert_eq!(setup.status(), Status::CREATED);
    for token in [
        None,
        Some("Basic fixture-token"),
        Some("Bearer"),
        Some("Bearer wrong"),
    ] {
        let response = Client::new(&router).with_auth(token).post(RESCAN, "").await;
        assert_eq!(
            response.headers()[header::WWW_AUTHENTICATE],
            "Bearer realm=\"arcadock\""
        );
        assert_error(response, Status::UNAUTHORIZED, "UNAUTHORIZED").await;
    }
}

#[tokio::test]
async fn a6_unknown_api_routes_return_json_404() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    for path in ["/api", "/api/", "/api/v1/not-exists"] {
        assert_not_found(Client::new(&router).get(path).await).await;
        assert_not_found(Client::new(&router).post(path, "").await).await;
    }
}

#[tokio::test]
async fn auth_setup_initializes_once_and_prevents_concurrent_race() {
    let fixture = Fixture::new("Race Game");
    let guest = Client::new(&fixture.router());
    let status = guest.read("/api/v1/auth/status").await;
    assert_eq!(
        status,
        json!({"initialized": false, "authenticated": false, "user": Value::Null})
    );
    assert_error(
        guest.get(GAMES).await,
        Status::SERVICE_UNAVAILABLE,
        "SETUP_REQUIRED",
    )
    .await;

    let r1 = fixture.router();
    let r2 = fixture.router();
    let payload = r#"{"username":"admin","display_name":"Admin","password":"strong-password-1"}"#;
    let (res1, res2) = tokio::join!(
        Client::new(&r1).post(SETUP, payload),
        Client::new(&r2).post(SETUP, payload),
    );
    let mut statuses = [res1.status(), res2.status()];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(statuses, [Status::CREATED, Status::CONFLICT]);

    let conflict = if res1.status() == Status::CONFLICT {
        res1
    } else {
        res2
    };
    assert_error(conflict, Status::CONFLICT, "ALREADY_INITIALIZED").await;
}

#[tokio::test]
async fn auth_cookie_attributes_and_csrf_protection() {
    let fixture = Fixture::new("Cookie Game");
    let setup_res = Client::new(&fixture.router())
        .post(
            SETUP,
            r#"{"username":"admin","password":"strong-password-1"}"#,
        )
        .await;
    assert_eq!(setup_res.status(), Status::CREATED);
    let set_cookie = setup_res.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.starts_with("arcadock_session="));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("Path=/"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Max-Age=34560000"));
    assert!(!set_cookie.contains("Secure"));
    let cookie = cookie_pair_from_response(&setup_res);

    // HTTPS via X-Forwarded-Proto attaches Secure; remember_me=false omits Max-Age.
    let login_req = Request::builder()
        .method("POST")
        .uri(LOGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-proto", "https, http")
        .body(Body::from(
            r#"{"username":"admin","password":"strong-password-1","remember_me":false}"#,
        ))
        .unwrap();
    let login_res = fixture.router().oneshot(login_req).await.unwrap();
    assert_eq!(login_res.status(), Status::OK);
    let login_cookie = login_res.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(login_cookie.contains("Secure"));
    assert!(!login_cookie.contains("Max-Age="));

    // Cross-origin Origin header rejected.
    let cross_origin = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "arcadock.local:8080")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .unwrap();
    assert_error(
        fixture.router().oneshot(cross_origin).await.unwrap(),
        Status::FORBIDDEN,
        "CSRF_REJECTED",
    )
    .await;

    // Sec-Fetch-Site: cross-site rejected when Origin absent.
    let sec_fetch = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/logout")
        .header(header::COOKIE, &cookie)
        .header("sec-fetch-site", "cross-site")
        .body(Body::empty())
        .unwrap();
    assert_error(
        fixture.router().oneshot(sec_fetch).await.unwrap(),
        Status::FORBIDDEN,
        "CSRF_REJECTED",
    )
    .await;

    // Same-origin matching X-Forwarded-Host allowed.
    let same_origin = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/logout")
        .header(header::COOKIE, &cookie)
        .header("x-forwarded-host", "Games.Example.COM")
        .header(header::ORIGIN, "https://games.example.com:443")
        .body(Body::empty())
        .unwrap();
    let logout_res = fixture.router().oneshot(same_origin).await.unwrap();
    assert_eq!(logout_res.status(), Status::OK);
    let clear = logout_res.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(clear.contains("Max-Age=0"));
    assert_eq!(clear.split(';').next().unwrap(), "arcadock_session=");
}

#[tokio::test]
async fn auth_login_rate_limits_after_ten_failures() {
    let fixture = Fixture::new("Rate Limit");
    let _ = fixture.setup_admin_cookie().await;
    for _ in 0..10 {
        let res = Client::new(&fixture.router())
            .post(LOGIN, r#"{"username":"admin","password":"wrong-password"}"#)
            .await;
        assert_error(res, Status::UNAUTHORIZED, "INVALID_CREDENTIALS").await;
    }
    let blocked = Client::new(&fixture.router())
        .post(LOGIN, r#"{"username":"admin","password":"admin-pass-123"}"#)
        .await;
    assert_error(blocked, Status::TOO_MANY_REQUESTS, "RATE_LIMITED").await;
}

#[tokio::test]
async fn auth_login_scopes_lockout_to_socket_peer() {
    let fixture = Fixture::new("Peer Rate Limit");
    let _ = fixture.setup_admin_cookie().await;
    let router = fixture.router();
    let login = |peer: &str, password: &str, forwarded: &str| {
        let mut request = Request::builder()
            .method("POST")
            .uri(LOGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", forwarded)
            .body(Body::from(
                json!({"username": "admin", "password": password}).to_string(),
            ))
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        router.clone().oneshot(request)
    };

    for _ in 0..10 {
        let failure = login("192.0.2.1:1000", "wrong-password", "192.0.2.2")
            .await
            .unwrap();
        assert_error(failure, Status::UNAUTHORIZED, "INVALID_CREDENTIALS").await;
    }
    let blocked = login("192.0.2.1:2000", "admin-pass-123", "192.0.2.3")
        .await
        .unwrap();
    assert_error(blocked, Status::TOO_MANY_REQUESTS, "RATE_LIMITED").await;
    let allowed = login("192.0.2.2:1000", "admin-pass-123", "192.0.2.1")
        .await
        .unwrap();
    assert_eq!(allowed.status(), Status::OK);
}

#[tokio::test]
async fn auth_user_cannot_access_unauthorized_libraries_or_admin_routes() {
    let fixture = Fixture::new("Moon Folder");
    let admin_cookie = fixture.setup_admin_cookie().await;

    let guest = Client::new(&fixture.router());
    let create_res = guest
        .cookie(&admin_cookie)
        .post(
            USERS,
            r#"{
            "username": "deck",
            "display_name": "Steam Deck",
            "password": "deck-password-1",
            "role": "user",
            "library_access": {"mode": "selected", "library_ids": ["indie"]}
        }"#,
        )
        .await;
    let created = json_body(create_res, Status::CREATED).await;
    assert!(created["user"].get("password_hash").is_none());

    let login_res = guest
        .post(
            LOGIN,
            r#"{"username":"deck","password":"deck-password-1","remember_me":true}"#,
        )
        .await;
    assert_eq!(login_res.status(), Status::OK);
    let user_cookie = cookie_pair_from_response(&login_res);

    let user = guest.cookie(&user_cookie);
    let libs = user.read(LIBRARIES).await;
    let rows = libs["libraries"].as_array().unwrap();
    assert_eq!(libs.as_object().unwrap().len(), 1);
    assert_eq!(rows.len(), 1);
    assert_library_row(&rows[0], "indie", [1, 1, 0], &[]);

    let games = user.read(GAMES).await;
    let list = games["games"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["title"], "Ridge");

    // Probing unauthorized library or game returns 404.
    assert_not_found(user.get(&format!("{GAMES}?library=pc")).await).await;
    assert_not_found(user.get(&fixture.url("")).await).await;
    assert_not_found(user.get(&fixture.url("/download")).await).await;
    assert_not_found(user.get(&fixture.url("/assets/cover_p")).await).await;

    // Any admin route returns 403 FORBIDDEN.
    for (method, url) in [
        ("GET", "/api/v1/admin/overview"),
        ("GET", SETTINGS),
        ("PUT", SETTINGS),
        ("GET", USERS),
        ("POST", "/api/v1/admin/rescan"),
        ("GET", "/api/v1/admin/libraries"),
        ("POST", "/api/v1/admin/libraries/scan-preview"),
    ] {
        assert_error(
            user.send(method, url, "").await,
            Status::FORBIDDEN,
            "FORBIDDEN",
        )
        .await;
    }
}

#[tokio::test]
async fn auth_etag_and_cache_headers_isolate_users_and_permission_changes() {
    let fixture = Fixture::new("Moon Folder");
    let admin_cookie = fixture.setup_admin_cookie().await;

    let guest = Client::new(&fixture.router());
    let admin = guest.cookie(&admin_cookie);
    let member = create_user(&admin, "member", "member-password-1", &["indie"]).await;
    let user_id = member["user"]["id"].as_str().unwrap();
    let user_cookie = login(&guest, "member", "member-password-1").await;
    let admin_res = admin.get(GAMES).await;
    let user_res = guest.cookie(&user_cookie).get(GAMES).await;
    let admin_etag = admin_res.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let user_etag = user_res.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert_ne!(admin_etag, user_etag);
    assert_eq!(
        user_res.headers()[header::CACHE_CONTROL],
        "private, no-cache"
    );
    assert_eq!(user_res.headers()[header::VARY], "Cookie");

    // Update user's library permissions -> old ETag must NOT return 304.
    let update_res = admin
        .put(
            &format!("/api/v1/admin/users/{user_id}"),
            r#"{
            "display_name": "Member",
            "role": "user",
            "disabled": false,
            "library_access": {"mode": "selected", "library_ids": ["pc", "indie"]}
        }"#,
        )
        .await;
    assert_eq!(update_res.status(), Status::OK);

    let after_req = Request::get(GAMES)
        .header(header::COOKIE, &user_cookie)
        .header(header::IF_NONE_MATCH, &user_etag)
        .body(Body::empty())
        .unwrap();
    let after_res = fixture.router().oneshot(after_req).await.unwrap();
    assert_eq!(after_res.status(), Status::OK);
    assert_ne!(
        after_res.headers()[header::ETAG].to_str().unwrap(),
        user_etag
    );
}

#[tokio::test]
async fn auth_prevents_self_lockout_and_immediately_revokes_sessions() {
    let fixture = Fixture::new("Revoke Game");
    let admin_cookie = fixture.setup_admin_cookie().await;
    let guest = Client::new(&fixture.router());
    let admin = guest.cookie(&admin_cookie);
    let me = admin.read(ME).await;
    let admin_url = format!("/api/v1/admin/users/{}", me["user"]["id"].as_str().unwrap());
    for (method, role, disabled, code) in [
        ("PUT", "admin", true, "SELF_OPERATION_FORBIDDEN"),
        ("DELETE", "admin", false, "SELF_OPERATION_FORBIDDEN"),
        ("PUT", "user", false, "LAST_ADMIN_FORBIDDEN"),
    ] {
        let payload = if method == "PUT" {
            account_update(role, disabled, &[])
        } else {
            String::new()
        };
        let response = admin.send(method, &admin_url, payload).await;
        assert_error(response, Status::BAD_REQUEST, code).await;
    }

    let created = create_user(&admin, "bob", "bob-password-1", &[]).await;
    let url = format!(
        "/api/v1/admin/users/{}",
        created["user"]["id"].as_str().unwrap()
    );
    let reset = format!("{url}/reset-password");
    for (password, method, path, payload) in [
        (
            "bob-password-1",
            "POST",
            reset.as_str(),
            r#"{"new_password":"bob-password-2"}"#.to_owned(),
        ),
        (
            "bob-password-2",
            "PUT",
            url.as_str(),
            account_update("user", true, &[]),
        ),
    ] {
        let cookie = login(&guest, "bob", password).await;
        expect_status(admin.send(method, path, payload).await, Status::OK);
        assert_error(
            guest.cookie(&cookie).get(ME).await,
            Status::UNAUTHORIZED,
            "UNAUTHORIZED",
        )
        .await;
    }
    expect_status(admin.delete(&url).await, Status::OK);
    assert_error(
        admin.delete(&url).await,
        Status::NOT_FOUND,
        "USER_NOT_FOUND",
    )
    .await;
}

#[tokio::test]
async fn auth_change_password_keeps_current_session_and_revokes_others() {
    let fixture = Fixture::new("Sessions Game");
    let s1 = fixture.setup_admin_cookie().await;
    let guest = Client::new(&fixture.router());
    let s2_res = guest
        .post(
            LOGIN,
            r#"{"username":"admin","password":"admin-pass-123","remember_me":true}"#,
        )
        .await;
    let s2 = cookie_pair_from_response(&s2_res);

    let sessions = ok(guest.cookie(&s1).get("/api/v1/auth/sessions").await).await;
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);
    assert!(sessions["sessions"][0].get("token_hash").is_none());
    assert!(sessions["sessions"][0].get("expires_at").is_none());

    let change_res = guest
        .cookie(&s1)
        .put(
            "/api/v1/auth/password",
            r#"{"current_password":"admin-pass-123","new_password":"new-admin-pass-456"}"#,
        )
        .await;
    assert_eq!(change_res.status(), Status::OK);

    // Current session s1 stays valid; other session s2 is revoked.
    expect_status(guest.cookie(&s1).get(ME).await, Status::OK);
    assert_error(
        guest.cookie(&s2).get(ME).await,
        Status::UNAUTHORIZED,
        "UNAUTHORIZED",
    )
    .await;
}

#[tokio::test]
async fn auth_legacy_admin_token_transition_compatibility() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let overview = admin.read("/api/v1/admin/overview").await;
    assert_eq!(overview["legacy_token_configured"], true);
    expect_status(admin.post(RESCAN, "").await, Status::OK);
    assert_error(
        admin.put("/api/v1/auth/password", "{}").await,
        Status::BAD_REQUEST,
        "BAD_REQUEST",
    )
    .await;
    assert_error(
        Client::new(&router)
            .bearer("Bearer invalid")
            .post(RESCAN, "")
            .await,
        Status::SERVICE_UNAVAILABLE,
        "SETUP_REQUIRED",
    )
    .await;
}
