//! Coordinate device-level outbound proxy changes across startup, authenticated
//! settings, login recovery and whole-database restore. No command privileges here.
use crate::database::Database;
use crate::proxy::http_client;
use crate::store::AppState;
use std::sync::Mutex;

// A reset can race with an edit or a restored settings table. Serialize the
// read or write with publication so the last operation wins in both places.
static PROXY_UPDATE: Mutex<()> = Mutex::new(());

/// A bad stored proxy must not prevent startup. Restore reports the same
/// failure to its caller and leaves the imported preference available to edit.
pub(crate) fn initialize(db: &Database) {
    let Ok(_update) = PROXY_UPDATE.lock() else {
        log::error!("[GlobalProxy] Failed to lock global proxy update");
        return;
    };
    let proxy_url = db.get_global_proxy_url().ok().flatten();

    if let Err(e) = http_client::apply_proxy(proxy_url.as_deref()) {
        log::error!("[GlobalProxy] [GP-005] Failed to initialize with saved config: {e}");

        // 清除无效的代理配置
        if proxy_url.is_some() {
            log::warn!("[GlobalProxy] [GP-006] Clearing invalid proxy config from database");
            if let Err(clear_err) = db.set_global_proxy_url(None) {
                log::error!("[GlobalProxy] [GP-007] Failed to clear invalid config: {clear_err}");
            }
        }

        // 使用直连模式重新初始化
        if let Err(fallback_err) = http_client::apply_proxy(None) {
            log::error!(
                "[GlobalProxy] [GP-008] Failed to initialize direct connection: {fallback_err}"
            );
        }
    }
}

pub(crate) async fn set(state: &AppState, url: String) -> Result<(), String> {
    // 调试：显示接收到的 URL 信息（不包含敏感内容）
    let has_auth = url.contains('@') && (url.starts_with("http://") || url.starts_with("socks"));
    log::debug!(
        "[GlobalProxy] [GP-011] Received URL: length={}, has_auth={}",
        url.len(),
        has_auth
    );

    state.run_db_task(move |state| save(&state.db, &url)).await
}

fn save(db: &Database, url: &str) -> Result<(), String> {
    let _update = PROXY_UPDATE
        .lock()
        .map_err(|_| "Failed to lock global proxy update".to_string())?;
    let url = Some(url.trim()).filter(|s| !s.is_empty());
    http_client::apply_proxy_after(url, |effective| {
        db.set_global_proxy_url(effective)
            .map_err(|error| error.to_string())
    })?;
    log::info!(
        "[GlobalProxy] [GP-009] Configuration updated: {}",
        url.map(http_client::mask_url)
            .unwrap_or_else(|| "per-destination defaults".to_string())
    );
    Ok(())
}

/// 按数据库里的全局代理重建运行态
///
/// WebDAV / S3 下载、SQL 导入、备份恢复会整表替换 settings，运行态的代理要跟着新库走：
/// 新库没有有效的手动代理时恢复按目标地址选路，
/// 错误交给调用方作为导入后的警告。
pub(crate) fn reload(db: &Database) -> Result<(), String> {
    let _update = PROXY_UPDATE
        .lock()
        .map_err(|_| "Failed to lock global proxy update".to_string())?;
    let stored = db.get_global_proxy_url().map_err(|e| e.to_string())?;
    if let Err(error) = http_client::apply_proxy(stored.as_deref()) {
        let _ = http_client::apply_proxy(None);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{initialize, reload, save};
    use crate::database::Database;
    use crate::proxy::http_client::{apply_proxy, get_current_proxy_url, lock_proxy_env};

    #[test]
    #[serial_test::serial]
    fn reload_follows_the_database_proxy_including_clearing_it() {
        let _lock = lock_proxy_env();
        let previous = get_current_proxy_url();
        let db = Database::memory().expect("memory db");

        apply_proxy(None).expect("start direct");
        db.set_global_proxy_url(Some("http://127.0.0.1:7890"))
            .expect("store proxy");
        reload(&db).expect("reload proxy");
        assert_eq!(
            get_current_proxy_url().as_deref(),
            Some("http://127.0.0.1:7890")
        );

        db.set_global_proxy_url(None).expect("clear proxy");
        reload(&db).expect("reload direct");
        assert_eq!(get_current_proxy_url(), None);

        apply_proxy(Some("http://127.0.0.1:7890")).expect("apply old proxy");
        db.set_global_proxy_url(Some("://bad-proxy"))
            .expect("store invalid proxy");
        assert!(reload(&db).is_err());
        assert_eq!(get_current_proxy_url(), None);

        apply_proxy(previous.as_deref()).expect("restore proxy");
    }

    #[test]
    #[serial_test::serial]
    fn invalid_or_unpersisted_edits_do_not_replace_the_active_client() {
        use crate::proxy::http_client::generation;
        let _lock = lock_proxy_env();
        let previous = get_current_proxy_url();
        let db = Database::memory().unwrap();
        let current = "http://127.0.0.1:7890";
        save(&db, " http://127.0.0.1:7890 ").unwrap();
        assert_eq!(db.get_global_proxy_url().unwrap().as_deref(), Some(current));
        assert_eq!(get_current_proxy_url().as_deref(), Some(current));
        let before = generation();
        assert!(save(&db, "://invalid").is_err());
        assert_eq!(db.get_global_proxy_url().unwrap().as_deref(), Some(current));
        db.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        assert!(save(&db, "").is_err());
        assert_eq!(generation(), before);
        assert_eq!(get_current_proxy_url().as_deref(), Some(current));
        db.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        save(&db, "   ").unwrap();
        assert_eq!(db.get_global_proxy_url().unwrap(), None);
        assert_eq!(get_current_proxy_url(), None);
        apply_proxy(previous.as_deref()).unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn invalid_stored_proxy_is_cleared_only_during_startup() {
        let _lock = lock_proxy_env();
        let previous = get_current_proxy_url();
        let db = Database::memory().unwrap();
        db.set_global_proxy_url(Some("://invalid")).unwrap();
        assert!(reload(&db).is_err());
        assert!(db.get_global_proxy_url().unwrap().is_some());
        initialize(&db);
        assert_eq!(db.get_global_proxy_url().unwrap(), None);
        assert_eq!(get_current_proxy_url(), None);
        apply_proxy(previous.as_deref()).unwrap();
    }
}
