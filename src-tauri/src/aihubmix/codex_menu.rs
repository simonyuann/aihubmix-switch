use super::{draft, native_imagegen, origin, service, types::Model, Platform, PlatformId};
use crate::{
    app_config::AppType,
    codex_config::extract_codex_auth_api_key,
    live::engine::{digest, read_current},
    mode::{controller, state::ModeState},
    product_policy,
    provider::Provider,
    services::provider::codex_direct,
    store::AppState,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::time::timeout;

pub(super) fn group_catalog(
    kind: &str,
    id: &str,
    key: &str,
    previous: Option<&Provider>,
    listing: &Value,
    manifest: &Value,
) -> Result<(Provider, Vec<Model>), String> {
    let openai = draft::protocol(kind) == "openai";
    let mut models = if openai {
        draft::parse_openai_group_models(listing)
    } else {
        service::parse_models(listing)
    };
    if models.is_empty() {
        return Err("此 API 没有可用模型，请检查 Key 与模型服务".into());
    }
    let previous = previous.filter(|card| {
        card.id == id
            && extract_codex_auth_api_key(&card.settings_config["auth"]).as_deref() == Some(key)
    });
    if !openai {
        service::fill_group_windows(&mut models, manifest);
    }
    let previous_catalog = previous.map(|card| &card.settings_config["modelCatalog"]);
    let windows: HashMap<_, _> = previous_catalog
        .and_then(|catalog| catalog["models"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["model"].as_str()?, row["contextWindow"].as_u64()?)))
        .collect();
    for model in &mut models {
        if model.context_window.is_none() {
            model.context_window = windows
                .get(model.id.as_str())
                .copied()
                .filter(|window| *window > 0);
        }
    }
    let mut card = draft::catalog("codex", kind, key, &models, id)?;
    if openai {
        service::attach_group_windows(
            &mut card.settings_config["modelCatalog"],
            manifest,
            previous_catalog,
        );
        draft::apply_model_display(
            &mut card.settings_config,
            &listing["aihub_model_display"],
            previous.map(|card| &card.settings_config),
        );
    }
    Ok((card, models))
}

fn group_kind(card: &Provider) -> &'static str {
    match card
        .meta
        .as_ref()
        .and_then(|meta| meta.api_format.as_deref())
    {
        Some("anthropic") => "anthropic",
        Some("openai_chat") => "openai_chat",
        _ if card.settings_config.get("aihubGrokMedia").is_some() => "grok",
        _ if card.settings_config["modelCatalog"]["hiddenModels"].is_array()
            || native_imagegen::supported(card) =>
        {
            "openai"
        }
        _ => "gemini",
    }
}

struct Selection {
    user: i64,
    key_id: i64,
    card: Provider,
    mode: ModeState,
}

impl Selection {
    fn current(state: &AppState, backend: &service::Backend) -> Option<Self> {
        let settings = &backend.store.settings;
        let user = settings.account.user_id?;
        if !settings.account.logged_in
            || !product_policy::signed_in_as(user)
            || !product_policy::is_platform_origin(&settings.relay_base_url)
        {
            return None;
        }
        let (card, mode) = controller::codex_menu_target(state, user)?;
        PlatformId::group_for("codex", user, &card.id)?
            .group_number()
            .filter(|group| *group > 0)?;
        backend
            .codex_bindings
            .check(settings, user, &card.id)
            .ok()?;
        let key_id = *settings.service_key_ids.get(&card.id)?;
        Some(Self {
            user,
            key_id,
            card,
            mode,
        })
    }

    fn matches(&self, current: &Self) -> bool {
        self.user == current.user
            && self.key_id == current.key_id
            && self.mode == current.mode
            && self.card.id == current.card.id
            && group_kind(&self.card) == group_kind(&current.card)
            && self.card.settings_config == current.card.settings_config
    }
}

async fn fetch(client: &reqwest::Client, key: &str, path: &str) -> Option<Value> {
    let response = client
        .get(format!("{}{path}", origin::ORIGIN))
        .bearer_auth(key)
        .send()
        .await
        .ok()?;
    let status = response.status().as_u16();
    service::unwrap_response(status, response.json().await.ok()?).ok()
}

fn owned_menu(card: &Provider, bytes: &[u8]) -> bool {
    let Ok(menu) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let ids: HashSet<_> = card.settings_config["modelCatalog"]["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["model"].as_str())
        .collect();
    menu["models"].as_array().is_some_and(|rows| {
        !rows.is_empty()
            && rows
                .iter()
                .all(|row| row["slug"].as_str().is_some_and(|id| ids.contains(id)))
    })
}

fn merge_menu(card: &mut Provider, fresh: Provider) {
    let settings = &mut card.settings_config;
    settings["modelCatalog"] = fresh.settings_config["modelCatalog"].clone();
    if let Some(display) = fresh.settings_config.get("aihubModelDisplay") {
        settings["aihubModelDisplay"] = display.clone();
    } else if let Some(settings) = settings.as_object_mut() {
        settings.remove("aihubModelDisplay");
    }
}

impl Platform {
    pub(crate) async fn refresh_codex_menu(&self, state: &AppState) {
        match timeout(Duration::from_secs(2), self.refresh_bound_menu(state)).await {
            Err(_) => log::info!("[AIHub] Codex 模型同步超时，沿用本地目录"),
            Ok(None) => log::debug!("[AIHub] Codex 模型同步跳过或未完成"),
            Ok(Some(())) => {}
        }
    }

    async fn refresh_bound_menu(&self, state: &AppState) -> Option<()> {
        let (selected, client) = {
            let mut guard = self.backend.lock().await;
            let backend = guard.as_mut()?;
            let selected = Selection::current(state, backend)?;
            let client = backend.sync_proxy(origin::ORIGIN, false).ok()?.clone();
            (selected, client)
        };
        let card = &selected.card;
        let key = extract_codex_auth_api_key(&card.settings_config["auth"])?;
        let catalog_path = crate::codex_config::get_codex_model_catalog_path();
        let previous = read_current(&catalog_path).ok()?;
        if previous
            .as_deref()
            .is_some_and(|bytes| !owned_menu(card, bytes))
        {
            return None;
        }
        let kind = group_kind(card);
        let path = if kind == "openai" {
            service::AIHUB_MODELS_PATH
        } else {
            "/v1/models"
        };
        let (listing, manifest) = tokio::join!(
            fetch(&client, &key, path),
            timeout(
                Duration::from_millis(1500),
                fetch(&client, &key, service::CODEX_MODELS_PATH)
            ),
        );
        let manifest = manifest.ok().flatten().unwrap_or(Value::Null);
        let (fresh, _) =
            group_catalog(kind, &card.id, &key, Some(card), &listing?, &manifest).ok()?;
        let mut updated = card.clone();
        merge_menu(&mut updated, fresh);
        if !product_policy::own_provider_for_account(&AppType::Codex, &updated, selected.user) {
            return None;
        }
        let (updated, catalog) = tokio::task::spawn_blocking(move || {
            let catalog = codex_direct::render_provider_catalog(&updated).ok()??;
            Some((updated, catalog))
        })
        .await
        .ok()??;
        let guard = self.backend.lock().await;
        let _switch = controller::lock_settled(state, &AppType::Codex)
            .await
            .ok()?;
        let current = Selection::current(state, guard.as_ref()?)?;
        if !selected.matches(&current)
            || catalog_path != crate::codex_config::get_codex_model_catalog_path()
        {
            return None;
        }
        codex_direct::publish_bound_catalog(&state.db, digest(previous.as_deref()), catalog)
            .ok()?;
        if updated.settings_config != card.settings_config {
            state
                .db
                .update_provider_settings_config(
                    &AppType::Codex,
                    &updated.id,
                    &updated.settings_config,
                )
                .ok()?;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "aihubmix-codex-account-17-service-4";

    fn existing() -> Provider {
        let listing = json!({"data":["gpt-6.1-terra","gpt-old"]});
        let mut card = group_catalog("openai", ID, "fixture", None, &listing, &Value::Null)
            .unwrap()
            .0;
        card.settings_config["localOption"] = json!("keep");
        card
    }

    #[test]
    fn foreign_or_malformed_menus_are_left_alone() {
        let card = existing();
        assert!(owned_menu(&card, br#"{"models":[{"slug":"gpt-old"}]}"#));
        assert!(!owned_menu(
            &card,
            br#"{"models":[{"slug":"gpt-old"},{"slug":"foreign"}]}"#
        ));
        assert!(!owned_menu(&card, b"{}"));
        assert!(!owned_menu(&card, b"invalid"));
    }

    #[test]
    fn launch_changes_only_the_menu_and_keeps_windows_on_manifest_failure() {
        let mut card = existing();
        let before = card.settings_config.clone();
        let listing = json!({"data":["gpt-6.1-terra","gpt-new","gpt-image-2","codex-auto-review"],
            "aihub_model_display":[{"id":"gpt-new","name":"New model"}]});
        let manifest = json!({"models":[
            {"slug":"gpt-new","context_window":128000,"max_context_window":256000},
            {"slug":"other","context_window":42900}
        ]});
        let refresh = |previous: &Provider, manifest: &Value| {
            group_catalog(
                group_kind(previous),
                ID,
                "fixture",
                Some(previous),
                &listing,
                manifest,
            )
            .unwrap()
            .0
        };
        let fresh = refresh(&card, &manifest);
        merge_menu(&mut card, fresh);
        let after = &card.settings_config;
        for field in ["auth", "config", "localOption"] {
            assert_eq!(after[field], before[field]);
        }
        let rows = after["modelCatalog"]["models"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["model"], "gpt-new");
        assert_eq!(rows[0]["displayName"], "New model");
        assert_eq!(rows[0]["groupWindow"], json!([128000, 256000]));
        assert_eq!(rows[2]["model"], "codex-auto-review");
        let saved = after.clone();
        let retry = refresh(&card, &Value::Null);
        merge_menu(&mut card, retry);
        assert_eq!(card.settings_config, saved);
        let other = group_catalog("openai", ID, "other", Some(&card), &listing, &Value::Null)
            .unwrap()
            .0;
        assert!(other.settings_config["modelCatalog"]["models"][0]["groupWindow"].is_null());
    }

    #[test]
    fn invalid_or_empty_groups_cannot_clear_the_menu() {
        for listing in [
            Value::Null,
            json!([]),
            json!({"data":["gpt-image-2","codex-auto-review"]}),
        ] {
            assert!(group_catalog("openai", ID, "fixture", None, &listing, &Value::Null).is_err());
        }
        let manifest = json!({"models":[{"slug":"gemini-new","context_window":99000}]});
        let card = group_catalog(
            "gemini",
            ID,
            "fixture",
            None,
            &json!(["gemini-new"]),
            &manifest,
        )
        .unwrap()
        .0;
        assert_eq!(group_kind(&card), "gemini");
        assert_eq!(
            card.settings_config["modelCatalog"]["models"][0]["contextWindow"],
            99000
        );
    }

    #[test]
    fn late_response_requires_the_same_account_binding_mode_and_settings() {
        let selection = || Selection {
            user: 17,
            key_id: 8,
            card: existing(),
            mode: ModeState::default(),
        };
        let before = selection();
        assert!(before.matches(&selection()));
        let mut changed = selection();
        changed.key_id = 9;
        assert!(!before.matches(&changed));
        let mut changed = selection();
        changed.card.id.push('2');
        assert!(!before.matches(&changed));
        let mut changed = selection();
        changed.user += 1;
        assert!(!before.matches(&changed));
        let mut changed = selection();
        changed.mode.attached = true;
        assert!(!before.matches(&changed));
        let mut changed = selection();
        changed.card.settings_config["auth"]["OPENAI_API_KEY"] = json!("rotated");
        assert!(!before.matches(&changed));
    }
}
