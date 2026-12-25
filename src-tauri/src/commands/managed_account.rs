//! 授权中心与各平台的导入命令共用同一套账号字段映射。
use crate::proxy::providers::copilot_auth::GitHubAccount;
use crate::proxy::providers::xai_oauth_auth::XaiOAuthAccount;
use crate::services::agy_account::AgyAccount;
use crate::services::claude_account::ClaudeAccount;
use crate::services::codebuddy_account::CodebuddyAccount;
use crate::services::provider::official_account_cards::{
    AUTH_PROVIDER_AGY_OAUTH, AUTH_PROVIDER_CLAUDE_OFFICIAL, AUTH_PROVIDER_CODEBUDDY_OAUTH,
    AUTH_PROVIDER_WORKBUDDY_ACCOUNT, AUTH_PROVIDER_XAI_OAUTH,
};
use crate::services::workbuddy_account::WorkBuddyAccount;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthAccount {
    pub id: String,
    pub provider: String,
    pub login: String,
    pub avatar_url: Option<String>,
    pub authenticated_at: i64,
    pub is_default: bool,
    pub github_domain: String,
    /// Codex 专用：旧账号缺少写入原生 Codex auth.json 所需的 id_token。
    pub reauth_required: bool,
    /// xAI 专用：refresh token 已失效，账号不可再用于请求。
    pub requires_reauth: bool,
    /// WorkBuddy 专用：版型 / 套餐（明文画像的 `editionType`），没有时退回账号类型（`account.type`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_kind: Option<String>,
    /// Claude 官方专用：不在 Claude Code 默认登录里的账号，登录约什么时候过期（毫秒）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_expires_at: Option<i64>,
    /// Claude 官方专用：套餐（`pro` / `max` / `team` / `enterprise`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Claude 官方专用：凭据里的 `rateLimitTier`，区分 Max 5x / 20x
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_tier: Option<String>,
}

pub(super) fn map_account(
    provider: &str,
    account: GitHubAccount,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        reauth_required: account.reauth_required,
        requires_reauth: false,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        id: account.id,
        provider: provider.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
        github_domain: account.github_domain,
        account_kind: None,
    }
}

pub(super) fn map_xai_account(
    account: XaiOAuthAccount,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        id: account.id,
        provider: AUTH_PROVIDER_XAI_OAUTH.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
        github_domain: account.github_domain,
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        account_kind: None,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
    }
}

pub(super) fn map_agy_account(
    account: AgyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: "google.com".to_string(),
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        provider: AUTH_PROVIDER_AGY_OAUTH.to_string(),
        id: account.id,
        account_kind: None,
    }
}

/// WorkBuddy 的「默认」是对应版本桌面端现在登着的那个号；
/// 明文刷新期限已过的标成需要重新登录。`github_domain` 存放版本标识（`workbuddy` / `workbuddy-ai`）。
pub(super) fn map_workbuddy_account(
    account: WorkBuddyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    let is_default = current_account_id == Some(account.id.as_str());
    ManagedAuthAccount {
        is_default,
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.added_at,
        github_domain: account.edition.auth_domain().to_string(),
        reauth_required: false,
        requires_reauth: account.expired,
        provider: AUTH_PROVIDER_WORKBUDDY_ACCOUNT.to_string(),
        // 优先显示版型 / 套餐（editionType，如 free / pro），没有时退回账号类型（personal 等）。
        // 两者都是 WorkBuddy 明文字段，前端按已知 code 本地化、未知 code 原样显示。
        account_kind: account.plan.or(account.kind),
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        id: account.id,
    }
}

/// CodeBuddy 账号：`github_domain` 放 `auth.domain`（国内版 / 国际版），`requires_reauth` 表示
/// refresh token 已过期。
pub(super) fn map_codebuddy_account(
    account: CodebuddyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: account.domain.clone().unwrap_or_default(),
        reauth_required: false,
        requires_reauth: account.expired,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        account_kind: None,
        provider: AUTH_PROVIDER_CODEBUDDY_OAUTH.to_string(),
        id: account.id,
    }
}

/// Claude 官方账号没有「默认账号」：用哪个号由绑定它的官方卡决定。
pub(super) fn map_claude_account(account: ClaudeAccount) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: false,
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: "claude.ai".to_string(),
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        login_expires_at: account.login_expires_at,
        plan: account.plan.clone(),
        rate_limit_tier: account.rate_limit_tier.clone(),
        provider: AUTH_PROVIDER_CLAUDE_OFFICIAL.to_string(),
        account_kind: None,
        id: account.id,
    }
}

#[cfg(test)]
mod account_contract_tests {
    use super::*;
    use crate::workbuddy_config::WorkBuddyEdition;
    use serde_json::json;

    #[test]
    fn shared_account_preserves_distinct_oauth_reauth_flags() {
        let codex = map_account(
            "codex_oauth",
            GitHubAccount {
                id: "legacy".into(),
                login: "legacy".into(),
                avatar_url: None,
                authenticated_at: 1,
                github_domain: "openai.com".into(),
                reauth_required: true,
            },
            Some("legacy"),
        );
        let xai = map_xai_account(
            XaiOAuthAccount {
                id: "expired".into(),
                login: "expired".into(),
                avatar_url: None,
                authenticated_at: 2,
                github_domain: "x.ai".into(),
                requires_reauth: true,
            },
            None,
        );
        assert!(codex.is_default && codex.reauth_required && !codex.requires_reauth);
        assert!(!xai.is_default && !xai.reauth_required && xai.requires_reauth);
    }

    #[test]
    fn shared_account_claude_has_subscription_fields_and_no_default() {
        let account = map_claude_account(ClaudeAccount {
            id: "account:org".into(),
            email: None,
            org_name: Some("Example".into()),
            plan: Some("max".into()),
            rate_limit_tier: Some("max_5x".into()),
            authenticated_at: 3,
            requires_reauth: false,
            login_expires_at: Some(1234567890000),
        });
        let value = serde_json::to_value(account).unwrap();
        assert_eq!(value["is_default"], false);
        assert_eq!(value["login"], "Example");
        assert_eq!(value["login_expires_at"], 1234567890000_i64);
        assert_eq!(value["plan"], "max");
        assert_eq!(value["rate_limit_tier"], "max_5x");
        assert!(value.get("account_kind").is_none());
    }

    #[test]
    fn shared_account_import_and_auth_status_use_the_same_wire_fields() {
        let agy = AgyAccount {
            id: "account-a".into(),
            email: Some("fixture@example.test".into()),
            name: Some("Display".into()),
            authenticated_at: 21,
            requires_reauth: true,
        };
        let mapped = map_agy_account(agy, Some("account-a"));
        assert_eq!(
            serde_json::to_value(mapped).unwrap(),
            json!({
                "id": "account-a", "provider": "agy_oauth", "login": "fixture@example.test",
                "avatar_url": null, "authenticated_at": 21, "is_default": true,
                "github_domain": "google.com", "reauth_required": false, "requires_reauth": true
            })
        );
        let codebuddy = CodebuddyAccount {
            id: "42@domain".into(),
            uid: "42".into(),
            domain: Some("domain".into()),
            nickname: Some(String::new()),
            refresh_expires_at: None,
            authenticated_at: 22,
            expired: true,
        };
        let mapped = map_codebuddy_account(codebuddy, Some("42"));
        assert_eq!(
            serde_json::to_value(mapped).unwrap(),
            json!({
                "id": "42@domain", "provider": "codebuddy_oauth", "login": "42",
                "avatar_url": null, "authenticated_at": 22, "is_default": false,
                "github_domain": "domain", "reauth_required": false, "requires_reauth": true
            })
        );
    }

    #[test]
    fn shared_account_workbuddy_keeps_edition_plan_and_current_account() {
        for (edition, domain, id, plan, expected) in [
            (WorkBuddyEdition::Cn, "workbuddy", "42", None, "personal"),
            (
                WorkBuddyEdition::Global,
                "workbuddy-ai",
                "ai:42",
                Some("pro"),
                "pro",
            ),
        ] {
            let account = WorkBuddyAccount {
                id: id.into(),
                edition,
                kind: Some("personal".into()),
                nickname: None,
                plan: plan.map(str::to_owned),
                expires_at: None,
                refresh_expires_at: None,
                added_at: 23,
                captured_at: 24,
                expired: true,
            };
            let mapped = map_workbuddy_account(account, Some("42"));
            assert_eq!(
                serde_json::to_value(mapped).unwrap(),
                json!({
                    "id": id, "provider": "workbuddy_account", "login": "42",
                    "avatar_url": null, "authenticated_at": 23, "is_default": id == "42",
                    "github_domain": domain, "reauth_required": false, "requires_reauth": true,
                    "account_kind": expected
                })
            );
        }
    }
}
