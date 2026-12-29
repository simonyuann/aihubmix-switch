//! Connection choice for AIHub cards. A direct selection, the provider pointer
//! and the Codex files must be published in one recoverable operation.
use super::*;

const CHANGED: &str = "当前 Codex 分组已变更，请刷新首页后重试";
const STACK: &str = "请先在高级设置中退出 Codex 聚合模式";
const NEEDS_ROUTE: &str = "这个分组需要本地加速来转换请求，请先开启本地加速";

fn supports_direct(card: &Provider) -> bool {
    use crate::codex_config::active_provider_str;
    let Some(config) = card
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<toml::Value>().ok())
    else {
        return false;
    };
    // A native client cannot run the gateway's protocol adapters.
    card.meta
        .as_ref()
        .and_then(|m| m.api_format.as_deref())
        .is_none_or(|format| format == "openai_responses")
        && card
            .settings_config
            .get("auth")
            .and_then(crate::codex_config::extract_codex_auth_api_key)
            .is_some()
        && ["api_format", "apiFormat"].iter().all(|field| {
            card.settings_config
                .get(*field)
                .is_none_or(|v| v.as_str() == Some("openai_responses"))
        })
        && active_provider_str(&config, "wire_api").is_none_or(|wire| wire == "responses")
        && active_provider_str(&config, "base_url")
            .is_some_and(crate::product_policy::is_platform_v1_url)
}

/// Reconnect only the selected account's saved route after authentication.
/// Re-check the binding under both the account and mode locks. Never infer
/// an opt-in from a direct provider or use a fallback provider.
pub(crate) async fn resume_codex_route(
    state: &AppState,
    user: i64,
    check_binding: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let app = &AppType::Codex;
    let guard = lock_settled(state, app).await.map_err(err)?;
    let mode = current::mode_state(app);
    if !mode.is_proxy()
        || current::aihub_codex_direct().map_err(err)?
        || settled_stack(app)?.enabled
    {
        return Ok(());
    }
    let running = state.proxy_service.is_running().await;
    if mode.attached && running {
        return Ok(());
    }
    let Some(route_id) = mode.proxy_route.as_deref() else {
        return Ok(());
    };
    let Some(card) = state
        .db
        .get_provider_by_id(route_id, app)
        .map_err(err)?
        .filter(|p| crate::product_policy::own_provider_for_account(app, p, user))
    else {
        return Ok(());
    };
    crate::product_policy::require_provider(app, &card).map_err(err)?;
    check_binding(route_id)?;
    if !can_resume_config(state, user, &mode)? {
        log::info!("[MODE] Codex 配置已在应用外更改，保留当前配置");
        return Ok(());
    }
    let result = enter_locked(state, app, op::ATTACH, None, Some(card)).await;
    drop(guard);
    if result.is_err() && !running {
        stop_server_if_unused(state).await;
        log::warn!("[MODE] Codex 本地加速恢复失败，可在首页重新启用分组");
    }
    result
}

pub(crate) fn codex_menu_target(state: &AppState, user: i64) -> Option<(Provider, ModeState)> {
    let app = &AppType::Codex;
    let mode = current::mode_state(app);
    if mode.attached != mode.is_proxy() || (mode.is_proxy() && !platform_codex_route(&mode).ok()?) {
        return None;
    }
    let provider = current::provider_in_use(&state.db, app).ok()??;
    if !crate::product_policy::own_provider_for_account(app, &provider, user) {
        return None;
    }
    let config = std::fs::read_to_string(crate::codex_config::get_codex_config_path()).ok()?;
    let path = crate::codex_config::get_codex_model_catalog_path();
    let referenced = crate::codex_config::resolve_cc_switch_catalog_path(
        &config,
        &crate::codex_config::get_codex_config_dir(),
    )?;
    if path.is_symlink()
        || referenced != path.canonicalize().unwrap_or(path)
        || !matches_route(state, user, &mode, &config, Some(&provider)).ok()?
    {
        return None;
    }
    Some((provider, mode))
}

fn can_resume_config(state: &AppState, user: i64, mode: &ModeState) -> Result<bool, String> {
    let Ok(config) = std::fs::read_to_string(crate::codex_config::get_codex_config_path()) else {
        return Ok(false);
    };
    matches_route(state, user, mode, &config, None)
}

fn matches_route(
    state: &AppState,
    user: i64,
    mode: &ModeState,
    config: &str,
    menu_card: Option<&Provider>,
) -> Result<bool, String> {
    use crate::codex_config::{active_provider_str, extract_codex_auth_api_key};
    if config.trim().is_empty() {
        return Ok(false);
    }
    let Ok(doc) = config.parse::<toml::Value>() else {
        return Ok(false);
    };
    if doc
        .get("profile")
        .is_some_and(|v| v.as_str().is_none_or(|name| !name.trim().is_empty()))
    {
        return Ok(false);
    }
    let base = active_provider_str(&doc, "base_url");
    let token = active_provider_str(&doc, "experimental_bearer_token");
    if let Some(override_url) = doc.get("openai_base_url") {
        return Ok(mode.attached
            && menu_card.is_some_and(|card| {
                mode.routes_to(&card.id) && !crate::aihubmix::native_imagegen::supported(card)
            })
            && doc
                .get("model_provider")
                .is_none_or(|id| id.as_str() == Some("openai"))
            && base.is_none()
            && token.is_none()
            && override_url.as_str()
                == Some(codex_direct::configured_proxy_base_url(&state.db).as_str()));
    }
    if mode.attached {
        let local = codex_direct::configured_proxy_base_url(&state.db);
        return Ok(base == Some(local.as_str())
            && token == Some(crate::live::project::codex::PROXY_TOKEN_PLACEHOLDER));
    }
    // Normal quit detaches to the saved direct card, which can differ from
    // the route. Re-check ownership and the live key before rewriting it.
    let direct = current::direct_provider(&state.db, &AppType::Codex).map_err(err)?;
    if base.is_none() && token.is_none() {
        return Ok(doc
            .get("model_provider")
            .and_then(toml::Value::as_str)
            .is_none_or(|id| id == "openai")
            && direct.as_ref().is_none_or(Provider::is_codex_official_card));
    }
    let Some(direct) = direct
        .filter(|p| crate::product_policy::own_provider_for_account(&AppType::Codex, p, user))
    else {
        return Ok(false);
    };
    let key = direct
        .settings_config
        .get("auth")
        .and_then(extract_codex_auth_api_key);
    Ok(base.is_some_and(crate::product_policy::is_platform_v1_url)
        && token.is_some()
        && token == key.as_deref())
}

/// Called under the account lock. Re-check the current selection after taking
/// the switch lock so a stale page cannot change a different provider.
pub(crate) async fn set_codex_connection(
    state: &AppState,
    user: i64,
    expected: Option<&str>,
    direct: bool,
    binding: Result<(), String>,
) -> Result<bool, String> {
    let app = &AppType::Codex;
    let guard = lock_settled(state, app).await.map_err(err)?;
    let mode = current::mode_state(app);
    let active = current::provider_in_use(&state.db, app).map_err(err)?;
    if active.as_ref().map(|p| p.id.as_str()) != expected {
        return Err(CHANGED.into());
    }
    if mode.is_proxy() && settled_stack(app)?.enabled {
        return Err(STACK.into());
    }
    if let Some(card) =
        active.filter(|p| crate::product_policy::own_provider_for_account(app, p, user))
    {
        match binding {
            Ok(()) => {
                change_locked(state, card, direct, guard).await?;
                return Ok(true);
            }
            // An expired direct card must not prevent selecting acceleration
            // for a different group that needs protocol conversion. Store
            // only the preference, without activating the invalid card.
            Err(_) if !direct && !mode.is_proxy() && !mode.attached => {}
            Err(message) => return Err(message),
        }
    } else if mode.is_proxy()
        || mode.attached
        || expected.is_some_and(crate::product_policy::reserved_platform_id)
    {
        return Err(CHANGED.into());
    }
    // No usable active group. Leave all live credentials and pointers alone.
    commit_state(
        state,
        app,
        &PendingTarget {
            aihub_codex_direct: Some(direct),
            ..PendingTarget::default()
        },
    )?;
    Ok(false)
}

/// A user activating a different platform card keeps the connection choice.
pub(crate) async fn start_codex_card(state: &AppState, user: i64, id: &str) -> Result<(), String> {
    let app = &AppType::Codex;
    let guard = lock_settled(state, app).await.map_err(err)?;
    let card = provider(state, app, id)?
        .filter(|p| crate::product_policy::own_provider_for_account(app, p, user))
        .ok_or(CHANGED)?;
    let direct = current::aihub_codex_direct().map_err(err)?;
    if current::is_proxy(app) && settled_stack(app)?.enabled {
        return Err(STACK.into());
    }
    change_locked(state, card, direct, guard).await
}

async fn change_locked(
    state: &AppState,
    card: Provider,
    direct: bool,
    guard: OwnedMutexGuard<()>,
) -> Result<(), String> {
    let was_routed = current::is_proxy(&AppType::Codex);
    let was_running = state.proxy_service.is_running().await;
    let result = apply_card(state, card, direct).await;
    let detached = direct && result.is_ok() && was_routed;
    if detached {
        state
            .proxy_service
            .clear_active_target(&AppType::Codex)
            .await;
    }
    drop(guard);
    if detached || (!direct && !was_running && result.is_err()) {
        stop_server_if_unused(state).await;
    }
    result
}

async fn apply_card(state: &AppState, card: Provider, direct: bool) -> Result<(), String> {
    let app = &AppType::Codex;
    crate::product_policy::require_provider(app, &card).map_err(err)?;
    if !direct {
        require_proxy_app(app)?;
        reject_unsupported_official(app, &card)?;
        return enter_locked(state, app, op::ENTER, Some(false), Some(card)).await;
    }
    if !supports_direct(&card) {
        return Err(NEEDS_ROUTE.into());
    }
    let mode = current::mode_state(app);
    let live = LiveNow::of(state, app, &mode)?;
    // Exiting the route first would briefly restore a different (possibly
    // official) account and could leave it selected if the next write failed.
    codex_direct::write_direct(
        &state.db,
        &state.codex_oauth_manager,
        op::SWITCH,
        live.codex_owner(),
        Some(&card),
        PendingTarget {
            aihub_codex_direct: Some(true),
            pointer: Some(card.id.clone()),
            state: Some(ModeState {
                mode: Some(Mode::Direct),
                proxy_route: mode.proxy_route,
                ..ModeState::default()
            }),
            ..PendingTarget::default()
        },
    )
    .map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn direct_only_supports_native_responses_across_legacy_format_fields() {
        let mut card = Provider::with_id(
            "test".into(),
            "AIHubMix".into(),
            json!({
                "auth": {"OPENAI_API_KEY": "test-only"},
                "config": "model_provider = 'custom'\n[model_providers.custom]\nbase_url = 'https://csmy.fun/v1'\n"
            }),
            None,
        );
        assert!(supports_direct(&card));
        for key in ["api_format", "apiFormat"] {
            card.settings_config[key] = json!("openai_chat");
            assert!(!supports_direct(&card));
            card.settings_config.as_object_mut().unwrap().remove(key);
        }
        let settings = card.settings_config["config"].as_str().unwrap();
        card.settings_config["config"] = json!(format!("{settings}wire_api = 'anthropic'\n"));
        assert!(!supports_direct(&card));
    }
}
