//! Request log filters and count reuse on the shared SQLite connection.

use crate::database::{lock_conn, Database, RecoverPoisoned};
use crate::error::AppError;
use rusqlite::{params, Connection};
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 请求日志过滤器
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFilters {
    pub app_type: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<u16>,
    pub start_date: Option<i64>,
    pub end_date: Option<i64>,
}

/// 请求日志总数缓存：每次刷新都 `COUNT(*)` 一遍明细，大范围下最耗时。
/// 筛选条件、起点没变，且连接上没有任何写入（`total_changes` 没变，增删改都算）
/// 时复用上次的总数；结束时间往后推时（「当天」这类活动窗口每次刷新都会变），
/// 再确认新增的时间段里没有行。另设 [`LOG_COUNT_CACHE_TTL`] 兜底。
#[derive(Default)]
pub(in crate::database) struct LogCountCache {
    generation: AtomicU64,
    entry: Mutex<Option<LogCount>>,
}

impl LogCountCache {
    /// Restores and transaction rollbacks need not advance total_changes().
    /// A SQLite callback must never wait on a lock held by the query.
    pub(in crate::database) fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

struct LogCount {
    filters: LogFilters,
    generation: u64,
    changes: u64,
    computed_at: Instant,
    total: u32,
}

impl RecoverPoisoned for Option<LogCount> {
    /// 只是加速用的缓存，清空后下次查询重新统计。
    fn recover_poisoned(&mut self) -> Result<(), AppError> {
        *self = None;
        Ok(())
    }
}

const LOG_COUNT_CACHE_TTL: Duration = Duration::from_secs(60);

/// 这条连接打开以来增删改过的总行数（SQLite 内置函数），任何写入都会让它变。
fn connection_total_changes(conn: &Connection) -> Result<u64, AppError> {
    Ok(conn.query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))? as u64)
}

impl LogCount {
    fn reusable_total(
        &self,
        conn: &Connection,
        filters: &LogFilters,
        generation: u64,
    ) -> Result<Option<u32>, AppError> {
        let previous = &self.filters;
        if self.generation != generation
            || previous.app_type != filters.app_type
            || previous.provider_name != filters.provider_name
            || previous.model != filters.model
            || previous.status_code != filters.status_code
            || previous.start_date != filters.start_date
            || self.changes != connection_total_changes(conn)?
            || self.computed_at.elapsed() > LOG_COUNT_CACHE_TTL
        {
            return Ok(None);
        }
        match (previous.end_date, filters.end_date) {
            (cached, current) if cached == current => Ok(Some(self.total)),
            (Some(cached), Some(current)) if current > cached => {
                let has_new_rows: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
                      WHERE created_at > ?1 AND created_at <= ?2)",
                    params![cached, current],
                    |row| row.get(0),
                )?;
                Ok((!has_new_rows).then_some(self.total))
            }
            _ => Ok(None),
        }
    }
}

impl Database {
    /// The page and its count share one connection guard, FROM clause and bindings.
    pub(crate) fn count_request_logs(
        &self,
        conn: &Connection,
        filters: &LogFilters,
        from_sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<u32, AppError> {
        let cache = &self.read_cache.log_count;
        let mut entry = lock_conn!(cache.entry);
        let generation = cache.generation.load(Ordering::Acquire);
        if let Some(previous) = entry.as_ref() {
            if let Some(total) = previous.reusable_total(conn, filters, generation)? {
                return Ok(total);
            }
        }
        let total = conn.query_row(&format!("SELECT COUNT(*) {from_sql}"), params, |row| {
            row.get::<_, i64>(0).map(|v| v as u32)
        })?;
        *entry = Some(LogCount {
            filters: filters.clone(),
            generation,
            changes: connection_total_changes(conn)?,
            computed_at: Instant::now(),
            total,
        });
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_end_reuses_the_count_until_global_invalidation() -> Result<(), AppError> {
        let db = Database::memory()?;
        let mut filters = LogFilters {
            end_date: Some(100),
            ..Default::default()
        };
        let cached_end = || -> Result<_, AppError> {
            let entry = lock_conn!(db.read_cache.log_count.entry);
            Ok(entry.as_ref().unwrap().filters.end_date)
        };
        db.get_request_logs(&filters, 0, 1)?;
        filters.end_date = Some(101);
        db.get_request_logs(&filters, 0, 1)?;
        assert_eq!(cached_end()?, Some(100));
        db.read_cache.invalidate_all();
        db.get_request_logs(&filters, 0, 1)?;
        assert_eq!(cached_end()?, Some(101));
        Ok(())
    }

    #[test]
    fn rollback_discards_the_count_seen_inside_the_transaction() -> Result<(), AppError> {
        let db = Database::memory()?;
        let filters = LogFilters::default();
        lock_conn!(db.conn).execute_batch(
            "BEGIN;
             INSERT INTO proxy_request_logs
                (request_id, provider_id, app_type, model, latency_ms, status_code, created_at)
             VALUES ('pending', 'p', 'codex', 'test', 0, 200, 100);",
        )?;
        assert_eq!(db.get_request_logs(&filters, 0, 1)?.total, 1);
        lock_conn!(db.conn).execute_batch("ROLLBACK")?;
        let page = db.clone().get_request_logs(&filters, 0, 1)?;
        assert!(page.data.is_empty());
        assert_eq!(page.total, 0);
        Ok(())
    }
}
