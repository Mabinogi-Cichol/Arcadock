use arcadock::{
    build_app, compute_item_id, load_from_cli, load_index, AppConfig, AppState, CliArgs,
    LibraryConfig, ScanConfig, ScanMode, ScraperConfig,
};
use axum::body::{to_bytes, Body, Bytes};
use axum::extract::Request;
use axum::http::{header, StatusCode as Status};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::future::Future;
use std::io::{Cursor, Read};
use std::path::{Path as FsPath, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;
use zip::{CompressionMethod, ZipArchive};

#[derive(Clone)]
pub(super) struct Client<'a> {
    router: Router,
    credential: Option<(axum::http::HeaderName, &'a str)>,
}

impl<'a> Client<'a> {
    pub(super) fn new(router: &Router) -> Self {
        Self {
            router: router.clone(),
            credential: None,
        }
    }

    pub(super) fn admin(&self) -> Client<'static> {
        self.bearer(TOKEN)
    }

    pub(super) fn bearer<'b>(&self, token: &'b str) -> Client<'b> {
        self.with_auth(Some(token))
    }

    pub(super) fn cookie<'b>(&self, cookie: &'b str) -> Client<'b> {
        self.with_cookie(Some(cookie))
    }

    pub(super) fn with_auth<'b>(&self, token: Option<&'b str>) -> Client<'b> {
        Client {
            router: self.router.clone(),
            credential: token.map(|value| (header::AUTHORIZATION, value)),
        }
    }

    pub(super) fn with_cookie<'b>(&self, cookie: Option<&'b str>) -> Client<'b> {
        Client {
            router: self.router.clone(),
            credential: cookie.map(|value| (header::COOKIE, value)),
        }
    }

    pub(super) fn send(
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

    pub(super) fn get(&self, path: &str) -> impl Future<Output = Response> + 'static {
        self.send("GET", path, "")
    }

    pub(super) fn post(
        &self,
        path: &str,
        body: impl Into<Body>,
    ) -> impl Future<Output = Response> + 'static {
        self.send("POST", path, body)
    }

    pub(super) fn put(
        &self,
        path: &str,
        body: impl Into<Body>,
    ) -> impl Future<Output = Response> + 'static {
        self.send("PUT", path, body)
    }

    pub(super) async fn read(&self, path: &str) -> Value {
        ok(self.get(path).await).await
    }

    pub(super) fn delete(&self, path: &str) -> impl Future<Output = Response> + 'static {
        self.send("DELETE", path, "")
    }
}

pub(super) async fn ok(response: Response) -> Value {
    json_body(response, Status::OK).await
}

pub(super) const CHUNK_SIZE: usize = 64 * 1024;
pub(super) const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub(super) const LIBRARIES: &str = "/api/v1/libraries";
pub(super) const USERS: &str = "/api/v1/admin/users";
pub(super) const LOGIN: &str = "/api/v1/auth/login";
pub(super) const ME: &str = "/api/v1/auth/me";
pub(super) const SETUP: &str = "/api/v1/auth/setup";
pub(super) const SETTINGS: &str = "/api/v1/admin/settings";
pub(super) const SETUP_ADMIN: &str = r#"{"username":"admin","password":"admin-password-123"}"#;
pub(super) const SESSION_COOKIE_NAME: &str = "arcadock_session";

pub(super) fn scoped_etag(base: &str, scope: &str) -> String {
    let digest = Sha256::digest(format!("{base}\0{scope}"));
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("\"{hex}\"")
}

pub(super) const GAMES: &str = "/api/v1/games";
pub(super) const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

pub(super) struct Fixture {
    pub(super) temp: TempDir,
    pub(super) root: PathBuf,
    pub(super) cover: PathBuf,
    pub(super) id: String,
    pub(super) state: AppState,
}

impl Fixture {
    pub(super) fn new(folder_name: &str) -> Self {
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

    pub(super) fn router(&self) -> Router {
        build_app(self.state.clone())
    }

    pub(super) fn url(&self, suffix: &str) -> String {
        format!("{GAMES}/{}{suffix}", self.id)
    }

    pub(super) async fn setup_admin_cookie(&self) -> String {
        let issued = self
            .state
            .auth
            .setup_first_admin("admin", Some("管理员"), "admin-pass-123", "test-agent")
            .await
            .unwrap();
        format!("{SESSION_COOKIE_NAME}={}", issued.raw_token)
    }
}

pub(super) fn mkdir(parent: &FsPath, name: &str) -> PathBuf {
    let path = parent.join(name);
    fs::create_dir_all(&path).unwrap();
    path
}

pub(super) fn library(id: &str, paths: &[PathBuf]) -> LibraryConfig {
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

pub(super) fn cookie_pair_from_response(response: &Response) -> String {
    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    set_cookie.split(';').next().unwrap().trim().to_owned()
}

pub(super) fn account_update(role: &str, disabled: bool, libraries: &[&str]) -> String {
    let mode = if libraries.is_empty() {
        "all"
    } else {
        "selected"
    };
    json!({"role":role, "disabled":disabled, "library_access":{"mode":mode,"library_ids":libraries}}).to_string()
}

pub(super) fn expect_status(response: Response, expected: Status) {
    assert_eq!(response.status(), expected);
}

pub(super) async fn create_user(
    admin: &Client<'_>,
    name: &str,
    password: &str,
    libraries: &[&str],
) -> Value {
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

pub(super) async fn login(guest: &Client<'_>, name: &str, password: &str) -> String {
    let data = json!({"username":name, "password":password});
    let response = guest.post(LOGIN, data.to_string()).await;
    assert_eq!(response.status(), Status::OK);
    cookie_pair_from_response(&response)
}

pub(super) async fn body_bytes(response: Response) -> Bytes {
    to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap()
}

pub(super) async fn json_body(response: Response, status: Status) -> Value {
    assert_eq!(response.status(), status);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    serde_json::from_slice(&body_bytes(response).await).unwrap()
}

pub(super) fn fields(response: &Value, expected: impl IntoIterator<Item = (&'static str, Value)>) {
    for (path, value) in expected {
        assert_eq!(response.pointer(path), Some(&value), "field {path}");
    }
}

pub(super) fn assert_library_row(row: &Value, id: &str, counts: [u32; 3], covers: &[String]) {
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

pub(super) async fn assert_not_found(response: Response) {
    let body = json_body(response, Status::NOT_FOUND).await;
    let error = &body["error"];
    assert_eq!(error["code"], "NOT_FOUND");
    assert!(!error["message"].as_str().unwrap().is_empty());
    assert_eq!(error.as_object().unwrap().len(), 2);
    assert_eq!(body.as_object().unwrap().len(), 1);
}

pub(super) fn assert_archive(bytes: &[u8], expected: &[(&str, &[u8])]) {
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

pub(super) async fn archive_bytes(response: Response) -> Bytes {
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

pub(super) const RESCAN: &str = "/api/v1/admin/rescan";
pub(super) const TOKEN: &str = "Bearer fixture-token";
pub(super) const SESSION: &str = "/api/v1/admin/session";
pub(super) const ADMIN_LIBRARIES: &str = "/api/v1/admin/libraries";
pub(super) const ADMIN_DIRS: &str = "/api/v1/admin/fs/dirs";

pub(super) fn scanned_state(config: AppConfig) -> AppState {
    let (db, catalog, pending) = load_index(&config).unwrap();
    let state = AppState::new(Arc::new(config), catalog, db.clone()).unwrap();
    for id in pending {
        state
            .scan_library(&db.get_library(&id).unwrap().unwrap().config)
            .unwrap();
    }
    state
}

pub(super) struct AdminFixture {
    pub(super) temp: TempDir,
    pub(super) config_path: PathBuf,
    pub(super) data: PathBuf,
    pub(super) root: PathBuf,
    pub(super) id: String,
}

impl AdminFixture {
    pub(super) fn new() -> Self {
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

    pub(super) fn write_config(&self, library: &str) {
        fs::write(
            &self.config_path,
            format!("[[libraries]]\nid = {library:?}\nname = 'Games'\npaths = ['repo']\n[libraries.scan]\nmode = 'flat'\n"),
        )
        .unwrap();
    }

    pub(super) fn scraper_config(&self, settings: &str) {
        let config = fs::read_to_string(&self.config_path).unwrap();
        fs::write(
            &self.config_path,
            format!("{config}[libraries.scraper]\n{settings}"),
        )
        .unwrap();
    }

    pub(super) fn seed_title(&self, title: &str) {
        let folder = mkdir(&self.data.join("meta"), &self.id);
        fs::write(
            folder.join("meta.json"),
            json!({"schema_version":1,"title":title}).to_string(),
        )
        .unwrap();
    }

    pub(super) fn admin(&self) -> Client<'static> {
        Client::new(&self.router(true, false)).admin()
    }

    pub(super) fn router(&self, enabled: bool, single_repo: bool) -> Router {
        build_app(self.state(enabled, single_repo))
    }

    pub(super) fn state(&self, enabled: bool, single_repo: bool) -> AppState {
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

    pub(super) fn edit_url(&self, suffix: &str) -> String {
        format!("/api/v1/admin/games/{}/{}", self.id, suffix)
    }

    pub(super) fn public_url(&self, suffix: &str) -> String {
        format!("{GAMES}/{}{suffix}", self.id)
    }

    pub(super) fn meta_dir(&self) -> PathBuf {
        self.data.join("meta").join(&self.id)
    }
}

pub(super) async fn assert_error(response: Response, status: Status, code: &str) {
    assert_eq!(json_body(response, status).await["error"]["code"], code);
}

pub(super) async fn wait_for_scrape_job(router: &Router, url: &str, terminal: &str) -> Value {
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

pub(super) const ARCHIVE_SOURCE_BYTES: &[u8] = b"0123456789abcdef";

pub(super) fn rom_source_fixture() -> AdminFixture {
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

pub(super) fn archive_source_fixture() -> AdminFixture {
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

pub(super) async fn wait_for_library_scan(state: &AppState, id: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while state.is_library_scanning(id) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("library scan completed");
}

pub(super) async fn wait_for_library_scan_via_api(router: Router, lib_id: &str) {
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
