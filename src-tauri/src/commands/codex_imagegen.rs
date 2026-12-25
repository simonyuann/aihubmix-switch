use serde::Serialize;

use crate::services::codex_imagegen::{self, InstallStatus};
use crate::store::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexImagegenGuide {
    /// This only describes the file on disk, not a running Desktop process.
    status: InstallStatus,
}

#[tauri::command]
pub fn codex_imagegen_guide(state: tauri::State<'_, AppState>) -> CodexImagegenGuide {
    CodexImagegenGuide {
        status: codex_imagegen::initialize(&state.db),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_reports_the_existing_renderer_statuses() {
        for (status, label) in [
            (InstallStatus::Waiting, "waiting"),
            (InstallStatus::Written, "written"),
            (InstallStatus::Conflict, "conflict"),
        ] {
            assert_eq!(
                serde_json::to_value(CodexImagegenGuide { status }).unwrap(),
                serde_json::json!({"status": label})
            );
        }
    }
}
