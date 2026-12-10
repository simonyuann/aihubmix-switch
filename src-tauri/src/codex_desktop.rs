//! Codex Desktop launcher and opt-in runtime language configuration.
//!
//! The shared locale runtime and scripts come from Codex Zh Launcher, commit
//! f693bb4. Its MIT license and attribution are included alongside the scripts.
//! This module never reads Codex credentials or modifies the installed app.

use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "macos", test))]
use std::path::Path;
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopStatus {
    pub installed: bool,
    pub running: bool,
    pub supported: bool,
    pub platform: String,
    pub message: String,
    pub executable_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchOutcome {
    pub status: String,
    pub locale: String,
    pub plugins: String,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
struct DebugTarget {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    url: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    websocket_url: Option<String>,
}

fn gate() -> &'static tokio::sync::Mutex<()> {
    static GATE: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn last_result() -> &'static Mutex<Option<LaunchOutcome>> {
    static LAST: OnceLock<Mutex<Option<LaunchOutcome>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(None))
}

pub(crate) fn outcome(status: &str, locale: &str, plugins: &str, message: &str) -> LaunchOutcome {
    LaunchOutcome {
        status: status.into(),
        locale: locale.into(),
        plugins: plugins.into(),
        message: message.into(),
    }
}

/// Request a quit once, and never launch another instance until the previous
/// one is actually gone. A visible window that refuses to close is not forced.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn prepare_restart<C, Q>(
    mut running: C,
    mut request_quit: Q,
    timeout: Duration,
    interval: Duration,
) -> Result<bool, String>
where
    C: FnMut() -> Result<bool, String>,
    Q: FnMut() -> Result<(), String>,
{
    if !running()? {
        return Ok(true);
    }
    request_quit()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if !running()? {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(
            interval.min(deadline.saturating_duration_since(std::time::Instant::now())),
        );
    }
}

#[cfg(target_os = "macos")]
fn install_candidates() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/Applications/ChatGPT.app"),
        PathBuf::from("/Applications/Codex.app"),
    ];
    let home = crate::config::get_home_dir();
    paths.push(home.join("Applications/ChatGPT.app"));
    paths.push(home.join("Applications/Codex.app"));
    paths
}

#[cfg(target_os = "macos")]
fn read_plist(bundle: &Path, field: &str) -> Option<String> {
    let output = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", field, "raw"])
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?;
    Some(value.trim().to_string())
}

#[cfg(target_os = "macos")]
fn valid_install(bundle: &Path) -> Option<PathBuf> {
    let bundle = bundle.canonicalize().ok()?;
    if read_plist(&bundle, "CFBundleIdentifier")?.as_str() != "com.openai.codex" {
        return None;
    }
    // The user-level Applications directory is writable. Never inject scripts
    // into an arbitrary bundle merely because it copied Codex's identifier.
    let valid_signature = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "-R=anchor apple generic and certificate leaf[subject.OU] = \"2DC432GLL2\" and identifier \"com.openai.codex\""])
        .arg(&bundle)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status().ok()?.success();
    if !valid_signature {
        return None;
    }
    let executable = read_plist(&bundle, "CFBundleExecutable")?;
    if executable.is_empty() || executable.contains('/') || executable == "." || executable == ".."
    {
        return None;
    }
    let exe = bundle.join("Contents/MacOS").join(executable);
    if !exe.is_file() {
        return None;
    }
    Some(bundle)
}

#[cfg(target_os = "macos")]
fn find_install() -> Option<PathBuf> {
    install_candidates()
        .into_iter()
        .find_map(|path| valid_install(&path))
}

/// Locate the CLI belonging to the same verified Desktop bundle.
#[cfg(target_os = "macos")]
pub(crate) fn detected_codex_cli(
    _executable_path: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    Ok(find_install()
        .map(|bundle| bundle.join("Contents/Resources/codex-cli/bin/codex"))
        .filter(|candidate| candidate.is_file()))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn detected_codex_cli(executable_path: Option<&str>) -> Result<Option<PathBuf>, String> {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        crate::codex_desktop_platform::detected_codex_cli(executable_path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = executable_path;
        Ok(None)
    }
}

#[cfg(target_os = "macos")]
fn executable(bundle: &Path) -> Option<PathBuf> {
    let name = read_plist(bundle, "CFBundleExecutable")?;
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return None;
    }
    Some(bundle.join("Contents/MacOS").join(name))
}

#[cfg(target_os = "macos")]
fn running_processes(bundle: &Path) -> Result<Vec<u32>, String> {
    let exe = executable(bundle).ok_or("无法确认 Codex 程序路径")?;
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "uid=,pid=,comm="])
        .output()
        .map_err(|_| "无法检查 Codex 运行状态")?;
    if !output.status.success() {
        return Err("无法检查 Codex 运行状态".into());
    }
    let exe = exe.to_string_lossy();
    // Never request another logged-in user's application to close.
    let current_uid = unsafe { libc::geteuid() };
    let mut found = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let line = line.trim();
        let Some((uid, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if uid.parse::<u32>().ok() != Some(current_uid) {
            continue;
        }
        let line = rest.trim_start();
        let Some((pid, command)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if command.trim() == exe {
            if let Ok(pid) = pid.parse() {
                found.push(pid);
            }
        }
    }
    Ok(found)
}

#[cfg(target_os = "macos")]
fn any_known_install_running() -> Result<bool, String> {
    // Check both supported bundle names/locations. A different installed
    // Codex bundle may already be running even when the first discovered
    // candidate is idle. Never start a second instance in that situation.
    for bundle in install_candidates()
        .into_iter()
        .filter_map(|p| p.canonicalize().ok())
    {
        if read_plist(&bundle, "CFBundleIdentifier").as_deref() != Some("com.openai.codex") {
            continue;
        }
        if !running_processes(&bundle)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
fn request_macos_quit() -> Result<(), String> {
    use objc2_app_kit_03::NSRunningApplication;
    let mut seen = std::collections::HashSet::new();
    for bundle in install_candidates()
        .into_iter()
        .filter_map(|p| p.canonicalize().ok())
    {
        if read_plist(&bundle, "CFBundleIdentifier").as_deref() != Some("com.openai.codex") {
            continue;
        }
        let pids = running_processes(&bundle)?;
        if pids.is_empty() {
            continue;
        }
        // Do not send a quit request to an untrusted lookalike application.
        valid_install(&bundle).ok_or("无法确认正在运行的 Codex 来源，请手动退出后重试")?;
        for pid in pids {
            if seen.insert(pid) {
                if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(
                    pid as libc::pid_t,
                ) {
                    let _ = app.terminate();
                }
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn select_codex_desktop_installation(
    state: tauri::State<'_, crate::store::AppState>,
    executable_path: Option<String>,
) -> Result<serde_json::Value, String> {
    let _gate = gate().lock().await;
    refresh_desktop_model_catalog(&state, executable_path).await?;
    Ok(match crate::codex_config::current_desktop_context() {
        Some((model, window)) => serde_json::json!({"model":model,"contextWindow":window}),
        None => serde_json::json!({}),
    })
}

async fn refresh_desktop_model_catalog(
    state: &crate::store::AppState,
    executable_path: Option<String>,
) -> Result<(), String> {
    let cli = tokio::task::spawn_blocking(move || {
        let cli = detected_codex_cli(executable_path.as_deref())?;
        if let Some(cli) = &cli {
            crate::codex_config::check_codex_desktop_model_catalog(cli).map_err(|_| {
                "无法读取所选 Codex 的模型目录，请更新完整解压包后重试。".to_string()
            })?;
        }
        Ok::<_, String>(cli.map(|path| path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|_| "无法读取 Codex 模型目录".to_string())??;
    refresh_desktop_model_catalog_from_cli(state, cli).await
}

pub(crate) async fn refresh_desktop_model_catalog_from_cli(
    state: &crate::store::AppState,
    cli: Option<String>,
) -> Result<(), String> {
    use crate::app_config::AppType;
    let _guard = crate::mode::controller::lock_settled(state, &AppType::Codex)
        .await
        .map_err(|error| error.to_string())?;
    let previous = crate::settings::get_settings().codex_desktop_cli_path;
    if cli != previous {
        crate::settings::mutate_settings(|settings| settings.codex_desktop_cli_path = cli)
            .map_err(|_| "无法保存 Codex 程序位置".to_string())?;
    }
    crate::codex_config::clear_codex_bundled_models_cache();
    let result = if crate::mode::current::is_proxy(&AppType::Codex) {
        crate::mode::controller::refresh_codex_catalog_locked(state).await
    } else {
        let state = state.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(provider) =
                crate::mode::current::provider_in_use(&state.db, &AppType::Codex)?
            {
                crate::services::provider::write_live_for_state(
                    &state,
                    &AppType::Codex,
                    &provider,
                )?;
            }
            Ok::<_, crate::error::AppError>(())
        })
        .await
        .map_err(|_| "无法更新 Codex 模型目录".to_string())
        .and_then(|result| result.map_err(|_| "无法更新 Codex 模型目录".to_string()))
    };
    if result.is_err() {
        crate::settings::mutate_settings(|settings| settings.codex_desktop_cli_path = previous)
            .map_err(|_| "无法恢复 Codex 程序位置".to_string())?;
        crate::codex_config::clear_codex_bundled_models_cache();
    }
    result
}

#[tauri::command]
pub async fn codex_desktop_status(
    executable_path: Option<String>,
) -> Result<DesktopStatus, String> {
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let platform = std::env::consts::OS.to_string();
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = &executable_path;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    return tokio::task::spawn_blocking(move || {
        crate::codex_desktop_platform::status(executable_path.as_deref())
    })
    .await
    .map_err(|_| "无法检查 Codex Desktop".to_string())?;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    return Ok(DesktopStatus {
        installed: false,
        running: false,
        supported: false,
        platform,
        message: "当前平台的 Codex 增强启动尚未完成验证".into(),
        executable_path: String::new(),
    });
    #[cfg(target_os = "macos")]
    {
        let Some(bundle) = find_install() else {
            return Ok(DesktopStatus {
                installed: false,
                running: false,
                supported: true,
                platform,
                message: "未找到受信任的 Codex Desktop，请检查安装来源".into(),
                executable_path: String::new(),
            });
        };
        let _ = bundle;
        let running = any_known_install_running()?;
        let message = if running {
            "Codex 正在运行；增强功能需要从 AIHubMix Switch 启动"
        } else {
            "已检测到 Codex Desktop"
        };
        Ok(DesktopStatus {
            installed: true,
            running,
            supported: true,
            platform,
            message: message.into(),
            executable_path: bundle.to_string_lossy().into_owned(),
        })
    }
}

/// Keep both reservations open until their port numbers are known to be distinct.
pub(crate) fn desktop_debug_ports(
    language: &str,
    public_plugins: bool,
) -> Result<(Option<u16>, Option<u16>), String> {
    if language == "system" && !public_plugins {
        return Ok((None, None));
    }
    let bind = || {
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .map_err(|_| "无法分配本地调试端口".to_string())
    };
    let port = |listener: &std::net::TcpListener| {
        listener
            .local_addr()
            .map(|addr| addr.port())
            .map_err(|_| "无法分配本地调试端口".to_string())
    };
    let renderer = bind()?;
    let inspector = if language == "zh-CN" {
        Some(port(&bind()?)?)
    } else {
        None
    };
    Ok((Some(port(&renderer)?), inspector))
}

#[cfg(target_os = "macos")]
fn codex_home_env_argument(home: &Path) -> std::ffi::OsString {
    let mut value = std::ffi::OsString::from("CODEX_HOME=");
    value.push(home.as_os_str());
    value
}

fn allowed_ws_url(url: &str, expected_port: u16) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "ws"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port() == Some(expected_port)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
}

fn select_targets(targets: &[DebugTarget], port: u16, kind: &str) -> Vec<String> {
    let mut eligible: Vec<_> = targets
        .iter()
        .filter(|t| {
            if kind == "page" {
                matches!(t.kind.as_str(), "page" | "iframe" | "webview")
                    && (t.url.starts_with("app://-/") || t.url.starts_with("app://codex/"))
            } else {
                t.kind == "node"
            }
        })
        .filter_map(|t| {
            let url = t.websocket_url.as_ref()?;
            allowed_ws_url(url, port).then_some((t.kind != "page", url))
        })
        .collect();
    // Prefer the desktop's main page when Electron also advertises its frames.
    eligible.sort_by_key(|(child, _)| *child);
    eligible.into_iter().map(|(_, url)| url.clone()).collect()
}

fn renderer_ready(value: &serde_json::Value) -> bool {
    value
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v["ready"].as_bool())
        == Some(true)
}

#[cfg(target_os = "macos")]
fn listener_owned_by(port: u16, pid: u32) -> bool {
    // Fail closed on an occupied/hijacked port; never send scripts to an
    // unverified local service. The debug listener must belong to our app's
    // main process and bind loopback, not a public interface.
    let output = std::process::Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            &format!("-iTCP:{port}"),
            "-sTCP:LISTEN",
        ])
        .output();
    let Ok(output) = output else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    output.status.success()
        && text
            .lines()
            .skip(1)
            .any(|line| line.contains(&format!("127.0.0.1:{port} ")))
        && !text.contains(&format!("*:{port} "))
}

#[cfg(not(target_os = "macos"))]
fn listener_owned_by(port: u16, pid: u32) -> bool {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        crate::codex_desktop_platform::listener_owned_by(port, pid)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (port, pid);
        false
    }
}

async fn wait_target(
    client: &reqwest::Client,
    port: u16,
    pid: u32,
    kind: &str,
    require_bridge: bool,
) -> Result<String, String> {
    let find = async {
        loop {
            if listener_owned_by_async(port, pid).await {
                let request = client
                    .get(format!("http://127.0.0.1:{port}/json/list"))
                    .send()
                    .await;
                if let Ok(response) = request {
                    if response.status().is_success() {
                        if let Ok(targets) = response.json::<Vec<DebugTarget>>().await {
                            for url in select_targets(&targets, port, kind) {
                                if kind != "page" {
                                    return Ok(url);
                                }
                                if let Ok(mut cdp) = CdpClient::connect(&url, port).await {
                                    let probe = if require_bridge {
                                        r#"JSON.stringify({ready:!!(window.electronBridge && typeof window.electronBridge.sendMessageFromView === 'function') && (!!document.querySelector('#root') || (document.body && (document.body.innerText || '').length >= 40))})"#
                                    } else {
                                        r#"JSON.stringify({ready:!!document.querySelector('#root') || !!(document.body && (document.body.innerText || '').length >= 40)})"#
                                    };
                                    if let Ok(value) = cdp.evaluate(probe, false).await {
                                        if renderer_ready(&value) {
                                            return Ok(url);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), find)
        .await
        .unwrap_or_else(|_| Err("无法安全连接 Codex 的本地增强接口；请检查版本后重试".into()))
}

async fn listener_owned_by_async(port: u16, pid: u32) -> bool {
    match tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || listener_owned_by(port, pid)),
    )
    .await
    {
        Ok(Ok(owned)) => owned,
        _ => false,
    }
}

struct CdpClient {
    socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    next_id: u64,
}
impl CdpClient {
    async fn connect(url: &str, port: u16) -> Result<Self, String> {
        if !allowed_ws_url(url, port) {
            return Err("Codex 增强接口地址不安全".into());
        }
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(5),
            tokio_tungstenite::connect_async(url),
        )
        .await
        .map_err(|_| "连接 Codex 增强接口超时")?
        .map_err(|_| "无法连接 Codex 增强接口")?;
        Ok(Self { socket, next_id: 0 })
    }
    async fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use futures::{SinkExt, StreamExt};
        self.next_id += 1;
        let id = self.next_id;
        let request = serde_json::json!({"id":id,"method":method,"params":params}).to_string();
        self.socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                request.into(),
            ))
            .await
            .map_err(|_| "Codex 增强接口发送失败")?;
        let response = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(message) = self.socket.next().await {
                let message = message.map_err(|_| ())?;
                if let tokio_tungstenite::tungstenite::Message::Text(text) = message {
                    let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| ())?;
                    if value.get("id").and_then(|v| v.as_u64()) == Some(id) {
                        return Ok(value);
                    }
                }
            }
            Err(())
        })
        .await
        .map_err(|_| "Codex 增强接口响应超时")?
        .map_err(|_| "Codex 增强接口响应失败")?;
        if response.get("error").is_some() {
            return Err("Codex 版本不支持所需的增强接口".into());
        }
        Ok(response.get("result").cloned().unwrap_or_default())
    }
    async fn evaluate(
        &mut self,
        expression: &str,
        wait: bool,
    ) -> Result<serde_json::Value, String> {
        let response = self.call("Runtime.evaluate", serde_json::json!({"expression":expression,"awaitPromise":wait,"returnByValue":true,"userGesture":true})).await?;
        if response.get("exceptionDetails").is_some() {
            return Err("Codex 版本不支持所需的语言设置接口".into());
        }
        Ok(response
            .pointer("/result/value")
            .cloned()
            .unwrap_or_default())
    }
}

/// CDP registers new-document scripts on the debugging session, not on the
/// browser permanently. Keep the session alive while Codex remains open so
/// reloads and new renderer documents do not silently lose the enhancement.
/// Incoming events are discarded immediately; their contents are never logged.
fn retain_registered_script_session(mut cdp: CdpClient) {
    tokio::spawn(async move {
        use futures::StreamExt;
        while let Some(Ok(message)) = cdp.socket.next().await {
            if matches!(message, tokio_tungstenite::tungstenite::Message::Close(_)) {
                break;
            }
        }
    });
}

fn script_status(value: &serde_json::Value) -> bool {
    value
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(str::to_owned))
        .as_deref()
        == Some("ok")
}

fn menu_script(platform: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(include_str!("../resources/codex_zh/menu-translations.json"))
            .map_err(|_| "语言资源无效")?;
    let mut translations = value
        .get("common")
        .and_then(|x| x.as_object())
        .cloned()
        .ok_or("语言资源无效")?;
    for (key, value) in value
        .get(if platform == "macos" {
            "macos"
        } else {
            "windows"
        })
        .and_then(|x| x.as_object())
        .ok_or("语言资源无效")?
    {
        translations.insert(key.clone(), value.clone());
    }
    Ok(include_str!("../resources/codex_zh/menu-script.js")
        .replace(
            "__TRANSLATIONS_JSON__",
            &serde_json::Value::Object(translations).to_string(),
        )
        .replace(
            "__PLATFORM_JSON__",
            &serde_json::to_string(platform).map_err(|_| "语言资源无效")?,
        ))
}

// The current desktop reads this preference before creating its first window.
fn desktop_language_patch(language: &str) -> Option<crate::live::patch::toml::TomlPatch> {
    use crate::live::patch::{toml::TomlPatch, KeyPath};
    matches!(language, "zh-CN" | "en-US").then(|| TomlPatch {
        set: vec![(
            KeyPath::new(&["desktop", "localeOverride"]),
            toml_edit::value(language),
        )],
        ..TomlPatch::default()
    })
}

pub(crate) async fn prepare_language_preference(
    db: std::sync::Arc<crate::database::Database>,
    language: &str,
) {
    use crate::live::engine::LiveFile;
    use crate::mode::{
        operation::{AppWrite, FileChange},
        state::{op, PendingTarget},
    };
    let Some(patch) = desktop_language_patch(language) else {
        return;
    };
    let result = tokio::task::spawn_blocking(move || {
        AppWrite::begin(&db, "codex")?.run(
            op::APPLY,
            &[FileChange {
                file: LiveFile::private(crate::codex_config::get_codex_config_path()),
                patch: &patch,
            }],
            PendingTarget::default(),
        )
    })
    .await;
    if !matches!(result, Ok(Ok(_))) {
        log::debug!("Codex startup language preference unavailable");
    }
}

async fn desktop_page_has_locale(
    client: &reqwest::Client,
    port: u16,
    pid: u32,
    language: &str,
    verify: &str,
) -> Result<bool, String> {
    // A locale change can replace the page. Each probe must prove ownership
    // again and read visible labels from the current renderer.
    let target = wait_target(client, port, pid, "page", false).await?;
    let mut cdp = CdpClient::connect(&target, port).await?;
    if language == "zh-CN"
        && cdp
            .evaluate(
                include_str!("../resources/codex_zh/verify-desktop-login.js"),
                false,
            )
            .await?
            .as_bool()
            == Some(true)
    {
        return Ok(true);
    }
    Ok(script_status(&cdp.evaluate(verify, true).await?))
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
async fn retry_desktop_locale_probe<F, Fut>(budget: Duration, mut probe: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(budget, async {
        while !probe().await {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .is_ok()
}

async fn verify_desktop_locale(
    client: &reqwest::Client,
    port: u16,
    pid: u32,
    language: &str,
) -> bool {
    // Verify the post-reload window even if the settings bridge is between sessions.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let verify = include_str!("../resources/codex_zh/verify-locale.js").replace(
        "__LOCALE_JSON__",
        &serde_json::Value::String(language.into()).to_string(),
    );
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        let probe = || async {
            desktop_page_has_locale(client, port, pid, language, &verify)
                .await
                .unwrap_or(false)
        };
        retry_desktop_locale_probe(Duration::from_secs(40), probe).await
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        desktop_page_has_locale(client, port, pid, language, &verify)
            .await
            .unwrap_or(false)
    }
}

fn run_codex_zncn_runtime(
    language: &str,
    desktop: impl FnMut(String, String) -> &'static str + 'static,
) -> Result<bool, String> {
    use rquickjs::{
        function::{Func, MutFn},
        Context, Function, Runtime,
    };

    let js = Runtime::new().map_err(|_| "无法初始化 Codex 汉化流程")?;
    js.set_memory_limit(16 * 1024 * 1024);
    let context = Context::full(&js).map_err(|_| "无法初始化 Codex 汉化流程")?;
    let bootstrap = format!(
            "if (location.protocol === 'app:' && ['-', 'codex'].includes(location.hostname)) {{\n{};\n{};\n{}\n}}",
            include_str!("../resources/codex_zh/linux-statsig-hook.js"),
            include_str!("../resources/codex_zh/i18n-bootstrap.js"),
            include_str!("../resources/codex_zh/balance-error.js"),
        );
    let locale_literal = serde_json::Value::String(language.into()).to_string();
    let original = include_str!("../resources/codex_zh/upstream-locale-script.js")
        .replace("__LOCALE_JSON__", &locale_literal);
    let compatibility = include_str!("../resources/codex_zh/locale-script.js")
        .replace("__LOCALE_JSON__", &locale_literal);
    context
        .with(|ctx| {
            let localize: Function =
                ctx.eval(include_str!("../resources/codex_zh/launcher-runtime.js"))?;
            localize.call((
                language,
                bootstrap,
                original,
                compatibility,
                Func::from(MutFn::new(desktop)),
            ))
        })
        .map_err(|_| "Codex 汉化流程执行失败".to_string())
}

async fn run_codex_zncn(
    client: reqwest::Client,
    port: u16,
    pid: u32,
    language: &str,
    renderer: CdpClient,
) -> Result<bool, String> {
    let requested_language = language.to_owned();
    let language = requested_language.clone();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut renderer = Some(renderer);
        let mut registered = false;
        let desktop = move |action: String, script: String| -> &'static str {
            runtime.block_on(async {
                match action.as_str() {
                    "register" => {
                        let Some(cdp) = renderer.as_mut() else {
                            return "unavailable";
                        };
                        registered = cdp
                            .call(
                                "Page.addScriptToEvaluateOnNewDocument",
                                serde_json::json!({ "source": script }),
                            )
                            .await
                            .is_ok();
                        if registered {
                            "ok"
                        } else {
                            "unavailable"
                        }
                    }
                    "evaluate" => {
                        let Some(cdp) = renderer.as_mut() else {
                            return "unavailable";
                        };
                        match cdp.evaluate(&script, true).await {
                            Ok(value) if script_status(&value) => "ok",
                            Ok(_) => "partial",
                            Err(_) => "unavailable",
                        }
                    }
                    "verify" => {
                        if let Some(cdp) = renderer.take().filter(|_| registered) {
                            retain_registered_script_session(cdp);
                        }
                        if verify_desktop_locale(&client, port, pid, &language).await {
                            "ok"
                        } else {
                            "partial"
                        }
                    }
                    _ => "unavailable",
                }
            })
        };
        run_codex_zncn_runtime(&requested_language, desktop)
    })
    .await
    .map_err(|_| "Codex 汉化任务未完成".to_string())?
}

async fn apply_locale_inner(
    port: u16,
    inspector: Option<u16>,
    pid: u32,
    language: &str,
    platform: &str,
) -> Result<bool, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法建立增强连接")?;
    let target = wait_startup_renderer(&client, port, pid).await?;
    let renderer = CdpClient::connect(&target, port).await?;
    let locale = run_codex_zncn(client.clone(), port, pid, language, renderer);
    let Some(inspector) = inspector else {
        return locale.await;
    };
    // As in codex_zncn, the optional native menu and the window language are
    // applied independently. The menu does not determine the window result.
    let menu = async {
        let target = wait_target(&client, inspector, pid, "node", false).await?;
        let mut node = CdpClient::connect(&target, inspector).await?;
        node.evaluate(&menu_script(platform)?, false).await
    };
    let (locale, menu) = tokio::join!(locale, menu);
    if !menu.as_ref().is_ok_and(script_status) {
        log::debug!("Codex native menu translation was not confirmed");
    }
    locale
}

async fn close_node_inspector(port: u16, pid: u32) {
    if !listener_owned_by_async(port, pid).await {
        return;
    }
    let close = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ())?;
        let target = wait_target(&client, port, pid, "node", false)
            .await
            .map_err(|_| ())?;
        let mut node = CdpClient::connect(&target, port).await.map_err(|_| ())?;
        // Closing the inspector may close the connection before CDP can reply.
        let _ = node
            .evaluate("process.getBuiltinModule('inspector').close()", false)
            .await;
        Ok::<(), ()>(())
    };
    let _ = tokio::time::timeout(Duration::from_secs(4), close).await;
}

async fn apply_locale(
    port: u16,
    inspector: Option<u16>,
    pid: u32,
    language: &str,
    platform: &str,
) -> Result<bool, String> {
    let result = apply_locale_inner(port, inspector, pid, language, platform).await;
    if let Some(inspector) = inspector {
        close_node_inspector(inspector, pid).await;
    }
    result
}

async fn wait_startup_renderer(
    client: &reqwest::Client,
    port: u16,
    pid: u32,
) -> Result<String, String> {
    // On Linux an extension worker sometimes starts well before the desktop.
    let attempts = if cfg!(target_os = "linux") { 4 } else { 1 };
    let mut result = wait_target(client, port, pid, "page", true).await;
    for _ in 1..attempts {
        if result.is_ok() {
            break;
        }
        result = wait_target(client, port, pid, "page", true).await;
    }
    result
}

async fn install_renderer_bootstrap(port: u16, pid: u32, source: &str) -> Result<bool, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法建立增强连接")?;
    let target = wait_startup_renderer(&client, port, pid).await?;
    let mut cdp = CdpClient::connect(&target, port).await?;
    cdp.call(
        "Page.addScriptToEvaluateOnNewDocument",
        serde_json::json!({"source": source}),
    )
    .await?;
    let installed = script_status(&cdp.evaluate(source, true).await?);
    if installed {
        retain_registered_script_session(cdp);
    }
    Ok(installed)
}

pub(crate) async fn apply_desktop_enhancements(
    renderer: Option<u16>,
    inspector: Option<u16>,
    pid: u32,
    language: &str,
    platform: &str,
    public_plugins_script: Option<&str>,
) -> (Result<bool, String>, bool) {
    let Some(port) = renderer else {
        return (Ok(false), false);
    };
    let locale = async {
        if language == "system" {
            return Ok(false);
        }
        apply_locale(port, inspector, pid, language, platform).await
    };
    let public_plugins = async {
        let Some(script) = public_plugins_script else {
            return false;
        };
        install_renderer_bootstrap(port, pid, script)
            .await
            .unwrap_or(false)
    };
    tokio::join!(locale, public_plugins)
}

pub(crate) fn desktop_plugin_status(enabled: bool, adapter_loaded: bool) -> &'static str {
    match (enabled, adapter_loaded) {
        (true, true) => "configured",
        (true, false) => "not_confirmed",
        (false, _) => "not_requested",
    }
}

#[cfg(target_os = "macos")]
async fn launch_macos(
    db: std::sync::Arc<crate::database::Database>,
    language: &str,
    plugins: bool,
) -> Result<LaunchOutcome, String> {
    let Some(bundle) = find_install() else {
        return Ok(outcome(
            "not_installed",
            "not_requested",
            "not_supported",
            "未找到受信任的 Codex Desktop，请检查安装来源。",
        ));
    };
    let plugin_path = if plugins && crate::commands::codex_market::needs_private_runtime().await? {
        Some(crate::codex_plugin_runtime::launch_path(
            &bundle.join("Contents/Resources/cua_node/bin/node"),
        )?)
    } else {
        None
    };
    let stopped = tokio::task::spawn_blocking(|| {
        prepare_restart(
            any_known_install_running,
            request_macos_quit,
            Duration::from_secs(20),
            Duration::from_millis(250),
        )
    })
    .await
    .map_err(|_| "无法检查 Codex 退出状态".to_string())?;
    if !matches!(stopped, Ok(true)) {
        return Ok(outcome(
            "already_running",
            "not_requested",
            "not_confirmed",
            "未能自动退出 Codex，请保存工作并手动退出后重试。",
        ));
    }
    prepare_language_preference(db, language).await;
    let public_plugins =
        crate::commands::codex_market::desktop_public_plugins_script(plugins).await;
    let (renderer, inspector) = desktop_debug_ports(language, public_plugins.is_some())?;
    let mut command = std::process::Command::new("/usr/bin/open");
    // The marketplace installer and provider switcher both use this exact
    // Codex home. LaunchServices does not necessarily inherit our process
    // environment, so pass it explicitly to this child application only.
    let codex_home = codex_home_env_argument(&crate::codex_config::get_codex_config_dir());
    command.arg("-n").arg("--env").arg(codex_home);
    if let Some(path) = plugin_path {
        let mut value = std::ffi::OsString::from("PATH=");
        value.push(path);
        command.arg("--env").arg(value);
    }
    command.arg(&bundle);
    if let Some(renderer) = renderer {
        command
            .arg("--args")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!("--remote-debugging-port={renderer}"));
        if let Some(inspector) = inspector {
            command.arg(format!("--inspect=127.0.0.1:{inspector}"));
        }
        if language != "system" {
            command.arg(format!("--lang={language}"));
        }
    }
    let status = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|_| "无法启动 Codex")?;
    if !status.success() {
        return Err("无法启动 Codex，请检查安装是否完整".into());
    }
    let mut pid = None;
    for _ in 0..100 {
        if let Some(found) = running_processes(&bundle)?.first().copied() {
            pid = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let Some(pid) = pid else {
        return Ok(outcome(
            "partial",
            "not_confirmed",
            "not_confirmed",
            if renderer.is_some() {
                "已请求启动 Codex，但无法确认进程或关闭调试接口；请检查桌面。其他本机进程可能访问该接口，退出 Codex 后关闭。"
            } else {
                "已请求启动 Codex，但无法确认进程；请检查桌面。"
            },
        ));
    };
    let (locale_result, plugins_loaded) = apply_desktop_enhancements(
        renderer,
        inspector,
        pid,
        language,
        "macos",
        public_plugins.as_deref(),
    )
    .await;
    let locale = if language == "system" {
        "not_requested"
    } else if locale_result.unwrap_or(false) {
        "applied"
    } else {
        "not_confirmed"
    };
    let partial = locale == "not_confirmed";
    let message = if partial {
        "Codex 已启动，界面语言尚未确认。本机其他进程可能访问增强调试接口，退出 Codex 后关闭。"
    } else if locale == "applied" {
        "Codex 已启动并确认语言设置。本机其他进程可能访问增强调试接口，退出 Codex 后关闭。"
    } else {
        "Codex 已启动。"
    };
    Ok(outcome(
        if partial { "partial" } else { "started" },
        locale,
        desktop_plugin_status(plugins, plugins_loaded),
        message,
    ))
}

pub(crate) const COMPUTER_USE_PLUGIN_LINK: &str = "codex://plugins/computer-use@openai-bundled";

#[tauri::command]
pub async fn open_codex_computer_use(executable_path: Option<String>) -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    let _ = &executable_path;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let _guard = gate()
            .try_lock()
            .map_err(|_| "Codex 正在启动或复制，请稍候。")?;
        tokio::task::spawn_blocking(move || {
            #[cfg(target_os = "windows")]
            {
                crate::codex_desktop_platform::open_computer_use(executable_path.as_deref())
            }
            #[cfg(target_os = "macos")]
            {
                let bundle =
                    find_install().ok_or("未找到 Codex Desktop，请在设置中确认程序位置。")?;
                let home = codex_home_env_argument(&crate::codex_config::get_codex_config_dir());
                let status = std::process::Command::new("/usr/bin/open")
                    .arg("-a")
                    .arg(bundle)
                    .arg("--env")
                    .arg(home)
                    .args(["-u", COMPUTER_USE_PLUGIN_LINK])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map_err(|_| "无法打开 Codex 的 Computer Use 页面。")?;
                if status.success() {
                    Ok(())
                } else {
                    Err("无法打开 Codex 的 Computer Use 页面。".into())
                }
            }
        })
        .await
        .map_err(|_| "无法打开 Codex 的 Computer Use 页面。".to_string())?
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Err("当前系统不支持 Codex 的 Computer Use 桌面插件。".into())
}

#[tauri::command]
pub async fn copy_codex_desktop_installation(
    executable_path: Option<String>,
    destination: String,
) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let _guard = gate()
            .try_lock()
            .map_err(|_| "Codex 正在启动或复制，请稍候。")?;
        tokio::task::spawn_blocking(move || {
            crate::codex_desktop_platform::copy_installation(
                executable_path.as_deref(),
                &destination,
            )
        })
        .await
        .map_err(|_| "Codex 程序复制未完成".to_string())?
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (executable_path, destination);
        Err("当前平台不支持此 Codex 程序复制功能。".into())
    }
}

#[tauri::command]
pub async fn launch_codex_desktop(
    state: tauri::State<'_, crate::store::AppState>,
    language: String,
    plugins: bool,
    executable_path: Option<String>,
) -> Result<LaunchOutcome, String> {
    let _guard = gate()
        .try_lock()
        .map_err(|_| "Codex 正在启动或复制，请稍候。")?;
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = &executable_path;
    if !matches!(language.as_str(), "system" | "zh-CN" | "en-US") {
        return Err("不支持的语言设置".into());
    }
    #[cfg(target_os = "windows")]
    {
        refresh_desktop_model_catalog(&state, executable_path.clone()).await?;
        crate::mode::controller::attach_codex_upload_route(&state).await?;
    }
    #[cfg(target_os = "macos")]
    let result = launch_macos(state.db.clone(), &language, plugins).await?;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let result = crate::codex_desktop_platform::launch(
        state.db.clone(),
        &language,
        plugins,
        executable_path.as_deref(),
    )
    .await?;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let result = {
        let _ = plugins;
        outcome(
            "unsupported",
            "not_requested",
            "not_supported",
            "当前平台的 Codex 增强启动尚未完成验证。",
        )
    };
    *last_result().lock().map_err(|_| "无法更新启动状态")? = Some(result.clone());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn desktop_locale_rechecks_a_reloaded_page_and_bounds_unconfirmed_results() {
        use std::cell::Cell;
        let attempts = Cell::new(0);
        let applied = retry_desktop_locale_probe(Duration::from_secs(2), || async {
            attempts.set(attempts.get() + 1);
            attempts.get() == 3
        })
        .await;
        assert!(applied);
        assert_eq!(attempts.get(), 3);
        assert!(!retry_desktop_locale_probe(Duration::from_secs(1), || async { false }).await);
        assert!(
            !retry_desktop_locale_probe(Duration::from_secs(1), std::future::pending::<bool>).await
        );
    }

    #[test]
    fn debug_ports_match_the_language_request() {
        assert_eq!(desktop_debug_ports("system", false).unwrap(), (None, None));
        assert!(matches!(
            desktop_debug_ports("system", true).unwrap(),
            (Some(_), None)
        ));
        assert!(matches!(
            desktop_debug_ports("en-US", false).unwrap(),
            (Some(_), None)
        ));
        let (Some(renderer), Some(menu)) = desktop_debug_ports("zh-CN", true).unwrap() else {
            panic!("Chinese renderer and menu each need a loopback port");
        };
        assert_ne!(renderer, menu);
    }

    #[test]
    fn startup_language_is_available_before_rendering_and_preserves_other_settings() {
        use crate::live::patch::LivePatch;
        let before = b"# retained\n[desktop]\ncontrast = true\nlocaleOverride = \"en-US\" # mine\n";
        let path = Path::new("config.toml");
        let patch = desktop_language_patch("zh-CN").unwrap();
        let written = patch.apply(path, Some(before)).unwrap();
        let text = std::str::from_utf8(&written).unwrap();
        assert!(text.contains("localeOverride = \"zh-CN\" # mine"));
        assert!(text.contains("# retained\n[desktop]\ncontrast = true"));
        assert_eq!(patch.apply(path, Some(&written)).unwrap(), written);
        assert!(desktop_language_patch("system").is_none());
        assert!(patch.apply(path, Some(b"[broken")).is_err());
    }

    #[test]
    fn restart_does_not_request_quit_when_already_stopped() {
        let mut quits = 0;
        let result = prepare_restart(
            || Ok(false),
            || {
                quits += 1;
                Ok(())
            },
            Duration::ZERO,
            Duration::ZERO,
        );
        assert_eq!(result, Ok(true));
        assert_eq!(quits, 0);
    }

    #[test]
    fn restart_waits_for_a_graceful_quit() {
        let mut checks = 0;
        let mut quits = 0;
        let result = prepare_restart(
            || {
                checks += 1;
                Ok(checks < 3)
            },
            || {
                quits += 1;
                Ok(())
            },
            Duration::from_secs(1),
            Duration::ZERO,
        );
        assert_eq!(result, Ok(true));
        assert_eq!(quits, 1);
        assert_eq!(checks, 3);
    }

    #[test]
    fn restart_refuses_to_launch_if_quit_is_cancelled_or_fails() {
        let mut quits = 0;
        let result = prepare_restart(
            || Ok(true),
            || {
                quits += 1;
                Ok(())
            },
            Duration::ZERO,
            Duration::ZERO,
        );
        assert_eq!(result, Ok(false));
        assert_eq!(quits, 1);
        let result = prepare_restart(
            || Ok(true),
            || Err("quit request failed".into()),
            Duration::ZERO,
            Duration::ZERO,
        );
        assert_eq!(result, Err("quit request failed".into()));
    }

    #[test]
    fn restart_fails_closed_when_process_state_is_unknown() {
        let mut quits = 0;
        let result = prepare_restart(
            || Err("state unavailable".into()),
            || {
                quits += 1;
                Ok(())
            },
            Duration::ZERO,
            Duration::ZERO,
        );
        assert_eq!(result, Err("state unavailable".into()));
        assert_eq!(quits, 0);
    }

    #[test]
    fn debug_target_cannot_escape_verified_loopback_port() {
        assert!(allowed_ws_url(
            "ws://127.0.0.1:43123/devtools/page/abc",
            43123
        ));
        for value in [
            "ws://localhost:43123/devtools/page/abc",
            "ws://127.0.0.1:43124/a",
            "wss://127.0.0.1:43123/a",
            "ws://example.org:43123/a",
            "ws://u@127.0.0.1:43123/a",
            "ws://127.0.0.1:43123/a?secret=x",
        ] {
            assert!(!allowed_ws_url(value, 43123));
        }
    }
    #[test]
    fn only_application_renderer_is_eligible_for_injection() {
        let targets = vec![
            DebugTarget {
                kind: "page".into(),
                url: "https://example.org".into(),
                websocket_url: Some("ws://127.0.0.1:1234/devtools/page/a".into()),
            },
            DebugTarget {
                kind: "page".into(),
                url: "app://-/index.html".into(),
                websocket_url: Some("ws://127.0.0.1:1234/devtools/page/b".into()),
            },
        ];
        assert_eq!(
            select_targets(&targets, 1234, "page"),
            vec!["ws://127.0.0.1:1234/devtools/page/b"]
        );
        assert!(select_targets(&targets, 1235, "page").is_empty());
        assert!(renderer_ready(&serde_json::json!("{\"ready\":true}")));
        assert!(!renderer_ready(&serde_json::json!("{\"ready\":false}")));
        assert!(!renderer_ready(&serde_json::json!("not-json")));
    }
    #[test]
    fn codex_zncn_runtime_uses_the_embedded_upstream_script_and_verifies_after_reload() {
        let operations = std::sync::Arc::new(Mutex::new(Vec::new()));
        let record = operations.clone();
        let verified = run_codex_zncn_runtime("zh-CN", move |operation, script| {
            let mut record = record.lock().unwrap();
            record.push(operation);
            match record.len() {
                1 => assert!(script.contains("__codexZhI18nState")),
                2 => assert!(script.contains("patchedClients > 0")),
                3 => {
                    assert!(script.contains("module.Bct.settings"));
                    assert!(script.contains(r#""zh-CN""#));
                    // The renderer can reload without responding to the write.
                    return "unavailable";
                }
                _ => {}
            }
            "ok"
        })
        .unwrap();
        assert!(verified);
        assert_eq!(
            *operations.lock().unwrap(),
            ["register", "evaluate", "evaluate", "verify"]
        );
    }

    #[test]
    fn result_requires_explicit_verified_status() {
        assert!(script_status(&serde_json::json!("{\"status\":\"ok\"}")));
        assert!(!script_status(&serde_json::json!(
            "{\"status\":\"partial\"}"
        )));
        assert!(!script_status(&serde_json::json!("not-json")));
    }
    #[test]
    fn menu_script_uses_packaged_translation_and_never_exposes_placeholder() {
        let script = menu_script("macos").expect("valid menu assets");
        assert!(!script.contains("__TRANSLATIONS_JSON__"));
        assert!(!script.contains("__PLATFORM_JSON__"));
        assert!(script.contains("菜单") || script.contains("设置"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn debug_listener_must_belong_to_expected_pid_and_loopback() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listener_owned_by(port, std::process::id()));
        assert!(!listener_owned_by(port, 0));
        let public = std::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        assert!(!listener_owned_by(
            public.local_addr().unwrap().port(),
            std::process::id()
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn forged_bundle_identifier_does_not_bypass_signature_check() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("ChatGPT.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        std::fs::write(bundle.join("Contents/Info.plist"), r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.openai.codex</string><key>CFBundleExecutable</key><string>ChatGPT</string></dict></plist>"#).unwrap();
        std::fs::write(bundle.join("Contents/MacOS/ChatGPT"), "not signed").unwrap();
        assert!(valid_install(&bundle).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_codex_home_is_one_literal_environment_argument() {
        let path = Path::new("/tmp/a folder/$(not-a-command)/.codex");
        assert_eq!(
            codex_home_env_argument(path),
            "CODEX_HOME=/tmp/a folder/$(not-a-command)/.codex"
        );
    }

    #[tokio::test]
    async fn mock_cdp_only_accepts_correlated_responses() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("local mock listener");
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let request = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let request: serde_json::Value = serde_json::from_str(&request).unwrap();
            assert_eq!(request["method"], "Runtime.evaluate");
            ws.send(Message::Text(
                serde_json::json!({"method":"Runtime.event"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            ws.send(Message::Text(serde_json::json!({"id":request["id"],"result":{"result":{"value":"{\"status\":\"ok\"}"}}}).to_string().into())).await.unwrap();
        });
        let mut client =
            CdpClient::connect(&format!("ws://127.0.0.1:{port}/devtools/page/mock"), port)
                .await
                .unwrap();
        let result = client
            .evaluate("JSON.stringify({status:'ok'})", true)
            .await
            .unwrap();
        assert!(script_status(&result));
        server.await.unwrap();
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn mock_renderer_adapter_uses_verified_local_listener() {
        use futures::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::tungstenite::Message;

        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut http, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 4096];
            let read = http.read(&mut request).await.unwrap();
            assert!(String::from_utf8_lossy(&request[..read]).starts_with("GET /json/list "));
            let targets = serde_json::json!([{"type":"page","url":"app://-/index.html","webSocketDebuggerUrl":format!("ws://127.0.0.1:{port}/devtools/page/mock")}]).to_string();
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", targets.len(), targets);
            http.write_all(response.as_bytes()).await.unwrap();
            drop(http);
            let (stream, _) = listener.accept().await.unwrap();
            let mut probe = tokio_tungstenite::accept_async(stream).await.unwrap();
            let message = probe.next().await.unwrap().unwrap().into_text().unwrap();
            let request: serde_json::Value = serde_json::from_str(&message).unwrap();
            assert_eq!(request["method"], "Runtime.evaluate");
            probe.send(Message::Text(serde_json::json!({"id":request["id"],"result":{"result":{"value":"{\"ready\":true}"}}}).to_string().into())).await.unwrap();
            drop(probe);
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for method in ["Page.addScriptToEvaluateOnNewDocument", "Runtime.evaluate"] {
                let message = socket.next().await.unwrap().unwrap().into_text().unwrap();
                let request: serde_json::Value = serde_json::from_str(&message).unwrap();
                assert_eq!(request["method"], method);
                let result = if method == "Runtime.evaluate" {
                    serde_json::json!({"result":{"value":"{\"status\":\"ok\"}"}})
                } else {
                    serde_json::json!({"identifier":"mock"})
                };
                socket
                    .send(Message::Text(
                        serde_json::json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            // The caller has returned, but the session must still be alive;
            // otherwise Chromium unregisters the new-document script.
            assert!(
                tokio::time::timeout(Duration::from_millis(350), socket.next())
                    .await
                    .is_err()
            );
        });
        let (locale, public_plugins) = apply_desktop_enhancements(
            Some(port),
            None,
            std::process::id(),
            "system",
            std::env::consts::OS,
            Some("JSON.stringify({status:'ok'})"),
        )
        .await;
        assert!(!locale.unwrap());
        assert!(public_plugins);
        server.await.unwrap();
    }
}
