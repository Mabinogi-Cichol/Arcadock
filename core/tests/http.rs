use std::future::Future;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Cursor, Read},
    net::SocketAddr,
    path::{Path as FsPath, PathBuf},
    pin::Pin,
    sync::Arc,
};

use arcadock::{
    build_app, compute_item_id, load_from_cli, load_index, normalize_path, AppConfig, AppState,
    CliArgs, ConfigSource, Db, LibraryConfig, ScanConfig, ScanMode, ScraperConfig,
};
use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{ConnectInfo, Request},
    http::{header, StatusCode as Status},
    response::{IntoResponse, Response},
    Json, Router,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tower::ServiceExt;
use zip::{CompressionMethod, ZipArchive};

#[derive(Clone)]
struct Client<'a> {
    router: Router,
    credential: Option<(axum::http::HeaderName, &'a str)>,
}

impl<'a> Client<'a> {
    fn new(router: &Router) -> Self {
        Self {
            router: router.clone(),
            credential: None,
        }
    }

    fn admin(&self) -> Client<'static> {
        self.bearer(TOKEN)
    }

    fn bearer<'b>(&self, token: &'b str) -> Client<'b> {
        self.with_auth(Some(token))
    }

    fn cookie<'b>(&self, cookie: &'b str) -> Client<'b> {
        self.with_cookie(Some(cookie))
    }

    fn with_auth<'b>(&self, token: Option<&'b str>) -> Client<'b> {
        Client {
            router: self.router.clone(),
            credential: token.map(|value| (header::AUTHORIZATION, value)),
        }
    }

    fn with_cookie<'b>(&self, cookie: Option<&'b str>) -> Client<'b> {
        Client {
            router: self.router.clone(),
            credential: cookie.map(|value| (header::COOKIE, value)),
        }
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        body: impl Into<Body>,
    ) -> impl Future<Output = Response> + 'static {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some((header, value)) = &self.credential {
            request = request.header(header, *value);
        }
        let router = self.router.clone();
        let request = request.body(body.into()).unwrap();
        async move { router.oneshot(request).await.unwrap() }
    }

    fn get(&self, path: &str) -> impl Future<Output = Response> + 'static {
        self.send("GET", path, "")
    }

    fn post(&self, path: &str, body: impl Into<Body>) -> impl Future<Output = Response> + 'static {
        self.send("POST", path, body)
    }

    fn put(&self, path: &str, body: impl Into<Body>) -> impl Future<Output = Response> + 'static {
        self.send("PUT", path, body)
    }

    async fn read(&self, path: &str) -> Value {
        ok(self.get(path).await).await
    }

    fn delete(&self, path: &str) -> impl Future<Output = Response> + 'static {
        self.send("DELETE", path, "")
    }
}

async fn ok(response: Response) -> Value {
    json_body(response, Status::OK).await
}

const CHUNK_SIZE: usize = 64 * 1024;
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const LIBRARIES: &str = "/api/v1/libraries";
const USERS: &str = "/api/v1/admin/users";
const LOGIN: &str = "/api/v1/auth/login";
const ME: &str = "/api/v1/auth/me";
const SETUP: &str = "/api/v1/auth/setup";
const SETTINGS: &str = "/api/v1/admin/settings";
const SETUP_ADMIN: &str = r#"{"username":"admin","password":"admin-password-123"}"#;
const SESSION_COOKIE_NAME: &str = "arcadock_session";

fn scoped_etag(base: &str, scope: &str) -> String {
    let digest = Sha256::digest(format!("{base}\0{scope}"));
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("\"{hex}\"")
}

const GAMES: &str = "/api/v1/games";
const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

struct Fixture {
    temp: TempDir,
    root: PathBuf,
    cover: PathBuf,
    id: String,
    state: AppState,
}

impl Fixture {
    fn new(folder_name: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let pc = temp.path().join("pc");
        let root = mkdir(&pc, folder_name);
        let broken = mkdir(&pc, "Broken");
        let indie = mkdir(temp.path(), "indie");
        mkdir(&indie, "Ridge");
        let offline = temp.path().join("offline");
        let data = temp.path().join("data");

        let id = compute_item_id("pc", &root);
        let meta = mkdir(&data.join("meta"), &id);
        fs::write(
            meta.join("meta.json"),
            r#"{
                "schema_version": 1,
                "title": "Night Lake",
                "sort_title": "A Lake",
                "version": "1.0",
                "summary": "A game",
                "launch": {"exe": "bin/run.exe", "working_dir": "bin"},
                "steam": {"tags": ["Deck Verified"], "proton": {"tool": "proton_experimental"}},
                "external_ids": {"steam": "42"}
            }"#,
        )
        .unwrap();
        let cover = mkdir(&meta, "assets").join("cover_p.png");
        fs::write(&cover, IMAGE).unwrap();
        let broken_meta = mkdir(&data.join("meta"), &compute_item_id("pc", &broken));
        fs::write(broken_meta.join("meta.json"), b"{broken").unwrap();

        let config_path = temp.path().join("arcadock.toml");
        let libraries = vec![library("pc", &[pc, offline]), library("indie", &[indie])];
        let toml = toml::Table::from_iter([(
            "libraries".into(),
            toml::Value::try_from(libraries).unwrap(),
        )]);
        fs::write(&config_path, toml::to_string(&toml).unwrap()).unwrap();
        let state = scanned_state(
            load_from_cli(CliArgs {
                config: Some(config_path),
                data_dir: Some(data),
                ..Default::default()
            })
            .unwrap(),
        );
        Self {
            temp,
            root,
            cover,
            id,
            state,
        }
    }

    fn router(&self) -> Router {
        build_app(self.state.clone())
    }

    fn url(&self, suffix: &str) -> String {
        format!("{GAMES}/{}{suffix}", self.id)
    }

    async fn setup_admin_cookie(&self) -> String {
        let issued = self
            .state
            .auth
            .setup_first_admin("admin", Some("管理员"), "admin-pass-123", "test-agent")
            .await
            .unwrap();
        format!("{SESSION_COOKIE_NAME}={}", issued.raw_token)
    }
}

fn mkdir(parent: &FsPath, name: &str) -> PathBuf {
    let path = parent.join(name);
    fs::create_dir_all(&path).unwrap();
    path
}

fn library(id: &str, paths: &[PathBuf]) -> LibraryConfig {
    LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: id.into(),
        name: format!("库 {id}"),
        paths: paths.to_vec(),
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..Default::default()
        },
        scraper: ScraperConfig::default(),
    }
}

fn cookie_pair_from_response(response: &Response) -> String {
    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    set_cookie.split(';').next().unwrap().trim().to_owned()
}

fn account_update(role: &str, disabled: bool, libraries: &[&str]) -> String {
    let mode = if libraries.is_empty() {
        "all"
    } else {
        "selected"
    };
    json!({"role":role, "disabled":disabled, "library_access":{"mode":mode,"library_ids":libraries}}).to_string()
}

fn expect_status(response: Response, expected: Status) {
    assert_eq!(response.status(), expected);
}

async fn create_user(admin: &Client<'_>, name: &str, password: &str, libraries: &[&str]) -> Value {
    let access = if libraries.is_empty() {
        "all"
    } else {
        "selected"
    };
    let data = json!({
        "username": name,
        "password": password,
        "role": "user",
        "library_access": {"mode": access, "library_ids": libraries},
    });
    json_body(admin.post(USERS, data.to_string()).await, Status::CREATED).await
}

async fn login(guest: &Client<'_>, name: &str, password: &str) -> String {
    let data = json!({"username":name, "password":password});
    let response = guest.post(LOGIN, data.to_string()).await;
    assert_eq!(response.status(), Status::OK);
    cookie_pair_from_response(&response)
}

async fn body_bytes(response: Response) -> Bytes {
    to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap()
}

async fn json_body(response: Response, status: Status) -> Value {
    assert_eq!(response.status(), status);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    serde_json::from_slice(&body_bytes(response).await).unwrap()
}

fn fields(response: &Value, expected: impl IntoIterator<Item = (&'static str, Value)>) {
    for (path, value) in expected {
        assert_eq!(response.pointer(path), Some(&value), "field {path}");
    }
}

fn assert_library_row(row: &Value, id: &str, counts: [u32; 3], covers: &[String]) {
    let [games, paths, errors] = counts;
    assert_eq!(row.as_object().unwrap().len(), 11);
    assert_eq!(row["id"], id);
    assert_eq!(row["slug"], format!("库-{id}"));
    assert_eq!(row["name"], format!("库 {id}"));
    assert_eq!(row["content_type"], "pc");
    assert_eq!(row["game_count"], games);
    assert_eq!(row["path_count"], paths);
    assert_eq!(row["error_count"], errors);
    assert_eq!(row["preview_covers"], json!(covers));
    assert_eq!(row["total_size_bytes"], 0);
    assert_eq!(row["scanning"], false);
    assert!(row.get("cover_url").unwrap().is_null());
}

async fn assert_not_found(response: Response) {
    let body = json_body(response, Status::NOT_FOUND).await;
    let error = &body["error"];
    assert_eq!(error["code"], "NOT_FOUND");
    assert!(!error["message"].as_str().unwrap().is_empty());
    assert_eq!(error.as_object().unwrap().len(), 2);
    assert_eq!(body.as_object().unwrap().len(), 1);
}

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

fn assert_archive(bytes: &[u8], expected: &[(&str, &[u8])]) {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), expected.len());
    for (index, &(name, content)) in expected.iter().enumerate() {
        let mut entry = archive.by_index(index).unwrap();
        assert_eq!(entry.name(), name);
        assert_eq!(entry.is_dir(), name.ends_with('/'));
        assert_eq!(entry.compression(), CompressionMethod::Stored);
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, content, "{name}");
    }
}

async fn archive_bytes(response: Response) -> Bytes {
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/zip");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!response.headers().contains_key(header::CONTENT_LENGTH));

    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) =
        std::future::poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
    {
        let chunk = frame.unwrap().into_data().unwrap();
        assert!(chunk.len() <= CHUNK_SIZE);
        bytes.extend_from_slice(&chunk);
    }
    Bytes::from(bytes)
}

#[tokio::test]
async fn d1_streams_ordered_store_archive_with_nested_and_empty_directories() {
    let fixture = Fixture::new("月光 Game");
    let cookie = fixture.setup_admin_cookie().await;
    let bin = mkdir(&fixture.root, "bin");
    let empty = mkdir(&fixture.root, "empty");
    mkdir(&empty, "nested");
    let large: Vec<_> = (0..CHUNK_SIZE * 2 + 117).map(|i| (i % 251) as u8).collect();
    fs::write(fixture.root.join("z-last.txt"), b"last").unwrap();
    fs::write(bin.join("数据.bin"), &large).unwrap();
    fs::write(bin.join("first.exe"), b"\x00\x80\xff").unwrap();
    fs::write(fixture.root.join("a-first.txt"), b"first").unwrap();
    fs::write(fixture.root.join("zero.dat"), b"").unwrap();

    let response = Client::new(&fixture.router())
        .cookie(&cookie)
        .get(&fixture.url("/download"))
        .await;
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"___Game.zip\"; filename*=UTF-8''%E6%9C%88%E5%85%89%20Game.zip"
    );
    let bytes = archive_bytes(response).await;
    assert_archive(
        &bytes,
        &[
            ("a-first.txt", b"first"),
            ("bin/first.exe", b"\x00\x80\xff"),
            ("bin/数据.bin", &large),
            ("empty/nested/", b""),
            ("z-last.txt", b"last"),
            ("zero.dat", b""),
        ],
    );
    assert_eq!(&bytes[4..6], &20u16.to_le_bytes());
    assert_eq!(&bytes[6..8], &0x0808u16.to_le_bytes());
    let descriptor = 30 + "a-first.txt".len() + b"first".len();
    assert_eq!(
        &bytes[descriptor..descriptor + 4],
        &0x0807_4b50u32.to_le_bytes()
    );
    assert_eq!(
        &bytes[descriptor + 16..descriptor + 20],
        &0x0403_4b50u32.to_le_bytes()
    );
}

#[tokio::test]
async fn d2_streams_valid_empty_archive() {
    let fixture = Fixture::new("Empty");
    let cookie = fixture.setup_admin_cookie().await;
    let response = Client::new(&fixture.router())
        .cookie(&cookie)
        .get(&fixture.url("/download"))
        .await;
    let bytes = archive_bytes(response).await;
    assert_eq!(bytes.len(), 22);
    assert_archive(&bytes, &[]);
}

#[tokio::test]
async fn d3_returns_json_404_for_missing_game_or_removed_directory() {
    let fixture = Fixture::new("Missing");
    let cookie = fixture.setup_admin_cookie().await;
    let client = Client::new(&fixture.router()).cookie(&cookie);
    assert_not_found(client.get("/api/v1/games/missing/download").await).await;
    fs::remove_dir(&fixture.root).unwrap();
    assert_not_found(client.get(&fixture.url("/download")).await).await;
    fs::write(&fixture.root, b"replacement file").unwrap();
    assert_not_found(client.get(&fixture.url("/download")).await).await;
}

#[tokio::test]
async fn d4_skips_symlinks_and_rejects_symlink_root() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let fixture = Fixture::new("Links");
    let cookie = fixture.setup_admin_cookie().await;
    let outside = mkdir(fixture.temp.path(), "outside");
    let secret = outside.join("secret.txt");
    fs::write(&secret, b"outside content").unwrap();
    fs::write(fixture.root.join("valid.txt"), b"inside content").unwrap();

    let links = [
        symlink_file(&secret, fixture.root.join("linked.txt")),
        symlink_dir(&outside, fixture.root.join("linked_dir")),
        symlink_dir(&fixture.root, fixture.root.join("cycle")),
    ];
    let mut skipped = false;
    for result in links {
        if let Err(error) = result {
            if cfg!(windows)
                && (error.raw_os_error() == Some(1314)
                    || error.kind() == io::ErrorKind::PermissionDenied)
            {
                eprintln!("skipping symlink assertions requiring Windows privileges: {error}");
                skipped = true;
            } else {
                panic!("could not create symlink: {error}");
            }
        }
    }
    let url = fixture.url("/download");
    let client = Client::new(&fixture.router()).cookie(&cookie);
    let bytes = archive_bytes(client.get(&url).await).await;
    assert_archive(&bytes, &[("valid.txt", b"inside content")]);
    if !skipped {
        let moved = fixture.temp.path().join("moved");
        fs::rename(&fixture.root, moved).unwrap();
        symlink_dir(&outside, &fixture.root).unwrap();
        assert_not_found(client.get(&url).await).await;

        fs::remove_file(&fixture.cover).unwrap();
        symlink_file(&secret, &fixture.cover).unwrap();
        assert_not_found(client.get(&fixture.url("/assets/cover_p")).await).await;
    }
}

#[tokio::test]
async fn d6_encodes_special_download_names_and_pure_chinese_fallback() {
    let fixture = Fixture::new("Header Fixture");
    let cookie = fixture.setup_admin_cookie().await;
    for (name, fallback, encoded) in [
        (
            "Game \"月\" 100%'",
            "Game_____100__",
            "Game%20%22%E6%9C%88%22%20100%25%27",
        ),
        ("中文", fixture.id.as_str(), "%E4%B8%AD%E6%96%87"),
    ] {
        // Windows forbids quotes in on-disk names. Inject the indexed display name.
        {
            let mut catalog = fixture.state.catalog.write().unwrap();
            let index = catalog.games_by_id[&fixture.id];
            catalog.games[index].folder_name = name.to_owned();
        }
        let response = Client::new(&fixture.router())
            .cookie(&cookie)
            .get(&fixture.url("/download"))
            .await;
        assert_eq!(response.status(), Status::OK);
        let disposition = response.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap();
        assert_eq!(
            disposition,
            format!("attachment; filename=\"{fallback}.zip\"; filename*=UTF-8''{encoded}.zip"),
        );
    }
}
const RESCAN: &str = "/api/v1/admin/rescan";
const TOKEN: &str = "Bearer fixture-token";
const SESSION: &str = "/api/v1/admin/session";
const ADMIN_LIBRARIES: &str = "/api/v1/admin/libraries";
const ADMIN_DIRS: &str = "/api/v1/admin/fs/dirs";

fn scanned_state(config: AppConfig) -> AppState {
    let (db, catalog, pending) = load_index(&config).unwrap();
    let state = AppState::new(Arc::new(config), catalog, db.clone()).unwrap();
    for id in pending {
        state
            .scan_library(&db.get_library(&id).unwrap().unwrap().config)
            .unwrap();
    }
    state
}

struct AdminFixture {
    temp: TempDir,
    config_path: PathBuf,
    data: PathBuf,
    root: PathBuf,
    id: String,
}

impl AdminFixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = mkdir(temp.path(), "repo/original");
        let config_path = temp.path().join("arcadock.toml");
        let data = temp.path().join("data");
        let id = compute_item_id("local", &root);
        let fixture = Self {
            temp,
            config_path,
            data,
            root,
            id,
        };
        fixture.write_config("local");
        fixture
    }

    fn write_config(&self, library: &str) {
        fs::write(
            &self.config_path,
            format!("[[libraries]]\nid = {library:?}\nname = 'Games'\npaths = ['repo']\n[libraries.scan]\nmode = 'flat'\n"),
        )
        .unwrap();
    }

    fn scraper_config(&self, settings: &str) {
        let config = fs::read_to_string(&self.config_path).unwrap();
        fs::write(
            &self.config_path,
            format!("{config}[libraries.scraper]\n{settings}"),
        )
        .unwrap();
    }

    fn seed_title(&self, title: &str) {
        let folder = mkdir(&self.data.join("meta"), &self.id);
        fs::write(
            folder.join("meta.json"),
            json!({"schema_version":1,"title":title}).to_string(),
        )
        .unwrap();
    }

    fn admin(&self) -> Client<'static> {
        Client::new(&self.router(true, false)).admin()
    }

    fn router(&self, enabled: bool, single_repo: bool) -> Router {
        build_app(self.state(enabled, single_repo))
    }

    fn state(&self, enabled: bool, single_repo: bool) -> AppState {
        let config = load_from_cli(CliArgs {
            config: (!single_repo).then(|| self.config_path.clone()),
            repo_dir: single_repo.then(|| self.temp.path().join("repo")),
            data_dir: Some(self.data.clone()),
            admin_token: enabled.then(|| "fixture-token".into()),
            ..Default::default()
        })
        .unwrap();
        scanned_state(config)
    }

    fn edit_url(&self, suffix: &str) -> String {
        format!("/api/v1/admin/games/{}/{}", self.id, suffix)
    }

    fn public_url(&self, suffix: &str) -> String {
        format!("{GAMES}/{}{suffix}", self.id)
    }

    fn meta_dir(&self) -> PathBuf {
        self.data.join("meta").join(&self.id)
    }
}

async fn assert_error(response: Response, status: Status, code: &str) {
    assert_eq!(json_body(response, status).await["error"]["code"], code);
}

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
        include_str!("../../plugins/steam/plugin.toml"),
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
        include_str!("../../plugins/vndb/plugin.toml"),
    )
    .unwrap();
    let source = include_str!("../../plugins/vndb/main.lua")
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

async fn wait_for_scrape_job(router: &Router, url: &str, terminal: &str) -> Value {
    let admin = Client::new(router).admin();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let response = admin.get(url).await;
            let body = ok(response).await;
            if body["job"]["status"] == terminal {
                return body["job"].clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("job reached expected status")
}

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

const ARCHIVE_SOURCE_BYTES: &[u8] = b"0123456789abcdef";

fn rom_source_fixture() -> AdminFixture {
    let fixture = AdminFixture::new();
    fs::write(
        &fixture.config_path,
        "[[libraries]]\nid = 'local'\nname = 'ROMs'\npaths = ['repo']\ncontent_type = 'rom'\n",
    )
    .unwrap();
    let repo = fixture.temp.path().join("repo");
    mkdir(&repo, "Wrapped");
    mkdir(&repo, "PS1");
    mkdir(&repo, "Unpacked/PS3_GAME");
    for path in [
        "游戏.GBA",
        "Wrapped/卡带.NSP",
        "Loose.zip",
        "PS1/Track.bin",
        "PS1/Multi (Disc 1).chd",
        "PS1/Multi (Disc 2).chd",
        "Unpacked/PS3_GAME/PARAM.SFO",
        "Unpacked/game.exe",
    ] {
        fs::write(repo.join(path), ARCHIVE_SOURCE_BYTES).unwrap();
    }
    fs::write(repo.join("PS1/Album.cue"), b"FILE Track.bin BINARY\n").unwrap();
    fixture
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
async fn single_rom_downloads_preserve_file_names_and_support_head_range_and_if_range() {
    let fixture = rom_source_fixture();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let repo = fixture.temp.path().join("repo");
    for (path, file_name, format, content_type, encoded) in [
        (
            "游戏.GBA",
            "游戏.GBA",
            "gba",
            "application/octet-stream",
            "%E6%B8%B8%E6%88%8F.GBA",
        ),
        (
            "Wrapped",
            "卡带.NSP",
            "nsp",
            "application/octet-stream",
            "%E5%8D%A1%E5%B8%A6.NSP",
        ),
        (
            "Loose.zip",
            "Loose.zip",
            "zip",
            "application/zip",
            "Loose.zip",
        ),
    ] {
        let id = compute_item_id("local", &repo.join(path));
        let detail = admin.read(&format!("{GAMES}/{id}")).await;
        assert_eq!(detail["source_kind"], "rom");
        assert_eq!(detail["rom_format"], format);
        assert_eq!(detail["source_file_name"], file_name);
        assert_eq!(detail["components"], json!([]));
        let url = detail["download_url"].as_str().unwrap();
        let send = |method: &str, range: Option<&str>, validator: Option<&str>| {
            let mut request = Request::builder()
                .method(method)
                .uri(url)
                .header(header::AUTHORIZATION, TOKEN);
            if let Some(range) = range {
                request = request.header(header::RANGE, range);
            }
            if let Some(validator) = validator {
                request = request.header(header::IF_RANGE, validator);
            }
            router.clone().oneshot(request.body(Body::empty()).unwrap())
        };
        let head = send("HEAD", None, None).await.unwrap();
        let modified = head.headers()[header::LAST_MODIFIED].clone();
        for (method, response) in [
            ("HEAD", head),
            ("GET", send("GET", None, None).await.unwrap()),
        ] {
            assert_eq!(response.status(), Status::OK);
            let headers = response.headers();
            assert_eq!(headers[header::CONTENT_LENGTH], "16");
            assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
            assert_eq!(headers[header::CONTENT_TYPE], content_type);
            assert_eq!(headers[header::CACHE_CONTROL], "private, no-cache");
            assert_eq!(headers[header::VARY], "Cookie");
            assert_eq!(headers[header::LAST_MODIFIED], modified);
            let ascii = file_name.replace(|ch: char| !ch.is_ascii(), "_");
            assert_eq!(
                headers[header::CONTENT_DISPOSITION],
                format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
            );
            let expected = if method == "HEAD" {
                &[][..]
            } else {
                ARCHIVE_SOURCE_BYTES
            };
            assert_eq!(
                to_bytes(response.into_body(), 1024).await.unwrap(),
                expected
            );
        }
        for validator in [None, Some(modified.to_str().unwrap())] {
            let response = send("GET", Some("bytes=4-9"), validator).await.unwrap();
            assert_eq!(response.status(), Status::PARTIAL_CONTENT);
            assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 4-9/16");
            assert_eq!(response.headers()[header::CONTENT_LENGTH], "6");
            assert_eq!(
                to_bytes(response.into_body(), 1024).await.unwrap(),
                &ARCHIVE_SOURCE_BYTES[4..10]
            );
        }
        let response = send("GET", Some("bytes=16-"), None).await.unwrap();
        assert_eq!(response.status(), Status::RANGE_NOT_SATISFIABLE);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */16");
        let response = send("GET", Some("bytes=4-9"), Some("\"stale\""))
            .await
            .unwrap();
        assert_eq!(response.status(), Status::OK);
        assert_eq!(
            to_bytes(response.into_body(), 1024).await.unwrap(),
            ARCHIVE_SOURCE_BYTES
        );
        assert_not_found(admin.get(&format!("{url}?component=internal")).await).await;
    }
}

#[tokio::test]
async fn multi_component_rom_downloads_require_exact_indexed_names() {
    let fixture = rom_source_fixture();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    for (path, format, first, second, second_kind, query) in [
        (
            "Album.cue",
            "cue",
            "Album.cue",
            "Track.bin",
            "track",
            "Track.bin",
        ),
        (
            "Multi (Disc 1).chd",
            "chd",
            "Multi (Disc 1).chd",
            "Multi (Disc 2).chd",
            "disc",
            "Multi%20%28Disc%202%29.chd",
        ),
    ] {
        let id = compute_item_id("local", &fixture.temp.path().join("repo/PS1").join(path));
        let detail = admin.read(&format!("{GAMES}/{id}")).await;
        assert_eq!(detail["rom_format"], format);
        assert_eq!(detail["platform"], "psx");
        assert!(detail.get("source_file_name").is_none());
        let components = detail["components"].as_array().unwrap();
        assert_eq!(components.len(), 2);
        assert_eq!(components[0]["name"], first);
        assert_eq!(components[1]["name"], second);
        assert_eq!(components[1]["kind"], second_kind);
        let url = detail["download_url"].as_str().unwrap();
        for query in ["", "?component=", "?component=%20"] {
            let error = json_body(
                admin.get(&format!("{url}{query}")).await,
                Status::BAD_REQUEST,
            )
            .await;
            assert_eq!(
                error["error"]["message"],
                "multi-file ROM download requires a component parameter"
            );
        }
        for wrong in [query.to_ascii_lowercase(), format!("%2e%2e%2f{query}")] {
            assert_not_found(admin.get(&format!("{url}?component={wrong}")).await).await;
        }
        let request = Request::get(format!("{url}?component={query}"))
            .header(header::AUTHORIZATION, TOKEN)
            .header(header::RANGE, "bytes=4-9")
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), Status::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 4-9/16");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        assert!(response.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .ends_with(&format!("filename*=UTF-8''{query}")));
        assert_eq!(
            to_bytes(response.into_body(), 1024).await.unwrap(),
            &ARCHIVE_SOURCE_BYTES[4..10]
        );
    }
}

#[tokio::test]
async fn rom_downloads_reject_files_and_wrappers_replaced_by_symlinks() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let fixture = rom_source_fixture();
    let admin = fixture.admin();
    let repo = fixture.temp.path().join("repo");
    let outside = mkdir(fixture.temp.path(), "outside");
    let secret = outside.join("卡带.NSP");
    fs::write(&secret, b"outside content").unwrap();
    for (name, is_file) in [("游戏.GBA", true), ("Wrapped", false)] {
        let path = repo.join(name);
        let id = compute_item_id("local", &path);
        let url = format!("{GAMES}/{id}/download");
        expect_status(admin.get(&url).await, Status::OK);
        fs::rename(&path, path.with_extension("moved")).unwrap();
        let link = if is_file {
            symlink_file(&secret, &path)
        } else {
            symlink_dir(&outside, &path)
        };
        if let Err(error) = link {
            if cfg!(windows) && error.raw_os_error() == Some(1314) {
                eprintln!("skipping ROM symlink assertion requiring Windows privileges: {error}");
                continue;
            }
            panic!("could not create symlink: {error}");
        }
        let error = json_body(admin.get(&url).await, Status::NOT_FOUND).await;
        assert_eq!(error["error"]["message"], "game file not found");
    }
}

fn archive_source_fixture() -> AdminFixture {
    let fixture = AdminFixture::new();
    fs::write(&fixture.config_path,
        "[[libraries]]\nid = 'local'\nname = 'Games'\npaths = ['repo']\n[libraries.scan]\nuse_standard_package_layout = true\n",
    ).unwrap();
    fs::write(
        mkdir(&fixture.root, "archive").join("data.bin"),
        b"dir data",
    )
    .unwrap();
    let repo = fixture.temp.path().join("repo");
    mkdir(&repo, "Wrapped");
    for path in ["白色相簿2.7z", "Wrapped/Payload.TAR.GZ", "Game.part1.rar"] {
        fs::write(repo.join(path), ARCHIVE_SOURCE_BYTES).unwrap();
    }
    fs::write(repo.join("Game.part2.rar"), b"second part data").unwrap();
    fixture
}

#[tokio::test]
async fn single_archive_downloads_support_head_range_and_if_range() {
    let fixture = archive_source_fixture();
    let router = fixture.router(true, false);
    for (path, content_type, disposition) in [
        (
            "白色相簿2.7z", "application/x-7z-compressed",
            "attachment; filename=\"____2.7z\"; filename*=UTF-8''%E7%99%BD%E8%89%B2%E7%9B%B8%E7%B0%BF2.7z",
        ),
        (
            "Wrapped", "application/gzip",
            "attachment; filename=\"Payload.TAR.GZ\"; filename*=UTF-8''Payload.TAR.GZ",
        ),
    ] {
        let id = compute_item_id("local", &fixture.temp.path().join("repo").join(path));
        let url = format!("{GAMES}/{id}/download");
        let send = |method: &str, range: Option<&str>, if_range: Option<&str>| {
            let mut request = Request::builder().method(method).uri(&url).header(header::AUTHORIZATION, TOKEN);
            if let Some(range) = range {
                request = request.header(header::RANGE, range);
            }
            if let Some(validator) = if_range {
                request = request.header(header::IF_RANGE, validator);
            }
            router.clone().oneshot(request.body(Body::empty()).unwrap())
        };
        let mut last_modified = String::new();
        for method in ["HEAD", "GET"] {
            let response = send(method, None, None).await.unwrap();
            assert_eq!(response.status(), Status::OK);
            let headers = response.headers();
            assert_eq!(headers[header::CONTENT_LENGTH], "16");
            assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
            assert_eq!(headers[header::CONTENT_TYPE], content_type);
            assert_eq!(headers[header::CONTENT_DISPOSITION], disposition);
            assert_eq!(headers[header::CACHE_CONTROL], "private, no-cache");
            assert_eq!(headers[header::VARY], "Cookie");
            let modified = headers[header::LAST_MODIFIED].to_str().unwrap();
            if method == "HEAD" {
                last_modified = modified.to_owned();
                assert!(to_bytes(response.into_body(), 1024).await.unwrap().is_empty());
            } else {
                assert_eq!(last_modified, modified);
                assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), ARCHIVE_SOURCE_BYTES);
            }
        }

        for validator in [None, Some(last_modified.as_str())] {
            let response = send("GET", Some("bytes=4-9"), validator).await.unwrap();
            assert_eq!(response.status(), Status::PARTIAL_CONTENT);
            assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 4-9/16");
            assert_eq!(response.headers()[header::CONTENT_LENGTH], "6");
            assert_eq!(response.headers()[header::ACCEPT_RANGES], "bytes");
            assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), &ARCHIVE_SOURCE_BYTES[4..10]);
        }
        let response = send("GET", Some("bytes=99999-"), None).await.unwrap();
        assert_eq!(response.status(), Status::RANGE_NOT_SATISFIABLE);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */16");
        for validator in ["Thu, 01 Jan 1970 00:00:00 GMT", "Fri, 01 Jan 2100 00:00:00 GMT", "\"unknown-etag\""] {
            let response = send("GET", Some("bytes=4-9"), Some(validator)).await.unwrap();
            assert_eq!(response.status(), Status::OK, "If-Range: {validator}");
            assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), ARCHIVE_SOURCE_BYTES);
        }

        let client = Client::new(&router).admin();
        for component in ["Payload.TAR.GZ", "unknown"] {
            assert_not_found(client.get(&format!("{url}?component={component}")).await).await;
        }
    }
}

#[tokio::test]
async fn multi_volume_archive_downloads_require_an_exact_component() {
    let fixture = archive_source_fixture();
    let router = fixture.router(true, false);
    let admin = Client::new(&router).admin();
    let id = compute_item_id("local", &fixture.temp.path().join("repo/Game.part1.rar"));
    let url = format!("{GAMES}/{id}/download");
    for query in ["", "?component=", "?component=%20"] {
        let error = json_body(
            admin.get(&format!("{url}{query}")).await,
            Status::BAD_REQUEST,
        )
        .await;
        assert_eq!(
            error["error"]["message"],
            "multi-volume archive download requires a component parameter"
        );
    }
    for name in ["game.part1.rar", "missing.rar"] {
        assert_not_found(admin.get(&format!("{url}?component={name}")).await).await;
    }
    let volume = format!("{url}?component=Game.part1.rar");
    let response = admin.get(&volume).await;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/vnd.rar"
    );
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"Game.part1.rar\"; filename*=UTF-8''Game.part1.rar"
    );
    assert_eq!(response.status(), Status::OK);
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        ARCHIVE_SOURCE_BYTES
    );
    let response = router
        .oneshot(
            Request::get(volume)
                .header(header::AUTHORIZATION, TOKEN)
                .header(header::RANGE, "bytes=4-9")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), Status::PARTIAL_CONTENT);
    assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 4-9/16");
    assert_eq!(response.headers()[header::ACCEPT_RANGES], "bytes");
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        &ARCHIVE_SOURCE_BYTES[4..10]
    );
}

#[tokio::test]
async fn archive_downloads_reject_file_and_wrapper_links_after_scan() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let fixture = archive_source_fixture();
    let admin = fixture.admin();
    let outside = mkdir(fixture.temp.path(), "outside");
    let secret = outside.join("Payload.TAR.GZ");
    fs::write(&secret, b"outside content").unwrap();
    let repo = fixture.temp.path().join("repo");
    for (path, is_file) in [
        (repo.join("白色相簿2.7z"), true),
        (repo.join("Wrapped"), false),
    ] {
        let id = compute_item_id("local", &path);
        let url = format!("{GAMES}/{id}/download");
        let response = admin.get(&url).await;
        assert_eq!(response.status(), Status::OK);
        assert_eq!(
            to_bytes(response.into_body(), 1024).await.unwrap(),
            ARCHIVE_SOURCE_BYTES
        );
        fs::rename(&path, path.with_extension("moved")).unwrap();
        assert_not_found(admin.get(&url).await).await;
        #[cfg(windows)]
        if !is_file {
            let junction = std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$ErrorActionPreference = 'Stop'; New-Item -ItemType Junction -Path $env:ARCADOC_TEST_JUNCTION -Target $env:ARCADOC_TEST_TARGET | Out-Null",
                ])
                .env("ARCADOC_TEST_JUNCTION", &path)
                .env("ARCADOC_TEST_TARGET", &outside)
                .output()
                .unwrap();
            assert!(
                junction.status.success(),
                "{}",
                String::from_utf8_lossy(&junction.stderr)
            );
            assert_eq!(
                fs::read(path.join("Payload.TAR.GZ")).unwrap(),
                b"outside content"
            );
            assert_not_found(admin.get(&url).await).await;
            fs::remove_dir(&path).unwrap();
        }
        let link = if is_file {
            symlink_file(&secret, &path)
        } else {
            symlink_dir(&outside, &path)
        };
        if let Err(error) = link {
            if cfg!(windows) && error.raw_os_error() == Some(1314) {
                eprintln!("skipping symlink assertion requiring Windows privileges: {error}");
                continue;
            }
            panic!("could not create symlink: {error}");
        }
        let response = admin.get(&url).await;
        assert_eq!(response.status(), Status::NOT_FOUND);
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("outside content"));
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["error"]["message"],
            "game file not found"
        );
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
async fn admin_libraries_combines_scan_counts_and_live_path_health() {
    let fixture = AdminFixture::new();
    fs::write(fixture.root.join("game.exe"), []).unwrap();
    fs::write(fixture.temp.path().join("file"), "fixture").unwrap();
    fs::write(
        &fixture.config_path,
        "[[libraries]]\nid = 'local'\nname = 'Games'\npaths = ['repo', 'offline', 'file']",
    )
    .unwrap();
    let response = Client::new(&fixture.router(true, false))
        .admin()
        .get(ADMIN_LIBRARIES)
        .await;
    let body = ok(response).await;
    assert_eq!(body["config_mode"], "file");
    assert_eq!(body["config_writable"], true);
    let library = &body["libraries"][0];
    assert_eq!(library["id"], "local");
    assert_eq!(library["name"], "Games");
    assert_eq!(library["game_count"], 1);
    assert_eq!(library["error_count"], 2);
    for (index, raw, exists, is_dir) in [
        (0, "repo", true, true),
        (1, "offline", false, false),
        (2, "file", true, false),
    ] {
        assert_eq!(
            library["paths"][index],
            json!({
                "raw": fixture.temp.path().join(raw).to_string_lossy(),
                "resolved": fixture.temp.path().join(raw).to_string_lossy(),
                "exists": exists,
                "is_dir": is_dir,
                "readable": is_dir,
            })
        );
    }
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
    async fn wait_for_library_scan(router: Router, lib_id: &str) {
        let admin = Client::new(&router).admin();
        for _ in 0..100 {
            let res = admin.get(LIBRARIES).await;
            let libs = ok(res).await;
            if let Some(lib) = libs["libraries"]
                .as_array()
                .and_then(|arr| arr.iter().find(|item| item["id"] == lib_id))
            {
                if lib["scanning"] == false {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("library scan did not finish in time for {lib_id}");
    }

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
            wait_for_library_scan(router.clone(), "extra").await;
        } else if method == "PUT" {
            assert_eq!(body["libraries"][1]["id"], "extra");
            assert_eq!(body["libraries"][1]["name"], "Updated");
            assert_eq!(
                body["libraries"][1]["paths"][0]["raw"],
                fixture.temp.path().join("third").to_string_lossy().as_ref()
            );
            wait_for_library_scan(router.clone(), "extra").await;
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
async fn a6_unknown_api_routes_return_json_404() {
    let fixture = AdminFixture::new();
    let router = fixture.router(true, false);
    for path in ["/api", "/api/", "/api/v1/not-exists"] {
        assert_not_found(Client::new(&router).get(path).await).await;
        assert_not_found(Client::new(&router).post(path, "").await).await;
    }
}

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

async fn wait_for_library_scan(state: &AppState, id: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while state.is_library_scanning(id) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("library scan completed");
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
