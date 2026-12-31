//! What omp's model picker offers, by login and source, as the extension writes
//! it (`omp-models.json`): at a session's start, and when omp is asked for its
//! models again here. omp does that by itself only as a session starts, so on a
//! host where none does the list would stay as it was.

use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_harness::{
    listing::{self, Keeper, Listing, millis, now_ms},
    probe,
    wire::{DefaultsRequest, ModelsRequest, OfferedModel, StartDefault},
};
use vendetta_protocol::{LoginProvider, rpc::ui::LoginSource};

/// How long omp may take to ask every provider for its models.
const RUN: Duration = Duration::from_secs(30);
/// Tells the extension that this omp runs to renew the list.
const RENEWS: &str = "VENDETTA_OMP_RENEWS_MODELS";
/// The variable that gives omp a login of the coordinator's: its extension
/// lists that login's models under `coordinator`.
const ROUTED: [(LoginProvider, &str); 3] = [
    (LoginProvider::Claude, "VENDETTA_ANTHROPIC_UNIX_SOCKET"),
    (LoginProvider::Codex, "VENDETTA_CODEX_UNIX_SOCKET"),
    (LoginProvider::Google, "VENDETTA_GOOGLE_UNIX_SOCKET"),
];
/// What a worker an agent started may hold of that agent's login.
const UNSET: [&str; 4] = [ROUTED[0].1, ROUTED[1].1, ROUTED[2].1, "ANTHROPIC_BASE_URL"];

static KEEPER: Keeper<List> = Keeper::new();

/// What an omp started as `request` says may run, and what omps on other
/// logins could.
pub(crate) fn offered(request: &ModelsRequest) -> Vec<OfferedModel> {
    let list = List {
        path: path(),
        request: request.clone(),
    };
    // Only the owner's own worker runs their omp unasked.
    if request.renewed && vendetta_harness::real_home::owners_own() {
        KEEPER.renew(&list);
    }
    offered_models(&list.path)
}

/// What omp starts with, as far as the owner's arguments name it: omp says of no
/// login what a session starts on.
pub(crate) fn start_default(request: &DefaultsRequest) -> StartDefault {
    let model = request.flag(&["--model"]).map(str::to_owned);
    let name = model.as_ref().map(|id| {
        let listed = offered_models(&path());
        let known = listed.into_iter().find(|model| model.id == *id);
        known.map_or_else(|| id.clone(), |model| model.name)
    });
    StartDefault {
        model,
        name,
        effort: request.flag(&["--thinking"]).map(str::to_owned),
        ..StartDefault::default()
    }
}

/// Where the extension writes the lists.
pub(crate) fn path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("omp-models.json")
}

/// How many tokens `model`, a `provider/id`, holds as the lists at `path` say.
pub(crate) fn window(path: &Path, model: &str) -> Option<u64> {
    read(path)
        .values()
        .flat_map(BTreeMap::values)
        .flat_map(|listed| &listed.models)
        .find(|listed| listed.id == model)?
        .window
        .filter(|window| *window > 0)
}

/// The lists at `path`, those of the logins and sources an omp started as
/// `request` says has.
#[derive(Clone, Debug, PartialEq)]
struct List {
    path: PathBuf,
    request: ModelsRequest,
}

impl Listing for List {
    fn stale_ms(&self) -> Option<i64> {
        let lists = read(&self.path);
        let asked = |login: LoginProvider| {
            let routed = ROUTED
                .iter()
                .any(|(of, socket)| *of == login && self.request.variable(socket).is_some());
            let source = if routed { "coordinator" } else { "own" };
            lists
                .get(login.name())
                .and_then(|sources| sources.get(source)?.as_of_ms)
                // One from the future was written under a wrong clock.
                .filter(|asked| *asked <= now_ms())
        };
        let oldest = LoginProvider::ALL.into_iter().map(asked).min().flatten();
        Some(oldest.map_or(0, |asked| asked.saturating_add(millis(listing::fresh()))))
    }

    /// `omp models refresh` asks every provider with a login for its models,
    /// as a start does with an old list, and runs none. omp's own list, which
    /// it starts from, is renewed with it, so it takes the models offered
    /// here. With no provider reached omp exits well too, and its extension
    /// leaves the list its time: that counts as failed.
    fn renew(&self) -> Result<()> {
        let arguments = ["models", "refresh", "--json"];
        let mut command = self.request.command("omp", &arguments, &UNSET);
        command.env(RENEWS, "1");
        probe::output(command, "omp-models", RUN).context("`omp models refresh` failed")?;
        Ok(())
    }
}

#[derive(serde::Deserialize)]
struct Listed {
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    as_of_ms: Option<i64>,
    models: Vec<Model>,
}

#[derive(serde::Deserialize)]
struct Model {
    id: String,
    name: String,
    #[serde(default)]
    window: Option<u64>,
}

/// The lists by login and source; none of a file past 4 MiB or anything else.
fn read(path: &Path) -> BTreeMap<String, BTreeMap<String, Listed>> {
    use std::io::Read;
    const LIMIT: u64 = 4 << 20;
    let mut text = String::new();
    let Ok(file) = File::open(path) else {
        return BTreeMap::new();
    };
    if file.take(LIMIT).read_to_string(&mut text).is_err() || text.len() as u64 >= LIMIT {
        return BTreeMap::new();
    }
    serde_json::from_str(&text).unwrap_or_default()
}

/// The models the lists written by the extension offer (`omp-models.json`, by
/// login and source): at most 512, each a `provider/id` on one line, tagged
/// with its login, and with its source when only one source lists it; each
/// login's defaults first, so a start on it runs its default
/// (`agents::harnesses::login_model`).
fn offered_models(path: &Path) -> Vec<OfferedModel> {
    let lists = read(path);
    let one_line =
        |text: &str| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control);
    let valid = |model: &Model| {
        one_line(&model.id)
            && one_line(&model.name)
            && model.id.contains('/')
            && !model.id.starts_with('-')
            && !model.id.chars().any(char::is_whitespace)
    };
    let mut offered = Vec::new();
    for login in LoginProvider::ALL {
        let Some(sources) = lists.get(login.name()) else {
            continue;
        };
        let sources: Vec<(LoginSource, &Listed)> = [
            ("own", LoginSource::Own),
            ("coordinator", LoginSource::Coordinator),
        ]
        .into_iter()
        .filter_map(|(name, source)| Some((source, sources.get(name)?)))
        .collect();
        // Each model once: its name as the first source lists it, its
        // source when that is the only one; defaults first.
        let mut models: Vec<(String, String, Vec<LoginSource>)> = Vec::new();
        let mut defaults = Vec::new();
        for (source, listed) in &sources {
            for model in listed.models.iter().filter(|model| valid(model)) {
                match models.iter_mut().find(|(id, ..)| *id == model.id) {
                    Some((.., has)) => has.push(*source),
                    None => models.push((model.id.clone(), model.name.clone(), vec![*source])),
                }
            }
            if let Some(default) = &listed.default
                && !defaults.contains(default)
            {
                defaults.push(default.clone());
            }
        }
        let rank = |id: &str| defaults.iter().position(|default| default == id);
        models.sort_by_key(|(id, ..)| rank(id).unwrap_or(usize::MAX));
        offered.extend(models.into_iter().map(|(id, name, has)| OfferedModel {
            id,
            name,
            login: Some(login),
            source: match has.as_slice() {
                [only] => Some(*only),
                _ => None,
            },
            efforts: None,
        }));
    }
    offered.truncate(512);
    offered
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;

    #[test]
    fn a_models_window_is_found_by_its_provider_and_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omp-models.json");
        assert_eq!(window(&path, "anthropic/opus"), None);
        fs::write(
            &path,
            json!({
                "claude": {"own": {"models": [{"id": "anthropic/opus", "name": "Opus", "window": 200_000}]}},
                "codex": {"coordinator": {"models": [{"id": "openai-codex/gpt", "name": "GPT"}]}},
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(window(&path, "anthropic/opus"), Some(200_000));
        assert_eq!(window(&path, "openai-codex/gpt"), None);
        assert_eq!(window(&path, "anthropic/other"), None);
    }

    #[test]
    fn the_extension_lists_are_offered_by_login_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omp-models.json");
        assert!(offered_models(&path).is_empty());
        fs::write(
            &path,
            r#"{"claude": {
                  "own": {"default": "anthropic/opus", "models": [
                    {"id":"anthropic/sonnet","name":"Sonnet"},{"id":"anthropic/opus","name":"Opus"},
                    {"id":"--model","name":"x"},{"id":"bare","name":"b"},{"id":"a/b c","name":"x"}]},
                  "coordinator": {"default": "anthropic/opus", "models": [
                    {"id":"anthropic/opus","name":"Opus"},{"id":"anthropic/haiku","name":"Haiku"}]}},
                "native": {"own": {"models": [{"id":"openai/gpt","name":"GPT"}]}},
                "google": {"coordinator": {"models": []}}}"#,
        )
        .unwrap();
        let offered: Vec<_> = offered_models(&path)
            .into_iter()
            .map(|model| (model.id, model.name, model.login, model.source))
            .collect();
        let claude = Some(LoginProvider::Claude);
        assert_eq!(
            offered,
            [
                ("anthropic/opus".into(), "Opus".into(), claude, None),
                (
                    "anthropic/sonnet".into(),
                    "Sonnet".into(),
                    claude,
                    Some(LoginSource::Own)
                ),
                (
                    "anthropic/haiku".into(),
                    "Haiku".into(),
                    claude,
                    Some(LoginSource::Coordinator)
                ),
                (
                    "openai/gpt".into(),
                    "GPT".into(),
                    Some(LoginProvider::Native),
                    Some(LoginSource::Own)
                ),
            ]
        );
        // The list one session wrote before logins: none, until omp writes again.
        fs::write(&path, r#"[{"id":"anthropic/claude-x","name":"Claude X"}]"#).unwrap();
        assert!(offered_models(&path).is_empty());
        fs::write(&path, "not json").unwrap();
        assert!(offered_models(&path).is_empty());
    }

    /// The lists of an omp on the coordinator's Claude login, each asked for at
    /// its time.
    fn lists(claude: Value, codex: Value) -> Value {
        json!({"claude": {"coordinator": {"as_of_ms": claude, "models": []}, "own": {"models": []}},
            "codex": {"own": {"as_of_ms": codex, "models": []}},
            "google": {"own": {"as_of_ms": now_ms(), "models": []}},
            "native": {"own": {"as_of_ms": now_ms(), "models": [{"id": "openai/new", "name": "New"}]}}})
    }

    #[test]
    fn the_list_is_as_old_as_the_oldest_of_the_logins_it_is_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omp-models.json");
        let on = |environment: &[&str]| List {
            path: path.clone(),
            request: ModelsRequest {
                environment: environment.iter().map(|&set| set.to_owned()).collect(),
                ..ModelsRequest::default()
            },
        };
        let routed = on(&["VENDETTA_ANTHROPIC_UNIX_SOCKET=/s"]);
        assert_eq!(routed.stale_ms(), Some(0), "none kept");
        let write = |lists: Value| fs::write(&path, lists.to_string()).unwrap();
        let fresh = millis(listing::fresh());
        write(lists(json!(5), json!(7)));
        assert_eq!(routed.stale_ms(), Some(5 + fresh));
        write(lists(json!(9), json!(7)));
        assert_eq!(routed.stale_ms(), Some(7 + fresh));
        // This host's own Claude login's list has no time: a session wrote it.
        assert_eq!(on(&[]).stale_ms(), Some(0));
        write(lists(json!(now_ms() + 60_000), json!(7)));
        assert_eq!(routed.stale_ms(), Some(0), "from the future");
    }

    #[test]
    fn a_stale_list_is_renewed_by_omp_behind_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let path = dir.join("omp-models.json");
        fs::write(&path, lists(json!(1), json!(1)).to_string()).unwrap();
        fs::write(
            dir.join("next"),
            lists(json!(now_ms()), json!(now_ms())).to_string(),
        )
        .unwrap();
        let program = dir.join("omp");
        let run = |script: &str| {
            fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
            let mut mode = fs::metadata(&program).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
            fs::set_permissions(&program, mode).unwrap();
        };
        let list = List {
            path: path.clone(),
            request: ModelsRequest {
                environment: vec!["VENDETTA_ANTHROPIC_UNIX_SOCKET=/s".into()],
                program: vec![program.to_str().unwrap().into()],
                ..ModelsRequest::default()
            },
        };
        run("exit 1");
        assert!(list.renew().is_err());
        run(&format!(
            "echo \"$@ $VENDETTA_OMP_RENEWS_MODELS $VENDETTA_ANTHROPIC_UNIX_SOCKET\" > '{0}/args'; mv '{0}/next' '{1}'",
            dir.display(),
            path.display()
        ));
        Keeper::new().renew(&list);
        assert_eq!(
            fs::read_to_string(dir.join("args")).unwrap(),
            "models refresh --json 1 /s\n"
        );
        assert!(list.stale_ms().unwrap() > now_ms());
    }
}
