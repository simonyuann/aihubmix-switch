//! 切换：把一个账号的登录移进默认槽位（[`check_out`]），或移回它自己的目录（[`restore`]）。

use crate::sync_utils::MutexExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::Value;

use super::creds::{
    account_fingerprint, changed, credential_org, has_login, merge, note_expiry, owner_of,
    read_login, strip_account_keys, write_verified,
};
use super::files::{
    backup_dir, backup_slot, read_profile, refresh_locks, storage_lock, write_profile,
};
use super::recover::{finish, recover_locked};
use super::store::{CredentialStore, Secret, Slot};
use super::{
    confirm, identity, load_state, profile_owner, update_state, Ctx, Journal, Outcome, Step,
    COMMIT_DEADLINE, SWITCH,
};
use crate::error::AppError;
use crate::services::claude_account::{create_private_dir, layout};

/// 回滚只处理调用方观察到的那次切换。启动时没有内存里的原目录，从账号表或暂存槽位找。
pub fn restore(
    ctx: &Ctx<'_>,
    expected: &Journal,
    previous_dir: Option<&Path>,
) -> Result<(), AppError> {
    let _serial = SWITCH.lock_recover();
    if load_state(ctx.data_dir)?.journal.as_ref() != Some(expected) {
        return Ok(());
    }
    let recovered;
    let journal = if expected.step == Step::Done {
        expected
    } else {
        // 写卡片失败时，登录本身可能仍在等待收尾。
        let Some(done) = recover_locked(ctx)? else {
            return Ok(());
        };
        if done.step != Step::Done {
            return Err(super::unreadable_profile());
        }
        recovered = done;
        &recovered
    };
    let owner = profile_owner(&ctx.default)?;
    if owner.is_none()
        && ctx
            .store
            .read(&ctx.default)?
            .as_ref()
            .is_some_and(has_login)
    {
        // 资料暂时缺失，但凭据还在，不能当作用户已登出。
        return Err(super::unreadable_profile());
    }
    if owner.as_deref() != Some(journal.target.as_str())
        || journal.before_owner.as_ref() == Some(&journal.target)
        || journal.rollback
        || journal.target_dir == layout::stash_dir(ctx.data_dir, &journal.target)
    {
        // 手动换号、登出、同号重新登录都不用回滚。旧日志仍靠暂存目录识别换回操作。
        confirm(ctx.data_dir, journal);
        return Ok(());
    }
    let Some(before) = journal.before_owner.as_deref() else {
        vacate_locked(ctx, &journal.target, &journal.target_dir)?;
        confirm(ctx.data_dir, journal);
        return Ok(());
    };
    let dir = if let Some(dir) = previous_dir {
        dir.to_path_buf()
    } else if let Some(dir) = ctx.accounts.dir_of(before)? {
        dir
    } else {
        super::stashed_dir(ctx.data_dir, before)?.ok_or_else(super::unreadable_profile)?
    };
    match run_locked(ctx, before, &dir, Mode::Restore(&journal.target))? {
        Outcome::AlreadyLive => confirm(ctx.data_dir, journal),
        Outcome::Switched { journal, .. } => {
            // 收尾仍要从暂存槽位读资料。在成功完成之前不能删除这一份。
            if journal.step == Step::Done && layout::is_stash_dir(ctx.data_dir, &dir) {
                if let Err(error) = super::remove_stash(ctx.store, ctx.data_dir, &dir) {
                    log::warn!("[ClaudeAccount] 换回后删除暂存的登录失败: {error}");
                }
            }
            confirm(ctx.data_dir, &journal);
        }
    }
    Ok(())
}

/// 一次切换要用到的、在刷新锁里读好的东西。
struct Plan {
    /// 默认槽位现在的凭据、资料和它是谁
    live: Option<Secret>,
    live_profile: Option<Value>,
    live_owner: Option<identity::Identity>,
    target_secret: Secret,
    target_profile: Value,
    journal: Journal,
}

/// 默认槽位里已经是 T 时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode<'a> {
    /// 切换：已经是 T 就不动（账号目录里另有一份登录也留着）
    Switch,
    /// 重新登录：只在已经是 T 时做，用账号目录里的新登录换掉默认槽位里的旧登录
    Replace,
    /// 只在默认槽位仍是刚移进去的账号时才回滚，尊重其间的手动登录和登出。
    Restore(&'a str),
}

/// 把账号 `target`（目录 `target_dir`）移进默认槽位。
pub fn check_out(ctx: &Ctx<'_>, target: &str, target_dir: &Path) -> Result<Outcome, AppError> {
    run(ctx, target, target_dir, Mode::Switch)
}

/// 账号 `target` 刚重新登录（新登录在 `target_dir`）、默认槽位里又正是它：用新登录换掉默认槽位
/// 里的旧登录（旧的可能已经过期或被吊销）。默认槽位不是它时不动。返回本次切换的日志。
pub fn replace_live(
    ctx: &Ctx<'_>,
    target: &str,
    target_dir: &Path,
) -> Result<Option<Journal>, AppError> {
    let Outcome::Switched { journal, .. } = run(ctx, target, target_dir, Mode::Replace)? else {
        return Ok(None);
    };
    Ok(Some(*journal))
}

fn run(
    ctx: &Ctx<'_>,
    target: &str,
    target_dir: &Path,
    mode: Mode<'_>,
) -> Result<Outcome, AppError> {
    let _serial = SWITCH.lock_recover();
    // 目标资料暂时缺失时恢复会延期，不能让新切换把仍要补完的日志覆盖掉。
    if recover_locked(ctx)?.is_some_and(|journal| journal.step != Step::Done) {
        return Err(super::unreadable_profile());
    }
    run_locked(ctx, target, target_dir, mode)
}

fn run_locked(
    ctx: &Ctx<'_>,
    target: &str,
    target_dir: &Path,
    mode: Mode<'_>,
) -> Result<Outcome, AppError> {
    let started = Instant::now();
    // 刷新锁：挡住 Claude Code 在我们读写之间刷新令牌（两个槽位都拿）
    let _refresh = refresh_locks(&ctx.default)?;
    let _target_refresh = refresh_locks(&Slot::Account(target_dir.to_path_buf()))?;

    let Some(plan) = plan(ctx, target, target_dir, mode)? else {
        return Ok(Outcome::AlreadyLive);
    };
    // 1. 收回默认槽位里原来的号
    let previous = park_previous(ctx, &plan)?;
    // 2. 提交点
    commit(ctx, &plan, started)?;
    // 3、4。默认槽位已经是 T，切换就算成了：这里失败（配置锁忙、钥匙串一时读不了）不报错，
    // 免得调用方以为没切、不更新卡片；日志留着，下次切换或启动时补完
    let journal = finish(ctx, &plan.journal, &plan.target_profile).unwrap_or_else(|error| {
        log::warn!("[ClaudeAccount] 登录已切换，收尾没做完，稍后补完: {error}");
        Journal {
            step: Step::Committed,
            ..plan.journal
        }
    });
    log::info!("[ClaudeAccount] 已切换 Claude Code 的登录");
    Ok(Outcome::Switched {
        previous,
        journal: Box::new(journal),
    })
}

/// 读默认槽位和 T 的登录、核对 T 的身份。不用动时（切换时默认槽位里已经是 T、重新登录时
/// 默认槽位里不是 T）为 `None`。
fn plan(
    ctx: &Ctx<'_>,
    target: &str,
    target_dir: &Path,
    mode: Mode<'_>,
) -> Result<Option<Plan>, AppError> {
    let target_slot = Slot::Account(target_dir.to_path_buf());
    let live = ctx.store.read(&ctx.default)?;
    let live_profile = read_profile(&ctx.default.try_global_config()?)?;
    let live_owner = owner_of(live.as_ref(), live_profile.as_ref())?;

    // 切换时默认槽位里已经是 T（切卡时移进去的，或用户在 Claude Code 里登的就是它）：不动。
    // 账号目录里另有一份登录也留着：同一个号的另一次登录，各自刷新、互不影响
    let owner = live_owner.as_ref().map(|owner| owner.key.as_str());
    let should_switch = match mode {
        Mode::Switch => owner != Some(target),
        Mode::Replace => owner == Some(target),
        Mode::Restore(expected) => owner == Some(expected) && expected != target,
    };
    if !should_switch {
        return Ok(None);
    }

    let target_secret = match read_login(ctx.store, &target_slot)? {
        Some(secret) => secret,
        None => {
            // 槽位里没有能用的登录：用收回时留的备份
            read_login(ctx.store, &backup_slot(target_dir))?.ok_or_else(|| {
                AppError::localized(
                    "claude.snapshot.target_signed_out",
                    "这个 Claude 账号的登录已失效或已过期，请在授权中心重新登录后再切换",
                    "This Claude account is signed out or its sign-in has expired. Sign in again in the Auth Center, then switch.",
                )
            })?
        }
    };
    let target_profile = read_profile(&target_slot.try_global_config()?)?.ok_or_else(|| {
        AppError::localized(
            "claude.snapshot.target_profile_missing",
            "读不到这个 Claude 账号的资料，请在授权中心重新登录",
            "This Claude account's profile could not be read. Sign in again in the Auth Center.",
        )
    })?;
    // 账号目录里登的必须就是 T：从卡片打开的终端里 `/login` 过别的号时，资料和凭据都是那个号的
    match owner_of(Some(&target_secret), Some(&target_profile)) {
        Ok(Some(found)) if found.key == target => {}
        _ => {
            return Err(AppError::localized(
                "claude.snapshot.target_mismatch",
                "这个账号的目录里现在登录的不是它（可能在它的终端里登录了别的账号），没有切换。请在授权中心重新登录这个账号",
                "This account's folder is now signed in to a different account (maybe someone signed in to another account in its terminal), so nothing was switched. Sign in to this account again in the Auth Center.",
            ))
        }
    }

    let journal = Journal {
        target: target.to_string(),
        target_dir: target_dir.to_path_buf(),
        target_org: credential_org(&target_secret),
        target_account: account_fingerprint(&target_secret),
        before_account: live.as_ref().map(account_fingerprint),
        before_owner: live_owner.as_ref().map(|owner| owner.key.clone()),
        rollback: matches!(mode, Mode::Restore(_)),
        step: Step::Parked,
    };
    Ok(Some(Plan {
        live,
        live_profile,
        live_owner,
        target_secret,
        target_profile,
        journal,
    }))
}

/// 把默认槽位里原来的号收回它的账号槽位；还没收录的号收进它的暂存槽位（不收录成账号）。
/// 原来就是 T（重新登录）时不收回：旧登录由新登录顶替。
fn park_previous(ctx: &Ctx<'_>, plan: &Plan) -> Result<Option<(String, PathBuf)>, AppError> {
    let (Some(live), Some(owner)) = (plan.live.as_ref(), plan.live_owner.as_ref()) else {
        return Ok(None);
    };
    if owner.key == plan.journal.target {
        return Ok(None);
    }
    let (park_dir, stashed) = match ctx.accounts.dir_of(&owner.key)? {
        Some(dir) => (dir, false),
        None => {
            // 资料（`oauthAccount`）由下面的 park 写进去，之后切回时靠它认人
            let dir = layout::stash_dir(ctx.data_dir, &owner.key);
            create_private_dir(&dir)?;
            log::info!("[ClaudeAccount] 原来的登录不是 CC Switch 的账号，暂存起来，不收录");
            (dir, true)
        }
    };
    park(
        ctx.store,
        live,
        plan.live_profile.as_ref(),
        &owner.key,
        &Slot::Account(park_dir.clone()),
    )?;
    // 暂存的号不在账号列表里，不用记过期时间
    if !stashed {
        update_state(ctx.data_dir, |state| note_expiry(state, &owner.key, live))?;
    }
    Ok(Some((owner.key.clone(), park_dir)))
}

/// 提交点：在 Claude Code 的写锁里比对后把默认槽位写成「原来的共享键 + T 的账号键」。
fn commit(ctx: &Ctx<'_>, plan: &Plan, started: Instant) -> Result<(), AppError> {
    // 上一次切换做完了、还没被确认（启动时的补救还没跑到）：这次没写进去就把它放回去
    let mut prior = None;
    update_state(ctx.data_dir, |state| {
        prior = state
            .journal
            .replace(plan.journal.clone())
            .filter(|journal| journal.step == Step::Done);
    })?;
    let cancel = |error: AppError| -> AppError {
        let _ = update_state(ctx.data_dir, |state| state.journal = prior.clone());
        error
    };
    if started.elapsed() > COMMIT_DEADLINE {
        return Err(cancel(AppError::localized(
            "claude.snapshot.too_slow",
            "等待 Claude Code 的锁或钥匙串太久，切换已取消，请再试一次",
            "Waiting for Claude Code's locks or the keychain took too long, so the switch was canceled. Try again.",
        )));
    }
    let planned = merge(plan.live.as_ref(), &plan.target_secret);
    {
        let _storage = storage_lock(&ctx.default).map_err(cancel)?;
        let now = ctx.store.read(&ctx.default).map_err(cancel)?;
        if now.as_ref().map(Secret::fingerprint) != plan.live.as_ref().map(Secret::fingerprint) {
            // 读完之后 Claude Code 改过（登录、MCP 授权等）：什么都不写，下次再来
            return Err(cancel(changed()));
        }
        // 写失败（含结果不明）时日志留着，下次按默认槽位的实际内容判断
        write_verified(ctx.store, &ctx.default, &planned, || {
            AppError::localized(
                "claude.snapshot.verify_failed",
                "写入 Claude Code 的登录后读回不一致，请重试",
                "The Claude Code sign-in read back differently after writing. Try again.",
            )
        })?;
    }
    update_state(ctx.data_dir, |state| {
        if let Some(journal) = state.journal.as_mut() {
            journal.step = Step::Committed;
        }
    })?;
    Ok(())
}

/// 把 `target` 从默认槽位移回它自己的槽位，默认槽位回到没有登录：切换前默认槽位本来就是
/// 空的、后面写卡片失败时用。默认槽位里已经不是 `target`（用户期间登了别的号）就不动。
fn vacate_locked(ctx: &Ctx<'_>, target: &str, target_dir: &Path) -> Result<(), AppError> {
    let default = &ctx.default;
    // 目标槽位的锁由 park 拿（锁不可重入，这里先拿会自己等自己）
    let _refresh = refresh_locks(default)?;
    let Some(live) = ctx.store.read(default)?.filter(has_login) else {
        return Ok(());
    };
    let profile_path = default.try_global_config()?;
    let live_profile = read_profile(&profile_path)?;
    if owner_of(Some(&live), live_profile.as_ref())?.is_none_or(|owner| owner.key != target) {
        return Ok(());
    }
    park(
        ctx.store,
        &live,
        live_profile.as_ref(),
        target,
        &Slot::Account(target_dir.to_path_buf()),
    )?;
    {
        let _storage = storage_lock(default)?;
        let now = ctx.store.read(default)?;
        if now.as_ref().map(Secret::fingerprint) != Some(live.fingerprint()) {
            return Err(changed());
        }
        strip_account_keys(ctx.store, default, &live)?;
    }
    write_profile(&profile_path, None)?;
    update_state(ctx.data_dir, |state| note_expiry(state, target, &live))?;
    log::info!("[ClaudeAccount] 已把登录移回账号目录，默认登录恢复为空");
    Ok(())
}

/// 把默认槽位里 O 的账号键写回 O 的账号槽位（覆盖：默认槽位里的那份是 O 最新在用的）。
/// `live_profile` 是默认槽位的 `.claude.json`、`owner` 是核实过的 O：账号目录里的资料已经
/// 不是 O 的（从它的终端里 `/login` 过别的号）时一起换回来，否则切回 O 时对不上身份。
fn park(
    store: &dyn CredentialStore,
    live: &Secret,
    live_profile: Option<&Value>,
    owner: &str,
    slot: &Slot,
) -> Result<(), AppError> {
    let _refresh = refresh_locks(slot)?;
    let path = slot.try_global_config()?;
    let dir_owner = read_profile(&path)?.and_then(|doc| identity::identity_from_profile(&doc));
    if dir_owner.map(|found| found.key).as_deref() != Some(owner) {
        if let Some(account) = live_profile.and_then(|doc| doc.get("oauthAccount")) {
            write_profile(&path, Some(account))?;
        }
    }
    let _storage = storage_lock(slot)?;
    let existing = store.read(slot)?;
    if let (Some(existing), Slot::Account(dir)) = (existing.as_ref(), slot) {
        if has_login(existing) && account_fingerprint(existing) != account_fingerprint(live) {
            keep_backup(store, dir, existing)?;
        }
    }
    write_verified(store, slot, &merge(existing.as_ref(), live), || {
        AppError::localized(
            "claude.snapshot.park_failed",
            "保存原来的 Claude 登录失败，没有切换",
            "Saving the previous Claude sign-in failed, so nothing was switched.",
        )
    })
}

/// 收回时账号槽位里原有的另一份登录：账号键挪到备份槽位（覆盖上一份备份）。写不进去就不切换。
fn keep_backup(store: &dyn CredentialStore, dir: &Path, existing: &Secret) -> Result<(), AppError> {
    let backup_dir: PathBuf = backup_dir(dir);
    std::fs::create_dir_all(&backup_dir).map_err(|source| AppError::io(&backup_dir, source))?;
    write_verified(
        store,
        &Slot::Account(backup_dir),
        &merge(None, existing),
        || {
            AppError::localized(
                "claude.snapshot.backup_failed",
                "备份账号原有的 Claude 登录失败，没有切换",
                "Backing up the account's existing Claude sign-in failed, so nothing was switched.",
            )
        },
    )?;
    log::warn!("[ClaudeAccount] 账号槽位里原有另一份登录，已留作备份");
    Ok(())
}
