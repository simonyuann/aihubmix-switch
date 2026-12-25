//! 登录命令、官方卡同步、代理与托盘共用的 Tauri 账号状态。
use crate::error::AppError;
use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
use crate::proxy::providers::copilot_auth::CopilotAuthManager;
use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
use crate::services::agy_account::AgyAccountManager;
use crate::services::claude_account::ClaudeAccountManager;
use crate::services::codebuddy_account::CodebuddyAccountManager;
use crate::services::workbuddy_account::WorkBuddyAccountManager;
use std::sync::Arc;
use tokio::sync::RwLock;

pub struct AgyAccountState(pub Arc<AgyAccountManager>);
pub struct ClaudeAccountState(pub Arc<ClaudeAccountManager>);
pub struct CodebuddyAccountState(pub Arc<CodebuddyAccountManager>);
/// Codex 管理器内部已有细粒度锁。直接共享 Arc，避免网络刷新期间持有外层锁阻塞账号切换。
pub struct CodexOAuthState(pub Arc<CodexOAuthManager>);
pub struct CopilotAuthState(pub Arc<RwLock<CopilotAuthManager>>);
pub struct WorkBuddyAccountState(pub Arc<WorkBuddyAccountManager>);
pub struct XaiOAuthState(pub Arc<RwLock<XaiOAuthManager>>);

impl WorkBuddyAccountState {
    /// WorkBuddy 的同步文件操作与子进程在阻塞线程池运行，复用应用注册的管理器。
    pub(crate) async fn run_blocking<T: Send + 'static>(
        &self,
        job: impl FnOnce(&WorkBuddyAccountManager) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, String> {
        let manager = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || job(&manager))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn shared_account_runner_uses_the_registered_manager_off_the_runtime_thread() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(WorkBuddyAccountManager::new(dir.path().to_path_buf()));
        let state = WorkBuddyAccountState(manager.clone());
        let caller = std::thread::current().id();
        let worker = state
            .run_blocking(move |registered| {
                assert!(std::ptr::eq(registered, manager.as_ref()));
                Ok(std::thread::current().id())
            })
            .await
            .unwrap();
        assert_ne!(caller, worker);
        let error = AppError::Config("fixture failure".into());
        let expected = error.to_string();
        let result = state.run_blocking(move |_| Err::<(), _>(error)).await;
        assert_eq!(result.unwrap_err(), expected);
    }
}
