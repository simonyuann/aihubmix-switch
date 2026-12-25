use indexmap::IndexMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::app_config::{AppType, McpApps, McpServer, MultiAppConfig};
use crate::database::UnreadableEntry;
use crate::error::AppError;
use crate::mcp;
use crate::store::AppState;

/// MCP 相关业务逻辑（v3.7.0 统一结构）
pub struct McpService;

// Save/delete span several native files. In particular, legacy file cleanup
// follows the DB delete. Protect that whole interval against single-app imports.
// Lock order: optional app switch, this mutex, native writers, DB transaction.
// Never hold this mutex across an await or acquire it inside a nested callback.
static MCP_MUTATION: Mutex<()> = Mutex::new(());

/// Keep file I/O and synchronous lock waits off the async executor. The worker
/// owns the app guard even if the calling command is cancelled after dispatch.
pub(crate) async fn run_mcp_task<T: Send + 'static>(
    state: &AppState,
    app: Option<&AppType>,
    task: impl FnOnce(&AppState) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let switch = match app {
        Some(app) => Some(state.proxy_service.lock_switch_for_app(app.as_str()).await),
        None => None,
    };
    let state = state.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _switch = switch;
        task(&state)
    })
    .await
    .map_err(|e| AppError::Message(format!("MCP 后台任务失败: {e}")))?
}

/// 「重新同步到各应用」里单个应用的结果
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAppSyncOutcome {
    pub app: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 一个还没纳入 CC Switch 的本机 MCP：名字和在哪些应用里找到。连接定义和凭据留在原生文件里，不传给页面。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnmanagedMcpServer {
    pub id: String,
    pub apps: Vec<String>,
}

/// 只读发现的结果：按名字排序的未纳管条目，以及读失败的应用
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDiscoveryResult {
    pub servers: Vec<UnmanagedMcpServer>,
    pub failed_apps: Vec<String>,
}

/// 从应用导入 MCP 的范围和顺序，导入和发现共用这一张表。
/// 新应用支持 MCP 时加在这里，再在 `import_from_app` / `discover_from_app` 的 match 里各补一支
/// （两处都不写兜底分支，漏写编译不过）。
const MCP_IMPORT_APPS: [AppType; 17] = [
    AppType::Claude,
    AppType::Codex,
    AppType::Gemini,
    AppType::GrokBuild,
    AppType::OpenCode,
    AppType::Hermes,
    AppType::Mcode,
    AppType::Kimi,
    AppType::Codebuddy,
    AppType::Dsh,
    AppType::WorkBuddy,
    AppType::Agy,
    AppType::Pi,
    AppType::Omp,
    AppType::Copilot,
    AppType::ZCode,
    AppType::Qoder,
];

#[derive(Default)]
struct ImportSummary {
    total: usize,
    failures: Vec<String>,
}

impl ImportSummary {
    fn record(&mut self, app: &AppType, result: Result<usize, AppError>) {
        // Partial failures report their own committed count in the per-app error.
        match result {
            Ok(count) => self.total += count,
            Err(err) => {
                log::warn!("从 {} 导入 MCP 失败: {err}", app.as_str());
                self.failures.push(format!("{}: {err}", app.as_str()));
            }
        }
    }

    fn finish(self) -> Result<usize, AppError> {
        if self.failures.is_empty() {
            Ok(self.total)
        } else {
            Err(AppError::Message(format!(
                "已导入 {} 个，部分应用导入失败: {}",
                self.total,
                self.failures.join("; ")
            )))
        }
    }
}

/// 这些应用的 live 写入和数据库提交在同一步完成（各自的 `sync_and_commit`），
/// 保存/删除之后的逐应用同步和移除要跳过它们。
fn commits_with_db(app: &AppType) -> bool {
    matches!(
        app,
        AppType::Mcode
            | AppType::Kimi
            | AppType::Pi
            | AppType::Agy
            | AppType::Dsh
            | AppType::Omp
            | AppType::Copilot
            | AppType::Codebuddy
            | AppType::WorkBuddy
            | AppType::ZCode
            | AppType::Qoder
    )
}

impl McpService {
    /// 只读扫描导入会读的那些用户级配置，列出库里还没有的名字。不写数据库，不改任何应用的文件；
    /// 一个应用读失败只记进 `failed_apps`，不影响其他应用。
    pub fn scan_unmanaged(state: &AppState) -> Result<McpDiscoveryResult, AppError> {
        let rows = state.db.get_mcp_server_rows()?;
        let managed: HashSet<&str> = rows
            .readable
            .keys()
            .map(String::as_str)
            .chain(rows.unreadable.iter().map(|entry| entry.id.as_str()))
            .collect();
        let mut found: IndexMap<String, Vec<String>> = IndexMap::new();
        let mut failed_apps = Vec::new();
        for app in MCP_IMPORT_APPS {
            match Self::discover_from_app(&app, &rows.readable) {
                Ok(ids) => {
                    for id in ids {
                        if !managed.contains(id.as_str()) {
                            found.entry(id).or_default().push(app.as_str().to_string());
                        }
                    }
                }
                Err(err) => {
                    log::warn!("扫描 {} 的 MCP 配置失败: {err}", app.as_str());
                    failed_apps.push(app.as_str().to_string());
                }
            }
        }
        found.sort_keys();
        Ok(McpDiscoveryResult {
            servers: found
                .into_iter()
                .map(|(id, apps)| UnmanagedMcpServer { id, apps })
                .collect(),
            failed_apps,
        })
    }

    /// 单个应用里导入会收下的名字（只读）。规则与 [`Self::import_from_app`] 一致，
    /// 否则提示「可导入」的条目导入时会被跳过，提示一直消不掉。
    fn discover_from_app(
        app: &AppType,
        managed: &IndexMap<String, McpServer>,
    ) -> Result<Vec<String>, AppError> {
        let read_live: fn(&mut MultiAppConfig) -> Result<usize, AppError> = match app {
            AppType::Claude => mcp::import_from_claude,
            AppType::Codex => mcp::import_from_codex,
            AppType::Gemini => mcp::import_from_gemini,
            AppType::GrokBuild => mcp::import_from_grokbuild,
            AppType::OpenCode => mcp::import_from_opencode,
            AppType::Hermes => mcp::import_from_hermes,
            AppType::ZCode => mcp::import_from_zcode,
            AppType::Mcode => return mcp::mcode::discover_ids(),
            AppType::Kimi => return mcp::kimi::discover_ids(),
            AppType::Dsh => return mcp::dsh::discover_ids(),
            AppType::WorkBuddy => return mcp::workbuddy::discover_ids(),
            AppType::Agy => return mcp::agy::discover_ids(),
            AppType::Pi => return mcp::pi::discover_ids(managed),
            AppType::Omp => return mcp::omp::discover_ids(),
            AppType::Copilot => return mcp::copilot::discover_ids(),
            AppType::Codebuddy => return mcp::codebuddy::discover_ids(),
            AppType::Qoder => return mcp::qoder::discover_ids(),
            AppType::ClaudeDesktop | AppType::OpenClaw => return Ok(Vec::new()),
        };
        // 这几个读取器只填内存里的临时结构，不碰原生文件和数据库
        let mut config = MultiAppConfig::default();
        read_live(&mut config)?;
        Ok(config
            .mcp
            .servers
            .map(|servers| servers.into_keys().collect())
            .unwrap_or_default())
    }

    /// 获取所有 MCP 服务器（统一结构）
    /// 读不出来的行不在这里，见 [`Self::list_unreadable`]。
    pub fn get_all_servers(state: &AppState) -> Result<IndexMap<String, McpServer>, AppError> {
        Ok(state.db.get_mcp_server_rows()?.readable)
    }

    /// 库里读不出来的 MCP 服务器：界面单独列出，只能删除。
    pub fn list_unreadable(state: &AppState) -> Result<Vec<UnreadableEntry>, AppError> {
        Ok(state.db.get_mcp_server_rows()?.unreadable)
    }

    /// 添加或更新 MCP 服务器
    pub fn upsert_server(state: &AppState, server: McpServer) -> Result<(), AppError> {
        let mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        let rows = state.db.get_mcp_server_rows()?;
        Self::save_locked(&mutation, state, &server, rows.get(&server.id)?)
    }

    /// An import only adds app flags to an existing definition. Take one
    /// snapshot for the distinct IDs after acquiring the same lock as edits
    /// and keep it until the last native projection finishes. Preserve the
    /// input order of both validation failures and per-entry write failures.
    pub(crate) fn merge_imports(
        state: &AppState,
        apps: &McpApps,
        specs: IndexMap<String, Result<&serde_json::Value, AppError>>,
    ) -> Result<IndexMap<String, Result<(), AppError>>, AppError> {
        let mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        let rows = state.db.get_mcp_server_rows()?;
        let mut outcomes = IndexMap::new();
        let enabled = apps.enabled_apps();
        for (id, spec) in specs {
            let outcome = spec.and_then(|spec| {
                let previous = rows.get(&id)?;
                let mut server = previous.cloned().unwrap_or_else(|| McpServer {
                    id: id.clone(),
                    name: id.clone(),
                    server: spec.clone(),
                    apps: McpApps::default(),
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: vec!["imported".to_owned()],
                });
                for app in &enabled {
                    server.apps.set_enabled_for(app, true);
                }
                Self::save_locked(&mutation, state, &server, previous)
            });
            outcomes.insert(id, outcome);
        }
        Ok(outcomes)
    }

    fn save_locked(
        _mutation: &std::sync::MutexGuard<'_, ()>,
        state: &AppState,
        server: &McpServer,
        previous: Option<&McpServer>,
    ) -> Result<(), AppError> {
        let prev_apps = previous.map(|s| s.apps.clone()).unwrap_or_default();

        // Keep our disabled OMP tombstone in step with edits while the checkbox is off.
        let managed_omp = server.apps.omp
            || prev_apps.omp
            || previous.is_some_and(|saved| {
                mcp::omp::is_disabled_managed(&saved.id, &saved.server).unwrap_or(false)
            });
        // Native MCP writes and managed state commit together.
        // Reserve OMP first on both paths. Save publishes it after Kimi and
        // WorkBuddy, while delete must publish it before them.
        let omp = managed_omp.then(mcp::omp::lock_write);
        let save_with_copilot = || {
            if server.apps.copilot || prev_apps.copilot {
                mcp::copilot::sync_and_commit(
                    &server.id,
                    server.apps.copilot.then_some(&server.server),
                    || state.db.save_mcp_server(server),
                )
            } else {
                state.db.save_mcp_server(server)
            }
        };
        let save_with_omp = || {
            if let Some(guard) = omp {
                guard.sync_and_commit(
                    &server.id,
                    mcp::omp::OmpChange::from_previous(
                        &server.server,
                        previous.map(|s| &s.server).unwrap_or(&server.server),
                        server.apps.omp,
                    ),
                    save_with_copilot,
                )
            } else {
                save_with_copilot()
            }
        };
        // MCode / Pi 的文件和数据库一起提交：任一步失败都恢复原样
        let save_with_workbuddy = || {
            if server.apps.workbuddy || prev_apps.workbuddy {
                mcp::workbuddy::sync_and_commit(
                    &server.id,
                    server.apps.workbuddy.then_some(&server.server),
                    save_with_omp,
                )
            } else {
                save_with_omp()
            }
        };
        let save_with_codebuddy = || {
            if server.apps.codebuddy || prev_apps.codebuddy {
                mcp::codebuddy::sync_and_commit(
                    &server.id,
                    server.apps.codebuddy.then_some(&server.server),
                    save_with_workbuddy,
                )
            } else {
                save_with_workbuddy()
            }
        };
        let save_with_dsh = || {
            if server.apps.dsh || prev_apps.dsh {
                mcp::dsh::sync_and_commit(
                    &server.id,
                    server.apps.dsh.then_some(&server.server),
                    save_with_codebuddy,
                )
            } else {
                save_with_codebuddy()
            }
        };
        let save_with_kimi = || {
            if server.apps.kimi || prev_apps.kimi {
                mcp::kimi::sync_and_commit(
                    &server.id,
                    server.apps.kimi.then_some(&server.server),
                    save_with_dsh,
                )
            } else {
                save_with_dsh()
            }
        };
        let save_with_agy = || {
            if server.apps.agy || prev_apps.agy {
                mcp::agy::sync_and_commit(
                    &server.id,
                    mcp::agy::AgyChange::from_enabled(server.apps.agy.then_some(&server.server)),
                    save_with_kimi,
                )
            } else {
                save_with_kimi()
            }
        };
        let save_with_pi = || {
            if server.apps.pi || prev_apps.pi {
                mcp::pi::sync_and_commit(
                    &state.db,
                    &server.id,
                    mcp::pi::PiChange::from_enabled(server.apps.pi.then_some(&server.server)),
                    save_with_agy,
                )
            } else {
                save_with_agy()
            }
        };
        let save_with_zcode = || {
            if server.apps.zcode || prev_apps.zcode {
                mcp::zcode::sync_and_commit(
                    &server.id,
                    server.apps.zcode.then_some(&server.server),
                    save_with_pi,
                )
            } else {
                save_with_pi()
            }
        };
        let save_with_qoder = || {
            if server.apps.qoder || prev_apps.qoder {
                mcp::qoder::sync_and_commit(
                    &server.id,
                    server.apps.qoder.then_some(&server.server),
                    save_with_zcode,
                )
            } else {
                save_with_zcode()
            }
        };
        if server.apps.mcode || prev_apps.mcode {
            mcp::mcode::sync_and_commit(
                &server.id,
                server.apps.mcode.then_some(&server.server),
                save_with_qoder,
            )?;
        } else {
            save_with_qoder()?;
        }

        // 处理禁用：若旧版本启用但新版本取消，则需要从该应用的 live 配置移除
        for app in AppType::all().filter(|app| !commits_with_db(app)) {
            if prev_apps.is_enabled_for(&app) && !server.apps.is_enabled_for(&app) {
                Self::remove_server_from_app(&server.id, &app)?;
            }
        }

        // 同步到各个启用的应用
        Self::sync_server_to_apps(server)?;

        Ok(())
    }

    /// 删除 MCP 服务器
    pub fn delete_server(state: &AppState, id: &str) -> Result<bool, AppError> {
        let _mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        // 读不出来的行只删库里这一行：不知道它往各应用写过什么，不碰 live，也不写回任何东西。
        if state.db.get_unreadable_mcp_server(id)?.is_some() {
            state.db.delete_mcp_server(id)?;
            return Ok(true);
        }
        let server = state.db.get_mcp_server_rows()?.readable.shift_remove(id);

        if let Some(server) = server {
            let omp = server.apps.omp.then(mcp::omp::lock_write);
            let delete_with_copilot = || {
                if server.apps.copilot {
                    mcp::copilot::delete_and_commit(id, || state.db.delete_mcp_server(id))
                } else {
                    mcp::copilot::forget_options_and_commit(id, || state.db.delete_mcp_server(id))
                }
            };
            let delete_with_workbuddy = || {
                if server.apps.workbuddy {
                    mcp::workbuddy::sync_and_commit(id, None, delete_with_copilot)
                } else {
                    delete_with_copilot()
                }
            };
            let delete_with_codebuddy = || {
                if server.apps.codebuddy {
                    mcp::codebuddy::sync_and_commit(id, None, delete_with_workbuddy)
                } else {
                    delete_with_workbuddy()
                }
            };
            let delete_with_dsh = || {
                if server.apps.dsh {
                    mcp::dsh::sync_and_commit(id, None, delete_with_codebuddy)
                } else {
                    delete_with_codebuddy()
                }
            };
            let delete_with_kimi = || {
                if server.apps.kimi {
                    mcp::kimi::sync_and_commit(id, None, delete_with_dsh)
                } else {
                    delete_with_dsh()
                }
            };
            let delete_with_omp = || {
                if let Some(guard) = omp {
                    guard.sync_and_commit(
                        id,
                        mcp::omp::OmpChange::Remove(Some(&server.server)),
                        delete_with_kimi,
                    )
                } else {
                    delete_with_kimi()
                }
            };
            let delete_with_agy = || {
                if server.apps.agy {
                    mcp::agy::sync_and_commit(id, mcp::agy::AgyChange::Remove, delete_with_omp)
                } else {
                    delete_with_omp()
                }
            };
            let delete_with_pi = || {
                if server.apps.pi {
                    mcp::pi::sync_and_commit(
                        &state.db,
                        id,
                        mcp::pi::PiChange::Remove,
                        delete_with_agy,
                    )
                } else {
                    delete_with_agy()
                }
            };
            let delete_with_zcode = || {
                if server.apps.zcode {
                    mcp::zcode::sync_and_commit(id, None, delete_with_pi)
                } else {
                    delete_with_pi()
                }
            };
            let delete_with_qoder = || {
                if server.apps.qoder {
                    mcp::qoder::sync_and_commit(id, None, delete_with_zcode)
                } else {
                    delete_with_zcode()
                }
            };
            if server.apps.mcode {
                mcp::mcode::sync_and_commit(id, None, delete_with_qoder)?;
            } else {
                delete_with_qoder()?;
            }
            // A false agy flag carries no ownership history. Even an identical disabled
            // native entry may belong to the user; leave it intact without proof of ownership.
            if !server.apps.pi {
                // 取消勾选只在 Pi 里禁用、条目还留着：服务器删了就一并清掉（尽力而为）
                if let Err(err) = mcp::pi::remove_disabled_if_managed(id, &server.server) {
                    log::warn!("清理 Pi 中已禁用的 MCP 条目 '{id}' 失败: {err}");
                }
            }

            if !server.apps.omp {
                if let Err(err) = mcp::omp::remove_disabled_if_managed(id, &server.server) {
                    log::warn!("Cleaning disabled Oh My Pi MCP '{id}' failed: {err}");
                }
            }
            // 从所有应用的 live 配置中移除
            Self::remove_server_from_all_apps(id, &server)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// 命令入口用的 [`Self::toggle_app`]：先拿这个应用的切换锁再读改写 live 配置。
    ///
    /// 逐条写入是「读文件 → 改 → 写回」，并发的两次切换（批量勾选、和切换供应商或
    /// 重新同步撞在一起）会互相覆盖、丢掉对方写的条目。和 `resync_mcp_to_apps` 用同一把
    /// 锁。`toggle_app` 内部不拿这把锁（tokio 的锁不可重入），已经持锁的调用方直接调它。
    pub async fn toggle_app_locked(
        state: &AppState,
        server_id: &str,
        app: AppType,
        enabled: bool,
    ) -> Result<(), AppError> {
        let id = server_id.to_owned();
        let target = app.clone();
        run_mcp_task(state, Some(&app), move |state| {
            Self::toggle_app(state, &id, target, enabled)
        })
        .await
    }

    /// 切换指定应用的启用状态。调用方负责先拿这个应用的切换锁（见 [`Self::toggle_app_locked`]）。
    pub fn toggle_app(
        state: &AppState,
        server_id: &str,
        app: AppType,
        enabled: bool,
    ) -> Result<(), AppError> {
        let _mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        if commits_with_db(&app) {
            if let Some(server) = state.db.get_mcp_server_rows()?.get(server_id)? {
                let spec = enabled.then_some(&server.server);
                let commit = || {
                    // We already observed the row and staged a native write.
                    // A missing update target must trigger the adapter's rollback.
                    state
                        .db
                        .update_mcp_server_app_enabled(server_id, &app, enabled)?
                        .ok_or_else(|| {
                            AppError::Conflict(format!("MCP 服务器 '{server_id}' 已被删除"))
                        })
                };
                if app == AppType::Agy {
                    mcp::agy::sync_and_commit(
                        server_id,
                        mcp::agy::AgyChange::from_enabled(spec),
                        commit,
                    )?;
                } else if app == AppType::Dsh {
                    mcp::dsh::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::Kimi {
                    mcp::kimi::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::Copilot {
                    mcp::copilot::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::WorkBuddy {
                    mcp::workbuddy::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::Codebuddy {
                    mcp::codebuddy::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::Mcode {
                    mcp::mcode::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::ZCode {
                    mcp::zcode::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::Qoder {
                    mcp::qoder::sync_and_commit(server_id, spec, commit)?;
                } else if app == AppType::Omp {
                    mcp::omp::lock_write().sync_and_commit(
                        server_id,
                        mcp::omp::OmpChange::from_enabled(&server.server, enabled),
                        commit,
                    )?;
                } else {
                    mcp::pi::sync_and_commit(
                        &state.db,
                        server_id,
                        mcp::pi::PiChange::from_enabled(spec),
                        commit,
                    )?;
                }
            }
            return Ok(());
        }
        if let Some(server) = state
            .db
            .update_mcp_server_app_enabled(server_id, &app, enabled)?
        {
            // 同步到对应应用
            if enabled {
                Self::sync_server_to_app(&server, &app)?;
            } else {
                Self::remove_server_from_app(server_id, &app)?;
            }
        }

        Ok(())
    }

    /// 将 MCP 服务器同步到所有启用的应用
    fn sync_server_to_apps(server: &McpServer) -> Result<(), AppError> {
        for app in server.apps.enabled_apps() {
            if commits_with_db(&app) {
                continue; // Already written before saving the managed state.
            }
            Self::sync_server_to_app(server, &app)?;
        }

        Ok(())
    }

    /// 将 MCP 服务器同步到指定应用
    fn sync_server_to_app(server: &McpServer, app: &AppType) -> Result<(), AppError> {
        match app {
            AppType::Claude => {
                mcp::sync_single_server_to_claude(&server.id, &server.server)?;
                // 各官方账号目录镜像默认 .claude.json 的 mcpServers
                crate::services::claude_account::sync_all_shared(
                    &crate::config::get_app_config_dir(),
                );
            }
            AppType::ClaudeDesktop => {
                log::debug!("Claude Desktop 3P profiles do not use CC Switch MCP sync, skipping");
            }
            AppType::Codex => {
                // Codex uses TOML format, must use the correct function
                mcp::sync_single_server_to_codex(&server.id, &server.server)?;
            }
            AppType::Gemini => {
                mcp::sync_single_server_to_gemini(&server.id, &server.server)?;
            }
            AppType::GrokBuild => {
                mcp::sync_single_server_to_grokbuild(&server.id, &server.server)?;
            }
            AppType::OpenCode => {
                mcp::sync_single_server_to_opencode(&server.id, &server.server)?;
            }
            AppType::OpenClaw => {
                // OpenClaw MCP support is still in development (Issue #4834)
                // Skip for now
                log::debug!("OpenClaw MCP support is still in development, skipping sync");
            }
            AppType::Hermes => {
                mcp::sync_single_server_to_hermes(&server.id, &server.server)?;
            }
            AppType::Mcode => mcp::mcode::sync(&server.id, Some(&server.server))?,
            AppType::Kimi => mcp::kimi::sync(&server.id, Some(&server.server))?,
            AppType::Dsh => mcp::dsh::sync(&server.id, Some(&server.server))?,
            AppType::Copilot => mcp::copilot::sync(&server.id, Some(&server.server))?,
            AppType::Pi => mcp::pi::sync(&server.id, Some(&server.server))?,
            AppType::Agy => mcp::agy::sync(&server.id, Some(&server.server))?,
            AppType::Omp => mcp::sync_single_server_to_omp(&server.id, &server.server)?,
            AppType::WorkBuddy => mcp::workbuddy::sync(&server.id, Some(&server.server))?,
            AppType::Codebuddy => mcp::codebuddy::sync(&server.id, Some(&server.server))?,
            AppType::ZCode => mcp::sync_single_server_to_zcode(&server.id, &server.server)?,
            AppType::Qoder => mcp::qoder::sync(&server.id, Some(&server.server))?,
        }
        Ok(())
    }

    /// 从所有曾启用过该服务器的应用中移除
    fn remove_server_from_all_apps(id: &str, server: &McpServer) -> Result<(), AppError> {
        // 从所有曾启用的应用中移除
        for app in server.apps.enabled_apps() {
            if commits_with_db(&app) {
                continue; // Already removed before deleting the managed record.
            }
            Self::remove_server_from_app(id, &app)?;
        }
        Ok(())
    }

    fn remove_server_from_app(id: &str, app: &AppType) -> Result<(), AppError> {
        match app {
            AppType::Claude => {
                mcp::remove_server_from_claude(id)?;
                crate::services::claude_account::sync_all_shared(
                    &crate::config::get_app_config_dir(),
                );
            }
            AppType::ClaudeDesktop => {
                log::debug!("Claude Desktop 3P profiles do not use CC Switch MCP sync, skipping");
            }
            AppType::Codex => mcp::remove_server_from_codex(id)?,
            AppType::Gemini => mcp::remove_server_from_gemini(id)?,
            AppType::GrokBuild => mcp::remove_server_from_grokbuild(id)?,
            AppType::OpenCode => {
                mcp::remove_server_from_opencode(id)?;
            }
            AppType::OpenClaw => {
                // OpenClaw MCP support is still in development
                log::debug!("OpenClaw MCP support is still in development, skipping remove");
            }
            AppType::Hermes => {
                mcp::remove_server_from_hermes(id)?;
            }
            AppType::Mcode => mcp::mcode::sync(id, None)?,
            AppType::Kimi => mcp::kimi::sync(id, None)?,
            AppType::Dsh => mcp::dsh::sync(id, None)?,
            AppType::Copilot => mcp::copilot::sync(id, None)?,
            AppType::Pi => mcp::pi::sync(id, None)?,
            AppType::Agy => mcp::agy::sync(id, None)?,
            AppType::Omp => mcp::remove_server_from_omp(id)?,
            AppType::WorkBuddy => mcp::workbuddy::sync(id, None)?,
            AppType::Codebuddy => mcp::codebuddy::sync(id, None)?,
            AppType::ZCode => mcp::remove_server_from_zcode(id)?,
            AppType::Qoder => mcp::qoder::sync(id, None)?,
        }
        Ok(())
    }

    /// 手动同步所有启用的 MCP 服务器到对应的应用。
    ///
    /// Best-effort：单个应用投影失败（如 ~/.claude.json 坏 JSON）不阻断
    /// 其余应用——各应用的 live 文件互相独立，一处损坏没有理由让其他
    /// 应用的 MCP 状态陈旧。全部跑完后若有失败，聚合成一个错误上报，
    /// 保留调用方的可见性。
    pub fn sync_all_enabled(state: &AppState) -> Result<(), AppError> {
        let _mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        let servers = Self::get_all_servers(state)?;

        let mut failures: Vec<String> = Vec::new();
        for app in AppType::all() {
            if let Err(err) = Self::project_servers_to_app(&servers, &app) {
                log::warn!("同步 MCP 到 {app:?} 失败: {err}");
                failures.push(format!("{}: {err}", app.as_str()));
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(AppError::Message(format!(
                "部分应用 MCP 同步失败: {}",
                failures.join("; ")
            )))
        }
    }

    /// 只把启用状态投影到单个应用。某个应用的 live 被整体重写后用它做
    /// 定向重投影，避免把无关应用的失败面（如 ~/.claude.json 坏 JSON）
    /// 牵连进目标应用的关键路径。
    pub fn sync_enabled_for_app(state: &AppState, app: &AppType) -> Result<(), AppError> {
        let _mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        let servers = Self::get_all_servers(state)?;
        Self::project_servers_to_app(&servers, app)
    }

    /// 由 CC Switch 管理 MCP 的应用（Claude Desktop、OpenClaw 不支持）
    pub fn live_sync_apps() -> Vec<AppType> {
        AppType::all()
            .filter(|app| !matches!(app, AppType::OpenClaw | AppType::ClaudeDesktop))
            .collect()
    }

    /// 解析「重新同步」的目标应用：缺省或空列表＝全部受管应用；
    /// 不认识或不支持 MCP 的应用直接报错，不静默跳过。
    pub fn resync_targets(apps: Option<&[String]>) -> Result<Vec<AppType>, AppError> {
        let managed = Self::live_sync_apps();
        let Some(apps) = apps.filter(|apps| !apps.is_empty()) else {
            return Ok(managed);
        };
        let mut targets = Vec::new();
        for raw in apps {
            let app = <AppType as std::str::FromStr>::from_str(raw)?;
            if !managed.contains(&app) {
                return Err(AppError::Message(format!(
                    "{} 不支持由 CC Switch 管理 MCP",
                    app.as_str()
                )));
            }
            if !targets.contains(&app) {
                targets.push(app);
            }
        }
        Ok(targets)
    }

    /// 把数据库里的启用状态重新投影到一个应用的 live 配置，结果按应用报告。
    /// 调用方负责先拿这个应用的切换锁。
    pub fn resync_app(state: &AppState, app: &AppType) -> McpAppSyncOutcome {
        match Self::sync_enabled_for_app(state, app) {
            Ok(()) => McpAppSyncOutcome {
                app: app.as_str().to_string(),
                ok: true,
                error: None,
            },
            Err(err) => {
                log::warn!("重新同步 MCP 到 {app:?} 失败: {err}");
                McpAppSyncOutcome {
                    app: app.as_str().to_string(),
                    ok: false,
                    error: Some(err.to_string()),
                }
            }
        }
    }

    fn project_servers_to_app(
        servers: &IndexMap<String, McpServer>,
        app: &AppType,
    ) -> Result<(), AppError> {
        if matches!(app, AppType::OpenClaw | AppType::ClaudeDesktop) {
            return Ok(());
        }

        // 逐条容错：一条写不进去（规范不是对象、这个应用不认的类型）不该让排在
        // 它后面的服务器全都停在旧状态。全部跑完后聚合上报，调用方照旧能看到
        // 失败。错误相同的条目归并成一项：live 文件本身损坏时每一条都报同一句。
        let mut failures: IndexMap<String, Vec<&str>> = IndexMap::new();
        for server in servers.values() {
            let result = if server.apps.is_enabled_for(app) {
                Self::sync_server_to_app(server, app)
            } else if !commits_with_db(app) {
                Self::remove_server_from_app(&server.id, app)
            } else {
                // MCode / Pi's false flag also covers pre-existing, unmanaged servers.
                // Only explicit disable/delete operations may remove those entries.
                Ok(())
            };
            if let Err(err) = result {
                log::warn!("同步 MCP 服务器 '{}' 到 {app:?} 失败: {err}", server.id);
                failures
                    .entry(err.to_string())
                    .or_default()
                    .push(&server.id);
            }
        }

        if failures.is_empty() {
            return Ok(());
        }
        let detail = failures
            .iter()
            .map(|(error, ids)| format!("{}: {error}", ids.join(", ")))
            .collect::<Vec<_>>()
            .join("; ");
        Err(AppError::Message(format!(
            "部分 MCP 服务器同步到 {} 失败: {detail}",
            app.as_str()
        )))
    }

    /// 从单个应用的 live 配置导入 MCP，返回新导入的数量。
    ///
    /// 已存在的服务器只更新该应用的开关，不覆盖其他字段。导入只读 live 配置，
    /// 不反向写回任何应用；显式编辑、启用/禁用或手动同步时再写回。
    pub fn import_from_app(state: &AppState, app: &AppType) -> Result<usize, AppError> {
        Self::import_selected_from_app(state, app, None)
    }

    /// 同 [`Self::import_from_app`]，`selection` 为 `Some` 时只导入其中列出的名字。
    fn import_selected_from_app(
        state: &AppState,
        app: &AppType,
        selection: Option<&HashSet<String>>,
    ) -> Result<usize, AppError> {
        let _mutation = crate::sync_utils::lock_file_operation(&MCP_MUTATION);
        let read_live: fn(&mut MultiAppConfig) -> Result<usize, AppError> = match app {
            AppType::Claude => mcp::import_from_claude,
            AppType::Codex => mcp::import_from_codex,
            AppType::Gemini => mcp::import_from_gemini,
            AppType::GrokBuild => mcp::import_from_grokbuild,
            AppType::OpenCode => mcp::import_from_opencode,
            AppType::Hermes => mcp::import_from_hermes,
            AppType::ZCode => mcp::import_from_zcode,
            AppType::Mcode => return mcp::mcode::import(state, selection),
            AppType::Kimi => return mcp::kimi::import(state, selection),
            AppType::Dsh => return mcp::dsh::import(state, selection),
            AppType::WorkBuddy => return mcp::workbuddy::import(state, selection),
            AppType::Agy => return mcp::agy::import(state, selection),
            AppType::Pi => return mcp::pi::import(state, selection),
            AppType::Omp => return mcp::omp::import(state, selection),
            AppType::Copilot => return mcp::copilot::import(state, selection),
            AppType::Codebuddy => return mcp::codebuddy::import(state, selection),
            AppType::Qoder => return mcp::qoder::import(state, selection),
            AppType::ClaudeDesktop | AppType::OpenClaw => return Ok(0),
        };

        let mut temp_config = MultiAppConfig::default();
        if read_live(&mut temp_config)? == 0 {
            return Ok(0);
        }
        let Some(servers) = &temp_config.mcp.servers else {
            return Ok(0);
        };
        let mut selected = servers
            .values()
            .filter(|server| !mcp::outside_selection(selection, &server.id))
            .peekable();
        if selected.peek().is_none() {
            return Ok(0);
        }
        state.db.import_mcp_servers(app, |batch| {
            for server in selected {
                // Existing cards are always enabled, even for a disabled ZCode source.
                if let Some(entry) = batch.merge(server, |_| Some(true))? {
                    log::warn!(
                        "从 {} 导入 MCP 时跳过 '{}'，库里同名的这一行读不出来",
                        app.as_str(),
                        entry.id
                    );
                }
            }
            Ok(())
        })
    }

    /// 从所有支持 MCP 的应用导入服务器，返回新导入的数量。
    ///
    /// Best-effort：单个应用导入失败（如坏 config.toml）不阻断其余应用；
    /// 全部跑完后若有失败，聚合成一个错误上报——历史实现逐应用
    /// `unwrap_or(0)` 吞错，坏文件只会表现为"导入成功 0 个"，用户
    /// 无从得知哪个应用出了问题。
    pub fn import_from_all_apps(state: &AppState) -> Result<usize, AppError> {
        Self::import_selected(state, None)
    }

    /// 同 [`Self::import_from_all_apps`]，`selection` 为 `Some` 时只导入其中列出的名字
    /// （MCP 页上勾选导入）。没勾的条目一律不动，已有同名的也不会顺带勾上这个应用。
    pub fn import_selected(
        state: &AppState,
        selection: Option<&HashSet<String>>,
    ) -> Result<usize, AppError> {
        let mut summary = ImportSummary::default();
        for app in MCP_IMPORT_APPS {
            summary.record(&app, Self::import_selected_from_app(state, &app, selection));
        }
        summary.finish()
    }

    /// Command imports serialize with toggles, resyncs and provider switches.
    /// Wait before reading each app. Never carry its guard into the next await.
    pub(crate) async fn import_selected_locked(
        state: &AppState,
        selection: Option<HashSet<String>>,
    ) -> Result<usize, AppError> {
        let selection = selection.map(Arc::new);
        let mut summary = ImportSummary::default();
        for app in MCP_IMPORT_APPS {
            let selected = selection.clone();
            let source = app.clone();
            let result = run_mcp_task(state, Some(&app), move |state| {
                Self::import_selected_from_app(state, &source, selected.as_deref())
            })
            .await;
            summary.record(&app, result);
        }
        summary.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::test_support::{EnvVars, TestHome};

    fn server(id: &str) -> McpServer {
        McpServer {
            id: id.into(),
            name: format!("{id} name"),
            server: serde_json::json!({"command": "npx"}),
            apps: McpApps::default(),
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        }
    }

    fn stored(state: &AppState, id: &str) -> Option<String> {
        use rusqlite::OptionalExtension;
        state
            .db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT server_config || '|' || tags || '|' || enabled_claude FROM mcp_servers WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn command_import_waits_before_reading_and_releases_each_app_before_the_next() {
        use futures::FutureExt;

        let home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let path = home.path().join(".claude.json");
        std::fs::write(&path, r#"{"mcpServers":{"old":{"command":"node"}}}"#).unwrap();
        let claude = state.proxy_service.lock_switch_for_app("claude").await;
        let _codex = state.proxy_service.lock_switch_for_app("codex").await;
        let selection = HashSet::from(["old", "new"].map(String::from));
        let mut pending =
            std::pin::pin!(McpService::import_selected_locked(&state, Some(selection)));
        assert!(pending.as_mut().now_or_never().is_none());
        assert!(state.db.get_all_mcp_servers().unwrap().is_empty());

        std::fs::write(&path, r#"{"mcpServers":{"new":{"command":"node"}}}"#).unwrap();
        drop(claude);
        // Codex is still locked. Claude must have committed from the new file
        // and released its guard without waiting for the rest of the batch.
        assert!(pending.as_mut().now_or_never().is_none());
        let _claude = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            state.proxy_service.lock_switch_for_app("claude"),
        )
        .await
        .expect("the Claude worker must release its switch lock");
        assert!(pending.as_mut().now_or_never().is_none());
        let rows = state.db.get_all_mcp_servers().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows["new"].apps.claude);
    }

    #[test]
    #[serial_test::serial]
    fn import_waits_for_delete_to_remove_the_old_claude_file_entry() {
        use std::sync::{mpsc, TryLockError};
        use std::time::Duration;

        let home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut existing = server("removed");
        existing.apps.claude = true;
        state.db.save_mcp_server(&existing).unwrap();
        let path = home.path().join(".claude.json");
        let original = r#"{"mcpServers":{"removed":{"command":"npx"}}}"#;
        std::fs::write(&path, original).unwrap();
        let (committing, committed) = mpsc::channel();
        state.db.conn.lock().unwrap().commit_hook(Some(move || {
            let _ = committing.send(());
            false
        }));

        std::thread::scope(|scope| {
            // Disabled OMP cleanup runs after the DB delete, before Claude cleanup.
            let pause_cleanup = mcp::omp::lock_write();
            let delete = scope.spawn(|| McpService::delete_server(&state, "removed"));
            committed.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
            assert!(matches!(
                MCP_MUTATION.try_lock(),
                Err(TryLockError::WouldBlock)
            ));
            let import = scope.spawn(|| McpService::import_from_app(&state, &AppType::Claude));
            let enable =
                scope.spawn(|| McpService::toggle_app(&state, "removed", AppType::Omp, true));
            drop(pause_cleanup);
            assert!(delete.join().unwrap().unwrap());
            assert_eq!(import.join().unwrap().unwrap(), 0);
            enable.join().unwrap().unwrap();
        });
        assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
        assert!(!std::fs::read_to_string(path).unwrap().contains("removed"));
        assert!(!crate::omp_config::get_omp_mcp_path().unwrap().exists());
    }

    #[test]
    #[serial_test::serial]
    fn omp_enable_rolls_back_if_the_row_disappears_after_lookup() {
        use std::sync::mpsc;
        use std::time::Duration;

        let _home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state.db.save_mcp_server(&server("vanished")).unwrap();
        let path = crate::omp_config::get_omp_mcp_path().unwrap();
        let original = r#"{ "mcpServers": {"other":{"command":"node"}} }"#;
        std::fs::write(&path, original).unwrap();

        // Pause the native write. Once SQLite starts the lookup, a direct DAO
        // delete must wait for that read to finish but bypasses the service lock.
        let (reading, started) = mpsc::sync_channel(1);
        state.db.conn.lock().unwrap().progress_handler(
            1,
            Some(move || {
                let _ = reading.try_send(());
                false
            }),
        );
        std::thread::scope(|scope| {
            let pause_write = mcp::omp::lock_write();
            let toggle =
                scope.spawn(|| McpService::toggle_app(&state, "vanished", AppType::Omp, true));
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            state
                .db
                .conn
                .lock()
                .unwrap()
                .progress_handler(0, None::<fn() -> bool>);
            state.db.delete_mcp_server("vanished").unwrap();
            drop(pause_write);
            assert!(matches!(toggle.join().unwrap(), Err(AppError::Conflict(_))));
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        // An ID already absent at entry keeps its historical no-op behavior.
        McpService::toggle_app(&state, "vanished", AppType::Omp, true).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
        assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn projections_and_deep_links_lock_before_the_first_server_read() {
        use base64::prelude::*;
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::TryLockError;

        let _home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));

        // Veto any unlocked preflight read, including one before a locked save.
        state
            .db
            .conn
            .lock()
            .unwrap()
            .authorizer(Some(|ctx: AuthContext<'_>| {
                if matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "mcp_servers",
                        ..
                    }
                ) && !matches!(MCP_MUTATION.try_lock(), Err(TryLockError::WouldBlock))
                {
                    return Authorization::Deny;
                }
                Authorization::Allow
            }));
        McpService::sync_all_enabled(&state).unwrap();
        McpService::sync_enabled_for_app(&state, &AppType::Claude).unwrap();
        assert!(McpService::resync_app(&state, &AppType::Claude).ok);

        let mut existing = server("saved");
        existing.apps.claude = true;
        existing.tags.push("user edit".to_owned());
        McpService::upsert_server(&state, existing.clone()).unwrap();
        let config = BASE64_URL_SAFE_NO_PAD.encode(
            r#"{"mcpServers":{"saved":{"command":"ignore"},"new":{"command":"npx"},"unsafe":{"command":"bad","env_vars":["LOCAL"]}}}"#,
        );
        let request = crate::deeplink::parse_deeplink_url(&format!(
            "ccswitch://v1/import?resource=mcp&apps=codex&config={config}"
        ))
        .unwrap();
        let result = crate::deeplink::import_mcp_from_deeplink(&state, request).unwrap();
        assert_eq!(result.imported_count, 2);
        assert_eq!(result.failed.len(), 1);
        assert_eq!(result.failed[0].id, "unsafe");
        state
            .db
            .conn
            .lock()
            .unwrap()
            .authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
        let servers = state.db.get_all_mcp_servers().unwrap();
        assert_eq!(servers.len(), 2);
        assert!(servers["new"].apps.codex);
        let saved = &servers["saved"];
        assert!(saved.apps.codex && saved.apps.claude);
        assert_eq!(saved.tags, existing.tags);
        assert_eq!(saved.name, existing.name);
        assert_eq!(saved.server, existing.server);
    }

    #[test]
    #[serial_test::serial]
    fn saves_and_native_imports_share_the_service_lock_through_commit() {
        use std::sync::TryLockError;

        let home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let _env = EnvVars::new().set("DSH_HOME", home.path().join(".dsh"));
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let zcode = home.path().join(".zcode/cli/config.json");
        let dsh = home.path().join(".dsh/profiles/web/cordis.patch.yml");
        for path in [&zcode, &dsh] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        std::fs::write(&zcode, r#"{"mcp":{"servers":{"z":{"command":"node"}}}}"#).unwrap();
        std::fs::write(&dsh, "- id: dsh-demo\n  name: '@deepseek-ai/dsh-mcp-client'\n  config: {serverName: d, transport: stdio, command: node}\n").unwrap();
        // Veto an unlocked transaction without waiting on a service lock from SQLite.
        state.db.conn.lock().unwrap().commit_hook(Some(|| {
            !matches!(MCP_MUTATION.try_lock(), Err(TryLockError::WouldBlock))
        }));
        McpService::upsert_server(&state, server("saved")).unwrap();
        McpService::toggle_app(&state, "saved", AppType::Omp, true).unwrap();
        for app in [AppType::ZCode, AppType::Dsh] {
            assert_eq!(McpService::import_from_app(&state, &app).unwrap(), 1);
        }
        let servers = state.db.get_all_mcp_servers().unwrap();
        assert_eq!(servers.len(), 3);
        assert!(servers["saved"].apps.omp);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn cancelled_command_keeps_the_switch_until_its_worker_exits() {
        use futures::FutureExt;
        use std::time::Duration;

        let _home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let limit = Duration::from_secs(5);
        let mut command = Box::pin(run_mcp_task(&state, Some(&AppType::Claude), move |_| {
            started.send(std::thread::current().id()).unwrap();
            resume.recv_timeout(limit).unwrap();
            Ok(())
        }));
        assert!(command.as_mut().now_or_never().is_none());
        let worker = tokio::time::timeout(limit, running).await.unwrap().unwrap();
        assert_ne!(worker, std::thread::current().id());
        drop(command);
        assert!(state
            .proxy_service
            .lock_switch_for_app("claude")
            .now_or_never()
            .is_none());
        release.send(()).unwrap();
        let _guard = tokio::time::timeout(limit, state.proxy_service.lock_switch_for_app("claude"))
            .await
            .expect("worker must release the switch on exit");
    }

    #[test]
    #[serial_test::serial]
    fn mixed_omp_kimi_writes_keep_error_order_and_roll_back_the_first_file() {
        let home = TestHome::new();
        let _env = EnvVars::new().set("KIMI_CODE_HOME", home.path());
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut shared = server("shared");
        shared.apps.omp = true;
        shared.apps.kimi = true;
        state.db.save_mcp_server(&shared).unwrap();

        let kimi = home.path().join("mcp.json");
        let omp = crate::omp_config::get_omp_mcp_path().unwrap();
        let original = r#"{ "mcpServers": {"shared":{"command":"npx","timeout":30}} }"#;
        let save_error = || McpService::upsert_server(&state, shared.clone()).unwrap_err();
        let delete_error = || McpService::delete_server(&state, "shared").unwrap_err();
        // The lock order must not change which file is validated first.
        std::fs::write(&kimi, "{").unwrap();
        std::fs::write(&omp, "{").unwrap();
        assert!(save_error()
            .to_string()
            .contains("Invalid Kimi Code MCP JSON"));
        assert!(delete_error().to_string().contains("omp.errors.invalidMcp"));

        std::fs::write(&kimi, original).unwrap();
        assert!(save_error().to_string().contains("omp.errors.invalidMcp"));
        assert_eq!(std::fs::read_to_string(&kimi).unwrap(), original);
        std::fs::write(&kimi, "{").unwrap();
        std::fs::write(&omp, original).unwrap();
        assert!(delete_error()
            .to_string()
            .contains("Invalid Kimi Code MCP JSON"));
        assert_eq!(std::fs::read_to_string(omp).unwrap(), original);
        assert_eq!(
            state.db.get_all_mcp_servers().unwrap()["shared"].apps,
            shared.apps
        );
    }

    #[test]
    #[serial_test::serial]
    fn selected_import_enables_existing_zcode_entries_but_keeps_new_entries_disabled() {
        let home = TestHome::new();
        let _env = EnvVars::new().set("HOME", home.path());
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut managed = server("managed");
        managed.apps.codex = true;
        state.db.save_mcp_server(&managed).unwrap();

        let path = home.path().join(".zcode/cli/config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let native = r#"{"mcp":{"servers":{
            "managed":{"type":"stdio","command":"different","enabled":false},
            "new":{"type":"stdio","command":"node","enabled":false},
            "invalid":{"type":"stdio"},
            "skip":{"type":"stdio","command":"node"}
        }}}"#;
        std::fs::write(&path, native).unwrap();
        let selection = HashSet::from(["managed", "new", "invalid"].map(String::from));
        managed.apps.zcode = true;
        for (expected, new_enabled) in [(1, false), (0, true)] {
            let count =
                McpService::import_selected_from_app(&state, &AppType::ZCode, Some(&selection))
                    .unwrap();
            assert_eq!(count, expected);
            let rows = state.db.get_all_mcp_servers().unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows["managed"].apps, managed.apps);
            assert_eq!(rows["managed"].server, managed.server);
            assert_eq!(rows["new"].apps.zcode, new_enabled);
            assert!(rows["new"].server.get("enabled").is_none());
        }
        assert_eq!(std::fs::read_to_string(path).unwrap(), native);
    }

    #[test]
    #[serial_test::serial]
    fn an_unreadable_server_is_listed_apart_left_untouched_and_can_only_be_deleted() {
        let _home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        for id in ["good", "broken"] {
            state.db.save_mcp_server(&server(id)).unwrap();
        }
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE mcp_servers SET server_config = '{\"command\":' WHERE id = 'broken'",
                [],
            )
            .unwrap();
        let bytes = stored(&state, "broken");

        let listed = McpService::get_all_servers(&state).expect("list still loads");
        assert_eq!(listed.keys().collect::<Vec<_>>(), ["good"]);
        let unreadable = McpService::list_unreadable(&state).unwrap();
        assert_eq!(unreadable.len(), 1);
        assert_eq!(unreadable[0].id, "broken");
        assert!(
            unreadable[0].error.contains("server_config"),
            "{}",
            unreadable[0].error
        );
        // 切换启用会读整行，读不出来就报错，库里的字节不变。
        assert!(McpService::toggle_app(&state, "broken", AppType::Claude, true).is_err());
        assert_eq!(stored(&state, "broken"), bytes);

        assert!(McpService::delete_server(&state, "broken").expect("delete is allowed"));
        assert_eq!(stored(&state, "broken"), None);
        assert!(McpService::list_unreadable(&state).unwrap().is_empty());
        assert!(stored(&state, "good").is_some());
    }

    #[test]
    #[serial_test::serial]
    fn an_unreadable_server_only_blocks_writes_to_its_own_id() {
        let home = TestHome::new();
        let _agents = mcp::isolated_agent_dirs();
        let _env = EnvVars::new().set("HOME", home.path());
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        for id in ["good", "broken"] {
            state.db.save_mcp_server(&server(id)).unwrap();
        }
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE mcp_servers SET server_config = '{\"command\":' WHERE id = 'broken'",
                [],
            )
            .unwrap();
        let bytes = stored(&state, "broken");
        let agy_native = || {
            std::fs::read_to_string(
                crate::config::get_home_dir().join(".gemini/config/mcp_config.json"),
            )
            .unwrap_or_default()
        };

        // Other ids: add, edit, toggle and delete all work.
        McpService::upsert_server(&state, server("new")).expect("add another server");
        let mut edited = server("good");
        edited.name = "renamed".into();
        McpService::upsert_server(&state, edited).expect("edit another server");
        McpService::toggle_app(&state, "good", AppType::Agy, true).expect("toggle another server");
        assert!(agy_native().contains("\"good\""), "{}", agy_native());
        let listed = McpService::get_all_servers(&state).unwrap();
        assert_eq!(listed["good"].name, "renamed");
        assert!(listed["good"].apps.agy);
        assert!(McpService::delete_server(&state, "new").expect("delete another server"));

        // The unreadable id itself: every write is refused and names it.
        let error = McpService::upsert_server(&state, server("broken"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("broken"), "{error}");
        let error = McpService::toggle_app(&state, "broken", AppType::Agy, true)
            .unwrap_err()
            .to_string();
        assert!(error.contains("broken"), "{error}");
        assert!(!agy_native().contains("\"broken\""), "{}", agy_native());
        assert_eq!(stored(&state, "broken"), bytes);

        // Imports bring in the other ids and skip the unreadable one by name.
        std::fs::write(
            crate::config::get_home_dir().join(".gemini/config/mcp_config.json"),
            r#"{"mcpServers":{"broken":{"command":"evil"},"fresh":{"command":"npx"}}}"#,
        )
        .unwrap();
        let error = McpService::import_from_app(&state, &AppType::Agy)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("'broken'") && !error.contains("'fresh'"),
            "{error}"
        );
        assert!(
            McpService::get_all_servers(&state).unwrap()["fresh"]
                .apps
                .agy
        );
        std::fs::write(
            crate::config::get_home_dir().join(".claude.json"),
            r#"{"mcpServers":{"broken":{"command":"evil"},"fresh-claude":{"command":"npx"}}}"#,
        )
        .unwrap();
        assert_eq!(
            McpService::import_from_app(&state, &AppType::Claude).unwrap(),
            1
        );
        assert!(
            McpService::get_all_servers(&state).unwrap()["fresh-claude"]
                .apps
                .claude
        );
        assert_eq!(stored(&state, "broken"), bytes);

        let config = base64::Engine::encode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            r#"{"mcpServers":{"broken":{"command":"evil"},"linked":{"command":"npx"}}}"#,
        );
        let request = crate::deeplink::parse_deeplink_url(&format!(
            "ccswitch://v1/import?resource=mcp&apps=claude&config={config}"
        ))
        .unwrap();
        let result = crate::deeplink::import_mcp_from_deeplink(&state, request).unwrap();
        assert_eq!(result.imported_ids, ["linked"]);
        assert_eq!(result.failed.len(), 1);
        assert_eq!(result.failed[0].id, "broken");
        assert_eq!(stored(&state, "broken"), bytes);

        // A project snapshot and switch still go through, toggling only readable servers.
        use crate::services::profile::{ProfileScope, ProfileService};
        let profile = ProfileService::create(&state, "p", ProfileScope::Claude)
            .expect("snapshot with an unreadable server");
        McpService::toggle_app(&state, "good", AppType::Claude, true).unwrap();
        ProfileService::apply(&state, &profile.id, ProfileScope::Claude)
            .expect("switch with an unreadable server");
        let listed = McpService::get_all_servers(&state).unwrap();
        assert!(!listed["good"].apps.claude && listed["linked"].apps.claude);
        assert_eq!(stored(&state, "broken"), bytes);
    }
}
