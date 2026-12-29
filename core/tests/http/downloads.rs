use super::common::*;
use arcadock::compute_item_id;
use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, StatusCode as Status};
use serde_json::{json, Value};
use std::fs;
use std::io;
use tower::ServiceExt;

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
