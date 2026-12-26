use serde::Serialize;
use std::sync::{OnceLock, RwLock};

pub(crate) const DB_VERSION_TOO_NEW: &str = "db_version_too_new";

#[derive(Debug, Clone, Serialize)]
pub struct InitErrorPayload {
    pub path: String,
    pub error: String,
    /// 错误类别。`Some("db_version_too_new")` 表示数据库版本过新（应用过旧），
    /// 前端据此展示「升级应用」恢复界面而非直接退出。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// 磁盘上数据库的 user_version（数据库版本过新时填充）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_version: Option<i32>,
    /// 当前应用支持的 SCHEMA_VERSION（数据库版本过新时填充）。
    /// 当升级到最新版后 db_version 仍 > supported_version，说明可能由第三方客户端创建。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported_version: Option<i32>,
}

static INIT_ERROR: OnceLock<RwLock<Option<InitErrorPayload>>> = OnceLock::new();

fn cell() -> &'static RwLock<Option<InitErrorPayload>> {
    INIT_ERROR.get_or_init(|| RwLock::new(None))
}

pub fn set_init_error(payload: InitErrorPayload) {
    if let Ok(mut guard) = cell().write() {
        *guard = Some(payload);
    }
}

pub fn get_init_error() -> Option<InitErrorPayload> {
    cell().read().ok()?.clone()
}

/// Only the native database preflight can enter this mode, before a session exists.
pub(crate) fn in_database_recovery() -> bool {
    matches!(
        get_init_error(),
        Some(InitErrorPayload {
            kind: Some(kind),
            db_version: Some(db),
            supported_version: Some(supported),
            ..
        }) if kind == DB_VERSION_TOO_NEW && db > supported
    )
}

// ============================================================
// 迁移结果状态
// ============================================================

static MIGRATION_SUCCESS: OnceLock<RwLock<bool>> = OnceLock::new();

fn migration_cell() -> &'static RwLock<bool> {
    MIGRATION_SUCCESS.get_or_init(|| RwLock::new(false))
}

pub fn set_migration_success() {
    if let Ok(mut guard) = migration_cell().write() {
        *guard = true;
    }
}

/// 获取并消费迁移成功状态（只返回一次 true，之后返回 false）
pub fn take_migration_success() -> bool {
    if let Ok(mut guard) = migration_cell().write() {
        let val = *guard;
        *guard = false;
        val
    } else {
        false
    }
}

// ============================================================
// Skills SSOT 迁移结果状态
// ============================================================

#[derive(Debug, Clone, Serialize)]
pub struct SkillsMigrationPayload {
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

static SKILLS_MIGRATION_RESULT: OnceLock<RwLock<Option<SkillsMigrationPayload>>> = OnceLock::new();

fn skills_migration_cell() -> &'static RwLock<Option<SkillsMigrationPayload>> {
    SKILLS_MIGRATION_RESULT.get_or_init(|| RwLock::new(None))
}

pub fn set_skills_migration_result(count: usize) {
    if let Ok(mut guard) = skills_migration_cell().write() {
        *guard = Some(SkillsMigrationPayload { count, error: None });
    }
}

pub fn set_skills_migration_error(error: String) {
    if let Ok(mut guard) = skills_migration_cell().write() {
        *guard = Some(SkillsMigrationPayload {
            count: 0,
            error: Some(error),
        });
    }
}

/// 获取并消费 Skills 迁移结果（只返回一次 Some，之后返回 None）
pub fn take_skills_migration_result() -> Option<SkillsMigrationPayload> {
    if let Ok(mut guard) = skills_migration_cell().write() {
        guard.take()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn init_error_roundtrip() {
        let previous = cell().write().unwrap().take();
        let payload = InitErrorPayload {
            path: "/tmp/config.json".into(),
            error: "broken json".into(),
            kind: None,
            db_version: None,
            supported_version: None,
        };
        set_init_error(payload.clone());
        let got = get_init_error().expect("should get payload back");
        *cell().write().unwrap() = previous;
        assert_eq!(got.path, payload.path);
        assert_eq!(got.error, payload.error);
    }

    #[test]
    #[serial_test::serial]
    fn signed_out_recovery_allows_only_the_required_extra_commands() {
        use crate::product_policy::{authenticated, ipc_allowed, set_session};

        let previous = cell().write().unwrap().take();
        let signed_in = authenticated();
        set_session(0);
        let recovery_commands = [
            "check_app_update_available",
            "install_update_and_restart",
            "open_app_config_folder",
        ];
        let normal = recovery_commands.map(ipc_allowed);
        let mut payload = InitErrorPayload {
            path: "cc-switch.db".into(),
            error: "test".into(),
            kind: None,
            db_version: Some(31),
            supported_version: Some(24),
        };
        set_init_error(payload.clone());
        let unrelated_error = recovery_commands.map(ipc_allowed);
        payload.kind = Some(DB_VERSION_TOO_NEW.into());
        payload.supported_version = Some(31);
        set_init_error(payload.clone());
        let same_version = recovery_commands.map(ipc_allowed);
        payload.supported_version = Some(24);
        set_init_error(payload);
        let recovery = recovery_commands.map(ipc_allowed);
        let manual = ipc_allowed("check_for_updates");
        let blocked = [
            "open_external",
            "set_app_config_dir_override",
            "restore_db_backup",
            "download_app_update",
            "get_providers",
            "start_proxy_server",
        ];
        let denied = blocked.map(ipc_allowed);
        *cell().write().unwrap() = previous;
        set_session(u64::from(signed_in));

        for (i, command) in recovery_commands.iter().enumerate() {
            assert!(normal[i].is_err(), "{command}");
            assert!(unrelated_error[i].is_err(), "{command}");
            assert!(same_version[i].is_err(), "{command}");
            assert!(recovery[i].is_ok(), "{command}: {:?}", recovery[i]);
        }
        assert!(manual.is_ok());
        for (command, result) in blocked.into_iter().zip(denied) {
            assert!(
                result.unwrap_err().starts_with("AUTH_REQUIRED"),
                "{command}"
            );
        }
    }
}
