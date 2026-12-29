use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use encoding_rs::Encoding;
use mlua::{
    ChunkMode, Function, HookTriggers, IntoLuaMulti, Lua, LuaOptions, LuaSerdeExt, StdLib, Table,
    Value, VmState,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, Semaphore};
use tokio::task::{JoinError, LocalSet};

use super::http::{HttpOptions, HttpTransport, PluginHttpClient};
use super::manifest::{PluginManifest, PluginSettingType};
#[cfg(test)]
use super::settings::NetworkSettings;
use crate::catalog::GameMetadataFields;

const MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const HOOK_TIMEOUT: Duration = Duration::from_secs(45);
const TIMEOUT_MESSAGE: &str = "plugin hook timed out";
const CACHE_MAX_ENTRIES: usize = 64;
const CACHE_MAX_VALUE_BYTES: usize = 16 * 1024;

type LocalOperation = Box<dyn FnOnce() + Send>;

struct LocalWorker {
    queue: mpsc::Sender<LocalOperation>,
    slots: Semaphore,
}

static LOCAL_WORKERS: LazyLock<[LocalWorker; 2]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        let (queue, mut pending) = mpsc::channel::<LocalOperation>(8);
        std::thread::Builder::new()
            .name(format!("scraper-local-{index}"))
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("create scraper runtime");
                LocalSet::new().block_on(&runtime, async move {
                    while let Some(start) = pending.recv().await {
                        start();
                        tokio::task::yield_now().await;
                    }
                });
            })
            .expect("start scraper thread");
        LocalWorker {
            queue,
            slots: Semaphore::new(8),
        }
    })
});

pub(super) async fn run_local<F, Fut, T>(operation: F) -> Result<T, JoinError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T>,
    T: Send + 'static,
{
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let index = NEXT.fetch_add(1, Ordering::Relaxed) % LOCAL_WORKERS.len();
    let worker = &LOCAL_WORKERS[index];
    let slot = worker.slots.acquire().await.expect("scraper worker open");
    let (send, receive) = oneshot::channel();
    let start: LocalOperation = Box::new(move || {
        let task = tokio::task::spawn_local(async move {
            let _slot = slot;
            operation().await
        });
        let _ = send.send(task);
    });
    worker
        .queue
        .send(start)
        .await
        .expect("scraper runtime open");
    receive
        .await
        .expect("scraper runtime dispatched task")
        .await
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct PluginContext {
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_language: Option<String>,
    pub languages: Vec<String>,
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub external_ids: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<crate::catalog::SourceKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rom_file: Option<RomFileHint>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RomFileHint {
    pub file_name: String,
    pub file_size: u64,
    pub crc32: String,
}

impl PluginContext {
    pub(super) fn with_source(
        mut self,
        platform: Option<String>,
        source_kind: crate::catalog::SourceKind,
    ) -> Self {
        self.platform = platform;
        self.source_kind = Some(source_kind);
        self
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SearchCandidate {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub developers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub publishers: Vec<String>,
    pub subtitle: Option<String>,
    pub thumb_url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub thumb_headers: BTreeMap<String, String>,
    pub year: Option<String>,
    pub confidence: Option<f64>,
}

#[derive(Deserialize, Serialize)]
pub struct FetchRequest {
    pub id: String,
    pub want_artwork: bool,
    pub slots: Vec<String>,
}

impl FetchRequest {
    pub(crate) fn scrape(id: String, want_artwork: bool) -> Self {
        Self {
            id,
            want_artwork,
            slots: crate::catalog::AssetSlot::ALL
                .iter()
                .map(|slot| slot.as_str().into())
                .chain(std::iter::once("screenshots".into()))
                .collect(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ScrapePayload {
    pub external_id: String,
    #[serde(default)]
    pub metadata: ScrapeMetadata,
    #[serde(default)]
    pub assets: BTreeMap<String, AssetUrls>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum AssetUrls {
    Single(AssetSource),
    Multiple(Vec<AssetSource>),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum AssetSource {
    Url(String),
    WithHeaders {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

impl AssetSource {
    pub(super) fn into_request(self) -> (String, BTreeMap<String, String>) {
        match self {
            Self::Url(url) => (url, BTreeMap::new()),
            Self::WithHeaders { url, headers } => (url, headers),
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct ScrapeMetadata {
    pub title: Option<String>,
    pub sort_title: Option<String>,
    pub summary: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub version: Option<String>,
    #[serde(flatten)]
    pub details: GameMetadataFields,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PluginTestResult {
    pub ok: bool,
    pub message: String,
}

pub(super) struct PluginScript {
    source: String,
    bytecode: OnceLock<Vec<u8>>,
    cache: Mutex<VecDeque<CacheEntry>>,
}

struct CacheEntry {
    key: Vec<u8>,
    value: Vec<u8>,
    written_at: Instant,
    ttl: Duration,
}

impl CacheEntry {
    fn is_live(&self, now: Instant) -> bool {
        now - self.written_at < self.ttl
    }
}

fn cache_string(value: Value) -> mlua::Result<mlua::String> {
    match value {
        Value::String(value) => Ok(value),
        _ => Err(mlua::Error::runtime("cache key and value must be strings")),
    }
}

impl PluginScript {
    pub(super) fn new(source: String) -> Self {
        Self {
            source,
            bytecode: OnceLock::new(),
            cache: Mutex::default(),
        }
    }

    fn cache_table(self: &Arc<Self>, lua: &Lua) -> mlua::Result<Table> {
        let table = lua.create_table()?;
        let script = self.clone();
        table.raw_set(
            "get",
            lua.create_function(move |lua, key: Value| {
                let key = cache_string(key)?;
                let mut cache = script.cache.lock().expect("plugin cache poisoned");
                let now = Instant::now();
                cache.retain(|entry| entry.is_live(now));
                cache
                    .iter()
                    .find(|entry| entry.key == key.as_bytes().as_ref())
                    .map(|entry| lua.create_string(&entry.value))
                    .transpose()
            })?,
        )?;
        let script = self.clone();
        table.raw_set(
            "set",
            lua.create_function(move |_, (key, value, ttl): (Value, Value, Value)| {
                let key = cache_string(key)?;
                let value = cache_string(value)?;
                let value = value.as_bytes();
                let Value::Integer(ttl) = ttl else {
                    return Err(mlua::Error::runtime("cache TTL must be a positive integer"));
                };
                if ttl <= 0 {
                    return Err(mlua::Error::runtime("cache TTL must be a positive integer"));
                }
                if value.len() > CACHE_MAX_VALUE_BYTES {
                    return Err(mlua::Error::runtime("cache value exceeds 16 KiB"));
                }
                let mut cache = script.cache.lock().expect("plugin cache poisoned");
                let now = Instant::now();
                let key = key.as_bytes();
                cache.retain(|entry| entry.is_live(now) && entry.key != key.as_ref());
                if cache.len() == CACHE_MAX_ENTRIES {
                    cache.pop_front();
                }
                cache.push_back(CacheEntry {
                    key: key.to_vec(),
                    value: value.to_vec(),
                    written_at: now,
                    ttl: Duration::from_secs(ttl as u64),
                });
                Ok(())
            })?,
        )?;
        let script = self.clone();
        table.raw_set(
            "delete",
            lua.create_function(move |_, key: Value| {
                let key = cache_string(key)?;
                let mut cache = script.cache.lock().expect("plugin cache poisoned");
                cache.retain(|entry| entry.key != key.as_bytes().as_ref());
                Ok(())
            })?,
        )?;
        Ok(table)
    }

    fn load(&self, lua: &Lua) -> mlua::Result<Function> {
        if let Some(bytecode) = self.bytecode.get() {
            // Only chunks compiled by this host are loaded in binary mode.
            return lua
                .load(bytecode)
                .set_name("main.lua")
                .set_mode(ChunkMode::Binary)
                .into_function();
        }
        let function = lua
            .load(&self.source)
            .set_name("main.lua")
            .set_mode(ChunkMode::Text)
            .into_function()?;
        let _ = self.bytecode.set(function.dump(false));
        Ok(function)
    }
}

pub struct PluginRuntime {
    plugin_id: String,
    pub(super) script: Arc<PluginScript>,
    pub(super) http: PluginHttpClient,
    secret_keys: Vec<String>,
    proxy_secret: Option<String>,
    timeout: Duration,
}

impl PluginRuntime {
    #[cfg(test)]
    pub fn new(
        manifest: &PluginManifest,
        script: String,
        network: &NetworkSettings,
    ) -> Result<Self, &'static str> {
        Self::with_script(
            manifest,
            Arc::new(PluginScript::new(script)),
            Arc::new(HttpTransport::new(network.clone())),
        )
    }

    pub(super) fn with_script(
        manifest: &PluginManifest,
        script: Arc<PluginScript>,
        transport: Arc<HttpTransport>,
    ) -> Result<Self, &'static str> {
        let proxy_secret = url::Url::parse(&transport.network().proxy_url)
            .ok()
            .and_then(|url| url.password().map(str::to_owned))
            .filter(|password| !password.is_empty());
        Ok(Self {
            plugin_id: manifest.id.clone(),
            script,
            http: PluginHttpClient::with_transport(
                transport,
                manifest.allowed_hosts.clone(),
                &manifest.id,
            )?,
            secret_keys: manifest
                .settings
                .iter()
                .filter(|setting| setting.kind == PluginSettingType::Secret)
                .map(|setting| setting.key.clone())
                .collect(),
            proxy_secret,
            timeout: HOOK_TIMEOUT,
        })
    }

    pub async fn call_search(
        &self,
        ctx: &PluginContext,
        query: &str,
    ) -> Result<Vec<SearchCandidate>, String> {
        self.call_diagnosed("search", ctx, &query).await
    }

    pub(super) async fn validate_script(&self) -> mlua::Result<()> {
        let deadline = Instant::now() + self.timeout;
        let http = self.http.for_hook("validate", deadline);
        let lua = self.sandbox(Default::default(), &http)?;
        let module: Table = tokio::time::timeout(
            self.timeout,
            run_function(&lua, self.script.load(&lua)?, (), deadline),
        )
        .await
        .map_err(|_| mlua::Error::runtime(TIMEOUT_MESSAGE))??;
        module.raw_get::<Function>("search")?;
        module.raw_get::<Function>("fetch")?;
        module.raw_get::<Option<Function>>("test")?;
        Ok(())
    }

    pub async fn call_fetch(
        &self,
        ctx: &PluginContext,
        request: &FetchRequest,
    ) -> Result<ScrapePayload, String> {
        self.call_diagnosed("fetch", ctx, request).await
    }

    pub(super) async fn call_fetch_batch(
        &self,
        ctx: &PluginContext,
        ids: &[String],
    ) -> Result<Option<BTreeMap<String, serde_json::Value>>, String> {
        self.call_diagnosed("fetch_batch", ctx, &ids).await
    }

    pub(super) async fn call_fetch_with_row(
        &self,
        ctx: &PluginContext,
        request: &FetchRequest,
        row: &serde_json::Value,
    ) -> Result<ScrapePayload, String> {
        #[derive(Serialize)]
        struct Request<'a> {
            #[serde(flatten)]
            fetch: &'a FetchRequest,
            batch_row: &'a serde_json::Value,
        }
        self.call_diagnosed(
            "fetch",
            ctx,
            &Request {
                fetch: request,
                batch_row: row,
            },
        )
        .await
    }

    pub async fn call_test(&self, ctx: &PluginContext) -> mlua::Result<PluginTestResult> {
        let http = self.http.for_hook("test", Instant::now() + self.timeout);
        self.call("test", ctx, None::<&()>, &http).await
    }

    async fn call_diagnosed<A: Serialize, R: DeserializeOwned + Serialize>(
        &self,
        hook: &'static str,
        ctx: &PluginContext,
        arg: &A,
    ) -> Result<R, String> {
        let start = Instant::now();
        let http = self.http.for_hook(hook, start + self.timeout);
        let result = self.call(hook, ctx, Some(arg), &http).await;
        let status = http.error_status();
        result.map_err(|error| {
            let mut error = error.to_string();
            if let Some(password) = &self.proxy_secret {
                error = error.replace(password, "[redacted]");
            }
            let reason = redact_urls(error.lines().next().unwrap_or_default());
            let category = if error.contains("timed out") {
                "timeout".to_owned()
            } else if let Some(status) = status {
                format!("HTTP {status}")
            } else if reason.contains("plugin HTTP connection failed") {
                "network".to_owned()
            } else if reason.contains("plugin HTTP request failed")
                || reason.contains("cannot read HTTP response body")
            {
                "HTTP transport".to_owned()
            } else {
                "Lua error".to_owned()
            };
            format!(
                "{} {hook} {category} ({} ms): {reason}",
                self.plugin_id,
                start.elapsed().as_millis(),
                reason = reason.chars().take(240).collect::<String>(),
            )
        })
    }

    async fn call<A: Serialize, R: DeserializeOwned + Serialize>(
        &self,
        hook: &'static str,
        ctx: &PluginContext,
        arg: Option<&A>,
        http: &PluginHttpClient,
    ) -> mlua::Result<R> {
        let started = Instant::now();
        let deadline = http.hook_deadline();
        let mut secrets: Vec<_> = self
            .secret_keys
            .iter()
            .filter_map(|key| ctx.settings.get(key)?.as_str())
            .filter(|secret| !secret.is_empty())
            .map(str::to_owned)
            .collect();
        secrets.sort_unstable_by_key(|secret| std::cmp::Reverse(secret.len()));
        let secrets = std::rc::Rc::new(secrets);
        let result = tokio::time::timeout_at(deadline.into(), async {
            let lua = self.sandbox(secrets.clone(), http)?;
            let script = self.script.load(&lua)?;
            tracing::debug!(source = %self.plugin_id, phase = hook,
                lua_setup_ms = started.elapsed().as_millis(), "plugin Lua setup");
            let module: Table = run_function(&lua, script, (), deadline).await?;
            let Some(function) = module.raw_get::<Option<Function>>(hook)? else {
                if hook == "fetch_batch" {
                    return lua.from_value(Value::Nil);
                }
                return Err(mlua::Error::runtime(format!(
                    "plugin does not implement {hook}"
                )));
            };
            let context = lua.to_value(ctx)?;
            let result: Value = if let Some(arg) = arg {
                run_function(&lua, function, (context, lua.to_value(arg)?), deadline).await?
            } else {
                run_function(&lua, function, context, deadline).await?
            };
            lua.from_value(result)
        })
        .await;
        tracing::debug!(source = %self.plugin_id, phase = hook,
            elapsed_ms = started.elapsed().as_millis(), "plugin hook summary");
        if Instant::now() >= deadline {
            return Err(mlua::Error::runtime(TIMEOUT_MESSAGE));
        }
        match result {
            Ok(Err(error)) if !secrets.is_empty() => {
                Err(mlua::Error::runtime(redact(&error.to_string(), &secrets)))
            }
            Ok(Ok(value)) if !secrets.is_empty() => {
                let mut value = serde_json::to_value(value).map_err(mlua::Error::external)?;
                redact_value(&mut value, &secrets);
                serde_json::from_value(value).map_err(mlua::Error::external)
            }
            Ok(result) => result,
            Err(_) => Err(mlua::Error::runtime(TIMEOUT_MESSAGE)),
        }
    }

    fn sandbox(
        &self,
        secrets: std::rc::Rc<Vec<String>>,
        client: &PluginHttpClient,
    ) -> mlua::Result<Lua> {
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE,
            LuaOptions::default(),
        )?;
        lua.set_memory_limit(MEMORY_LIMIT)?;
        let globals = lua.globals();
        // Block bytecode loading, protected calls, and finalizers that run without hooks.
        for name in [
            "io",
            "os",
            "package",
            "debug",
            "loadfile",
            "dofile",
            "load",
            "require",
            "pcall",
            "xpcall",
            "print",
            "warn",
            "setmetatable",
        ] {
            globals.raw_set(name, Value::Nil)?;
        }
        // Only the host may create threads with instruction hooks.
        let coroutine: Table = globals.raw_get("coroutine")?;
        coroutine.raw_set("create", Value::Nil)?;
        coroutine.raw_set("wrap", Value::Nil)?;

        let arcadock = lua.create_table()?;
        let http = lua.create_table()?;
        for (name, method) in [("get", "GET"), ("post", "POST")] {
            let client = client.clone();
            http.raw_set(
                name,
                lua.create_async_function(move |lua, (url, opts): (String, Option<Table>)| {
                    let client = client.clone();
                    async move {
                        let options = opts
                            .map(|opts| lua.from_value(Value::Table(opts)))
                            .transpose()?
                            .unwrap_or_default();
                        lua_request(&lua, &client, method, &url, options).await
                    }
                })?,
            )?;
        }
        let client = client.clone();
        http.raw_set(
            "request",
            lua.create_async_function(move |lua, request: Table| {
                let client = client.clone();
                async move {
                    let request: LuaHttpRequest = lua.from_value(Value::Table(request))?;
                    lua_request(
                        &lua,
                        &client,
                        &request.method,
                        &request.url,
                        request.options,
                    )
                    .await
                }
            })?,
        )?;
        arcadock.raw_set("http", http)?;
        arcadock.raw_set("cache", self.script.cache_table(&lua)?)?;

        let encoding = lua.create_table()?;
        encoding.raw_set(
            "decode",
            lua.create_function(|lua, (bytes, label): (mlua::String, mlua::String)| {
                let bytes = bytes.as_bytes();
                let (text, _, _) = encoding_for_label(&label)?.decode(&bytes);
                lua.create_string(text.as_bytes())
            })?,
        )?;
        encoding.raw_set(
            "encode",
            lua.create_function(|lua, (text, label): (mlua::String, mlua::String)| {
                let text = text.to_str()?;
                let (bytes, _, _) = encoding_for_label(&label)?.encode(&text);
                lua.create_string(bytes.as_ref())
            })?,
        )?;
        encoding.raw_set(
            "percent_encode",
            lua.create_function(|_, bytes: mlua::String| Ok(percent_encode(&bytes.as_bytes())))?,
        )?;
        arcadock.raw_set("encoding", encoding)?;

        let json = lua.create_table()?;
        json.raw_set(
            "decode",
            lua.create_function(|lua, (input, allow_error): (mlua::String, Option<bool>)| {
                match serde_json::from_slice::<serde_json::Value>(&input.as_bytes()) {
                    Ok(value) => lua.to_value(&value),
                    Err(_) if allow_error == Some(true) => Ok(Value::Nil),
                    Err(error) => Err(mlua::Error::external(error)),
                }
            })?,
        )?;
        json.raw_set(
            "encode",
            lua.create_function(|lua, input: Value| {
                let value: serde_json::Value = lua.from_value(input)?;
                serde_json::to_string(&value).map_err(mlua::Error::external)
            })?,
        )?;
        arcadock.raw_set("json", json)?;

        let html = lua.create_table()?;
        html.raw_set(
            "strip_tags",
            lua.create_function(|_, input: String| Ok(strip_tags(&input)))?,
        )?;
        arcadock.raw_set("html", html)?;

        let log = lua.create_table()?;
        for (name, level) in [
            ("info", tracing::Level::INFO),
            ("warn", tracing::Level::WARN),
            ("debug", tracing::Level::DEBUG),
        ] {
            let plugin_id = self.plugin_id.clone();
            let secrets = secrets.clone();
            log.raw_set(
                name,
                lua.create_function(move |_, message: String| {
                    let message = redact(&message, &secrets);
                    match level {
                        tracing::Level::INFO => tracing::info!(%plugin_id, "{message}"),
                        tracing::Level::WARN => tracing::warn!(%plugin_id, "{message}"),
                        _ => tracing::debug!(%plugin_id, "{message}"),
                    }
                    Ok(())
                })?,
            )?;
        }
        arcadock.raw_set("log", log)?;
        globals.raw_set("arcadock", arcadock)?;
        Ok(lua)
    }
}

fn encoding_for_label(label: &mlua::String) -> mlua::Result<&'static Encoding> {
    Encoding::for_label(&label.as_bytes())
        .ok_or_else(|| mlua::Error::runtime("unknown or invalid encoding label"))
}

pub(super) fn percent_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    encoded
}

fn redact_urls(message: &str) -> String {
    message
        .split_whitespace()
        .map(|word| {
            if word.contains("://") || word.contains('?') && word.contains('=') {
                "[redacted URL]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn run_function<R: mlua::FromLuaMulti>(
    lua: &Lua,
    function: Function,
    args: impl IntoLuaMulti,
    deadline: Instant,
) -> mlua::Result<R> {
    let thread = lua.create_thread(function)?;
    thread.set_hook(
        HookTriggers::new().every_nth_instruction(10_000),
        move |_, _| {
            if Instant::now() >= deadline {
                return Err(mlua::Error::runtime(TIMEOUT_MESSAGE));
            }
            Ok(VmState::Continue)
        },
    );
    thread.into_async::<R>(args).await
}

#[derive(Deserialize)]
struct LuaHttpRequest {
    method: String,
    url: String,
    #[serde(flatten)]
    options: LuaHttpOptions,
}

#[derive(Default, Deserialize)]
struct LuaHttpOptions {
    #[serde(default)]
    allow_error: bool,
    #[serde(flatten)]
    options: HttpOptions,
}

async fn lua_request(
    lua: &Lua,
    client: &PluginHttpClient,
    method: &str,
    url: &str,
    opts: LuaHttpOptions,
) -> mlua::Result<Table> {
    let budget = opts.options.timeout_secs.filter(|_| opts.allow_error);
    let result = if let Some(seconds) = budget {
        client
            .send_request_bounded(
                method,
                url,
                opts.options,
                Some(Duration::from_secs(seconds)),
            )
            .await
    } else {
        client.send_request(method, url, opts.options).await
    };
    let response = match result {
        Ok(response) => response,
        Err(reason) if opts.allow_error => {
            let table = lua.create_table()?;
            table.raw_set("status", 0)?;
            table.raw_set("headers", lua.create_table()?)?;
            table.raw_set("body", "")?;
            table.raw_set("error", reason)?;
            return Ok(table);
        }
        Err(reason) => return Err(mlua::Error::runtime(reason)),
    };
    let headers = lua.create_table()?;
    for (name, value) in &response.headers {
        headers.raw_set(name.as_str(), lua.create_string(value.as_bytes())?)?;
    }
    let table = lua.create_table()?;
    table.raw_set("status", response.status)?;
    table.raw_set("headers", headers)?;
    table.raw_set("body", lua.create_string(&response.body)?)?;
    Ok(table)
}

fn redact_value(value: &mut serde_json::Value, secrets: &[String]) {
    use serde_json::Value;
    match value {
        Value::String(text) => *text = redact(text, secrets),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|value| redact_value(value, secrets)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|value| redact_value(value, secrets)),
        _ => {}
    }
}

fn redact(message: &str, secrets: &[String]) -> String {
    let mut message = message.to_owned();
    for secret in secrets {
        message = message.replace(secret, "[redacted]");
    }
    message
}

fn strip_tags(input: &str) -> String {
    let mut output = String::new();
    let mut rest = input;
    let mut hidden = None;
    while let Some(offset) = rest.find('<') {
        if hidden.is_none() {
            output.push_str(&rest[..offset]);
        }
        rest = &rest[offset + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            let Some((_, tail)) = comment.split_once("-->") else {
                return decode_entities(&output);
            };
            rest = tail;
            continue;
        }
        let name_input = rest.strip_prefix('/').unwrap_or(rest);
        if !name_input
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && !rest.starts_with('!')
        {
            if hidden.is_none() {
                output.push('<');
            }
            continue;
        }
        let name_end = name_input
            .find(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>'))
            .unwrap_or(name_input.len());
        let name = &name_input[..name_end];
        let closing = rest.starts_with('/');
        if let Some(tag) = hidden {
            if !closing || !name.eq_ignore_ascii_case(tag) {
                continue;
            }
        }

        let mut quote = None;
        let end = rest.char_indices().find_map(|(index, ch)| {
            match quote {
                Some(delimiter) if delimiter == ch => quote = None,
                None if matches!(ch, '\'' | '"') => quote = Some(ch),
                None if ch == '>' => return Some(index),
                _ => {}
            }
            None
        });
        let Some(end) = end else {
            if hidden.is_none() {
                output.push('<');
                output.push_str(rest);
            }
            return decode_entities(&output);
        };
        rest = &rest[end + 1..];
        if hidden.is_some() {
            hidden = None;
        } else if !closing && name.eq_ignore_ascii_case("script") {
            hidden = Some("script");
        } else if !closing && name.eq_ignore_ascii_case("style") {
            hidden = Some("style");
        } else if name.eq_ignore_ascii_case("br")
            || (closing
                && ["p", "div", "li"]
                    .iter()
                    .any(|tag| name.eq_ignore_ascii_case(tag)))
        {
            output.push('\n');
        }
    }
    if hidden.is_none() {
        output.push_str(rest);
    }
    decode_entities(&output)
}

fn decode_entities(mut input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    while let Some((prefix, rest)) = input.split_once('&') {
        output.push_str(prefix);
        let semicolon = rest
            .as_bytes()
            .iter()
            .take(12)
            .position(|byte| *byte == b';');
        if let Some(end) = semicolon {
            let entity = &rest[..end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity.strip_prefix('#').and_then(|number| {
                    let (digits, radix) = number
                        .strip_prefix(['x', 'X'])
                        .map_or((number, 10), |hex| (hex, 16));
                    u32::from_str_radix(digits, radix)
                        .ok()
                        .and_then(char::from_u32)
                }),
            };
            if let Some(ch) = decoded {
                output.push(ch);
                input = &rest[end + 1..];
                continue;
            }
        }
        output.push('&');
        input = rest;
    }
    output.push_str(input);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hook_errors_retain_provider_stage_and_status_without_credentials() {
        let manifest =
            PluginManifest::parse(include_str!("../../../plugins/steam/plugin.toml"), None)
                .unwrap();
        let mut runtime = PluginRuntime::new(
            &manifest,
            r#"return { search = function(ctx)
                arcadock.http.get("https://store.steampowered.com/search")
                error(ctx.settings.steamgriddb_api_key .. " proxy-secret https://example.com/?token=query-secret")
            end }"#.into(),
            &NetworkSettings { proxy_url: "http://user:proxy-secret@example.com".into(), ..Default::default() },
        ).unwrap();
        runtime.http.mock = Some(|_, _, _| {
            Ok(super::super::http::HttpResponse {
                status: 401,
                headers: Default::default(),
                body: Vec::new(),
            })
        });
        let ctx = PluginContext {
            settings: BTreeMap::from([("steamgriddb_api_key".into(), "api-secret".into())]),
            ..PluginContext::default()
        };
        let error = runtime.call_search(&ctx, "Example").await.unwrap_err();
        assert!(error.contains("steam search HTTP 401 ("));
        assert!(error.contains(" ms)"));
        assert!(error.contains("[redacted]"));
        assert!(!error.contains("secret"));
    }

    fn runtime(script: &str) -> PluginRuntime {
        let manifest =
            PluginManifest::parse(super::super::manifest::tests::MANIFEST, None).unwrap();
        PluginRuntime::new(&manifest, script.into(), &NetworkSettings::default()).unwrap()
    }

    #[test]
    fn cache_is_shared_across_sandboxes_and_isolated_by_plugin() {
        let runtime = runtime("");
        let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
        lua.load(r#"arcadock.cache.set("token", "value", 60)"#)
            .exec()
            .unwrap();
        let next = runtime.sandbox(Default::default(), &runtime.http).unwrap();
        let manifest = PluginManifest::parse(
            &super::super::manifest::tests::MANIFEST.replace("steam", "vndb"),
            None,
        )
        .unwrap();
        let other =
            PluginRuntime::new(&manifest, String::new(), &NetworkSettings::default()).unwrap();
        let isolated = other.sandbox(Default::default(), &other.http).unwrap();
        let get = r#"return arcadock.cache.get("token")"#;
        assert_eq!(next.load(get).eval::<String>().unwrap(), "value");
        assert!(isolated.load(get).eval::<Value>().unwrap().is_nil());

        next.load(r#"arcadock.cache.delete("token")"#)
            .exec()
            .unwrap();
        assert!(lua.load(get).eval::<Value>().unwrap().is_nil());

        lua.load(r#"arcadock.cache.set("token", "value", 1)"#)
            .exec()
            .unwrap();
        runtime.script.cache.lock().unwrap()[0].written_at -= Duration::from_secs(1);
        assert!(next.load(get).eval::<Value>().unwrap().is_nil());
        assert!(runtime.script.cache.lock().unwrap().is_empty());
    }

    #[test]
    fn cache_enforces_lua_types_and_size_limits() {
        let runtime = runtime("");
        let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
        for args in [
            r#"1, "value", 1"#,
            r#""key", 1, 1"#,
            r#""key", "value", "1""#,
            r#""key", "value", 0"#,
            r#""key", "value", -1"#,
            r#""key", "value", 1.5"#,
            r#""key", string.rep("a", 16385), 1"#,
        ] {
            assert!(
                lua.load(format!("arcadock.cache.set({args})"))
                    .exec()
                    .is_err(),
                "{args}"
            );
        }
        lua.load(
            r#"
            local cache = arcadock.cache
            for i = 1, 65 do cache.set(tostring(i), string.rep("a", 16384), 60) end
            assert(cache.get("1") == nil)
            assert(#cache.get("2") == 16384)
            assert(#cache.get("65") == 16384)
        "#,
        )
        .exec()
        .unwrap();
        assert_eq!(runtime.script.cache.lock().unwrap().len(), 64);
    }

    #[test]
    fn sandbox_encoding_handles_euc_jp_and_raw_bytes() {
        let runtime = runtime("return {}");
        let lua = runtime.sandbox(Default::default(), &runtime.http).unwrap();
        lua.load(
            r#"
local encoding = arcadock.encoding
local bytes = string.char(0xC0, 0xE9, 0xCE, 0xF8)
assert(encoding.encode("千恋", " EUC-JP ") == bytes)
assert(encoding.decode(bytes, "euc-jp") == "千恋")
assert(encoding.percent_encode(bytes) == "%C0%E9%CE%F8")
assert(encoding.percent_encode("Az09-._~ /+%*" .. string.char(0, 255)) == "Az09-._~%20%2F%2B%25%2A%00%FF")
"#,
        )
        .exec()
        .unwrap();
        for operation in ["decode", "encode"] {
            for label in [r#""unknown-encoding""#, "string.char(255)"] {
                let error = lua
                    .load(format!(r#"arcadock.encoding.{operation}("test", {label})"#))
                    .exec()
                    .unwrap_err();
                assert!(error
                    .to_string()
                    .contains("unknown or invalid encoding label"));
            }
        }
    }

    #[tokio::test]
    async fn fetch_accepts_plain_urls_and_asset_objects() {
        let runtime = runtime(
            r#"
return { fetch = function()
    return {
        external_id = "42",
        assets = {
            cover_p = "https://example.com/cover",
            hero = {"https://example.com/hero", {url = "https://example.com/fallback"}},
            icon = {url = "https://example.com/icon", headers = {Referer = "https://example.com/"}},
        },
    }
end }
"#,
        );
        let payload = runtime
            .call_fetch(
                &PluginContext::default(),
                &FetchRequest {
                    id: "42".into(),
                    want_artwork: true,
                    slots: Vec::new(),
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            &payload.assets["cover_p"],
            AssetUrls::Single(AssetSource::Url(url)) if url == "https://example.com/cover"
        ));
        assert!(matches!(
            &payload.assets["hero"],
            AssetUrls::Multiple(sources) if matches!(
                sources.as_slice(),
                [AssetSource::Url(url), AssetSource::WithHeaders { url: fallback, headers }]
                    if url == "https://example.com/hero"
                        && fallback == "https://example.com/fallback" && headers.is_empty()
            )
        ));
        assert!(matches!(
            &payload.assets["icon"],
            AssetUrls::Single(AssetSource::WithHeaders { url, headers })
                if url == "https://example.com/icon" && headers["Referer"] == "https://example.com/"
        ));
    }

    #[tokio::test]
    async fn reuses_bytecode_across_runtimes_with_fresh_module_state() {
        let mut first = runtime(
            r#"
local calls = 0
return {
    search = function(_, query)
        calls = calls + 1
        return {{id = query, title = tostring(calls)}}
    end,
    fetch = function(_, req)
        calls = calls + 1
        return {external_id = req.id, metadata = {title = tostring(calls)}}
    end,
}
"#,
        );
        let ctx = PluginContext::default();
        let before = first.call_search(&ctx, "game").await.unwrap();
        assert_eq!((&before[0].id[..], &before[0].title[..]), ("game", "1"));
        let script = Arc::get_mut(&mut first.script).unwrap();
        assert!(script.bytecode.get().is_some());
        // An attempted text compilation on a cache hit would now fail.
        script.source = "invalid Lua @".into();
        let manifest =
            PluginManifest::parse(super::super::manifest::tests::MANIFEST, None).unwrap();
        let second = PluginRuntime::with_script(
            &manifest,
            first.script.clone(),
            Arc::new(HttpTransport::new(NetworkSettings::default())),
        )
        .unwrap();

        let after = second.call_search(&ctx, "game").await.unwrap();
        assert_eq!((&after[0].id[..], &after[0].title[..]), ("game", "1"));
        let payload = second
            .call_fetch(
                &ctx,
                &FetchRequest {
                    id: "game".into(),
                    want_artwork: false,
                    slots: vec![],
                },
            )
            .await
            .unwrap();
        assert_eq!(payload.external_id, "game");
        assert_eq!(payload.metadata.title.as_deref(), Some("1"));
    }

    #[tokio::test]
    async fn sandbox_removes_forbidden_globals_and_limits_memory() {
        let ctx = PluginContext::default();
        let script = r#"
assert(io == nil and os == nil and package == nil and debug == nil)
assert(loadfile == nil and dofile == nil)
assert(load == nil and require == nil and pcall == nil and xpcall == nil)
assert(coroutine.create == nil and coroutine.wrap == nil and setmetatable == nil)
return { test = function() return { ok = true, message = "sandbox" } end }
"#;
        assert!(runtime(script).call_test(&ctx).await.unwrap().ok);
        let script = r#"return { test = function() return string.rep("x", 33 * 1024 * 1024) end }"#;
        assert!(matches!(
            runtime(script).call_test(&ctx).await,
            Err(mlua::Error::MemoryError(_))
        ));
    }

    #[tokio::test]
    async fn parses_hooks_and_supports_json_and_html() {
        let runtime = runtime(
            r#"
return {
    search = function(ctx, query)
        local obj = arcadock.json.decode(arcadock.json.encode({ id = query }))
        assert(ctx.language == "zh-Hans" and ctx.fallback_language == "en")
        assert(#ctx.languages == 2 and ctx.languages[1] == "zh-Hans" and ctx.languages[2] == "en")
        return {{ id = obj.id, title = "Game", confidence = 0.9 }}
    end,
    fetch = function(_, req)
        assert(req.want_artwork and req.slots[1] == "cover_p")
        return {
            external_id = req.id,
            metadata = { summary = arcadock.html.strip_tags(
                '<p>A &amp; B<br>Line &#x32;</p><SCRIPT>if (a < b) f()</SCRIPT><style>ignore</style>last\nline') },
            assets = { cover_p = "https://example.com/image", hero = {"https://example.com/hero"} },
        }
    end,
}
"#,
        );
        let ctx = PluginContext {
            language: "zh-Hans".into(),
            fallback_language: Some("en".into()),
            languages: vec!["zh-Hans".into(), "en".into()],
            ..PluginContext::default()
        };
        let candidates = runtime.call_search(&ctx, "42").await.unwrap();
        assert_eq!(candidates[0].id, "42");
        assert_eq!(candidates[0].confidence, Some(0.9));
        let req = FetchRequest {
            id: "42".into(),
            want_artwork: true,
            slots: vec!["cover_p".into()],
        };
        let payload = runtime.call_fetch(&ctx, &req).await.unwrap();
        assert_eq!(payload.external_id, "42");
        assert_eq!(
            payload.metadata.summary.as_deref(),
            Some("A & B\nLine 2\nlast\nline")
        );
        assert!(matches!(&payload.assets["cover_p"], AssetUrls::Single(_)));
        assert!(matches!(&payload.assets["hero"], AssetUrls::Multiple(_)));
        assert!(runtime
            .call_test(&ctx)
            .await
            .unwrap_err()
            .to_string()
            .contains("does not implement test"));
    }

    #[tokio::test]
    async fn interrupts_cpu_bound_hooks_and_module_initialization() {
        for script in [
            "while true do end",
            "return { test = function() while true do end end }",
        ] {
            let mut runtime = runtime(script);
            runtime.timeout = Duration::from_millis(30);
            let error = runtime
                .call_test(&PluginContext::default())
                .await
                .unwrap_err();
            assert!(error.to_string().contains(TIMEOUT_MESSAGE));
        }
    }
}
