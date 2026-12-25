//! Installable OpenAI plugins with metadata pinned by the release.
use super::{mirror, Index, IndexPlugin, PublicPlugin};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::LazyLock};

pub(super) const REPO: &str = "openai/plugins";
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut catalog: Catalog = serde_json::from_str(include_str!(
        "../../../resources/openai-plugin-catalog.json"
    ))
    .expect("checked-in official plugin catalog");
    let extra: Vec<Entry> = serde_json::from_str(include_str!(
        "../../../resources/github-plugin-catalog.json"
    ))
    .expect("checked-in pinned GitHub plugins");
    for entry in extra {
        if !catalog
            .plugins
            .iter()
            .any(|plugin| plugin.name == entry.name)
        {
            catalog.plugins.push(entry);
        }
    }
    catalog
});

static HOSTED: LazyLock<Vec<HostedEntry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../resources/openai-hosted-plugins.json"
    ))
    .expect("checked-in official category metadata")
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostedEntry {
    name: String,
    display_name: String,
    categories: Vec<String>,
}

#[derive(Deserialize)]
struct Catalog {
    revision: String,
    plugins: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    name: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    tree: String,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    requires_auth: bool,
    api: bool,
    git_source: Option<Value>,
    policy: Value,
    category: String,
}

impl Entry {
    fn indexed(&self) -> IndexPlugin {
        IndexPlugin {
            name: self.name.clone(),
            display_name: self.display_name.clone(),
            description: self.description.clone(),
            path: self.path.clone(),
            tree: self.tree.clone(),
            bytes: self.bytes,
            version: self.version.clone(),
            license: self.license.clone(),
            requires_auth: self.requires_auth,
            author: self.author.clone(),
            tags: vec![],
            skills: 0,
        }
    }
    fn installable(&self) -> bool {
        self.api && (!self.path.is_empty() || self.git_source.is_some())
    }
}

pub(super) fn extend_list(items: &mut Vec<PublicPlugin>, installed: Option<&HashSet<String>>) {
    items.retain(|item| !chatgpt_only(&item.name));
    for entry in CATALOG.plugins.iter().filter(|entry| entry.installable()) {
        let item = if let Some(item) = items.iter_mut().find(|item| item.name == entry.name) {
            item
        } else {
            let mut item = entry.indexed().public(installed);
            item.tags.push(entry.category.clone());
            items.push(item);
            items.last_mut().expect("just appended")
        };
        item.categories.push(entry.category.clone());
    }
    for entry in HOSTED.iter() {
        if let Some(item) = items.iter_mut().find(|item| item.name == entry.name) {
            if item.display_name.is_empty() || item.display_name == item.name {
                item.display_name = entry.display_name.clone();
            }
            item.categories.extend(entry.categories.iter().cloned());
        }
    }
    for item in items.iter_mut().filter(|item| item.categories.is_empty()) {
        item.categories.clone_from(&item.tags);
    }
}

pub(super) fn chatgpt_only(name: &str) -> bool {
    CATALOG
        .plugins
        .iter()
        .any(|entry| entry.name == name && !entry.api)
}

pub(super) fn provides(name: &str) -> bool {
    CATALOG
        .plugins
        .iter()
        .any(|entry| entry.name == name && entry.installable())
}

pub(super) fn add_sources(manifest: &mut Value) -> Result<bool, String> {
    let items = manifest["plugins"].as_array_mut().ok_or("插件目录无效")?;
    let original_len = items.len();
    items.retain(|item| !item["name"].as_str().is_some_and(chatgpt_only));
    let mut changed = items.len() != original_len;
    for entry in CATALOG.plugins.iter().filter(|entry| entry.installable()) {
        let existing = items.iter_mut().find(|p| p["name"] == entry.name);
        if let Some(item) = existing {
            // Old releases sometimes registered a connector stub before a package.
            if item["source"]["path"]
                .as_str()
                .is_some_and(|path| path.starts_with("./provider-connections-"))
            {
                item["source"] = entry.source();
                changed = true;
            }
            continue;
        }
        items.push(json!({"name":entry.name,"source":entry.source(),
            "policy":entry.policy,"category":entry.category}));
        changed = true;
    }
    Ok(changed)
}

impl Entry {
    fn source(&self) -> Value {
        self.git_source.clone().unwrap_or_else(|| {
            super::native_package_source(&self.name, &CATALOG.revision, "openai")
        })
    }
}

pub(super) fn source_is_pinned_git(manifest: &Value, name: &str) -> bool {
    let Some(source) = CATALOG
        .plugins
        .iter()
        .find(|entry| entry.name == name)
        .and_then(|entry| entry.git_source.as_ref())
    else {
        return false;
    };
    manifest["plugins"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item["name"] == name && &item["source"] == source)
    })
}

pub(super) async fn selected(name: &str) -> Result<mirror::Snapshot, String> {
    let plugin = CATALOG
        .plugins
        .iter()
        .find(|entry| entry.name == name && entry.api && !entry.path.is_empty())
        .ok_or("插件不在可安装目录中")?
        .indexed();
    let index = Index {
        schema_version: 1,
        repository: REPO.into(),
        revision: CATALOG.revision.clone(),
        plugins: vec![plugin],
    };
    mirror::selected(&index, &index.plugins[0]).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merges_installable_plugins_without_replacing_existing_packages() {
        let mut manifest = json!({"plugins":[
            {"name":"figma","source":{"source":"local","path":"./original"}},
            {"name":"canva","source":{"source":"local","path":"./provider-connections-old/canva"}},
            {"name":"gmail"}
        ]});
        assert!(add_sources(&mut manifest).unwrap());
        assert!(!add_sources(&mut manifest).unwrap());
        assert!(provides("aws-core"));
        assert!(source_is_pinned_git(&manifest, "aws-core"));
        assert_eq!(manifest["plugins"][0]["source"]["path"], "./original");
        let item = manifest["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "canva")
            .unwrap();
        assert_eq!(item["source"]["source"], "npm");
        assert!(item["source"]["registry"]
            .as_str()
            .unwrap()
            .contains("/openai/npm-v1/"));
        assert!(manifest["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["name"] != "gmail"));
    }

    #[tokio::test]
    #[ignore = "downloads one plugin from the live download station"]
    async fn prepares_and_reuses_one_official_plugin() {
        let root = tempfile::tempdir().unwrap();
        let snapshot = selected("canva").await.unwrap();
        let (path, created) = mirror::prepare(root.path(), &snapshot, None).await.unwrap();
        assert!(created);
        assert!(path.join("canva/.codex-plugin/plugin.json").is_file());
        assert!(!path.join("figma").exists());
        assert_eq!(
            mirror::prepare(root.path(), &snapshot, None).await.unwrap(),
            (path, false)
        );
    }
    #[test]
    fn official_catalog_keeps_native_policy_and_deduplicates() {
        let mut manifest = json!({"plugins":[{"name":"figma"},{"name":"community-only"}]});
        add_sources(&mut manifest).unwrap();
        add_sources(&mut manifest).unwrap();
        let items = manifest["plugins"].as_array().unwrap();
        assert_eq!(items.iter().filter(|p| p["name"] == "figma").count(), 1);
        assert!(items
            .iter()
            .any(|p| p["name"] == "canva" && p["policy"]["authentication"] == "ON_INSTALL"));
        assert!(items.iter().any(|p| p["name"] == "community-only"));
        let mut public_items = Vec::new();
        extend_list(&mut public_items, None);
        assert!(public_items.iter().any(|p| p.name == "canva"));
        assert!(public_items
            .iter()
            .all(|p| p.name != "icloud-calendar" && p.name != "gmail"));
    }
}
