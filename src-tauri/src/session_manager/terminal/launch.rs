//! Native terminal launch policy shared by provider scripts and session resume.
//! The application supplies its path and shell lookups. Resolve them only at launch.

use std::path::{Path, PathBuf};

pub(crate) struct TerminalLauncher {
    pub(crate) is_valid_shell: fn(&str) -> bool,
    pub(crate) shell_home: fn() -> Option<PathBuf>,
    #[cfg(target_os = "macos")]
    pub(crate) terminal_home: fn() -> PathBuf,
    #[cfg(target_os = "windows")]
    pub(crate) effective_path: fn() -> String,
    #[cfg(target_os = "windows")]
    pub(crate) creation_flags: u32,
}

impl TerminalLauncher {
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn valid_user_shell_path(&self, shell: &str) -> bool {
        if shell.is_empty()
            || !shell.starts_with('/')
            || !(self.is_valid_shell)(shell)
            || shell.chars().any(char::is_control)
        {
            return false;
        }

        let path = std::path::Path::new(shell);
        path.is_file() && is_executable_file(path)
    }

    /// 获取用户默认 shell 的完整路径；异常或被污染的 SHELL 回退到平台默认值。
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn get_user_shell(&self) -> String {
        std::env::var("SHELL")
            .ok()
            .filter(|shell| self.valid_user_shell_path(shell))
            .unwrap_or_else(|| fallback_user_shell().to_string())
    }

    /// 选择用户 shell 的启动参数。bash 会读取 `$HOME` 下的配置文件；这里的主目录
    /// 探测只用于 `is_file` 判断，不写入启动脚本。
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn provider_command_flag_for_shell(&self, shell: &str) -> &'static str {
        provider_command_flag_for_shell_with_home(
            shell,
            (self.shell_home)().as_deref(),
            cfg!(target_os = "macos"),
        )
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn fallback_user_shell() -> &'static str {
    if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/bash"
    }
}

#[cfg(unix)]
pub(super) fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    path.metadata()
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
#[cfg_attr(windows, allow(dead_code))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// 选择 bash 的启动参数：优先加载用户终端会读的配置。
///
/// macOS 终端默认启动登录 shell，先看登录文件；Linux 终端默认启动非登录交互
/// shell，先看 `.bashrc`。首选文件不存在时回退到另一类。两类都不存在时用平台
/// 默认（macOS `-lic`，其它 `-ic`）。
#[cfg_attr(windows, allow(dead_code))]
fn bash_provider_flag(home: Option<&Path>, is_macos: bool) -> &'static str {
    let Some(home) = home else {
        return if is_macos { "-lic" } else { "-ic" };
    };
    let login_file = [".bash_profile", ".bash_login", ".profile"]
        .iter()
        .any(|name| home.join(name).is_file());
    let bashrc = home.join(".bashrc").is_file();
    if is_macos {
        if login_file {
            "-lic"
        } else if bashrc {
            "-ic"
        } else {
            "-lic"
        }
    } else if bashrc {
        "-ic"
    } else if login_file {
        "-lic"
    } else {
        "-ic"
    }
}

/// 和 [`TerminalLauncher::provider_command_flag_for_shell`] 相同，但主目录与平台由调用方给出。
/// 测试用它避免依赖运行测试的机器。
#[cfg_attr(windows, allow(dead_code))]
fn provider_command_flag_for_shell_with_home(
    shell: &str,
    home: Option<&Path>,
    is_macos: bool,
) -> &'static str {
    match shell.rsplit('/').next().unwrap_or(shell) {
        "dash" | "sh" => "-c",
        "zsh" => "-lic",
        "bash" => bash_provider_flag(home, is_macos),
        _ => "-ic",
    }
}

#[cfg(target_os = "windows")]
impl TerminalLauncher {
    /// 组装 `cmd /C start ...`。终端里跑的 `claude` 等命令按这里的 PATH 查找：CC Switch
    /// 被 MSI 自动重启后只剩机器级 PATH（#6061），或是在装 CLI 之前就已启动，进程 PATH
    /// 都会缺用户级条目（#3877、#8446）。和检测、生命周期命令（#8173）一样用补全后的 PATH，
    /// 只影响启动的终端，不改 CC Switch 自身的环境；Windows Terminal 从命令行开新标签时
    /// 也沿用调用方的环境。
    pub(crate) fn windows_start_command(
        &self,
        args: &[&str],
        envs: &[(&str, &str)],
        effective_path: &str,
    ) -> std::process::Command {
        use std::os::windows::process::CommandExt;

        let mut command = std::process::Command::new("cmd");
        command
            .arg("/C")
            .arg("start")
            .args(args)
            .env("PATH", effective_path)
            .envs(envs.iter().copied())
            .creation_flags(self.creation_flags);
        command
    }

    pub(crate) fn run_windows_start_command(
        &self,
        args: &[&str],
        terminal_name: &str,
        envs: &[(&str, &str)],
    ) -> Result<(), String> {
        let command = self.windows_start_command(args, envs, &(self.effective_path)());
        run_terminal_command(command, terminal_name, &[])
    }
}

/// 启动给好的终端命令，并从终端环境里删掉一些变量（`start` 会继承删减后的环境）。
///
/// stdio 指向 NUL、只等 `cmd` 的退出码，不能用 `output()` 捕获：`start` 打开的终端会
/// 继承这里的 stdout/stderr 管道句柄，管道要等那个窗口和里面的进程全部退出才到 EOF，
/// 调用就一直挂到用户关掉终端，界面也一直转圈（#6712）。启动失败仍能从退出码看出来。
#[cfg(target_os = "windows")]
pub(crate) fn run_terminal_command(
    mut command: std::process::Command,
    terminal_name: &str,
    env_removals: &[&str],
) -> Result<(), String> {
    use std::process::Stdio;

    for key in env_removals {
        command.env_remove(key);
    }
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("启动 {} 失败: {e}", terminal_name))?;

    if !status.success() {
        return Err(format!(
            "{} 启动失败 (exit code: {:?})",
            terminal_name,
            status.code()
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_provider_flag_prefers_the_config_file_the_terminal_reads() {
        let profile_only = tempfile::tempdir().unwrap();
        std::fs::write(profile_only.path().join(".bash_profile"), "").unwrap();
        assert_eq!(bash_provider_flag(Some(profile_only.path()), true), "-lic");
        assert_eq!(bash_provider_flag(Some(profile_only.path()), false), "-lic");

        for name in [".bash_login", ".profile"] {
            let login_only = tempfile::tempdir().unwrap();
            std::fs::write(login_only.path().join(name), "").unwrap();
            assert_eq!(
                bash_provider_flag(Some(login_only.path()), true),
                "-lic",
                "{name}"
            );
            assert_eq!(
                bash_provider_flag(Some(login_only.path()), false),
                "-lic",
                "{name}"
            );
        }

        let bashrc_only = tempfile::tempdir().unwrap();
        std::fs::write(bashrc_only.path().join(".bashrc"), "").unwrap();
        assert_eq!(bash_provider_flag(Some(bashrc_only.path()), true), "-ic");
        assert_eq!(bash_provider_flag(Some(bashrc_only.path()), false), "-ic");

        let both = tempfile::tempdir().unwrap();
        std::fs::write(both.path().join(".bash_profile"), "").unwrap();
        std::fs::write(both.path().join(".bashrc"), "").unwrap();
        assert_eq!(bash_provider_flag(Some(both.path()), true), "-lic");
        assert_eq!(bash_provider_flag(Some(both.path()), false), "-ic");

        let neither = tempfile::tempdir().unwrap();
        assert_eq!(bash_provider_flag(Some(neither.path()), true), "-lic");
        assert_eq!(bash_provider_flag(Some(neither.path()), false), "-ic");

        assert_eq!(bash_provider_flag(None, true), "-lic");
        assert_eq!(bash_provider_flag(None, false), "-ic");
    }

    #[test]
    fn bash_dispatch_uses_the_selected_flag() {
        let profile_only = tempfile::tempdir().unwrap();
        std::fs::write(profile_only.path().join(".bash_profile"), "").unwrap();
        assert_eq!(
            provider_command_flag_for_shell_with_home("/bin/bash", Some(profile_only.path()), true),
            "-lic"
        );
        assert_eq!(
            provider_command_flag_for_shell_with_home(
                "/bin/bash",
                Some(profile_only.path()),
                false
            ),
            "-lic"
        );

        let bashrc_only = tempfile::tempdir().unwrap();
        std::fs::write(bashrc_only.path().join(".bashrc"), "").unwrap();
        assert_eq!(
            provider_command_flag_for_shell_with_home("/bin/bash", Some(bashrc_only.path()), true),
            "-ic"
        );
        assert_eq!(
            provider_command_flag_for_shell_with_home("/bin/bash", Some(bashrc_only.path()), false),
            "-ic"
        );
    }
}
