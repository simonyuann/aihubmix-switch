//! OMP-native MCP state: preserve per-server options and use the user denylist
//! when disabling so project and foreign discovery cannot reactivate a server.
use crate::app_config::AppType;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};
use std::sync::{Mutex, MutexGuard};

use super::pi::{transport_spec, unified_spec, TRANSPORT_FIELDS};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy)]
pub(crate) enum OmpChange<'a> {
    Enable(&'a Value, &'a Value),
    Disable(&'a Value, &'a Value),
    Remove(Option<&'a Value>),
}

impl<'a> OmpChange<'a> {
    pub(crate) fn from_enabled(spec: &'a Value, enabled: bool) -> Self {
        Self::from_previous(spec, spec, enabled)
    }
    pub(crate) fn from_previous(spec: &'a Value, previous: &'a Value, enabled: bool) -> Self {
        if enabled {
            Self::Enable(spec, previous)
        } else {
            Self::Disable(spec, previous)
        }
    }
}

pub fn sync_single_server_to_omp(id: &str, spec: &Value) -> Result<(), AppError> {
    sync(id, OmpChange::Enable(spec, spec))
}

pub fn remove_server_from_omp(id: &str) -> Result<(), AppError> {
    sync(id, OmpChange::Remove(None))
}

fn sync(id: &str, change: OmpChange<'_>) -> Result<(), AppError> {
    let _guard = lock_write();
    sync_locked(id, change)
}

// Save and delete publish OMP at different points. Both acquire this guard
// before the other adapters, then consume it at the original write step.
pub(crate) struct WriteGuard {
    _lock: MutexGuard<'static, ()>,
}

pub(crate) fn lock_write() -> WriteGuard {
    WriteGuard {
        _lock: crate::sync_utils::lock_file_operation(&WRITE_LOCK),
    }
}

impl WriteGuard {
    pub(crate) fn sync_and_commit<T>(
        self,
        id: &str,
        change: OmpChange<'_>,
        commit: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        crate::mcode_config::write_and_commit(
            &crate::omp_config::get_omp_mcp_path()?,
            || sync_locked(id, change),
            commit,
        )
    }
}

fn update_list(document: &mut Value, field: &str, id: &str, include: bool) -> Result<(), AppError> {
    if document.get(field).is_none() && !include {
        return Ok(());
    }
    let list = document
        .as_object_mut()
        .unwrap()
        .entry(field)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| AppError::Config(format!("Oh My Pi MCP '{field}' must be an array")))?;
    list.retain(|value| value.as_str() != Some(id));
    if include {
        list.push(json!(id));
    }
    Ok(())
}

fn sync_locked(id: &str, change: OmpChange<'_>) -> Result<(), AppError> {
    crate::omp_config::update_omp_mcp_document(|document| {
        let before = document.clone();
        let servers = document
            .as_object_mut()
            .unwrap()
            .entry("mcpServers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| {
                AppError::Config("Oh My Pi MCP 'mcpServers' must be an object".into())
            })?;
        match change {
            OmpChange::Enable(spec, previous) | OmpChange::Disable(spec, previous) => {
                let unified = unified_spec(spec);
                super::validation::validate_server_spec(&unified)?;
                if servers
                    .get(id)
                    .is_some_and(|native| transport_spec(native) != transport_spec(previous))
                {
                    return Err(AppError::InvalidInput(format!("Oh My Pi MCP '{id}' conflicts with an independently configured server; native configuration preserved")));
                }
                // Native options edited by OMP win; stored options restore a removed entry.
                let mut merged = servers.get(id).cloned().unwrap_or_else(|| unified.clone());
                let entry = merged
                    .as_object_mut()
                    .ok_or_else(|| AppError::Config("Invalid Oh My Pi MCP entry".into()))?;
                for field in TRANSPORT_FIELDS {
                    entry.remove(field);
                }
                entry.extend(
                    unified
                        .as_object()
                        .unwrap()
                        .iter()
                        .filter(|(key, _)| TRANSPORT_FIELDS.contains(&key.as_str()))
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
                entry.insert(
                    "enabled".into(),
                    json!(matches!(change, OmpChange::Enable(_, _))),
                );
                servers.insert(id.into(), merged);
                update_list(
                    document,
                    "disabledServers",
                    id,
                    matches!(change, OmpChange::Disable(_, _)),
                )?;
                update_list(document, "enabledServers", id, false)?;
            }
            OmpChange::Remove(expected) => {
                if expected.is_some_and(|spec| {
                    servers
                        .get(id)
                        .is_some_and(|native| transport_spec(native) != transport_spec(spec))
                }) {
                    return Err(AppError::InvalidInput(format!("Oh My Pi MCP '{id}' changed outside AIHubMix Switch; native configuration preserved")));
                }
                servers.remove(id);
                update_list(document, "disabledServers", id, false)?;
                update_list(document, "enabledServers", id, false)?;
            }
        }
        Ok(*document != before)
    })
}

fn read_document() -> Result<Value, AppError> {
    let mut result = json!({});
    crate::omp_config::update_omp_mcp_document(|document| {
        result = document.clone();
        Ok(false)
    })?;
    if result
        .get("mcpServers")
        .is_some_and(|servers| !servers.is_object())
    {
        return Err(AppError::Config(
            "Oh My Pi MCP 'mcpServers' must be an object".into(),
        ));
    }
    Ok(result)
}

pub(crate) fn is_disabled_managed(id: &str, spec: &Value) -> Result<bool, AppError> {
    let document = read_document()?;
    Ok(document["mcpServers"].get(id).is_some_and(|entry| {
        entry.get("enabled") == Some(&json!(false)) && transport_spec(entry) == transport_spec(spec)
    }) && document["disabledServers"]
        .as_array()
        .is_some_and(|items| items.contains(&json!(id))))
}

pub(crate) fn remove_disabled_if_managed(id: &str, spec: &Value) -> Result<(), AppError> {
    let _guard = lock_write();
    let document = read_document()?;
    if document["mcpServers"].get(id).is_some_and(|entry| {
        entry.get("enabled") == Some(&json!(false)) && transport_spec(entry) == transport_spec(spec)
    }) {
        sync_locked(id, OmpChange::Remove(Some(spec)))?;
    }
    Ok(())
}

fn native_enabled(document: &Value, id: &str, spec: &Value) -> bool {
    let listed = |key: &str| {
        document[key]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(id)))
    };
    if listed("disabledServers") {
        return false;
    }
    let disabled = spec.get("enabled").is_some_and(|value| {
        value == &json!(false)
            || value
                .as_str()
                .is_some_and(|text| matches!(text.to_lowercase().as_str(), "false" | "0"))
    });
    !disabled || listed("enabledServers")
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let document = read_document()?;
    Ok(document["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, native)| {
            super::validation::validate_server_spec(&unified_spec(native)).is_ok()
        })
        .map(|(id, _)| id.clone())
        .collect())
}

pub(crate) fn import(
    state: &AppState,
    selection: super::ImportSelection<'_>,
) -> Result<usize, AppError> {
    // read_document takes the separate OMP document lock internally.
    let _guard = lock_write();
    let document = read_document()?;
    let app = &AppType::Omp;
    super::import::merge_json(
        &state.db,
        app,
        "Oh My Pi",
        selection,
        &document,
        |id, native| {
            let enabled = native_enabled(&document, id, native);
            let mut spec = unified_spec(native);
            if let Some(object) = spec.as_object_mut() {
                object.remove("enabled");
            }
            Some(super::import::server(id, app, spec, enabled))
        },
        transport_spec,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::McpServer;
    use crate::database::Database;
    use crate::services::McpService;
    use crate::test_support::{EnvVars, TestHome};
    use std::sync::{Arc, TryLockError};
    use std::time::{Duration, Instant};

    #[test]
    #[serial_test::serial]
    fn save_and_delete_reserve_omp_before_waiting_for_kimi() {
        let home = TestHome::new();
        let inherited = home.path().join("inherited-agent");
        let _env = EnvVars::new()
            .set("KIMI_CODE_HOME", home.path())
            .set("PI_CODING_AGENT_DIR", &inherited);
        // Deleting "shared" would also clean up this matching disabled Pi entry
        // if either agent could still resolve to the inherited directory.
        std::fs::create_dir(&inherited).unwrap();
        let original = r#"{"mcpServers":{"shared":{"command":"node","enabled":false}}}"#;
        std::fs::write(inherited.join("mcp.json"), original).unwrap();
        let _agents = crate::mcp::isolated_agent_dirs();
        assert_ne!(crate::pi_config::get_pi_agent_dir().unwrap(), inherited);
        assert_ne!(crate::omp_config::get_omp_agent_dir().unwrap(), inherited);
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let shared: McpServer = serde_json::from_value(json!({
            "id":"shared", "name":"shared", "server":{"command":"node"},
            "apps":{"kimi":true,"omp":true}
        }))
        .unwrap();

        for delete in [false, true] {
            // Keep Kimi busy until we observe OMP held. Only try_lock here,
            // and join the worker after the Kimi callback has released its lock.
            let reserved = std::thread::scope(|scope| {
                crate::mcp::kimi::sync_and_commit("other", Some(&shared.server), || {
                    let worker = scope.spawn(|| {
                        if delete {
                            assert!(McpService::delete_server(&state, "shared").unwrap());
                        } else {
                            McpService::upsert_server(&state, shared.clone()).unwrap();
                        }
                    });
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !worker.is_finished() && Instant::now() < deadline {
                        if matches!(WRITE_LOCK.try_lock(), Err(TryLockError::WouldBlock)) {
                            return Ok(true);
                        }
                        std::thread::yield_now();
                    }
                    Ok(false)
                })
                .unwrap()
            });
            assert!(reserved, "OMP must precede Kimi during delete={delete}");
        }
        assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(inherited.join("mcp.json")).unwrap(),
            original
        );
    }
}
