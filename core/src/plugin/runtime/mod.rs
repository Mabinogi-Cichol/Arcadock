use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mlua::{Function, LuaSerdeExt, Table, Value};
use serde::{de::DeserializeOwned, Serialize};

use super::http::{HttpTransport, PluginHttpClient};
use super::manifest::{PluginManifest, PluginSettingType};
#[cfg(test)]
use super::settings::NetworkSettings;

mod html;
mod models;
mod sandbox;
mod worker;

use html::{redact, redact_urls, redact_value};
use sandbox::run_function;

pub(super) use html::percent_encode;
pub use models::{
    AssetSource, AssetUrls, FetchRequest, PluginContext, PluginTestResult, RomFileHint,
    ScrapeMetadata, ScrapePayload, SearchCandidate,
};
pub(super) use sandbox::PluginScript;
pub(super) use worker::run_local;

const HOOK_TIMEOUT: Duration = Duration::from_secs(45);
const TIMEOUT_MESSAGE: &str = "plugin hook timed out";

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
}

#[cfg(test)]
mod tests;
