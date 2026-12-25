//! Import only reads native files. Database errors roll back this app, while
//! valid entries commit even when another entry is skipped and reported.
use super::{outside_selection, validation::validate_server_spec, ImportSelection};
use crate::app_config::{AppType, McpApps, McpServer};
use crate::database::Database;
use crate::error::AppError;
use serde_json::Value;

pub(super) fn server(id: &str, app: &AppType, spec: Value, enabled: bool) -> McpServer {
    let mut apps = McpApps::default();
    apps.set_enabled_for(app, enabled);
    McpServer {
        id: id.into(),
        name: id.into(),
        server: spec,
        apps,
        description: None,
        homepage: None,
        docs: None,
        tags: Vec::new(),
    }
}

pub(super) fn server_with_disabled_flag(id: &str, app: &AppType, mut spec: Value) -> McpServer {
    let disabled = spec
        .as_object_mut()
        .and_then(|object| object.remove("disabled"));
    server(
        id,
        app,
        spec,
        disabled.as_ref().and_then(Value::as_bool) != Some(true),
    )
}

pub(super) fn matching_transport(
    stored: &McpServer,
    incoming: &McpServer,
    app: &AppType,
    transport: impl Fn(&Value) -> Value,
    skipped: &mut Vec<String>,
) -> Option<bool> {
    if transport(&stored.server) != transport(&incoming.server) {
        skipped.push(format!(
            "'{}': conflicts with an existing server",
            incoming.id
        ));
        return None;
    }
    Some(incoming.apps.is_enabled_for(app))
}

pub(super) fn report(label: &str, count: usize, skipped: Vec<String>) -> Result<usize, AppError> {
    if skipped.is_empty() {
        Ok(count)
    } else {
        Err(AppError::InvalidInput(format!(
            "Imported {count} {label} MCP servers; skipped {}. Native configurations were preserved.",
            skipped.join("; ")
        )))
    }
}

/// The adapter owns transport normalization and native enable/disable rules.
/// Never publish files or acquire a native lock from a merge callback.
pub(super) fn merge_json(
    db: &Database,
    app: &AppType,
    label: &str,
    selection: ImportSelection<'_>,
    document: &Value,
    decode: impl Fn(&str, &Value) -> Option<McpServer>,
    transport: impl Fn(&Value) -> Value,
) -> Result<usize, AppError> {
    let mut entries = document["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| !outside_selection(selection, id))
        .peekable();
    if entries.peek().is_none() {
        return Ok(0);
    }
    let mut skipped = Vec::new();
    let count = db.import_mcp_servers(app, |batch| {
        for (id, native) in entries {
            let candidate = decode(id, native);
            let valid = candidate
                .as_ref()
                .is_some_and(|server| validate_server_spec(&server.server).is_ok());
            let unreadable = if let Some(server) = candidate.as_ref().filter(|_| valid) {
                batch
                    .merge(server, |stored| {
                        matching_transport(stored, server, app, &transport, &mut skipped)
                    })?
                    .is_some()
            } else {
                // Copilot reports an invalid native entry before checking the stored row.
                !matches!(app, AppType::Copilot) && batch.unreadable(id)?
            };
            if unreadable {
                if matches!(app, AppType::Qoder) {
                    log::warn!("从 Qoder 导入 MCP 时跳过 '{id}'，库里同名的这一行读不出来");
                } else {
                    skipped.push(format!("'{id}': stored server is unreadable"));
                }
            } else if candidate.is_some() && !valid {
                skipped.push(format!("'{id}': invalid transport configuration"));
            }
        }
        Ok(())
    })?;
    report(label, count, skipped)
}
