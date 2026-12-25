//! 恢复：补完崩溃时没做完的切换。

use super::creds::{account_fingerprint, credential_org, has_login, strip_account_keys};
use super::files::{backup_slot, read_profile, refresh_locks, storage_lock, write_profile};
use super::store::Slot;
use super::{identity, load_state, profile_owner, update_state, Ctx, Journal, Step, SWITCH};
use crate::error::AppError;
use crate::sync_utils::MutexExt;
use serde_json::Value;

/// 补完上一次没做完的切换（启动时、每次切换前）。补完的切换停在 [`Step::Done`]，等调用方确认。
pub fn recover(ctx: &Ctx<'_>) -> Result<Option<Journal>, AppError> {
    let _serial = SWITCH.lock_recover();
    recover_locked(ctx)
}

pub(super) fn recover_locked(ctx: &Ctx<'_>) -> Result<Option<Journal>, AppError> {
    let Some(journal) = load_state(ctx.data_dir)?.journal else {
        return Ok(None);
    };
    if journal.step == Step::Done {
        return Ok(Some(journal));
    }
    let _refresh = refresh_locks(&ctx.default)?;
    let now = ctx.store.read(&ctx.default)?;
    let now_account = now.as_ref().map(account_fingerprint);
    // 默认槽位里还是 T：要么就是写进去的那份，要么已提交、之后被 Claude Code 刷新过。刷新
    // 只换令牌：组织不变，`.claude.json` 的资料也还是 T 的（已换过）或切换前那个号的（还没
    // 换）。用户之后在 Claude Code 里登了别的号——哪怕同一个 Team 组织——资料就是那个号的，
    // 什么都不动。
    let exact = now_account.as_deref() == Some(journal.target_account.as_str());
    let refreshed = !exact
        && journal.step == Step::Committed
        && journal.target_org.is_some()
        && now.as_ref().is_some_and(has_login)
        && now.as_ref().and_then(credential_org) == journal.target_org
        && {
            let owner = profile_owner(&ctx.default)?;
            if owner.is_none() && journal.before_owner.is_some() {
                return Ok(Some(journal));
            }
            // 同组织时，切换前那份凭据原样回来了就不能推断为目标账号刷新。
            // 资料暂不可读时仍按上面的规则保留日志。
            now_account != journal.before_account
                && (owner.as_deref() == Some(journal.target.as_str())
                    || owner == journal.before_owner)
        };
    if exact || refreshed {
        // T 之后在授权中心重新登录过：旧目录已删，资料在它现在的目录里
        let find = |dir: std::path::PathBuf| -> Result<_, AppError> {
            let slot = Slot::Account(dir.clone());
            let profile = read_profile(&slot.try_global_config()?)?;
            Ok(profile
                .filter(|doc| {
                    identity::identity_from_profile(doc)
                        .is_some_and(|owner| owner.key == journal.target)
                })
                .map(|profile| (dir, profile)))
        };
        let mut found = find(journal.target_dir.clone())?;
        if found.is_none() {
            if let Some(dir) = ctx.accounts.dir_of(&journal.target)? {
                found = find(dir)?;
            }
        }
        let Some((target_dir, profile)) = found else {
            // 读不到 T 的资料就不收尾：换不了资料，也不清 T 的登录，日志留着
            log::warn!("[ClaudeAccount] 上次切换没做完，读不到目标账号的资料，暂不补完");
            return Ok(Some(journal));
        };
        log::info!("[ClaudeAccount] 补完上次没做完的切换");
        let journal = Journal {
            target_dir,
            ..journal
        };
        return finish(ctx, &journal, &profile).map(Some);
    }
    if now_account != journal.before_account {
        // 既不是写之前的、也不是 T：Claude Code 在这之后登录过。账号槽位都还在，不补。
        log::warn!("[ClaudeAccount] 上次切换没做完，默认登录之后又变了，按现状处理");
    }
    // 提交点没写进去：收回那一步写进 O 账号槽位的是 O 当时的登录，和默认槽位里的是同一份，
    // 下次切走时会再覆盖一次，不影响使用。
    update_state(ctx.data_dir, |state| state.journal = None)?;
    Ok(None)
}

/// 提交点之后的步骤（切换和恢复共用，可重复执行）：换资料，把 T 的账号键从它自己的槽位里
/// 去掉（只在那份还是被移走的同一份时；MCP 授权等其余凭据留在原处）。`target_profile` 是 T
/// 账号目录里的 `.claude.json`。
pub(super) fn finish(
    ctx: &Ctx<'_>,
    journal: &Journal,
    target_profile: &Value,
) -> Result<Journal, AppError> {
    let mut profile = target_profile
        .get("oauthAccount")
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(account) = profile.as_object_mut() {
        // 记成刚拉过：资料超过 24 小时，还没换过来的旧会话会用它内存里的旧令牌重拉、把旧号的
        // 资料写回来
        account.insert(
            "profileFetchedAt".to_string(),
            Value::from(chrono::Utc::now().timestamp_millis()),
        );
    }
    if !profile.is_object() {
        return Err(super::unreadable_profile());
    }
    write_profile(&ctx.default.try_global_config()?, Some(&profile))?;
    // 用的是备份时，备份里那份现在就在默认槽位
    let backup = backup_slot(&journal.target_dir);
    if let Some(secret) = ctx.store.read(&backup)? {
        if account_fingerprint(&secret) == journal.target_account {
            ctx.store.delete(&backup)?;
        }
    }
    let target_slot = Slot::Account(journal.target_dir.clone());
    {
        let _storage = storage_lock(&target_slot)?;
        if let Some(secret) = ctx.store.read(&target_slot)? {
            if account_fingerprint(&secret) == journal.target_account {
                strip_account_keys(ctx.store, &target_slot, &secret)?;
            }
        }
    }
    let done = Journal {
        step: Step::Done,
        ..journal.clone()
    };
    update_state(ctx.data_dir, |state| {
        // 在默认槽位里由 Claude Code 自己续期
        state.login_expiry.remove(&journal.target);
        state.journal = Some(done.clone());
    })?;
    Ok(done)
}
