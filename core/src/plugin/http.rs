use std::collections::BTreeMap;
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HOST, LOCATION, PROXY_AUTHORIZATION, RETRY_AFTER};
use reqwest::{Client, Method, Response, StatusCode};
use serde::Deserialize;
use tokio::time::{sleep, timeout_at, Instant};
use url::Url;

use super::outbound::{OutboundLimits, OutboundWait};
use super::settings::NetworkSettings;

const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const REQUEST_TIMEOUT: &str = "plugin HTTP request timed out";

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct HttpOptions {
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, serde_json::Value>,
    pub body: Option<String>,
    pub timeout_secs: Option<u64>,
}

#[derive(Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(super) struct HttpTransport {
    client: OnceLock<Result<Client, &'static str>>,
    network: NetworkSettings,
    limits: Arc<OutboundLimits>,
}

impl HttpTransport {
    pub(super) fn new(network: NetworkSettings) -> Self {
        Self {
            client: OnceLock::new(),
            network,
            limits: Arc::default(),
        }
    }

    pub(super) fn with_network(&self, network: &NetworkSettings) -> Option<Self> {
        (self.network != *network).then(|| Self {
            client: OnceLock::new(),
            network: network.clone(),
            limits: self.limits.clone(),
        })
    }

    pub(super) fn network(&self) -> &NetworkSettings {
        &self.network
    }

    fn build_client(&self) -> Result<Client, &'static str> {
        self.network.validate()?;
        let builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(Duration::from_secs(self.network.request_timeout_secs));
        let builder = if self.network.proxy_url.is_empty() {
            builder.dns_resolver(Arc::new(PublicResolver))
        } else {
            builder.proxy(
                reqwest::Proxy::all(&self.network.proxy_url).map_err(|_| "invalid proxy_url")?,
            )
        };
        builder
            .build()
            .map_err(|_| "cannot build plugin HTTP client")
    }
}

#[derive(Clone)]
pub struct PluginHttpClient {
    transport: Arc<HttpTransport>,
    allowed_hosts: Arc<[String]>,
    source: Arc<str>,
    hook: Option<Arc<HookRequestContext>>,
    reuse: Option<Arc<Mutex<SearchResponses>>>,
    #[cfg(test)]
    pub(super) mock: Option<MockTransport>,
}

type SearchResponses = Vec<(RequestKey, HttpResponse)>;

#[derive(PartialEq)]
struct RequestKey {
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<String>,
}

impl RequestKey {
    fn new(method: &str, url: &str, options: HttpOptions) -> Result<Self, &'static str> {
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| "invalid HTTP method")?;
        let mut url = Url::parse(url).map_err(|_| "invalid request URL")?;
        let headers = request_headers(options.headers)?;
        for (key, value) in options.query {
            let value = match value {
                serde_json::Value::String(value) => value,
                serde_json::Value::Number(_) | serde_json::Value::Bool(_) => value.to_string(),
                _ => return Err("HTTP query values must be strings, numbers or booleans"),
            };
            url.query_pairs_mut().append_pair(&key, &value);
        }
        Ok(Self {
            method,
            url,
            headers,
            body: options.body,
        })
    }
}

enum AttemptError {
    Transport(&'static str),
    Budget,
}

impl From<&'static str> for AttemptError {
    fn from(reason: &'static str) -> Self {
        Self::Transport(reason)
    }
}

#[derive(Clone, Copy)]
struct RequestBudget {
    max_bytes: usize,
    timeout: Duration,
    deadline: Instant,
}

struct HookRequestContext {
    phase: &'static str,
    deadline: Instant,
    last_status: AtomicU16,
}

#[derive(Debug, Default)]
struct NetworkStats {
    requests: u32,
    redirects: u32,
    retries: u32,
    wait: OutboundWait,
    backoff: Duration,
    response_headers: u32,
    ttfb: Duration,
    body_bytes: usize,
}

#[cfg(test)]
pub(crate) type MockTransport = fn(&str, &str, HttpOptions) -> Result<HttpResponse, &'static str>;

impl PluginHttpClient {
    #[cfg(test)]
    pub fn new(
        allowed_hosts: Vec<String>,
        network: &NetworkSettings,
    ) -> Result<Self, &'static str> {
        Self::with_transport(
            Arc::new(HttpTransport::new(network.clone())),
            allowed_hosts,
            "",
        )
    }

    pub(super) fn with_transport(
        transport: Arc<HttpTransport>,
        allowed_hosts: Vec<String>,
        source: &str,
    ) -> Result<Self, &'static str> {
        let mut built = false;
        transport
            .client
            .get_or_init(|| {
                built = true;
                transport.build_client()
            })
            .as_ref()
            .map_err(|reason| *reason)?;
        tracing::debug!(
            source,
            phase = "client_acquire",
            client_hit = !built,
            "plugin HTTP client acquired"
        );
        Ok(Self {
            transport,
            allowed_hosts: allowed_hosts.into(),
            source: source.into(),
            hook: None,
            reuse: None,
            #[cfg(test)]
            mock: None,
        })
    }

    pub(super) fn enable_search_reuse(&mut self) {
        // This client belongs to one item/provider invocation and its immutable
        // script, settings, languages and transport snapshot.
        self.reuse = Some(Arc::default());
    }

    pub(super) fn source(&self) -> Arc<str> {
        self.source.clone()
    }

    pub(super) fn for_hook(&self, phase: &'static str, deadline: std::time::Instant) -> Self {
        Self {
            hook: Some(Arc::new(HookRequestContext {
                phase,
                deadline: deadline.into(),
                last_status: AtomicU16::default(),
            })),
            ..self.clone()
        }
    }

    pub(super) fn hook_deadline(&self) -> std::time::Instant {
        self.hook
            .as_ref()
            .expect("hook request context")
            .deadline
            .into_std()
    }

    pub async fn send_request(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        self.send_request_bounded(method, url, options, None).await
    }

    pub(super) async fn send_request_bounded(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
        total_budget: Option<Duration>,
    ) -> Result<HttpResponse, &'static str> {
        let reuse = self
            .reuse
            .as_ref()
            .zip(self.hook.as_ref())
            .and_then(|(responses, hook)| {
                if !matches!(hook.phase, "search" | "fetch")
                    || Instant::now() >= hook.deadline
                    || options
                        .timeout_secs
                        .is_some_and(|seconds| !(1..=60).contains(&seconds))
                {
                    return None;
                }
                let key = RequestKey::new(method, url, options.clone()).ok()?;
                self.check_url(&key.url).ok()?;
                Some((responses, hook.phase, key))
            });
        if let Some((responses, "fetch", key)) = &reuse {
            let responses = responses.lock().unwrap();
            if let Some((_, response)) = responses.iter().find(|(previous, _)| previous == key) {
                self.record_status(response.status);
                return Ok(response.clone());
            }
        }
        let result = self
            .send_observed(method, url, options, MAX_BODY_BYTES, "http", total_budget)
            .await;
        if let (Some((responses, "search", key)), Ok(response)) = (reuse, &result) {
            if response.status == 200 && !response.body.is_empty() {
                let mut responses = responses.lock().unwrap();
                let used: usize = responses
                    .iter()
                    .map(|(_, response)| response.body.len())
                    .sum();
                if responses.len() < 8
                    && response.body.len() <= MAX_BODY_BYTES.saturating_sub(used)
                    && !responses.iter().any(|(previous, _)| *previous == key)
                {
                    responses.push((key, response.clone()));
                }
            }
        }
        result
    }

    async fn send_observed(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
        max_bytes: usize,
        phase: &'static str,
        total_budget: Option<Duration>,
    ) -> Result<HttpResponse, &'static str> {
        let started = Instant::now();
        let timeout = match options.timeout_secs {
            Some(seconds @ 1..=60) => Duration::from_secs(seconds),
            Some(_) => return Err("HTTP timeout_secs must be between 1 and 60"),
            None => Duration::from_secs(self.transport.network.request_timeout_secs),
        };
        let budget = total_budget.unwrap_or(timeout * 3 + Duration::from_millis(600));
        let deadline = self
            .hook
            .as_ref()
            .map_or(started + budget, |hook| hook.deadline.min(started + budget));
        let budget = RequestBudget {
            max_bytes,
            timeout,
            deadline,
        };
        let mut stats = NetworkStats::default();
        let result = timeout_at(
            deadline,
            self.send_with_retry(method, url, &options, budget, &mut stats),
        )
        .await
        .unwrap_or(Err(REQUEST_TIMEOUT));
        tracing::debug!(
            source = %self.source,
            phase = self.hook.as_ref().map_or(phase, |hook| hook.phase),
            elapsed_ms = started.elapsed().as_millis(),
            ?stats,
            "plugin HTTP request summary"
        );
        result
    }

    async fn send_with_retry(
        &self,
        method: &str,
        url: &str,
        options: &HttpOptions,
        budget: RequestBudget,
        stats: &mut NetworkStats,
    ) -> Result<HttpResponse, &'static str> {
        for attempt in 0..3 {
            self.record_status(0);
            let backoff = Duration::from_millis(200 << attempt);
            let retry_backoff = (attempt < 2).then_some(backoff);
            #[cfg(test)]
            let mocked = self.mock.map(|mock| {
                mock(method, url, options.clone())
                    .inspect(|response| self.record_status(response.status))
                    .map_err(AttemptError::from)
            });
            #[cfg(not(test))]
            let mocked = None;
            let result = match mocked {
                Some(result) => result,
                None => {
                    self.request(method, url, options.clone(), budget, retry_backoff, stats)
                        .await
                }
            };
            let (delay, cooldown) = match result {
                Ok(response) if retry_backoff.is_some() && retryable(response.status) => (
                    retry_after(&response.headers, SystemTime::now()).unwrap_or(backoff),
                    response.status == 429,
                ),
                Err(AttemptError::Transport(REQUEST_TIMEOUT)) if retry_backoff.is_some() => {
                    (backoff, false)
                }
                Ok(response) => return Ok(response),
                Err(AttemptError::Transport(reason)) => return Err(reason),
                Err(AttemptError::Budget) => return Err(REQUEST_TIMEOUT),
            };
            let started = Instant::now();
            if delay >= budget.deadline.saturating_duration_since(started) {
                return Err(REQUEST_TIMEOUT);
            }
            sleep(delay).await;
            if cooldown {
                stats.wait.cooldown += started.elapsed();
            } else {
                stats.backoff += started.elapsed();
            }
            stats.retries += 1;
        }
        unreachable!("retry loop returns after its final attempt")
    }

    pub async fn download_image(&self, url: &str) -> Result<(Vec<u8>, &'static str), &'static str> {
        self.download_image_with_headers(url, BTreeMap::new()).await
    }

    pub async fn download_image_with_headers(
        &self,
        url: &str,
        headers: BTreeMap<String, String>,
    ) -> Result<(Vec<u8>, &'static str), &'static str> {
        let options = HttpOptions {
            headers,
            ..Default::default()
        };
        let response = self
            .send_observed("GET", url, options, MAX_IMAGE_BYTES, "image", None)
            .await?;
        if !(200..300).contains(&response.status) || response.body.len() > MAX_IMAGE_BYTES {
            return Err("invalid image response");
        }
        let extension = image_extension(&response.body).ok_or("unsupported image format")?;
        Ok((response.body, extension))
    }

    fn record_status(&self, status: u16) {
        if let Some(hook) = &self.hook {
            hook.last_status.store(status, Ordering::Relaxed);
        }
    }

    pub(super) fn error_status(&self) -> Option<u16> {
        let status = self.hook.as_ref()?.last_status.load(Ordering::Relaxed);
        (status >= 400).then_some(status)
    }

    async fn request(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
        budget: RequestBudget,
        retry_backoff: Option<Duration>,
        stats: &mut NetworkStats,
    ) -> Result<HttpResponse, AttemptError> {
        let RequestKey {
            mut method,
            mut url,
            mut headers,
            mut body,
        } = RequestKey::new(method, url, options)?;
        for hop in 0..=MAX_REDIRECTS {
            self.check_url(&url)?;
            let origin = self.transport.limits.for_url(&url);
            let permit = origin
                .acquire(budget.deadline, &mut stats.wait)
                .await
                .ok_or(AttemptError::Budget)?;
            let client = self
                .transport
                .client
                .get()
                .expect("initialized transport")
                .as_ref()
                .map_err(|reason| *reason)?;
            let mut request = client
                .request(method.clone(), url.clone())
                .headers(headers.clone())
                .timeout(budget.timeout);
            if let Some(body) = &body {
                request = request.body(body.clone());
            }
            stats.requests += 1;
            let started = Instant::now();
            let response = request.send().await.map_err(|error| {
                if error.is_timeout() {
                    REQUEST_TIMEOUT
                } else if error.is_connect() {
                    "plugin HTTP connection failed"
                } else {
                    "plugin HTTP request failed"
                }
            })?;
            stats.response_headers += 1;
            stats.ttfb += started.elapsed();
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS {
                let delay = retry_after(response.headers(), SystemTime::now())
                    .unwrap_or_else(|| retry_backoff.unwrap_or(Duration::from_millis(400)));
                origin.cool_down(delay);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .filter(|_| matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308));
            let Some(location) = location else {
                let status = status.as_u16();
                self.record_status(status);
                let headers = response.headers().clone();
                let body = if retry_backoff.is_some() && retryable(status) {
                    Vec::new()
                } else {
                    read_body(response, budget.max_bytes).await?
                };
                stats.body_bytes += body.len();
                return Ok(HttpResponse {
                    status,
                    headers,
                    body,
                });
            };
            if hop == MAX_REDIRECTS {
                break;
            }
            let location = location
                .to_str()
                .map_err(|_| "invalid HTTP redirect location")?;
            let next = url
                .join(location)
                .map_err(|_| "invalid HTTP redirect URL")?;
            if (status == StatusCode::SEE_OTHER && method != Method::HEAD)
                || (matches!(status.as_u16(), 301 | 302) && method == Method::POST)
            {
                method = Method::GET;
                body = None;
                for name in [
                    "content-length",
                    "content-type",
                    "transfer-encoding",
                    "content-encoding",
                ] {
                    headers.remove(name);
                }
            }
            if url.origin() != next.origin() {
                if body.is_some() {
                    return Err("cannot forward a request body across origins".into());
                }
                headers.clear();
            }
            stats.redirects += 1;
            url = next;
            drop(response);
            drop(permit);
        }
        Err("too many HTTP redirects".into())
    }

    pub(crate) fn check_url(&self, url: &Url) -> Result<(), &'static str> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err("plugin HTTP requests require http or https");
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("request URL must not contain credentials");
        }
        let host = url.host_str().ok_or("request URL is missing its host")?;
        if !self
            .allowed_hosts
            .iter()
            .any(|pattern| host_matches(host, pattern))
        {
            return Err("request host is not in allowed_hosts");
        }
        if self.transport.network.proxy_url.is_empty() {
            let ip = match url.host() {
                Some(url::Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
                Some(url::Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
                _ => None,
            };
            if ip.is_some_and(blocked_ip) {
                return Err("request target is a blocked IP address");
            }
        }
        Ok(())
    }
}

fn retryable(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

pub(super) fn request_headers(input: BTreeMap<String, String>) -> Result<HeaderMap, &'static str> {
    let mut headers = HeaderMap::new();
    for (name, value) in input {
        let name = reqwest::header::HeaderName::try_from(name.as_str())
            .map_err(|_| "invalid request header name")?;
        if name == HOST || name == PROXY_AUTHORIZATION {
            return Err("request header is controlled by the HTTP client");
        }
        headers.insert(
            name,
            reqwest::header::HeaderValue::try_from(value)
                .map_err(|_| "invalid request header value")?,
        );
    }
    Ok(headers)
}

fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let (_, date) = value.split_once(", ")?;
    let mut parts = date.split_whitespace();
    let day = parts.next()?.parse::<i64>().ok()?;
    let month = parts.next()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|name| *name == month)?;
    let year = parts.next()?.parse::<i64>().ok()?;
    let mut time = parts.next()?.split(':');
    let hour = time.next()?.parse::<i64>().ok()?;
    let minute = time.next()?.parse::<i64>().ok()?;
    let second = time.next()?.parse::<i64>().ok()?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = [
        31,
        28 + i64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if parts.next() != Some("GMT")
        || parts.next().is_some()
        || time.next().is_some()
        || !(0..=9999).contains(&year)
        || !(1..=days_in_month[month]).contains(&day)
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..60).contains(&second)
    {
        return None;
    }
    let days_before_year = |year: i64| {
        let previous = year - 1;
        previous * 365 + previous.div_euclid(4) - previous.div_euclid(100)
            + previous.div_euclid(400)
    };
    let days = days_before_year(year) - days_before_year(1970)
        + days_in_month[..month].iter().sum::<i64>()
        + day
        - 1;
    let epoch_seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    let seconds = i128::from(epoch_seconds) - crate::util::system_time_to_epoch_secs(now);
    Some(Duration::from_secs(seconds.max(0) as u64))
}

fn host_matches(host: &str, pattern: &str) -> bool {
    let Some(domain) = pattern.strip_prefix("*.") else {
        return host.eq_ignore_ascii_case(pattern);
    };
    let Some(offset) = host.len().checked_sub(domain.len()) else {
        return false;
    };
    offset > 1
        && host.as_bytes()[offset - 1] == b'.'
        && host
            .get(offset..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(domain))
}

struct PublicResolver;

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            // Validate the addresses used by the connector, avoiding a second DNS lookup.
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addresses.is_empty() || addresses.iter().any(|addr| blocked_ip(addr.ip())) {
                return Err(io::Error::other(
                    "request target resolved to a blocked or empty address set",
                )
                .into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

fn blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.octets()[0] == 0
                || ip.is_multicast()
                || ip.is_broadcast()
        }
        IpAddr::V6(ip) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return blocked_ip(ip.into());
            }
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
    }
}

async fn read_body(mut response: Response, max: usize) -> Result<Vec<u8>, &'static str> {
    if response
        .content_length()
        .is_some_and(|len| len > max as u64)
    {
        return Err("HTTP response body exceeds its size limit");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if error.is_timeout() {
            REQUEST_TIMEOUT
        } else {
            "cannot read HTTP response body"
        }
    })? {
        if chunk.len() > max - body.len() {
            return Err("HTTP response body exceeds its size limit");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn image_extension(body: &[u8]) -> Option<&'static str> {
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if body.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else if body.starts_with(b"\x00\x00\x01\x00") {
        Some("ico")
    } else if body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a") {
        Some("gif")
    } else if body
        .get(4..12)
        .is_some_and(|brand| brand == b"ftypavif" || brand == b"ftypavis")
    {
        Some("avif")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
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
        let manager =
            ScraperManager::load(dir.path().into(), crate::plugin::tests::manager_catalog())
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
}
