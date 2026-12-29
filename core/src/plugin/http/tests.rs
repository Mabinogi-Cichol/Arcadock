use super::*;

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, State};
use axum::response::IntoResponse;
use tokio::sync::Notify;

use crate::plugin::{PluginManifest, PluginRuntime, ScraperManager};

#[derive(Default)]
struct ProxyFixture {
    requests: Mutex<Vec<(SocketAddr, String)>>,
    held: Notify,
    release: Notify,
    backing_off: Notify,
}

impl ProxyFixture {
    async fn start() -> (Arc<Self>, NetworkSettings) {
        let fixture = Arc::new(Self::default());
        let router = axum::Router::new()
            .fallback(Self::reply)
            .with_state(fixture.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let network = NetworkSettings {
            proxy_url: format!("http://{address}"),
            ..Default::default()
        };
        (fixture, network)
    }

    async fn reply(
        State(fixture): State<Arc<Self>>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
        uri: axum::http::Uri,
        headers: HeaderMap,
    ) -> impl IntoResponse {
        let path = uri.path();
        let visits = {
            let mut requests = fixture.requests.lock().unwrap();
            requests.push((peer, path.to_owned()));
            requests.iter().filter(|(_, seen)| seen == path).count()
        };
        let mut response_headers = HeaderMap::new();
        let mut body = Vec::new();
        let status = match path {
            "/held" => {
                fixture.held.notify_one();
                fixture.release.notified().await;
                StatusCode::OK
            }
            "/image" => {
                body.extend_from_slice(b"\x89PNG\r\n\x1a\n");
                StatusCode::OK
            }
            "/cross" => {
                assert_eq!(headers["authorization"], "Bearer private");
                response_headers
                    .insert(LOCATION, "http://second.example.com/check".parse().unwrap());
                StatusCode::FOUND
            }
            "/check" => {
                assert_eq!(uri.host(), Some("second.example.com"));
                for name in ["authorization", "cookie", "referer", "x-api-key"] {
                    assert!(
                        headers.get(name).is_none(),
                        "{name} reached the redirect target"
                    );
                }
                StatusCode::OK
            }
            "/retry-chain" => {
                response_headers.insert(LOCATION, "/flaky".parse().unwrap());
                StatusCode::FOUND
            }
            "/flaky" if visits == 1 => StatusCode::SERVICE_UNAVAILABLE,
            "/backoff" if visits == 1 => {
                fixture.backing_off.notify_one();
                response_headers.insert(RETRY_AFTER, "1".parse().unwrap());
                StatusCode::SERVICE_UNAVAILABLE
            }
            "/cooldown" => {
                response_headers.insert(RETRY_AFTER, "4".parse().unwrap());
                StatusCode::TOO_MANY_REQUESTS
            }
            "/unauthorized" => StatusCode::UNAUTHORIZED,
            "/forbidden" => StatusCode::FORBIDDEN,
            _ => StatusCode::OK,
        };
        (status, response_headers, body)
    }

    fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|(_, path)| path.clone())
            .collect()
    }
}

fn client(network: &NetworkSettings) -> PluginHttpClient {
    PluginHttpClient::new(
        vec!["example.com".into(), "second.example.com".into()],
        network,
    )
    .unwrap()
}

async fn get(client: &PluginHttpClient, path: &str) -> Result<u16, &'static str> {
    client
        .send_request(
            "GET",
            &format!("http://example.com{path}"),
            HttpOptions::default(),
        )
        .await
        .map(|response| response.status)
}

fn short_hook(client: &PluginHttpClient, phase: &'static str) -> PluginHttpClient {
    client.for_hook(
        phase,
        std::time::Instant::now() + Duration::from_millis(500),
    )
}

#[tokio::test]
async fn search_reuse_is_keyed_by_effective_request_and_scoped_to_invocation() {
    let mut client = client(&Default::default());
    client.mock = Some(|_, url, _| {
        Ok(HttpResponse {
            status: if url.ends_with("/failed") { 404 } else { 200 },
            body: b"fixture".to_vec(),
            headers: HeaderMap::new(),
        })
    });
    client.enable_search_reuse();
    let search = short_hook(&client, "search");
    let url = "http://example.com/detail";
    let opts = HttpOptions {
        headers: BTreeMap::from([("Accept-Language".into(), "en".into())]),
        query: BTreeMap::from([("id".into(), 42.into())]),
        body: Some("first".into()),
        ..Default::default()
    };
    search
        .send_request("POST", url, opts.clone())
        .await
        .unwrap();
    assert_eq!(get(&search, "/failed").await, Ok(404));

    let mut fetch = short_hook(&client, "fetch");
    fetch.mock = Some(|_, _, _| Err("cache miss"));
    let mut equivalent = opts.clone();
    equivalent.headers = BTreeMap::from([("accept-language".into(), "en".into())]);
    equivalent.query.clear();
    assert!(fetch
        .send_request("POST", &format!("{url}?id=42"), equivalent)
        .await
        .is_ok());
    assert_eq!(
        fetch.send_request("GET", url, opts.clone()).await.err(),
        Some("cache miss")
    );
    assert_eq!(
        fetch
            .send_request("POST", "http://example.com/other", opts.clone())
            .await
            .err(),
        Some("cache miss")
    );
    let mut changed = opts.clone();
    changed
        .headers
        .insert("Accept-Language".into(), "ja".into());
    assert_eq!(
        fetch.send_request("POST", url, changed).await.err(),
        Some("cache miss")
    );
    let mut changed = opts.clone();
    changed.body = Some("second".into());
    assert_eq!(
        fetch.send_request("POST", url, changed).await.err(),
        Some("cache miss")
    );
    assert_eq!(get(&fetch, "/failed").await, Err("cache miss"));

    // A fresh invocation (including after changes to settings or language)
    // gets independent storage even when the request itself is identical.
    client.enable_search_reuse();
    client.mock = fetch.mock;
    assert_eq!(
        short_hook(&client, "fetch")
            .send_request("POST", url, opts)
            .await
            .err(),
        Some("cache miss")
    );
}

#[tokio::test]
async fn registry_shares_connections_with_thumbnails_and_keeps_old_proxy_in_flight() {
    let (first, network) = ProxyFixture::start().await;
    let (second, mut replacement) = ProxyFixture::start().await;
    let dir = tempfile::tempdir().unwrap();
    let manager = ScraperManager::load(dir.path().into(), crate::plugin::tests::manager_catalog())
        .await
        .unwrap();
    manager
        .update_network_settings(network.clone())
        .await
        .unwrap();
    let old_snapshot = manager.registry();
    let plugin = old_snapshot.plugin("steam").unwrap();
    let (runtime, _) = manager
        .invocation(
            &old_snapshot,
            plugin,
            &Default::default(),
            BTreeMap::new(),
            true,
        )
        .unwrap();
    let root = "http://store.steampowered.com";
    runtime
        .http
        .send_request("GET", &format!("{root}/first"), HttpOptions::default())
        .await
        .unwrap();
    manager.update_network_settings(network).await.unwrap();
    let thumb = manager.plugin_http_client("steam").unwrap().unwrap();
    assert_eq!(
        thumb
            .download_image(&format!("{root}/image"))
            .await
            .unwrap()
            .1,
        "png"
    );
    let held = tokio::spawn(async move {
        runtime
            .http
            .send_request("GET", &format!("{root}/held"), HttpOptions::default())
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), first.held.notified())
        .await
        .unwrap();
    replacement.request_timeout_secs = 4;
    manager
        .update_network_settings(replacement.clone())
        .await
        .unwrap();
    let after_proxy_update = manager.plugin_http_client("steam").unwrap().unwrap();
    assert_eq!(
        after_proxy_update
            .download_image(&format!("{root}/image"))
            .await
            .unwrap()
            .1,
        "png"
    );
    first.release.notify_one();
    assert_eq!(held.await.unwrap().unwrap().status, 200);
    assert_eq!(thumb.transport.network.request_timeout_secs, 15);
    assert_eq!(after_proxy_update.transport.network.request_timeout_secs, 4);
    let first_requests = first.requests.lock().unwrap().clone();
    assert_eq!(first.paths(), ["/first", "/image", "/held"]);
    assert!(first_requests
        .iter()
        .all(|(peer, _)| *peer == first_requests[0].0));

    replacement.request_timeout_secs = 6;
    manager.update_network_settings(replacement).await.unwrap();
    let after_timeout_update = manager.plugin_http_client("steam").unwrap().unwrap();
    after_timeout_update
        .download_image(&format!("{root}/image"))
        .await
        .unwrap();
    let requests = second.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_ne!(requests[0].0, requests[1].0);
    assert_eq!(
        after_timeout_update.transport.network.request_timeout_secs,
        6
    );
}

#[tokio::test]
async fn redirects_clear_cross_origin_headers_and_enforce_each_wrappers_allowlist() {
    let (proxy, network) = ProxyFixture::start().await;
    let client = client(&network);
    let options = HttpOptions {
        headers: BTreeMap::from([
            ("authorization".into(), "Bearer private".into()),
            ("cookie".into(), "sid=private".into()),
            ("referer".into(), "http://example.com/private".into()),
            ("x-api-key".into(), "private".into()),
        ]),
        ..Default::default()
    };
    let url = "http://example.com/cross";
    assert_eq!(
        client
            .send_request("GET", url, options.clone())
            .await
            .unwrap()
            .status,
        200
    );
    let restricted = PluginHttpClient::with_transport(
        client.transport.clone(),
        vec!["example.com".into()],
        "restricted",
    )
    .unwrap();
    assert_eq!(
        restricted.send_request("GET", url, options).await.err(),
        Some("request host is not in allowed_hosts")
    );
    assert_eq!(proxy.paths(), ["/cross", "/check", "/cross"]);
}

#[tokio::test]
async fn direct_transport_blocks_loopback_literals_and_dns() {
    let (listener, proxy) = ProxyFixture::start().await;
    let port = Url::parse(&proxy.proxy_url).unwrap().port().unwrap();
    let client = PluginHttpClient::new(
        vec!["127.0.0.1".into(), "localhost".into()],
        &NetworkSettings::default(),
    )
    .unwrap();
    assert_eq!(
        client
            .send_request(
                "GET",
                &format!("http://127.0.0.1:{port}"),
                HttpOptions::default()
            )
            .await
            .err(),
        Some("request target is a blocked IP address")
    );
    assert_eq!(
        client
            .send_request(
                "GET",
                &format!("http://localhost:{port}"),
                HttpOptions::default()
            )
            .await
            .err(),
        Some("plugin HTTP connection failed")
    );
    assert!(listener.paths().is_empty());
}

#[tokio::test]
async fn concurrent_hooks_diagnose_their_own_http_status() {
    let (_, network) = ProxyFixture::start().await;
    let mut manifest =
        PluginManifest::parse(crate::plugin::manifest::tests::MANIFEST, None).unwrap();
    manifest.allowed_hosts = vec!["example.com".into()];
    let runtime = PluginRuntime::new(
        &manifest,
        r#"
            return {search = function(ctx, path)
                local response = arcadock.http.get("http://example.com/" .. path)
                error("upstream rejected this request")
            end}
        "#
        .into(),
        &network,
    )
    .unwrap();
    let context = Default::default();
    let (a, b) = tokio::join!(
        runtime.call_search(&context, "unauthorized"),
        runtime.call_search(&context, "forbidden"),
    );
    assert!(a.unwrap_err().contains("HTTP 401"));
    assert!(b.unwrap_err().contains("HTTP 403"));
    assert_eq!(runtime.http.error_status(), None);
}

#[tokio::test]
async fn retry_and_redirect_charge_each_hop_and_rate_wait_holds_no_permit() {
    let (proxy, network) = ProxyFixture::start().await;
    let client = client(&network);
    assert_eq!(get(&client, "/retry-chain").await, Ok(200));
    assert_eq!(
        proxy.paths(),
        ["/retry-chain", "/flaky", "/retry-chain", "/flaky"]
    );

    let origin = client
        .transport
        .limits
        .for_url(&Url::parse("http://EXAMPLE.COM:80").unwrap());
    let mut waiting = std::pin::pin!(get(&client, "/wait"));
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut waiting)
            .await
            .is_err()
    );
    assert_eq!(origin.available_permits(), 4);
    let no_budget = client.for_hook(
        "search",
        std::time::Instant::now() + Duration::from_millis(100),
    );
    assert_eq!(get(&no_budget, "/too-late").await, Err(REQUEST_TIMEOUT));
    assert_eq!(proxy.paths().len(), 4);
    assert_eq!(waiting.await, Ok(200));
}

#[tokio::test]
async fn retry_backoff_releases_the_origin_permit() {
    let (proxy, network) = ProxyFixture::start().await;
    let client = client(&network);
    let origin = client
        .transport
        .limits
        .for_url(&Url::parse("http://example.com").unwrap());
    let mut backing_off = std::pin::pin!(get(&client, "/backoff"));
    tokio::select! {
        result = &mut backing_off => panic!("request finished before backoff: {result:?}"),
        _ = proxy.backing_off.notified() => {}
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut backing_off)
            .await
            .is_err()
    );
    assert_eq!(origin.available_permits(), 4);
    assert_eq!(get(&client, "/other").await, Ok(200));
    assert_eq!(backing_off.await, Ok(200));
    assert_eq!(proxy.paths(), ["/backoff", "/other", "/backoff"]);
}

#[tokio::test]
async fn long_429_cooldown_crosses_tasks_and_transport_updates() {
    let (first, network) = ProxyFixture::start().await;
    let (second, updated) = ProxyFixture::start().await;
    let client = client(&network);
    let search = short_hook(&client, "search");
    assert_eq!(get(&search, "/cooldown").await, Err(REQUEST_TIMEOUT));
    assert_eq!(search.error_status(), Some(429));
    assert_eq!(first.paths(), ["/cooldown"]);

    let new_client = PluginHttpClient::with_transport(
        Arc::new(client.transport.with_network(&updated).unwrap()),
        vec!["example.com".into(), "second.example.com".into()],
        "second_plugin",
    )
    .unwrap();
    let start = Instant::now();
    let (blocked, other_origin) = tokio::join!(
        new_client.send_request_bounded(
            "GET",
            "http://EXAMPLE.COM:80/blocked",
            HttpOptions::default(),
            Some(Duration::from_secs(3))
        ),
        new_client.download_image("http://second.example.com/image"),
    );
    assert_eq!(blocked.err(), Some(REQUEST_TIMEOUT));
    assert_eq!(other_origin.unwrap().1, "png");
    assert!(start.elapsed() < Duration::from_secs(1));
    let mut manifest =
        PluginManifest::parse(crate::plugin::manifest::tests::MANIFEST, None).unwrap();
    manifest.allowed_hosts = vec!["example.com".into()];
    let runtime = PluginRuntime::with_script(
        &manifest,
        Arc::new(super::super::PluginScript::new(
            r#"
                return { search = function()
                    local response = arcadock.http.get("http://example.com/blocked",
                        { allow_error = true, timeout_secs = 1 })
                    assert(response.status == 0)
                    assert(response.body == "" and next(response.headers) == nil)
                    assert(response.error == "plugin HTTP request timed out")
                    return {}
                end }
            "#
            .into(),
        )),
        new_client.transport.clone(),
    )
    .unwrap();
    assert!(runtime
        .call_search(&Default::default(), "budget")
        .await
        .unwrap()
        .is_empty());
    assert_eq!(second.paths(), ["/image"]);
}

#[tokio::test]
async fn retries_timeout_and_retry_after_then_returns_success() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let mut client = PluginHttpClient::new(Vec::new(), &NetworkSettings::default()).unwrap();
    client.mock = Some(|_, _, _| {
        let mut headers = HeaderMap::new();
        let status = match CALLS.fetch_add(1, Ordering::Relaxed) {
            0 => return Err(REQUEST_TIMEOUT),
            1 => {
                headers.insert(RETRY_AFTER, "0".parse().unwrap());
                429
            }
            2 => 200,
            _ => panic!("retry budget exhausted"),
        };
        Ok(HttpResponse {
            status,
            headers,
            body: Vec::new(),
        })
    });
    let response = client
        .send_request("GET", "https://example.com", HttpOptions::default())
        .await
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(CALLS.load(Ordering::Relaxed), 3);
    assert_eq!(client.error_status(), None);
}

#[test]
fn preserves_retry_after_seconds_and_http_dates() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(59);
    let mut headers = HeaderMap::new();
    for (header, delay) in [
        ("3600", Some(3600)),
        ("1", Some(1)),
        ("Thu, 01 Jan 1970 00:00:00 GMT", Some(0)),
        ("Thu, 01 Jan 1970 00:01:00 GMT", Some(1)),
        ("Fri, 02 Jan 1970 00:00:00 GMT", Some(86_341)),
        ("absent", None),
    ] {
        headers.insert(RETRY_AFTER, header.parse().unwrap());
        assert_eq!(retry_after(&headers, now), delay.map(Duration::from_secs));
    }
}

#[test]
fn matches_exact_domains_and_wildcard_subdomains() {
    assert!(host_matches("API.example.COM", "api.example.com"));
    assert!(host_matches("one.two.EXAMPLE.com", "*.example.COM"));
    for host in ["example.com", "badexample.com", "example.com.evil.net"] {
        assert!(!host_matches(host, "*.example.com"));
    }
    assert!(!host_matches("sub.api.example.com", "api.example.com"));
}

#[test]
fn blocks_nonpublic_addresses() {
    for ip in [
        "127.2.3.4",
        "10.0.0.1",
        "172.31.0.1",
        "192.168.0.1",
        "169.254.2.3",
        "0.0.0.0",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fc00::1",
        "fd00::1",
        "febf::1",
        "ff02::1",
        "::ffff:127.0.0.1",
    ] {
        assert!(blocked_ip(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8", "172.32.0.1", "2606:4700::1111", "::ffff:8.8.8.8"] {
        assert!(!blocked_ip(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn recognizes_image_signatures() {
    assert_eq!(image_extension(b"\x89PNG\r\n\x1a\n"), Some("png"));
    assert_eq!(image_extension(b"\xff\xd8\xff"), Some("jpg"));
    assert_eq!(image_extension(b"RIFF\0\0\0\0WEBP"), Some("webp"));
    assert_eq!(image_extension(b"\0\0\x01\0\x01\0"), Some("ico"));
    assert_eq!(image_extension(b"GIF87a"), Some("gif"));
    assert_eq!(image_extension(b"GIF89a"), Some("gif"));
    assert_eq!(image_extension(b"\0\0\0\x18ftypavif"), Some("avif"));
    assert_eq!(image_extension(b"\0\0\0\x18ftypavis"), Some("avif"));
    assert_eq!(image_extension(b"\0\0\0\x18ftypheic"), None);
    assert_eq!(image_extension(b"RIFF\0\0\0\0WAVE"), None);
    assert_eq!(image_extension(b"RIFF"), None);
}
