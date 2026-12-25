//! 全局 HTTP 客户端模块
//!
//! 提供支持全局代理配置的 HTTP 客户端。
//! 所有需要发送 HTTP 请求的模块都应使用此模块提供的客户端。

use reqwest::Client;
use std::env;
use std::net::IpAddr;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

/// 全局代理 URL、主客户端和辅助客户端缓存共享同一把锁。
struct ProxyHttpState {
    proxy_url: Option<String>,
    client: Option<Client>,
    generation: u64,
    no_redirect: Option<Client>,
    https_only: Option<Client>,
}

static PROXY_STATE: RwLock<ProxyHttpState> = RwLock::new(ProxyHttpState {
    proxy_url: None,
    client: None,
    generation: 0,
    no_redirect: None,
    https_only: None,
});

/// 不走任何代理的客户端：上游是本机地址（Ollama、LM Studio 等）时使用
static DIRECT_CLIENT: OnceLock<Client> = OnceLock::new();

/// 不走代理且不跟随重定向的本机直连客户端
static DIRECT_NO_REDIRECT_CLIENT: OnceLock<Client> = OnceLock::new();

/// CC Switch 代理服务器当前监听的端口
static CC_SWITCH_PROXY_PORT: OnceLock<RwLock<u16>> = OnceLock::new();

/// 当前活跃的 CC Switch 代理监听地址与端口（用于防止内部请求回打自身代理）
static ACTIVE_PROXY_LISTENERS: OnceLock<RwLock<Vec<(String, u16)>>> = OnceLock::new();

/// 活跃代理监听器的 RAII 注册句柄，释放时自动反注册
pub(crate) struct ActiveProxyListenerGuard {
    address: String,
    port: u16,
}

impl Drop for ActiveProxyListenerGuard {
    fn drop(&mut self) {
        if let Some(lock) = ACTIVE_PROXY_LISTENERS.get() {
            if let Ok(mut list) = lock.write() {
                if let Some(pos) = list
                    .iter()
                    .position(|(addr, port)| addr == &self.address && *port == self.port)
                {
                    list.swap_remove(pos);
                }
            }
        }
    }
}

/// 注册当前正在监听的 CC Switch 代理地址与端口
pub(crate) fn register_active_proxy_listener(
    address: impl Into<String>,
    port: u16,
) -> ActiveProxyListenerGuard {
    let address = address.into();
    let lock = ACTIVE_PROXY_LISTENERS.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut list) = lock.write() {
        list.push((address.clone(), port));
    }
    ActiveProxyListenerGuard { address, port }
}

/// 获取当前活跃的 CC Switch 代理监听地址列表
pub(crate) fn active_proxy_listeners() -> Vec<(String, u16)> {
    ACTIVE_PROXY_LISTENERS
        .get()
        .and_then(|lock| lock.read().ok())
        .map(|list| list.clone())
        .unwrap_or_default()
}

/// 设置 CC Switch 代理服务器的监听端口
///
/// 应在代理服务器启动时调用，以便系统代理检测能正确识别自己的端口
pub fn set_proxy_port(port: u16) {
    if let Some(lock) = CC_SWITCH_PROXY_PORT.get() {
        if let Ok(mut current_port) = lock.write() {
            *current_port = port;
            log::debug!("[GlobalProxy] Updated AIHubMix Switch proxy port to {port}");
        }
    } else {
        let _ = CC_SWITCH_PROXY_PORT.set(RwLock::new(port));
        log::debug!("[GlobalProxy] Initialized AIHubMix Switch proxy port to {port}");
    }
}

/// 获取 CC Switch 代理服务器的监听端口
pub(crate) fn get_proxy_port() -> u16 {
    CC_SWITCH_PROXY_PORT
        .get()
        .and_then(|lock| lock.read().ok())
        .map(|port| *port)
        .unwrap_or(15721) // 默认端口作为回退
}

fn prepare_proxy(url: Option<&str>) -> Result<(Option<&str>, Client), String> {
    let url = url.map(str::trim).filter(|s| !s.is_empty());
    Ok((url, build_client(url)?))
}

/// Validate before persistence, without holding the HTTP state lock across a DB write.
pub(crate) fn apply_proxy_after(
    proxy_url: Option<&str>,
    persist: impl FnOnce(Option<&str>) -> Result<(), String>,
) -> Result<(), String> {
    let (effective_url, client) = prepare_proxy(proxy_url)?;
    persist(effective_url)?;
    // A manual URL is stable. Clearing it must pick up changes to system
    // settings that happened while the database writer was waiting.
    let client = if effective_url.is_none() {
        build_client(None).unwrap_or(client)
    } else {
        client
    };
    publish_proxy(effective_url, client)
}

fn publish_proxy(effective_url: Option<&str>, client: Client) -> Result<(), String> {
    let mut state = PROXY_STATE.write().map_err(|e| {
        log::error!("[GlobalProxy] [GP-001] Failed to acquire write lock: {e}");
        "Failed to update proxy: lock poisoned".to_string()
    })?;
    let next = ProxyHttpState {
        proxy_url: effective_url.map(str::to_owned),
        client: Some(client),
        generation: state.generation.wrapping_add(1),
        no_redirect: None,
        https_only: None,
    };
    let previous = std::mem::replace(&mut *state, next);
    drop(state);
    drop(previous);

    log::info!(
        "[GlobalProxy] Applied: {}",
        effective_url
            .map(mask_url)
            .unwrap_or_else(|| "per-destination defaults".to_string())
    );

    Ok(())
}

/// Startup and restore already have persisted settings.
pub fn apply_proxy(proxy_url: Option<&str>) -> Result<(), String> {
    let (effective_url, client) = prepare_proxy(proxy_url)?;
    publish_proxy(effective_url, client)
}

/// 按当前系统代理状态新建的候选客户端，不改动全局客户端
///
/// reqwest 只在构建客户端时解析一次系统代理：系统代理在应用运行期间退出或更换端口，
/// 全局客户端不会感知，之后每个请求都往旧端口建连接、立刻被拒，直到重启应用。
/// 连接被拒的请求可以用这里的候选客户端重试一次，成功后再用
/// [`adopt_system_proxy_candidate`] 替换全局客户端。
///
/// 配置了显式代理时返回 `None`：显式代理由用户管理，新建只会得到同样的配置。
/// 返回值带新建时看到的全局代际。
pub(crate) fn system_proxy_candidate() -> Option<(Client, u64)> {
    let generation = {
        let state = PROXY_STATE.read().ok()?;
        if state.proxy_url.is_some() {
            return None;
        }
        state.generation
    };
    let client = build_client(None).ok()?;
    Some((client, generation))
}

/// 用重试成功的候选客户端替换全局客户端，辅助客户端随之失效、按需重建
///
/// 候选新建后全局代际已变（别的请求先替换了，或用户改了代理设置）就放弃：
/// 全局客户端已经更新，再替换只会白白丢掉它的连接池。
pub(crate) fn adopt_system_proxy_candidate(candidate: Client, generation: u64) {
    let Ok(mut state) = PROXY_STATE.write() else {
        log::warn!("[GlobalProxy] [GP-010] Failed to adopt system-proxy client: lock poisoned");
        return;
    };
    if state.generation != generation {
        return;
    }
    state.client = Some(candidate);
    state.generation = generation.wrapping_add(1);
    state.no_redirect = None;
    state.https_only = None;
    drop(state);
    log::info!("[GlobalProxy] [GP-011] System proxy changed, rebuilt client for the current one");
}

/// Reqwest snapshots the system configuration when building a pool. Refresh
/// it on opt-in, but never replace an explicit proxy set concurrently.
pub(crate) fn refresh_system_proxy() {
    if let Some((client, generation)) = system_proxy_candidate() {
        adopt_system_proxy_candidate(client, generation);
    }
}

/// 全局客户端的代际，每次替换递增
#[cfg(test)]
pub(crate) fn generation() -> u64 {
    PROXY_STATE
        .read()
        .map(|state| state.generation)
        .unwrap_or(0)
}

fn fallback_client() -> Client {
    log::warn!("[GlobalProxy] [GP-004] Client not initialized, using fallback");
    build_client(None).unwrap_or_default()
}

/// 获取配置了代理的客户端。未设置代理时，客户端跟随系统代理。
pub fn get() -> Client {
    PROXY_STATE
        .read()
        .ok()
        .and_then(|state| state.client.clone())
        .unwrap_or_else(fallback_client)
}

/// The explicit URL can contain credentials. Never derive Debug or log it.
/// The generation invalidates per-feature pools when system proxy settings change.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum OutboundRoute {
    Direct,
    System(u64),
    Explicit(String),
}

impl OutboundRoute {
    pub(crate) fn resolve(
        url: &str,
        explicit: Option<String>,
        generation: u64,
        follow_system: bool,
    ) -> Self {
        if is_loopback_url(url) {
            Self::Direct
        } else if let Some(proxy) = explicit.filter(|p| !p.trim().is_empty()) {
            Self::Explicit(proxy)
        } else if !follow_system && crate::product_policy::own_url(url) {
            Self::Direct
        } else {
            Self::System(generation)
        }
    }

    pub(crate) fn label_zh(&self) -> &'static str {
        match self {
            Self::Direct => "直连",
            Self::System(_) => "跟随系统代理",
            Self::Explicit(_) => "应用指定代理",
        }
    }

    pub(crate) fn proxy_url(&self) -> Option<&str> {
        match self {
            Self::Explicit(url) => Some(url),
            _ => None,
        }
    }

    fn build(&self, builder: reqwest::ClientBuilder) -> Result<Client, String> {
        match self {
            Self::Direct => builder
                .no_proxy()
                .build()
                .map_err(|e| format!("Failed to build direct HTTP client: {e}")),
            _ => build_client_from(builder, self.proxy_url()),
        }
    }
}

/// Read route and client from the same proxy generation. Never take the
/// settings lock while holding the proxy state lock.
fn route_snapshot(url: &str) -> (OutboundRoute, Option<Client>) {
    let follow = crate::settings::aihub_follow_system_proxy();
    let (explicit, generation, client) = {
        let state = PROXY_STATE.read().unwrap_or_else(|p| p.into_inner());
        (
            state.proxy_url.clone(),
            state.generation,
            state.client.clone(),
        )
    };
    (
        OutboundRoute::resolve(url, explicit, generation, follow),
        client,
    )
}

pub(crate) fn route_for_url(url: &str) -> OutboundRoute {
    route_snapshot(url).0
}

pub fn get_for_url(url: &str) -> Client {
    // Existing infallible callers require a client. Never fall back to one
    // that follows the system proxy for a destination marked direct.
    upstream_for_url(url)
        .expect("Failed to initialize HTTP client")
        .1
}

pub(crate) fn upstream_for_url(url: &str) -> Result<(OutboundRoute, Client), String> {
    let (route, pooled) = route_snapshot(url);
    let client = match route {
        OutboundRoute::Direct if is_loopback_url(url) => {
            pooled_direct_client(&DIRECT_CLIENT, base_builder)?
        }
        // Do not extend an origin-specific bypass to a redirect target.
        OutboundRoute::Direct => direct_no_redirect_client()?,
        _ => match pooled {
            Some(client) => client,
            None => build_client(route.proxy_url())?,
        },
    };
    Ok((route, client))
}

fn pooled_direct_client(
    pool: &OnceLock<Client>,
    builder: impl FnOnce() -> reqwest::ClientBuilder,
) -> Result<Client, String> {
    if let Some(client) = pool.get() {
        return Ok(client.clone());
    }
    let client = builder()
        .no_proxy()
        .build()
        .map_err(|e| format!("Failed to build direct HTTP client: {e}"))?;
    Ok(pool.get_or_init(|| client).clone())
}

/// 地址的主机是不是本机：`localhost`、`*.localhost`、`127.0.0.0/8`、`::1`
pub fn is_loopback_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    match parsed.host() {
        Some(url::Host::Domain(domain)) => host_is_loopback(domain),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    }
}

fn host_is_loopback(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return true;
    }
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// 获取当前代理 URL
///
/// 返回当前配置的手动代理 URL，None 表示按目标地址选路。
pub fn get_current_proxy_url() -> Option<String> {
    PROXY_STATE
        .read()
        .ok()
        .and_then(|state| state.proxy_url.clone())
}

/// 两种客户端共用的参数
fn base_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(600))
        .connect_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(10)
        .tcp_keepalive(Duration::from_secs(60))
        // 禁用 reqwest 自动解压：防止 reqwest 覆盖客户端原始 accept-encoding header。
        // 响应解压由 response_processor 根据 content-encoding 手动处理。
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
}

#[derive(Clone, Copy)]
enum SecondarySlot {
    NoRedirect,
    HttpsOnly,
}

fn build_no_redirect_client(proxy_url: Option<&str>) -> Result<Client, String> {
    build_client_from(
        base_builder().redirect(reqwest::redirect::Policy::none()),
        proxy_url,
    )
}

fn build_https_only_client(proxy_url: Option<&str>) -> Result<Client, String> {
    build_client_from(base_builder().https_only(true), proxy_url)
}

fn get_or_init_secondary(slot: SecondarySlot) -> Result<Client, String> {
    loop {
        let (generation, proxy_url) = {
            let state = PROXY_STATE
                .read()
                .map_err(|_| "Failed to read HTTP client state: lock poisoned".to_string())?;
            let cached = match slot {
                SecondarySlot::NoRedirect => state.no_redirect.as_ref(),
                SecondarySlot::HttpsOnly => state.https_only.as_ref(),
            };
            if let Some(client) = cached {
                return Ok(client.clone());
            }
            (state.generation, state.proxy_url.clone())
        };

        let client = match slot {
            SecondarySlot::NoRedirect => build_no_redirect_client(proxy_url.as_deref())?,
            SecondarySlot::HttpsOnly => build_https_only_client(proxy_url.as_deref())?,
        };

        let mut state = PROXY_STATE
            .write()
            .map_err(|_| "Failed to update HTTP client state: lock poisoned".to_string())?;
        if state.generation != generation {
            // 构建期间代理配置已变更：丢弃旧实例并按新配置重试，避免暴露过期客户端或覆写新代际
            continue;
        }
        let target = match slot {
            SecondarySlot::NoRedirect => &mut state.no_redirect,
            SecondarySlot::HttpsOnly => &mut state.https_only,
        };
        return Ok(target.get_or_insert(client).clone());
    }
}

fn direct_no_redirect_client() -> Result<Client, String> {
    pooled_direct_client(&DIRECT_NO_REDIRECT_CLIENT, || {
        base_builder().redirect(reqwest::redirect::Policy::none())
    })
}

/// 不跟随重定向的客户端，代理设置与全局客户端一致。带自定义凭据请求头（如 `x-dsh-auth-token`）
/// 的请求用它：reqwest 跨主机重定向时只剥掉标准认证头，自定义头会被带到新主机。
pub fn no_redirect() -> Result<Client, String> {
    get_or_init_secondary(SecondarySlot::NoRedirect)
}

/// 只走 https 的客户端（跳转到 http 直接报错），代理设置与全局客户端一致。
/// 带 `Authorization` 的请求用它：reqwest 只在换主机或换端口时去掉认证头，同主机
/// 同端口从 https 跳到 http（非默认端口时会发生）会把凭据明文发出去。
pub fn https_only() -> Result<Client, String> {
    get_or_init_secondary(SecondarySlot::HttpsOnly)
}

/// A one-off no-redirect client for an explicit proxy (`None` follows the system
/// proxy), leaving the saved global proxy untouched.
pub(crate) fn no_redirect_with_proxy(
    proxy_url: Option<&str>,
    timeout: Duration,
) -> Result<Client, String> {
    build_client_from(
        base_builder()
            .timeout(timeout)
            .connect_timeout(timeout.min(Duration::from_secs(5)))
            .redirect(reqwest::redirect::Policy::none()),
        proxy_url,
    )
}

/// Apply the same destination policy to one-off and pooled clients.
pub(crate) fn build_for_url(builder: reqwest::ClientBuilder, url: &str) -> Result<Client, String> {
    let route = route_for_url(url);
    let builder = if crate::product_policy::own_url(url) {
        builder.redirect(reqwest::redirect::Policy::none())
    } else {
        builder
    };
    route.build(builder)
}

pub fn no_redirect_for_url(url: &str) -> Result<Client, String> {
    if route_for_url(url) == OutboundRoute::Direct {
        direct_no_redirect_client()
    } else {
        no_redirect()
    }
}

/// 构建 HTTP 客户端
fn build_client(proxy_url: Option<&str>) -> Result<Client, String> {
    // Keep the original redirect policy for other providers. AIHub model
    // requests carry credentials and must never be replayed by a 307 or 308.
    let redirect = reqwest::redirect::Policy::custom(|attempt| {
        if attempt
            .previous()
            .last()
            .is_some_and(|url| crate::product_policy::own_url(url.as_str()))
        {
            attempt.stop()
        } else {
            reqwest::redirect::Policy::default().redirect(attempt)
        }
    });
    build_client_from(base_builder().redirect(redirect), proxy_url)
}

fn build_client_from(
    mut builder: reqwest::ClientBuilder,
    proxy_url: Option<&str>,
) -> Result<Client, String> {
    // 有代理地址则使用代理，否则跟随系统代理
    if let Some(url) = proxy_url {
        // 先验证 URL 格式和 scheme
        let parsed = url::Url::parse(url)
            .map_err(|e| format!("Invalid proxy URL '{}': {}", mask_url(url), e))?;

        let scheme = parsed.scheme();
        if !["http", "https", "socks5", "socks5h"].contains(&scheme) {
            return Err(format!(
                "Invalid proxy scheme '{}' in URL '{}'. Supported: http, https, socks5, socks5h",
                scheme,
                mask_url(url)
            ));
        }

        let proxy = reqwest::Proxy::all(url)
            .map_err(|e| format!("Invalid proxy URL '{}': {}", mask_url(url), e))?;
        builder = builder.proxy(proxy);
        log::debug!("[GlobalProxy] Proxy configured: {}", mask_url(url));
    } else {
        // 未设置全局代理时，让 reqwest 自动检测系统代理（环境变量）
        // 若系统代理指向本机，禁用系统代理避免自环
        if system_proxy_points_to_loopback() {
            builder = builder.no_proxy();
            log::warn!(
                "[GlobalProxy] System proxy points to localhost, bypassing to avoid recursion"
            );
        } else {
            log::debug!("[GlobalProxy] Following system proxy (no explicit proxy configured)");
        }
    }

    builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

fn system_proxy_points_to_loopback() -> bool {
    const KEYS: [&str; 6] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];

    KEYS.iter()
        .filter_map(|key| env::var(key).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .any(|value| proxy_points_to_loopback(&value))
}

fn proxy_points_to_loopback(value: &str) -> bool {
    // 检查是否指向 CC Switch 自己的代理端口
    // 只有指向自己的代理才需要跳过，避免递归
    fn is_cc_switch_proxy_port(port: Option<u16>) -> bool {
        let cc_switch_port = get_proxy_port();
        port == Some(cc_switch_port)
    }

    if let Ok(parsed) = url::Url::parse(value) {
        if let Some(host) = parsed.host_str() {
            // 只有当主机是 loopback 且端口是 CC Switch 的端口时才返回 true
            return host_is_loopback(host) && is_cc_switch_proxy_port(parsed.port());
        }
        return false;
    }

    let with_scheme = format!("http://{value}");
    if let Ok(parsed) = url::Url::parse(&with_scheme) {
        if let Some(host) = parsed.host_str() {
            return host_is_loopback(host) && is_cc_switch_proxy_port(parsed.port());
        }
    }

    false
}

/// 隐藏 URL 中的敏感信息（用于日志）
pub fn mask_url(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        // 隐藏用户名和密码，保留 scheme、host 和端口
        let host = parsed.host_str().unwrap_or("?");
        match parsed.port() {
            Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
            None => format!("{}://{}", parsed.scheme(), host),
        }
    } else {
        // URL 解析失败，返回部分内容。截断点回退到最近的字符边界，
        // 避免在多字节 UTF-8 字符中间切割导致 panic。
        if url.len() > 20 {
            let cut = (0..=20)
                .rev()
                .find(|&i| url.is_char_boundary(i))
                .unwrap_or(0);
            format!("{}...", &url[..cut])
        } else {
            url.to_string()
        }
    }
}

/// 代理环境变量是进程级的：改它的测试要拿这把锁，并标记 `#[serial_test::serial]`
#[cfg(test)]
pub(crate) fn lock_proxy_env() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 代理相关测试的夹具
#[cfg(test)]
pub(crate) mod test_support {
    use super::{apply_proxy, get_current_proxy_url, lock_proxy_env};
    use crate::test_support::EnvVars;
    use std::sync::MutexGuard;

    const PROXY_KEYS: [&str; 6] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];
    const BYPASS_KEYS: [&str; 2] = ["NO_PROXY", "no_proxy"];

    /// 用环境变量模拟系统代理的来去：reqwest 优先读环境变量里的代理，其次才是系统设置
    ///
    /// Drop 时还原环境变量和全局代理配置。
    pub(crate) struct SystemProxyEnv {
        _lock: MutexGuard<'static, ()>,
        vars: Option<EnvVars>,
        previous_proxy_url: Option<String>,
    }

    impl SystemProxyEnv {
        /// 进入「没有系统代理」的状态
        pub(crate) fn enter() -> Self {
            let env = Self {
                _lock: lock_proxy_env(),
                vars: Some(
                    PROXY_KEYS
                        .iter()
                        .chain(BYPASS_KEYS.iter())
                        .fold(EnvVars::new(), |vars, key| vars.remove(key)),
                ),
                previous_proxy_url: get_current_proxy_url(),
            };
            env.set(None);
            env
        }

        /// 切换「系统代理」：`None` 表示代理已退出
        ///
        /// 没有代理时把所有地址放进 NO_PROXY：测试机上可能真开着系统代理，这样请求一定直连。
        pub(crate) fn set(&self, proxy: Option<&str>) {
            match proxy {
                Some(proxy) => {
                    // A missing bypass list lets Windows inherit the user's
                    // loopback exceptions, defeating the simulated proxy.
                    std::env::set_var("NO_PROXY", "unused.invalid");
                    std::env::set_var("HTTP_PROXY", proxy);
                }
                None => std::env::set_var("NO_PROXY", "0.0.0.0/0,::/0"),
            }
        }
    }

    impl Drop for SystemProxyEnv {
        fn drop(&mut self) {
            // 先还原环境变量再重建全局客户端，别把测试里的代理状态带出去
            drop(self.vars.take());
            let _ = apply_proxy(self.previous_proxy_url.as_deref());
        }
    }

    /// 起一个只回 200 的一次性本机 HTTP 服务（最多 4 个连接），返回它的地址
    pub(crate) fn spawn_ok_server() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(4) {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        format!("http://{addr}")
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::spawn_ok_server;
    use super::*;
    use crate::network_error::{classify_reqwest_error, NetworkErrorKind};

    #[test]
    fn aihub_route_policy_is_destination_scoped() {
        use OutboundRoute::{Direct, Explicit, System};
        let proxy = || "http://user:secret@127.0.0.1:1081".to_owned();
        for url in [
            "https://csmy.fun",
            "https://csmy.fun:443/v1/responses",
            "https://csmy.fun:23457/v1/sub2api/upload",
            "https://csmy.fun/api/v1/auth/login",
        ] {
            assert!(OutboundRoute::resolve(url, None, 7, false) == Direct);
            assert!(OutboundRoute::resolve(url, Some(" ".into()), 7, false) == Direct);
            assert!(OutboundRoute::resolve(url, None, 7, true) == System(7));
            for follow in [false, true] {
                let route = OutboundRoute::resolve(url, Some(proxy()), 7, follow);
                assert!(route == Explicit(proxy()));
                assert!(!route.label_zh().contains("secret"));
            }
        }
        for url in [
            "https://csmy.fun.invalid/v1",
            "https://dl.csmy.fun/",
            "https://other.example/",
            "http://csmy.fun/",
            "https://csmy.fun:444/",
            "https://user@csmy.fun/",
            "https://csmy.fun@untrusted.example/",
            "https://csmy.fun/#fragment",
            "invalid",
        ] {
            assert!(OutboundRoute::resolve(url, None, 7, false) == System(7));
            assert!(OutboundRoute::resolve(url, Some(proxy()), 7, false) == Explicit(proxy()));
        }
        for url in [
            "http://127.0.0.1:15721",
            "http://[::1]/",
            "http://localhost/",
        ] {
            assert!(OutboundRoute::resolve(url, Some(proxy()), 7, true) == Direct);
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn aihub_direct_skips_a_dead_system_proxy_but_respects_explicit_and_opt_in_routes() {
        let _home = crate::test_support::TestHome::new();
        let env = test_support::SystemProxyEnv::enter();
        let dead_proxy = "http://127.0.0.1:1";
        let local = spawn_ok_server();
        let target = "https://csmy.fun/v1/responses";
        env.set(Some(dead_proxy));
        apply_proxy(None).unwrap();
        // Select by the real destination. Send every probe to a loopback fixture
        // so this test cannot issue a model call or depend on public DNS.
        let timeout = Duration::from_secs(3);
        let (route, forward) = upstream_for_url(target).unwrap();
        assert!(route == OutboundRoute::Direct);
        for client in [
            forward,
            no_redirect_for_url(target).unwrap(),
            build_for_url(Client::builder(), target).unwrap(),
            platform_client_for_route(&route, timeout).unwrap(),
        ] {
            let response = client.get(&local).timeout(timeout).send().await.unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::OK);
        }
        // Use a new listening fixture to distinguish a refused proxy from an
        // exhausted server. A failed explicit proxy must not fall back to direct.
        let local = spawn_ok_server();
        crate::settings::mutate_settings(|s| s.aihub_follow_system_proxy = true).unwrap();
        let (opt_in, following) = upstream_for_url(target).unwrap();
        assert!(opt_in == OutboundRoute::System(generation()));
        let system = platform_client_for_route(&opt_in, timeout).unwrap();
        crate::settings::mutate_settings(|s| s.aihub_follow_system_proxy = false).unwrap();
        assert!(route_for_url(target) == OutboundRoute::Direct);
        let external = get_for_url("https://third-party.example/v1/responses");
        env.set(None);
        apply_proxy(Some(dead_proxy)).unwrap();
        let (manual_route, manual) = upstream_for_url(target).unwrap();
        assert_eq!(manual_route.proxy_url(), Some(dead_proxy));
        for client in [
            following,
            system,
            external,
            manual,
            platform_client_for_route(&manual_route, timeout).unwrap(),
        ] {
            let error = client
                .get(&local)
                .timeout(timeout)
                .send()
                .await
                .unwrap_err();
            assert!(error.is_connect());
            assert_eq!(classify_reqwest_error(&error), NetworkErrorKind::Refused);
        }
        apply_proxy(None).unwrap();
        let response = get_for_url(target)
            .get(local)
            .timeout(timeout)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
    }

    #[test]
    fn test_mask_url() {
        assert_eq!(mask_url("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(
            mask_url("http://user:pass@127.0.0.1:7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            mask_url("socks5://admin:secret@proxy.example.com:1080"),
            "socks5://proxy.example.com:1080"
        );
        // 无端口的 URL 不应显示 ":?"
        assert_eq!(
            mask_url("http://proxy.example.com"),
            "http://proxy.example.com"
        );
        assert_eq!(
            mask_url("https://user:pass@proxy.example.com"),
            "https://proxy.example.com"
        );
    }

    #[test]
    fn test_mask_url_does_not_panic_on_multibyte_boundary() {
        // 一个无法被 Url::parse 解析、且在字节 20 处正好切在多字节字符中间的字符串。
        // 回归 https://github.com/farion1231/cc-switch 的 mask_url 越界 panic。
        let bad = "这是一个无效的代理地址不能解析";
        assert!(bad.len() > 20 && !bad.is_char_boundary(20));
        let masked = mask_url(bad);
        assert!(masked.ends_with("..."));
    }

    #[test]
    fn test_is_loopback_url() {
        for url in [
            "http://localhost:11434",
            "http://LOCALHOST",
            "http://localhost./v1",
            "http://127.0.0.1:1234/v1",
            "http://127.1.2.3",
            "http://[::1]:8000",
            "http://[::ffff:127.0.0.1]:8000",
            "http://foo.localhost",
            "https://Api.LocalHost:8443/v1",
        ] {
            assert!(is_loopback_url(url), "{url} should be loopback");
        }
        for url in [
            "http://192.168.1.10:11434",
            "http://10.0.0.2",
            "https://example.com",
            "https://localhost.evil.com",
            "https://evillocalhost",
            "http://[::2]",
            "localhost:11434",
            "",
        ] {
            assert!(!is_loopback_url(url), "{url} should not be loopback");
        }
    }

    #[tokio::test]
    async fn test_loopback_target_bypasses_unreachable_proxy() {
        let url = spawn_ok_server();
        // 代理指向一个连不上的端口：经代理的客户端连本机服务也会失败（缺口本身）
        let proxied = build_client(Some("http://127.0.0.1:1")).unwrap();
        assert!(proxied
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_err());
        // 本机地址选到的直连客户端不受代理影响
        assert!(is_loopback_url(&url));
        let (route, client) = upstream_for_url(&url).unwrap();
        assert!(route == OutboundRoute::Direct);
        let resp = client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("direct client should reach the local server");
        assert_eq!(resp.status().as_u16(), 200);
    }

    #[test]
    fn test_build_client_direct() {
        let result = build_client(None);
        assert!(result.is_ok());
    }

    #[test]
    fn test_build_client_invalid_url() {
        // reqwest::Proxy::all 对某些无效 URL 不会立即报错
        // 使用明确无效的 scheme 来触发错误
        let result = build_client(Some("invalid-scheme://127.0.0.1:7890"));
        assert!(result.is_err(), "Should reject invalid proxy scheme");
    }

    #[test]
    #[serial_test::serial]
    fn test_proxy_points_to_loopback() {
        // 设置 CC Switch 代理端口为 15721（默认值）
        set_proxy_port(15721);

        // 只有指向 CC Switch 自己端口的 loopback 地址才返回 true
        assert!(proxy_points_to_loopback("http://127.0.0.1:15721"));
        assert!(proxy_points_to_loopback("socks5://localhost:15721"));
        assert!(proxy_points_to_loopback("127.0.0.1:15721"));

        // 其他 loopback 端口不应该被跳过（允许使用其他本地代理工具）
        assert!(!proxy_points_to_loopback("http://127.0.0.1:7890"));
        assert!(!proxy_points_to_loopback("socks5://localhost:1080"));

        // 非 loopback 地址不应该被跳过
        assert!(!proxy_points_to_loopback("http://192.168.1.10:7890"));
        assert!(!proxy_points_to_loopback("http://192.168.1.10:15721"));
    }

    #[test]
    #[serial_test::serial]
    fn test_system_proxy_points_to_loopback() {
        let _guard = lock_proxy_env();

        // 设置 CC Switch 代理端口
        set_proxy_port(15721);

        let keys = [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ];

        for key in &keys {
            std::env::remove_var(key);
        }

        // 指向 CC Switch 端口的代理应该被跳过
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:15721");
        assert!(system_proxy_points_to_loopback());

        // 指向其他端口的本地代理不应该被跳过
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:7890");
        assert!(!system_proxy_points_to_loopback());

        // 非 loopback 地址不应该被跳过
        std::env::set_var("HTTP_PROXY", "http://10.0.0.2:7890");
        assert!(!system_proxy_points_to_loopback());

        for key in &keys {
            std::env::remove_var(key);
        }
    }

    #[tokio::test]
    async fn test_no_redirect_for_url_reuses_keep_alive_connection() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = stream.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let resp =
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                        if stream.write_all(resp).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let url = format!("http://{addr}/ping");
        for _ in 0..10 {
            let body = no_redirect_for_url(&url)
                .unwrap()
                .get(&url)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            assert_eq!(body.as_ref(), b"ok");
        }
        server.abort();

        assert!(
            accepts.load(Ordering::SeqCst) <= 2,
            "cached no_redirect_for_url client should reuse keep-alive TCP connection"
        );
    }

    #[test]
    #[serial_test::serial]
    fn test_secondary_clients_lazy_init_and_invalidate_on_proxy_change() {
        // 先确保全局客户端处于直连态；辅助槽位应保持未构建
        apply_proxy(None).expect("reset proxy to direct");
        let gen_before = {
            let state = PROXY_STATE.read().unwrap();
            assert!(state.no_redirect.is_none());
            assert!(state.https_only.is_none());
            state.generation
        };

        // 首次调用按需构建对应槽位，不触碰另一个槽位
        let _ = no_redirect().expect("lazy build no_redirect");
        {
            let state = PROXY_STATE.read().unwrap();
            assert!(state.no_redirect.is_some());
            assert!(state.https_only.is_none());
        }

        let _ = https_only().expect("lazy build https_only");
        {
            let state = PROXY_STATE.read().unwrap();
            assert!(state.no_redirect.is_some());
            assert!(state.https_only.is_some());
        }

        // 无效代理 URL 不能破坏现有缓存与代理记录
        assert!(apply_proxy(Some("://bad-proxy")).is_err());
        {
            let state = PROXY_STATE.read().unwrap();
            assert_eq!(state.generation, gen_before);
            assert!(state.no_redirect.is_some());
            assert!(state.https_only.is_some());
        }

        // 切换有效代理后递增代际并清空辅助槽位，后续首次调用按新代理重建
        apply_proxy(Some("http://127.0.0.1:7890")).expect("apply valid proxy");
        {
            let state = PROXY_STATE.read().unwrap();
            assert_eq!(state.generation, gen_before.wrapping_add(1));
            assert_eq!(state.proxy_url.as_deref(), Some("http://127.0.0.1:7890"));
            assert!(state.no_redirect.is_none());
            assert!(state.https_only.is_none());
        }

        let _ = no_redirect().expect("rebuild no_redirect with new proxy");
        assert!(PROXY_STATE.read().unwrap().no_redirect.is_some());

        // 还原直连状态，避免影响同进程其他测试
        apply_proxy(None).expect("restore direct proxy");
    }

    /// 客户端在构建时读一次系统代理：之后代理退出，已构建的客户端还往代理端口连，新建的才直连
    #[tokio::test]
    #[serial_test::serial]
    async fn test_system_proxy_is_resolved_when_client_is_built() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();

        env.set(Some("http://127.0.0.1:1"));
        let while_proxy_running = build_client(None).expect("build client while proxy is running");
        let error = while_proxy_running
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect_err("client built with the proxy keeps tunneling to it");
        assert_eq!(classify_reqwest_error(&error), NetworkErrorKind::Refused);

        env.set(None);
        let after_proxy_quit = build_client(None).expect("build client after proxy quits");
        let response = after_proxy_quit
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("client built afterwards connects directly");
        assert_eq!(response.status().as_u16(), 200);
    }

    #[test]
    #[serial_test::serial]
    fn test_system_proxy_candidate_not_offered_for_explicit_proxy() {
        let _env = test_support::SystemProxyEnv::enter();
        apply_proxy(Some("http://127.0.0.1:1")).expect("apply explicit proxy");

        // 显式代理由用户管理：新建客户端只会得到同样的配置，没有候选可言
        assert!(system_proxy_candidate().is_none());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn clearing_proxy_uses_the_system_settings_at_commit_time() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();
        env.set(Some("http://127.0.0.1:1"));
        let before = generation();
        apply_proxy_after(None, |stored| {
            assert!(stored.is_none());
            assert_eq!(generation(), before);
            env.set(None);
            Ok(())
        })
        .unwrap();
        assert_eq!(generation(), before.wrapping_add(1));
        let response = get()
            .get(url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("a proxy disabled during the database write must not be used");
        assert_eq!(response.status().as_u16(), 200);
    }

    /// 候选客户端重试成功后替换全局客户端，之后所有调用方都不再经过期的代理
    #[tokio::test]
    #[serial_test::serial]
    async fn test_adopted_system_proxy_candidate_replaces_global_client() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();

        env.set(Some("http://127.0.0.1:1"));
        apply_proxy(None).expect("build global client while proxy is running");
        env.set(None);
        assert!(
            get()
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .is_err(),
            "global client still tunnels to the quit proxy"
        );

        let (candidate, seen) = system_proxy_candidate().expect("no explicit proxy");
        assert_eq!(
            candidate
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("candidate follows the current system proxy")
                .status()
                .as_u16(),
            200
        );

        // 新建之后全局代际已变（别的请求先替换了）：过期候选不覆盖新的全局客户端
        adopt_system_proxy_candidate(candidate.clone(), seen.wrapping_sub(1));
        assert_eq!(generation(), seen);
        assert!(get()
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_err());

        adopt_system_proxy_candidate(candidate, seen);
        assert_eq!(generation(), seen.wrapping_add(1));
        assert_eq!(
            get()
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("global client replaced by the candidate")
                .status()
                .as_u16(),
            200
        );
    }
}

pub fn is_proxy_enabled() -> bool {
    get_current_proxy_url().is_some()
}

pub(crate) fn range_client() -> Result<Client, String> {
    // Separate connections keep independent ranges off a single HTTP/2 stream pool.
    build_client_from(
        base_builder()
            .http1_only()
            .read_timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none()),
        get_current_proxy_url().as_deref(),
    )
}

pub(crate) fn platform_client_for_route(
    route: &OutboundRoute,
    timeout: Duration,
) -> Result<Client, String> {
    route.build(
        Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never()),
    )
}
