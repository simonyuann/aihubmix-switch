//! Tauri entrypoints for native tool discovery and lifecycle operations.
//! Access private tool policy from here. Services use the runtime API in the parent.
use super::tool_lifecycle_progress::ToolLifecycleStage;
use super::*;
use tauri::AppHandle;

const TOOL_LIFECYCLE_PROGRESS_EVENT: &str = "tool-lifecycle-progress";

impl ToolLifecycleProgress {
    fn from_app<R: tauri::Runtime>(app: tauri::AppHandle<R>, tools: &[&str]) -> Self {
        use tauri::Emitter;
        Self::with_sink(
            tools,
            Arc::new(move |payload| {
                match payload.stage {
                    ToolLifecycleStage::Queued => {
                        log::info!(
                            "[tool-lifecycle] {:?} 排队等待前一个写入结束",
                            payload.tools
                        )
                    }
                    ToolLifecycleStage::Running => {
                        log::info!("[tool-lifecycle] {:?} 开始执行", payload.tools)
                    }
                    ToolLifecycleStage::Output => {}
                }
                if let Err(e) = app.emit(TOOL_LIFECYCLE_PROGRESS_EVENT, payload) {
                    log::debug!("推送工具安装进度失败: {e}");
                }
            }),
        )
    }
}

#[tauri::command]
pub async fn get_tool_versions(
    tools: Option<Vec<String>>,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
) -> Result<Vec<ToolVersion>, String> {
    let requested: Vec<&str> = match tools.as_deref() {
        Some(tools) => normalize_requested_tools(tools),
        None => TOOLS.iter().map(|tool| tool.id).collect(),
    };
    // 各工具互不依赖，并发探测：总耗时取最慢的那个，而不是逐个累加（启动后台检查一次
    // 传入全部工具）。join_all 保持输入顺序。
    let results = futures::future::join_all(requested.into_iter().map(|tool| {
        let pref = wsl_shell_by_tool.as_ref().and_then(|m| m.get(tool));
        let tool_wsl_shell = pref.and_then(|p| p.wsl_shell.as_deref());
        let tool_wsl_shell_flag = pref.and_then(|p| p.wsl_shell_flag.as_deref());
        get_single_tool_version_impl(tool, tool_wsl_shell, tool_wsl_shell_flag)
    }))
    .await;

    Ok(results)
}

#[tauri::command]
pub async fn prepare_tool_uninstall(
    tool: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
) -> Result<Vec<ToolUninstallCandidate>, String> {
    if known_tool(&tool).is_none() {
        return Err(format!("Unsupported tool action target: {tool}"));
    }
    tokio::task::spawn_blocking(move || {
        let pref = wsl_shell_by_tool
            .as_ref()
            .and_then(|prefs| prefs.get(&tool));
        tool_uninstall::candidates(&tool, pref)
    })
    .await
    .map_err(|e| format!("uninstall plan task join error: {e}"))?
}

#[tauri::command]
pub async fn get_tool_installation_updates(
    tool: String,
    path: Option<PathBuf>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationUpdate>, String> {
    if known_tool(&tool).is_none() {
        return Err("Unsupported tool".into());
    }
    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(&tool).is_some() {
        return Ok(Vec::new());
    }
    let selected = tool.clone();
    let installs = tokio::task::spawn_blocking(move || {
        enumerate_tool_installations_at(&selected, path.as_deref())
            .into_iter()
            .map(|install| {
                let launcher = Path::new(&install.path);
                let package_version = (!install.runnable)
                    .then(|| global_node_package_version(&selected, launcher, &install.real))
                    .flatten();
                let plan = plan_selected_tool_update(&selected, &install);
                let can_check_latest = install.runnable
                    && (plan.is_some()
                        || tool_version::installation_supports_update_check(
                            &selected,
                            launcher,
                            &install.real,
                            install.version.as_deref(),
                        ));
                (install, package_version, plan, can_check_latest)
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|error| error.to_string())?;
    let client = crate::proxy::http_client::get();
    Ok(futures::future::join_all(installs.into_iter().map(
        |(install, package_version, plan, can_check_latest)| {
            let client = &client;
            let tool = &tool;
            async move {
                let latest_version = if include_latest.unwrap_or(true) && can_check_latest {
                    latest_version_for_installation(
                        client,
                        tool,
                        Path::new(&install.path),
                        &install.real,
                        install.version.as_deref(),
                    )
                    .await
                } else {
                    None
                };
                // The npm-family plan installs @latest. A newer prerelease shown by
                // discovery does not authorize that plan to install stable.
                let plan = plan
                    .and_then(|plan| {
                        if is_node_package_manager_source(&plan.source) && latest_version.is_some()
                        {
                            plan_selected_tool_update_for_version(
                                tool,
                                &install,
                                latest_version.as_deref(),
                            )
                        } else {
                            Some(plan)
                        }
                    })
                    .filter(|plan| {
                        !is_node_package_manager_source(&plan.source)
                            || !latest_version
                                .as_deref()
                                .is_some_and(tool_version::version_is_prerelease)
                    });
                let update_blocked_by_node = match (
                    plan.as_ref(),
                    install.version.as_deref(),
                    latest_version.as_deref(),
                ) {
                    (Some(plan), Some(current), Some(target))
                        if plan.source == "npm"
                            && tool_version::compare_semver(current, target)
                                == Some(std::cmp::Ordering::Less) =>
                    {
                        tool_node_requirement::selected_npm_update_node_gap(
                            client,
                            tool,
                            PathBuf::from(&install.path),
                            install.real.clone(),
                            target,
                        )
                        .await
                    }
                    _ => None,
                };
                ToolInstallationUpdate {
                    real_path: install.real.clone(),
                    installation: install,
                    package_version,
                    latest_version,
                    update_blocked_by_node,
                    plan,
                }
            }
        },
    ))
    .await)
}

/// Check only known package managers in the same PATH used by the installer.
#[tauri::command]
pub async fn get_install_manager_availability(
    methods: Vec<InstallMethod>,
) -> Result<HashMap<String, bool>, String> {
    tokio::task::spawn_blocking(move || install_manager_availability(&methods, true))
        .await
        .map_err(|error| error.to_string())
}

// Keep Tauri's optional IPC arguments compatible with existing callers.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn run_tool_lifecycle_action(
    app: AppHandle,
    tools: Vec<String>,
    action: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
    uninstall_plan: Option<ToolUninstallPlan>,
    update_plan: Option<ToolUpdatePlan>,
    confirmed_update: Option<String>,
    install_method: Option<InstallMethod>,
) -> Result<(), String> {
    if let Some(method) = install_method {
        if action != "install"
            || tools.len() != 1
            || confirmed_update.is_some()
            || update_plan.is_some()
            || uninstall_plan.is_some()
        {
            return Err("Select one app and one installation method.".into());
        }
        let app_id = if tools[0] == "claude-desktop" {
            "claude-desktop"
        } else {
            normalize_requested_tools(&tools)
                .into_iter()
                .next()
                .ok_or("Unsupported installation target.")?
        };
        if cfg!(all(target_os = "windows", target_arch = "aarch64"))
            && matches!(app_id, "qoder" | "qodercn")
        {
            return Err("Qoder CLI does not support native Windows ARM64.".into());
        }
        let command = app_install_command(app_id, method, std::env::consts::OS)?.to_owned();
        #[cfg(target_os = "windows")]
        if !windows_terminal_method_allowed(
            method,
            crate::settings::get_preferred_terminal().as_deref(),
        ) {
            return Err("This terminal installation method is disabled because it does not match your preferred terminal.".into());
        }
        let requested = vec![app_id];
        let progress = ToolLifecycleProgress::from_app(app, &requested);
        let queued = progress.clone();
        return TOOL_LIFECYCLE
            .run_with_queue_notice(
                requested,
                move || queued.queued(),
                move |_| {
                    progress.running();
                    let available = install_manager_availability(&[method], false);
                    let manager = match method {
                        InstallMethod::Npm
                        | InstallMethod::NpmLegacy
                        | InstallMethod::NpmModern => "npm",
                        InstallMethod::Pnpm | InstallMethod::PnpmBuild => "pnpm",
                        InstallMethod::Yarn => "yarn",
                        InstallMethod::Bun => "bun",
                        InstallMethod::Curl => "curl",
                        InstallMethod::Homebrew => "homebrew",
                        InstallMethod::Powershell => "powershell",
                        InstallMethod::Cmd => "cmd",
                    };
                    if !available.get(manager).copied().unwrap_or(false) {
                        return Err(if manager == "yarn" {
                            "Yarn Classic (1.x) is required for global installs.".into()
                        } else if manager == "pnpm" {
                            "pnpm global bin directory is unavailable. Run pnpm setup in your terminal and restart AIHub Switch.".into()
                        } else if manager == "powershell" {
                            "PowerShell is not available.".into()
                        } else if manager == "cmd" {
                            "Command Prompt (CMD) or curl is not available in PATH.".into()
                        } else {
                            format!("{manager} is not available in PATH.")
                        });
                    }
                    if matches!(method, InstallMethod::NpmLegacy | InstallMethod::NpmModern) {
                        let key = if method == InstallMethod::NpmLegacy { "npm-legacy" } else { "npm-modern" };
                        if available.get(key) != Some(&true) {
                            return Err("The selected installation command does not match the detected npm version.".into());
                        }
                    }
                    if manager == "npm" && !available.get("node").copied().unwrap_or(false) {
                        return Err("Node.js is not available in PATH.".into());
                    }
                    if method == InstallMethod::PnpmBuild && available.get("pnpm-build") != Some(&true) {
                        return Err("This installation requires pnpm 10.4 or newer.".into());
                    }
                    #[cfg(target_os = "windows")]
                    let command = match method {
                        InstallMethod::Powershell => {
                            let launcher = resolve_windows_powershell()
                                .ok_or_else(|| "PowerShell is no longer available.".to_string())?;
                            windows_powershell_batch(&command, &launcher)?
                        }
                        InstallMethod::Cmd => {
                            let launcher = resolve_windows_curl()
                                .ok_or_else(|| "curl is no longer available in PATH.".to_string())?;
                            windows_cmd_batch(&command, &launcher)?
                        }
                        _ => {
                            let resolved = resolve_path_default_entry(
                                manager,
                                CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
                            )?
                            .ok_or_else(|| format!("{manager} is no longer available in PATH."))?;
                            windows_manager_batch(&command, manager, &resolved.launcher)?
                        }
                    };
                    run_tool_lifecycle_silently(&command, "tool_install", &progress)
                },
            )
            .await;
    }
    let requested = normalize_requested_tools(&tools);
    if requested.is_empty() {
        return Err("No supported tools selected".to_string());
    }

    if action == "uninstall" {
        if update_plan.is_some() || confirmed_update.is_some() {
            return Err("Uninstall requires only an uninstall plan.".into());
        }
        let plan = uninstall_plan.ok_or("Preview the uninstall plan before confirming.")?;
        if requested.len() != 1 || requested[0] != plan.tool {
            return Err("The uninstall plan does not match the selected tool.".into());
        }
        let progress = ToolLifecycleProgress::from_app(app, &requested);
        let queued = progress.clone();
        return TOOL_LIFECYCLE
            .run_with_queue_notice(
                requested,
                move || queued.queued(),
                move |tools| {
                    progress.running();
                    for tool in tools {
                        let pref = wsl_shell_by_tool
                            .as_ref()
                            .and_then(|prefs| prefs.get(*tool));
                        let removed_preference = plan
                            .wsl_distro
                            .is_none()
                            .then(|| {
                                let launcher = Path::new(&plan.path);
                                let verified_real = launcher
                                    .canonicalize()
                                    .ok()
                                    .filter(|real| real == Path::new(&plan.real_path));
                                crate::settings::cli_installation_policy(tool)
                                    .0
                                    .filter(|saved| {
                                        crate::settings::matches_cli_installation(
                                            saved,
                                            launcher,
                                            verified_real.as_deref(),
                                        )
                                    })
                            })
                            .flatten();
                        tool_uninstall::uninstall(tool, pref, &plan, &progress)?;
                        if let Some(saved) = removed_preference {
                            if let Err(err) =
                                crate::settings::clear_cli_preference_if_unchanged(tool, &saved)
                            {
                                log::warn!("Could not clear CLI preference for {tool}: {err}");
                            }
                        }
                    }
                    Ok(())
                },
            )
            .await;
    }
    let action = ToolLifecycleAction::from_str(&action)?;
    if let Some(plan) = &update_plan {
        if !matches!(action, ToolLifecycleAction::Update)
            || requested.as_slice() != [plan.tool.as_str()]
        {
            return Err("The update plan does not match the selected tool.".into());
        }
        tool_node_requirement::ensure_selected_update_node(plan).await?;
    } else if matches!(action, ToolLifecycleAction::Update) {
        for tool in &requested {
            tool_node_requirement::ensure_update_node(tool).await?;
        }
    }

    if confirmed_update.is_some()
        && (update_plan.is_some()
            || requested.len() != 1
            || !matches!(action, ToolLifecycleAction::Update))
    {
        return Err("Update confirmation must match one requested update.".into());
    }
    let label = match action {
        ToolLifecycleAction::Install => "tool_install",
        ToolLifecycleAction::Update => "tool_update",
    };

    // 排队结束后再探测安装目标，与执行一起持锁，避免读到另一升级的中间状态。
    let progress = ToolLifecycleProgress::from_app(app, &requested);
    let queued = progress.clone();
    let codex = requested.contains(&"codex");
    let result = TOOL_LIFECYCLE
        .run_with_queue_notice(
            requested,
            move || queued.queued(),
            move |tools| {
                progress.running();
                #[cfg(target_os = "windows")]
                let opencode_wsl =
                    if matches!(action, ToolLifecycleAction::Update) && tools == ["opencode"] {
                        wsl_distro_for_tool("opencode")
                    } else {
                        None
                    };
                #[cfg(target_os = "windows")]
                if let Some(distro) = opencode_wsl {
                    if confirmed_update.is_some() || update_plan.is_some() {
                        return Err(
                            "The installation environment changed. Confirm the update again."
                                .into(),
                        );
                    }
                    let pref = wsl_shell_by_tool
                        .as_ref()
                        .and_then(|prefs| prefs.get("opencode"));
                    let process = tool_uninstall::wsl_opencode_update_process(&distro, pref)?;
                    let output = tool_lifecycle_progress::run_with_progress(process, &progress)
                        .map_err(|e| format!("Cannot start the OpenCode WSL update: {e}"))?;
                    return finish_lifecycle_output(&output);
                }
                let command_line = if let Some(plan) = update_plan.as_ref() {
                    checked_tool_update_command(tools[0], plan)?
                } else {
                    build_tool_lifecycle_command(
                        tools,
                        action,
                        wsl_shell_by_tool.as_ref(),
                        confirmed_update.as_deref(),
                    )?
                };
                #[cfg(target_os = "windows")]
                if let Some(plan) = update_plan
                    .as_ref()
                    .filter(|plan| plan.tool == "omp" && plan.source == "curl")
                {
                    // checked_tool_update_command has just revalidated the exact copy.
                    // Direct argv avoids cmd's 8191-character limit and path expansion.
                    let process = omp_native_update_process(
                        Path::new(&plan.path),
                        &crate::config::get_home_dir(),
                        &effective_path_os().unwrap_or_default(),
                    )
                    .ok_or("Cannot construct the selected Oh My Pi update process.")?;
                    let output = tool_lifecycle_progress::run_with_progress(process, &progress)
                        .map_err(|error| format!("Cannot start the Oh My Pi update: {error}"))?;
                    return finish_lifecycle_output(&output);
                }
                run_tool_lifecycle_silently(&command_line, label, &progress)
            },
        )
        .await;
    if codex && result.is_ok() {
        // 模型目录里的 GPT 行按 Codex 自带的列表写：升级后重读一次。
        crate::services::provider::codex_official_models::recheck_bundled_after_upgrade();
    }
    result
}

/// 探测各工具的安装分布：枚举所有安装、标记冲突、生成锚定升级命令。只读、无副作用。
/// 诊断按钮、升级前确认、升级后补诊共用此命令，各取所需字段——避免对同一份枚举结果
/// 散落多套下游判定。
#[tauri::command]
pub async fn probe_tool_installations(
    tools: Vec<String>,
    native_only: Option<bool>,
    install_method: Option<InstallMethod>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationReport>, String> {
    tool_installation_reports(
        tools,
        false,
        native_only.unwrap_or(false),
        install_method,
        include_latest.unwrap_or(false),
    )
    .await
}

/// 「应用」页展示路径、来源和多处安装。和升级前的预检是同一份定位，但不对每处安装跑
/// `--version`（那一步留给诊断和升级预检），打开页面不必等每个命令行工具启动一遍。
/// 各工具的定位各要开一个登录 shell / `where`，互不依赖，并发进行。
#[tauri::command]
pub async fn list_tool_installations(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationOverview>, String> {
    let requested = normalize_requested_tools(&tools);
    let tasks = requested.into_iter().map(|tool| {
        tokio::task::spawn_blocking(move || ToolInstallationOverview {
            tool,
            installs: list_tool_install_locations(tool),
            #[cfg(target_os = "macos")]
            desktop_installed: tool == "codex"
                && crate::codex_config::codex_macos_official_installation().is_some(),
            is_wsl: tool_runs_in_wsl(tool),
        })
    });
    futures::future::join_all(tasks)
        .await
        .into_iter()
        .map(|result| result.map_err(|e| format!("installation listing task join error: {e}")))
        .collect()
}

#[tauri::command]
pub async fn get_tool_installation_reports(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationReport>, String> {
    tool_installation_reports(tools, true, false, None, false).await
}

#[tauri::command]
pub async fn get_preferred_tool_installation(
    tool: String,
) -> Result<PreferredToolInstallation, String> {
    tokio::task::spawn_blocking(move || preferred_tool_installation(&tool))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn set_preferred_tool_installation(
    tool: String,
    path: Option<String>,
    enabled: Option<bool>,
) -> Result<PreferredToolInstallation, String> {
    if known_tool(&tool).is_none() {
        return Err("Unsupported tool".into());
    }
    if enabled.is_some() && path.is_none() {
        return Err("Select an installation to change its status.".into());
    }
    tokio::task::spawn_blocking(move || {
        if let Some(path) = &path {
            if !supports_cli_preference(&tool) {
                return Err("This environment does not support a CLI preference.".into());
            }
            let available = if path == BUNDLED_CLI_PREFERENCE {
                enabled.is_none() && verified_bundled_cli(&tool).is_some()
            } else {
                is_discovered_tool_launcher(&tool, Path::new(path))
                    && (enabled.is_some()
                        || enumerate_tool_installations(&tool)
                            .iter()
                            .any(|entry| entry.path == *path && entry.runnable))
            };
            if !available {
                return Err("The selected CLI is no longer available.".into());
            }
        }
        crate::settings::set_cli_installation_policy(tool.clone(), path, enabled)
            .map_err(|error| error.to_string())?;
        Ok(preferred_tool_installation(&tool))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn get_official_claude_desktop_installation() -> Option<OfficialDesktopInstallation> {
    official_desktop_installation("Claude.app", "com.anthropic.claudefordesktop", "Q6L2SF6YDW")
        .await
}

#[tauri::command]
pub async fn get_official_workbuddy_installation(
    edition: crate::workbuddy_config::WorkBuddyEdition,
) -> Option<OfficialDesktopInstallation> {
    for name in edition.mac_app_bundle_names() {
        if let Some(installation) =
            official_desktop_installation(name, edition.mac_bundle_id(), "FN2V63AD2J").await
        {
            return Some(installation);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn from_app_emits_events_listeners_receive() {
        use tauri::Listener;
        let app = tauri::test::mock_app();
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = received.clone();
        app.listen_any(TOOL_LIFECYCLE_PROGRESS_EVENT, move |event| {
            sink.lock().unwrap().push(event.payload().to_string());
        });
        let progress = ToolLifecycleProgress::from_app(app.handle().clone(), &["gemini"]);
        progress.queued();
        progress.running();
        progress.output("added 1 package".into());
        let received = received.lock().unwrap();
        assert_eq!(
            *received,
            [
                r#"{"tools":["gemini"],"stage":"queued"}"#,
                r#"{"tools":["gemini"],"stage":"running"}"#,
                r#"{"tools":["gemini"],"stage":"output","line":"added 1 package"}"#,
            ]
        );
    }
}
