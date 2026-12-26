use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::State;
use tauri_plugin_dialog::DialogExt;

use crate::commands::sync_support::{
    post_sync_warning_from_result, run_post_import_sync, success_payload_with_warning,
};
use crate::database::backup::BackupEntry;
use crate::database::Database;
use crate::error::AppError;
use crate::services::provider::ProviderService;
use crate::services::skill::skill_state_write_guard;
use crate::services::sync_protocol::sync_mutex;
use crate::store::AppState;

// Dispatch only after admission. A dropped IPC waiter cannot release the
// database gate while file replacement or live projection is still running.
async fn run_with_database_restore_lock<T: Send + 'static>(
    restore: impl FnOnce() -> T + Send + 'static,
) -> tauri::Result<T> {
    let guard = sync_mutex().lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _sync_guard = guard;
        restore()
    })
    .await
}

// ─── File import/export ──────────────────────────────────────

/// 导出数据库为 SQL 备份
#[tauri::command]
pub async fn export_config_to_file(
    #[allow(non_snake_case)] filePath: String,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let target_path = PathBuf::from(&filePath);
        db.export_sql(&target_path)?;
        Ok::<_, AppError>(json!({
            "success": true,
            "message": "SQL exported successfully",
            "filePath": filePath
        }))
    })
    .await
    .map_err(|e| format!("导出配置失败: {e}"))?
    .map_err(|e: AppError| e.to_string())
}

/// 从 SQL 备份导入数据库
#[tauri::command]
pub async fn import_config_from_file(
    #[allow(non_snake_case)] filePath: String,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let app_state_for_sync = state.inner().clone();
    let db = app_state_for_sync.db.clone();
    run_with_database_restore_lock(move || {
        let path_buf = PathBuf::from(&filePath);
        let backup_id = {
            // SQL restore replaces the `skills` table. Exclude local Skill
            // mutations while the database image is being swapped.
            let _skill_state_guard = skill_state_write_guard();
            db.import_sql(&path_buf)?
        };
        let warning = post_sync_warning_from_result(Ok(run_post_import_sync(&app_state_for_sync)));
        if let Some(msg) = warning.as_ref() {
            log::warn!("[Import] post-import sync warning: {msg}");
        }
        Ok::<_, AppError>(success_payload_with_warning(backup_id, warning))
    })
    .await
    .map_err(|e| format!("导入配置失败: {e}"))?
    .map_err(|e: AppError| e.to_string())
}

#[tauri::command]
pub async fn sync_current_providers_live(state: State<'_, AppState>) -> Result<Value, String> {
    // Manual projection participates in the same restore and per-app switch
    // gates as startup recovery and the post-import projection.
    let app_state = state.inner().clone();
    run_with_database_restore_lock(move || {
        ProviderService::sync_current_to_live(&app_state)?;
        Ok::<_, AppError>(json!({
            "success": true,
            "message": "Live configuration synchronized"
        }))
    })
    .await
    .map_err(|e| format!("同步当前供应商失败: {e}"))?
    .map_err(|e: AppError| e.to_string())
}

// ─── File dialogs ────────────────────────────────────────────

#[tauri::command]
pub async fn save_file_dialog<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    #[allow(non_snake_case)] defaultName: String,
) -> Result<Option<String>, String> {
    let dialog = app.dialog();
    let result = dialog
        .file()
        .add_filter("SQL", &["sql"])
        .set_file_name(&defaultName)
        .blocking_save_file();

    Ok(result.map(|p| p.to_string()))
}

#[tauri::command]
pub async fn open_file_dialog<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Option<String>, String> {
    let dialog = app.dialog();
    let result = dialog
        .file()
        .add_filter("SQL", &["sql"])
        .blocking_pick_file();

    Ok(result.map(|p| p.to_string()))
}

#[tauri::command]
pub async fn open_zip_file_dialog<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Option<String>, String> {
    let dialog = app.dialog();
    let result = dialog
        .file()
        .add_filter("ZIP / Skill", &["zip", "skill"])
        .blocking_pick_file();

    Ok(result.map(|p| p.to_string()))
}

// ─── Database backup management ─────────────────────────────

/// Manually create a database backup
#[tauri::command]
pub async fn create_db_backup(state: State<'_, AppState>) -> Result<String, String> {
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || match db.backup_database_file()? {
        Some(path) => Ok(path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()),
        None => Err(AppError::Config(
            "Database file not found, backup skipped".to_string(),
        )),
    })
    .await
    .map_err(|e| format!("Backup failed: {e}"))?
    .map_err(|e: AppError| e.to_string())
}

/// List all database backup files
#[tauri::command]
pub async fn list_db_backups() -> Result<Vec<BackupEntry>, String> {
    // 备份文件锁的持有方（定时备份、恢复）会在锁内等数据库，不能在主线程上等它。
    Ok(tauri::async_runtime::spawn_blocking(Database::list_backups)
        .await
        .map_err(|e| e.to_string())??)
}

/// Restore database from a backup file
#[tauri::command]
pub async fn restore_db_backup(
    state: State<'_, AppState>,
    filename: String,
) -> Result<Value, String> {
    let app_state_for_sync = state.inner().clone();
    let db = app_state_for_sync.db.clone();
    run_with_database_restore_lock(move || {
        let restored = {
            let _skill_state_guard = skill_state_write_guard();
            db.restore_from_backup(&filename)?
        };
        let warning = post_sync_warning_from_result(Ok(run_post_import_sync(&app_state_for_sync)));
        if let Some(message) = &warning {
            log::warn!("[Restore] post-import sync warning: {message}");
        }
        Ok::<_, AppError>(json!({ "backupId": restored, "warning": warning }))
    })
    .await
    .map_err(|e| format!("Restore failed: {e}"))?
    .map_err(|e: AppError| e.to_string())
}

#[cfg(test)]
fn restore_result(
    safety_backup_id: String,
    warning: Option<String>,
    include_details: bool,
) -> Value {
    // Older IPC callers expect the safety-backup ID as a string.
    if include_details {
        crate::commands::sync_support::attach_warning(
            json!({ "backupId": safety_backup_id }),
            warning,
        )
    } else {
        Value::String(safety_backup_id)
    }
}

/// Reapply the already restored database without importing the backup a second time.
#[tauri::command]
pub async fn retry_db_restore_sync(state: State<'_, AppState>) -> Result<(), String> {
    let app_state = state.inner().clone();
    run_with_database_restore_lock(move || run_post_import_sync(&app_state))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Rename a database backup file
#[tauri::command]
pub async fn rename_db_backup(
    #[allow(non_snake_case)] oldFilename: String,
    #[allow(non_snake_case)] newName: String,
) -> Result<String, String> {
    Ok(tauri::async_runtime::spawn_blocking(move || {
        Database::rename_backup(&oldFilename, &newName)
    })
    .await
    .map_err(|e| e.to_string())??)
}

/// Delete a database backup file
#[tauri::command]
pub async fn delete_db_backup(filename: String) -> Result<(), String> {
    Ok(
        tauri::async_runtime::spawn_blocking(move || Database::delete_backup(&filename))
            .await
            .map_err(|e| e.to_string())??,
    )
}

// ─── Backup storage overview ─────────────────────────────────

/// 列出本机各类备份的位置与大小
#[tauri::command]
pub async fn list_backup_locations(
) -> Result<Vec<crate::services::backup_storage::BackupLocation>, String> {
    tauri::async_runtime::spawn_blocking(crate::services::backup_storage::list_locations)
        .await
        .map_err(|e| e.to_string())
}

/// 删除一类备份（只认类别 id），返回释放的字节数
#[tauri::command]
pub async fn delete_backup_location(id: String) -> Result<u64, String> {
    Ok(tauri::async_runtime::spawn_blocking(move || {
        crate::services::backup_storage::delete_location(&id)
    })
    .await
    .map_err(|e| e.to_string())??)
}

/// 在文件管理器中显示一类备份所在的目录
#[tauri::command]
pub async fn reveal_backup_location(handle: tauri::AppHandle, id: String) -> Result<bool, String> {
    let dir = crate::services::backup_storage::location_dir(&id)?;
    crate::host_open::reveal_path(&handle, &dir).map_err(|e| format!("打开文件夹失败: {e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::run_with_database_restore_lock;
    use crate::services::sync_protocol::sync_mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn restore_returns_partial_success_and_preserves_legacy_result() {
        let warning = Some("prompts: cannot write AGENTS.md".to_string());
        let result = super::restore_result("safety.db".into(), warning.clone(), true);
        assert_eq!(result["backupId"], "safety.db");
        assert_eq!(result["warning"], warning.as_deref().unwrap());
        assert_eq!(
            super::restore_result("safety.db".into(), warning, false),
            "safety.db"
        );
        assert!(super::restore_result("safety.db".into(), None, true)
            .get("warning")
            .is_none());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn manual_restore_starts_blocking_work_after_global_lock_acquisition() {
        let guard = sync_mutex().lock().await;
        let entered = Arc::new(AtomicBool::new(false));
        let entered_in_task = Arc::clone(&entered);
        let restore = run_with_database_restore_lock(move || {
            entered_in_task.store(true, Ordering::SeqCst);
        });
        tokio::pin!(restore);

        assert!(
            tokio::time::timeout(Duration::from_millis(40), restore.as_mut())
                .await
                .is_err(),
            "restore must wait while another sync operation holds the global lock"
        );
        assert!(!entered.load(Ordering::SeqCst));

        drop(guard);
        tokio::time::timeout(Duration::from_secs(1), restore.as_mut())
            .await
            .expect("restore should start after lock release")
            .expect("blocking restore task should complete");
        assert!(entered.load(Ordering::SeqCst));
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn cancelled_manual_restore_keeps_the_sync_gate_until_worker_exit() {
        let (entered, ready) = tokio::sync::oneshot::channel();
        let (finish, blocked) = std::sync::mpsc::channel();
        let deadline = Duration::from_secs(5);
        let mut restore = Box::pin(run_with_database_restore_lock(move || {
            entered.send(()).unwrap();
            blocked.recv_timeout(deadline).unwrap();
        }));

        tokio::select! {
            result = &mut restore => panic!("restore ended before release: {result:?}"),
            result = tokio::time::timeout(deadline, ready) => result.unwrap().unwrap(),
        }
        drop(restore);
        assert!(
            sync_mutex().try_lock().is_err(),
            "replacement still in progress"
        );
        finish.send(()).unwrap();
        drop(
            tokio::time::timeout(deadline, sync_mutex().lock())
                .await
                .unwrap(),
        );
    }
}
