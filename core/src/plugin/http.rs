use std::collections::BTreeMap;
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HOST, LOCATION, PROXY_AUTHORIZATION, RETRY_AFTER};
use reqwest::{Client, Method, Response, StatusCode};
use serde::Deserialize;
use url::Url;

use super::settings::NetworkSettings;

const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: &str = "plugin HTTP request timed out";

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct HttpOptions {
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, serde_json::Value>,
    pub body: Option<String>,
    pub timeout_secs: Option<u64>,
}

pub struct HttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

#[derive(Clone)]
pub struct PluginHttpClient {
    client: Client,
    allowed_hosts: Vec<String>,
    timeout: Duration,
    direct: bool,
    last_status: Arc<AtomicU16>,
    #[cfg(test)]
    pub(super) mock: Option<MockTransport>,
}

#[cfg(test)]
pub(crate) type MockTransport = fn(&str, &str, HttpOptions) -> Result<HttpResponse, &'static str>;

impl PluginHttpClient {
    pub fn new(
        allowed_hosts: Vec<String>,
        network: &NetworkSettings,
    ) -> Result<Self, &'static str> {
        network.validate()?;
        let timeout = Duration::from_secs(network.request_timeout_secs);
        let direct = network.proxy_url.is_empty();
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(timeout);
        builder = if direct {
            builder.dns_resolver(Arc::new(PublicResolver))
        } else {
            builder.proxy(reqwest::Proxy::all(&network.proxy_url).map_err(|_| "invalid proxy_url")?)
        };
        Ok(Self {
            client: builder
                .build()
                .map_err(|_| "cannot build plugin HTTP client")?,
            allowed_hosts,
            timeout,
            direct,
            last_status: Arc::default(),
            #[cfg(test)]
            mock: None,
        })
    }

    pub async fn send_request(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
    ) -> Result<HttpResponse, &'static str> {
        self.send_with_retry(method, url, options, MAX_BODY_BYTES)
            .await
    }

    async fn send_with_retry(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
        max_bytes: usize,
    ) -> Result<HttpResponse, &'static str> {
        for attempt in 0..2 {
            let result = self
                .send_once(method, url, options.clone(), max_bytes, true)
                .await;
            let delay = match &result {
                Ok(response) if retryable(response.status) => {
                    retry_after(&response.headers, SystemTime::now())
                }
                Err(reason) if *reason == REQUEST_TIMEOUT => None,
                _ => return result,
            };
            tokio::time::sleep(delay.unwrap_or(Duration::from_millis(200 << attempt))).await;
        }
        self.send_once(method, url, options, max_bytes, false).await
    }

    async fn send_once(
        &self,
        method: &str,
        url: &str,
        options: HttpOptions,
        max_bytes: usize,
        may_retry: bool,
    ) -> Result<HttpResponse, &'static str> {
        self.record_status(0);
        #[cfg(test)]
        if let Some(mock) = self.mock {
            let response = mock(method, url, options)?;
            self.record_status(response.status);
            return Ok(response);
        }
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| "invalid HTTP method")?;
        let response = self.request(method, url, options).await?;
        let status = response.status().as_u16();
        self.record_status(status);
        Ok(HttpResponse {
            status,
            headers: response.headers().clone(),
            body: if may_retry && retryable(status) {
                Vec::new()
            } else {
                read_body(response, max_bytes).await?
            },
        })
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
            .send_with_retry("GET", url, options, MAX_IMAGE_BYTES)
            .await?;
        if !(200..300).contains(&response.status) || response.body.len() > MAX_IMAGE_BYTES {
            return Err("invalid image response");
        }
        let extension = image_extension(&response.body).ok_or("unsupported image format")?;
        Ok((response.body, extension))
    }

    fn record_status(&self, status: u16) {
        self.last_status.store(status, Ordering::Relaxed);
    }

    pub(super) fn take_error_status(&self) -> Option<u16> {
        let status = self.last_status.swap(0, Ordering::Relaxed);
        (status >= 400).then_some(status)
    }

    async fn request(
        &self,
        mut method: Method,
        url: &str,
        options: HttpOptions,
    ) -> Result<Response, &'static str> {
        let mut url = Url::parse(url).map_err(|_| "invalid request URL")?;
        let mut headers = HeaderMap::new();
        for (name, value) in options.headers {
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
        for (key, value) in options.query {
            let value = match value {
                serde_json::Value::String(value) => value,
                serde_json::Value::Number(_) | serde_json::Value::Bool(_) => value.to_string(),
                _ => return Err("HTTP query values must be strings, numbers or booleans"),
            };
            url.query_pairs_mut().append_pair(&key, &value);
        }
        let timeout = match options.timeout_secs {
            Some(seconds @ 1..=60) => Duration::from_secs(seconds),
            Some(_) => return Err("HTTP timeout_secs must be between 1 and 60"),
            None => self.timeout,
        };
        let mut body = options.body;
        for hop in 0..=MAX_REDIRECTS {
            self.check_url(&url)?;
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .headers(headers.clone())
                .timeout(timeout);
            if let Some(body) = &body {
                request = request.body(body.clone());
            }
            let response = request.send().await.map_err(|error| {
                if error.is_timeout() {
                    REQUEST_TIMEOUT
                } else if error.is_connect() {
                    "plugin HTTP connection failed"
                } else {
                    "plugin HTTP request failed"
                }
            })?;
            let status = response.status();
            if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            let Some(location) = response.headers().get(LOCATION) else {
                return Ok(response);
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
                    return Err("cannot forward a request body across origins");
                }
                headers.clear();
            }
            url = next;
        }
        Err("too many HTTP redirects")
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
        if self.direct {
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

fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds).min(MAX_RETRY_DELAY));
    }
    // Compare the IMF-fixdate with UTC at the possible delays, since the wait is capped.
    let (_, date) = value.split_once(", ")?;
    let mut parts = date.split_whitespace();
    let day = parts.next()?;
    let month = parts.next()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|name| *name == month)?
        + 1;
    let year = parts.next()?;
    let time = parts.next()?;
    if parts.next() != Some("GMT") || parts.next().is_some() {
        return None;
    }
    let deadline = format!("{year}-{month:02}-{day}T{time}Z");
    (0..MAX_RETRY_DELAY.as_secs())
        .map(Duration::from_secs)
        .find(|delay| crate::catalog::format_utc(now + *delay) >= deadline)
        .or(Some(MAX_RETRY_DELAY))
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
        assert_eq!(client.take_error_status(), None);
    }

    #[test]
    fn caps_retry_after_seconds_and_http_dates() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(59);
        let mut headers = HeaderMap::new();
        for (header, delay) in [
            ("3600", Some(2)),
            ("1", Some(1)),
            ("Thu, 01 Jan 1970 00:00:00 GMT", Some(0)),
            ("Thu, 01 Jan 1970 00:01:00 GMT", Some(1)),
            ("Fri, 02 Jan 1970 00:00:00 GMT", Some(2)),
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
