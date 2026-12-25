use super::{
    apply_desktop_enhancements, desktop_debug_ports, desktop_plugin_status, outcome, LaunchOutcome,
};
use std::{
    ffi::OsString,
    io::{Read, Seek},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

pub(crate) struct Installation {
    pub path: PathBuf,
    pub profile: PathBuf,
    pub plugin_path: Option<OsString>,
    #[cfg(windows)]
    pub app_id: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Report {
    Ready,
    Started { pid: std::num::NonZeroU32 },
    Confirm,
    Busy,
    Invalid,
    Unverified,
    Exited,
    NoProcess,
    NoWindow,
    Failed { hresult: Option<i32> },
}

const COMPONENT_ERROR: &str = "Codex 启动组件不可用，请重新安装 AIHub。";
const REPORT_ERROR: &str = "未能确认 Codex 启动状态，请先检查桌面和托盘，避免重复启动。";
const EXITED: &str = "Codex 启动后提前退出，请检查桌面程序。";

impl Installation {
    async fn run(
        &self,
        action: &str,
        language: &str,
        renderer: Option<u16>,
        inspector: Option<u16>,
    ) -> Result<Report, String> {
        let binary = std::env::current_exe()
            .map_err(|_| COMPONENT_ERROR)?
            .with_file_name(if cfg!(windows) {
                "codex-launcher.exe"
            } else {
                "codex-launcher"
            });
        let mut cmd = tokio::process::Command::new(binary);
        cmd.kill_on_drop(true)
            .arg(action)
            .arg(&self.path)
            .env_remove("AIHUB_APP_ID")
            .env_remove("AIHUB_PLUGIN_PATH")
            .env("CODEX_HOME", &self.profile);
        if let Some(path) = &self.plugin_path {
            cmd.env("AIHUB_PLUGIN_PATH", path);
        }
        #[cfg(windows)]
        cmd.creation_flags(0x08000000)
            .env("AIHUB_APP_ID", &self.app_id);
        // The native launchers inherit this environment through open / Process.Start.
        // Store activation takes an app ID and arguments, with no child environment.
        let direct_launch = matches!(action, "--launch" | "--restart");
        #[cfg(windows)]
        let direct_launch = direct_launch && self.app_id.is_empty();
        if direct_launch {
            super::add_codex_proxy_exceptions(&mut cmd);
        }
        if let Some(port) = renderer {
            cmd.arg("--remote-debugging-address=127.0.0.1")
                .arg(format!("--remote-debugging-port={port}"));
        }
        if let Some(port) = inspector {
            cmd.arg(format!("--inspect=127.0.0.1:{port}"));
        }
        if language != "system" {
            cmd.arg(format!("--lang={language}"));
        }
        // A desktop child can inherit stdout and keep a pipe open after the launcher exits.
        let mut report = tempfile::tempfile()
            .map_err(|_| "无法创建启动临时文件，请检查临时目录权限和磁盘空间。")?;
        cmd.stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(report.try_clone().map_err(|_| REPORT_ERROR)?);
        let status = tokio::time::timeout(Duration::from_secs(50), cmd.status())
            .await
            .map_err(|_| "Codex 启动超时，请检查桌面和托盘。")?
            .map_err(|e| {
                log::warn!("Codex launcher {action}: OS error {:?}", e.raw_os_error());
                if e.kind() == std::io::ErrorKind::NotFound {
                    COMPONENT_ERROR
                } else {
                    "无法运行 Codex 启动组件，请检查执行权限。"
                }
            })?;
        if !status.success() {
            log::warn!("Codex launcher {action}: exit {:?}", status.code());
            return Err(REPORT_ERROR.into());
        }
        report.rewind().map_err(|_| REPORT_ERROR)?;
        let result = serde_json::from_reader(report.take(4096)).map_err(|e| {
            log::warn!("Codex launcher {action}: report error {:?}", e.classify());
            REPORT_ERROR.to_owned()
        })?;
        if let Report::Failed {
            hresult: Some(code),
        } = &result
        {
            log::warn!("Codex launcher {action}: HRESULT 0x{code:08X}");
        }
        Ok(result)
    }

    pub(crate) async fn check(&self, restart: bool) -> Result<Option<LaunchOutcome>, String> {
        match self.run("--check", "system", None, None).await? {
            Report::Ready => Ok(None),
            Report::Confirm if restart => Ok(None),
            Report::Confirm => Ok(Some(outcome(
                "confirm_restart",
                "not_requested",
                "not_requested",
                "Codex 正在运行。",
            ))),
            Report::Invalid => Err("所选 Codex 路径不可用，请在设置中重新选择程序".into()),
            Report::Unverified => Err("无法确认正在运行的 Codex 来源，请手动退出后重试。".into()),
            _ => Err(REPORT_ERROR.into()),
        }
    }

    pub(crate) async fn launch(
        self,
        language: &str,
        plugins: bool,
        restart: bool,
    ) -> Result<LaunchOutcome, String> {
        let public_plugins =
            crate::commands::codex_market::desktop_public_plugins_script(plugins).await;
        let (renderer, inspector) = desktop_debug_ports(language, public_plugins.is_some())?;
        let action = if restart { "--restart" } else { "--launch" };
        let pid = match self.run(action, language, renderer, inspector).await? {
            Report::Ready => return Err(REPORT_ERROR.into()),
            Report::Started { pid } => pid.get(),
            Report::Confirm => {
                return Ok(outcome(
                    "confirm_restart",
                    "not_requested",
                    "not_requested",
                    "Codex 正在运行。",
                ))
            }
            Report::Busy => {
                return Ok(outcome(
                    "already_running",
                    "not_requested",
                    "not_confirmed",
                    "未能自动退出 Codex，请保存工作并手动退出后重试。",
                ))
            }
            Report::Unverified => {
                return Err("无法确认正在运行的 Codex 来源，请手动退出后重试。".into())
            }
            Report::Invalid => return Err("所选 Codex 路径不可用，请在设置中重新选择程序".into()),
            Report::NoProcess => return Err("未检测到 Codex 主进程，请检查安装是否完整。".into()),
            Report::NoWindow => {
                return Err("Codex 进程已启动，但未检测到窗口，请检查桌面和托盘。".into())
            }
            Report::Exited => return Err(EXITED.into()),
            Report::Failed { .. } => return Err("无法启动 Codex Desktop".into()),
        };
        let (locale_result, loaded) = apply_desktop_enhancements(
            renderer,
            inspector,
            pid,
            language,
            std::env::consts::OS,
            public_plugins.as_deref(),
        )
        .await;
        let running = tokio::task::spawn_blocking(move || {
            #[cfg(target_os = "macos")]
            return super::running_processes(&self.path).map(|pids| pids.contains(&pid));
            #[cfg(windows)]
            return crate::codex_desktop_platform::windows_process_running(
                self.app_id
                    .is_empty()
                    .then(|| self.path.to_string_lossy())
                    .as_deref(),
                Some(pid),
            );
        })
        .await
        .map_err(|_| "无法确认 Codex 是否正在运行")??;
        if !running {
            return Err(EXITED.into());
        }
        if let Err(reason) = &locale_result {
            log::warn!("Codex locale: stage=renderer reason={reason}");
        } else if language != "system" && matches!(locale_result, Ok(false)) {
            log::warn!("Codex locale: stage=verify unconfirmed");
        }
        let (status, locale, message) = if language == "system" {
            ("started", "not_requested", "Codex 已启动。")
        } else if locale_result.unwrap_or(false) {
            ("started", "applied", "已确认 Codex 界面语言。")
        } else {
            ("partial","not_confirmed","Codex 已启动，界面语言尚未确认。本机其他进程可能访问增强调试接口，退出 Codex 后关闭。")
        };
        Ok(outcome(
            status,
            locale,
            desktop_plugin_status(plugins, loaded),
            message,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_failure_preserves_windows_code_and_accepts_legacy_reports() {
        assert!(matches!(
            serde_json::from_str::<Report>(r#"{"status":"failed","hresult":-2147024891}"#),
            Ok(Report::Failed {
                hresult: Some(-2147024891)
            })
        ));
        assert!(matches!(
            serde_json::from_str::<Report>(r#"{"status":"failed"}"#),
            Ok(Report::Failed { hresult: None })
        ));
    }

    #[test]
    fn launcher_requires_a_real_pid_and_known_status() {
        for invalid in [
            r#"{"status":"started"}"#,
            r#"{"status":"started","pid":0}"#,
            r#"{"status":"ok"}"#,
        ] {
            assert!(serde_json::from_str::<Report>(invalid).is_err());
        }
        assert!(matches!(
            serde_json::from_str::<Report>(r#"{"status":"confirm","pid":0}"#),
            Ok(Report::Confirm)
        ));
        assert!(
            matches!(serde_json::from_str::<Report>(r#"{"status":"started","pid":42}"#), Ok(Report::Started{pid}) if pid.get()==42)
        );
    }
}
