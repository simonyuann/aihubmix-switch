//! Request log projection, provider joins, filters and count reuse.

use super::tokens::fresh_input_sql;
use crate::database::{lock_conn, Database, RecoverPoisoned};
use crate::error::AppError;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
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

/// 请求日志详情
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLogDetail {
    pub request_id: String,
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    pub app_type: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_model: Option<String>,
    pub cost_multiplier: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    /// Internal storage semantics; omitted from the UI/API payload.
    #[serde(skip)]
    pub input_token_semantics: i64,
    pub fresh_input_tokens: u32,
    pub input_cost_usd: String,
    pub output_cost_usd: String,
    pub cache_read_cost_usd: String,
    pub cache_creation_cost_usd: String,
    pub total_cost_usd: String,
    pub is_streaming: bool,
    pub latency_ms: u64,
    pub first_token_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub status_code: u16,
    pub error_message: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_source: Option<String>,
    /// 写入时实际用于计价的模型名。None = v11 前的历史行，"" = 未计价的错误行。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing_model: Option<String>,
}

// Page, detail and cost backfill all decode the same 27 columns. Backfill
// supplies NULL for the provider name and avoids the join altogether.
fn request_log_columns(provider_name: &str) -> String {
    let fresh_input = fresh_input_sql("l");
    format!(
        "l.request_id, l.provider_id, {provider_name} AS provider_name, l.app_type, l.model,
         l.request_model, l.cost_multiplier,
         l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_creation_tokens,
         l.input_cost_usd, l.output_cost_usd, l.cache_read_cost_usd, l.cache_creation_cost_usd, l.total_cost_usd,
         l.is_streaming, l.latency_ms, l.first_token_ms, l.duration_ms,
         l.status_code, l.error_message, l.created_at, l.data_source, l.pricing_model,
         l.input_token_semantics, {fresh_input} AS fresh_input_tokens"
    )
}

/// Read the columns emitted by [`request_log_columns`] in order.
pub(crate) fn row_to_request_log_detail(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<RequestLogDetail> {
    Ok(RequestLogDetail {
        request_id: row.get(0)?,
        provider_id: row.get(1)?,
        provider_name: row.get(2)?,
        app_type: row.get(3)?,
        model: row.get(4)?,
        request_model: row.get(5)?,
        cost_multiplier: row
            .get::<_, Option<String>>(6)?
            .unwrap_or_else(|| "1".to_string()),
        input_tokens: row.get::<_, i64>(7)? as u32,
        output_tokens: row.get::<_, i64>(8)? as u32,
        cache_read_tokens: row.get::<_, i64>(9)? as u32,
        cache_creation_tokens: row.get::<_, i64>(10)? as u32,
        input_cost_usd: row.get(11)?,
        output_cost_usd: row.get(12)?,
        cache_read_cost_usd: row.get(13)?,
        cache_creation_cost_usd: row.get(14)?,
        total_cost_usd: row.get(15)?,
        is_streaming: row.get::<_, i64>(16)? != 0,
        latency_ms: row.get::<_, i64>(17)? as u64,
        first_token_ms: row.get::<_, Option<i64>>(18)?.map(|v| v as u64),
        duration_ms: row.get::<_, Option<i64>>(19)?.map(|v| v as u64),
        status_code: row.get::<_, i64>(20)? as u16,
        error_message: row.get(21)?,
        created_at: row.get(22)?,
        data_source: row.get(23)?,
        pricing_model: row.get(24)?,
        input_token_semantics: row.get::<_, i64>(25)?,
        fresh_input_tokens: row.get::<_, i64>(26)? as u32,
    })
}

/// Session provider IDs resolve without a matching row in the providers table.
pub(crate) fn provider_name_coalesce(log_alias: &str, provider_alias: &str) -> String {
    format!(
        "COALESCE({provider_alias}.name, CASE {log_alias}.provider_id \
         WHEN '_session' THEN 'Claude (Session)' \
         WHEN '_codex_session' THEN 'Codex (Session)' \
         WHEN '_gemini_session' THEN 'Gemini (Session)' \
         WHEN '_opencode_session' THEN 'OpenCode (Session)' \
         WHEN '_grok_session' THEN 'Grok Build (Session)' \
         WHEN '_agy_session' THEN 'Antigravity (Session)' \
         WHEN '_kimi_session' THEN 'Kimi Code (Session)' \
         WHEN '_copilot_session' THEN 'Copilot CLI (Session)' \
         WHEN '_workbuddy_session' THEN 'WorkBuddy (Session)' \
         WHEN '_codebuddy_session' THEN 'CodeBuddy (Session)' \
         WHEN '_dsh_session' THEN 'DeepSeek Harness (Session)' \
         WHEN '_dsh_account_session' THEN 'DeepSeek Harness (OAuth)' \
         WHEN '_qoder_session' THEN 'Qoder CLI (Session)' \
         WHEN '_qoder_cn_session' THEN 'Qoder CLI CN (Session)' \
         WHEN '_mcode_session' THEN 'MiniMax Code (Session)' \
         WHEN '_pi_session' THEN 'Pi (Session)' \
         WHEN '_zcode_session' THEN 'ZCode (Session)' \
         WHEN '_omp_session' THEN 'Oh My Pi (Session)' \
         ELSE {log_alias}.provider_id END)"
    )
}

/// SQL 片段：把日志/汇总行 LEFT JOIN 到 providers 表以取得供应商名称。
/// `proxy_request_logs` 与 `usage_daily_rollups` 的 (provider_id, app_type)
/// 形状相同，两者皆可作为 `log_alias`。providers 主键即 (id, app_type)，
/// 连接至多 1:1，不会放大行数。
pub(crate) fn providers_join(log_alias: &str, provider_alias: &str) -> String {
    format!(
        "LEFT JOIN providers {provider_alias} \
         ON {log_alias}.provider_id = {provider_alias}.id \
         AND {log_alias}.app_type = {provider_alias}.app_type"
    )
}

/// Only SQL generated by the usage filters belongs here. The caller binds values.
pub(crate) struct RequestLogQuery {
    from_sql: String,
}

impl RequestLogQuery {
    pub(crate) fn new(where_clause: &str) -> Self {
        let join = providers_join("l", "p");
        Self {
            from_sql: format!("FROM proxy_request_logs l {join} {where_clause}"),
        }
    }

    pub(crate) fn select_sql(&self) -> String {
        let columns = request_log_columns(&provider_name_coalesce("l", "p"));
        format!("SELECT {columns} {}", self.from_sql)
    }
}

pub(crate) fn unpriced_request_logs(conn: &Connection) -> Result<Vec<RequestLogDetail>, AppError> {
    let columns = request_log_columns("NULL");
    let sql = format!(
        "SELECT {columns} FROM proxy_request_logs l
         WHERE CAST(l.total_cost_usd AS REAL) <= 0
           AND (l.input_tokens > 0 OR l.output_tokens > 0
                OR l.cache_read_tokens > 0 OR l.cache_creation_tokens > 0)"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], row_to_request_log_detail)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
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
        query: &RequestLogQuery,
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
        let total = conn.query_row(
            &format!("SELECT COUNT(*) {}", query.from_sql),
            params,
            |row| row.get::<_, i64>(0).map(|v| v as u32),
        )?;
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
    use crate::database::usage::tokens::INPUT_TOKEN_SEMANTICS_TOTAL;

    #[test]
    fn page_detail_and_backfill_read_the_same_stored_columns() -> Result<(), AppError> {
        let db = Database::memory()?;
        let mut stored = {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics, cost_multiplier, latency_ms, first_token_ms,
                    duration_ms, status_code, created_at, data_source
                 ) VALUES ('a', '_codex_session', 'codex', 'upstream', 'requested', 'billed',
                    50, 7, 11, 3, ?1, '0', 101, 13, 97, 200, 1234, 'codex_session')",
                [INPUT_TOKEN_SEMANTICS_TOTAL],
            )?;
            unpriced_request_logs(&conn)?.pop().expect("backfill row")
        };
        assert!(stored.provider_name.is_none());
        assert_eq!(stored.input_token_semantics, INPUT_TOKEN_SEMANTICS_TOTAL);
        assert_eq!(stored.fresh_input_tokens, 36);
        assert_eq!(stored.model, "upstream");
        assert_eq!(stored.request_model.as_deref(), Some("requested"));
        assert_eq!(stored.pricing_model.as_deref(), Some("billed"));
        assert_eq!(stored.first_token_ms, Some(13));
        assert_eq!(stored.duration_ms, Some(97));

        stored.provider_name = Some("Codex (Session)".into());
        let expected = serde_json::to_value(stored).unwrap();
        assert!(expected.get("inputTokenSemantics").is_none());
        assert_eq!(expected["freshInputTokens"], 36);
        let page = db.get_request_logs(&LogFilters::default(), 0, 1)?;
        let detail = db.get_request_detail("a")?.expect("detail row");
        assert_eq!(serde_json::to_value(&page.data[0]).unwrap(), expected);
        assert_eq!(serde_json::to_value(detail).unwrap(), expected);
        Ok(())
    }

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
