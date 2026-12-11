//! What Claude Code's `/model` picker offers, read fresh from what it caches.

use crate::usage::account_json;
use serde_json::Value;
use std::{fs, path::Path};
use vendetta_harness::{
    usage::{label, read_json},
    wire::OfferedModel as Model,
};

const CATALOG_BYTES: u64 = 1024 * 1024;

/// Claude Code's aliases, which always reach the newest model of each family;
/// without a catalog (an API key, or one not fetched yet) these are what every
/// account takes.
const CLAUDE_ALIASES: [(&str, &str); 3] = [
    ("opus", "Opus (latest)"),
    ("sonnet", "Sonnet (latest)"),
    ("haiku", "Haiku (latest)"),
];

/// What Claude Code's `/model` picker offers for configuration folder
/// `config`: the main models of its account's catalog, each by its id and
/// name, then the extra models the server offers the account
/// (`additionalModelOptionsCache`, such as a model's 1M-context form) that are
/// not already listed.
pub fn offered(config: &Path) -> Vec<Model> {
    let account = account_json(config).unwrap_or(Value::Null);
    let mut models = label(&account["oauthAccount"]["organizationUuid"])
        .and_then(|organization| claude_catalog(config, &organization))
        .unwrap_or_else(|| {
            CLAUDE_ALIASES
                .map(|(id, name)| Model {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    login: None,
                    source: None,
                })
                .to_vec()
        });
    for option in account["additionalModelOptionsCache"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(id) = label(&option["value"]) else {
            continue;
        };
        if option["disabled"] == true || models.iter().any(|m| m.id.eq_ignore_ascii_case(&id)) {
            continue;
        }
        let name = extra_name(&id, option, &models);
        models.push(Model {
            id,
            name,
            login: None,
            source: None,
        });
    }
    models
}

/// An extra model's name: its base model's, else the first part of the
/// server's description ("Fable 5.2 · Most capable…"), else its label; a
/// 1M-context form says so.
fn extra_name(id: &str, option: &Value, listed: &[Model]) -> String {
    let lower = id.to_ascii_lowercase();
    let base = lower.strip_suffix("[1m]");
    let name = listed
        .iter()
        .find(|model| base.is_some_and(|base| model.id.eq_ignore_ascii_case(base)))
        .map(|model| model.name.clone())
        .or_else(|| {
            label(&option["description"])
                .and_then(|text| text.split(" · ").next().map(str::trim).map(str::to_owned))
                .filter(|text| !text.is_empty())
        })
        .or_else(|| label(&option["label"]))
        .unwrap_or_else(|| id.to_owned());
    if base.is_some() && !name.contains("1M") {
        format!("{name} (1M context)")
    } else {
        name
    }
}

/// The main models of the newest catalog Claude Code fetched for
/// `organization`, by id and name.
fn claude_catalog(config: &Path, organization: &str) -> Option<Vec<Model>> {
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
        .filter_map(|entry| read_json(&entry.path(), CATALOG_BYTES))
        .max_by_key(|value| value["fetchedAt"].as_i64().unwrap_or(0))?;
    let main: Vec<_> = newest["catalog"]["config"]["models"]
        .as_array()?
        .iter()
        .filter(|model| model["section"] == "main")
        .filter_map(|model| {
            let id = label(&model["id"])?;
            let name = label(&model["name"]).unwrap_or_else(|| id.clone());
            Some(Model {
                id,
                name,
                login: None,
                source: None,
            })
        })
        .collect();
    (!main.is_empty()).then_some(main)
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
    fn claude_offers_its_catalogs_main_models_by_name_then_extra_ones() {
        let config = tempfile::tempdir().unwrap();
        let config = config.path();
        account(
            config,
            json!([
                {"value": "claude-fable-5-2[1m]", "label": "Fable", "description": "Fable 5.2"},
                {"value": "claude-mythos", "label": "Mythos", "description": ""},
                {"value": "claude-opus-5-5", "label": "Opus", "description": "Listed already"},
                {"value": "claude-off", "label": "Off", "description": "", "disabled": true},
                {"value": null, "label": "Default", "description": ""},
            ]),
        );
        let main = |id: &str, section: &str| {
            let name = id
                .strip_prefix("claude-")
                .map(|rest| {
                    let mut parts = rest.splitn(2, '-');
                    let family = parts.next().unwrap();
                    let version = parts.next().unwrap_or("").replace('-', ".");
                    format!("{}{} {version}", family[..1].to_uppercase(), &family[1..])
                })
                .unwrap();
            json!({"id": id, "name": name, "section": section})
        };
        catalog(
            config,
            &format!("{ORG}-0d72942d47fd-cc.json"),
            2,
            json!([
                main("claude-opus-5-5", "main"),
                main("claude-fable-5-2", "main"),
                main("claude-sonnet-5-5", "main"),
                {"id": "claude-haiku-5-5", "section": "main"},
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
            shown(offered(config)),
            [
                ("claude-opus-5-5", "Opus 5.5"),
                ("claude-fable-5-2", "Fable 5.2"),
                ("claude-sonnet-5-5", "Sonnet 5.5"),
                ("claude-haiku-5-5", "claude-haiku-5-5"),
                ("claude-fable-5-2[1m]", "Fable 5.2 (1M context)"),
                ("claude-mythos", "Mythos"),
            ]
        );
    }

    #[test]
    fn claude_without_a_catalog_offers_its_aliases_and_extra_ones() {
        let aliases = [
            ("opus", "Opus (latest)"),
            ("sonnet", "Sonnet (latest)"),
            ("haiku", "Haiku (latest)"),
        ];
        let config = tempfile::tempdir().unwrap();
        let config = config.path();
        assert_eq!(shown(offered(config)), aliases);
        // Malformed account and catalog files read as missing.
        fs::write(config.join(".claude.json"), "{not json").unwrap();
        write(
            &config.join(format!("cache/model-catalog/{ORG}-0d72942d47fd-cc.json")),
            &json!({"catalog": {"config": {"models": "none"}}}),
        );
        assert_eq!(shown(offered(config)), aliases);
        // An empty catalog and no extra models.
        account(config, json!([]));
        catalog(config, &format!("{ORG}-0d72942d47fd-cc.json"), 1, json!([]));
        assert_eq!(shown(offered(config)), aliases);
        account(
            config,
            json!([{"value": "claude-fable-5-2[1m]", "label": "Fable", "description": "Fable 5.2 · Most capable"}]),
        );
        assert_eq!(
            shown(offered(config)).last().unwrap(),
            &("claude-fable-5-2[1m]", "Fable 5.2 (1M context)")
        );
    }

    fn shown(models: Vec<Model>) -> Vec<(&'static str, &'static str)> {
        models
            .into_iter()
            .map(|m| (&*m.id.leak(), &*m.name.leak()))
            .collect()
    }
}
