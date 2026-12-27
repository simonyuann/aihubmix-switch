//! Draft construction only. Persistence and native projection belong to CC.
use super::origin::{ORIGIN, V1};
use super::types::{normalize, string, Result};
use crate::provider::{
    ClaudeModelConfig, CodexModelConfig, GeminiModelConfig, Provider, UniversalProvider,
};
use serde_json::{json, Value};
pub fn build(input: &Value, base: &str, key: &str) -> Result<Value> {
    let app = string(input, "app");
    let model = string(input, "model");
    if model.trim().is_empty() || model.chars().any(char::is_control) {
        return Err("请选择有效模型".into());
    }
    let effort = string(input, "effort");
    if ![
        "", "none", "minimal", "low", "medium", "high", "xhigh", "max",
    ]
    .contains(&effort.as_str())
    {
        return Err("推理强度无效".into());
    }
    let base = normalize(base)?;
    let id = format!("aihubmix-{}", uuid::Uuid::new_v4());
    let mut universal = UniversalProvider::new(
        id.clone(),
        "AIHubMix".into(),
        "custom".into(),
        base.clone(),
        key.into(),
    );
    universal.apps.claude = true;
    universal.apps.codex = true;
    universal.apps.gemini = true;
    universal.models.claude = Some(ClaudeModelConfig {
        model: Some(model.clone()),
        ..Default::default()
    });
    universal.models.codex = Some(CodexModelConfig {
        model: Some(model.clone()),
        reasoning_effort: (!effort.is_empty()).then_some(effort),
    });
    universal.models.gemini = Some(GeminiModelConfig {
        model: Some(model.clone()),
    });
    let v1 = format!("{base}/v1");
    let mut p = match app.as_str() {
        "claude" => universal.to_claude_provider().unwrap(),
        "codex" => universal.to_codex_provider().unwrap(),
        "gemini" | "agy" => universal.to_gemini_provider().unwrap(),
        _ => {
            let settings = match app.as_str() {
                "grokbuild" => json!({}),
                "claude-desktop" => {
                    json!({"baseUrl":base,"apiKey":key,"mode":"proxy","apiFormat":"openai_responses","modelRoutes":[{"routeId":"claude-sonnet-5","upstreamModel":model,"supports1m":false}]})
                }
                "opencode" => {
                    json!({"npm":"@ai-sdk/openai","options":{"baseURL":v1,"apiKey":key},"models":{(model.clone()):{"name":model}}})
                }
                "mcode" | "dsh" => {
                    json!({"name":"AIHubMix","kind":"custom","enabled":true,"api":"openai-responses","options":{"baseURL":v1,"apiKey":key},"models":{(model.clone()):{"name":model}}})
                }
                "openclaw" | "pi" | "omp" => {
                    json!({"name":"AIHubMix","baseUrl":v1,"apiKey":key,"api":"openai-responses","models":[{"id":model,"name":model}]})
                }
                "hermes" => {
                    json!({"name":"AIHubMix","base_url":v1,"api_key":key,"api_mode":"codex_responses","models":[{"id":model}]})
                }
                "kimi" => {
                    json!({"provider":{"type":"openai_responses","base_url":v1,"api_key":key},"models":{(model.clone()):{"provider":id,"model":model,"max_context_size":128000}}})
                }

                _ => return Err("不支持的应用".into()),
            };
            Provider::with_id(id.clone(), "AIHubMix".into(), settings, Some(base.clone()))
        }
    };
    if app == "omp" {
        p.settings_config.as_object_mut().unwrap().remove("name");
    }
    if app == "grokbuild" {
        let config=toml::to_string(&json!({"models":{"default":"aihubmix"},"model":{"aihubmix":{"name":"AIHubMix","model":model,"base_url":v1,"api_key":key,"api_backend":"responses","context_window":128000}}})).map_err(|_|"无法生成 Grok 配置")?;
        p.settings_config = json!({"config":config});
    }
    if app == "claude-desktop" {
        p.settings_config = json!({"env":{"ANTHROPIC_BASE_URL":base,"ANTHROPIC_AUTH_TOKEN":key}});
        p.meta=Some(serde_json::from_value(json!({"claudeDesktopMode":"proxy","apiFormat":"openai_responses","claudeDesktopModelRoutes":{"claude-sonnet-5":{"model":model,"supports1m":false}}})).map_err(|_|"无法生成桌面模型映射")?);
    }
    p.id = id;
    p.website_url = Some(base);
    p.category = Some("custom".into());
    serde_json::to_value(p).map_err(|_| "无法生成供应商配置".into())
}
/// Platform brands can speak the same wire protocol. Keep their group IDs separate in tools.rs.
pub(super) fn protocol(platform: &str) -> &str {
    match platform {
        "" | "anthropic" | "gemini" | "antigravity" | "openai" | "grok" => platform,
        "openai_responses" => "openai",
        // sub2api exposes other provider families through its OpenAI-compatible Chat API.
        // Group names/platform brands must not become a client-side whitelist.
        _ => "openai_chat",
    }
}

/// Build all native model declarations automatically. The desktop never pins a user-selected model.
pub(super) const OPENAI_ORDER: [(&str, &str); 9] = [
    ("gpt-6.3-astra", "GPT-6.3 Astra"),
    ("gpt-6.2-astra", "GPT-6.2 Astra"),
    ("gpt-6.2-sol", "GPT-6.2 Sol"),
    ("gpt-6.1-terra", "GPT-6.1 Terra"),
    ("gpt-6.1-sol", "GPT-6.1 Sol"),
    ("gpt-6-astra", "GPT-6 Astra"),
    ("gpt-6-sol", "GPT-6 Sol"),
    ("gpt-6-luna", "GPT-6 Luna"),
    ("gpt-5.6-luna", "GPT-5.6 Luna"),
];
const HIDDEN: [&str; 4] = [
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-reserve",
    "codex-auto-review",
];

fn normalize_openai_rows(rows: &mut [Value], key: &str) {
    rows.sort_by_key(|row| {
        let id = row[key].as_str().unwrap_or_default();
        OPENAI_ORDER
            .iter()
            .position(|(slug, _)| *slug == id)
            .unwrap_or(OPENAI_ORDER.len() + usize::from(HIDDEN.contains(&id)))
    });
}

fn openai_display_name(id: &str) -> Option<&'static str> {
    OPENAI_ORDER
        .iter()
        .find_map(|(slug, name)| (*slug == id).then_some(*name))
}

pub(super) fn is_known_openai_model(id: &str) -> bool {
    openai_display_name(id).is_some() || HIDDEN.contains(&id)
}

pub(super) fn is_image_model(id: &str) -> bool {
    let id = id.rsplit('/').next().unwrap_or(id);
    id.starts_with("gpt-image-")
        || id.starts_with("grok-imagine-image")
        || matches!(id, "dall-e-2" | "dall-e-3")
}

// Both the saved catalog and Codex's projected menu use the same stable ordering.
fn display_rows(rows: &mut [Value], rules: &Value, key: &str, label: &str) {
    let Some(rules) = rules.as_array() else {
        return;
    };
    let mut order = std::collections::HashMap::new();
    for (index, rule) in rules.iter().take(200).enumerate() {
        let (Some(id), Some(name)) = (rule["id"].as_str(), rule["name"].as_str()) else {
            continue;
        };
        if !HIDDEN.contains(&id)
            && !name.trim().is_empty()
            && name.chars().count() <= 80
            && !name.chars().any(char::is_control)
        {
            order.entry(id).or_insert((index, name));
        }
    }
    rows.sort_by_key(|row| {
        order
            .get(row[key].as_str().unwrap_or_default())
            .map_or(usize::MAX, |v| v.0)
    });
    for row in rows {
        if let Some((_, name)) = row[key].as_str().and_then(|id| order.get(id)) {
            row[label] = json!(name);
        }
    }
}

pub(super) fn apply_model_display(settings: &mut Value, rules: &Value, previous: Option<&Value>) {
    // A missing field allows same-card recovery. An explicit empty list resets to defaults.
    let rules = rules
        .as_array()
        .or_else(|| previous?["aihubModelDisplay"].as_array());
    let Some(rows) = settings["modelCatalog"]["models"].as_array_mut() else {
        return;
    };
    let rules = rules
        .filter(|r| !r.is_empty() && r.len() <= 200)
        .map(|rules| {
            Value::Array(
                rules
                    .iter()
                    .filter(|r| rows.iter().any(|row| row["model"] == r["id"]))
                    .cloned()
                    .collect(),
            )
        });
    if let Some(rules) = &rules {
        display_rows(rows, rules, "model", "displayName");
    }
    normalize_openai_rows(rows, "model");
    if let Some(rules) = rules {
        settings["aihubModelDisplay"] = rules;
    }
}

pub(super) fn sync_openai_models(settings: &mut Value, listing: &Value) -> bool {
    let models: Vec<_> = super::service::parse_models(listing)
        .into_iter()
        .filter(|model| is_known_openai_model(&model.id))
        .collect();
    if models.is_empty() {
        return false;
    }
    let Some(saved) = settings["modelCatalog"]["models"].as_array() else {
        return false;
    };
    let previous = settings.clone();
    let existing: std::collections::HashMap<_, _> = saved
        .iter()
        .filter_map(|row| row["model"].as_str().map(|id| (id, row)))
        .collect();
    let rows: Vec<_> = models
        .iter()
        .map(|model| {
            let mut row = existing
                .get(model.id.as_str())
                .map(|row| (*row).clone())
                .unwrap_or_else(|| json!({}));
            if let (Some(target), Some(source)) = (
                row.as_object_mut(),
                codex_model_row(model, true).as_object(),
            ) {
                target.insert("model".into(), json!(model.id));
                for (key, value) in source {
                    target.insert(key.clone(), value.clone());
                }
            }
            row
        })
        .collect();
    settings["modelCatalog"]["models"] = json!(rows);
    apply_model_display(settings, &Value::Null, Some(&previous));
    *settings != previous
}

fn codex_model_row(model: &super::types::Model, openai_group: bool) -> Value {
    let display_name = if openai_group {
        openai_display_name(&model.id).unwrap_or(&model.name)
    } else {
        &model.name
    };
    let mut row = json!({"model":model.id,"displayName":display_name});
    if let Some(window) = model.context_window {
        row["contextWindow"] = json!(window);
    }
    if !model.reasoning_levels.is_empty() {
        row["reasoningLevels"] = json!(model.reasoning_levels);
    }
    if openai_group && model.id == "gpt-6.1-terra" {
        row["reasoningLevels"] = json!(["low", "medium", "high", "xhigh", "max", "ultra"]);
        row["defaultReasoningLevel"] = json!("medium");
    } else if let Some(level) = &model.default_reasoning_level {
        row["defaultReasoningLevel"] = json!(level);
    }
    if !model.input.is_empty() {
        row["inputModalities"] = json!(model.input);
    }
    row
}

/// Keep previously generated Codex menus consistent when an existing card is reused.
pub(crate) fn normalize_openai_chat_menu(catalog: &mut Value, settings: &Value) {
    let Some(rows) = catalog["models"].as_array_mut() else {
        return;
    };
    rows.retain(|r| !r["slug"].as_str().is_some_and(is_image_model));
    normalize_openai_rows(rows, "slug");
    let saved_names: std::collections::HashMap<_, _> = settings["modelCatalog"]["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["model"].as_str()?, row["displayName"].as_str()?)))
        .collect();
    let saved_ids: std::collections::HashSet<_> = settings["modelCatalog"]["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["model"].as_str())
        .collect();
    for row in rows.iter_mut() {
        let Some(id) = row["slug"].as_str().map(str::to_owned) else {
            continue;
        };
        if let Some(name) = saved_names.get(id.as_str()) {
            row["display_name"] = json!(name);
        }
    }
    display_rows(rows, &settings["aihubModelDisplay"], "slug", "display_name");
    normalize_openai_rows(rows, "slug");
    for (index, row) in rows.iter_mut().enumerate() {
        let Some(id) = row["slug"].as_str().map(str::to_owned) else {
            continue;
        };
        if let Some(name) = openai_display_name(&id) {
            // Desktop 26.1209 strips /^GPT-/ in both picker labels, then renders
            // with collapsed whitespace. One ordinary leading space preserves
            // the prefix in either UI mode. Keep it out of saved names and IDs.
            row["display_name"] = json!(format!(" {name}"));
        } else if let Some(name) = saved_names.get(id.as_str()) {
            row["display_name"] = json!(name);
        }
        if HIDDEN.contains(&id.as_str()) {
            row["visibility"] = json!("hide");
        } else if openai_display_name(&id).is_some() && saved_ids.contains(id.as_str()) {
            row["visibility"] = json!("list");
            row["supported_in_api"] = json!(true);
        } else {
            row["visibility"] = json!("hide");
            row["supported_in_api"] = json!(false);
        }
        row["priority"] = json!(1000 + index);
    }
}
pub fn catalog(
    app: &str,
    platform: &str,
    key: &str,
    models: &[super::types::Model],
    id: &str,
) -> Result<Provider> {
    let platform = protocol(platform);
    let first = models.first().ok_or("此服务没有可用模型")?;
    let mut p: Provider =
        serde_json::from_value(build(&json!({"app":app,"model":first.id}), ORIGIN, key)?)
            .map_err(|_| "无法生成配置")?;
    p.id = id.into();
    let api = match platform {
        "anthropic" => "anthropic-messages",
        "openai_chat" => "openai-completions",
        _ => "openai-responses",
    };
    let entries: Vec<Value> = models
        .iter()
        .map(|m| json!({"id":m.id,"name":m.name}))
        .collect();
    let declarations: serde_json::Map<String, Value> = models
        .iter()
        .map(|m| (m.id.clone(), json!({"name":m.name})))
        .collect();
    match app {
        "claude" | "gemini" | "agy" => {
            if let Some(env) = p.settings_config["env"].as_object_mut() {
                env.retain(|key, _| !key.contains("MODEL"));
            }
            if app == "claude" {
                p.meta.get_or_insert_with(Default::default).service_models = Some(
                    models
                        .iter()
                        .map(|m| crate::provider::ClaudeStackModel {
                            model: m.id.clone(),
                            display_name: Some(m.name.clone()),
                            one_m: m.context_window.is_some_and(|n| n >= 1_000_000),
                        })
                        .collect(),
                );
            }
            if app == "claude" && crate::aihubmix::claude_models::default_model(&p).is_none() {
                return Err("此分组没有可用于对话的模型".into());
            }
            if app == "claude" && platform != "anthropic" {
                let meta = p.meta.get_or_insert_with(Default::default);
                meta.api_format = Some(
                    if platform == "gemini" {
                        "gemini_native"
                    } else if platform == "openai_chat" {
                        "openai_chat"
                    } else {
                        "openai_responses"
                    }
                    .into(),
                );
            }
        }
        "codex" => {
            let config = p.settings_config["config"]
                .as_str()
                .ok_or("缺少 Codex 配置")?;
            let mut config: toml::Value =
                toml::from_str(config).map_err(|_| "无法读取 Codex 配置")?;
            let root = config.as_table_mut().ok_or("缺少 Codex 配置")?;
            root.remove("model");
            root.remove("model_reasoning_effort");
            let openai_group = platform == "openai";
            if openai_group {
                if models.iter().any(|m| m.id == "gpt-6.1-terra") {
                    root.insert("model".into(), toml::Value::String("gpt-6.1-terra".into()));
                    root.insert(
                        "model_reasoning_effort".into(),
                        toml::Value::String("medium".into()),
                    );
                }
                config["model_providers"]["custom"]["name"] = toml::Value::String("OpenAI".into());
            }
            if platform == "grok" {
                config["model_providers"]["custom"]["name"] = toml::Value::String("Grok".into());
                p.settings_config["aihubGrokMedia"] = json!({
                    "images": models.iter().filter(|m| m.id.starts_with("grok-imagine-image")).map(|m| &m.id).collect::<Vec<_>>(),
                    "videos": models.iter().filter(|m| m.id.starts_with("grok-imagine-video")).map(|m| &m.id).collect::<Vec<_>>()
                });
            }
            if platform == "anthropic" {
                config["model_providers"]["custom"]["base_url"] =
                    toml::Value::String(ORIGIN.into());
                p.meta.get_or_insert_with(Default::default).api_format = Some("anthropic".into());
            } else if platform == "openai_chat" {
                p.meta.get_or_insert_with(Default::default).api_format = Some("openai_chat".into());
            }
            p.settings_config["config"] =
                json!(toml::to_string(&config).map_err(|_| "无法生成 Codex 配置")?);
            // CC generates the agent's /model menu from this catalog, including protocol conversion routes.
            let menu_models: Vec<_> = models
                .iter()
                .filter(|m| !is_image_model(&m.id))
                .filter(|m| platform != "grok" || !m.id.starts_with("grok-imagine-"))
                .filter(|m| !openai_group || is_known_openai_model(&m.id))
                .collect();
            if !menu_models
                .iter()
                .any(|m| !openai_group || !HIDDEN.contains(&m.id.as_str()))
            {
                return Err("此分组没有可用于对话的模型".into());
            }
            p.settings_config["modelCatalog"] = json!({"models": menu_models.iter()
                .map(|model| codex_model_row(model, openai_group)).collect::<Vec<_>>()});
            if openai_group {
                normalize_openai_rows(
                    p.settings_config["modelCatalog"]["models"]
                        .as_array_mut()
                        .unwrap(),
                    "model",
                );
                p.settings_config["modelCatalog"]["hiddenModels"] = json!(HIDDEN);
            }
        }
        "claude-desktop" => {
            let meta = p.meta.get_or_insert_with(Default::default);
            meta.api_format = Some(
                match platform {
                    "anthropic" => "anthropic",
                    "gemini" => "gemini_native",
                    "openai_chat" => "openai_chat",
                    _ => "openai_responses",
                }
                .into(),
            );
            // Claude-safe native aliases remain selectable in Desktop; all declared upstream models are available as routes.
            meta.claude_desktop_model_routes = models
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    (
                        format!("claude-sonnet-service-{}", i + 1),
                        crate::provider::ClaudeDesktopModelRoute {
                            model: m.id.clone(),
                            label_override: Some(m.name.clone()),
                            supports_1m: Some(false),
                        },
                    )
                })
                .collect();
        }
        "opencode" | "mcode" | "dsh" => {
            p.settings_config["models"] = json!(declarations);
            if platform == "anthropic" {
                if app == "opencode" {
                    p.settings_config["npm"] = json!("@ai-sdk/anthropic");
                } else {
                    p.settings_config["api"] = json!(api);
                }
                p.settings_config["options"]["baseURL"] = json!(ORIGIN);
            } else if platform == "openai_chat" {
                if app == "opencode" {
                    p.settings_config["npm"] = json!("@ai-sdk/openai-compatible");
                } else {
                    p.settings_config["api"] = json!(api);
                }
            }
        }
        "pi" | "omp" | "openclaw" => {
            p.settings_config["models"] = json!(entries);
            p.settings_config["api"] = json!(api);
            if platform == "anthropic" {
                p.settings_config["baseUrl"] = json!(ORIGIN);
            }
        }
        "hermes" => {
            p.settings_config["models"] = json!(entries);
            if platform == "anthropic" {
                p.settings_config["api_mode"] = json!("anthropic_messages");
            } else if platform == "openai_chat" {
                p.settings_config["api_mode"] = json!("chat_completions");
            }
        }
        "kimi" => {
            p.settings_config["models"]=json!(models.iter().map(|m|(m.id.clone(),json!({"provider":id,"model":m.id,"max_context_size":m.context_window.unwrap_or(128000)}))).collect::<serde_json::Map<String,Value>>());
            if platform == "anthropic" {
                p.settings_config["provider"]["type"] = json!("anthropic");
                p.settings_config["provider"]["base_url"] = json!(ORIGIN);
            } else if platform == "openai_chat" {
                p.settings_config["provider"]["type"] = json!("openai");
            }
        }
        "grokbuild" => {
            p.settings_config["config"]=json!(toml::to_string(&json!({"models":{"default":first.id},"model":models.iter().map(|m|(m.id.clone(),json!({"name":m.name,"model":m.id,"base_url":V1,"api_key":key,"api_backend":"responses","context_window":m.context_window.unwrap_or(128000)}))).collect::<serde_json::Map<String,Value>>()})).map_err(|_|"无法生成 Grok 模型目录")?);
        }
        _ => {}
    }
    p.meta
        .get_or_insert_with(Default::default)
        .common_config_enabled = Some(false);
    Ok(p)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn models() -> Vec<super::super::types::Model> {
        vec!["first-model", "second-model"]
            .into_iter()
            .map(|id| super::super::types::Model {
                id: id.into(),
                name: id.into(),
                ..Default::default()
            })
            .collect()
    }
    #[test]
    fn refresh_keeps_only_known_openai_models_and_preserves_metadata() {
        let mut saved = json!({"modelCatalog":{"models":[
            {"model":"gpt-6.1-terra","contextWindow":256000},
            {"model":"custom","displayName":"My model"}
        ]},"aihubModelDisplay":[
            {"id":"gpt-6.3-astra","name":"Astra API label"}
        ]});
        let listing = json!({"data":[
            {"id":"gpt-image-2"}, {"id":"unrelated"}, {"id":"gpt-reserve"},
            {"id":"gpt-6.1-terra","display_name":"Terra upstream","context_window":64000},
            {"id":"gpt-6.3-astra","display_name":"Astra upstream","context_window":272000},
            {"id":"gpt-6-luna","display_name":"Luna upstream"}
        ]});
        assert!(sync_openai_models(&mut saved, &listing));
        let rows = saved["modelCatalog"]["models"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["displayName"], "Astra API label");
        assert_eq!(rows[0]["contextWindow"], 272000);
        assert_eq!(rows[1]["displayName"], "GPT-6.1 Terra");
        assert_eq!(rows[1]["contextWindow"], 64000);
        assert_eq!(rows[2]["model"], "gpt-6-luna");
        assert_eq!(rows[2]["displayName"], "GPT-6 Luna");
        assert_eq!(rows[3]["model"], "gpt-reserve");
        assert!(!rows.iter().any(|row| row["model"] == "gpt-image-2"));
        assert!(!rows.iter().any(|row| row["model"] == "unrelated"));
        assert!(!rows.iter().any(|row| row["model"] == "custom"));
        assert!(!rows.iter().any(|row| row["model"] == "gpt-6.1-sol"));
        let refreshed = saved.clone();
        assert!(!sync_openai_models(&mut saved, &listing));
        assert!(!sync_openai_models(&mut saved, &Value::Null));
        assert_eq!(saved, refreshed);
    }

    #[test]
    fn openai_display_preserves_requested_names_and_custom_model_labels() {
        let mut settings = json!({"modelCatalog":{"models":[
            {"model":"gpt-6.2-sol","displayName":"Sol","contextWindow":128000},
            {"model":"new","displayName":"New"},
            {"model":"gpt-6.2-astra","displayName":"Old"},
            {"model":"gpt-reserve","displayName":"Hidden"}
        ]}});
        let rules = json!([
            {"id":"gpt-reserve","name":"Forbidden"},
            {"id":"absent","name":"Not allowed"},
            {"id":"gpt-6.2-sol","name":"Sol+"},
            {"id":"new","name":"Custom"},
            {"id":"gpt-6.2-astra","name":"Astra"}
        ]);
        apply_model_display(&mut settings, &rules, None);
        let rows = &settings["modelCatalog"]["models"];
        assert_eq!(rows[0]["model"], "gpt-6.2-astra");
        assert_eq!(rows[0]["displayName"], "Astra");
        assert_eq!(rows[1]["displayName"], "Sol+");
        assert_eq!(rows[1]["contextWindow"], 128000);
        assert_eq!(rows[2]["model"], "new");
        assert_eq!(rows[2]["displayName"], "Custom");
        let mut menu = json!({"models":[
            {"slug":"new"},{"slug":"gpt-reserve"},{"slug":"gpt-6.2-sol"},
            {"slug":"gpt-image-2"},{"slug":"gpt-6.2-astra"}
        ]});
        normalize_openai_chat_menu(&mut menu, &settings);
        let first = menu.clone();
        normalize_openai_chat_menu(&mut menu, &settings);
        assert_eq!(menu, first);
        let rows = &menu["models"];
        assert_eq!(rows.as_array().unwrap().len(), 4);
        assert_eq!(rows[0]["slug"], "gpt-6.2-astra");
        assert_eq!(rows[0]["display_name"], " GPT-6.2 Astra");
        assert_eq!(rows[0]["priority"], 1000);
        assert_eq!(rows[1]["display_name"], " GPT-6.2 Sol");
        assert_eq!(rows[2]["slug"], "new");
        assert_eq!(rows[2]["display_name"], "Custom");
        assert_eq!(rows[2]["visibility"], "hide");
        assert_eq!(rows[2]["supported_in_api"], false);
        assert_eq!(rows[3]["visibility"], "hide");
    }

    #[test]
    fn missing_display_reuses_same_card_but_empty_display_resets() {
        let original = json!({"modelCatalog":{"models":[{"model":"a","displayName":"A"}]}});
        let previous =
            json!({"aihubModelDisplay":[{"id":"a","name":"Alias"},{"id":"gone","name":"Old"}]});
        let mut settings = original.clone();
        apply_model_display(&mut settings, &Value::Null, Some(&previous));
        assert_eq!(
            settings["modelCatalog"]["models"][0]["displayName"],
            "Alias"
        );
        assert_eq!(settings["aihubModelDisplay"].as_array().unwrap().len(), 1);
        let mut reset = original.clone();
        apply_model_display(&mut reset, &json!([]), Some(&settings));
        assert_eq!(reset, original);
        apply_model_display(&mut reset, &Value::Null, None);
        assert_eq!(reset, original);
    }

    #[test]
    fn openai_codex_menu_has_requested_defaults_and_order() {
        let ids = [
            "gpt-image-2",
            "gpt-image-2.5-flare",
            "gpt-image-2.5-sunburst",
            "gpt-5.6-luna",
            "gpt-6-sol",
            "gpt-6.1-terra",
            "gpt-6-astra",
            "gpt-5.6-terra",
            "gpt-6.1-sol",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "future-model",
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.3-astra",
            "gpt-reserve",
            "codex-auto-review",
        ];
        let models: Vec<_> = ids
            .iter()
            .map(|id| super::super::types::Model {
                id: (*id).into(),
                name: (*id).into(),
                ..Default::default()
            })
            .collect();
        let p = catalog(
            "codex",
            "openai",
            "fixture-key",
            &models,
            "aihubmix-codex-account-17-service-5",
        )
        .unwrap();
        let config: toml::Value =
            toml::from_str(p.settings_config["config"].as_str().unwrap()).unwrap();
        assert_eq!(config["model"].as_str(), Some("gpt-6.1-terra"));
        assert_eq!(config["model_reasoning_effort"].as_str(), Some("medium"));
        assert_eq!(
            config["model_providers"]["custom"]["name"].as_str(),
            Some("OpenAI")
        );
        let rows = p.settings_config["modelCatalog"]["models"]
            .as_array()
            .unwrap();
        let actual: Vec<_> = rows.iter().map(|m| m["model"].as_str().unwrap()).collect();
        assert_eq!(
            actual,
            [
                "gpt-6.3-astra",
                "gpt-6.2-astra",
                "gpt-6.2-sol",
                "gpt-6.1-terra",
                "gpt-6.1-sol",
                "gpt-6-astra",
                "gpt-6-sol",
                "gpt-6-luna",
                "gpt-5.6-luna",
                "gpt-5.6-terra",
                "gpt-5.6-sol",
                "gpt-reserve",
                "codex-auto-review",
            ]
        );
        let names: Vec<_> = rows[..9]
            .iter()
            .map(|row| row["displayName"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "GPT-6.3 Astra",
                "GPT-6.2 Astra",
                "GPT-6.2 Sol",
                "GPT-6.1 Terra",
                "GPT-6.1 Sol",
                "GPT-6 Astra",
                "GPT-6 Sol",
                "GPT-6 Luna",
                "GPT-5.6 Luna",
            ]
        );
        assert_eq!(rows[3]["defaultReasoningLevel"], "medium");
        assert_eq!(rows[3]["displayName"], "GPT-6.1 Terra");
        let native = crate::codex_config::plan_codex_model_catalog(
            &p.settings_config,
            p.settings_config["config"].as_str().unwrap(),
            crate::codex_config::CodexCatalogToolProfile::NativeResponses,
        )
        .unwrap()
        .catalog
        .unwrap();
        let native_rows = native["models"].as_array().unwrap();
        for (index, row) in native_rows.iter().enumerate() {
            assert_eq!(row["slug"], rows[index]["model"]);
            assert_eq!(row["display_name"], rows[index]["displayName"]);
            assert_eq!(row["priority"], json!(1000 + index));
            assert_eq!(row["visibility"], if index >= 9 { "hide" } else { "list" });
        }
        assert_eq!(native_rows[3]["default_reasoning_level"], "medium");
        assert!(crate::aihubmix::native_imagegen::supported(&p));
        let other = catalog("codex", "deepseek", "fixture-key", &models, "aihubmix-test").unwrap();
        assert_eq!(
            other.settings_config["modelCatalog"]["models"][0]["model"],
            "gpt-5.6-luna"
        );
        let missing = catalog(
            "codex",
            "openai",
            "fixture-key",
            &models[3..4],
            "aihubmix-test",
        )
        .unwrap();
        let config: toml::Value =
            toml::from_str(missing.settings_config["config"].as_str().unwrap()).unwrap();
        assert!(config.get("model").is_none());
        assert_eq!(
            missing.settings_config["modelCatalog"]["models"],
            json!([
                {"model":"gpt-5.6-luna","displayName":"GPT-5.6 Luna"}
            ])
        );
        assert!(catalog(
            "codex",
            "openai",
            "fixture-key",
            &models[..3],
            "aihubmix-test"
        )
        .is_err());
    }

    #[test]
    fn saved_openai_menu_uses_requested_order_and_preserves_capabilities() {
        let models = [
            ("gpt-6.3-astra", "GPT-6.3 Astra"),
            ("gpt-6.2-astra", "GPT-6.2 Astra"),
            ("gpt-6.2-sol", "GPT-6.2 Sol"),
            ("gpt-6.1-terra", "GPT-6.1 Terra"),
            ("gpt-6.1-sol", "GPT-6.1 Sol"),
            ("gpt-6-astra", "GPT-6 Astra"),
            ("gpt-6-sol", "GPT-6 Sol"),
            ("gpt-6-luna", "GPT-6 Luna"),
            ("gpt-5.6-luna", "GPT-5.6 Luna"),
        ];
        let mut rows: Vec<_> = models
            .iter()
            .rev()
            .map(|(id, _)| {
                json!({
                    "slug": id,
                    "display_name": "Old name",
                    "visibility": "list",
                    "priority": 1,
                    "context_window": 128000,
                    "input_modalities": ["image", "text"],
                    "tools": ["image_generation"]
                })
            })
            .collect();
        rows.extend([
            json!({"slug":"gpt-5.6-sol","visibility":"list"}),
            json!({"slug":"gpt-5.6-terra","visibility":"list"}),
            json!({"slug":"gpt-reserve","visibility":"list"}),
            json!({"slug":"codex-auto-review","visibility":"list"}),
            json!({"slug":"gpt-image-2"}),
        ]);
        let previous = json!({"aihubModelDisplay": models.iter().rev().map(|(id, _)| {
            json!({"id":id,"name":"Old alias"})
        }).collect::<Vec<_>>()});
        let mut settings = json!({"modelCatalog":{"models": rows.iter().map(|row| {
            json!({"model":row["slug"],"displayName":row["display_name"]})
        }).collect::<Vec<_>>()}});
        apply_model_display(&mut settings, &Value::Null, Some(&previous));
        for (index, (id, _)) in models.iter().enumerate() {
            assert_eq!(settings["modelCatalog"]["models"][index]["model"], *id);
            assert_eq!(
                settings["modelCatalog"]["models"][index]["displayName"],
                "Old alias"
            );
        }
        let mut menu = json!({"models":rows});
        normalize_openai_chat_menu(&mut menu, &settings);
        let normalized = menu.clone();
        normalize_openai_chat_menu(&mut menu, &settings);
        assert_eq!(menu, normalized);
        let rows = menu["models"].as_array().unwrap();
        assert_eq!(rows.len(), 13);
        for (index, (id, name)) in models.iter().enumerate() {
            assert_eq!(rows[index]["slug"], *id);
            let label = rows[index]["display_name"].as_str().unwrap();
            assert_eq!(label, format!(" {name}"));
            // Both full and compact picker paths must render the subscription label.
            assert_eq!(label.trim(), *name);
            assert_eq!(label.strip_prefix("GPT-").unwrap_or(label).trim(), *name);
            assert_eq!(rows[index]["visibility"], "list");
            assert_eq!(rows[index]["priority"], 1000 + index);
            assert_eq!(rows[index]["context_window"], 128000);
            assert_eq!(rows[index]["input_modalities"], json!(["image", "text"]));
            assert_eq!(rows[index]["tools"], json!(["image_generation"]));
        }
        assert!(rows[9..].iter().all(|row| row["visibility"] == "hide"));
        let hidden: Vec<_> = HIDDEN
            .iter()
            .map(|id| super::super::types::Model {
                id: (*id).into(),
                name: (*id).into(),
                ..Default::default()
            })
            .collect();
        assert!(catalog("codex", "openai", "fixture-key", &hidden, "fixture").is_err());
    }
    #[test]
    fn codex_gemini_and_antigravity_keep_the_relay_responses_route_and_model() {
        let model = super::super::types::Model {
            id: "gemini-3.5-flash".into(),
            name: "Gemini 3.5 Flash".into(),
            ..Default::default()
        };
        for platform in ["antigravity", "gemini"] {
            let provider = catalog(
                "codex",
                platform,
                "fixture-key",
                std::slice::from_ref(&model),
                "fixture",
            )
            .expect("Gemini model should use the native Codex provider configuration");
            let config: toml::Value =
                toml::from_str(provider.settings_config["config"].as_str().unwrap()).unwrap();
            let route = &config["model_providers"]["custom"];
            assert_eq!(
                route["base_url"].as_str(),
                Some("https://csmy.fun/v1"),
                "{platform}"
            );
            assert_eq!(route["wire_api"].as_str(), Some("responses"), "{platform}");
            assert_eq!(
                provider.settings_config["modelCatalog"]["models"][0]["model"], "gemini-3.5-flash",
                "{platform}"
            );
        }
    }

    #[test]
    fn codex_openai_group_projects_to_platform_api_key_mode() {
        use crate::live::project::codex::{CodexProjection, Route, RouteAuth, RowInput};

        let available = [super::super::types::Model {
            id: "gpt-6.1-terra".into(),
            name: "GPT-6.1 Terra".into(),
            input: vec!["text".into(), "image".into()],
            ..Default::default()
        }];
        let mut provider = catalog(
            "codex",
            "openai",
            "fixture-platform-key",
            &available,
            "aihubmix-codex-account-17-service-5",
        )
        .unwrap();
        provider.name = "AIHubMix · OpenAI".into();
        assert!(crate::aihubmix::native_imagegen::supported(&provider));
        let projection = CodexProjection::of(&RowInput {
            settings: &provider.settings_config,
            official: false,
            proxy_injected_oauth: false,
        })
        .unwrap();
        let Route::Custom {
            mut table,
            auth: RouteAuth::Bearer,
            ..
        } = projection.route
        else {
            panic!("platform provider must use bearer authentication");
        };
        assert!(crate::aihubmix::native_imagegen::mark(&mut table));
        assert_eq!(table["base_url"].as_str(), Some("https://csmy.fun/v1"));
        assert_eq!(table["wire_api"].as_str(), Some("responses"));
        assert_eq!(table["requires_openai_auth"].as_bool(), Some(false));
        assert_eq!(
            table["experimental_bearer_token"].as_str(),
            Some("fixture-platform-key")
        );
        assert_eq!(
            table["http_headers"]["x-openai-actor-authorization"].as_str(),
            Some("local-image-extension")
        );
    }
    #[test]
    fn cli_catalogs_leave_model_selection_to_agents() {
        // Unknown IDs alone cannot create a usable AIHub OpenAI group.
        assert!(catalog("codex", "openai", "fixture-key", &models(), "aihubmix-test").is_err());
        for app in ["claude", "codex", "gemini", "agy"] {
            let mut available = models();
            if app == "codex" {
                // Neither model is the preferred default, so leave the choice to Codex.
                available[0].id = "gpt-6.2-astra".into();
                available[1].id = "gpt-6.2-sol".into();
            }
            let p = catalog(
                app,
                if app == "gemini" || app == "agy" {
                    "gemini"
                } else {
                    "openai"
                },
                "fixture-key",
                &available,
                "aihubmix-test",
            )
            .unwrap();
            if app == "codex" {
                let config: toml::Value =
                    toml::from_str(p.settings_config["config"].as_str().unwrap()).unwrap();
                assert!(config.get("model").is_none());
                assert!(config.get("model_reasoning_effort").is_none());
                assert_eq!(
                    p.settings_config["modelCatalog"]["models"]
                        .as_array()
                        .unwrap()
                        .len(),
                    2
                );
                crate::codex_config::validate_config_toml(
                    p.settings_config["config"].as_str().unwrap(),
                )
                .unwrap();
            } else {
                if app == "claude" {
                    let published = crate::aihubmix::claude_models::models(&p);
                    assert_eq!(published.len(), 2);
                    assert!(published.iter().any(|model| model.model == "second-model"));
                }
                assert!(
                    p.settings_config["env"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .all(|k| !k.contains("MODEL")),
                    "{app}"
                );
            }
        }
    }
    #[test]
    fn service_origin_custom_drafts_keep_their_host_port_and_path() {
        for (raw, base, v1) in [
            ("", "https://csmy.fun", "https://csmy.fun/v1"),
            (
                " http://127.0.0.1:3456/custom/v1/?test#part ",
                "http://127.0.0.1:3456/custom",
                "http://127.0.0.1:3456/custom/v1",
            ),
            (
                "other.example:8443/gateway",
                "https://other.example:8443/gateway",
                "https://other.example:8443/gateway/v1",
            ),
        ] {
            let input = json!({"app":"opencode","model":"fixture-model"});
            let p: Provider =
                serde_json::from_value(build(&input, raw, "fixture-key").unwrap()).unwrap();
            assert_eq!(p.website_url.as_deref(), Some(base));
            assert_eq!(p.settings_config["options"]["baseURL"], v1);
        }
    }

    #[test]
    fn anthropic_uses_cc_native_base_url_conventions() {
        for app in [
            "codex", "opencode", "mcode", "dsh", "pi", "omp", "openclaw", "kimi",
        ] {
            let p = catalog(app, "anthropic", "fixture-key", &models(), "aihubmix-test").unwrap();
            let base = match app {
                "codex" => {
                    let v: toml::Value =
                        toml::from_str(p.settings_config["config"].as_str().unwrap()).unwrap();
                    v["model_providers"]["custom"]["base_url"]
                        .as_str()
                        .unwrap()
                        .to_string()
                }
                "opencode" | "mcode" | "dsh" => p.settings_config["options"]["baseURL"]
                    .as_str()
                    .unwrap()
                    .into(),
                "kimi" => p.settings_config["provider"]["base_url"]
                    .as_str()
                    .unwrap()
                    .into(),
                _ => p.settings_config["baseUrl"].as_str().unwrap().into(),
            };
            assert_eq!(base, "https://csmy.fun", "{app}");
        }
    }
    #[test]
    fn native_model_catalogs_include_all_models_and_pass_cc_validation() {
        for app in [
            "claude-desktop",
            "opencode",
            "mcode",
            "dsh",
            "pi",
            "omp",
            "openclaw",
            "hermes",
            "kimi",
            "grokbuild",
        ] {
            for platform in ["openai", "anthropic", "deepseek", "glm"] {
                if (platform == "anthropic" && app == "hermes")
                    || (platform != "openai" && app == "grokbuild")
                {
                    continue;
                }
                let p = catalog(app, platform, "fixture-key", &models(), "aihubmix-test").unwrap();
                let config = &p.settings_config;
                match app {
                    "claude-desktop" => {
                        crate::claude_desktop_config::validate_provider(&p).unwrap();
                        let routes = crate::claude_desktop_config::proxy_model_routes(&p).unwrap();
                        assert_eq!(routes.len(), 2);
                        assert!(routes.iter().any(|r| r.upstream_model == "second-model"));
                    }
                    "opencode" => {
                        crate::opencode_config::provider_fragment(&p.id, config, None).unwrap();
                    }
                    "mcode" => crate::mcode_config::validate_provider(&p.id, config).unwrap(),
                    "dsh" => crate::dsh_config::validate_provider(&p.id, config).unwrap(),
                    "pi" => crate::pi_config::validate_provider_node(&p.id, config).unwrap(),
                    "omp" => crate::omp_config::validate_provider(&p.id, config).unwrap(),
                    "kimi" => crate::kimi_config::validate_provider(&p.id, config).unwrap(),
                    "grokbuild" => {
                        crate::grok_config::validate_config_toml(config["config"].as_str().unwrap())
                            .unwrap()
                    }
                    _ => {}
                }
                let value = serde_json::to_string(&p).unwrap();
                assert!(
                    value.contains("first-model") && value.contains("second-model"),
                    "{app} {platform}"
                );
            }
        }
    }
    #[test]
    fn grok_uses_responses_and_keeps_media_out_of_chat_menu() {
        let mut available = models();
        available[0].id = "grok-4.7".into();
        available[1].id = "grok-imagine-image".into();
        let mut video = available[1].clone();
        video.id = "grok-imagine-video".into();
        available.push(video);
        let provider = catalog(
            "codex",
            "grok",
            "fixture-key",
            &available,
            "aihubmix-codex-account-1-service-16",
        )
        .unwrap();
        assert_ne!(
            provider.meta.as_ref().and_then(|m| m.api_format.as_deref()),
            Some("openai_chat")
        );
        let config: toml::Value =
            toml::from_str(provider.settings_config["config"].as_str().unwrap()).unwrap();
        assert_eq!(
            config["model_providers"]["custom"]["name"].as_str(),
            Some("Grok")
        );
        assert_eq!(
            config["model_providers"]["custom"]["wire_api"].as_str(),
            Some("responses")
        );
        let menu = provider.settings_config["modelCatalog"]["models"]
            .as_array()
            .unwrap();
        assert_eq!(menu.len(), 1);
        assert_eq!(menu[0]["model"], "grok-4.7");
        assert_eq!(
            provider.settings_config["aihubGrokMedia"]["images"],
            json!(["grok-imagine-image"])
        );
        assert_eq!(
            provider.settings_config["aihubGrokMedia"]["videos"],
            json!(["grok-imagine-video"])
        );
        assert!(!crate::aihubmix::native_imagegen::supported(&provider));
        assert!(catalog("codex", "grok", "fixture-key", &available[1..], "test").is_err());
    }

    #[test]
    fn brand_named_groups_use_cc_chat_completions_adapters() {
        for platform in ["deepseek", "glm", "zhipu"] {
            let pi = catalog("pi", platform, "fixture-key", &models(), "aihubmix-test").unwrap();
            assert_eq!(pi.settings_config["api"], "openai-completions");
            assert_eq!(pi.settings_config["baseUrl"], "https://csmy.fun/v1");
            let codex =
                catalog("codex", platform, "fixture-key", &models(), "aihubmix-test").unwrap();
            assert_eq!(
                codex.meta.unwrap().api_format.as_deref(),
                Some("openai_chat")
            );
            let config: toml::Value =
                toml::from_str(codex.settings_config["config"].as_str().unwrap()).unwrap();
            assert!(config.get("model").is_none());
            let claude = catalog(
                "claude",
                platform,
                "fixture-key",
                &models(),
                "aihubmix-test",
            )
            .unwrap();
            assert_eq!(
                claude.meta.unwrap().api_format.as_deref(),
                Some("openai_chat")
            );
            let hermes = catalog(
                "hermes",
                platform,
                "fixture-key",
                &models(),
                "aihubmix-test",
            )
            .unwrap();
            assert_eq!(hermes.settings_config["api_mode"], "chat_completions");
        }
    }
    #[test]
    fn drafts_for_all_apps_preserve_custom_origin() {
        for app in super::super::types::AGENTS {
            let p = build(
                &json!({"app":app,"model":"gpt-test","effort":"medium"}),
                "https://relay.example/prefix",
                "fixture-key",
            )
            .unwrap();
            let provider: Provider = serde_json::from_value(p.clone()).unwrap();
            let config = &provider.settings_config;
            match app {
                "codex" => {
                    crate::codex_config::validate_config_toml(config["config"].as_str().unwrap())
                        .unwrap()
                }
                "grokbuild" => {
                    crate::grok_config::validate_config_toml(config["config"].as_str().unwrap())
                        .unwrap();
                    assert_eq!(
                        crate::grok_config::extract_credentials(config["config"].as_str().unwrap())
                            .unwrap()
                            .1,
                        "fixture-key"
                    );
                }
                "gemini" | "agy" => crate::gemini_config::validate_gemini_settings(config).unwrap(),
                "claude-desktop" => {
                    crate::claude_desktop_config::validate_provider(&provider).unwrap()
                }
                "mcode" => crate::mcode_config::validate_provider(&provider.id, config).unwrap(),
                "kimi" => crate::kimi_config::validate_provider(&provider.id, config).unwrap(),
                "omp" => crate::omp_config::validate_provider(&provider.id, config).unwrap(),
                "pi" => crate::pi_config::validate_provider_node(&provider.id, config).unwrap(),
                "opencode" => {
                    crate::opencode_config::provider_fragment(&provider.id, config, None).unwrap();
                }
                _ => {}
            }
            assert!(p["settingsConfig"]
                .to_string()
                .contains("https://relay.example/prefix"));
            assert!(p["settingsConfig"].to_string().contains("fixture-key"));
        }
    }
}
