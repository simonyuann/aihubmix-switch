//! Tauri payloads and IPC channel binding for the Codex community marketplace.
use crate::services::codex_market::lifecycle;
pub use crate::services::codex_market::{
    mirror, MarketChange, MarketSetup, PublicCatalog, PublicPlugin,
};

#[tauri::command]
pub async fn list_codex_market_plugins(
    executable_path: Option<String>,
) -> Result<PublicCatalog, String> {
    lifecycle::list(executable_path.as_deref()).await
}

#[tauri::command]
pub async fn enable_codex_plugin_market(
    executable_path: Option<String>,
) -> Result<MarketSetup, String> {
    lifecycle::enable(executable_path.as_deref()).await
}

#[tauri::command]
pub async fn disable_codex_plugin_market(
    executable_path: Option<String>,
) -> Result<MarketSetup, String> {
    lifecycle::disable(executable_path.as_deref()).await
}

#[tauri::command]
pub fn cancel_codex_market_download(channel_id: u32) -> bool {
    mirror::cancel(channel_id)
}

#[tauri::command]
pub async fn install_codex_market_plugin(
    plugin_id: String,
    revision: String,
    progress: tauri::ipc::Channel<mirror::Progress>,
    executable_path: Option<String>,
) -> Result<MarketChange, String> {
    lifecycle::install(
        plugin_id,
        &revision,
        progress.id(),
        &|event| {
            let _ = progress.send(event);
        },
        executable_path.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn uninstall_codex_market_plugin(
    plugin_id: String,
    executable_path: Option<String>,
) -> Result<MarketChange, String> {
    lifecycle::uninstall(plugin_id, executable_path.as_deref()).await
}

#[cfg(test)]
mod contract_tests {
    use crate::codex_market::{self, mirror::Progress, MarketChange, MarketSetup, PublicCatalog};
    use std::future::Future;

    #[test]
    fn public_market_commands_keep_their_channel_and_result_types() {
        // Type-check the published API without polling a CLI or network operation.
        fn check<T: serde::Serialize>(_: impl Future<Output = Result<T, String>> + Send) {}

        let _: crate::codex_market::PublicPlugin = Default::default();
        let progress = tauri::ipc::Channel::<Progress>::new(|_| Ok(()));
        let _: fn(u32) -> bool = codex_market::cancel_codex_market_download;
        check::<PublicCatalog>(codex_market::list_codex_market_plugins(None));
        check::<MarketSetup>(codex_market::enable_codex_plugin_market(None));
        check::<MarketSetup>(codex_market::disable_codex_plugin_market(None));
        check::<MarketChange>(codex_market::install_codex_market_plugin(
            "demo".into(),
            "revision".into(),
            progress,
            Some(String::new()),
        ));
        check::<MarketChange>(codex_market::uninstall_codex_market_plugin(
            "demo".into(),
            None,
        ));
    }
}
