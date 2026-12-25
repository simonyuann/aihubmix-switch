use crate::app_config::{AppType, McpServer};
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};

pub(crate) fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    sync_and_commit(id, spec, || Ok(()))
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    crate::dsh_config::sync_mcp_and_commit(id, spec, commit)
}

fn native_servers(selection: super::ImportSelection<'_>) -> Result<Vec<McpServer>, AppError> {
    Ok(crate::dsh_config::mcp_entries()?
        .into_iter()
        .filter_map(|entry| {
            let config = entry.get("config")?;
            let id = config.get("serverName")?.as_str()?;
            if super::outside_selection(selection, id) {
                return None;
            }
            let mut spec = serde_json::to_value(config).ok()?;
            let object = spec.as_object_mut()?;
            let transport = object.remove("transport")?;
            object.remove("serverName");
            object.insert(
                "type".into(),
                match transport.as_str()? {
                    "stdio" => json!("stdio"),
                    "streamable-http" => json!("http"),
                    _ => return None,
                },
            );
            super::validation::validate_server_spec(&spec).ok()?;
            let enabled = entry["disabled"].as_bool() != Some(true);
            Some(super::import::server(id, &AppType::Dsh, spec, enabled))
        })
        .collect())
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    Ok(native_servers(None)?
        .into_iter()
        .map(|server| server.id)
        .collect())
}

pub(crate) fn import(
    state: &AppState,
    selection: super::ImportSelection<'_>,
) -> Result<usize, AppError> {
    let servers = native_servers(selection)?;
    if servers.is_empty() {
        return Ok(0);
    }
    state.db.import_mcp_servers(&AppType::Dsh, |batch| {
        for server in servers {
            // DSH compares raw fields, including a missing type, and skips conflicts silently.
            let unreadable = batch.merge(&server, |stored| {
                ["type", "command", "args", "env", "cwd", "url", "headers"]
                    .iter()
                    .all(|field| stored.server.get(*field) == server.server.get(*field))
                    .then_some(server.apps.dsh)
            })?;
            if let Some(entry) = unreadable {
                log::warn!(
                    "Skipping Dsh MCP import of '{}': the stored server is unreadable",
                    entry.id
                );
            }
        }
        Ok(())
    })
}
