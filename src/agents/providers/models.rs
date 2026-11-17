//! The models each provider's own picker offers, read fresh from what it caches.

use super::{claude, info};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

const CODEX_CACHE_BYTES: u64 = 4 * 1024 * 1024;
const CATALOG_BYTES: u64 = 1024 * 1024;

/// Claude Code's aliases are built into its binary, and only the account's
/// catalog says which models they reach; without a catalog (an API key, or one
/// not fetched yet) these are the ones every account takes.
const CLAUDE_ALIASES: [&str; 3] = ["opus", "sonnet", "haiku"];

/// What Claude Code's `/model` picker offers for configuration folder
/// `config`: the main models of its account's catalog, each by the alias that
/// reaches it, then the extra models the server offers the account
/// (`additionalModelOptionsCache`) that none of those already is.
pub(crate) fn claude(config: &Path) -> Vec<String> {
    let account = claude::account_json(config).unwrap_or(Value::Null);
    let main = info::label(&account["oauthAccount"]["organizationUuid"])
        .and_then(|organization| claude_catalog(config, &organization))
        .unwrap_or_else(|| {
            CLAUDE_ALIASES
                .map(|alias| (alias.to_owned(), alias.to_owned()))
                .to_vec()
        });
    let base = |model: &str| {
        let model = model.to_ascii_lowercase();
        model.strip_suffix("[1m]").unwrap_or(&model).to_owned()
    };
    let mut models: Vec<String> = main.iter().map(|(value, _)| value.clone()).collect();
    let mut known: Vec<String> = main
        .iter()
        .flat_map(|(value, id)| [base(value), base(id)])
        .collect();
    for option in account["additionalModelOptionsCache"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(value) = info::label(&option["value"]) else {
            continue;
        };
        if option["disabled"] == true || known.contains(&base(&value)) {
            continue;
        }
        known.push(base(&value));
        models.push(value);
    }
    models
}

/// The main models of the newest catalog Claude Code fetched for
/// `organization`, as (what to pass `--model`, model id).
fn claude_catalog(config: &Path, organization: &str) -> Option<Vec<(String, String)>> {
    let prefix = format!("{organization}-");
    let newest = fs::read_dir(config.join("cache/model-catalog"))
        .ok()?
        .flatten()
        .take(32)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with("-cc.json"))
        })
        .filter_map(|entry| info::read_json(&entry.path(), CATALOG_BYTES))
        .max_by_key(|value| value["fetchedAt"].as_i64().unwrap_or(0))?;
    let config = &newest["catalog"]["config"];
    let aliases = config["provider_alias_targets"].as_object();
    let main: Vec<_> = config["models"]
        .as_array()?
        .iter()
        .filter(|model| model["section"] == "main")
        .filter_map(|model| {
            let id = info::label(&model["id"])?;
            let alias = aliases
                .into_iter()
                .flatten()
                .find(|(_, target)| target["default"] == id.as_str())
                .map(|(alias, _)| alias.clone());
            Some((alias.unwrap_or_else(|| id.clone()), id))
        })
        .collect();
    (!main.is_empty()).then_some(main)
}

/// What Codex's `/model` picker lists for its home `home`: the cached models
/// it shows, by priority.
pub(crate) fn codex(home: &Path) -> Vec<String> {
    let Some(cache) = info::read_json(&home.join("models_cache.json"), CODEX_CACHE_BYTES) else {
        return Vec::new();
    };
    let mut listed: Vec<_> = cache["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["visibility"] == "list")
        .filter_map(|model| {
            Some((
                model["priority"].as_i64().unwrap_or(i64::MAX),
                info::label(&model["slug"])?,
            ))
        })
        .collect();
    listed.sort_by_key(|(priority, _)| *priority);
    listed.into_iter().map(|(_, slug)| slug).collect()
}

/// A provider's folder: its variable as a launch sets it (`environment`, then
/// this process's), else `default` under the home folder.
pub(crate) fn folder(environment: &[String], variable: &str, default: &str) -> Option<PathBuf> {
    environment
        .iter()
        .rev()
        .find_map(|assignment| assignment.strip_prefix(variable)?.strip_prefix('='))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(variable).map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(default)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    const ORG: &str = "725d59b1-be24-4e4f-a8a7-0daf76665fa0";

    fn account(config: &Path, extra: Value) {
        write(
            &config.join(".claude.json"),
            &json!({"oauthAccount": {"organizationUuid": ORG}, "additionalModelOptionsCache": extra}),
        );
    }

    fn catalog(config: &Path, name: &str, fetched: i64, models: Value) {
        write(
            &config.join("cache/model-catalog").join(name),
            &json!({"fetchedAt": fetched, "catalog": {"config": {
                "models": models,
                "provider_alias_targets": {
                    "fable": {"default": "claude-fable-5-2", "per_provider": {"gateway": "claude-fable-5"}},
                    "opus": {"default": "claude-opus-5-5"},
                    "sonnet": {"default": "claude-sonnet-5-5"},
                },
            }}}),
        );
    }

    #[test]
    fn claude_offers_its_catalogs_main_models_by_alias_then_extra_ones() {
        let config = tempfile::tempdir().unwrap();
        let config = config.path();
        account(
            config,
            json!([
                {"value": "claude-fable-5-2[1m]", "label": "Fable", "description": "Fable 5.2"},
                {"value": "claude-mythos", "label": "Mythos", "description": ""},
                {"value": "claude-off", "label": "Off", "description": "", "disabled": true},
                {"value": null, "label": "Default", "description": ""},
            ]),
        );
        let main = |id: &str, section: &str| json!({"id": id, "section": section});
        catalog(
            config,
            &format!("{ORG}-0d72942d47fd-cc.json"),
            2,
            json!([
                main("claude-opus-5-5", "main"),
                main("claude-fable-5-2", "main"),
                main("claude-sonnet-5-5", "main"),
                main("claude-haiku-5-5", "main"),
                main("claude-opus-4-8", "overflow"),
            ]),
        );
        // An older fetch, and another organization's.
        catalog(
            config,
            &format!("{ORG}-aaaaaaaaaaaa-cc.json"),
            1,
            json!([main("claude-old", "main")]),
        );
        catalog(
            config,
            "00000000-0000-0000-0000-000000000000-0d72942d47fd-cc.json",
            3,
            json!([main("claude-other", "main")]),
        );
        assert_eq!(
            claude(config),
            [
                "opus",
                "fable",
                "sonnet",
                "claude-haiku-5-5",
                "claude-mythos"
            ]
        );
    }

    #[test]
    fn claude_without_a_catalog_offers_its_aliases_and_extra_ones() {
        let config = tempfile::tempdir().unwrap();
        let config = config.path();
        assert_eq!(claude(config), CLAUDE_ALIASES);
        // Malformed account and catalog files read as missing.
        fs::write(config.join(".claude.json"), "{not json").unwrap();
        write(
            &config.join(format!("cache/model-catalog/{ORG}-0d72942d47fd-cc.json")),
            &json!({"catalog": {"config": {"models": "none"}}}),
        );
        assert_eq!(claude(config), CLAUDE_ALIASES);
        // An empty catalog and no extra models.
        account(config, json!([]));
        catalog(config, &format!("{ORG}-0d72942d47fd-cc.json"), 1, json!([]));
        assert_eq!(claude(config), CLAUDE_ALIASES);
        account(
            config,
            json!([{"value": "claude-fable-5-2[1m]", "label": "Fable", "description": ""}]),
        );
        assert_eq!(
            claude(config),
            ["opus", "sonnet", "haiku", "claude-fable-5-2[1m]"]
        );
    }

    #[test]
    fn codex_offers_its_listed_models_by_priority() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert!(codex(home).is_empty());
        fs::write(home.join("models_cache.json"), "[").unwrap();
        assert!(codex(home).is_empty());
        write(&home.join("models_cache.json"), &json!({"models": []}));
        assert!(codex(home).is_empty());
        write(
            &home.join("models_cache.json"),
            &json!({"models": [
                {"slug": "gpt-luna", "visibility": "list", "priority": 9},
                {"slug": "gpt-reserve", "visibility": "hide", "priority": 4},
                {"slug": "gpt-astra", "visibility": "list", "priority": 2},
                {"visibility": "list", "priority": 1},
            ]}),
        );
        assert_eq!(codex(home), ["gpt-astra", "gpt-luna"]);
    }

    #[test]
    fn a_launchs_folder_variable_wins() {
        let launch = ["CLAUDE_CONFIG_DIR=/launch".to_owned()];
        assert_eq!(
            folder(&launch, "CLAUDE_CONFIG_DIR", ".claude"),
            Some(PathBuf::from("/launch"))
        );
        assert_eq!(
            folder(&[], "VENDETTA_UNSET_FOLDER", ".x")
                .unwrap()
                .file_name()
                .unwrap(),
            ".x"
        );
    }
}
