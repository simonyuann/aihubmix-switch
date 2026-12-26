use std::future::Future;

use serde_json::{json, Value};

use crate::database::Database;
use crate::error::AppError;
use crate::services::sync_protocol::{run_with_sync_lock, sync_mutex, DownloadedSnapshot};
use crate::services::{model_pricing, PromptService, ProviderService};
use crate::settings::{self, WebDavSyncStatus};
use crate::store::AppState;

/// A remote sync backend (WebDAV or S3). Both backends' Tauri commands run
/// the shared logic below; a backend only supplies its settings, service
/// calls, and messages.
pub(crate) trait SyncBackend: 'static {
    type Settings: Send + Sync + PartialEq + 'static;
    /// Used in the "connection ok" message and the log prefix.
    const NAME: &'static str;
    /// `(key, zh, en)` of the "not configured" error.
    const NOT_CONFIGURED: [&'static str; 3];
    /// `(key, zh, en)` of the "disabled" error.
    const DISABLED: [&'static str; 3];

    fn load() -> Option<Self::Settings>;
    fn store(settings: Option<Self::Settings>) -> Result<(), AppError>;
    fn store_status(status: WebDavSyncStatus) -> Result<(), AppError>;
    fn is_enabled(settings: &Self::Settings) -> bool;
    fn status_mut(settings: &mut Self::Settings) -> &mut WebDavSyncStatus;
    /// The credential the frontend sends empty when the user did not edit it.
    fn secret_mut(settings: &mut Self::Settings) -> &mut String;
    fn normalize_and_validate(settings: &mut Self::Settings) -> Result<(), AppError>;
    /// Keeps this backend's auto sync from reacting to DB writes while alive.
    fn suppress_auto_sync() -> impl Send + 'static;
    fn check_connection(
        settings: &Self::Settings,
    ) -> impl Future<Output = Result<(), AppError>> + Send + '_;
    fn upload<'a>(
        db: &'a Database,
        settings: &'a mut Self::Settings,
        allow_plaintext_overwrite: bool,
    ) -> impl Future<Output = Result<Value, AppError>> + Send + 'a;
    fn download(
        settings: &Self::Settings,
    ) -> impl Future<Output = Result<DownloadedSnapshot, AppError>> + Send + '_;
    fn fetch_remote_info(
        settings: &Self::Settings,
    ) -> impl Future<Output = Result<Option<Value>, AppError>> + Send + '_;
}

fn localized_error([key, zh, en]: [&'static str; 3]) -> String {
    AppError::localized(key, zh, en).to_string()
}

fn persist_sync_error<B: SyncBackend>(settings: &mut B::Settings, error: &AppError, source: &str) {
    let status = B::status_mut(settings);
    status.last_error = Some(error.to_string());
    status.last_error_source = Some(source.to_string());
    if B::store_status(status.clone()).is_err() {
        // The original error can contain request data. Do not print it or the credentials.
        log::warn!(
            "[{}] Failed to persist {source} synchronization error",
            B::NAME
        );
    }
}

fn require_enabled_settings<B: SyncBackend>() -> Result<B::Settings, String> {
    let settings = B::load().ok_or_else(|| localized_error(B::NOT_CONFIGURED))?;
    if !B::is_enabled(&settings) {
        return Err(localized_error(B::DISABLED));
    }
    Ok(settings)
}

fn resolve_secret_for_request<B: SyncBackend>(
    mut incoming: B::Settings,
    existing: Option<B::Settings>,
    preserve_empty_secret: bool,
) -> B::Settings {
    if let Some(mut existing_settings) = existing {
        if preserve_empty_secret && B::secret_mut(&mut incoming).is_empty() {
            *B::secret_mut(&mut incoming) = std::mem::take(B::secret_mut(&mut existing_settings));
        }
    }
    incoming
}

// A queued action may carry the user's overwrite confirmation. It only applies
// to the configuration it was started with. Status writes from a preceding
// operation are harmless and must survive a queued transfer.
async fn begin_transfer<B: SyncBackend>(
) -> Result<(tokio::sync::MutexGuard<'static, ()>, B::Settings), String> {
    let mut requested = require_enabled_settings::<B>()?;
    let guard = sync_mutex().lock().await;
    let mut current = require_enabled_settings::<B>()?;
    *B::status_mut(&mut requested) = B::status_mut(&mut current).clone();
    if requested != current {
        return Err(localized_error([
            "sync.settings_changed",
            "等待期间同步配置已更改，本次操作已取消。请核对远端位置后重试。",
            "Sync settings changed while waiting. Check the destination and try again.",
        ]));
    }
    Ok((guard, current))
}

// Network I/O is cancellable. From the first write on, a detached waiter must
// not lose a restore error, skip projection or allow a second restore to start.
async fn commit_download<B: SyncBackend>(
    guard: tokio::sync::MutexGuard<'static, ()>,
    mut settings: B::Settings,
    apply: impl FnOnce() -> Result<Value, AppError> + Send + 'static,
    project: impl FnOnce() -> Result<(), AppError> + Send + 'static,
) -> Result<Value, String> {
    tauri::async_runtime::spawn(async move {
        let _sync_guard = guard;
        let applied = tauri::async_runtime::spawn_blocking(move || {
            // Do not swallow unrelated local changes during network I/O.
            let _suppression = B::suppress_auto_sync();
            apply()
        })
        .await
        .unwrap_or_else(|error| Err(AppError::Message(error.to_string())));
        let result = map_sync_result(applied, |error| {
            log::warn!("[{}] Failed to apply the downloaded snapshot", B::NAME);
            persist_sync_error::<B>(&mut settings, error, "manual_restore");
        })?;

        // After a successful import, projection failure is only a warning.
        let projected = tauri::async_runtime::spawn_blocking(project)
            .await
            .map_err(|error| error.to_string());
        let warning = post_sync_warning_from_result(projected);
        if let Some(msg) = warning.as_ref() {
            log::warn!("[{}] post-download sync warning: {msg}", B::NAME);
        }
        Ok(attach_warning(result, warning))
    })
    .await
    .map_err(|error| error.to_string())?
}

fn map_sync_result<T, F>(result: Result<T, AppError>, on_error: F) -> Result<T, String>
where
    F: FnOnce(&AppError),
{
    match result {
        Ok(value) => Ok(value),
        Err(err) => {
            on_error(&err);
            Err(err.to_string())
        }
    }
}

pub(crate) async fn test_connection<B: SyncBackend>(
    settings: B::Settings,
    preserve_empty_secret: Option<bool>,
) -> Result<Value, String> {
    let preserve_empty = preserve_empty_secret.unwrap_or(true);
    let resolved = resolve_secret_for_request::<B>(settings, B::load(), preserve_empty);
    B::check_connection(&resolved).await?;
    Ok(json!({
        "success": true,
        "message": format!("{} connection ok", B::NAME)
    }))
}

pub(crate) async fn sync_upload<B: SyncBackend>(
    state: &AppState,
    allow_plaintext_overwrite: bool,
) -> Result<Value, String> {
    let (guard, mut settings) = begin_transfer::<B>().await?;
    let result = B::upload(&state.db, &mut settings, allow_plaintext_overwrite).await;
    drop(guard);
    map_sync_result(result, |error| {
        persist_sync_error::<B>(&mut settings, error, "manual")
    })
}

pub(crate) async fn sync_download<B: SyncBackend>(state: &AppState) -> Result<Value, String> {
    let (guard, mut settings) = begin_transfer::<B>().await?;
    let snapshot = map_sync_result(B::download(&settings).await, |error| {
        persist_sync_error::<B>(&mut settings, error, "manual")
    })?;
    let db = state.db.clone();
    let state = state.clone();
    commit_download::<B>(
        guard,
        settings,
        move || snapshot.apply(&db, B::store_status),
        move || run_post_import_sync(&state),
    )
    .await
}

pub(crate) async fn sync_save_settings<B: SyncBackend>(
    settings: B::Settings,
    password_touched: Option<bool>,
) -> Result<Value, String> {
    let _guard = sync_mutex().lock().await;
    let password_touched = password_touched.unwrap_or(false);
    let mut existing = B::load();
    // Preserve server-owned fields that the frontend does not manage
    let existing_status = existing.as_mut().map(|s| B::status_mut(s).clone());
    let mut sync_settings = resolve_secret_for_request::<B>(settings, existing, !password_touched);
    if let Some(status) = existing_status {
        *B::status_mut(&mut sync_settings) = status;
    }

    B::normalize_and_validate(&mut sync_settings)?;
    B::store(Some(sync_settings))?;
    Ok(json!({ "success": true }))
}

/// Forget the saved config (connection, credentials, remote root, status) on
/// this device. Remote snapshots are left untouched.
pub(crate) async fn sync_clear_settings<B: SyncBackend>() -> Result<Value, String> {
    run_with_sync_lock(async { B::store(None) }).await?;
    Ok(json!({ "success": true }))
}

pub(crate) async fn sync_fetch_remote_info<B: SyncBackend>() -> Result<Value, String> {
    let settings = require_enabled_settings::<B>()?;
    let info = B::fetch_remote_info(&settings).await?;
    Ok(info.unwrap_or(json!({ "empty": true })))
}

pub(crate) fn run_post_import_sync(app_state: &AppState) -> Result<(), AppError> {
    let mut failures = Vec::new();

    if let Err(error) = ProviderService::sync_current_to_live(app_state) {
        failures.push(format!("live configuration: {error}"));
    }
    if let Err(error) = PromptService::sync_all_to_live(app_state) {
        failures.push(format!("prompts: {error}"));
    }
    if let Err(error) = model_pricing::sync_local_model_pricing(&app_state.db) {
        failures.push(format!("model pricing: {error}"));
    }
    if let Err(error) = settings::reload_settings() {
        failures.push(format!("settings cache: {error}"));
    }

    match app_state.db.get_log_config() {
        Ok(log_config) => log::set_max_level(log_config.to_level_filter()),
        Err(error) => {
            log::set_max_level(log::LevelFilter::Info);
            failures.push(format!("runtime log level: {error}"));
        }
    }
    if let Err(error) = crate::services::global_proxy::reload(&app_state.db) {
        failures.push(format!("global proxy: {error}"));
    }
    app_state.usage_cache.invalidate_all();

    if failures.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "部分导入后同步失败: {}",
            failures.join("; ")
        )))
    }
}

fn post_sync_warning<E: std::fmt::Display>(err: E) -> String {
    AppError::localized(
        "sync.post_operation_sync_failed",
        format!("后置同步状态失败: {err}"),
        format!("Post-operation synchronization failed: {err}"),
    )
    .to_string()
}

pub(crate) fn post_sync_warning_from_result(
    result: Result<Result<(), AppError>, String>,
) -> Option<String> {
    match result {
        Ok(Ok(())) => None,
        Ok(Err(err)) => Some(post_sync_warning(err)),
        Err(err) => Some(post_sync_warning(err)),
    }
}

pub(crate) fn attach_warning(mut value: Value, warning: Option<String>) -> Value {
    if let Some(message) = warning {
        if let Some(obj) = value.as_object_mut() {
            obj.insert("warning".to_string(), Value::String(message));
        }
    }
    value
}

pub(crate) fn success_payload_with_warning(backup_id: String, warning: Option<String>) -> Value {
    attach_warning(
        json!({
            "success": true,
            "message": "SQL imported successfully",
            "backupId": backup_id
        }),
        warning,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        attach_warning, begin_transfer, commit_download, map_sync_result, persist_sync_error,
        post_sync_warning_from_result, require_enabled_settings, resolve_secret_for_request,
        sync_clear_settings, SyncBackend,
    };
    use crate::commands::{s3_sync::S3Backend, webdav_sync::WebDavBackend};
    use crate::error::AppError;
    use crate::services::sync_protocol::{run_with_sync_lock, sync_mutex};
    use crate::settings::{S3SyncSettings, WebDavSyncSettings};
    use crate::test_support::TestHome;
    use serde::{de::DeserializeOwned, Serialize};
    use serde_json::json;
    use serial_test::serial;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn webdav_sample(enabled: bool) -> WebDavSyncSettings {
        WebDavSyncSettings {
            enabled,
            base_url: "https://dav.example.com/dav/".to_string(),
            username: "alice".to_string(),
            password: "secret".to_string(),
            remote_root: "cc-switch-sync".to_string(),
            profile: "default".to_string(),
            ..WebDavSyncSettings::default()
        }
    }

    fn s3_sample(enabled: bool) -> S3SyncSettings {
        S3SyncSettings {
            enabled,
            region: "us-east-1".to_string(),
            bucket: "my-bucket".to_string(),
            access_key_id: "AKID".to_string(),
            secret_access_key: "SECRET".to_string(),
            ..S3SyncSettings::default()
        }
    }

    /// Settings as JSON without the status, to compare everything else.
    fn without_status<S: Serialize>(settings: &S) -> serde_json::Value {
        let mut value = serde_json::to_value(settings).expect("serialize settings");
        value
            .as_object_mut()
            .expect("settings object")
            .remove("status");
        value
    }

    async fn download_suppression_only_covers_application<B: SyncBackend>(
        is_suppressed: fn() -> bool,
        sample: fn(bool) -> B::Settings,
    ) {
        let _home = TestHome::new();
        B::store(Some(sample(true))).unwrap();
        let guard = sync_mutex().lock().await;
        let operation = begin_transfer::<B>();
        tokio::pin!(operation);
        assert!(futures::poll!(operation.as_mut()).is_pending());
        assert!(!is_suppressed());

        // An earlier clear wins. The queued transfer cannot reuse old settings.
        B::store(None).unwrap();
        drop(guard);
        assert!(operation.await.is_err());
        assert!(!is_suppressed());

        B::store(Some(sample(true))).unwrap();
        let (gate, settings) = begin_transfer::<B>().await.unwrap();
        assert!(
            !is_suppressed(),
            "downloads must still observe unrelated edits"
        );
        let caller = std::thread::current().id();
        let projection_entered = Arc::new(AtomicBool::new(false));
        let entered = projection_entered.clone();
        let payload = commit_download::<B>(
            gate,
            settings,
            move || {
                assert_ne!(std::thread::current().id(), caller);
                assert!(is_suppressed());
                assert!(sync_mutex().try_lock().is_err());
                Ok(json!({"status": "downloaded", "sourceLayout": "legacy"}))
            },
            move || {
                assert!(!is_suppressed());
                assert!(sync_mutex().try_lock().is_err());
                entered.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(
            payload,
            json!({"status": "downloaded", "sourceLayout": "legacy"})
        );
        assert!(projection_entered.load(Ordering::SeqCst));
        assert!(!is_suppressed());
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial]
    async fn cancelled_waiter_retains_restore_errors() {
        let _home = TestHome::new();
        S3Backend::store(Some(s3_sample(true))).unwrap();
        let deadline = Duration::from_secs(5);
        let (gate, settings) = begin_transfer::<S3Backend>().await.unwrap();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let mut download = Box::pin(commit_download::<S3Backend>(
            gate,
            settings,
            move || {
                entered.send(()).unwrap();
                wait.recv_timeout(deadline).unwrap();
                Err(AppError::Config("rollback at saved-location".into()))
            },
            || panic!("failed import cannot be projected"),
        ));
        tokio::select! {
            result = &mut download => panic!("restore ended before release: {result:?}"),
            result = tokio::time::timeout(deadline, started) => result.unwrap().unwrap(),
        }
        drop(download);
        release.send(()).unwrap();
        let _done = tokio::time::timeout(deadline, sync_mutex().lock())
            .await
            .unwrap();
        let saved = S3Backend::load().unwrap().status;
        assert_eq!(saved.last_error_source.as_deref(), Some("manual_restore"));
        assert!(saved.last_error.unwrap().contains("saved-location"));
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial]
    async fn cancellation_during_apply_still_projects_before_unlocking() {
        let _home = TestHome::new();
        let deadline = Duration::from_secs(5);
        let (applying, started) = tokio::sync::oneshot::channel();
        let (finish, blocked) = std::sync::mpsc::channel();
        let (projecting, projected) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let mut download = Box::pin(commit_download::<S3Backend>(
            sync_mutex().lock().await,
            s3_sample(true),
            move || {
                applying.send(()).unwrap();
                blocked.recv_timeout(deadline).unwrap();
                Ok(json!({"status": "downloaded"}))
            },
            move || {
                projecting.send(()).unwrap();
                wait.recv_timeout(deadline).unwrap();
                Ok(())
            },
        ));
        tokio::select! {
            result = &mut download => panic!("restore ended before release: {result:?}"),
            result = tokio::time::timeout(deadline, started) => result.unwrap().unwrap(),
        }
        drop(download);
        assert!(sync_mutex().try_lock().is_err(), "DB write still running");
        finish.send(()).unwrap();
        tokio::time::timeout(deadline, projected)
            .await
            .unwrap()
            .unwrap();
        assert!(sync_mutex().try_lock().is_err(), "projection still running");
        release.send(()).unwrap();
        drop(
            tokio::time::timeout(deadline, sync_mutex().lock())
                .await
                .unwrap(),
        );
    }

    #[tokio::test]
    #[serial]
    async fn failed_apply_skips_projection_and_post_commit_errors_only_warn() {
        let _home = TestHome::new();
        WebDavBackend::store(Some(webdav_sample(true))).unwrap();
        let failed = commit_download::<WebDavBackend>(
            sync_mutex().lock().await,
            webdav_sample(true),
            || Err(AppError::Config("import failed".into())),
            || panic!("must never project a failed import"),
        )
        .await;
        assert!(failed.unwrap_err().contains("import failed"));

        let result = commit_download::<WebDavBackend>(
            sync_mutex().lock().await,
            webdav_sample(true),
            || Ok(json!({"status": "downloaded", "sourcePath": "old"})),
            || Err(AppError::Config("projection failed".into())),
        )
        .await
        .unwrap();
        assert_eq!(result["status"], "downloaded");
        assert_eq!(result["sourcePath"], "old");
        assert!(result["warning"]
            .as_str()
            .unwrap()
            .contains("projection failed"));
    }

    /// `secret_field` is the JSON name of the field the frontend sends empty
    /// when the user did not retype the secret.
    fn resolve_secret_for_request_honours_preserve_flag<B: SyncBackend>(
        sample: fn(bool) -> B::Settings,
        secret_field: &str,
    ) where
        B::Settings: Serialize + DeserializeOwned,
    {
        let secret_of = |settings: &B::Settings| {
            serde_json::to_value(settings).expect("serialize settings")[secret_field].clone()
        };
        let empty_secret = || {
            let mut value = serde_json::to_value(sample(true)).expect("serialize settings");
            value[secret_field] = json!("");
            serde_json::from_value::<B::Settings>(value).expect("deserialize settings")
        };

        let preserved = resolve_secret_for_request::<B>(empty_secret(), Some(sample(true)), true);
        assert_eq!(secret_of(&preserved), secret_of(&sample(true)));
        assert_eq!(without_status(&preserved), without_status(&sample(true)));

        let cleared = resolve_secret_for_request::<B>(empty_secret(), Some(sample(true)), false);
        assert_eq!(secret_of(&cleared), json!(""));
    }

    fn persist_sync_error_updates_status_without_overwriting_credentials<B: SyncBackend>(
        sample: fn(bool) -> B::Settings,
    ) where
        B::Settings: Serialize,
    {
        let _home = TestHome::new();
        B::store(Some(sample(true))).expect("seed settings");

        let mut current = sample(true);
        persist_sync_error::<B>(
            &mut current,
            &AppError::Config("boom".to_string()),
            "manual",
        );

        let mut after = B::load().expect("read settings");
        assert_eq!(without_status(&after), without_status(&sample(true)));
        let status = B::status_mut(&mut after);
        assert!(
            status
                .last_error
                .as_deref()
                .unwrap_or_default()
                .contains("boom"),
            "status error should be updated"
        );
        assert_eq!(status.last_error_source.as_deref(), Some("manual"));
    }

    fn require_enabled_settings_checks_enabled<B: SyncBackend>(sample: fn(bool) -> B::Settings)
    where
        B::Settings: Serialize,
    {
        let _home = TestHome::new();
        B::store(Some(sample(false))).expect("seed disabled settings");
        let err = require_enabled_settings::<B>()
            .err()
            .expect("disabled settings should fail");
        assert!(
            err.contains("disabled") || err.contains("未启用"),
            "unexpected error: {err}"
        );

        B::store(Some(sample(true))).expect("seed enabled settings");
        let settings =
            require_enabled_settings::<B>().expect("enabled settings should be accepted");
        assert_eq!(without_status(&settings), without_status(&sample(true)));
    }

    async fn clear_waits_for_lock_then_forgets<B: SyncBackend>(sample: fn(bool) -> B::Settings) {
        let _home = TestHome::new();
        B::store(Some(sample(true))).expect("seed settings");

        let guard = sync_mutex().lock().await;
        let clear = sync_clear_settings::<B>();
        tokio::pin!(clear);
        assert!(
            tokio::time::timeout(Duration::from_millis(40), clear.as_mut())
                .await
                .is_err(),
            "clearing must wait while a sync operation holds the global lock"
        );
        assert!(
            B::load().is_some(),
            "the config must survive until the lock is free"
        );

        drop(guard);
        let result = tokio::time::timeout(Duration::from_secs(1), clear.as_mut())
            .await
            .expect("clear should finish after lock release")
            .expect("clear should succeed");
        assert_eq!(result, json!({ "success": true }));
        assert!(B::load().is_none(), "the saved config must be gone");
    }

    /// Every behavior test runs for each backend, so a backend can only
    /// differ in its `SyncBackend` impl, never in the command logic.
    macro_rules! backend_tests {
        ($name:ident, $backend:ty, $sample:expr, $secret_field:expr, $is_suppressed:path) => {
            mod $name {
                use super::*;

                #[tokio::test]
                #[serial]
                async fn queued_confirmation_cannot_follow_a_changed_target_or_credential() {
                    let _home = TestHome::new();
                    for change in ["profile", "credential", "status"] {
                        <$backend>::store(Some($sample(true))).unwrap();
                        let guard = sync_mutex().lock().await;
                        let operation = begin_transfer::<$backend>();
                        tokio::pin!(operation);
                        assert!(futures::poll!(operation.as_mut()).is_pending());
                        let mut next = $sample(true);
                        match change {
                            "profile" => next.profile = "another-destination".into(),
                            "credential" => *<$backend>::secret_mut(&mut next) = "changed".into(),
                            _ => next.status.last_sync_at = Some(123),
                        }
                        <$backend>::store(Some(next)).unwrap();
                        drop(guard);
                        let result = operation.await;
                        if change == "status" {
                            assert_eq!(result.unwrap().1.status.last_sync_at, Some(123));
                        } else {
                            assert!(
                                result.is_err(),
                                "stale confirmation survived {change} change"
                            );
                        }
                    }
                }

                #[tokio::test]
                #[serial]
                async fn download_suppression_only_covers_application() {
                    super::download_suppression_only_covers_application::<$backend>(
                        $is_suppressed,
                        $sample,
                    )
                    .await;
                }

                #[test]
                fn resolve_secret_for_request_honours_preserve_flag() {
                    super::resolve_secret_for_request_honours_preserve_flag::<$backend>(
                        $sample,
                        $secret_field,
                    );
                }

                #[test]
                #[serial]
                fn persist_sync_error_updates_status_without_overwriting_credentials() {
                    super::persist_sync_error_updates_status_without_overwriting_credentials::<
                        $backend,
                    >($sample);
                }

                #[test]
                #[serial]
                fn require_enabled_settings_checks_enabled() {
                    super::require_enabled_settings_checks_enabled::<$backend>($sample);
                }

                #[tokio::test]
                #[serial]
                async fn clear_settings_waits_for_the_sync_lock_then_forgets_the_config() {
                    super::clear_waits_for_lock_then_forgets::<$backend>($sample).await;
                }
            }
        };
    }

    backend_tests!(
        webdav,
        WebDavBackend,
        webdav_sample,
        "password",
        crate::services::webdav_auto_sync::is_auto_sync_suppressed
    );
    backend_tests!(
        s3,
        S3Backend,
        s3_sample,
        "secretAccessKey",
        crate::services::s3_auto_sync::is_auto_sync_suppressed
    );

    #[tokio::test]
    #[serial]
    async fn map_sync_result_runs_error_handler_after_lock_release() {
        let result =
            run_with_sync_lock(async { Err::<(), AppError>(AppError::Config("boom".to_string())) })
                .await;

        let mut lock_released = false;
        let mapped = map_sync_result(result, |_| {
            lock_released = sync_mutex().try_lock().is_ok();
        });

        assert!(mapped.is_err());
        assert!(lock_released);
    }

    #[test]
    fn post_sync_warning_formats_errors_and_attaches_to_payload() {
        assert!(post_sync_warning_from_result(Ok(Ok(()))).is_none());
        assert!(post_sync_warning_from_result(Ok(Err(AppError::Config("boom".into())))).is_some());
        assert!(post_sync_warning_from_result(Err("task panicked".into())).is_some());

        let updated = attach_warning(
            json!({ "status": "downloaded" }),
            Some("post sync warning".to_string()),
        );
        assert_eq!(
            updated.get("status").and_then(|v| v.as_str()),
            Some("downloaded")
        );
        assert_eq!(
            updated.get("warning").and_then(|v| v.as_str()),
            Some("post sync warning")
        );
    }
}
