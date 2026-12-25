//! 「我的图标」：用户上传过的自定义图标库
//!
//! 存在 settings 表 `custom_icons` 键下，是一个 JSON 数组，随云同步。图标库只是挑选用的
//! 素材：供应商选中某个图标时，`providers.icon` 存的是图片本身（data URI），不是这里的 id，
//! 所以删掉或改名图标库里的条目，不影响已经在用它的供应商。

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::universal_providers::UNIVERSAL_PROVIDERS_KEY;
use crate::database::{lock_conn, to_json_string, Database};
use crate::error::AppError;
use crate::provider::icon::{is_valid_custom_icon, is_valid_provider_icon};

/// 图标库的 settings 键，读写和导入清理共用。
const CUSTOM_ICONS_KEY: &str = "custom_icons";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomIconEntry {
    pub id: String,
    pub name: String,
    /// `data:image/png;base64,…`，和 `providers.icon` 里的自定义图标同一种格式
    pub data: String,
    #[serde(default)]
    pub created_at: i64,
    /// 较新版本写进来的字段，读进来再原样写回去
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Database {
    /// 读出图标库，按数组顺序（新上传的在前）。
    ///
    /// 解析不了的条目跳过，不让一条坏数据挡住整个图标库；数组本身解析不了时当作空库。
    pub fn get_custom_icons(&self) -> Result<Vec<CustomIconEntry>, AppError> {
        let Some(raw) = self.get_setting(CUSTOM_ICONS_KEY)? else {
            return Ok(Vec::new());
        };
        let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) else {
            log::warn!("图标库数据无法解析，按空库处理");
            return Ok(Vec::new());
        };
        Ok(values
            .into_iter()
            .filter_map(|value| serde_json::from_value(value).ok())
            .collect())
    }

    pub fn save_custom_icons(&self, icons: &[CustomIconEntry]) -> Result<(), AppError> {
        let json = to_json_string(&icons)?;
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            [CUSTOM_ICONS_KEY, &json],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}

/// SQL 导入、云同步在替换主库前调用：把暂存库里不合格的自定义图标清空（退回首字母），
/// 其余数据原样保留，不让一个坏图标挡住整份备份。返回清掉的个数。
///
/// 图标存在三处：`providers.icon` 列、settings 表 `universal_providers` 键下的 JSON
/// （统一供应商，同步到应用时会原样复制给子供应商），以及 `custom_icons` 键下的图标库
/// （选中后原样写进供应商）。三处都要清。
pub(in crate::database) fn strip_invalid_custom_icons(
    conn: &Connection,
) -> Result<usize, AppError> {
    let rows: Vec<(String, String, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, app_type, icon FROM providers WHERE icon LIKE 'data:%'")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        rows
    };
    let mut stripped = 0;
    for (id, app_type, icon) in rows {
        if is_valid_custom_icon(&icon) {
            continue;
        }
        conn.execute(
            "UPDATE providers SET icon = NULL, icon_color = NULL WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )?;
        stripped += 1;
    }

    stripped += strip_invalid_universal_icons(conn)?;
    stripped += strip_invalid_library_icons(conn)?;

    if stripped > 0 {
        log::warn!("导入的数据里有 {stripped} 个无效的自定义图标，已清空");
    }
    Ok(stripped)
}

fn staged_setting(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
}

/// 按 JSON 原样改写，不经过 `UniversalProvider` 结构体：较新版本写进来的未知字段要保留。
/// JSON 解析不了就不动，交给读取它的地方报错。
fn strip_invalid_universal_icons(conn: &Connection) -> Result<usize, AppError> {
    let Some(raw) = staged_setting(conn, UNIVERSAL_PROVIDERS_KEY)? else {
        return Ok(0);
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(0);
    };
    let Some(providers) = value.as_object_mut() else {
        return Ok(0);
    };
    let mut stripped = 0;
    for provider in providers.values_mut() {
        let Some(provider) = provider.as_object_mut() else {
            continue;
        };
        let icon = provider.get("icon").and_then(|icon| icon.as_str());
        if !is_valid_provider_icon(icon) {
            provider.remove("icon");
            provider.remove("iconColor");
            stripped += 1;
        }
    }
    if stripped > 0 {
        conn.execute(
            "UPDATE settings SET value = ?1 WHERE key = ?2",
            params![value.to_string(), UNIVERSAL_PROVIDERS_KEY],
        )?;
    }
    Ok(stripped)
}

/// 图标库里 `data` 不是合格自定义图标的条目整条删掉。和统一供应商一样按 JSON 改写，
/// 保留其余条目的未知字段；数组解析不了就不动（读取时按空库处理）。
fn strip_invalid_library_icons(conn: &Connection) -> Result<usize, AppError> {
    let Some(raw) = staged_setting(conn, CUSTOM_ICONS_KEY)? else {
        return Ok(0);
    };
    let Ok(mut entries) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) else {
        return Ok(0);
    };
    let before = entries.len();
    entries.retain(|entry| {
        entry
            .get("data")
            .and_then(|data| data.as_str())
            .is_some_and(is_valid_custom_icon)
    });
    let stripped = before - entries.len();
    if stripped > 0 {
        conn.execute(
            "UPDATE settings SET value = ?1 WHERE key = ?2",
            params![
                serde_json::Value::Array(entries).to_string(),
                CUSTOM_ICONS_KEY
            ],
        )?;
    }
    Ok(stripped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::icon::test_support::{data_uri, encode_png};
    use crate::provider::icon::{CUSTOM_ICON_PREFIX, MAX_CUSTOM_ICON_LENGTH};

    fn staging_connection() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE providers (id TEXT, app_type TEXT, icon TEXT, icon_color TEXT);
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn strips_only_invalid_icons_from_imported_rows() {
        let conn = staging_connection();
        let good = data_uri(&encode_png(96, 96));
        let too_long = format!("{CUSTOM_ICON_PREFIX}{}", "A".repeat(MAX_CUSTOM_ICON_LENGTH));
        for (id, icon) in [
            ("good", good.as_str()),
            ("long", too_long.as_str()),
            ("builtin", "claude"),
        ] {
            conn.execute(
                "INSERT INTO providers VALUES (?1, 'claude', ?2, '#fff')",
                params![id, icon],
            )
            .unwrap();
        }

        assert_eq!(strip_invalid_custom_icons(&conn).unwrap(), 1);

        let icon_of = |id: &str| -> Option<String> {
            conn.query_row(
                "SELECT icon FROM providers WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(icon_of("good"), Some(good.clone()));
        assert_eq!(icon_of("long"), None);
        assert_eq!(icon_of("builtin"), Some("claude".to_string()));
    }

    #[test]
    fn strips_invalid_icons_from_universal_providers_and_keeps_other_fields() {
        let conn = staging_connection();
        let good = data_uri(&encode_png(96, 96));
        let header_only = data_uri(&encode_png(96, 96)[..33]);
        let universal = serde_json::json!({
            "u1": { "id": "u1", "name": "Bad", "icon": header_only, "iconColor": "#fff", "futureField": 1 },
            "u2": { "id": "u2", "name": "Good", "icon": good },
            "u3": { "id": "u3", "name": "Builtin", "icon": "claude" },
        });
        conn.execute(
            "INSERT INTO settings VALUES ('universal_providers', ?1)",
            params![universal.to_string()],
        )
        .unwrap();

        assert_eq!(strip_invalid_custom_icons(&conn).unwrap(), 1);

        let raw: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'universal_providers'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let after: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(after["u1"].get("icon").is_none());
        assert!(after["u1"].get("iconColor").is_none());
        assert_eq!(after["u1"]["futureField"], 1);
        assert_eq!(after["u2"]["icon"], good);
        assert_eq!(after["u3"]["icon"], "claude");
    }

    #[test]
    fn strips_invalid_entries_from_icon_library_and_keeps_others() {
        let conn = staging_connection();
        let good = data_uri(&encode_png(96, 96));
        let header_only = data_uri(&encode_png(96, 96)[..33]);
        let library = serde_json::json!([
            { "id": "a", "name": "Good", "data": good, "futureField": 1 },
            { "id": "b", "name": "Bad", "data": header_only },
            { "id": "c", "name": "Builtin", "data": "claude" },
            { "id": "d", "name": "No data" },
        ]);
        conn.execute(
            "INSERT INTO settings VALUES ('custom_icons', ?1)",
            params![library.to_string()],
        )
        .unwrap();

        assert_eq!(strip_invalid_custom_icons(&conn).unwrap(), 3);

        let raw: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'custom_icons'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            value,
            serde_json::json!([{ "id": "a", "name": "Good", "data": good, "futureField": 1 }])
        );
    }

    #[test]
    fn leaves_unreadable_library_and_non_object_providers_untouched() {
        let conn = staging_connection();
        for (key, raw) in [
            ("custom_icons", " [broken"),
            ("universal_providers", r#" [ { "icon": "data:bad" } ] "#),
        ] {
            conn.execute("INSERT INTO settings VALUES (?1, ?2)", [key, raw])
                .unwrap();
            assert_eq!(strip_invalid_custom_icons(&conn).unwrap(), 0);
            let value: String = conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(value, raw);
        }
    }
}
