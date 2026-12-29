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
mod tests;
