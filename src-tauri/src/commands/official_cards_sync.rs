use tauri::{Emitter, Manager};

use crate::account_state::{
    AgyAccountState, ClaudeAccountState, CodebuddyAccountState, CodexOAuthState, CopilotAuthState,
    WorkBuddyAccountState, XaiOAuthState,
};
use crate::app_config::AppType;
use crate::services::provider::official_account_cards::{
    ensure_agy_native_login_card, release_hidden_current, sync_app_cards, OfficialAccountEntry,
    OFFICIAL_CARD_APPS,
};
use crate::store::AppState;

pub(crate) fn emit_official_cards_updated<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_type: &AppType,
) {
    let _ = app.emit(
        "official-account-cards-updated",
        serde_json::json!({ "appType": app_type.as_str() }),
    );
}

/// Read the account list under the same lock as explicit removal so an older snapshot
/// cannot recreate a card after its account has been deleted. The count covers created cards and
/// a direct pointer moved off a hidden card.
pub(super) async fn sync_saved_accounts<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &AppState,
    app_type: &AppType,
    edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
) -> Result<(Vec<OfficialAccountEntry>, usize), String> {
    if crate::services::provider::official_account_cards::auth_provider_for_app(app_type).is_none()
    {
        return Ok((Vec::new(), 0));
    }
    let guard = state
        .proxy_service
        .lock_switch_for_app(app_type.as_str())
        .await;
    // Without a readable account list nothing is known about which accounts are gone.
    let Some(accounts) = collect_saved_official_accounts(app, app_type, edition).await else {
        return Ok((Vec::new(), 0));
    };
    let db = state.db.clone();
    let app_type = app_type.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let created = sync_app_cards(&db, &app_type, &accounts)?;
        let released = release_hidden_current(&db, &app_type, &accounts)?;
        let native = app_type == AppType::Agy
            && ensure_agy_native_login_card(&db, |id| {
                accounts.iter().any(|account| account.id.trim() == id)
            })?;
        Ok((
            accounts,
            created + usize::from(released) + usize::from(native),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn sync_official_cards_and_emit<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &AppState,
    app_type: &AppType,
    edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
    notify_account_change: bool,
) -> bool {
    match sync_saved_accounts(app, state, app_type, edition).await {
        Ok((_, changed)) => {
            if changed > 0 || notify_account_change {
                emit_official_cards_updated(app, app_type);
            }
            changed > 0
        }
        Err(error) => {
            log::warn!("[OfficialAccountCards] 同步 {app_type} 官方账号卡片失败: {error}");
            false
        }
    }
}

/// `None` when the account list cannot be read, which says nothing about removed accounts.
pub(super) async fn collect_saved_official_accounts<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    app_type: &AppType,
    edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
) -> Option<Vec<OfficialAccountEntry>> {
    let accounts = match app_type {
        AppType::Claude => {
            let state = app_handle.try_state::<ClaudeAccountState>()?;
            state
                .0
                .try_list()
                .await
                .ok()?
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    login: account.label(),
                    id: account.id,
                })
                .collect()
        }
        AppType::Codex => {
            let state = app_handle.try_state::<CodexOAuthState>()?;
            state
                .0
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        AppType::GrokBuild => {
            let state = app_handle.try_state::<XaiOAuthState>()?;
            let manager = state.0.read().await;
            manager
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        AppType::Agy => {
            let state = app_handle.try_state::<AgyAccountState>()?;
            state
                .0
                .list()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    login: account.label(),
                    id: account.id,
                })
                .collect()
        }
        AppType::Copilot => {
            let state = app_handle.try_state::<CopilotAuthState>()?;
            let manager = state.0.read().await;
            manager
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        AppType::WorkBuddy => {
            let state = app_handle.try_state::<WorkBuddyAccountState>()?;
            let edition = edition.unwrap_or_else(crate::workbuddy_config::current_edition);
            state
                .run_blocking(move |manager| Ok(manager.list_for(edition)))
                .await
                .map(|accounts| {
                    accounts
                        .into_iter()
                        .map(|account| OfficialAccountEntry {
                            login: account.label(),
                            id: account.id,
                        })
                        .collect()
                })
                .ok()?
        }
        AppType::Codebuddy => {
            let state = app_handle.try_state::<CodebuddyAccountState>()?;
            state
                .0
                .list()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    login: account.label(),
                    id: account.id,
                })
                .collect()
        }
        _ => Vec::new(),
    };
    Some(accounts)
}

/// Adds missing cards for the local accounts at startup, preserving synced cards and metadata.
pub(crate) async fn sync_all_official_account_cards_on_startup(app_handle: &tauri::AppHandle) {
    let Some(app_state) = app_handle.try_state::<AppState>() else {
        return;
    };
    let mut changed = false;
    for (app_type, _) in OFFICIAL_CARD_APPS {
        changed |=
            sync_official_cards_and_emit(app_handle, app_state.inner(), app_type, None, false)
                .await;
    }
    if changed {
        crate::tray::refresh_tray_menu(app_handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::test_support::TestHome;
    use std::sync::Arc;

    #[test]
    #[serial_test::serial]
    fn public_proxy_states_share_the_registered_managers_with_official_cards() {
        use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
        use crate::proxy::providers::copilot_auth::CopilotAuthManager;
        use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
        use tokio::sync::RwLock;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let codex = Arc::new(CodexOAuthManager::new(path.clone()));
        let xai = Arc::new(RwLock::new(XaiOAuthManager::new(path.clone())));
        let copilot = Arc::new(RwLock::new(CopilotAuthManager::new(path)));
        let app = tauri::test::mock_builder()
            .manage(crate::CodexOAuthState(codex.clone()))
            .manage(crate::XaiOAuthState(xai.clone()))
            .manage(crate::CopilotAuthState(copilot.clone()))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let handle = app.handle();
        assert!(Arc::ptr_eq(&handle.state::<CodexOAuthState>().0, &codex));
        assert!(Arc::ptr_eq(&handle.state::<XaiOAuthState>().0, &xai));
        assert!(Arc::ptr_eq(&handle.state::<CopilotAuthState>().0, &copilot));
        tauri::async_runtime::block_on(async {
            for app_type in [AppType::Codex, AppType::GrokBuild, AppType::Copilot] {
                let accounts = collect_saved_official_accounts(handle, &app_type, None)
                    .await
                    .expect("registered account state");
                assert!(accounts.is_empty());
            }
        });
    }

    #[test]
    #[serial_test::serial]
    fn shared_account_state_distinguishes_unavailable_and_empty_snapshots() {
        use crate::services::workbuddy_account::{WorkBuddyAccountManager, WorkBuddyEdition};

        let dir = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let handle = app.handle();
        tauri::async_runtime::block_on(async {
            let app_type = AppType::WorkBuddy;
            let edition = Some(WorkBuddyEdition::Global);
            assert!(collect_saved_official_accounts(handle, &app_type, edition)
                .await
                .is_none());

            let manager = Arc::new(WorkBuddyAccountManager::new(dir.path().to_path_buf()));
            assert!(handle.manage(crate::WorkBuddyAccountState(manager.clone())));
            let registered = handle.state::<WorkBuddyAccountState>();
            assert!(Arc::ptr_eq(&registered.0, &manager));
            let accounts = collect_saved_official_accounts(handle, &app_type, edition)
                .await
                .unwrap();
            assert!(accounts.is_empty());
        });
    }

    #[test]
    #[serial_test::serial]
    fn claude_card_sync_distinguishes_unavailable_and_empty_indexes() {
        use crate::mode::current::direct_provider;
        use crate::services::claude_account::ClaudeAccountManager;
        use crate::services::provider::official_account_cards::{
            bound_official_account_id, official_account_card_id,
        };

        let home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let manager = Arc::new(ClaudeAccountManager::new(home.path().to_path_buf()));
        let app = tauri::test::mock_builder()
            .manage(ClaudeAccountState(manager.clone()))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let claude = AppType::Claude;
        let account = OfficialAccountEntry {
            id: "account:org".into(),
            login: "test@example.test".into(),
        };
        let id = official_account_card_id(&claude, &account.id);
        sync_app_cards(&state.db, &claude, &[account]).unwrap();
        state.db.set_current_provider(&claude, &id).unwrap();
        crate::settings::set_current_provider(&claude, Some(&id)).unwrap();
        let current = || direct_provider(&state.db, &claude).unwrap().unwrap();
        let index = home.path().join("claude_accounts.json");

        tauri::async_runtime::block_on(async {
            let collect = || collect_saved_official_accounts(app.handle(), &claude, None);
            let sync = || sync_saved_accounts(app.handle(), &state, &claude, None);
            let assert_unavailable = || async {
                assert!(manager.list().await.is_empty());
                assert!(collect().await.is_none());
                assert_eq!(sync().await.unwrap().1, 0);
                assert_eq!(current().id, id);
                assert_eq!(state.db.get_all_providers(&claude).unwrap().len(), 1);
            };

            assert!(collect().await.unwrap().is_empty());
            std::fs::create_dir(&index).unwrap();
            assert_unavailable().await;
            std::fs::remove_dir(&index).unwrap();
            for json in ["{", r#"{"version":2,"accounts":{}}"#] {
                std::fs::write(&index, json).unwrap();
                assert_unavailable().await;
                assert_eq!(std::fs::read_to_string(&index).unwrap(), json);
            }

            std::fs::write(&index, r#"{"version":1,"accounts":{}}"#).unwrap();
            assert!(collect().await.unwrap().is_empty());
            assert_eq!(sync().await.unwrap().1, 1);
            assert_eq!(bound_official_account_id(&claude, &current()), None);
            assert_eq!(sync().await.unwrap().1, 0);
        });
    }

    #[test]
    #[serial_test::serial]
    fn pending_sync_reads_accounts_after_removal_releases_the_switch_lock() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let app = tauri::test::mock_builder()
            .manage(CodexOAuthState(state.codex_oauth_manager.clone()))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        tauri::async_runtime::block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("gone", "token", "user")
                .await
                .unwrap();
            let guard = state.proxy_service.lock_switch_for_app("codex").await;
            let sync = sync_saved_accounts(app.handle(), &state, &AppType::Codex, None);
            futures::pin_mut!(sync);
            assert!(futures::poll!(sync.as_mut()).is_pending());
            state
                .codex_oauth_manager
                .remove_account("gone")
                .await
                .unwrap();
            drop(guard);
            let (accounts, created) = sync.await.unwrap();
            assert!(accounts.is_empty());
            assert_eq!(created, 0);
            assert!(state
                .db
                .get_all_providers(&AppType::Codex)
                .unwrap()
                .is_empty());
        });
    }
}
