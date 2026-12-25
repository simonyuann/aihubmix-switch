//! Executable rules for ownership boundaries repaired in this repository.
//! Follow module declarations across platforms. Inspect explicit paths, not
//! macro expansions, compiler name resolution or runtime callbacks.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use syn::{
    visit::{self, Visit},
    Attribute, Item, Meta, UseTree,
};

fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().segments.last().is_some_and(|s| s.ident == "test") {
            return true;
        }
        if !a.path().is_ident("cfg") {
            return false;
        }
        match a.parse_args::<Meta>() {
            Ok(Meta::Path(p)) => p.is_ident("test"),
            Ok(Meta::List(l)) if l.path.is_ident("all") => l
                .parse_args_with(
                    syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
                )
                .is_ok_and(|parts| parts.iter().any(|m| m.path().is_ident("test"))),
            _ => false,
        }
    })
}

#[derive(Default)]
struct References {
    module: Vec<String>,
    paths: BTreeSet<String>,
    children: Vec<(Vec<String>, Option<String>)>,
}

impl References {
    fn record(&mut self, parts: Vec<String>) {
        let Some(first) = parts.first() else { return };
        let mut absolute = match first.as_str() {
            "crate" => vec![],
            "self" | "super" => self.module.clone(),
            "tauri" => {
                self.paths.insert(parts.join("::"));
                return;
            }
            _ => return,
        };
        for part in parts {
            match part.as_str() {
                "super" => {
                    absolute.pop();
                }
                "self" | "crate" => {}
                _ => absolute.push(part),
            }
        }
        if !absolute.is_empty() {
            self.paths.insert(absolute.join("::"));
        }
    }

    fn import(&mut self, mut prefix: Vec<String>, tree: &UseTree) {
        match tree {
            UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                return self.import(prefix, &p.tree);
            }
            UseTree::Group(group) => {
                for path in &group.items {
                    self.import(prefix.clone(), path);
                }
                return;
            }
            UseTree::Name(name) => prefix.push(name.ident.to_string()),
            UseTree::Rename(rename) => prefix.push(rename.ident.to_string()),
            UseTree::Glob(_) => {}
        }
        self.record(prefix);
    }
}

impl<'a> Visit<'a> for References {
    fn visit_item(&mut self, item: &'a Item) {
        let attrs = match item {
            Item::Fn(i) => &i.attrs,
            Item::Mod(i) => &i.attrs,
            Item::Impl(i) => &i.attrs,
            Item::Use(i) => &i.attrs,
            _ => return visit::visit_item(self, item),
        };
        if !test_only(attrs) {
            visit::visit_item(self, item);
        }
    }

    fn visit_item_mod(&mut self, item: &'a syn::ItemMod) {
        self.module.push(item.ident.to_string());
        if item.content.is_some() {
            visit::visit_item_mod(self, item);
        } else {
            let path = item
                .attrs
                .iter()
                .find(|a| a.path().is_ident("path"))
                .map(|a| {
                    let syn::Expr::Lit(lit) = &a.meta.require_name_value().unwrap().value else {
                        panic!("expected a file path")
                    };
                    let syn::Lit::Str(s) = &lit.lit else {
                        panic!("expected a string")
                    };
                    s.value()
                });
            self.children.push((self.module.clone(), path));
        }
        self.module.pop();
    }

    fn visit_item_use(&mut self, item: &'a syn::ItemUse) {
        self.import(vec![], &item.tree);
    }

    // pub(super) and a receiver such as self.0 are not dependencies.
    fn visit_visibility(&mut self, _: &'a syn::Visibility) {}

    fn visit_path(&mut self, path: &'a syn::Path) {
        if path.segments.len() > 1 {
            self.record(path.segments.iter().map(|s| s.ident.to_string()).collect());
        }
        visit::visit_path(self, path);
    }
}

type Inventory = BTreeMap<String, (String, BTreeSet<String>)>;

fn inventory(root: &Path) -> Inventory {
    let mut files = BTreeMap::new();
    let mut pending = vec![(Vec::<String>::new(), root.join("lib.rs"))];
    while let Some((module, file)) = pending.pop() {
        let source =
            fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let ast = syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let mut refs = References {
            module,
            ..Default::default()
        };
        refs.visit_file(&ast);
        let parent = file.parent().unwrap();
        let mut child_dir = parent.to_owned();
        if !refs.module.is_empty() && !file.ends_with("mod.rs") {
            child_dir.push(file.file_stem().unwrap());
        }
        for (child, path) in refs.children {
            let target = if let Some(path) = path {
                parent.join(path)
            } else {
                let base = child_dir.join(child[refs.module.len()..].iter().collect::<PathBuf>());
                if base.with_extension("rs").is_file() {
                    base.with_extension("rs")
                } else {
                    base.join("mod.rs")
                }
            };
            pending.push((child, target));
        }
        let name = if refs.module.is_empty() {
            "lib".to_owned()
        } else {
            refs.module.join("::")
        };
        let path = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        assert!(
            files.insert(name.clone(), (path, refs.paths)).is_none(),
            "duplicate module {name}"
        );
    }
    files
}

fn within(path: &str, owner: &str) -> bool {
    path == owner
        || path
            .strip_prefix(owner)
            .is_some_and(|s| s.starts_with("::"))
}

fn reversed_dependencies(files: &Inventory, owner: &str, forbidden: &[&str]) -> Vec<String> {
    assert!(files.contains_key(owner), "update the rule for {owner}");
    let mut violations = Vec::new();
    for (module, (_, paths)) in files.iter().filter(|(m, _)| within(m, owner)) {
        for path in paths {
            if !forbidden.iter().any(|target| within(path, target)) {
                continue;
            }
            // Only the tool handlers depend on the desktop framework. Account
            // synchronization shares state without invoking command handlers.
            if (within(module, "tooling::ipc") && within(path, "tauri"))
                || (owner == "commands::official_cards_sync"
                    && within(path, "commands::account_state"))
            {
                continue;
            }
            violations.push(format!("{module} -> {path}"));
        }
    }
    violations
}

#[test]
fn native_ownership() {
    let files = inventory(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    if let Some(dir) = std::env::var_os("AIHUB_ARCH_REPORT_DIR") {
        fs::write(
            PathBuf::from(dir).join("native.json"),
            serde_json::to_vec(&files).unwrap(),
        )
        .unwrap();
    }
    let mut violations = Vec::new();
    for (owner, forbidden) in [
        ("proxy::upstream_pool", &["proxy::hyper_client"][..]),
        (
            "services::claude_account::snapshot::recover",
            &["services::claude_account::snapshot::switch"],
        ),
        ("services", &["commands"]),
        ("proxy", &["commands"]),
        ("database", &["commands"]),
        ("database::dao::providers", &["services"]),
        ("database::dao::skills", &["services"]),
        ("database::schema", &["services"]),
        ("database::backup", &["services"]),
        ("app_config", &["commands", "services"]),
        ("session_manager", &["commands"]),
        ("codex_desktop", &["commands"]),
        ("codex_desktop_platform", &["commands"]),
        ("services::codex_imagegen", &["tauri"]),
        ("services::global_proxy", &["tauri"]),
        ("aihubmix", &["commands"]),
        (
            "proxy::response_representation",
            &[
                "proxy::forwarder",
                "proxy::handlers",
                "proxy::response_processor",
            ],
        ),
        (
            "services::sync_protocol",
            &[
                "services::s3",
                "services::s3_sync",
                "services::webdav",
                "services::webdav_sync",
            ],
        ),
        ("session_manager::terminal", &["tauri"]),
        ("commands::official_cards_sync", &["commands"]),
        ("account_state", &["commands"]),
        ("commands::managed_account", &["commands"]),
        (
            "database::usage",
            &["services", "commands", "tauri", "proxy"],
        ),
        (
            "usage",
            &["database", "proxy", "services", "commands", "tauri"],
        ),
        (
            "tooling",
            &["commands", "tauri", "services::claude_account"],
        ),
        ("log_safety", &["commands", "services", "proxy", "tauri"]),
        ("network_error", &["commands", "services", "proxy", "tauri"]),
    ] {
        violations.extend(reversed_dependencies(&files, owner, forbidden));
    }
    assert!(
        violations.is_empty(),
        "reversed dependencies:\n{}",
        violations.join("\n")
    );
}

#[test]
fn imports_respect_groups_aliases_and_nested_modules() {
    let source = r#"
        use crate::commands::{self as adapter, provider::{run, other as renamed}};
        impl Card { pub(super) fn id(&self) { let _ = self.0; } }
        #[cfg(test)] mod tests { use crate::test_support::*; }
        mod inline {
            fn fetch() { super::super::cache::get(); }
            #[cfg(all(unix, test))] fn ignored() { crate::test_support::init(); }
        }
    "#;
    let mut refs = References {
        module: vec!["proxy".into(), "pool".into()],
        ..Default::default()
    };
    refs.visit_file(&syn::parse_file(source).unwrap());
    assert_eq!(
        refs.paths,
        [
            "commands",
            "commands::provider::other",
            "commands::provider::run",
            "proxy::cache::get"
        ]
        .map(String::from)
        .into()
    );
    assert!(!within(
        "commands::account_state_test",
        "commands::account_state"
    ));
}

#[test]
fn child_modules_inherit_their_owners_boundaries() {
    let owner = "commands::official_cards_sync";
    let submodule = format!("{owner}::sync");
    let paths = [
        "commands::account_state::CodexOAuthState",
        "commands::codex_oauth::login",
    ]
    .map(String::from);
    let files = Inventory::from([
        (owner.to_string(), Default::default()),
        (submodule.clone(), (String::new(), paths.into())),
    ]);
    assert_eq!(
        reversed_dependencies(&files, owner, &["commands"]),
        [format!("{submodule} -> commands::codex_oauth::login")]
    );
}
