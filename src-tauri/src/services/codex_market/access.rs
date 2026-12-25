//! Keep diagnostics independent of paths, plugin output and credentials.
use std::{fs, io, path::Path, time::Duration};

pub(super) const CACHE: &str = "CODEX_MARKET_CACHE_DENIED";
pub(super) const HOME: &str = "CODEX_MARKET_HOME_DENIED";
pub(super) const CLI: &str = "CODEX_MARKET_CLI_DENIED";
pub(super) const BUSY: &str = "CODEX_MARKET_BUSY";
pub(super) const DENIED: &str = "CODEX_MARKET_ACCESS_DENIED";
const FULL: &str = "CODEX_MARKET_DISK_FULL";

fn locked(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)))
}

pub(super) fn failure(error: &io::Error, denied: &str, fallback: &str) -> String {
    let code = if locked(error) {
        BUSY
    } else if error.kind() == io::ErrorKind::PermissionDenied {
        denied
    } else if error.kind() == io::ErrorKind::StorageFull {
        FULL
    } else {
        fallback
    };
    log::warn!("plugin operation: {code}, os={:?}", error.raw_os_error());
    code.to_string()
}

pub(super) fn cache(error: io::Error, fallback: &str) -> String {
    failure(&error, CACHE, fallback)
}

// Only retry operations that failed before taking effect. Never replay a CLI
// after spawn: a failed command may already have changed the user's config.
pub(super) async fn retry_locked<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for delay in [80, 220, 500] {
        match attempt() {
            Err(e) if locked(&e) => tokio::time::sleep(Duration::from_millis(delay)).await,
            result => return result,
        }
    }
    attempt()
}

fn probe(dir: &Path) -> io::Result<()> {
    tempfile::Builder::new()
        .prefix(".aihub-check-")
        .tempfile_in(dir)?
        .close()
}

pub(super) async fn check_write(dir: &Path, code: &str) -> Result<(), String> {
    retry_locked(|| probe(dir))
        .await
        .map_err(|e| failure(&e, code, "插件目录写入检查失败"))
}

pub(super) async fn check_home(home: &Path) -> Result<(), String> {
    // A fresh profile may not exist yet. Let Codex create its own layout.
    if home
        .try_exists()
        .map_err(|e| failure(&e, HOME, "无法检查 Codex 数据目录"))?
    {
        check_write(home, HOME).await?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(super) fn configure_temp(
    command: &mut std::process::Command,
    system: &Path,
    private: &Path,
) -> Result<Option<tempfile::TempDir>, String> {
    if probe(system).is_ok() {
        return Ok(None);
    }
    let temp = tempfile::Builder::new()
        .prefix(".plugin-tmp-")
        .tempdir_in(private)
        .map_err(|e| failure(&e, "CODEX_MARKET_TEMP_DENIED", "无法创建插件临时目录"))?;
    command
        .env("TMP", temp.path())
        .env("TEMP", temp.path())
        .env("TMPDIR", temp.path());
    log::info!("plugin operation: using private temporary directory");
    Ok(Some(temp))
}

pub(super) async fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match retry_locked(|| fs::read(path)).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(cache(e, "无法读取插件目录")),
    }
}

pub(super) fn write(path: &Path, bytes: &[u8], fallback: &str) -> Result<(), String> {
    use crate::error::AppError;
    crate::config::atomic_write_private(path, bytes).map_err(|e| match e {
        AppError::Io { source, .. } | AppError::IoContext { source, .. } => cache(source, fallback),
        _ => fallback.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_temp_only_overrides_child_when_needed() {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("AIHub 插件");
        fs::create_dir(&private).unwrap();
        let mut cmd = std::process::Command::new("codex");
        assert!(configure_temp(&mut cmd, root.path(), &private)
            .unwrap()
            .is_none());
        assert_eq!(cmd.get_envs().count(), 0);
        let temp = configure_temp(&mut cmd, &root.path().join("missing"), &private)
            .unwrap()
            .unwrap();
        assert!(temp.path().starts_with(&private));
        assert_eq!(cmd.get_envs().count(), 3);
        assert!(cmd
            .get_envs()
            .all(|(_, value)| value == Some(temp.path().as_os_str())));
        drop(temp);
        assert_eq!(fs::read_dir(private).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn probes_leave_existing_and_new_profiles_alone() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".codex");
        check_home(&home).await.unwrap();
        assert!(!home.exists());
        fs::create_dir(&home).unwrap();
        fs::write(home.join("config.toml"), b"keep").unwrap();
        check_home(&home).await.unwrap();
        assert_eq!(fs::read_dir(&home).unwrap().count(), 1);
        assert_eq!(fs::read(home.join("config.toml")).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn inaccessible_manifest_is_not_a_new_install() {
        let root = tempfile::tempdir().unwrap();
        let manifest = root.path().join("marketplace.json");
        assert_eq!(read_optional(&manifest).await.unwrap(), None);
        fs::create_dir(&manifest).unwrap();
        assert!(read_optional(&manifest).await.is_err());
    }

    #[tokio::test]
    async fn lock_retries_are_bounded_and_do_not_retry_denials() {
        for (failures, kind, expected) in [
            (0, io::ErrorKind::WouldBlock, 1),
            (1, io::ErrorKind::WouldBlock, 2),
            (10, io::ErrorKind::WouldBlock, 4),
            (10, io::ErrorKind::PermissionDenied, 1),
            (10, io::ErrorKind::StorageFull, 1),
        ] {
            let mut attempts = 0;
            let result = retry_locked(|| {
                attempts += 1;
                if attempts <= failures {
                    Err(io::Error::from(kind))
                } else {
                    Ok(())
                }
            })
            .await;
            assert_eq!(attempts, expected);
            assert_eq!(result.is_ok(), attempts > failures);
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn retries_real_windows_sharing_violation() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("插件 文件");
        fs::write(&file, b"keep").unwrap();
        let mut held = Some(
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&file)
                .unwrap(),
        );
        let mut attempts = 0;
        let bytes = retry_locked(|| {
            attempts += 1;
            let result = fs::read(&file);
            drop(held.take());
            result
        })
        .await
        .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(bytes, b"keep");
    }

    #[test]
    fn sanitize_io_errors_without_losing_scope() {
        let e = io::Error::new(io::ErrorKind::PermissionDenied, "secret");
        for code in [HOME, CLI, CACHE] {
            assert_eq!(failure(&e, code, "unknown"), code);
        }
        assert_eq!(cache(io::ErrorKind::StorageFull.into(), "unknown"), FULL);
    }
}
