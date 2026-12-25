use crate::database::Database;
use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
use crate::services::prompt::PendingPromptWrites;
use crate::services::{ProxyService, UsageCache};
use std::sync::{Arc, Weak};

/// `AppState` 的弱引用视图，供后台服务（如故障转移路由回写）在无 `tauri::AppHandle`
/// 时安全还原 `AppState` 而不形成强引用环。
#[derive(Clone)]
pub(crate) struct WeakAppState {
    db: Weak<Database>,
    usage_cache: Weak<UsageCache>,
    pending_prompt_writes: Weak<PendingPromptWrites>,
    codex_oauth_manager: Weak<CodexOAuthManager>,
    xai_oauth_manager: Weak<tokio::sync::RwLock<XaiOAuthManager>>,
}

impl WeakAppState {
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self {
            db: Arc::downgrade(&state.db),
            usage_cache: Arc::downgrade(&state.usage_cache),
            pending_prompt_writes: Arc::downgrade(&state.pending_prompt_writes),
            codex_oauth_manager: Arc::downgrade(&state.codex_oauth_manager),
            xai_oauth_manager: Arc::downgrade(&state.xai_oauth_manager),
        }
    }

    pub(crate) fn upgrade(&self, proxy_service: ProxyService) -> Option<AppState> {
        Some(AppState {
            db: self.db.upgrade()?,
            proxy_service,
            usage_cache: self.usage_cache.upgrade()?,
            pending_prompt_writes: self.pending_prompt_writes.upgrade()?,
            codex_oauth_manager: self.codex_oauth_manager.upgrade()?,
            xai_oauth_manager: self.xai_oauth_manager.upgrade()?,
        })
    }
}

/// 全局应用状态
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub proxy_service: ProxyService,
    pub usage_cache: Arc<UsageCache>,
    pub(crate) pending_prompt_writes: Arc<PendingPromptWrites>,
    // 内部已使用细粒度锁（accounts/access_tokens/refresh_locks），所有方法均为
    // `&self`，无需外层 RwLock；避免持有粗粒度锁跨网络刷新导致的连锁阻塞。
    pub codex_oauth_manager: Arc<CodexOAuthManager>,
    /// 授权中心的 xAI 账号；切 Grok 官方卡时换 Grok CLI 登录也用这一个实例
    pub xai_oauth_manager: Arc<tokio::sync::RwLock<XaiOAuthManager>>,
}

impl AppState {
    /// Run work that needs multiple application services off the UI thread.
    /// The worker owns the same shared state even if the caller is cancelled.
    /// DB-only jobs that return AppError use Database::run_blocking.
    pub(crate) async fn run_db_task<T, E, F>(&self, task: F) -> Result<T, String>
    where
        T: Send + 'static,
        E: Into<String> + Send + 'static,
        F: FnOnce(&AppState) -> Result<T, E> + Send + 'static,
    {
        let state = self.clone();
        tauri::async_runtime::spawn_blocking(move || task(&state))
            .await
            .map_err(|error| format!("数据库任务失败: {error}"))?
            .map_err(Into::into)
    }

    /// Queue before occupying a blocking thread. Once dispatched, the job
    /// keeps the lock until the entire read-modify-write operation finishes,
    /// even if the awaiting IPC future goes away.
    pub(crate) async fn run_serial_db_task<T, E, F>(
        &self,
        gate: &'static tokio::sync::Mutex<()>,
        task: F,
    ) -> Result<T, String>
    where
        T: Send + 'static,
        E: Into<String> + Send + 'static,
        F: FnOnce(&AppState) -> Result<T, E> + Send + 'static,
    {
        let guard = gate.lock().await;
        self.run_db_task(move |state| {
            let _guard = guard;
            task(state)
        })
        .await
    }

    /// 创建新的应用状态
    pub fn new(db: Arc<Database>) -> Self {
        let codex_oauth_manager =
            Arc::new(CodexOAuthManager::new(crate::config::get_app_config_dir()));
        let xai_oauth_manager = Arc::new(tokio::sync::RwLock::new(XaiOAuthManager::new(
            crate::config::get_app_config_dir(),
        )));
        let proxy_service = ProxyService::new(db.clone());

        let state = Self {
            db,
            proxy_service,
            usage_cache: Arc::new(UsageCache::new()),
            pending_prompt_writes: Arc::default(),
            codex_oauth_manager,
            xai_oauth_manager,
        };
        state.proxy_service.bind_app_state(&state);
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn database_job_uses_the_active_state_off_the_caller_thread() {
        let _home = crate::test_support::TestHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let caller = std::thread::current().id();
        let result = state
            .run_db_task(move |active| {
                assert_ne!(std::thread::current().id(), caller);
                assert!(Arc::ptr_eq(&active.db, &db));
                Err::<(), _>("job failed")
            })
            .await;
        assert_eq!(result, Err("job failed".into()));
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn cancelling_a_command_does_not_unlock_its_running_write() {
        use std::time::Duration;

        static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _home = crate::test_support::TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let (started, ready) = tokio::sync::oneshot::channel();
        let (finish, worker) = std::sync::mpsc::channel();
        let deadline = Duration::from_secs(5);
        let mut command = Box::pin(state.run_serial_db_task(&GATE, move |_| {
            started.send(()).unwrap();
            worker.recv_timeout(deadline).unwrap();
            Ok::<_, String>(())
        }));
        tokio::select! {
            result = &mut command => panic!("write unexpectedly finished: {result:?}"),
            result = tokio::time::timeout(deadline, ready) => result.unwrap().unwrap(),
        }
        drop(command);
        assert!(GATE.try_lock().is_err(), "write was still running");
        finish.send(()).unwrap();
        drop(tokio::time::timeout(deadline, GATE.lock()).await.unwrap());
    }
}
