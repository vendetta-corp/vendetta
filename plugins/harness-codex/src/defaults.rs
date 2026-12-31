//! What Codex starts with when nobody picks: what its arguments name, else its
//! `config.toml`'s (a trusted project's own above it, the profile above both),
//! else the first model its picker lists, at that model's own effort: one Codex
//! only printed is named by the start.

use crate::models::{Listed, listed, printed};
use std::path::Path;
use toml_edit::{DocumentMut, Item, Value};
use vendetta_harness::wire::{DefaultsRequest, StartDefault};

pub(crate) fn of(request: &DefaultsRequest) -> Vec<StartDefault> {
    of_with(request, &printed())
}

/// [`of`], `printed` being where the list Codex printed is kept.
fn of_with(request: &DefaultsRequest, printed: &Path) -> Vec<StartDefault> {
    let environment = &request.agent.environment;
    let Some(home) = vendetta_harness::config_folder(environment, "CODEX_HOME", ".codex") else {
        return vec![StartDefault::default()];
    };
    let (mut models, by_itself) = listed(&home, printed);
    if request.starting && !by_itself {
        models.clear();
    }
    let user = config(&home.join("config.toml"));
    request.answered(|folder| {
        // Codex reads a project's own only once its folder is trusted.
        let project = folder
            .filter(|folder| {
                folder
                    .to_str()
                    .and_then(|folder| user.get("projects")?.get(folder)?.get("trust_level"))
                    .and_then(Item::as_str)
                    == Some("trusted")
            })
            .map(|folder| config(&folder.join(".codex/config.toml")));
        start(request, &user, project.as_ref(), &models)
    })
}

/// A file that is missing or doesn't read sets nothing.
fn config(path: &Path) -> DocumentMut {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or_default()
}

fn start(
    request: &DefaultsRequest,
    user: &DocumentMut,
    project: Option<&DocumentMut>,
    models: &[Listed],
) -> StartDefault {
    let argued = |key: &str| {
        let values = request.flags(&["--config", "-c"]);
        values
            .filter_map(|setting| setting.strip_prefix(key)?.trim_start().strip_prefix('='))
            .last()
            .map(|value| {
                let value = value.trim();
                // Codex takes what isn't TOML as the text itself.
                let read = value.parse::<Value>().ok();
                let text = read.as_ref().and_then(Value::as_str);
                text.unwrap_or(value).to_owned()
            })
    };
    let text = |item: Option<&Item>| item.and_then(Item::as_str).map(str::to_owned);
    let layers = || project.into_iter().chain([user]);
    let top = |key: &str| layers().find_map(|layer| text(layer.get(key)));
    let profile = request
        .flag(&["--profile", "-p"])
        .map(str::to_owned)
        .or_else(|| argued("profile"))
        .or_else(|| top("profile"));
    let set = |key: &str| {
        argued(key)
            .or_else(|| {
                let profile = profile.as_deref()?;
                layers().find_map(|layer| text(layer.get("profiles")?.get(profile)?.get(key)))
            })
            .or_else(|| top(key))
    };
    let model = request
        .flag(&["--model", "-m"])
        .map(str::to_owned)
        .or_else(|| set("model"))
        // Another provider's default is not in OpenAI's list.
        .or_else(|| match set("model_provider") {
            Some(provider) if provider != "openai" => None,
            _ => models.first().map(|first| first.slug.clone()),
        });
    let effort = set("model_reasoning_effort");
    let efforts = match effort {
        // Set for whichever model runs.
        Some(_) => Default::default(),
        None => models
            .iter()
            .filter_map(|model| Some((model.slug.clone(), model.effort.clone()?)))
            .collect(),
    };
    StartDefault {
        name: model.clone(),
        model,
        effort,
        efforts,
        ..StartDefault::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const MODELS: &str = r#"{"models": [
        {"slug": "gpt-luna", "visibility": "list", "priority": 9, "default_reasoning_level": "low"},
        {"slug": "gpt-astra", "visibility": "list", "priority": 2, "default_reasoning_level": "medium"}
    ]}"#;

    fn asked(home: &Path, configured: &[&str], folders: &[&Path]) -> Vec<StartDefault> {
        let request = request(home, configured, folders);
        of_with(&request, &home.join("printed.json"))
    }

    fn request(home: &Path, configured: &[&str], folders: &[&Path]) -> DefaultsRequest {
        DefaultsRequest {
            agent: vendetta_harness::wire::ModelsRequest {
                environment: vec![format!("CODEX_HOME={}", home.display())],
                ..Default::default()
            },
            configured: configured.iter().map(|&value| value.to_owned()).collect(),
            starting: false,
            folders: folders
                .iter()
                .map(|folder| folder.to_str().unwrap().to_owned())
                .collect(),
        }
    }

    #[test]
    fn a_model_codex_only_printed_is_shown_and_named_by_the_start() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let printed = home.join("printed.json");
        let mut list: serde_json::Value = serde_json::from_str(MODELS).unwrap();
        list["home"] = home.to_str().into();
        fs::write(&printed, list.to_string()).unwrap();
        let first = &asked(home, &[], &[])[0];
        assert_eq!(shown(first, None), ("gpt-astra", "medium"));
        let starting = |configured: &[&str]| {
            let request = DefaultsRequest {
                starting: true,
                ..request(home, configured, &[])
            };
            of_with(&request, &printed).remove(0)
        };
        assert_eq!(starting(&[]), StartDefault::default());
        assert_eq!(starting(&["-mgpt-luna"]).model.as_deref(), Some("gpt-luna"));
    }

    fn shown<'a>(default: &'a StartDefault, picked: Option<&str>) -> (&'a str, &'a str) {
        (
            default.model.as_deref().unwrap_or("?"),
            default.effort_on(picked).unwrap_or("?"),
        )
    }

    #[test]
    fn codex_starts_on_what_its_arguments_then_config_then_list_say() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        // Nothing read: nothing said.
        assert_eq!(asked(home, &[], &[]), [StartDefault::default()]);
        fs::write(home.join("models_cache.json"), MODELS).unwrap();
        let first = &asked(home, &[], &[])[0];
        assert_eq!(shown(first, None), ("gpt-astra", "medium"));
        assert_eq!(first.effort_on(Some("gpt-luna")), Some("low"));
        fs::write(
            home.join("config.toml"),
            "model = \"gpt-luna\"\n[profiles.deep]\nmodel_reasoning_effort = \"high\"\n",
        )
        .unwrap();
        let user = &asked(home, &[], &[])[0];
        assert_eq!(shown(user, None), ("gpt-luna", "low"));
        let profile = &asked(home, &["-p", "deep", "--model=gpt-astra"], &[])[0];
        assert_eq!(shown(profile, Some("gpt-luna")), ("gpt-astra", "high"));
        let set = "--config=model_reasoning_effort=\"xhigh\"";
        let argued = &asked(home, &[set, "-c", "model=gpt-own"], &[])[0];
        assert_eq!(shown(argued, None), ("gpt-own", "xhigh"));
        // Another provider's default model is not known.
        fs::write(home.join("config.toml"), "model_provider = \"local\"").unwrap();
        assert_eq!(asked(home, &[], &[])[0].model, None);
    }

    #[test]
    fn a_projects_config_counts_once_its_folder_is_trusted() {
        let home = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join(".codex")).unwrap();
        fs::write(
            folder.path().join(".codex/config.toml"),
            "model = \"theirs\"",
        )
        .unwrap();
        let answers = || asked(home.path(), &[], &[folder.path()]);
        assert_eq!(answers(), [StartDefault::default()]);
        let trust = format!(
            "[projects.{:?}]\ntrust_level = \"trusted\"\n",
            folder.path().to_str().unwrap()
        );
        fs::write(home.path().join("config.toml"), trust).unwrap();
        let answers = answers();
        assert_eq!(answers[1].folder.as_deref(), folder.path().to_str());
        assert_eq!(answers[1].model.as_deref(), Some("theirs"));
    }
}
