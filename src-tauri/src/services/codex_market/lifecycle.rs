//! CLI selection and serialized marketplace operations. Desktop startup
//! only needs the local catalog and runtime policy from the parent module.
use super::*;
use std::time::Duration;

// Windows Store activation may ignore CODEX_HOME. The direct Linux launcher
// and macOS LaunchServices explicitly pass the configured home to the child.
async fn ensure_desktop_codex_home(_executable_path: Option<&str>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let configured = crate::codex_config::get_codex_config_dir();
        let default = crate::config::get_home_dir().join(".codex");
        if !paths_match_or_canonicalize(&configured, &default) {
            let selected = _executable_path.map(str::to_owned);
            if !tokio::task::spawn_blocking(move || {
                crate::codex_desktop_platform::supports_custom_home(selected.as_deref())
            })
            .await
            .unwrap_or(false)
            {
                return Err("当前 Codex 使用自定义数据目录；此平台暂无法确认桌面版会使用该目录，请先使用默认目录".into());
            }
        }
    }
    Ok(())
}

async fn codex_cli(executable_path: Option<&str>, args: Vec<String>) -> Result<Value, String> {
    let operation = match args.get(1).map(String::as_str) {
        Some("marketplace") => match args.get(2).map(String::as_str) {
            Some("add") => "register",
            Some("remove") => "unregister",
            Some("list") => "list-markets",
            _ => "unknown",
        },
        Some("add") => "install",
        Some("remove") => "uninstall",
        Some("list") => "list-plugins",
        _ => "unknown",
    };
    let mut result = run_cli(executable_path, &args).await;
    // A CLI that already started may have changed the profile. Only replay reads.
    if matches!(operation, "list-markets" | "list-plugins")
        && matches!(&result, Err(e) if e == access::BUSY)
    {
        tokio::time::sleep(Duration::from_millis(350)).await;
        result = run_cli(executable_path, &args).await;
    }
    result.map_err(|reason| {
        // Only fixed messages from run_cli, never arguments or subprocess output.
        log::warn!("plugin CLI: stage={operation}, reason={reason}");
        match (operation, reason.as_str()) {
            ("list-markets", CLI_FAILED) => "CODEX_MARKET_LIST_FAILED".into(),
            ("list-plugins", CLI_FAILED) => "CODEX_MARKET_INSTALLED_FAILED".into(),
            _ => reason,
        }
    })
}

async fn run_cli(executable_path: Option<&str>, args: &[String]) -> Result<Value, String> {
    let home = crate::codex_config::get_codex_config_dir();
    let cwd = crate::config::get_app_config_dir();
    let executable_path = executable_path.map(str::to_owned);
    let args = args.to_vec();
    let (start, _temp) = tokio::task::spawn_blocking(move || {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = if let Some(cli) =
            crate::codex_desktop::detected_codex_cli(executable_path.as_deref())?
        {
            let mut command = std::process::Command::new(cli);
            command.args(&refs);
            command
        } else {
            crate::tooling::detected_tool_command("codex", &refs, Duration::from_secs(8))
                .map_err(|_| "找不到可用的 Codex 命令行，请先安装或更新 Codex".to_string())?
        };
        #[cfg(windows)]
        let temp = {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
            access::configure_temp(&mut command, &std::env::temp_dir(), &cwd)?
        };
        #[cfg(not(windows))]
        let temp = ();
        command
            .env("CODEX_HOME", home)
            .env("GIT_TERMINAL_PROMPT", "0")
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        Ok::<_, String>((command, temp))
    })
    .await
    .map_err(|_| "无法启动 Codex 插件管理器".to_string())??;
    let mut command = tokio::process::Command::from(start);
    command.kill_on_drop(true);
    let child = access::retry_locked(|| command.spawn())
        .await
        .map_err(|e| access::failure(&e, access::CLI, "无法启动 Codex 插件管理器"))?;
    let output = tokio::time::timeout(Duration::from_secs(180), child.wait_with_output())
        .await
        .map_err(|_| "插件操作超时，请检查网络后刷新状态".to_string())?
        .map_err(|_| "无法启动 Codex 插件管理器".to_string())?;
    if !output.status.success() {
        // Only classify known errors. Never copy raw stderr to UI or logs: it
        // may contain paths, remote output, or credentials from Git helpers.
        return Err(classify_codex_failure(&output.stderr).into());
    }
    parse_cli_output(&output.stdout)
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|x| (*x).to_string()).collect()
}

async fn installed_names(executable_path: Option<&str>) -> Result<HashSet<String>, String> {
    let output = codex_cli(
        executable_path,
        words(&["plugin", "list", "--marketplace", MARKET, "--json"]),
    )
    .await?;
    let values = output["installed"]
        .as_array()
        .ok_or("无法读取已安装插件状态")?;
    Ok(values
        .iter()
        .filter_map(|p| p["name"].as_str())
        .filter(|s| valid_slug(s))
        .map(str::to_owned)
        .collect())
}

async fn register(root: &Path, executable_path: Option<&str>) -> Result<(), String> {
    let root = root.to_str().ok_or("插件市场路径无法识别")?;
    codex_cli(
        executable_path,
        words(&["plugin", "marketplace", "add", root, "--json"]),
    )
    .await?;
    Ok(())
}

async fn registered_market(
    root: &Path,
    executable_path: Option<&str>,
    status: Result<Value, String>,
    index: Option<&Index>,
) -> Result<bool, String> {
    let output = match status {
        Err(e) if manifest_error(&e) => {
            let index = index.ok_or_else(|| e.clone())?;
            restore_manifest(
                root,
                &crate::codex_config::get_codex_config_path(),
                index,
                &e,
            )?;
            log::info!("plugin operation: restored community manifest");
            list_markets(executable_path).await?
        }
        other => other?,
    };
    registered_to_ours(&output, root)
}

async fn list_markets(executable_path: Option<&str>) -> Result<Value, String> {
    ensure_desktop_codex_home(executable_path).await?;
    codex_cli(
        executable_path,
        words(&["plugin", "marketplace", "list", "--json"]),
    )
    .await
}

pub(crate) async fn list(executable_path: Option<&str>) -> Result<PublicCatalog, String> {
    let (snapshot, status) = tokio::join!(mirror::metadata(), list_markets(executable_path));
    let installed = owned_plugins(
        executable_path,
        status,
        snapshot.as_ref().ok().map(|s| &s.index),
    )
    .await;
    if let Err(reason) = &installed {
        log::warn!("plugin status: {reason}");
    }
    let mut catalog = public_catalog(
        snapshot.map(|s| s.index),
        installed.as_ref().ok().and_then(Option::as_ref),
    )
    .map_err(|e| installed.as_ref().err().cloned().unwrap_or(e))?;
    catalog.local_error = installed.err();
    Ok(catalog)
}

async fn owned_plugins(
    executable_path: Option<&str>,
    mut status: Result<Value, String>,
    index: Option<&Index>,
) -> Result<Option<HashSet<String>>, String> {
    let root = managed_root();
    let _guard = if matches!(&status, Err(e) if manifest_error(e)) {
        match MARKET_LOCK.try_lock() {
            Ok(guard) => Some(guard),
            Err(_) => {
                let guard = MARKET_LOCK.lock().await;
                status = list_markets(executable_path).await;
                Some(guard)
            }
        }
    } else {
        None
    };
    if registered_market(&root, executable_path, status, index).await? {
        installed_names(executable_path).await.map(Some)
    } else {
        Ok(None)
    }
}

pub(crate) async fn enable(executable_path: Option<&str>) -> Result<MarketSetup, String> {
    let _guard = MARKET_LOCK.lock().await;
    let snapshot = mirror::metadata().await?;
    let root = managed_root();
    let status = list_markets(executable_path).await;
    registered_market(&root, executable_path, status, Some(&snapshot.index)).await?;
    access::check_home(&crate::codex_config::get_codex_config_dir()).await?;
    let manifest_path = prepare_manifest_path(&root)?;
    let previous = access::read_optional(&manifest_path).await?;
    let same_revision = access::read_optional(&root.join("catalog-revision"))
        .await?
        .as_deref()
        == Some(snapshot.index.revision.as_bytes());
    let mut manifest = previous
        .as_ref()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .filter(|v| same_revision && v["name"] == MARKET && v["plugins"].is_array())
        .unwrap_or_else(|| marketplace_manifest(&snapshot.index));
    update_marketplace(&mut manifest, &snapshot.index.revision)?;
    write_marketplace_value(&root, &manifest)?;
    if let Err(error) = register(&root, executable_path).await {
        // A timeout or malformed stdout does not prove that Codex rolled back.
        let registered = list_markets(executable_path)
            .await
            .and_then(|v| registered_to_ours(&v, &root));
        if registered != Ok(true) {
            if let Some(bytes) = previous {
                access::write(&manifest_path, &bytes, "插件市场注册失败，恢复旧配置也失败")?;
            }
            return Err(error);
        }
    }
    access::write(
        &root.join("catalog-revision"),
        snapshot.index.revision.as_bytes(),
        "插件市场已更新，但版本记录保存失败",
    )?;
    let display_path = root.join(PUBLIC_DISPLAY_INDEX);
    if let Ok(bytes) = serde_json::to_vec(&display_index(&snapshot.index)) {
        if let Err(error) = crate::config::atomic_write_private(&display_path, &bytes) {
            log::debug!("Could not cache desktop plugin display metadata: {error}");
        }
    }
    Ok(MarketSetup {
        revision: snapshot.index.revision,
        restart_required: true,
    })
}

pub(crate) async fn disable(executable_path: Option<&str>) -> Result<MarketSetup, String> {
    let _guard = MARKET_LOCK.lock().await;
    let root = managed_root();
    let ours = match list_markets(executable_path).await {
        Ok(output) => registered_to_ours(&output, &root)?,
        Err(e) if manifest_error(&e) => {
            check_local_registration(&root, &crate::codex_config::get_codex_config_path())?;
            true
        }
        Err(e) => return Err(e),
    };
    if ours {
        codex_cli(
            executable_path,
            words(&["plugin", "marketplace", "remove", MARKET, "--json"]),
        )
        .await?;
    }
    Ok(MarketSetup {
        revision: String::new(),
        restart_required: true,
    })
}

pub(crate) async fn install(
    plugin_id: String,
    revision: &str,
    channel_id: u32,
    progress: &mirror::Report<'_>,
    executable_path: Option<&str>,
) -> Result<MarketChange, String> {
    let _guard = MARKET_LOCK.try_lock().map_err(|_| access::BUSY)?;
    let (root, manifest, previous) = mirror::cancellable(
        channel_id,
        progress,
        prepare_install(&plugin_id, revision, progress, executable_path),
    )
    .await?;
    mirror::progress(Some(progress), "registering", 0, 0);
    let manifest_path = prepare_manifest_path(&root)?;
    if read_regular_file(&manifest_path, MAX_JSON_BYTES).as_deref() != Some(previous.as_slice()) {
        return Err("插件目录已更新，请刷新后再安装".into());
    }
    write_marketplace_value(&root, &manifest)?;
    let selector = format!("{plugin_id}@{MARKET}");
    let added = codex_cli(
        executable_path,
        words(&["plugin", "add", &selector, "--json"]),
    )
    .await;
    match installed_names(executable_path).await {
        Ok(names) if names.contains(&plugin_id) => {}
        Ok(_) => {
            access::write(&manifest_path, &previous, "插件安装失败，恢复目录也失败")?;
            return Err(added
                .err()
                .unwrap_or_else(|| "安装状态尚未确认，请刷新列表".into()));
        }
        Err(e) => return Err(added.err().unwrap_or(e)),
    }
    Ok(MarketChange {
        plugin_id,
        restart_required: true,
    })
}

async fn prepare_install(
    plugin_id: &str,
    revision: &str,
    progress: &mirror::Report<'_>,
    executable_path: Option<&str>,
) -> Result<(PathBuf, Value, Vec<u8>), String> {
    ensure_desktop_codex_home(executable_path).await?;
    if !valid_slug(plugin_id) || !valid_git_id(revision) {
        return Err("插件标识无效".into());
    }
    let index = mirror::metadata().await?.index;
    if index.revision != revision {
        return Err("插件目录已更新，请刷新后再安装".into());
    }
    let community = index.plugins.iter().find(|p| p.name == plugin_id);
    if official::chatgpt_only(plugin_id) || (community.is_none() && !official::provides(plugin_id))
    {
        return Err("插件不在公开目录中".into());
    }
    let root = managed_root();
    let registered = codex_cli(
        executable_path,
        words(&["plugin", "marketplace", "list", "--json"]),
    )
    .await?;
    if !registered_to_ours(&registered, &root)? {
        return Err("请先开启社区插件市场".into());
    }
    if access::read_optional(&root.join("catalog-revision"))
        .await?
        .as_deref()
        != Some(revision.as_bytes())
    {
        return Err("插件目录已更新，请重新开启市场".into());
    }
    let manifest_path = prepare_manifest_path(&root)?;
    let previous = access::read_optional(&manifest_path)
        .await?
        .ok_or("请先开启社区插件市场")?;
    access::check_home(&crate::codex_config::get_codex_config_dir()).await?;
    reject_link_or_non_dir(&root.join(".agents"))?;
    reject_link_or_non_dir(&root.join(".agents/plugins"))?;
    access::check_write(&root.join(".agents/plugins"), access::CACHE).await?;
    let mut manifest: Value = serde_json::from_slice(&previous).map_err(|_| "插件目录无效")?;
    update_marketplace(&mut manifest, revision)?;
    if !official::source_is_pinned_git(&manifest, plugin_id) {
        let snapshot = match community {
            Some(plugin) => mirror::selected(&index, plugin).await?,
            None => official::selected(plugin_id).await?,
        };
        let packages = root.join("packages");
        reject_link_or_non_dir(&packages)?;
        let cache = packages.join(plugin_id);
        reject_link_or_non_dir(&cache)?;
        let (catalog, _) = mirror::prepare(&cache, &snapshot, Some(progress)).await?;
        let folder = catalog
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("插件缓存路径无效")?;
        let path = format!("./packages/{plugin_id}/{folder}/{plugin_id}");
        let item = manifest["plugins"]
            .as_array_mut()
            .and_then(|items| {
                items
                    .iter_mut()
                    .find(|p| p["name"].as_str() == Some(plugin_id))
            })
            .ok_or("插件目录已更新，请重新开启市场")?;
        item["source"] = json!({"source":"local","path":path});
    }
    Ok((root, manifest, previous))
}

pub(crate) async fn uninstall(
    plugin_id: String,
    executable_path: Option<&str>,
) -> Result<MarketChange, String> {
    let _guard = MARKET_LOCK.lock().await;
    ensure_desktop_codex_home(executable_path).await?;
    if !valid_slug(&plugin_id) {
        return Err("插件标识无效".into());
    }
    let root = managed_root();
    let output = codex_cli(
        executable_path,
        words(&["plugin", "marketplace", "list", "--json"]),
    )
    .await?;
    if !registered_to_ours(&output, &root)? {
        return Err("本软件的插件市场未启用，未删除插件".into());
    }
    let selector = format!("{plugin_id}@{MARKET}");
    codex_cli(
        executable_path,
        words(&["plugin", "remove", &selector, "--json"]),
    )
    .await?;
    if installed_names(executable_path).await?.contains(&plugin_id) {
        return Err("卸载状态尚未确认，请刷新列表".into());
    }
    Ok(MarketChange {
        plugin_id,
        restart_required: true,
    })
}
