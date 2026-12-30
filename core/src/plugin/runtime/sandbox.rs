use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use encoding_rs::Encoding;
use mlua::{
    ChunkMode, Function, HookTriggers, IntoLuaMulti, Lua, LuaOptions, LuaSerdeExt, StdLib, Table,
    Value, VmState,
};
use serde::Deserialize;

use super::html::{percent_encode, redact, strip_tags};
use super::{PluginRuntime, TIMEOUT_MESSAGE};
use crate::plugin::http::{HttpOptions, PluginHttpClient};

const MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const CACHE_MAX_ENTRIES: usize = 64;
const CACHE_MAX_VALUE_BYTES: usize = 2 * 1024 * 1024;
const CACHE_MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;

pub(in crate::plugin) struct PluginScript {
    pub(super) source: String,
    pub(super) bytecode: OnceLock<Vec<u8>>,
    pub(super) cache: Mutex<VecDeque<CacheEntry>>,
}

pub(super) struct CacheEntry {
    key: Vec<u8>,
    value: Vec<u8>,
    pub(super) written_at: Instant,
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
    pub(in crate::plugin) fn new(source: String) -> Self {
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
                    return Err(mlua::Error::runtime("cache value exceeds 2 MiB"));
                }
                let mut cache = script.cache.lock().expect("plugin cache poisoned");
                let now = Instant::now();
                let key = key.as_bytes();
                if key.len() > CACHE_MAX_TOTAL_BYTES - value.len() {
                    return Err(mlua::Error::runtime("cache entry exceeds 4 MiB"));
                }
                cache.retain(|entry| entry.is_live(now) && entry.key != key.as_ref());
                let mut total_bytes = key.len()
                    + value.len()
                    + cache
                        .iter()
                        .map(|entry| entry.key.len() + entry.value.len())
                        .sum::<usize>();
                while cache.len() == CACHE_MAX_ENTRIES || total_bytes > CACHE_MAX_TOTAL_BYTES {
                    let oldest = cache.pop_front().unwrap();
                    total_bytes -= oldest.key.len() + oldest.value.len();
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

    pub(super) fn load(&self, lua: &Lua) -> mlua::Result<Function> {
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

impl PluginRuntime {
    pub(super) fn sandbox(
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

pub(super) async fn run_function<R: mlua::FromLuaMulti>(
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
    let started = Instant::now();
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
            tracing::debug!(
                source = %client.source(),
                url,
                %reason,
                elapsed_ms = started.elapsed().as_millis(),
                "plugin HTTP request failed with allow_error"
            );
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
