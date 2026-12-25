//! Codex usage reset for schema migration and manual session rebuilds.

use crate::codex_rollout_file::is_rollout_filename_with_uuid;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::Connection;
use std::path::Path;

fn is_codex_cursor_path(file_path: &str, codex_dir: &Path) -> bool {
    let path = Path::new(file_path);
    let file_name = file_path.rsplit(['/', '\\']).next().unwrap_or_default();
    if !is_rollout_filename_with_uuid(file_name) {
        return false;
    }

    if path.starts_with(codex_dir.join("sessions"))
        || path.starts_with(codex_dir.join("archived_sessions"))
    {
        return true;
    }

    // 兼容用户改过 CODEX_HOME 后遗留、且源文件已不存在的 cursor。只接受
    // 明确目录段 + Codex rollout UUID 文件名，避免宽 codex_dir 误删其他 importer。
    file_path
        .replace('\\', "/")
        .split('/')
        .any(|segment| matches!(segment, "sessions" | "archived_sessions"))
}

fn sqlite_table_exists(conn: &Connection, table: &str) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("查询表 {table} 失败: {error}")))
}

fn sqlite_column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        rusqlite::params![table, column],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("查询列 {table}.{column} 失败: {error}")))
}

impl Database {
    /// The caller owns the transaction. Older schemas may lack individual tables or columns.
    pub(in crate::database) fn reset_codex_usage_on_conn(
        conn: &Connection,
        codex_dir: &Path,
    ) -> Result<(), AppError> {
        if sqlite_table_exists(conn, "proxy_request_logs")?
            && sqlite_column_exists(conn, "proxy_request_logs", "data_source")?
        {
            conn.execute(
                "DELETE FROM proxy_request_logs WHERE data_source = 'codex_session'",
                [],
            )
            .map_err(|error| AppError::Database(format!("清理 Codex 会话明细失败: {error}")))?;
        }
        if sqlite_table_exists(conn, "usage_daily_rollups")?
            && sqlite_column_exists(conn, "usage_daily_rollups", "provider_id")?
        {
            conn.execute(
                "DELETE FROM usage_daily_rollups WHERE provider_id = '_codex_session'",
                [],
            )
            .map_err(|error| AppError::Database(format!("清理 Codex 用量汇总失败: {error}")))?;
        }
        if sqlite_table_exists(conn, "session_log_sync")?
            && sqlite_column_exists(conn, "session_log_sync", "file_path")?
        {
            let paths = {
                let mut statement = conn
                    .prepare("SELECT file_path FROM session_log_sync")
                    .map_err(|error| {
                        AppError::Database(format!("读取会话同步 cursor 失败: {error}"))
                    })?;
                let paths = statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(|error| {
                        AppError::Database(format!("查询会话同步 cursor 失败: {error}"))
                    })?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| {
                        AppError::Database(format!("解析会话同步 cursor 失败: {error}"))
                    })?;
                paths
            };
            for file_path in paths
                .into_iter()
                .filter(|path| is_codex_cursor_path(path, codex_dir))
            {
                conn.execute(
                    "DELETE FROM session_log_sync WHERE file_path = ?1",
                    [file_path],
                )
                .map_err(|error| {
                    AppError::Database(format!("清理 Codex 同步 cursor 失败: {error}"))
                })?;
            }
        }
        Ok(())
    }

    /// A manual rebuild owns a separate savepoint and releases the connection before replay.
    pub(crate) fn reset_codex_usage_rows(&self, codex_dir: &Path) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("SAVEPOINT reset_codex_usage", [])
            .map_err(|error| AppError::Database(format!("开启 Codex 重建事务失败: {error}")))?;
        match Self::reset_codex_usage_on_conn(&conn, codex_dir) {
            Ok(()) => {
                conn.execute("RELEASE reset_codex_usage", [])
                    .map_err(|error| {
                        AppError::Database(format!("提交 Codex 重建事务失败: {error}"))
                    })?;
                Ok(())
            }
            Err(error) => {
                conn.execute("ROLLBACK TO reset_codex_usage", []).ok();
                conn.execute("RELEASE reset_codex_usage", []).ok();
                Err(error)
            }
        }
    }
}
