//! 本机状态文件（`<数据目录>/claude-account-snapshot.json`，不同步）和切换日志。

use crate::sync_utils::MutexExt;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::AppError;

const STATE_FILENAME: &str = "claude-account-snapshot.json";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    /// 最近一次切换的日志：没做完、或做完了还没确认卡片写成
    #[serde(
        default,
        deserialize_with = "journal_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub journal: Option<Journal>,
    /// 不在默认槽位的账号（账号 key）登录什么时候过期（毫秒）：收回、登录时从凭据里记下来，
    /// 只用来提示，不是令牌。账号在自己的目录里被 Claude Code 刷新过时会偏早
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub login_expiry: BTreeMap<String, i64>,
}

// 只接受对象或旧文件中的 null。直接交给 Journal 检查字段，避免先转 Value 时丢掉重复键。
fn journal_object<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Journal>, D::Error> {
    struct JournalObject;

    impl<'de> Visitor<'de> for JournalObject {
        type Value = Option<Journal>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a journal object or null")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            Journal::deserialize(MapAccessDeserializer::new(map)).map(Some)
        }
    }

    deserializer.deserialize_any(JournalObject)
}

/// 一次切换的日志，只有指纹和账号 key，没有令牌。按 [`Step`] 推进，确认后删除。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Journal {
    pub target: String,
    pub target_dir: PathBuf,
    /// T 凭据里的 `organizationUuid`：提交之后被 Claude Code 刷新过（指纹变了），还靠它认出
    /// 默认槽位里仍是 T
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_org: Option<String>,
    /// T 的账号键的指纹：默认槽位里的账号键变成它，就说明提交点写进去了
    pub target_account: String,
    /// 写之前默认槽位里账号键的指纹（没有登录时为 `None`）
    pub before_account: Option<String>,
    /// 写之前默认槽位里的是哪个账号（没有登录时为 `None`）。恢复时用它区分「T 被 Claude Code
    /// 刷新过」和「用户之后登了同组织的别的号」；卡片没写成时靠它换回
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_owner: Option<String>,
    /// 已经决定换回原登录。原卡可能没绑定账号，不能再按指针反向切换。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rollback: bool,
    pub step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// 已收回 O，准备写默认槽位（提交点之前）
    Parked,
    /// 默认槽位已写成 T，还要改 `.claude.json`、清空 T 的槽位
    Committed,
    /// 登录这边做完了，等调用方写完卡片指针和 settings.json 后确认。启动时还在这一步，
    /// 说明崩在中间：按卡片指针决定留着还是换回
    Done,
}

pub(super) fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STATE_FILENAME)
}

fn unreadable_state() -> AppError {
    // 解析错误可能包含账号、路径或文件里的原文，不能传给日志和界面。
    AppError::localized(
        "claude.snapshot.unreadable",
        "无法读取 Claude 登录切换记录，已保留原文件。请检查文件权限或从备份恢复后重试",
        "The Claude sign-in switch record could not be read. The file was left intact. Check permissions or restore a backup and retry.",
    )
}

/// 只有文件确实不存在时才能从空状态开始。未知字段也不能在读改写时被静默丢弃。
pub fn load_state(data_dir: &Path) -> Result<State, AppError> {
    let path = state_path(data_dir);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(State::default()),
        Ok(meta) if meta.is_file() || (meta.is_symlink() && path.is_file()) => {}
        _ => return Err(unreadable_state()),
    }
    let bytes = std::fs::read(path).map_err(|_| unreadable_state())?;
    // Serde 也能按字段顺序把数组解成结构体，包括把 [] 解成默认状态。
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(unreadable_state());
    }
    let state: State = serde_json::from_slice(&bytes).map_err(|_| unreadable_state())?;
    if state.journal.as_ref().is_some_and(|journal| {
        journal.target.trim().is_empty()
            || journal.target_dir.as_os_str().is_empty()
            || journal.target_account.trim().is_empty()
    }) {
        return Err(unreadable_state());
    }
    Ok(state)
}

pub(super) fn save_state(data_dir: &Path, state: &State) -> Result<(), AppError> {
    let bytes =
        serde_json::to_vec_pretty(state).map_err(|source| AppError::JsonSerialize { source })?;
    crate::config::atomic_write(&state_path(data_dir), &bytes)
}

/// 状态文件的读改写互斥：切换、恢复和登录完成各改各的字段，不能拿旧的整份覆盖对方。
static STATE: Mutex<()> = Mutex::new(());

/// 在锁里重读状态、改、落盘，返回改后的状态。
pub fn update_state(data_dir: &Path, f: impl FnOnce(&mut State)) -> Result<State, AppError> {
    let _guard = STATE.lock_recover();
    let mut state = load_state(data_dir)?;
    f(&mut state);
    save_state(data_dir, &state)?;
    Ok(state)
}

/// 调用方写完卡片（或已决定回滚方向）后调用：删掉做完的切换日志。没做完的留着给恢复。
pub fn confirm(data_dir: &Path, expected: &Journal) {
    if expected.step != Step::Done {
        return;
    }
    let guard = STATE.lock_recover();
    let result = load_state(data_dir).and_then(|mut state| {
        // 读指针和发布卡片时不持有状态锁，回来只能确认自己看到的那一笔。
        if state.journal.as_ref() == Some(expected) {
            state.journal = None;
            save_state(data_dir, &state)?;
        }
        Ok(())
    });
    drop(guard);
    if let Err(error) = result {
        log::warn!("[ClaudeAccount] 清除切换日志失败: {error}");
    }
}
