//! MCP 服务器数据访问对象
//!
//! 提供 MCP 服务器的 CRUD 操作。

use super::{Rows, UnreadableEntry};
use crate::app_config::{AppType, McpApps, McpServer};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use indexmap::IndexMap;
use rusqlite::{params, CachedStatement, Connection, OptionalExtension, Row, Statement};
use std::sync::{Mutex, MutexGuard};

// Native files are shared across database handles. Serialize the entire MCP
// read, write and projection cycle with replacement of the live database.
static MCP_MUTATION: Mutex<()> = Mutex::new(());

const MCP_SERVER_COLUMNS: &str = "id, name, server_config, description, homepage, docs, tags,
    enabled_claude, enabled_codex, enabled_gemini, enabled_grokbuild, enabled_opencode,
    enabled_hermes, enabled_mcode, enabled_pi, enabled_agy, enabled_kimi, enabled_omp,
    enabled_dsh, enabled_copilot, enabled_workbuddy, enabled_codebuddy, enabled_zcode, enabled_qoder";
const MCP_SERVER_VALUES: &str = "(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
    ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)";

fn mcp_server_by_id(conn: &Connection) -> rusqlite::Result<CachedStatement<'_>> {
    conn.prepare_cached(&format!(
        "SELECT {MCP_SERVER_COLUMNS} FROM mcp_servers WHERE id = ?1"
    ))
}

fn row_to_mcp_server(row: &Row<'_>) -> rusqlite::Result<(String, McpServer)> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let description: Option<String> = row.get(3)?;
    let homepage: Option<String> = row.get(4)?;
    let docs: Option<String> = row.get(5)?;
    let enabled_claude: bool = row.get(7)?;
    let enabled_codex: bool = row.get(8)?;
    let enabled_gemini: bool = row.get(9)?;
    let enabled_grokbuild: bool = row.get(10)?;
    let enabled_opencode: bool = row.get(11)?;
    let enabled_hermes: bool = row.get(12)?;

    let entry = format!("MCP 服务器 {id}");
    let server = super::json_column(row, 2, &entry)?;
    let tags = super::json_column(row, 6, &entry)?;

    Ok((
        id.clone(),
        McpServer {
            id,
            name,
            server,
            apps: McpApps {
                claude: enabled_claude,
                codex: enabled_codex,
                gemini: enabled_gemini,
                grokbuild: enabled_grokbuild,
                opencode: enabled_opencode,
                hermes: enabled_hermes,
                mcode: row.get(13)?,
                pi: row.get(14)?,
                agy: row.get(15)?,
                kimi: row.get(16)?,
                omp: row.get(17)?,
                dsh: row.get(18)?,
                copilot: row.get(19)?,
                workbuddy: row.get(20)?,
                codebuddy: row.get(21)?,
                zcode: row.get(22)?,
                qoder: row.get(23)?,
            },
            description,
            homepage,
            docs,
            tags,
        },
    ))
}

/// 应用对应的 `enabled_*` 列；Claude Desktop、OpenClaw 在库里没有 MCP 标志。
fn mcp_flag_column(app: &AppType) -> Option<&'static str> {
    match app {
        AppType::Claude => Some("enabled_claude"),
        AppType::Codex => Some("enabled_codex"),
        AppType::Gemini => Some("enabled_gemini"),
        AppType::GrokBuild => Some("enabled_grokbuild"),
        AppType::OpenCode => Some("enabled_opencode"),
        AppType::Hermes => Some("enabled_hermes"),
        AppType::Mcode => Some("enabled_mcode"),
        AppType::Kimi => Some("enabled_kimi"),
        AppType::Dsh => Some("enabled_dsh"),
        AppType::Copilot => Some("enabled_copilot"),
        AppType::WorkBuddy => Some("enabled_workbuddy"),
        AppType::Pi => Some("enabled_pi"),
        AppType::Omp => Some("enabled_omp"),
        AppType::Agy => Some("enabled_agy"),
        AppType::Codebuddy => Some("enabled_codebuddy"),
        AppType::ZCode => Some("enabled_zcode"),
        AppType::Qoder => Some("enabled_qoder"),
        AppType::ClaudeDesktop | AppType::OpenClaw => None,
    }
}

fn mcp_flag_update(app: &AppType) -> Option<String> {
    let column = mcp_flag_column(app)?;
    Some(format!(
        "UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2"
    ))
}

/// Only database operations belong in this scope. Native files are read before the transaction.
pub(crate) struct McpImport<'a> {
    app: &'a AppType,
    conn: &'a Connection,
    lookup: CachedStatement<'a>,
    update: CachedStatement<'a>,
    insert: CachedStatement<'a>,
    inserted: usize,
}

impl McpImport<'_> {
    fn read(&mut self, id: &str) -> Result<Option<Result<McpServer, UnreadableEntry>>, AppError> {
        Ok(self
            .lookup
            .query_row([id], |row| super::read_row(row, row_to_mcp_server))
            .optional()?
            .map(|entry| entry.map(|(_, server)| server)))
    }

    pub(crate) fn unreadable(&mut self, id: &str) -> Result<bool, AppError> {
        Ok(matches!(self.read(id)?, Some(Err(_))))
    }

    /// Check aliases against the pre-import state without sorting or retaining
    /// every configuration. Decode full rows so unreadable entries stay isolated.
    pub(crate) fn readable_enabled_ids(&self) -> Result<Vec<String>, AppError> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT {MCP_SERVER_COLUMNS} FROM mcp_servers"))?;
        let mut ids = Vec::new();
        for row in stmt.query_map([], |row| super::read_row(row, row_to_mcp_server))? {
            if let Ok((id, server)) = row? {
                if server.apps.is_enabled_for(self.app) {
                    ids.push(id);
                }
            }
        }
        Ok(ids)
    }

    /// An unreadable ID never reaches the insert or update branch. For existing
    /// rows the caller can decline the merge or change just the source flag.
    pub(crate) fn merge(
        &mut self,
        server: &McpServer,
        on_match: impl FnOnce(&McpServer) -> Option<bool>,
    ) -> Result<Option<UnreadableEntry>, AppError> {
        match self.read(&server.id)? {
            Some(Err(entry)) => return Ok(Some(entry)),
            Some(Ok(stored)) => {
                if let Some(enabled) = on_match(&stored) {
                    if stored.apps.is_enabled_for(self.app) != enabled {
                        self.update.execute(params![enabled, server.id])?;
                    }
                }
            }
            None => self.inserted += Database::insert_mcp_server(&mut self.insert, server)?,
        }
        Ok(None)
    }
}

impl Database {
    /// Acquire after the optional app switch or backup file lock, before native
    /// writers and the live connection. Never reenter from a DAO callback or
    /// keep the guard across an await or post-replacement projection.
    pub(crate) fn lock_mcp_mutation() -> MutexGuard<'static, ()> {
        crate::sync_utils::lock_file_operation(&MCP_MUTATION)
    }

    #[cfg(test)]
    pub(crate) fn mcp_mutation_locked() -> bool {
        matches!(
            MCP_MUTATION.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        )
    }

    /// 获取所有 MCP 服务器。一行读不出来就整体报错（见 [`super::Rows::into_strict`]）；
    /// 只展示、不写的地方用 [`Self::get_mcp_server_rows`]。
    pub fn get_all_mcp_servers(&self) -> Result<IndexMap<String, McpServer>, AppError> {
        self.get_mcp_server_rows()?.into_strict()
    }

    /// 能读的 MCP 服务器照常返回，读不出来的单独列出。
    pub fn get_mcp_server_rows(&self) -> Result<Rows<McpServer>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {MCP_SERVER_COLUMNS} FROM mcp_servers ORDER BY name ASC, id ASC"
            ))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let server_iter = stmt
            .query_map([], |row| super::read_row(row, row_to_mcp_server))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut rows = Rows {
            readable: IndexMap::new(),
            unreadable: Vec::new(),
        };
        for server_res in server_iter {
            match server_res.map_err(|e| AppError::Database(e.to_string()))? {
                Ok((id, server)) => {
                    rows.readable.insert(id, server);
                }
                Err(entry) => rows.unreadable.push(entry),
            }
        }
        Ok(rows)
    }

    /// 这一行在库里、但存的 JSON 读不出来。
    pub fn get_unreadable_mcp_server(&self, id: &str) -> Result<Option<UnreadableEntry>, AppError> {
        let conn = lock_conn!(self.conn);
        let result = mcp_server_by_id(&conn)?
            .query_row([id], |row| super::read_row(row, row_to_mcp_server))
            .optional()?;
        Ok(result.and_then(Result::err))
    }

    /// 给某个应用开着的 MCP 服务器 id。只读布尔列、不解码 JSON，所以存坏的行也能判断归属。
    pub fn mcp_server_ids_enabled_for(&self, app: &AppType) -> Result<Vec<String>, AppError> {
        let Some(column) = mcp_flag_column(app) else {
            return Ok(Vec::new());
        };
        let conn = lock_conn!(self.conn);
        // `column` comes exclusively from the fixed allow-list in `mcp_flag_column`.
        let mut stmt = conn
            .prepare(&format!("SELECT id FROM mcp_servers WHERE {column} <> 0"))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let ids = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| AppError::Database(e.to_string()))?
            .collect::<Result<_, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(ids)
    }

    /// Atomically update one application's flag and return the authoritative row.
    ///
    /// The update and read share the same connection lock, so concurrent toggles
    /// for different applications cannot overwrite one another through a stale
    /// whole-row snapshot. A row that can't be read back rolls the flag change back.
    pub fn update_mcp_server_app_enabled(
        &self,
        id: &str,
        app: &AppType,
        enabled: bool,
    ) -> Result<Option<McpServer>, AppError> {
        let mut conn = lock_conn!(self.conn);
        let conn = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        if let Some(sql) = mcp_flag_update(app) {
            let affected = conn
                .execute(&sql, params![enabled, id])
                .map_err(|e| AppError::Database(e.to_string()))?;
            if affected == 0 {
                return Ok(None);
            }
        }

        let server = mcp_server_by_id(&conn)?
            .query_row([id], |row| row_to_mcp_server(row).map(|(_, server)| server))
            .optional()?;
        conn.commit()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(server)
    }

    /// 同一应用的导入共用一个事务。只统计实际插入的行。
    pub(crate) fn import_mcp_servers(
        &self,
        app: &AppType,
        apply: impl FnOnce(&mut McpImport<'_>) -> Result<(), AppError>,
    ) -> Result<usize, AppError> {
        let Some(update_sql) = mcp_flag_update(app) else {
            return Ok(0);
        };
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let inserted = {
            let mut batch = McpImport {
                app,
                conn: &tx,
                lookup: mcp_server_by_id(&tx)?,
                update: tx.prepare_cached(&update_sql)?,
                insert: tx.prepare_cached(&format!(
                    "INSERT INTO mcp_servers ({MCP_SERVER_COLUMNS}) VALUES {MCP_SERVER_VALUES}"
                ))?,
                inserted: 0,
            };
            apply(&mut batch)?;
            batch.inserted
        };
        tx.commit()?;
        Ok(inserted)
    }

    /// 保存 MCP 服务器
    pub fn save_mcp_server(&self, server: &McpServer) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let mut insert = conn.prepare_cached(&format!(
            "INSERT OR REPLACE INTO mcp_servers ({MCP_SERVER_COLUMNS}) VALUES {MCP_SERVER_VALUES}"
        ))?;
        Self::insert_mcp_server(&mut insert, server).map(|_| ())
    }

    fn insert_mcp_server(stmt: &mut Statement<'_>, server: &McpServer) -> Result<usize, AppError> {
        stmt.execute(params![
            server.id,
            server.name,
            serde_json::to_string(&server.server).map_err(|e| AppError::Database(format!(
                "Failed to serialize server config: {e}"
            )))?,
            server.description,
            server.homepage,
            server.docs,
            serde_json::to_string(&server.tags)
                .map_err(|e| AppError::Database(format!("Failed to serialize tags: {e}")))?,
            server.apps.claude,
            server.apps.codex,
            server.apps.gemini,
            server.apps.grokbuild,
            server.apps.opencode,
            server.apps.hermes,
            server.apps.mcode,
            server.apps.pi,
            server.apps.agy,
            server.apps.kimi,
            server.apps.omp,
            server.apps.dsh,
            server.apps.copilot,
            server.apps.workbuddy,
            server.apps.codebuddy,
            server.apps.zcode,
            server.apps.qoder,
        ])
        .map_err(AppError::from)
    }

    /// 删除 MCP 服务器
    pub fn delete_mcp_server(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn test_server() -> McpServer {
        McpServer {
            id: "shared-server".to_string(),
            name: "Shared Server".to_string(),
            server: json!({ "command": "echo", "args": ["hello"] }),
            apps: McpApps {
                gemini: true,
                ..McpApps::default()
            },
            description: Some("description".to_string()),
            homepage: Some("https://example.com".to_string()),
            docs: None,
            tags: vec!["shared".to_string()],
        }
    }

    #[test]
    fn import_changes_only_the_source_flag_and_skips_unreadable_rows() {
        let db = Database::memory().unwrap();
        let mut existing = test_server();
        existing.docs = Some("local docs".into());
        existing.apps.qoder = true;
        db.save_mcp_server(&existing).unwrap();
        let mut source = test_server();
        source.apps = McpApps::only(&AppType::Claude);
        source.name = "native".into();
        source.server = json!({"command": "other"});
        source.tags.clear();
        source.description = None;
        source.homepage = None;
        let mut bad_config = source.clone();
        bad_config.id = "bad-config".into();
        let mut bad_tags = source.clone();
        bad_tags.id = "bad-tags".into();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE mcp_servers SET tags = '[ \"shared\" ]';
                 INSERT INTO mcp_servers (id, name, server_config, tags) VALUES
                 ('bad-config', 'bad', '{', '[]'), ('bad-tags', 'bad', '{}', '{}');",
            )
            .unwrap();

        let count = db
            .import_mcp_servers(&AppType::Claude, |batch| {
                for server in [&bad_config, &source, &bad_tags] {
                    let skipped = batch.merge(server, |_| Some(true))?;
                    assert_eq!(skipped.is_some(), server.id != source.id);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(count, 0);
        let rows = db.get_mcp_server_rows().unwrap();
        assert_eq!(rows.unreadable.len(), 2);
        existing.apps.claude = true;
        assert_eq!(
            serde_json::to_value(&rows.readable[&existing.id]).unwrap(),
            serde_json::to_value(&existing).unwrap()
        );
        assert_eq!(
            db.mcp_server_ids_enabled_for(&AppType::Claude).unwrap(),
            [existing.id]
        );
        let tags: String = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT tags FROM mcp_servers WHERE enabled_claude",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tags, r#"[ "shared" ]"#);
    }

    #[test]
    fn import_rolls_back_inserts_and_flag_updates_on_database_failure() {
        let db = Database::memory().unwrap();
        let mut existing = test_server();
        db.save_mcp_server(&existing).unwrap();
        existing.apps.claude = true;
        let mut fresh = existing.clone();
        fresh.id = "fresh".into();
        let mut failing = existing.clone();
        failing.id = "failing".into();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER reject_import BEFORE INSERT ON mcp_servers
                 WHEN NEW.id = 'failing' BEGIN SELECT RAISE(ABORT, 'rejected'); END;",
            )
            .unwrap();

        let error = db
            .import_mcp_servers(&AppType::Claude, |batch| {
                for server in [&existing, &fresh, &failing] {
                    assert!(batch.merge(server, |_| Some(true))?.is_none());
                }
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("rejected"));
        let rows = db.get_all_mcp_servers().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[&existing.id].apps.claude);
    }

    #[test]
    fn concurrent_imports_count_one_insert_and_keep_both_app_flags() {
        let db = Database::memory().unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let handles = [AppType::Claude, AppType::Codex].map(|app| {
            let db = db.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                let mut source = test_server();
                source.apps = McpApps::only(&app);
                barrier.wait();
                db.import_mcp_servers(&app, |batch| {
                    assert!(batch.merge(&source, |_| Some(true))?.is_none());
                    Ok(())
                })
                .unwrap()
            })
        });
        let counts = handles.map(|handle| handle.join().unwrap());
        assert_eq!(counts.iter().sum::<usize>(), 1);
        let rows = db.get_all_mcp_servers().unwrap();
        assert_eq!(rows.len(), 1);
        let apps = &rows["shared-server"].apps;
        assert!(apps.claude && apps.codex);
        assert!(!apps.gemini);
    }

    #[test]
    fn app_flag_updates_preserve_other_flags_and_return_authoritative_row() {
        let db = Database::memory().expect("create memory db");
        db.save_mcp_server(&test_server()).expect("seed server");

        let after_claude = db
            .update_mcp_server_app_enabled("shared-server", &AppType::Claude, true)
            .expect("enable Claude")
            .expect("server exists");
        assert!(after_claude.apps.claude);
        assert!(after_claude.apps.gemini);

        let after_codex = db
            .update_mcp_server_app_enabled("shared-server", &AppType::Codex, true)
            .expect("enable Codex")
            .expect("server exists");
        assert!(after_codex.apps.claude);
        assert!(after_codex.apps.codex);
        assert!(after_codex.apps.gemini);
        assert_eq!(after_codex.description.as_deref(), Some("description"));
        assert_eq!(after_codex.tags, vec!["shared"]);

        let stored = db
            .get_all_mcp_servers()
            .expect("read servers")
            .shift_remove("shared-server")
            .expect("stored server");
        assert_eq!(stored.apps, after_codex.apps);
    }

    #[test]
    fn concurrent_app_flag_updates_do_not_lose_each_other() {
        let db = Arc::new(Database::memory().expect("create memory db"));
        db.save_mcp_server(&test_server()).expect("seed server");
        let barrier = Arc::new(Barrier::new(3));

        let handles = [AppType::Claude, AppType::Codex].map(|app| {
            let db = Arc::clone(&db);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                db.update_mcp_server_app_enabled("shared-server", &app, true)
                    .expect("update app flag")
                    .expect("server exists");
            })
        });

        barrier.wait();
        for handle in handles {
            handle.join().expect("join app toggle");
        }

        let stored = db
            .get_all_mcp_servers()
            .expect("read servers")
            .shift_remove("shared-server")
            .expect("stored server");
        assert!(stored.apps.claude);
        assert!(stored.apps.codex);
        assert!(stored.apps.gemini);
    }

    #[test]
    fn app_flag_update_does_not_insert_a_missing_server() {
        let db = Database::memory().expect("create memory db");

        let updated = db
            .update_mcp_server_app_enabled("missing", &AppType::Claude, true)
            .expect("update missing server");

        assert!(updated.is_none());
        assert!(db.get_all_mcp_servers().expect("read servers").is_empty());
    }

    #[test]
    fn unsupported_mcp_apps_keep_the_existing_noop_semantics() {
        let db = Database::memory().expect("create memory db");
        let original = test_server();
        db.save_mcp_server(&original).expect("seed server");

        for app in [AppType::ClaudeDesktop, AppType::OpenClaw] {
            let returned = db
                .update_mcp_server_app_enabled("shared-server", &app, true)
                .expect("toggle unsupported app")
                .expect("server exists");
            assert_eq!(returned.apps, original.apps);
        }
    }

    #[test]
    fn pi_mcp_flag_round_trips_through_the_database() {
        let db = Database::memory().expect("create memory db");
        db.save_mcp_server(&test_server()).expect("seed server");
        let returned = db
            .update_mcp_server_app_enabled("shared-server", &AppType::Pi, true)
            .expect("toggle pi")
            .expect("server exists");
        assert!(returned.apps.pi);
        assert!(db.get_all_mcp_servers().unwrap()["shared-server"].apps.pi);
    }

    #[test]
    fn unreadable_stored_server_config_is_reported_and_left_untouched() {
        let db = Database::memory().unwrap();
        db.save_mcp_server(&test_server()).unwrap();
        let read_raw = |db: &Database| -> (String, String) {
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT server_config, tags FROM mcp_servers WHERE id = 'shared-server'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        };
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE mcp_servers SET server_config = '{\"command\":' WHERE id = 'shared-server'",
                [],
            )
            .unwrap();
        let stored = read_raw(&db);

        let error = db.get_all_mcp_servers().unwrap_err().to_string();
        assert!(
            error.contains("shared-server") && error.contains("server_config"),
            "{error}"
        );
        assert_eq!(read_raw(&db), stored);
    }
}
