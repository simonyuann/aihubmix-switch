use super::{identity::PlatformId, origin::ORIGIN, store::Store, types::*};
use crate::proxy::http_client::{self, OutboundRoute};
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};
const PLATFORM_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSIENT_SERVER: &str = "服务暂时不可用，请稍后重试";
fn transient_session_error(error: &str) -> bool {
    matches!(
        error,
        "域名解析失败"
            | "TLS 安全连接失败"
            | "无法建立连接（网络或代理）"
            | "连接平台超时"
            | "等待平台响应超时"
            | "读取平台响应失败"
            | "服务返回的数据格式异常，请检查网络后重试"
            | TRANSIENT_SERVER
    )
}
#[derive(serde::Serialize, serde::Deserialize)]
struct RememberedLogin {
    origin: String,
    email: String,
    password: String,
}

pub struct Backend {
    pub store: Store,
    pub(super) login_generation: u64,
    client: Client,
    route: OutboundRoute,
    ephemeral_keys: BTreeMap<i64, String>,
    pub(super) codex_bindings: super::tools::CodexBindingChecks,
}

fn needs_client_refresh(
    cached: &OutboundRoute,
    next: &OutboundRoute,
    refresh_system: bool,
) -> bool {
    cached != next || (refresh_system && matches!(next, OutboundRoute::System(_)))
}

/// JWT middleware uses a string code; the refresh endpoint uses an HTTP code and reason.
pub(super) fn confirmed_auth_rejection(status: u16, value: &Value) -> bool {
    let reason = value["reason"].as_str().or_else(|| value["code"].as_str());
    match status {
        401 => matches!(
            reason,
            Some(
                "TOKEN_EXPIRED"
                    | "ACCESS_TOKEN_EXPIRED"
                    | "INVALID_TOKEN"
                    | "TOKEN_REVOKED"
                    | "REFRESH_TOKEN_INVALID"
                    | "REFRESH_TOKEN_EXPIRED"
                    | "REFRESH_TOKEN_REUSED"
                    | "USER_NOT_FOUND"
                    | "USER_INACTIVE"
            )
        ),
        403 => matches!(
            reason,
            Some(
                "USER_NOT_ACTIVE"
                    | "ACCOUNT_DISABLED"
                    | "USER_DISABLED"
                    | "ACCOUNT_BANNED"
                    | "USER_BANNED"
            )
        ),
        _ => false,
    }
}
pub fn unwrap_response(status: u16, value: Value) -> Result<Value> {
    if !(200..300).contains(&status) || value.get("code").is_some_and(|v| v.as_i64() != Some(0)) {
        return Err(match (status, value["reason"].as_str()) {
            (400, Some("INVALID_VERIFY_CODE")) => {
                "邮箱验证码错误或已过期，请核对或重新获取验证码。"
            }
            (400, Some("EMAIL_VERIFY_REQUIRED")) => "请输入邮箱验证码。",
            (429, Some("VERIFY_CODE_MAX_ATTEMPTS")) => "验证码错误次数过多，请重新获取验证码。",
            (429, Some("VERIFY_CODE_TOO_FREQUENT")) => "验证码请求过于频繁，请稍后再获取。",
            (401, _) => "所选 API 凭据无效，请检查或重新选择 API Key",
            (403, _)
                if value.get("code").and_then(Value::as_str) == Some("INSUFFICIENT_BALANCE") =>
            {
                "账户余额不足，请先充值后再试"
            }
            (403, _) => "当前账号没有权限",
            (429, _) => "请求过于频繁，请稍后重试",
            _ => "服务请求失败，请检查输入或稍后重试",
        }
        .into());
    }
    Ok(if value.get("code").is_some() {
        value["data"].clone()
    } else {
        value
    })
}
fn public_contact(value: &Value) -> Value {
    let contact: String = value["contact_info"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(512)
        .collect();
    json!({"contactInfo":contact})
}
pub fn parse_models(value: &Value) -> Vec<Model> {
    let list = value["data"]
        .as_array()
        .or_else(|| value["models"].as_array())
        .or_else(|| value.as_array());
    let mut models = BTreeMap::new();
    for item in list.into_iter().flatten() {
        let id = item.as_str().map(str::to_string).unwrap_or_else(|| {
            let id = string(item, "id");
            if id.is_empty() {
                string(item, "slug")
            } else {
                id
            }
        });
        if id.is_empty() {
            continue;
        }
        let name = ["display_name", "displayName", "name"]
            .iter()
            .map(|field| string(item, field))
            .find(|v| !v.is_empty())
            .unwrap_or_else(|| id.clone());
        let context = item["context_window"].as_u64().filter(|n| *n > 0);
        let levels = item["supported_reasoning_levels"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| v["effort"].as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let input = item["input_modalities"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let reasoning = if !levels.is_empty() {
            Some(levels.iter().any(|v| v != "none"))
        } else {
            item["reasoning"].as_bool()
        };
        models.entry(id.clone()).or_insert(Model {
            id,
            name,
            context_window: context,
            max_tokens: context.map(|v| 128000.min(v / 2)),
            reasoning_levels: levels,
            reasoning,
            input,
            default_reasoning_level: item["default_reasoning_level"].as_str().map(str::to_string),
        });
    }
    models.into_values().collect()
}

// Keep the group model list authoritative for IDs, including image models.
// The Codex manifest supplies the window for this key's mapped upstream.
pub(super) const AIHUB_MODELS_PATH: &str = "/v1/models?aihub_display=1";
pub(super) const CODEX_MODELS_PATH: &str = "/v1/models?client_version=0.147.0";

// Keep discovery separate from explicit overrides, which clamp the maximum too.
pub(super) fn attach_group_windows(
    catalog: &mut Value,
    manifest: &Value,
    previous: Option<&Value>,
) {
    let mut windows = BTreeMap::new();
    for model in manifest["models"].as_array().into_iter().flatten() {
        if let (Some(id), Some(default)) = (
            model["slug"].as_str(),
            model["context_window"].as_u64().filter(|n| *n > 0),
        ) {
            let max = model["max_context_window"]
                .as_u64()
                .unwrap_or(default)
                .max(default);
            windows.insert(id, json!([default, max]));
        }
    }
    if let Some(previous) = previous {
        for row in previous["models"].as_array().into_iter().flatten() {
            if let (Some(id), Some(pair)) = (row["model"].as_str(), row.get("groupWindow")) {
                windows.entry(id).or_insert_with(|| pair.clone());
            }
        }
    }
    for row in catalog["models"].as_array_mut().into_iter().flatten() {
        if let Some(pair) = row["model"].as_str().and_then(|id| windows.get(id)) {
            row["groupWindow"] = pair.clone();
        }
    }
}

pub(super) fn fill_group_windows(models: &mut [Model], manifest: &Value) {
    let windows: BTreeMap<_, _> = manifest["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some((
                row["slug"].as_str()?,
                row["context_window"].as_u64().filter(|n| *n > 0)?,
            ))
        })
        .collect();
    for model in models {
        if model.context_window.is_none() {
            model.context_window = windows.get(model.id.as_str()).copied();
        }
    }
}

fn key_info(value: &Value) -> KeyInfo {
    KeyInfo {
        id: value["id"].as_i64().unwrap_or_default(),
        name: {
            let name = string(value, "name");
            if name.is_empty() {
                "未命名 API Key".into()
            } else {
                name
            }
        },
        key_masked: mask(&string(value, "key")),
        group_id: value["group_id"].as_i64(),
        group_name: string(&value["group"], "name"),
        status: {
            let status = string(value, "status");
            if status.is_empty() {
                "active".into()
            } else {
                status
            }
        },
        expires_at: value["expires_at"].as_str().map(str::to_owned),
        quota_used: value["quota_used"].as_f64(),
        quota: value["quota"].as_f64(),
        created_at: string(value, "created_at"),
        local: false,
    }
}
pub(super) fn parse_groups(value: &Value) -> Result<Value> {
    let groups:Vec<Value> = value.as_array().ok_or("分组列表格式异常")?.iter().map(|v| json!({"id":v["id"],"name":v["name"],"description":v["description"].as_str().unwrap_or_default(),"platform":v["platform"],"rateMultiplier":v["rate_multiplier"],"allowMessagesDispatch":v["allow_messages_dispatch"].as_bool().unwrap_or(false),"subscriptionType":v["subscription_type"]})).collect();
    Ok(json!(groups))
}
pub(super) fn key_page_path(page: u64) -> String {
    format!("/api/v1/keys?page={page}&page_size=100")
}

/// Returns whether another page is required. Both catalog paths must signal
/// truncation because an incomplete list cannot verify group bindings.
pub(super) fn append_key_page(keys: &mut Vec<KeyInfo>, page: u64, value: &Value) -> Result<bool> {
    let list = value
        .as_array()
        .or(value["items"].as_array())
        .or(value["data"].as_array())
        .ok_or("API 列表格式异常")?;
    let count = list.len();
    keys.extend(list.iter().map(key_info));
    let more = count >= 100 && page * 100 < value["total"].as_u64().unwrap_or(u64::MAX);
    if more && page >= 100 {
        return Err("账号的 API 列表过长，无法确认全部分组绑定".into());
    }
    Ok(more)
}
const SETTINGS_PATH: &str = "/api/v1/settings/public";
fn network_stage(error: &reqwest::Error) -> &'static str {
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let detail = cause.to_string().to_ascii_lowercase();
        if ["dns", "name resolution", "lookup address", "getaddrinfo"]
            .iter()
            .any(|s| detail.contains(s))
        {
            return "域名解析失败";
        }
        if ["certificate", "tls", "ssl", "cert_"]
            .iter()
            .any(|s| detail.contains(s))
        {
            return "TLS 安全连接失败";
        }
        source = cause.source();
    }
    if error.is_timeout() && error.is_connect() {
        "连接平台超时"
    } else if error.is_connect() {
        "无法建立连接（网络或代理）"
    } else if error.is_timeout() {
        "等待平台响应超时"
    } else {
        "读取平台响应失败"
    }
}
fn safe_request_id(headers: &http::HeaderMap) -> Option<&str> {
    headers.get("x-request-id")?.to_str().ok().filter(|v| {
        !v.is_empty()
            && !v.starts_with("sk-")
            && v.len() <= 100
            && v.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    })
}

static LAST_MODEL_FAILURE: std::sync::Mutex<Option<(i64, String)>> = std::sync::Mutex::new(None);

pub(crate) fn record_model_failure(
    app: &crate::app_config::AppType,
    provider: &crate::provider::Provider,
    status: u16,
    headers: &http::HeaderMap,
) {
    // Diagnostics only belong to group cards, never to a legacy account ID.
    let Some(user) = PlatformId::split(app.as_str(), &provider.id)
        .filter(|id| id.has_group())
        .and_then(PlatformId::account_number)
    else {
        return;
    };
    if !crate::product_policy::own_provider_for_account(app, provider, user) {
        return;
    }
    let mut message = format!(
        "最近一次本机代理上游错误：{}，HTTP {status}",
        chrono::Local::now().to_rfc3339()
    );
    if let Some(id) = safe_request_id(headers) {
        message.push_str(&format!("，请求 ID {id}"));
    }
    if let Ok(mut last) = LAST_MODEL_FAILURE.lock() {
        *last = Some((user, message));
    }
}

pub(super) fn last_model_failure(user: Option<i64>) -> Option<String> {
    LAST_MODEL_FAILURE
        .lock()
        .ok()?
        .as_ref()
        .filter(|(id, _)| Some(*id) == user)
        .map(|(_, msg)| msg.clone())
}

/// Anonymous probes: only HTTP metadata is included in the copyable report.
pub(super) async fn diagnostic_probe(client: &Client, base: &str, path: &str) -> Result<String> {
    let url = format!("{}{path}", normalize(base)?);
    crate::product_policy::require_url(&url)?;
    let started = std::time::Instant::now();
    let result = match client
        .get(&url)
        .timeout(Duration::from_secs(8))
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status().as_u16();
            let mut text = format!("HTTP {status}");
            if path == "/v1/models" && status == 401 {
                text.push_str("（接口可达，匿名探测）");
            }
            if let Some(id) = safe_request_id(response.headers()) {
                text.push_str(&format!("，探测请求 ID {id}"));
            }
            text
        }
        Err(e) => network_stage(&e).to_owned(),
    };
    Ok(format!(
        "{path}  {result}  {} ms",
        started.elapsed().as_millis()
    ))
}
enum SettingsError {
    Retry(&'static str),
    Failed(String),
}

async fn load_public_settings(
    client: &Client,
    url: &str,
) -> std::result::Result<Value, SettingsError> {
    use std::io::Read;
    use SettingsError::{Failed, Retry};
    const MAX: usize = 8 * 1024 * 1024;
    let request = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "gzip")
        .timeout(Duration::from_secs(90));
    let mut response = tokio::time::timeout(Duration::from_secs(10), request.send())
        .await
        .map_err(|_| Retry("等待平台响应超时"))?
        .map_err(|e| {
            if (e.is_connect() || e.is_timeout()) && network_stage(&e) != "TLS 安全连接失败" {
                Retry(network_stage(&e))
            } else {
                Failed(network_stage(&e).into())
            }
        })?;
    let status = response.status().as_u16();
    if matches!(status, 502..=504) {
        return Err(Retry("注册设置服务暂不可用"));
    }
    if !response.status().is_success() {
        return Err(Failed(format!("注册设置接口返回 HTTP {status}")));
    }
    let gzip = response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("gzip"));
    let mut bytes = Vec::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(12), response.chunk())
        .await
        .map_err(|_| Retry("注册设置下载超时"))?
        .map_err(|_| Retry("注册设置下载中断"))?
    {
        if chunk.len() > MAX - bytes.len() {
            return Err(Failed("注册设置响应过大".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    if gzip {
        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .take((MAX + 1) as u64)
            .read_to_end(&mut decoded)
            .map_err(|_| Failed("注册设置压缩格式异常".into()))?;
        if decoded.len() > MAX {
            return Err(Failed("注册设置响应过大".into()));
        }
        bytes = decoded;
    }
    let value = serde_json::from_slice(&bytes)
        .map_err(|_| Failed("注册设置接口返回的数据格式异常".into()))?;
    let value = unwrap_response(status, value).map_err(Failed)?;
    if !value["registration_enabled"].is_boolean() {
        return Err(Failed("注册设置缺少有效的注册开关".into()));
    }
    let documents = if value["login_agreement_enabled"].as_bool() == Some(true) {
        value["login_agreement_documents"]
            .as_array()
            .filter(|docs| !docs.is_empty())
            .and_then(|docs| {
                docs.iter()
                    .map(|doc| {
                        let title = doc["title"].as_str().filter(|s| !s.trim().is_empty())?;
                        let content = doc["content_md"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())?;
                        Some(json!({"title":title,"content":content}))
                    })
                    .collect::<Option<Vec<_>>>()
            })
    } else {
        Some(Vec::new())
    };
    let captcha_required = [
        "turnstile_enabled",
        "tencent_captcha_enabled",
        "aliyun_captcha_enabled",
    ]
    .iter()
    .any(|k| value[*k].as_bool() == Some(true));
    Ok(
        json!({"registrationEnabled":value["registration_enabled"] == true && documents.is_some(),"emailVerifyEnabled":value["email_verify_enabled"].as_bool().unwrap_or(false),"passwordResetEnabled":value["password_reset_enabled"].as_bool().unwrap_or(false),"invitationCodeEnabled":value["invitation_code_enabled"].as_bool().unwrap_or(false),"captchaRequired": captcha_required, "agreements":documents.unwrap_or_default()}),
    )
}
pub(crate) async fn public_settings(client: &Client, base: &str) -> Result<Value> {
    let url = format!("{}{SETTINGS_PATH}", normalize(base)?);
    crate::product_policy::require_url(&url)?;
    for attempt in 0..2 {
        match load_public_settings(client, &url).await {
            Ok(settings) => return Ok(settings),
            Err(SettingsError::Retry(_)) if attempt == 0 => continue,
            Err(SettingsError::Retry(reason)) => return Err(reason.into()),
            Err(SettingsError::Failed(error)) => return Err(error),
        }
    }
    Err(TRANSIENT_SERVER.into())
}
impl Backend {
    pub fn new(mut store: Store) -> Result<Self> {
        if crate::product_policy::active() {
            if normalize_platform_base(&mut store)? {
                // Trusted platform variants are the same service. Normalize
                // them without touching the account or stored credentials.
            } else if store.settings.relay_base_url != ORIGIN {
                discard_cross_origin_session(&mut store)?;
            }
        }
        // Keep malformed legacy settings editable. Requests still require a valid base.
        let base = normalize(&store.settings.relay_base_url);
        let route =
            http_client::route_for_url(base.as_deref().unwrap_or(&store.settings.relay_base_url));
        Ok(Self {
            store,
            client: http_client::platform_client_for_route(&route, PLATFORM_TIMEOUT)?,
            route,
            login_generation: 0,
            ephemeral_keys: BTreeMap::new(),
            codex_bindings: Default::default(),
        })
    }
    // Resolve at the point of use. A base change or legacy import can change the
    // route even if the app's proxy settings have stayed the same.
    pub(super) fn sync_proxy(&mut self, url: &str, refresh_system: bool) -> Result<&Client> {
        let route = http_client::route_for_url(url);
        if needs_client_refresh(&self.route, &route, refresh_system) {
            self.client = http_client::platform_client_for_route(&route, PLATFORM_TIMEOUT)?;
            self.route = route;
        }
        Ok(&self.client)
    }
    pub(super) fn settings_connection(&mut self) -> Result<(String, Client, &'static str)> {
        let base = self.store.settings.relay_base_url.clone();
        // reqwest snapshots the OS proxy when building a system client. Refresh
        // that snapshot for login settings and diagnostics after a network switch.
        let client = self.sync_proxy(&normalize(&base)?, true)?.clone();
        Ok((base, client, self.route.label_zh()))
    }
    pub fn state(&self) -> Result<Value> {
        let s = &self.store.settings;
        let legacy_mappings: Vec<Value> = s
            .agent_models
            .iter()
            .filter_map(|(app, model)| {
                let label = match app.as_str() {
                    "claude" => "Claude Code",
                    "claude-desktop" => "Claude Desktop",
                    "codex" => "Codex",
                    "gemini" => "Gemini",
                    "grokbuild" => "Grok Build",
                    "opencode" => "OpenCode",
                    "openclaw" => "OpenClaw",
                    "hermes" => "Hermes",
                    "pi" => "Pi",
                    "mcode" => "MiniMax Code",
                    "kimi" => "Kimi",
                    "agy" => "Antigravity",
                    "omp" => "Oh My Pi",
                    _ => return None,
                };
                (!model.trim().is_empty())
                    .then(|| json!({"app":app,"appLabel":label,"model":model}))
            })
            .collect();
        Ok(
            json!({"relayBaseUrl":s.relay_base_url,"account":{"loggedIn":s.account.logged_in,"email":s.account.email,"userId":s.account.user_id},"localKeys":s.local_keys,"legacyMappings":legacy_mappings,"legacyData":super::legacy_dir().join("state-v2.json").exists() && !self.store.dir.join("legacy-imported").exists(),"storageError":self.store.secure_error}),
        )
    }
    pub async fn payment_session(&mut self) -> Result<super::payments::Session> {
        if !self.store.settings.account.logged_in {
            return Err("请先登录充值账号".into());
        }
        if self.store.settings.account.expires_at <= now() + 60
            && !self.store.secret("refresh").is_empty()
        {
            self.refresh_access().await?;
        }
        let token = self.store.secret("access");
        if token.is_empty() {
            return Err("请重新登录充值账号".into());
        }
        // The wallet worker also starts sessions without a foreground command.
        let base = normalize(&self.store.settings.relay_base_url)?;
        let client = self.sync_proxy(&base, false)?.clone();
        Ok(super::payments::Session {
            login_generation: self.login_generation,
            client,
            base,
            user_id: self
                .store
                .settings
                .account
                .user_id
                .ok_or("请重新登录充值账号")?,
            token,
        })
    }
    pub async fn refresh_payment_session(&mut self) -> Result<super::payments::Session> {
        self.refresh_access().await?;
        self.payment_session().await
    }
    pub(super) async fn raw(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> Result<(u16, Value)> {
        self.raw_with_idempotency(method, path, body, token, None)
            .await
    }
    async fn raw_with_idempotency(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
        token: Option<&str>,
        idempotency: Option<&str>,
    ) -> Result<(u16, Value)> {
        let url = format!(
            "{}{}",
            normalize(&self.store.settings.relay_base_url)?,
            path
        );
        crate::product_policy::require_url(&url)?;
        let empty_allowed = method == Method::DELETE || path == "/api/v1/auth/logout";
        let mut request = self.sync_proxy(&url, false)?.request(method, url);
        if let Some(id) = idempotency {
            request = request.header("Idempotency-Key", id);
        }
        if path.contains("client_version=")
            || path == "/v1/usage"
            || path == "/v1/sub2api/billing"
            || path == "/api/v1/auth/logout"
            || path == "/api/v1/auth/me"
            || path == "/api/v1/auth/refresh"
        {
            request = request.timeout(Duration::from_secs(6));
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| network_stage(&error))?;
        if matches!(path, "/v1/models" | AIHUB_MODELS_PATH) && response.status().is_success() {
            crate::proxy::responses_upload::observe(response.url().as_str(), response.headers());
        }
        let status = response.status().as_u16();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| network_stage(&error))?;
        let value = match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) if !(200..300).contains(&status) || v.is_object() || v.is_array() => v,
            _ if !(200..300).contains(&status)
                || (empty_allowed && status == 204 && bytes.is_empty()) =>
            {
                Value::Null
            }
            _ => return Err("服务返回的数据格式异常，请检查网络后重试".into()),
        };
        Ok((status, value))
    }
    pub async fn verify_session(&mut self) -> Result<()> {
        if let Some(error) = &self.store.secure_error {
            return Err(error.clone());
        }
        if !self.store.settings.account.logged_in {
            crate::product_policy::set_session(0);
            return Err("AUTH_REQUIRED: 请先登录账号".into());
        }
        let user = match self.request(Method::GET, "/api/v1/auth/me", None).await {
            Ok(user) => user,
            Err(e) => {
                // A transport/server failure is not proof that a verified
                // session was revoked. Its original expiry still applies.
                // request()/refresh_access() clear logged_in for a confirmed
                // authentication failure, which must reach the UI distinctly.
                if !self.store.settings.account.logged_in {
                    crate::product_policy::set_session(0);
                    return Err("AUTH_REQUIRED: 登录已过期，请重新登录".into());
                }
                return Err(e);
            }
        };
        let Some(id) = user["id"].as_i64() else {
            return Err("服务未返回有效账号信息，请稍后重试".into());
        };
        if Some(id) != self.store.settings.account.user_id {
            self.invalidate_local_auth()?;
            return Err("AUTH_REQUIRED: 登录信息已变更，请重新登录".into());
        }
        let binding = self.session_binding()?;
        if self.store.secret("session-owner") != binding {
            self.store.set_secrets(&[("session-owner", &binding)])?;
        }
        crate::product_policy::set_account(self.store.settings.account.user_id.unwrap_or_default());
        crate::product_policy::set_session(self.store.settings.account.expires_at);
        Ok(())
    }
    fn session_binding(&self) -> Result<String> {
        let id = self
            .store
            .settings
            .account
            .user_id
            .filter(|id| *id > 0)
            .ok_or("缺少账号信息，请联网验证")?;
        Ok(json!([normalize(&self.store.settings.relay_base_url)?, id]).to_string())
    }

    fn restore_offline_session(&self) -> Result<()> {
        if self.store.secure_error.is_some()
            || !self.store.settings.account.logged_in
            || (self.store.secret("access").is_empty() && self.store.secret("refresh").is_empty())
        {
            return Err("AUTH_REQUIRED: 请先登录账号".into());
        }
        let binding = self.session_binding()?;
        let saved = self.store.secret("session-owner");
        // Existing installations predate the encrypted owner binding. They may
        // restore their encrypted credentials; the next online verification
        // records the binding. An existing binding must always match.
        if !saved.is_empty() && saved != binding {
            return Err("登录信息与本机保存的账号不匹配，请联网验证".into());
        }
        crate::product_policy::set_account(self.store.settings.account.user_id.unwrap_or_default());
        crate::product_policy::set_offline_session();
        Ok(())
    }
    async fn refresh_access(&mut self) -> Result<()> {
        let token = self.store.secret("refresh");
        if token.is_empty() {
            return Err("登录已过期，请重新登录".into());
        }
        let (status, value) = self
            .raw(
                Method::POST,
                "/api/v1/auth/refresh",
                Some(json!({"refresh_token":token})),
                None,
            )
            .await?;
        if confirmed_auth_rejection(status, &value) {
            self.invalidate_local_auth()?;
            return Err("AUTH_REQUIRED: 登录已失效，请重新登录".into());
        }
        if matches!(status, 401 | 403) || status >= 500 || status == 429 {
            return Err(TRANSIENT_SERVER.into());
        }
        let value = unwrap_response(status, value)?;
        if value["user"]["id"]
            .as_i64()
            .is_some_and(|id| Some(id) != self.store.settings.account.user_id)
        {
            self.invalidate_local_auth()?;
            return Err("AUTH_REQUIRED: 登录信息已变更，请重新登录".into());
        }
        self.save_auth(value, None, None)
    }
    /// Retain the old owner ID until native configuration has been safely
    /// detached. Empty credentials alone are never proof that cleanup happened.
    fn invalidate_local_auth(&mut self) -> Result<()> {
        self.store.settings.account.logged_in = false;
        self.ephemeral_keys.clear();
        crate::product_policy::set_session(0);
        self.store.save()?;
        self.store
            .set_secrets(&[("access", ""), ("refresh", ""), ("session-owner", "")])?;
        Ok(())
    }

    pub(super) fn finish_account_recovery(&mut self) -> Result<()> {
        self.store
            .set_secrets(&[("access", ""), ("refresh", ""), ("session-owner", "")])?;
        self.store.settings.account = Account::default();
        self.store.settings.selected_key = None;
        self.ephemeral_keys.clear();
        self.store.save()?;
        crate::product_policy::set_session(0);
        crate::product_policy::set_account(0);
        Ok(())
    }
    fn remembered_login(&self) -> Option<RememberedLogin> {
        let saved: RememberedLogin =
            serde_json::from_str(&self.store.secret("remembered-login")).ok()?;
        (saved.origin == self.store.settings.relay_base_url && !saved.password.is_empty())
            .then_some(saved)
    }
    fn save_auth(
        &mut self,
        value: Value,
        email: Option<&str>,
        remembered: Option<&str>,
    ) -> Result<()> {
        if value["requires_2fa"].as_bool() == Some(true) {
            return Err("此账号启用了两步验证，当前客户端暂不支持，请联系平台管理员".into());
        }
        let access = string(&value, "access_token");
        if access.is_empty() {
            return Err("服务未返回登录凭据，请重试".into());
        }
        let refresh = value["refresh_token"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| self.store.secret("refresh"));
        let mut entries = vec![("access", access.as_str()), ("refresh", refresh.as_str())];
        if let Some(saved) = remembered {
            entries.push(("remembered-login", saved));
        }
        self.store.set_secrets(&entries)?;
        let old = self.store.settings.account.clone();
        self.store.settings.account = Account {
            logged_in: true,
            email: value["user"]["email"]
                .as_str()
                .or(email)
                .map(str::to_string)
                .or(old.email),
            user_id: value["user"]["id"].as_i64().or(old.user_id),
            expires_at: now() + value["expires_in"].as_u64().unwrap_or(3600),
        };
        self.store.save()?;
        crate::product_policy::set_account(self.store.settings.account.user_id.unwrap_or_default());
        crate::product_policy::set_session(self.store.settings.account.expires_at);
        Ok(())
    }
    async fn request(&mut self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.request_with_idempotency(method, path, body, None)
            .await
    }
    async fn request_with_idempotency(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
        idempotency: Option<&str>,
    ) -> Result<Value> {
        if !self.store.settings.account.logged_in {
            return Err("请先登录账号".into());
        }
        if self.store.settings.account.expires_at <= now() + 60
            && !self.store.secret("refresh").is_empty()
        {
            self.refresh_access().await?;
        }
        for attempt in 0..2 {
            let token = self.store.secret("access");
            let (status, value) = self
                .raw_with_idempotency(
                    method.clone(),
                    path,
                    body.clone(),
                    Some(&token),
                    idempotency,
                )
                .await?;
            let rejected = confirmed_auth_rejection(status, &value);
            if rejected && status == 401 && attempt == 0 && !self.store.secret("refresh").is_empty()
            {
                self.refresh_access().await?;
                continue;
            }
            if rejected && (status == 401 || path == "/api/v1/auth/me") {
                self.invalidate_local_auth()?;
                return Err("AUTH_REQUIRED: 登录已失效，请重新登录".into());
            }
            if status == 401
                || (status == 403 && path == "/api/v1/auth/me")
                || status >= 500
                || status == 429
            {
                return Err(TRANSIENT_SERVER.into());
            }
            return unwrap_response(status, value)
                .map_err(|error| error.replace(&token, "[已隐藏]"));
        }
        Err("登录已过期，请重新登录".into())
    }
    pub(super) async fn create_group_key(
        &mut self,
        group: i64,
        name: &str,
        idempotency: Option<&str>,
    ) -> Result<(KeyInfo, Option<String>)> {
        let value = self
            .request_with_idempotency(
                Method::POST,
                "/api/v1/keys",
                Some(json!({"group_id":group,"name":name})),
                idempotency,
            )
            .await?;
        let key = string(&value, "key");
        if key.is_empty() {
            return Err("服务已返回创建结果，但没有完整 Key。请刷新列表查看，勿重复创建。".into());
        }
        let info = key_info(&value);
        self.ephemeral_keys.insert(info.id, key.clone());
        let secret_name = self.secret_name(info.id);
        let warning = self.store.set_secrets(&[(&secret_name, &key)]).err();
        // The server has created the key. Local storage or probing failures are not creation failures.
        Ok((info, warning))
    }
    fn secret_name(&self, id: i64) -> String {
        if id < 0 {
            format!("local:{id}")
        } else {
            // v1.0.2 names (<email>:key:<id>) have no origin and are deliberately
            // never read. Imported remote keys are fetched again from their server.
            format!(
                "remote:{}:{}:{}:key:{id}",
                normalize(&self.store.settings.relay_base_url).unwrap_or_default(),
                self.store.settings.account.user_id.unwrap_or_default(),
                self.store
                    .settings
                    .account
                    .email
                    .as_deref()
                    .unwrap_or_default()
            )
        }
    }
    pub(super) async fn key(&mut self, id: i64) -> Result<String> {
        if crate::product_policy::active() && id <= 0 {
            return Err("请选择当前账号的平台 Key".into());
        }
        if id > 0 && !self.store.settings.account.logged_in {
            return Err("请先登录账号".into());
        }
        if let Some(value) = self.ephemeral_keys.get(&id) {
            return Ok(value.clone());
        }
        let secret = self.store.secret(&self.secret_name(id));
        if !secret.is_empty() {
            return Ok(secret);
        }
        if id < 0 {
            return Err("此 Key 无法读取，请重新粘贴".into());
        }
        if id == 0 {
            return Err("请选择有效的 API Key".into());
        }
        let data = self
            .request(Method::GET, &format!("/api/v1/keys/{id}"), None)
            .await?;
        let key = string(&data, "key");
        if key.is_empty() {
            return Err("服务未返回完整 Key，请到网页后台查看".into());
        }
        // Existing remote keys need not be persisted just to be viewed.
        Ok(key)
    }
    pub async fn dispatch(&mut self, command: &str, input: Value) -> Result<Value> {
        if crate::product_policy::active()
            && matches!(
                command,
                "set-base"
                    | "save-key"
                    | "remove-local-key"
                    | "legacy-import"
                    | "open-legacy-backups"
            )
        {
            return Err("本客户端固定使用平台 API，请通过「申请 API」获取 Key".into());
        }
        match command {
            "session" => match self.verify_session().await {
                Ok(()) => {
                    let mut state = self.state()?;
                    state["sessionOffline"] = json!(false);
                    Ok(state)
                }
                Err(error) if transient_session_error(&error) => {
                    self.restore_offline_session()?;
                    let mut state = self.state()?;
                    state["sessionOffline"] = json!(true);
                    Ok(state)
                }
                Err(error) => Err(error),
            },
            "remembered-login" => Ok(json!(self.remembered_login().map(|saved| saved.email))),
            "forget-remembered-login" => {
                self.store.set_secrets(&[("remembered-login", "")])?;
                Ok(Value::Null)
            }
            "auth-settings" => {
                let (base, client, _) = self.settings_connection()?;
                public_settings(&client, &base).await
            }
            "support-contact" => {
                let (status, value) = self
                    .raw(Method::GET, "/api/v1/settings/public", None, None)
                    .await?;
                Ok(public_contact(&unwrap_response(status, value)?))
            }
            "send-code" | "forgot-password" => {
                let email = string(&input, "email").trim().to_string();
                if email.is_empty() || !email.contains('@') {
                    return Err("请填写有效邮箱".into());
                }
                let path = if command == "send-code" {
                    "/api/v1/auth/send-verify-code"
                } else {
                    "/api/v1/auth/forgot-password"
                };
                let (status, value) = self
                    .raw(Method::POST, path, Some(json!({"email":email})), None)
                    .await?;
                unwrap_response(status, value)?;
                Ok(json!({"sent":true}))
            }
            "state" => self.state(),
            "refresh" => self.state(),
            "login" | "register" => {
                let current_owner = if self.store.settings.account.logged_in {
                    Some(
                        self.store
                            .settings
                            .account
                            .user_id
                            .ok_or("无法确认本机账号，请先退出当前账号")?,
                    )
                } else {
                    None
                };
                if current_owner.is_some() && command == "register" {
                    return Err("请先退出当前账号，再登录其他账号".into());
                }
                if current_owner.is_some() {
                    let saved = self.store.secret("session-owner");
                    if !saved.is_empty() && saved != self.session_binding()? {
                        return Err("本机账号信息不一致，请先退出当前账号".into());
                    }
                }
                let email = string(&input, "email").trim().to_string();
                let reuse = command == "login"
                    && input["useSavedPassword"] == true
                    && input["remember"] == true;
                let password = if reuse {
                    self.remembered_login()
                        .filter(|saved| saved.email == email)
                        .ok_or("请重新输入密码")?
                        .password
                } else {
                    string(&input, "password")
                };
                if email.is_empty() || password.is_empty() {
                    return Err("请填写邮箱和密码".into());
                }
                let body = json!({"email":email,"password":password,"invitation_code":input["invitationCode"],"verify_code":input["emailCode"]});
                let (status, value) = self
                    .raw(
                        Method::POST,
                        &format!("/api/v1/auth/{command}"),
                        Some(body),
                        None,
                    )
                    .await?;
                if command == "login" && status == 401 {
                    let reason = value["reason"].as_str().or_else(|| value["code"].as_str());
                    if reuse && reason == Some("INVALID_CREDENTIALS") {
                        self.store.set_secrets(&[("remembered-login", "")])?;
                        return Err("请重新输入密码".into());
                    }
                    return Err(if reason == Some("INVALID_CREDENTIALS") {
                        "邮箱或密码不正确，请检查后重试"
                    } else {
                        "登录请求未获验证，请检查网络或代理后重试"
                    }
                    .into());
                }
                let value = unwrap_response(status, value)
                    .map_err(|error| error.replace(&password, "[已隐藏]"))?;
                if value["requires_2fa"].as_bool() == Some(true) {
                    return Err("此账号启用了两步验证，当前客户端暂不支持，请联系平台管理员".into());
                }
                let returned_owner = value["user"]["id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or("服务未返回账号信息，请重试")?;
                if current_owner.is_some_and(|id| id != returned_owner) {
                    return Err("请先退出当前账号，再登录其他账号".into());
                }
                if current_owner.is_none() {
                    self.ephemeral_keys.clear();
                    self.store.settings.selected_key = None;
                }
                self.login_generation = self.login_generation.wrapping_add(1);
                let remembered = if command == "login" && input["remember"] == true {
                    Some(
                        serde_json::to_string(&RememberedLogin {
                            origin: self.store.settings.relay_base_url.clone(),
                            email: email.clone(),
                            password,
                        })
                        .map_err(|_| "无法保存登录信息")?,
                    )
                } else if command == "login" {
                    Some(String::new())
                } else {
                    None
                };
                self.save_auth(value, Some(&email), remembered.as_deref())?;
                self.state()
            }
            "logout" => {
                // The server only revokes a refresh token when the request body
                // contains it. Do not refresh first: that would rotate the token
                // after the logout body had already been constructed.
                let refresh = self.store.secret("refresh");
                let access = self.store.secret("access");
                let remote_failed = if refresh.is_empty() {
                    false
                } else {
                    self.raw(
                        Method::POST,
                        "/api/v1/auth/logout",
                        Some(json!({"refresh_token": refresh})),
                        (!access.is_empty()).then_some(access.as_str()),
                    )
                    .await
                    .and_then(|(status, value)| unwrap_response(status, value))
                    .is_err()
                };
                self.store.set_secrets(&[
                    ("access", ""),
                    ("refresh", ""),
                    ("session-owner", ""),
                    (super::payments::CHECKOUT_SECRET, ""),
                ])?;
                crate::product_policy::set_session(0);
                self.store.settings.account = Account::default();
                if self.store.settings.selected_key.is_some_and(|id| id > 0) {
                    self.store.settings.selected_key = None;
                }
                self.ephemeral_keys.clear();
                self.store.save()?;
                let mut state = self.state()?;
                if remote_failed {
                    state["revocationWarning"] = json!(
                        "已清除本机登录信息，但无法确认服务端会话已撤销；请联系平台客服处理。"
                    );
                }
                Ok(state)
            }
            "groups" => {
                let value = self
                    .request(Method::GET, "/api/v1/groups/available", None)
                    .await?;
                parse_groups(&value)
            }
            "keys" => {
                let mut keys = self.store.settings.local_keys.clone();
                if self.store.settings.account.logged_in {
                    let mut page = 1;
                    loop {
                        let value = self
                            .request(Method::GET, &key_page_path(page), None)
                            .await?;
                        if !append_key_page(&mut keys, page, &value)? {
                            break;
                        }
                        page += 1;
                    }
                }
                Ok(json!(keys))
            }
            "get-key" => Ok(json!(
                self.key(input["id"].as_i64().ok_or("请选择 Key")?).await?
            )),
            "create-key" => {
                let group = input["groupId"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or("请选择模型服务")?;
                let name = string(&input, "name");
                let name = if name.trim().is_empty() {
                    "我的 API Key"
                } else {
                    name.trim()
                };
                let (info, warning) = self.create_group_key(group, name, None).await?;
                Ok(json!({"info":info,"state":self.state()?,"warning":warning}))
            }

            "save-key" => {
                let key = string(&input, "apiKey").trim().to_string();
                if key.is_empty() {
                    return Err("请粘贴 API Key".into());
                }
                let id = self
                    .store
                    .settings
                    .local_keys
                    .iter()
                    .map(|k| k.id)
                    .min()
                    .unwrap_or(0)
                    - 1;
                let name = string(&input, "name");
                let info = KeyInfo {
                    id,
                    name: if name.trim().is_empty() {
                        "本机 API Key".into()
                    } else {
                        name
                    },
                    key_masked: mask(&key),
                    local: true,
                    status: "active".into(),
                    ..Default::default()
                };
                self.store.set_secrets(&[(&self.secret_name(id), &key)])?;
                self.store.settings.local_keys.push(info);
                self.store.save()?;
                self.state()
            }
            "remove-local-key" => {
                let id = input["id"]
                    .as_i64()
                    .filter(|id| *id < 0)
                    .ok_or("请选择本机 Key")?;
                self.store.set_secrets(&[(&self.secret_name(id), "")])?;
                self.store.settings.local_keys.retain(|k| k.id != id);
                self.store.save()?;
                self.state()
            }
            "delete-key" => {
                let id = input["id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or("请选择平台 Key")?;
                self.request(Method::DELETE, &format!("/api/v1/keys/{id}"), None)
                    .await?;
                self.ephemeral_keys.remove(&id);
                self.store.set_secrets(&[(&self.secret_name(id), "")])?;
                self.store
                    .settings
                    .service_key_ids
                    .retain(|_, value| *value != id);
                self.store.save()?;
                self.state()
            }
            "set-base" => {
                let base = normalize(&string(&input, "baseUrl"))?;
                if base != self.store.settings.relay_base_url {
                    self.store.set_secrets(&[
                        ("access", ""),
                        ("refresh", ""),
                        ("session-owner", ""),
                    ])?;
                    self.store.settings.account = Account::default();
                    self.ephemeral_keys.clear();
                    self.store.settings.relay_base_url = base;
                    self.store.save()?;
                }
                self.state()
            }
            "models" => {
                let key = self.key(input["id"].as_i64().ok_or("请选择 Key")?).await?;
                let (status, value) = self
                    .raw(Method::GET, "/v1/models", None, Some(&key))
                    .await?;
                Ok(json!(parse_models(&unwrap_response(status, value)?)))
            }
            "provider" => {
                let key = self
                    .key(input["keyId"].as_i64().ok_or("请选择 Key")?)
                    .await?;
                super::draft::build(&input, &self.store.settings.relay_base_url, &key)
            }
            "legacy-import" => {
                self.import_legacy()?;
                self.state()
            }
            "open-legacy-backups" => {
                let dir = super::legacy_dir().join("backups-v2");
                if !dir.is_dir() {
                    return Err("未找到旧版备份目录".into());
                }
                open::that(dir).map_err(|_| "无法打开旧版备份目录")?;
                Ok(Value::Null)
            }
            _ => Err("未知平台操作".into()),
        }
    }
    fn import_legacy(&mut self) -> Result<()> {
        self.import_legacy_from(&super::legacy_dir())
    }
    fn import_legacy_from(&mut self, legacy: &std::path::Path) -> Result<()> {
        if self.store.dir.join("legacy-imported").exists() {
            return Ok(());
        }
        if self.store.dir.join("state-v2.json").exists() {
            return Err("已有平台数据，请先备份后再导入旧版数据".into());
        }
        if !legacy.join("state-v2.json").is_file() {
            return Err("未找到旧版平台数据".into());
        }
        let old = Store::load(legacy.to_path_buf())?;
        if old.secure_error.is_some() {
            return Err("无法解锁旧版安全存储；原文件已保留，请解锁后重试或重新登录".into());
        }
        let staging = tempfile::tempdir_in(self.store.dir.parent().ok_or("无效目录")?)
            .map_err(|_| "无法准备导入")?;
        for name in ["state-v2.json", "vault-v2.bin"] {
            let source = old.dir.join(name);
            if source.exists() {
                super::store::atomic_write(
                    &staging.path().join(name),
                    &std::fs::read(source).map_err(|_| "无法读取旧版数据")?,
                )?;
            }
        }
        super::store::atomic_write(&staging.path().join("legacy-imported"), b"v1.0.2")?;
        // Install the complete snapshot in one directory rename. No partial import
        // can make a subsequent retry appear to contain existing platform data.
        let target = self.store.dir.clone();
        std::fs::remove_dir(&target).map_err(|_| "平台目录含有数据，请先备份后再导入")?;
        if std::fs::rename(staging.path(), &target).is_err() {
            let _ = std::fs::create_dir_all(&target);
            return Err("无法完成导入；旧版数据已保留，可重试".into());
        }
        self.store = Store::load(target)?;
        Ok(())
    }
}

fn normalize_platform_base(store: &mut Store) -> Result<bool> {
    if !crate::product_policy::is_platform_base_url(&store.settings.relay_base_url) {
        return Ok(false);
    }
    store.migrate_platform_credentials()?;
    if store.settings.relay_base_url == ORIGIN {
        return Ok(true);
    }
    store.settings.relay_base_url = ORIGIN.into();
    store.save()?;
    Ok(true)
}

fn discard_cross_origin_session(store: &mut Store) -> Result<()> {
    // Never send a stored session from another origin to the product service.
    // Retain owner for the guarded native-configuration recovery on next login.
    store.settings.account.logged_in = false;
    store.settings.relay_base_url = ORIGIN.into();
    store.settings.selected_key = None;
    store.save()?;
    store.set_secrets(&[
        ("access", ""),
        ("refresh", ""),
        ("session-owner", ""),
        (super::payments::CHECKOUT_SECRET, ""),
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_reuse_tracks_route_changes_and_only_refreshes_system_snapshots() {
        use OutboundRoute::{Direct, Explicit, System};
        let manual = Explicit("http://127.0.0.1:9001".into());
        let changed = Explicit("http://127.0.0.1:9002".into());
        for refresh in [false, true] {
            assert!(!needs_client_refresh(&Direct, &Direct, refresh));
            assert!(!needs_client_refresh(&manual, &manual, refresh));
            assert!(needs_client_refresh(&manual, &changed, refresh));
            assert!(needs_client_refresh(&Direct, &manual, refresh));
            assert!(needs_client_refresh(&manual, &Direct, refresh));
            assert!(needs_client_refresh(&Direct, &System(1), refresh));
            assert!(needs_client_refresh(&System(1), &Direct, refresh));
            assert!(needs_client_refresh(&System(1), &System(2), refresh));
        }
        assert!(!needs_client_refresh(&System(1), &System(1), false));
        assert!(needs_client_refresh(&System(1), &System(1), true));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn wallet_and_diagnostics_reselect_the_route_after_base_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::for_test(dir.path().into());
        let local = "http://127.0.0.1:9876";
        let external = "https://csmy.fun.example.invalid";
        store.settings.relay_base_url = "127.0.0.1:9876/v1".into();
        let mut backend = Backend::new(store).unwrap();
        assert!(matches!(backend.route, OutboundRoute::Direct));

        backend
            .dispatch("set-base", json!({"baseUrl":format!("{external}/v1")}))
            .await
            .unwrap();
        backend.store.settings.account = Account {
            logged_in: true,
            user_id: Some(42),
            expires_at: now() + 3600,
            ..Default::default()
        };
        backend.store.memory_secret("access", "fixture-access");
        // This only snapshots the wallet session. No request is sent to the external origin.
        let session = backend.payment_session().await.unwrap();
        assert_eq!(session.base, external);
        assert!(backend.route == http_client::route_for_url(external));
        assert!(!matches!(backend.route, OutboundRoute::Direct));

        backend
            .dispatch("set-base", json!({"baseUrl":local}))
            .await
            .unwrap();
        let (base, _, label) = backend.settings_connection().unwrap();
        assert_eq!(base, local);
        assert!(matches!(backend.route, OutboundRoute::Direct));
        assert_eq!(label, OutboundRoute::Direct.label_zh());
        assert!(!session.matches(&backend));
    }

    #[test]
    fn platform_codex_group_windows_prefer_fresh_metadata_and_keep_cached_rows() {
        let mut catalog = json!({"models":[{"model":"a"},{"model":"b"},{"model":"a-alt"}]});
        let previous = json!({"models":[
            {"model":"a","groupWindow":[128000,128000]},
            {"model":"b","groupWindow":[64000,128000]}
        ]});
        let manifest =
            json!({"models":[{"slug":"a","context_window":272000,"max_context_window":872000}]});
        attach_group_windows(&mut catalog, &manifest, Some(&previous));
        assert_eq!(catalog["models"][0]["groupWindow"], json!([272000, 872000]));
        assert_eq!(catalog["models"][1]["groupWindow"], json!([64000, 128000]));
        assert!(catalog["models"][2].get("groupWindow").is_none());
    }

    #[test]
    fn group_windows_use_exact_ids_and_keep_the_complete_model_list() {
        let mut rows = parse_models(
            &json!({"data":[{"id":"deepseek-flash"},{"id":"glm-5.4"},{"id":"gpt-image-2"},{"id":"custom","context_window":65536}]}),
        );
        fill_group_windows(
            &mut rows,
            &json!({"models":[
                {"slug":"deepseek-flash","context_window":1048576},
                {"slug":"glm-5.4","context_window":1000000},
                {"slug":"custom","context_window":128000},
                {"slug":"unlisted","context_window":1000000}
            ]}),
        );
        let provider =
            super::super::draft::catalog("codex", "deepseek", "fixture", &rows, "fixture").unwrap();
        let menu = provider.settings_config["modelCatalog"]["models"]
            .as_array()
            .unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(menu.len(), 3);
        for (id, expected) in [
            ("deepseek-flash", 1048576),
            ("glm-5.4", 1000000),
            ("custom", 65536),
        ] {
            assert_eq!(
                menu.iter().find(|row| row["model"] == id).unwrap()["contextWindow"],
                expected
            );
        }
    }

    #[test]
    fn last_key_page_never_silently_truncates_an_account() {
        let items = vec![json!({"id":1}); 100];
        let mut keys = Vec::new();
        assert!(append_key_page(&mut keys, 99, &json!({"items":items,"total":10_001})).unwrap());
        assert!(append_key_page(&mut keys, 100, &json!({"items":items,"total":10_001})).is_err());
        assert!(!append_key_page(&mut keys, 100, &json!({"items":items,"total":10_000})).unwrap());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn logout_revokes_refresh_token_and_warns_when_remote_unavailable() {
        use axum::{routing::post, Json, Router};
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        let received = Arc::new(AtomicBool::new(false));
        let flag = received.clone();
        let app = Router::new().route(
            "/api/v1/auth/logout",
            post(move |Json(body): Json<Value>| {
                let flag = flag.clone();
                async move {
                    flag.store(body["refresh_token"] == "fixture-refresh", Ordering::SeqCst);
                    Json(json!({"code": 0, "data": {}}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        backend.store.settings.relay_base_url = base;
        backend.store.settings.account = Account {
            logged_in: true,
            email: None,
            user_id: Some(1),
            expires_at: now() + 3600,
        };
        backend.store.memory_secret("access", "fixture-access");
        backend.store.memory_secret("refresh", "fixture-refresh");
        let result = backend.dispatch("logout", Value::Null).await.unwrap();
        assert!(received.load(Ordering::SeqCst));
        assert!(result["revocationWarning"].is_null());
        assert!(!backend.store.settings.account.logged_in);
        assert!(
            backend.store.secret("access").is_empty() && backend.store.secret("refresh").is_empty()
        );
        task.abort();

        backend.store.settings.account = Account {
            logged_in: true,
            email: None,
            user_id: Some(1),
            expires_at: now() + 3600,
        };
        backend.store.memory_secret("access", "fixture-access");
        backend.store.memory_secret("refresh", "fixture-refresh");
        backend.store.settings.relay_base_url = "http://127.0.0.1:1".into();
        let result = backend.dispatch("logout", Value::Null).await.unwrap();
        assert!(result["revocationWarning"]
            .as_str()
            .is_some_and(|warning| !warning.is_empty()));
        assert!(!backend.store.settings.account.logged_in);
        assert!(
            backend.store.secret("access").is_empty() && backend.store.secret("refresh").is_empty()
        );
    }

    #[tokio::test]
    async fn support_contact_returns_only_allowlisted_field() {
        use axum::{routing::get, Json, Router};
        let app = Router::new().route("/api/v1/settings/public", get(|| async {
            Json(json!({"code": 0, "data": {"contact_info": "QQ: 123", "api_base_url": "https://example.invalid/admin", "unexpected": "secret"}}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().into())).unwrap();
        backend.store.settings.relay_base_url = base;
        let result = backend
            .dispatch("support-contact", json!({}))
            .await
            .unwrap();
        assert_eq!(result, json!({"contactInfo": "QQ: 123"}));
        assert_eq!(
            public_contact(&json!({"contact_info":null})),
            json!({"contactInfo":""})
        );
        assert_eq!(
            public_contact(&json!({"contact_info":"x".repeat(600)}))["contactInfo"]
                .as_str()
                .unwrap()
                .len(),
            512
        );
        task.abort();
    }

    #[tokio::test]
    async fn announcements_use_current_session_and_only_mark_a_valid_id() {
        use axum::{
            extract::Path,
            http::HeaderMap,
            routing::{get, post},
            Json, Router,
        };
        let app = Router::new()
            .route("/api/v1/announcements", get(|headers: HeaderMap| async move {
                assert_eq!(headers.get("authorization").unwrap(), "Bearer test-token");
                Json(json!({"code": 0, "data": [{"id": 3, "title": "Notice", "content": "Body", "notify_mode": "popup", "read_at": null, "created_at": "2026-11-04"}]}))
            }))
            .route("/api/v1/announcements/:id/read", post(|headers: HeaderMap, Path(id): Path<i64>| async move {
                assert_eq!(headers.get("authorization").unwrap(), "Bearer test-token");
                assert_eq!(id, 3);
                Json(json!({"code": 0, "data": {}}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        backend.store.settings.relay_base_url = base;
        backend.store.settings.account = Account {
            logged_in: true,
            email: Some("test@example.test".into()),
            user_id: Some(1),
            expires_at: now() + 3600,
        };
        backend.store.memory_secret("access", "test-token");
        let backend = tokio::sync::Mutex::new(Some(backend));
        let payments = super::super::payments::Payments::default();
        let list =
            super::super::payments::dispatch(&backend, &payments, "announcements", Value::Null)
                .await
                .unwrap();
        assert_eq!(list[0]["notifyMode"], "popup");
        assert_eq!(list[0]["content"], "Body");
        assert!(super::super::payments::dispatch(
            &backend,
            &payments,
            "announcement-read",
            json!({"id": 0})
        )
        .await
        .is_err());
        super::super::payments::dispatch(
            &backend,
            &payments,
            "announcement-read",
            json!({"id": 3}),
        )
        .await
        .unwrap();
        task.abort();
    }
    #[test]
    fn imports_explicit_snapshot_idempotently_and_preserves_original() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut old = Store::for_test(source.path().into());
        old.settings.relay_base_url = "https://legacy.example".into();
        old.settings
            .agent_models
            .insert("codex".into(), "legacy-model".into());
        old.save().unwrap();
        let original = std::fs::read(source.path().join("state-v2.json")).unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().join("platform"))).unwrap();
        backend.import_legacy_from(source.path()).unwrap();
        assert_eq!(
            backend.state().unwrap()["legacyMappings"],
            json!([{"app":"codex","appLabel":"Codex","model":"legacy-model"}])
        );
        assert_eq!(
            backend.store.settings.relay_base_url,
            "https://legacy.example"
        );
        backend.import_legacy_from(source.path()).unwrap();
        assert_eq!(
            std::fs::read(source.path().join("state-v2.json")).unwrap(),
            original
        );
    }
    #[test]
    fn unreadable_vault_never_installs_partial_snapshot() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        Store::for_test(source.path().into()).save().unwrap();
        std::fs::write(source.path().join("vault-v2.bin"), b"bad").unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().join("platform"))).unwrap();
        assert!(backend.import_legacy_from(source.path()).is_err());
        assert!(!backend.store.dir.join("state-v2.json").exists());
        assert_eq!(
            std::fs::read(source.path().join("vault-v2.bin")).unwrap(),
            b"bad"
        );
    }
    #[test]
    fn verification_errors_show_the_action_for_each_server_reason() {
        for (status, reason, expected) in [
            (
                400,
                "INVALID_VERIFY_CODE",
                "邮箱验证码错误或已过期，请核对或重新获取验证码。",
            ),
            (400, "EMAIL_VERIFY_REQUIRED", "请输入邮箱验证码。"),
            (
                429,
                "VERIFY_CODE_MAX_ATTEMPTS",
                "验证码错误次数过多，请重新获取验证码。",
            ),
            (
                429,
                "VERIFY_CODE_TOO_FREQUENT",
                "验证码请求过于频繁，请稍后再获取。",
            ),
            (429, "RATE_LIMITED", "请求过于频繁，请稍后重试"),
        ] {
            let response = json!({"code":status,"reason":reason,"message":"internal detail"});
            assert_eq!(unwrap_response(status, response).unwrap_err(), expected);
        }
    }
    #[test]
    fn server_errors_never_reveal_upstream_credentials() {
        assert!(
            !unwrap_response(400, json!({"message":"private-password private-token"}))
                .unwrap_err()
                .contains("private")
        );
    }
    #[test]
    fn insufficient_balance_is_safe_and_distinct_from_other_forbidden_responses() {
        let balance = unwrap_response(
            403,
            json!({"code":"INSUFFICIENT_BALANCE","message":"private-password private-token"}),
        )
        .unwrap_err();
        assert_eq!(balance, "账户余额不足，请先充值后再试");
        assert!(!balance.contains("private"));
        assert_eq!(
            unwrap_response(403, json!({"code":"FORBIDDEN","message":"private-token"}))
                .unwrap_err(),
            "当前账号没有权限"
        );
        assert_eq!(
            unwrap_response(403, json!({"message":"INSUFFICIENT_BALANCE private-token"}))
                .unwrap_err(),
            "当前账号没有权限"
        );
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    #[tokio::test]
    async fn same_account_and_key_id_on_another_origin_never_reuses_cached_or_legacy_key() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().route(
            "/api/v1/keys/1",
            axum::routing::get(|| async {
                axum::Json(json!({"code":0,"data":{"key":"server-b-key"}}))
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let temp = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(temp.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        backend.store.settings.relay_base_url = "https://server-a.example".into();
        backend.store.settings.account = Account {
            logged_in: true,
            email: Some("same@example.com".into()),
            user_id: Some(1),
            expires_at: now() + 3600,
        };
        let scoped = backend.secret_name(1);
        backend.store.memory_secret(&scoped, "server-a-key");
        backend
            .store
            .memory_secret("same@example.com:key:1", "legacy-server-a-key");
        backend
            .ephemeral_keys
            .insert(1, "ephemeral-server-a-key".into());
        backend
            .dispatch("set-base", json!({"baseUrl":base}))
            .await
            .unwrap();
        backend.store.settings.account = Account {
            logged_in: true,
            email: Some("same@example.com".into()),
            user_id: Some(1),
            expires_at: now() + 3600,
        };
        backend.store.memory_secret("access", "server-b-token");
        assert_ne!(backend.secret_name(1), scoped);
        assert_eq!(backend.key(1).await.unwrap(), "server-b-key");
        task.abort();
    }
}

#[cfg(test)]
mod auth_tests {
    use super::*;
    use axum::{
        extract::State,
        routing::{get, post},
        Json, Router,
    };
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[tokio::test]
    #[serial_test::serial]
    async fn login_reselects_the_route_before_sending_and_never_replays_a_failed_post() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let app = Router::new().route(
            "/api/v1/auth/login",
            post(move || async move {
                seen.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::for_test(dir.path().into());
        store.settings.relay_base_url = "https://example.invalid".into();
        let mut backend = Backend::new(store).unwrap();
        assert!(!matches!(backend.route, OutboundRoute::Direct));
        backend.store.settings.relay_base_url = base;
        let error = backend
            .dispatch(
                "login",
                json!({"email":"test@example.test","password":"fixture-pass"}),
            )
            .await
            .unwrap_err();
        assert!(matches!(backend.route, OutboundRoute::Direct));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!error.contains("fixture-pass"));
        task.abort();
    }

    #[tokio::test]
    async fn settings_download_accepts_continued_progress_past_eight_seconds() {
        use axum::{body::Body, response::Response};
        let app = Router::new().route(SETTINGS_PATH, get(|| async {
            let chunks = async_stream::stream! {
                yield Ok::<_,std::io::Error>(bytes::Bytes::from_static(br#"{"code":0,"data":{"registration_enabled":true,"#));
                tokio::time::sleep(Duration::from_millis(4500)).await;
                yield Ok::<_,std::io::Error>(bytes::Bytes::from_static(br#""login_agreement_enabled":true,"#));
                tokio::time::sleep(Duration::from_millis(4500)).await;
                yield Ok::<_,std::io::Error>(bytes::Bytes::from_static(br#""login_agreement_documents":[{"title":"Terms","content_md":"Terms content"}]}}"#));
            };
            Response::new(Body::from_stream(chunks))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let settings = public_settings(&client, &base).await.unwrap();
        assert_eq!(
            settings["agreements"],
            json!([{"title":"Terms","content":"Terms content"}])
        );
        task.abort();
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn unrecognized_auth_errors_keep_encrypted_credentials() {
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        let app = Router::new()
            .route(
                "/api/v1/auth/me",
                get(|| async {
                    (
                        StatusCode::FORBIDDEN,
                        axum::response::Html("network access policy"),
                    )
                        .into_response()
                }),
            )
            .route(
                "/api/v1/auth/refresh",
                post(|| async {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"message":"proxy authentication required"})),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let root = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        backend.store.settings.relay_base_url = base;
        backend.store.settings.account = Account {
            logged_in: true,
            user_id: Some(3),
            expires_at: now() + 3600,
            ..Default::default()
        };
        backend.store.memory_secret("refresh", "fixture-refresh");
        backend.store.memory_secret("access", "fixture-access");
        assert!(backend.verify_session().await.is_err());
        assert!(backend.refresh_access().await.is_err());
        assert!(backend.store.settings.account.logged_in);
        assert_eq!(backend.store.secret("refresh"), "fixture-refresh");
        assert_eq!(backend.store.secret("access"), "fixture-access");
        assert!(!confirmed_auth_rejection(401, &json!({})));
        assert!(confirmed_auth_rejection(
            403,
            &json!({"code":403,"reason":"USER_NOT_ACTIVE"})
        ));
        task.abort();
    }

    #[tokio::test]
    async fn registration_settings_retries_503_once_and_requires_json() {
        use axum::response::IntoResponse;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let app = Router::new().route(
            SETTINGS_PATH,
            get({
                let calls = calls.clone();
                move || {
                    let n = calls.fetch_add(1, Ordering::SeqCst);
                    async move {
                        match n {
                            0 => axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response(),
                            1 => Json(json!({"code":0,"data":{"registration_enabled":true}}))
                                .into_response(),
                            _ => axum::response::Html("login page").into_response(),
                        }
                    }
                }
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(socket, app).await.unwrap();
        });
        let client = Client::builder().no_proxy().build().unwrap();
        assert_eq!(
            public_settings(&client, &base).await.unwrap()["registrationEnabled"],
            true
        );
        assert!(public_settings(&client, &base).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        task.abort();
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn login_recovers_same_owner_without_replacing_another_account() {
        use axum::http::StatusCode;
        let app = Router::new().route("/api/v1/auth/login", post(|Json(body): Json<Value>| async move {
            if body["password"] != "correct" {
                return (StatusCode::UNAUTHORIZED, Json(json!({"code":401,"reason":"INVALID_CREDENTIALS","message":"secret should not appear"})));
            }
            let id = if body["email"] == "other@example.test" { 9 } else { 8 };
            (StatusCode::OK, Json(json!({"code":0,"data":{"access_token":format!("new-token-{id}"),"refresh_token":format!("new-refresh-{id}"),"expires_in":3600,"user":{"id":id}}})))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(dir.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        backend.store.settings.relay_base_url = base;
        backend.store.settings.account = Account {
            logged_in: true,
            user_id: Some(8),
            email: Some("owner@example.test".into()),
            expires_at: now() + 3600,
        };
        backend.store.settings.selected_key = Some(7);
        backend.store.memory_secret("access", "old-access");
        backend.store.memory_secret("refresh", "old-refresh");
        backend.ephemeral_keys.insert(7, "group-key".into());
        backend
            .store
            .memory_secret("session-owner", "mismatched-owner");
        let mismatch = backend
            .dispatch(
                "login",
                json!({"email":"owner@example.test","password":"correct"}),
            )
            .await
            .unwrap_err();
        assert!(mismatch.contains("请先退出当前账号"));
        assert_eq!(backend.store.secret("access"), "old-access");
        backend.store.memory_secret("session-owner", "");
        let error = backend
            .dispatch(
                "login",
                json!({"email":"other@example.test","password":"correct"}),
            )
            .await
            .unwrap_err();
        assert!(error.contains("请先退出当前账号"));
        assert!(!error.contains("new-token"));
        assert_eq!(backend.store.secret("access"), "old-access");
        assert_eq!(backend.store.settings.account.user_id, Some(8));
        assert_eq!(backend.store.settings.selected_key, Some(7));
        let error = backend
            .dispatch(
                "login",
                json!({"email":"owner@example.test","password":"wrong"}),
            )
            .await
            .unwrap_err();
        assert_eq!(error, "邮箱或密码不正确，请检查后重试");
        assert!(!error.contains("wrong"));
        assert!(!error.contains("secret"));
        assert_eq!(backend.store.secret("refresh"), "old-refresh");
        let result = backend
            .dispatch(
                "login",
                json!({"email":"owner@example.test","password":"correct"}),
            )
            .await
            .unwrap();
        assert_eq!(result["account"]["userId"], 8);
        assert_eq!(backend.store.secret("access"), "new-token-8");
        assert_eq!(backend.store.settings.selected_key, Some(7));
        assert_eq!(
            backend.ephemeral_keys.get(&7).map(String::as_str),
            Some("group-key")
        );
        assert!(!result.to_string().contains("new-token"));
        assert!(backend
            .dispatch("remembered-login", Value::Null)
            .await
            .unwrap()
            .is_null());
        let email = "owner@example.test";
        let login = json!({"email": email, "password":"correct","remember":true});
        backend.dispatch("login", login).await.unwrap();
        backend.dispatch("logout", Value::Null).await.unwrap();
        backend.store = Store::reopen_for_test(dir.path().into());
        for file in ["state-v2.json", "vault-v2.bin"] {
            let contents = std::fs::read(dir.path().join(file)).unwrap();
            assert!(!contents.windows(b"correct".len()).any(|w| w == b"correct"));
        }
        assert_eq!(
            backend
                .dispatch("remembered-login", Value::Null)
                .await
                .unwrap(),
            email
        );
        let origin = backend.store.settings.relay_base_url.clone();
        backend.store.settings.relay_base_url = "https://different.example".into();
        assert!(backend.remembered_login().is_none());
        backend.store.settings.relay_base_url = origin;
        let mut saved =
            json!({"email":"other@example.test", "remember":true,"useSavedPassword":true});
        assert_eq!(
            backend.dispatch("login", saved.clone()).await.unwrap_err(),
            "请重新输入密码"
        );
        saved["email"] = json!(email);
        assert_eq!(
            backend.dispatch("login", saved.clone()).await.unwrap()["account"]["userId"],
            8
        );
        backend
            .dispatch("forget-remembered-login", Value::Null)
            .await
            .unwrap();
        assert!(backend.dispatch("login", saved).await.is_err());
        task.abort();
        crate::product_policy::set_session(0);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn encrypted_session_survives_restart_offline_and_is_verified_on_reconnect() {
        use axum::http::{HeaderMap, StatusCode};
        use std::sync::atomic::{AtomicBool, Ordering};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::for_test(dir.path().into());
        store.settings.relay_base_url = format!("http://{address}");
        store.settings.account = Account {
            logged_in: true,
            user_id: Some(8),
            expires_at: now().saturating_sub(3600),
            ..Default::default()
        };
        store
            .set_secrets(&[("access", "fixture-access"), ("refresh", "fixture-refresh")])
            .unwrap();
        store.save().unwrap();
        let mut backend = Backend::new(Store::reopen_for_test(dir.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        let offline = backend.dispatch("session", Value::Null).await.unwrap();
        assert_eq!(offline["sessionOffline"], true);
        assert!(crate::product_policy::authenticated());
        assert!(!offline.to_string().contains("fixture-"));
        let revoked = Arc::new(AtomicBool::new(false));
        let flag = revoked.clone();
        let refresh_flag = revoked.clone();
        let app = Router::new()
            .route(
                "/api/v1/auth/me",
                get(move |headers: HeaderMap| {
                    let flag = flag.clone();
                    async move {
                        assert_eq!(
                            headers.get("authorization").unwrap(),
                            "Bearer fixture-access"
                        );
                        if flag.load(Ordering::SeqCst) {
                            (StatusCode::UNAUTHORIZED, Json(json!({"code":"TOKEN_REVOKED"})))
                        } else {
                            (StatusCode::OK, Json(json!({"code":0,"data":{"id":8}})))
                        }
                    }
                }),
            )
            .route("/api/v1/auth/refresh", post(move |Json(body): Json<Value>| {
                let flag = refresh_flag.clone();
                async move {
                    assert_eq!(body["refresh_token"], "fixture-refresh");
                    if flag.load(Ordering::SeqCst) {
                        (StatusCode::UNAUTHORIZED, Json(json!({"code":"TOKEN_REVOKED"})))
                    } else {
                        (StatusCode::OK, Json(json!({"code":0,"data":{"access_token":"fixture-access","refresh_token":"fixture-refresh","expires_in":3600,"user":{"id":8}}})))
                    }
                }
            }));
        let listener = tokio::net::TcpListener::bind(address).await.unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let online = backend.dispatch("session", Value::Null).await.unwrap();
        assert_eq!(online["sessionOffline"], false);
        assert!(!backend.store.secret("session-owner").is_empty());
        backend.store.settings.account.user_id = Some(9);
        assert!(backend.restore_offline_session().is_err());
        backend.store.settings.account.user_id = Some(8);
        revoked.store(true, Ordering::SeqCst);
        assert!(backend
            .dispatch("session", Value::Null)
            .await
            .unwrap_err()
            .contains("AUTH_REQUIRED"));
        assert!(!backend.store.settings.account.logged_in);
        assert!(backend.store.secret("access").is_empty());
        assert!(backend.store.secret("session-owner").is_empty());
        task.abort();
        assert!(backend.dispatch("session", Value::Null).await.is_err());
        crate::product_policy::set_session(0);
    }

    #[test]
    fn cross_origin_session_never_loses_the_previous_owner() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::for_test(temp.path().into());
        store.settings.relay_base_url = "https://old.example".into();
        store.settings.account = Account {
            logged_in: true,
            user_id: Some(17),
            ..Default::default()
        };
        store.memory_secret("access", "fixture-old-access");
        store.memory_secret("refresh", "fixture-old-refresh");
        discard_cross_origin_session(&mut store).unwrap();
        assert!(!store.settings.account.logged_in);
        assert_eq!(store.settings.account.user_id, Some(17));
        assert_eq!(store.settings.relay_base_url, "https://csmy.fun");
        assert!(store.secret("access").is_empty());
        assert!(store.secret("refresh").is_empty());
    }

    #[test]
    fn platform_base_migrates_without_logout_or_secret_loss() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::for_test(temp.path().into());
        store.settings.relay_base_url = "https://csmy.fun:23457/v1".into();
        store.settings.account = Account {
            logged_in: true,
            user_id: Some(17),
            ..Default::default()
        };
        store.memory_secret("access", "fixture-access");
        store.memory_secret("refresh", "fixture-refresh");
        store.memory_secret("session-owner", r#"["https://csmy.fun:23457",17]"#);
        store.memory_secret(
            "remote:https://csmy.fun:23457:17:user:key:42",
            "example-key",
        );
        store.set_secrets(&[]).unwrap();

        assert!(normalize_platform_base(&mut store).unwrap());
        assert_eq!(store.settings.relay_base_url, "https://csmy.fun");
        assert!(store.settings.account.logged_in);
        assert_eq!(store.settings.account.user_id, Some(17));
        assert_eq!(store.secret("access"), "fixture-access");
        assert_eq!(store.secret("refresh"), "fixture-refresh");

        let reopened = Store::reopen_for_test(temp.path().into());
        assert_eq!(
            reopened.secret("session-owner"),
            r#"["https://csmy.fun",17]"#
        );
        assert_eq!(
            reopened.secret("remote:https://csmy.fun:17:user:key:42"),
            "example-key"
        );
        assert!(reopened
            .secret("remote:https://csmy.fun:23457:17:user:key:42")
            .is_empty());
        assert_eq!(reopened.settings.relay_base_url, "https://csmy.fun");
        assert!(reopened.settings.account.logged_in);
        assert_eq!(reopened.secret("access"), "fixture-access");
        assert_eq!(reopened.secret("refresh"), "fixture-refresh");
    }

    #[test]
    fn canonical_platform_v1_base_also_normalizes_without_logout() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::for_test(temp.path().into());
        store.settings.relay_base_url = "https://csmy.fun/v1".into();
        store.settings.account.logged_in = true;
        store.memory_secret("access", "fixture-access");

        assert!(normalize_platform_base(&mut store).unwrap());
        assert_eq!(store.settings.relay_base_url, "https://csmy.fun");
        assert!(store.settings.account.logged_in);
        assert_eq!(store.secret("access"), "fixture-access");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn identity_mismatch_and_auth_failures_retain_old_owner_for_recovery() {
        use axum::http::StatusCode;
        let app = Router::new()
            .route("/api/v1/auth/me", get(|| async { Json(json!({"code":0,"data":{"id":2}})) }))
            .route("/api/v1/auth/refresh", post(|Json(body): Json<Value>| async move {
                if body["refresh_token"] == "fixture-refresh-success" {
                    (StatusCode::OK, Json(json!({"code":0,"data":{"access_token":"wrong-account-secret","user":{"id":2}}})))
                } else { (StatusCode::UNAUTHORIZED, Json(json!({"code":401,"reason":"REFRESH_TOKEN_INVALID","message":"fixture-refresh-secret"}))) }
            }))
            .route("/api/v1/denied", get(|| async { (StatusCode::UNAUTHORIZED, Json(json!({"code":"INVALID_TOKEN","message":"fixture-access-secret"}))) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(root.path().into())).unwrap();
        backend.client = Client::builder().no_proxy().build().unwrap();
        backend.store.settings.relay_base_url = base;
        for scenario in 0..4 {
            backend.store.settings.account = Account {
                logged_in: true,
                user_id: Some(1),
                expires_at: now() + 3600,
                ..Default::default()
            };
            backend
                .store
                .memory_secret("access", "fixture-access-secret");
            backend.store.memory_secret(
                "refresh",
                if scenario == 1 {
                    "fixture-refresh-secret"
                } else if scenario == 3 {
                    "fixture-refresh-success"
                } else {
                    ""
                },
            );
            let error = match scenario {
                0 => backend.verify_session().await.unwrap_err(),
                1 | 3 => backend.refresh_access().await.unwrap_err(),
                _ => backend
                    .request(Method::GET, "/api/v1/denied", None)
                    .await
                    .unwrap_err(),
            };
            assert!(error.contains("AUTH_REQUIRED"));
            assert!(!error.contains("fixture-"));
            assert!(!backend.store.settings.account.logged_in);
            assert_eq!(backend.store.settings.account.user_id, Some(1));
            assert!(backend.store.secret("access").is_empty());
        }
        task.abort();
    }
    #[tokio::test]
    #[serial_test::serial]
    async fn transient_session_network_failure_does_not_revoke_verified_session() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let dir = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(dir.path().into())).unwrap();
        backend.store.settings.relay_base_url = base;
        let expires = now() + 3600;
        backend.store.settings.account = Account {
            logged_in: true,
            user_id: Some(8),
            email: Some("test@example.test".into()),
            expires_at: expires,
        };
        backend.store.memory_secret("access", "fixture-key");
        crate::product_policy::set_session(expires);
        assert!(backend.verify_session().await.is_err());
        assert!(backend.store.settings.account.logged_in);
        assert!(crate::product_policy::authenticated());
        crate::product_policy::set_session(0);
    }
    #[tokio::test]
    #[serial_test::serial]
    async fn auth_reuses_verified_mail_protocol_and_never_trusts_local_login_alone() {
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let app = Router::new()
            .route("/api/v1/auth/me",get(||async{Json(json!({"code":0,"data":{"id":8,"email":"test@example.test"}}))}))
            .route("/api/v1/auth/register",post(|State(seen):State<Arc<Mutex<Vec<Value>>>>,Json(body):Json<Value>|async move{
                seen.lock().await.push(body);
                Json(json!({"code":0,"data":{"access_token":"fixture-access","refresh_token":"fixture-refresh","expires_in":3600,"user":{"id":8,"email":"test@example.test"}}}))
            }))
            .route("/api/v1/auth/send-verify-code",post(|State(seen):State<Arc<Mutex<Vec<Value>>>>,Json(body):Json<Value>|async move{seen.lock().await.push(body);Json(json!({"code":0,"data":{}}))}))
            .route("/api/v1/auth/forgot-password",post(|State(seen):State<Arc<Mutex<Vec<Value>>>>,Json(body):Json<Value>|async move{seen.lock().await.push(body);Json(json!({"code":0,"data":{}}))}))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(dir.path().into())).unwrap();
        backend.store.settings.relay_base_url = base;
        assert!(backend.dispatch("session", Value::Null).await.is_err());
        backend
            .dispatch("send-code", json!({"email":"test@example.test"}))
            .await
            .unwrap();
        backend
            .dispatch("forgot-password", json!({"email":"test@example.test"}))
            .await
            .unwrap();
        backend
            .dispatch(
                "register",
                json!({"email":"test@example.test","password":"fixture-pass","emailCode":"123456"}),
            )
            .await
            .unwrap();
        assert!(
            backend.dispatch("session", Value::Null).await.unwrap()["account"]["loggedIn"]
                .as_bool()
                .unwrap()
        );
        let requests = seen.lock().await;
        assert_eq!(requests[0], json!({"email":"test@example.test"}));
        assert_eq!(requests[1], json!({"email":"test@example.test"}));
        assert_eq!(requests[2]["verify_code"], "123456");
        assert_eq!(requests[2]["password"], "fixture-pass");
        backend.store.settings.account.user_id = Some(9);
        assert!(backend
            .verify_session()
            .await
            .unwrap_err()
            .contains("AUTH_REQUIRED"));
        assert!(!backend
            .state()
            .unwrap()
            .to_string()
            .contains("fixture-access"));
        task.abort();
    }
    #[tokio::test]
    async fn auth_client_never_follows_an_external_redirect() {
        let escaped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hit = escaped.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let location = format!("{base}/escape");
        let app = Router::new()
            .route(
                "/api/v1/auth/forgot-password",
                post(move || async move { axum::response::Redirect::temporary(&location) }),
            )
            .route(
                "/escape",
                axum::routing::any(move || async move {
                    hit.store(true, std::sync::atomic::Ordering::SeqCst);
                    Json(json!({}))
                }),
            );
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let mut backend = Backend::new(Store::for_test(dir.path().into())).unwrap();
        backend.store.settings.relay_base_url = base;
        assert!(backend
            .dispatch("forgot-password", json!({"email":"test@example.test"}))
            .await
            .is_err());
        assert!(!escaped.load(std::sync::atomic::Ordering::SeqCst));
        task.abort();
    }
}
