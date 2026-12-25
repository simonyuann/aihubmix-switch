use super::*;

fn account_data(local_id: String, email: &str) -> AccountData {
    AccountData {
        local_id,
        email: Some(email.to_string()),
        org_name: None,
        plan: Some("max".to_string()),
        rate_limit_tier: None,
        added_at: 1,
        unknown: BTreeMap::new(),
    }
}

impl ClaudeAccountManager {
    /// 测试用：不跑登录，直接收录一个账号并建好目录。
    async fn insert_for_test(&self, key: &str, email: &str) -> PathBuf {
        let local_id = layout::new_local_id();
        let config_dir = layout::config_dir(&self.data_dir, &local_id);
        create_private_dir(&config_dir).unwrap();
        self.register_account(key, &account_data(local_id, email))
            .await
            .unwrap();
        config_dir
    }
}

#[tokio::test]
async fn persists_and_reloads_accounts() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager.insert_for_test("acc:org", "me@example.com").await;

    let reloaded = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let accounts = reloaded.list().await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "acc:org");
    assert_eq!(accounts[0].label(), "me@example.com");
    assert_eq!(
        config_dir_on_disk(tmp.path(), "acc:org").unwrap(),
        Some(dir)
    );
    assert_eq!(config_dir_on_disk(tmp.path(), "other").unwrap(), None);
}

#[tokio::test]
async fn account_without_credentials_needs_reauth() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager.insert_for_test("acc:", "me@example.com").await;
    // 只看在不在：测试环境的钥匙串里没有这个目录的条目
    assert!(manager.list().await[0].requires_reauth);

    std::fs::write(dir.join(".credentials.json"), "{}").unwrap();
    assert!(!manager.list().await[0].requires_reauth);
}

#[tokio::test]
async fn backup_login_counts_and_expiry_is_listed_and_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager.insert_for_test("acc:", "me@example.com").await;
    let backup = snapshot::backup_dir(&dir);
    std::fs::create_dir_all(&backup).unwrap();
    std::fs::write(backup.join(".credentials.json"), "{}").unwrap();
    snapshot::update_state(tmp.path(), |state| {
        state.login_expiry.insert("acc:".to_string(), 42);
    })
    .unwrap();

    let listed = &manager.list().await[0];
    assert!(!listed.requires_reauth);
    assert_eq!(listed.login_expires_at, Some(42));

    manager.remove("acc:").await.unwrap();
    assert!(!backup.exists());
    assert!(snapshot::load_state(tmp.path())
        .unwrap()
        .login_expiry
        .is_empty());
}

#[tokio::test]
async fn corrupt_snapshot_only_hides_expiry_in_the_account_list() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager.insert_for_test("acc:", "me@example.com").await;
    std::fs::write(dir.join(".credentials.json"), "{}").unwrap();
    let path = tmp.path().join("claude-account-snapshot.json");
    let bytes = br#"{"loginExpiry":{"acc:":42},"journal":false}"#;
    std::fs::write(&path, bytes).unwrap();

    let listed = manager.list().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "acc:");
    assert!(!listed[0].requires_reauth);
    assert_eq!(listed[0].login_expires_at, None);
    assert_eq!(std::fs::read(&path).unwrap(), bytes.as_slice());
}

#[tokio::test]
async fn missing_dir_resolves_to_none() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager.insert_for_test("acc:", "me@example.com").await;
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(config_dir_on_disk(tmp.path(), "acc:").unwrap(), None);
    assert!(manager.list().await[0].requires_reauth);
}

#[tokio::test]
async fn remove_deletes_account_dir_but_not_link_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager.insert_for_test("acc:", "me@example.com").await;

    // 共享层把默认目录链进账号目录：删号只能删链接本身
    let shared = tmp.path().join("shared-skills");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("keep.md"), "keep").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&shared, dir.join("skills")).unwrap();

    manager.remove("acc:").await.unwrap();
    assert!(!dir.exists());
    assert!(!dir.parent().unwrap().exists());
    assert!(shared.join("keep.md").is_file());
    assert!(manager.list().await.is_empty());
    assert!(manager.remove("acc:").await.is_err());
}

#[tokio::test]
async fn corrupt_local_id_never_resolves() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    {
        let mut store = manager.store.lock().await;
        store.accounts.insert(
            "acc:".to_string(),
            AccountData {
                local_id: "../../escape".to_string(),
                email: None,
                org_name: None,
                plan: None,
                rate_limit_tier: None,
                added_at: 0,
                unknown: BTreeMap::new(),
            },
        );
        // 账号表以磁盘为准（切换时可能收录账号）
        persist_store(tmp.path(), &store).unwrap();
    }
    assert!(config_dir_on_disk(tmp.path(), "acc:").is_err());
    assert!(manager.list().await[0].requires_reauth);
}

#[tokio::test]
async fn polls_after_login_ends_never_report_expired() {
    // 前端不等上一次轮询返回：收录期间回「还没好」，收录完（命令层还在刷新 live）回同一个账号
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    manager
        .ended_flows()
        .insert("flow".to_string(), FlowEnd::Finishing);
    assert!(manager.poll_login("flow").await.unwrap().is_none());

    manager.insert_for_test("acc:", "me@example.com").await;
    let account = manager.list().await.remove(0);
    manager
        .ended_flows()
        .insert("flow".to_string(), FlowEnd::Added(account));
    let again = manager.poll_login("flow").await.unwrap().unwrap();
    assert_eq!(again.id, "acc:");

    manager.ended_flows().clear();
    assert!(manager.poll_login("flow").await.is_err());
}

#[tokio::test]
async fn plan_from_the_credentials_updates_the_account() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    manager.insert_for_test("acc:org", "me@example.com").await;

    let max_20x = AccountPlan {
        subscription_type: Some("max".to_string()),
        rate_limit_tier: Some("default_claude_max_20x".to_string()),
        ..AccountPlan::default()
    };
    note_plan(tmp.path(), "acc:org", &max_20x);
    let listed = &manager.list().await[0];
    assert_eq!(listed.plan.as_deref(), Some("max"));
    assert_eq!(
        listed.rate_limit_tier.as_deref(),
        Some("default_claude_max_20x")
    );

    // 凭据里没写套餐（旧版 Claude Code）：不抹掉已有的记录
    note_plan(tmp.path(), "acc:org", &AccountPlan::default());
    let listed = &manager.list().await[0];
    assert_eq!(
        listed.rate_limit_tier.as_deref(),
        Some("default_claude_max_20x")
    );

    // 降级到 Pro 后跟着变；不认识的账号不收录
    note_plan(
        tmp.path(),
        "acc:org",
        &AccountPlan {
            subscription_type: Some("pro".to_string()),
            ..AccountPlan::default()
        },
    );
    note_plan(tmp.path(), "other:org", &max_20x);
    let accounts = manager.list().await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].plan.as_deref(), Some("pro"));
    assert_eq!(accounts[0].rate_limit_tier, None);
}

/// Registration can continue after preserving the exact bytes of truncated JSON.
#[tokio::test]
async fn an_unreadable_account_file_is_kept_instead_of_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    manager.insert_for_test("acc-a:", "a@example.com").await;
    manager.insert_for_test("acc-b:", "b@example.com").await;
    let store_path = tmp.path().join(STORE_FILENAME);
    let mut unreadable = std::fs::read(&store_path).unwrap();
    unreadable.extend_from_slice(b"\n}");
    std::fs::write(&store_path, &unreadable).unwrap();

    assert!(manager.remove_all().await.is_err());
    assert_eq!(std::fs::read(&store_path).unwrap(), unreadable);
    let dir = manager.insert_for_test("acc-c:", "c@example.com").await;
    assert_eq!(config_dir_on_disk(tmp.path(), "acc-c:").unwrap(), Some(dir));
    assert_eq!(labels_on_disk(tmp.path())["acc-c:"], "c@example.com");
    assert!(
        crate::test_support::dir_holds_file_with(tmp.path(), &unreadable),
        "the unreadable account file was overwritten"
    );
}

#[tokio::test]
async fn account_mutations_recheck_the_index_and_leave_unsupported_files_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let dir = manager
        .insert_for_test("acc:", "original@example.test")
        .await;
    let path = tmp.path().join(STORE_FILENAME);
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(original["version"], STORE_VERSION);
    assert!(original.get("unknown").is_none());
    assert!(original["accounts"]["acc:"].get("unknown").is_none());
    let mut future = original.clone();
    future["version"] = serde_json::json!(2);
    let mut root = original.clone();
    root["future"] = serde_json::json!("private-marker");
    let mut nested = original.clone();
    nested["accounts"]["acc:"]["future"] = serde_json::json!("private-marker");
    let replacement = account_data(layout::new_local_id(), "new@example.test");
    for (doc, readable) in [
        (future, false),
        (root, true),
        (nested, true),
        (serde_json::json!([1, {}]), false),
        (serde_json::json!({"accounts":{"acc:":false}}), false),
    ] {
        let bytes = serde_json::to_vec(&doc).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(config_dir_on_disk(tmp.path(), "acc:").is_ok(), readable);
        let error = manager
            .register_account("acc:", &replacement)
            .await
            .unwrap_err();
        assert!(!format!("{error:?}").contains("private-marker"));
        assert!(manager.remove("acc:").await.is_err());
        assert!(manager.remove_all().await.is_err());
        note_plan(
            tmp.path(),
            "acc:",
            &AccountPlan {
                subscription_type: Some("pro".into()),
                ..Default::default()
            },
        );
        assert!(dir.is_dir());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    // A numeric limit in the typed decoder does not imply corrupt JSON. Repeated
    // keys must not let an older row overwrite a newer one during registration.
    for bytes in [
        br#"{"version":2,"future":1e9999}"#.as_slice(),
        br#"{"accounts":{"a":{"localId":"x","addedAt":1},"a":{"localId":"y","addedAt":2}}}"#,
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert!(manager
            .register_account("new:", &replacement)
            .await
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    // A legacy index without a version still supports registration and replacement.
    let mut legacy = original;
    legacy.as_object_mut().unwrap().remove("version");
    std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert!(manager
        .register_account("new:", &replacement)
        .await
        .unwrap()
        .is_none());
    assert_eq!(config_dir_on_disk(tmp.path(), "acc:").unwrap(), Some(dir));
    let updated = account_data(layout::new_local_id(), "update@example.test");
    assert!(manager
        .register_account("acc:", &updated)
        .await
        .unwrap()
        .is_some());
    assert_eq!(labels_on_disk(tmp.path())["acc:"], "update@example.test");
}

#[tokio::test]
async fn inaccessible_index_is_never_replaced_or_moved_aside() {
    let tmp = tempfile::tempdir().unwrap();
    let manager = ClaudeAccountManager::new(tmp.path().to_path_buf());
    let index = tmp.path().join(STORE_FILENAME);
    std::fs::create_dir(&index).unwrap();
    let replacement = account_data(layout::new_local_id(), "new@example.test");
    assert!(manager
        .register_account("new:", &replacement)
        .await
        .is_err());
    assert!(manager.remove_all().await.is_err());
    assert!(index.is_dir());
    #[cfg(unix)]
    {
        std::fs::remove_dir(&index).unwrap();
        let missing = tmp.path().join("missing");
        std::os::unix::fs::symlink(&missing, &index).unwrap();
        assert!(manager
            .register_account("new:", &replacement)
            .await
            .is_err());
        assert!(index.is_symlink() && !missing.exists());
    }
}
