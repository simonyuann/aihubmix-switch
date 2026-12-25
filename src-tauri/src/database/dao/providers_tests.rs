use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn provider(id: &str) -> Provider {
    Provider::with_id(id.into(), id.into(), json!({"env": {"key": "test"}}), None)
}

#[test]
fn unbind_codex_accounts_keeps_official_and_legacy_managed_cards() {
    let db = Database::memory().unwrap();
    let app = AppType::Codex;
    for (id, category, config) in [
        (
            "marked",
            Some("official"),
            json!({"auth": {}, "baseUrl": "https://example.invalid"}),
        ),
        ("legacy", None, json!({"auth": {}, "config": null})),
        (
            "custom",
            None,
            json!({"auth": {"keep": false}, "config": "model_provider = 'OpenAI'"}),
        ),
        (
            "invalid",
            None,
            json!({"auth": {"keep": false}, "config": []}),
        ),
    ] {
        let mut row = provider(id);
        row.category = category.map(str::to_owned);
        row.settings_config = config;
        row.meta = Some(
            serde_json::from_value(json!({
                "authBinding": {
                    "source": "managed_account",
                    "authProvider": "codex_oauth",
                    "accountId": "account"
                }
            }))
            .unwrap(),
        );
        db.save_provider(&app, &row).unwrap();
    }
    let ids = ["account".to_owned()];
    assert_eq!(
        db.unbind_codex_managed_accounts(&ids).unwrap(),
        ["custom", "invalid"]
    );
    let rows = db.get_all_providers(&app).unwrap();
    for id in ["marked", "legacy"] {
        let meta = rows[id].meta.as_ref().unwrap();
        assert_eq!(
            meta.managed_account_id_for("codex_oauth").as_deref(),
            Some("account")
        );
    }
    for id in ["custom", "invalid"] {
        assert!(rows[id]
            .meta
            .as_ref()
            .is_none_or(|meta| meta.auth_binding.is_none()));
        assert_eq!(rows[id].settings_config["auth"], json!({}));
    }
    assert!(db.unbind_codex_managed_accounts(&ids).unwrap().is_empty());
}

#[test]
fn provider_list_batches_endpoints_without_crossing_apps_or_changing_order() {
    let db = Database::memory().unwrap();
    let mut first = provider("z");
    first.sort_index = Some(0);
    let mut second = provider("a");
    second.sort_index = Some(1);
    db.save_provider(&AppType::Claude, &second).unwrap();
    db.save_provider(&AppType::Claude, &first).unwrap();
    db.save_provider(&AppType::Codex, &first).unwrap();
    {
        let conn = db.conn.lock().unwrap();
        // Old metadata is not authoritative, even for a provider with no endpoints.
        conn.execute(
            "UPDATE providers SET meta = ?1 WHERE app_type = 'claude' AND id = 'a'",
            [json!({"custom_endpoints": {"stale": {"url": "stale", "addedAt": 1}}}).to_string()],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO provider_endpoints (provider_id, app_type, url, added_at) VALUES
             ('z', 'claude', 'https://shared', 20),
             ('z', 'claude', 'https://shared', 10),
             ('z', 'claude', 'https://null', NULL),
             ('z', 'codex', 'https://other-app', 30);",
        )
        .unwrap();
    }
    let providers = db.get_all_providers(&AppType::Claude).unwrap();
    assert_eq!(
        providers.keys().map(String::as_str).collect::<Vec<_>>(),
        ["z", "a"]
    );
    let endpoints = &providers["z"].meta.as_ref().unwrap().custom_endpoints;
    assert_eq!(endpoints.len(), 2);
    assert_eq!(endpoints["https://shared"].added_at, 20);
    assert_eq!(endpoints["https://shared"].url, "https://shared");
    assert_eq!(endpoints["https://null"].added_at, 0);
    assert_eq!(endpoints["https://shared"].last_used, None);
    assert!(providers["a"]
        .meta
        .as_ref()
        .unwrap()
        .custom_endpoints
        .is_empty());
    assert!(db.get_all_providers(&AppType::Gemini).unwrap().is_empty());
    assert_eq!(
        db.get_all_providers(&AppType::Codex).unwrap()["z"]
            .meta
            .as_ref()
            .unwrap()
            .custom_endpoints
            .len(),
        1
    );
}

#[test]
fn provider_loading_skips_endpoints_for_empty_or_unreadable_queues_and_batches_once() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

    let db = Database::memory().unwrap();
    let app = AppType::Claude;
    for id in ["outside", "broken", "good"] {
        db.save_provider(&app, &provider(id)).unwrap();
    }
    let selects = Arc::new(AtomicUsize::new(0));
    {
        let conn = db.conn.lock().unwrap();
        conn.execute_batch(
            "UPDATE providers SET meta = '{' WHERE id = 'broken';
             INSERT INTO provider_endpoints (provider_id, app_type, url, added_at) VALUES
             ('good', 'claude', 'shared', 20),
             ('good', 'claude', 'shared', 10),
             ('broken', 'claude', X'FF', 30),
             ('broken', 'claude', 'ignored', 'invalid-time'),
             ('outside', 'claude', 'outside', 40);",
        )
        .unwrap();
        // The authorizer sees statement preparation, so disable reuse on this test connection.
        conn.set_prepared_statement_cache_capacity(0);
        let count = selects.clone();
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(ctx.action, AuthAction::Select) {
                count.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }));
    }

    assert!(db.get_failover_providers(&app).unwrap().is_empty());
    assert_eq!(selects.swap(0, Ordering::Relaxed), 1);
    db.add_to_failover_queue(&app, "broken").unwrap();
    assert!(db.get_failover_providers(&app).unwrap().is_empty());
    assert_eq!(selects.swap(0, Ordering::Relaxed), 1);

    db.add_to_failover_queue(&app, "good").unwrap();
    let queue = db.get_failover_providers(&app).unwrap();
    assert_eq!(selects.swap(0, Ordering::Relaxed), 2);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].id, "good");
    let endpoints = &queue[0].meta.as_ref().unwrap().custom_endpoints;
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints["shared"].added_at, 20);

    let rows = db.get_provider_rows(&app).unwrap();
    assert_eq!(selects.load(Ordering::Relaxed), 2);
    assert_eq!(rows.readable.len(), 2);
    assert!(rows.readable.contains_key("outside"));
    assert_eq!(rows.unreadable.len(), 1);
    assert_eq!(rows.unreadable[0].id, "broken");
    let error = rows.into_strict().unwrap_err().to_string();
    assert!(
        error.contains("broken") && error.contains("meta"),
        "{error}"
    );
    let (_, route) = db.get_failover_route(&app, None, None).unwrap();
    assert_eq!(route.len(), 1);
    assert_eq!(route[0].id, "good");
}

#[test]
fn failover_route_does_not_decode_malformed_endpoints_outside_the_queue() {
    let db = Database::memory().unwrap();
    let app = AppType::Claude;
    db.save_provider(&app, &provider("outside")).unwrap();
    db.save_provider(&app, &provider("good")).unwrap();
    db.add_to_failover_queue(&app, "good").unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO provider_endpoints (provider_id, app_type, url, added_at)
             VALUES ('outside', 'claude', 'invalid-time', 'broken')",
            [],
        )
        .unwrap();

    let (_, queue) = db.get_failover_route(&app, None, None).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].id, "good");
    assert!(db.get_provider_rows(&app).is_err());
}

#[test]
fn unchanged_provider_save_does_not_emit_a_database_change() {
    let db = Database::memory().unwrap();
    let mut provider = provider("same");
    db.save_provider(&AppType::Claude, &provider).unwrap();
    db.add_custom_endpoint(&AppType::Claude, "same", "https://endpoint")
        .unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE providers SET is_current = 1, in_failover_queue = 1",
            [],
        )
        .unwrap();
    }
    let updates = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&updates);
    let cache = db.read_cache.clone();
    db.conn.lock().unwrap().update_hook(Some(
        move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            // Installing the counter replaces the production update hook.
            cache.invalidate_table(table);
            if action == rusqlite::hooks::Action::SQLITE_UPDATE && table == "providers" {
                count.fetch_add(1, Ordering::Relaxed);
            }
        },
    ));

    for _ in 0..5 {
        db.save_provider(&AppType::Claude, &provider).unwrap();
    }
    assert_eq!(updates.load(Ordering::Relaxed), 0);

    // NULL <-> value transitions and normal edits must still be persisted.
    provider.notes = Some("updated".into());
    db.save_provider(&AppType::Claude, &provider).unwrap();
    assert_eq!(
        db.get_provider_by_id("same", &AppType::Claude)
            .unwrap()
            .unwrap()
            .notes,
        provider.notes
    );
    provider.notes = None;
    provider.name = "renamed".into();
    provider.settings_config = json!({"env": {"key": "changed"}});
    db.save_provider(&AppType::Claude, &provider).unwrap();
    db.save_provider(&AppType::Claude, &provider).unwrap();
    assert_eq!(updates.load(Ordering::Relaxed), 2);
    let loaded = db
        .get_all_providers(&AppType::Claude)
        .unwrap()
        .swap_remove("same")
        .unwrap();
    assert_eq!(loaded.name, "renamed");
    assert_eq!(loaded.notes, None);
    assert_eq!(loaded.settings_config, provider.settings_config);
    assert!(loaded.in_failover_queue);
    assert_eq!(loaded.meta.unwrap().custom_endpoints.len(), 1);
    // Check the stored flag without consulting the device-local current pointer.
    let is_current: bool = db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT is_current FROM providers WHERE id = 'same' AND app_type = 'claude'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(is_current);
}

#[test]
fn unchanged_metadata_maps_do_not_emit_database_changes_after_reload() {
    let db = Database::memory().unwrap();
    let mut provider = provider("metadata");
    provider.meta = Some(
        serde_json::from_value(json!({
            "localProxyRequestOverrides": {
                "headers": {"X-First": "one", "X-Second": "two", "X-Third": "three"},
                "body": {"reasoning": {"effort": "high"}}
            }
        }))
        .unwrap(),
    );
    db.save_provider(&AppType::Claude, &provider).unwrap();
    {
        let conn = db.conn.lock().unwrap();
        let stored: String = conn
            .query_row(
                "SELECT meta FROM providers WHERE id = 'metadata'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let mut reordered: serde_json::Value = serde_json::from_str(&stored).unwrap();
        let headers = reordered["localProxyRequestOverrides"]["headers"]
            .as_object_mut()
            .unwrap();
        let reversed = headers
            .iter()
            .rev()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        *headers = reversed;
        let reordered = reordered.to_string();
        assert_ne!(stored, reordered);
        // HashMap serialization order is unstable across reads/devices. Make
        // the first equivalent-but-differently-ordered save deterministic.
        conn.execute(
            "UPDATE providers SET meta = ?1 WHERE id = 'metadata'",
            [reordered],
        )
        .unwrap();
    }
    let updates = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&updates);
    let cache = db.read_cache.clone();
    db.conn.lock().unwrap().update_hook(Some(
        move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            // Installing the counter replaces the production update hook.
            cache.invalidate_table(table);
            if action == rusqlite::hooks::Action::SQLITE_UPDATE && table == "providers" {
                count.fetch_add(1, Ordering::Relaxed);
            }
        },
    ));
    db.save_provider(&AppType::Claude, &provider).unwrap();
    for _ in 0..5 {
        provider = db
            .get_provider_by_id("metadata", &AppType::Claude)
            .unwrap()
            .unwrap();
        db.save_provider(&AppType::Claude, &provider).unwrap();
    }
    assert_eq!(updates.load(Ordering::Relaxed), 0);

    provider
        .meta
        .as_mut()
        .unwrap()
        .local_proxy_request_overrides
        .as_mut()
        .unwrap()
        .headers
        .insert("X-First".into(), "changed".into());
    db.save_provider(&AppType::Claude, &provider).unwrap();
    assert_eq!(updates.load(Ordering::Relaxed), 1);
    let loaded = db
        .get_provider_by_id("metadata", &AppType::Claude)
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded
            .meta
            .unwrap()
            .local_proxy_request_overrides
            .unwrap()
            .headers["X-First"],
        "changed"
    );
}

/// 新版本写入、本版本认不出的 meta（比如新增的枚举值）：读出来要报错点名，不能换成默认值，
/// 库里的原文一个字节都不能动；同应用里别的供应商单独读仍然正常。
#[test]
fn unreadable_stored_json_is_reported_and_left_untouched() {
    let db = Database::memory().unwrap();
    db.save_provider(&AppType::Claude, &provider("good"))
        .unwrap();
    db.save_provider(&AppType::Claude, &provider("newer"))
        .unwrap();
    db.save_provider(&AppType::Claude, &provider("broken"))
        .unwrap();
    let newer_meta = json!({
        "claudeDesktopMode": "mode-from-a-newer-version",
        "usageScript": {"enabled": true, "language": "javascript", "code": "return 1"}
    })
    .to_string();
    let raw = |id: &str| -> (String, String) {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT settings_config, meta FROM providers WHERE app_type = 'claude' AND id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE providers SET meta = ?1 WHERE app_type = 'claude' AND id = 'newer'",
            [&newer_meta],
        )
        .unwrap();
        conn.execute(
            "UPDATE providers SET settings_config = '{\"env\":' WHERE app_type = 'claude' AND id = 'broken'",
            [],
        )
        .unwrap();
    }
    let stored = (raw("newer"), raw("broken"));

    let error = db
        .get_all_providers(&AppType::Claude)
        .unwrap_err()
        .to_string();
    // 列表停在第一条读不出的行（按排序是 broken），并点名它。
    assert!(
        error.contains("broken") && error.contains("settings_config"),
        "{error}"
    );
    let error = db
        .get_provider_by_id("newer", &AppType::Claude)
        .unwrap_err()
        .to_string();
    assert!(error.contains("newer") && error.contains("meta"), "{error}");
    let error = db
        .get_provider_by_id("broken", &AppType::Claude)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("broken") && error.contains("settings_config"),
        "{error}"
    );

    assert!(db
        .get_provider_by_id("good", &AppType::Claude)
        .unwrap()
        .is_some());
    assert_eq!((raw("newer"), raw("broken")), stored);
}
