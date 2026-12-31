//! What Claude Code's `/model` picker offers the login an agent starts on,
//! and what keeps it current: on the coordinator's login, what its account
//! lists (`GET /v1/models` through the socket its agents use); on this host's
//! own, the catalog Claude Code caches, which Claude renews when asked for.
//! An agent never does either for the proxied login: it runs without
//! nonessential traffic, so its Claude fetches no catalog. What that login
//! starts on, and each model's own effort, only a started Claude tells.

use crate::usage::{EFFORTS, Listed, account_json};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_harness::{
    listing::{self, Keeper, Listing, millis, now_ms},
    probe,
    usage::{label, read_json},
    wire::{ModelsRequest, OfferedModel as Model, SignIn},
};
use vendetta_socket_proxy::http::{Framing, LOGIN_AS_IS, framing, read_response_head, relay};

const CATALOG_BYTES: u64 = 1024 * 1024;
/// The largest model list read from the login's proxy, and its saved copy.
const LIST_BYTES: u64 = 4 * 1024 * 1024;
/// How long asking the login's proxy, or running Claude, may take.
const ASK: Duration = Duration::from_secs(20);
const RUN: Duration = Duration::from_secs(30);

/// Claude Code's aliases, which always reach the newest model of each family;
/// without a list (an API key, or one not fetched yet) these are what every
/// account takes.
const CLAUDE_ALIASES: [(&str, &str); 3] = [
    ("opus", "Opus (latest)"),
    ("sonnet", "Sonnet (latest)"),
    ("haiku", "Haiku (latest)"),
];

/// Whether `model` is one of those, which no list names.
pub(crate) fn is_alias(model: &Model) -> bool {
    CLAUDE_ALIASES.iter().any(|(id, _)| *id == model.id)
}

/// The families in the order Claude's own picker shows them; the API lists by
/// age. Any other comes after, newest first.
const LINES: [&str; 4] = ["opus", "fable", "sonnet", "haiku"];

/// Claude started without a message: it settles its catalog, and no model runs.
const CATALOG_ARGS: [&str; 10] = [
    "-p",
    "--safe-mode",
    "--tools",
    "",
    "--no-session-persistence",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
];
/// What gives Claude a login with no catalog, a key's or a gateway's, or
/// keeps it from fetching one.
const NO_CATALOG: [&str; 4] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
];
const INITIALIZE: &str = "{\"type\":\"control_request\",\"request_id\":\"catalog\",\"request\":{\"subtype\":\"initialize\"}}\n";
/// What a worker an agent started may hold of that agent's login.
const UNSET: [&str; 3] = ["ANTHROPIC_", "CLAUDECODE", "CLAUDE_CODE_"];

/// What the owner sets for their agents, which hides what Claude itself chooses.
const CHOSEN: [&str; 4] = [
    "ANTHROPIC_MODEL=",
    "ANTHROPIC_DEFAULT_",
    "CLAUDE_CODE_EFFORT_LEVEL=",
    "CLAUDE_CONFIG_DIR=",
];
/// The most models a started Claude is asked about.
const MOST_ASKED: usize = 64;

static KEEPER: Keeper<List> = Keeper::new();

/// What an agent started as `request` says may pick.
pub fn offered(request: &ModelsRequest) -> Vec<Model> {
    let Some(list) = List::of(request, &vendetta_protocol_rt::state_directory()) else {
        return Vec::new();
    };
    // Only the owner's own worker runs their Claude unasked.
    let may = matches!(list, List::Shared { .. }) || vendetta_harness::real_home::owners_own();
    if request.renewed && may {
        KEEPER.renew(&list);
    }
    list.models()
}

/// What gives Claude another login than its account's.
pub(crate) const OTHER_LOGINS: [&str; 6] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
];

/// Whether an agent started as `request` says has a login: its account's, which
/// signing out takes from Claude's own file. Another login's is not known here.
pub fn sign_in(request: &ModelsRequest) -> SignIn {
    sign_in_with(request, |name| std::env::var_os(name).is_some())
}

/// [`sign_in`], `inherited` telling which variables an agent gets from this process.
fn sign_in_with(request: &ModelsRequest, inherited: impl Fn(&str) -> bool) -> SignIn {
    let Some(List::Own { config, .. }) = List::of(request, Path::new("")) else {
        return SignIn::default();
    };
    let settings_file = config.join("settings.json");
    let settings = read_json(&settings_file, LIST_BYTES);
    let other = |name: &&str| {
        request.variable(name).is_some()
            || inherited(name)
            || settings
                .as_ref()
                .is_some_and(|settings| settings["env"][name].is_string())
    };
    let signed_in = if account_json(&config).is_some_and(|account| {
        account["oauthAccount"].is_object() || account["primaryApiKey"].is_string()
    }) {
        Some(true)
    } else if OTHER_LOGINS.iter().any(other)
        || (settings_file.exists()
            && settings
                .as_ref()
                .is_none_or(|settings| !settings["apiKeyHelper"].is_null()))
        || (crate::usage::account_file(&config).is_some_and(|file| file.exists())
            && account_json(&config).is_none())
    {
        None
    } else {
        Some(false)
    };
    let home = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude.json"));
    SignIn {
        signed_in,
        files: [config.join(".claude.json"), settings_file]
            .into_iter()
            .chain(home)
            .collect(),
    }
}

/// Where the models of the login an agent starts on are listed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum List {
    /// A proxied login's, asked for on `socket` and kept in `kept`.
    Shared {
        socket: PathBuf,
        kept: PathBuf,
        request: ModelsRequest,
    },
    /// The login of Claude's configuration folder `config`.
    Own {
        config: PathBuf,
        request: ModelsRequest,
    },
}

/// A proxied login's models as last read, by id and name.
#[derive(Serialize, Deserialize)]
struct Kept {
    socket: PathBuf,
    models: Vec<(String, String)>,
    told: Option<Told>,
}

/// What a started Claude told of a proxied login.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Told {
    fetched_ms: i64,
    /// The model it starts on.
    pub(crate) default: Option<String>,
    /// The model each alias stands for.
    pub(crate) aliases: BTreeMap<String, String>,
    /// Every model of the login, by its id without a date.
    pub(crate) models: Vec<Listed>,
}

impl List {
    pub(crate) fn of(request: &ModelsRequest, state: &Path) -> Option<Self> {
        if let Some(socket) = request.variable("ANTHROPIC_UNIX_SOCKET") {
            return Some(Self::Shared {
                socket: socket.into(),
                kept: state.join("claude-models.json"),
                request: request.clone(),
            });
        }
        Some(Self::Own {
            config: vendetta_harness::config_folder(
                &request.environment,
                "CLAUDE_CONFIG_DIR",
                ".claude",
            )?,
            request: request.clone(),
        })
    }

    pub(crate) fn models(&self) -> Vec<Model> {
        match self {
            // Nothing of this host's own Claude account, which is another's.
            Self::Shared { .. } => self.kept().map_or_else(aliases, |kept| {
                kept.models
                    .into_iter()
                    .map(|(id, name)| model(id, name))
                    .collect()
            }),
            Self::Own { config, .. } => cached(config),
        }
    }

    /// What was last read of this proxied login.
    fn kept(&self) -> Option<Kept> {
        let Self::Shared { socket, kept, .. } = self else {
            return None;
        };
        let kept: Kept = serde_json::from_value(read_json(kept, LIST_BYTES)?).ok()?;
        (kept.socket == *socket && !kept.models.is_empty()).then_some(kept)
    }

    /// What Claude last told of this proxied login.
    pub(crate) fn told(&self) -> Option<Told> {
        self.kept()?.told
    }
}

impl Listing for List {
    fn stale_ms(&self) -> Option<i64> {
        let now = now_ms();
        let (fetched, stale) = match self {
            Self::Shared { .. } => {
                // Never newer than the list, which is read before Claude is asked.
                let fetched = self.told().map_or(0, |told| told.fetched_ms);
                (fetched, fetched.saturating_add(millis(listing::fresh())))
            }
            Self::Own { config, request } => {
                let settings = read_json(&config.join("settings.json"), LIST_BYTES);
                let set = |name: &&str| {
                    request.variable(name).is_some()
                        || settings
                            .as_ref()
                            .is_some_and(|s| s["env"][name].is_string())
                };
                if NO_CATALOG.iter().any(set) {
                    return None;
                }
                newest_catalog(config, &organization(&account_json(config)?)?)
                    .map_or((0, 0), |catalog| catalog_times(&catalog))
            }
        };
        // One from the future was written under a wrong clock.
        Some(if fetched == 0 || fetched > now {
            0
        } else {
            stale
        })
    }

    fn renew(&self) -> Result<()> {
        match self {
            Self::Shared {
                socket,
                kept,
                request,
            } => {
                let deadline = Instant::now() + RUN;
                let answer = ask(socket, Instant::now() + ASK)?;
                let models = newest_of_each_line(&answer);
                ensure!(!models.is_empty(), "The login's model list names none");
                let config = kept.with_file_name("claude-models");
                let told = tell(request, &config, &answer, deadline);
                let (told, failed) = match told {
                    Ok(told) => (Some(told), None),
                    Err(error) => (self.told(), Some(error)),
                };
                let kept_now = Kept {
                    socket: socket.clone(),
                    models,
                    told,
                };
                vendetta_protocol_rt::write_private(kept, &serde_json::to_vec(&kept_now)?)?;
                failed.map_or(Ok(()), Err)
            }
            Self::Own { config, request } => {
                let command = request.command("claude", &CATALOG_ARGS, &UNSET);
                // Its account file is large, and names one account throughout.
                let organization = account_json(config)
                    .and_then(|account| organization(&account))
                    .context("Claude is signed out")?;
                let renewed = || {
                    newest_catalog(config, &organization)
                        .is_some_and(|catalog| catalog_times(&catalog).1 > now_ms())
                };
                ensure!(
                    probe::until(command, "claude-models", RUN, INITIALIZE, renewed)?,
                    "Claude did not renew its model catalog"
                );
                Ok(())
            }
        }
    }
}

/// `GET /v1/models` on the login's `socket`, which adds the token: nothing
/// here holds one. The login is used as it is, never refreshed for this, which
/// takes a model turn.
fn ask(socket: &Path, deadline: Instant) -> Result<Value> {
    let stream = vendetta_protocol_rt::bounded::connect(socket, deadline)
        .context("The login's socket does not answer")?;
    let within = || vendetta_protocol_rt::bounded::Within::new(&stream, deadline);
    write!(
        within(),
        "GET /v1/models?limit=1000 HTTP/1.1\r\nHost: localhost\r\nanthropic-version: 2023-06-01\r\n{LOGIN_AS_IS}: 1\r\nConnection: close\r\n\r\n"
    )?;
    let mut answer = BufReader::new(within().take(LIST_BYTES));
    let (status, _, headers) = read_response_head(&mut answer)?;
    // Its body may name the account: only the status is told.
    ensure!(status == 200, "The login's proxy answered {status}");
    let mut body = Vec::new();
    match framing(&headers, false)? {
        Framing::None => bail!("The login's proxy answered nothing"),
        framing => relay(
            framing,
            &mut answer,
            &mut std::io::sink(),
            Some(LIST_BYTES),
            &mut |bytes| body.extend_from_slice(bytes),
        )?,
    };
    serde_json::from_slice(&body).context("The login's model list is no JSON")
}

/// Asks a Claude started as `request` says, on its login alone, what it starts
/// on, what its aliases stand for, and at which effort each model of `answer`
/// runs. `config` is a configuration folder for this alone: the user's own holds
/// their choices and another login. No model runs, not for a single token.
fn tell(request: &ModelsRequest, config: &Path, answer: &Value, deadline: Instant) -> Result<Told> {
    fs::create_dir_all(config)?;
    let mut request = request.clone();
    request
        .environment
        .retain(|set| !CHOSEN.iter().any(|name| set.starts_with(name)));
    let config = config.to_str().context("Its folder's name is no text")?;
    request
        .environment
        .push(format!("CLAUDE_CONFIG_DIR={config}"));
    let arguments = [&CATALOG_ARGS[..], &["--setting-sources", ""]].concat();
    let command = request.command("claude", &arguments, &UNSET);
    let limit = deadline.saturating_duration_since(Instant::now());
    let mut claude = probe::asked(command, "claude-models", limit)?;
    let mut asked = 0;
    // One at a time: Claude answers those sent together out of their order.
    let mut control = |request: Value| {
        asked += 1;
        let id = format!("models-{asked}");
        let line = json!({"type": "control_request", "request_id": id, "request": request});
        claude.ask(&line.to_string(), |printed| {
            let mut printed: Value = serde_json::from_str(printed).ok()?;
            let answer = &mut printed["response"];
            (answer["request_id"] == id.as_str()).then(|| answer.take())
        })
    };
    let offered = control(json!({"subtype": "initialize"}))?;
    let offered = offered["response"]["models"].as_array();
    let mut targets: BTreeMap<_, _> = offered
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let target = label(&model["resolvedModel"])?;
            vendetta_harness::valid_model(&target).then_some((label(&model["value"])?, target))
        })
        .collect();
    let default = targets.remove("default");
    ensure!(default.is_some(), "Claude did not tell its default model");
    let mut models = Vec::new();
    let listed = answer["data"].as_array().into_iter().flatten();
    for (id, name, model) in listed.filter_map(named).take(MOST_ASKED) {
        // Not `set_model`, for which Claude sends the model a request.
        control(json!({"subtype": "apply_flag_settings", "settings": {"model": id}}))?;
        let settings = control(json!({"subtype": "get_settings"}))?;
        let applied = &settings["response"]["applied"];
        let effort = (applied["model"] == id.as_str())
            .then(|| label(&applied["effort"]))
            .flatten();
        let takes = &model["capabilities"]["effort"];
        models.push(Listed {
            id: crate::defaults::plain(&id).to_owned(),
            name,
            effort,
            efforts: EFFORTS
                .into_iter()
                .filter(|level| takes[level]["supported"] == true)
                .map(str::to_owned)
                .collect(),
            ..Listed::default()
        });
    }
    Ok(Told {
        fetched_ms: now_ms(),
        default,
        aliases: targets,
        models,
    })
}

/// A listed model's id and name, beside itself.
fn named(model: &Value) -> Option<(String, String, &Value)> {
    let id = label(&model["id"]).filter(|id| vendetta_harness::valid_model(id))?;
    let name = label(&model["display_name"]).unwrap_or_else(|| id.clone());
    let name = name.strip_prefix("Claude ").unwrap_or(&name).to_owned();
    Some((id, name, model))
}

/// What Claude's picker shows of an account's models: the newest of each
/// family that is not on its way out, by id and name.
fn newest_of_each_line(answer: &Value) -> Vec<(String, String)> {
    let mut listed: Vec<&Value> = answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| {
            model["lifecycle"]
                .as_str()
                .is_none_or(|stage| stage == "active")
        })
        .collect();
    let created = |model: &Value| {
        model["created_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map_or(0, |at| at.timestamp_millis())
    };
    listed.sort_by_key(|model| std::cmp::Reverse(created(model)));
    let mut lines = HashSet::new();
    let mut newest: Vec<(usize, String, String)> = listed
        .into_iter()
        .filter_map(|model| {
            let (id, name, _) = named(model)?;
            let line = label(&model["line"]).unwrap_or_else(|| id.clone());
            let place = LINES
                .iter()
                .position(|known| *known == line)
                .unwrap_or(LINES.len());
            lines.insert(line).then_some((place, id, name))
        })
        .collect();
    newest.sort_by_key(|(place, ..)| *place);
    newest.into_iter().map(|(_, id, name)| (id, name)).collect()
}

fn model(id: String, name: String) -> Model {
    Model {
        id,
        name,
        login: None,
        source: None,
        efforts: None,
    }
}

fn aliases() -> Vec<Model> {
    CLAUDE_ALIASES
        .map(|(id, name)| model(id.to_owned(), name.to_owned()))
        .to_vec()
}

pub(crate) fn organization(account: &Value) -> Option<String> {
    label(&account["oauthAccount"]["organizationUuid"])
}

/// What Claude Code cached for the account of configuration folder `config`:
/// the main models of its catalog, each by its id and name, then the extra
/// models the server offers the account (`additionalModelOptionsCache`, such
/// as a model's 1M-context form) that are not already listed.
fn cached(config: &Path) -> Vec<Model> {
    let account = account_json(config).unwrap_or(Value::Null);
    let mut models = organization(&account)
        .and_then(|organization| claude_catalog(config, &organization))
        .unwrap_or_else(aliases);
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
        models.push(model(id, name));
    }
    models
}

/// An extra model's name: its base model's, else the first part of the
/// server's description ("Fable 5.2 · Most capable…"), else its label; a
/// 1M-context form says so.
pub(crate) fn extra_name(id: &str, option: &Value, listed: &[Model]) -> String {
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

/// The newest catalog Claude Code fetched for `organization`.
pub(crate) fn newest_catalog(config: &Path, organization: &str) -> Option<Value> {
    let prefix = format!("{organization}-");
    fs::read_dir(config.join("cache/model-catalog"))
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
        .max_by_key(|value| value["fetchedAt"].as_i64().unwrap_or(0))
}

/// When that catalog was fetched and when it is stale (ms).
fn catalog_times(catalog: &Value) -> (i64, i64) {
    let fetched = catalog["fetchedAt"].as_i64().unwrap_or(0);
    let stale = catalog["staleAt"]
        .as_i64()
        .unwrap_or_else(|| fetched.saturating_add(millis(listing::fresh())));
    (fetched, stale)
}

/// The main models of that catalog, by id and name.
fn claude_catalog(config: &Path, organization: &str) -> Option<Vec<Model>> {
    let main: Vec<_> = newest_catalog(config, organization)?["catalog"]["config"]["models"]
        .as_array()?
        .iter()
        .filter(|listed| listed["section"] == "main")
        .filter_map(|listed| {
            let id = label(&listed["id"])?;
            let name = label(&listed["name"]).unwrap_or_else(|| id.clone());
            Some(model(id, name))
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

    #[test]
    fn claude_is_signed_out_only_when_nothing_gives_it_a_login() {
        let config = tempfile::tempdir().unwrap();
        let config = config.path();
        let asked = |set: &[&str]| {
            let mut environment = vec![format!("CLAUDE_CONFIG_DIR={}", config.display())];
            environment.extend(set.iter().map(|&set| set.to_owned()));
            let request = ModelsRequest {
                environment,
                ..ModelsRequest::default()
            };
            sign_in_with(&request, |_| false)
        };
        assert_eq!(asked(&[]).signed_in, Some(false));
        assert!(asked(&[]).files.contains(&config.join(".claude.json")));
        // A login that Claude's files don't tell of.
        assert_eq!(asked(&["ANTHROPIC_API_KEY=k"]).signed_in, None);
        assert_eq!(asked(&["ANTHROPIC_UNIX_SOCKET=/s"]).signed_in, None);
        let settings = config.join("settings.json");
        write(&settings, &json!({"apiKeyHelper": "key"}));
        assert_eq!(asked(&[]).signed_in, None);
        write(&settings, &json!({"model": "opus"}));
        assert_eq!(asked(&[]).signed_in, Some(false));
        account(config, Value::Null);
        assert_eq!(asked(&[]).signed_in, Some(true));
        write(&config.join(".claude.json"), &json!({"numStartups": 3}));
        assert_eq!(asked(&[]).signed_in, Some(false));
        fs::write(config.join(".claude.json"), "{").unwrap();
        assert_eq!(asked(&[]).signed_in, None);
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
            shown(cached(config)),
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
        let aliases = CLAUDE_ALIASES;
        let config = tempfile::tempdir().unwrap();
        let config = config.path();
        assert_eq!(shown(cached(config)), aliases);
        // Malformed account and catalog files read as missing.
        fs::write(config.join(".claude.json"), "{not json").unwrap();
        write(
            &config.join(format!("cache/model-catalog/{ORG}-0d72942d47fd-cc.json")),
            &json!({"catalog": {"config": {"models": "none"}}}),
        );
        assert_eq!(shown(cached(config)), aliases);
        // An empty catalog and no extra models.
        account(config, json!([]));
        catalog(config, &format!("{ORG}-0d72942d47fd-cc.json"), 1, json!([]));
        assert_eq!(shown(cached(config)), aliases);
        account(
            config,
            json!([{"value": "claude-fable-5-2[1m]", "label": "Fable", "description": "Fable 5.2 · Most capable"}]),
        );
        assert_eq!(
            shown(cached(config)).last().unwrap(),
            &("claude-fable-5-2[1m]", "Fable 5.2 (1M context)")
        );
    }

    /// `GET /v1/models` as the API answered it on 2026-12-21, but for sizes:
    /// `extra` before the older models.
    fn answer(extra: &[(&str, &str)]) -> Value {
        let older = [
            ("claude-fable-5-2", "2026-11-09"),
            ("claude-haiku-5-5", "2026-10-07"),
            ("claude-sonnet-5-5", "2026-09-28"),
            ("claude-opus-5-5", "2026-09-21"),
            ("claude-haiku-4-5", "2025-10-15"),
        ];
        let rows = extra.iter().chain(&older).map(|(id, day)| {
            let mut parts = id.splitn(3, '-').skip(1);
            let (line, version) = (parts.next().unwrap(), parts.next().unwrap());
            let name = format!("Claude {line} {}", version.replace('-', "."));
            json!({"type": "model", "id": id, "display_name": name, "line": line,
                "created_at": format!("{day}T18:00:00Z"), "lifecycle": "active",
                "capabilities": {"effort": {"low": {"supported": true},
                    "medium": {"supported": false}, "high": {"supported": true}}}})
        });
        json!({"data": rows.collect::<Vec<_>>(), "has_more": false})
    }

    const NEW: [(&str, &str); 2] = [
        ("claude-sonnet-5-6", "2026-12-21"),
        ("claude-opus-5-6", "2026-12-21"),
    ];
    const OLD_LIST: [(&str, &str); 4] = [
        ("claude-opus-5-5", "opus 5.5"),
        ("claude-fable-5-2", "fable 5.2"),
        ("claude-sonnet-5-5", "sonnet 5.5"),
        ("claude-haiku-5-5", "haiku 5.5"),
    ];
    const NEW_LIST: [(&str, &str); 4] = [
        ("claude-opus-5-6", "opus 5.6"),
        ("claude-fable-5-2", "fable 5.2"),
        ("claude-sonnet-5-6", "sonnet 5.6"),
        ("claude-haiku-5-5", "haiku 5.5"),
    ];

    /// The login's proxy: answers each request with the next status and body
    /// in chunks, as the API does, and gives back the requests' heads.
    fn proxy(socket: &Path, answers: Vec<(u16, String)>) -> std::thread::JoinHandle<Vec<String>> {
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let answered = answers.into_iter().map(|(status, body)| {
                let (mut client, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    client.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                // A refusal is left unread.
                let _ = write!(
                    client,
                    "HTTP/1.1 {status} X\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                    body.len()
                );
                String::from_utf8(head).unwrap()
            });
            answered.collect()
        })
    }

    /// A stand-in `claude` that answers as Claude Code does: Sonnet is its
    /// default, Opus runs at high, any other at low, and it doesn't take Haiku 4.5.
    fn telling(directory: &Path) -> String {
        let models = json!([
            {"value": "default", "resolvedModel": "claude-sonnet-5-6"},
            {"value": "opus", "resolvedModel": "claude-opus-5-6"},
        ]);
        format!(
            r#"echo "$CLAUDE_CONFIG_DIR ${{ANTHROPIC_MODEL:--}} ${{CLAUDE_CODE_EFFORT_LEVEL:--}}" > '{}/ran'
while read -r line; do
  id=${{line#*request_id\":\"}}; id=${{id%%\"*}}
  said='{{}}'
  echo '{{"type":"system","subtype":"status"}}'
  case $line in
    *set_model*) exit 1 ;;
    *initialize*) said='{{"models":{models}}}' ;;
    *claude-haiku-4-5*) ;;
    *apply_flag_settings*)
      model=${{line#*\"model\":\"}}; model=${{model%%\"*}}
      case $model in *opus*) effort=high ;; *) effort=low ;; esac ;;
    *get_settings*) said="{{\"applied\":{{\"model\":\"$model\",\"effort\":\"$effort\"}}}}" ;;
  esac
  echo "{{\"type\":\"control_response\",\"response\":{{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":$said}}}}"
done"#,
            directory.display()
        )
    }

    #[test]
    fn a_proxied_logins_list_is_renewed_and_any_failure_keeps_it() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let socket = directory.join("claude.sock");
        let program = directory.join("claude");
        let claude = |script: &str| {
            fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            fs::set_permissions(&program, mode).unwrap();
        };
        claude(&telling(directory));
        let of = |socket: &Path| {
            let request = ModelsRequest {
                environment: vec![
                    format!("ANTHROPIC_UNIX_SOCKET={}", socket.display()),
                    "CLAUDE_CONFIG_DIR=/the/users".into(),
                    "ANTHROPIC_MODEL=haiku".into(),
                    "CLAUDE_CODE_EFFORT_LEVEL=max".into(),
                ],
                program: vec![program.to_str().unwrap().into()],
                ..ModelsRequest::default()
            };
            List::of(&request, directory).unwrap()
        };
        let list = of(&socket);
        // Nothing read yet, and no socket there at all, as while the worker is
        // not linked: what every account takes.
        assert!(list.renew().is_err());
        assert_eq!(shown(list.models()), CLAUDE_ALIASES);
        let refused = [
            (503, "{}"),
            (401, "{}"),
            (200, "<html>"),
            (200, "{\"data\":[]}"),
        ];
        let mut answers = vec![
            (200, answer(&[]).to_string()),
            (200, answer(&NEW).to_string()),
            (200, answer(&NEW).to_string()),
        ];
        answers.extend(refused.map(|(status, body)| (status, body.to_owned())));
        let proxy = proxy(&socket, answers);
        Keeper::new().renew(&list);
        assert_eq!(shown(list.models()), OLD_LIST);
        assert!(list.stale_ms().unwrap() > now_ms());
        // A Claude that fails leaves what was told before, and the new list.
        let last = |list: &List| list.told().unwrap().models.last().unwrap().id.clone();
        assert_eq!(last(&list), "claude-haiku-4-5");
        claude("exit 1");
        assert!(list.renew().is_err());
        assert_eq!(shown(list.models()), NEW_LIST);
        assert_eq!(list.told().unwrap().models.len(), 5);
        claude(&telling(directory));
        list.renew().unwrap();
        assert_eq!(shown(list.models()), NEW_LIST);
        let told = list.told().unwrap();
        assert_eq!(told.default.as_deref(), Some("claude-sonnet-5-6"));
        assert_eq!(told.aliases["opus"], "claude-opus-5-6");
        assert!(!told.aliases.contains_key("default"));
        // Each model's own effort, asked for one after another; none of one
        // Claude doesn't take.
        let of_model = |id: &str| told.models.iter().find(|model| model.id == id).unwrap();
        let opus = of_model("claude-opus-5-6");
        assert_eq!(opus.name, "opus 5.6");
        assert_eq!(opus.effort.as_deref(), Some("high"));
        assert_eq!(opus.efforts, ["low", "high"]);
        let sonnet = of_model("claude-sonnet-5-6");
        assert_eq!(sonnet.effort.as_deref(), Some("low"));
        assert_eq!(of_model("claude-haiku-4-5").effort, None);
        // Neither the user's folder nor what they chose is there.
        let ran = fs::read_to_string(directory.join("ran")).unwrap();
        let config = directory.join("claude-models");
        assert_eq!(ran, format!("{} - -\n", config.display()));
        for refusal in refused {
            assert!(list.renew().is_err(), "{refusal:?}");
            assert_eq!(shown(list.models()), NEW_LIST);
        }
        for head in proxy.join().unwrap() {
            assert!(
                head.starts_with("GET /v1/models?limit=1000 HTTP/1.1\r\n"),
                "{head}"
            );
            assert!(head.contains(LOGIN_AS_IS), "{head}");
            assert!(!head.to_lowercase().contains("authorization"), "{head}");
        }
        // One that never answers ends by its deadline, and another login's
        // list is never this one's.
        let silent = directory.join("silent.sock");
        let _silent = std::os::unix::net::UnixListener::bind(&silent).unwrap();
        assert!(ask(&silent, Instant::now() + Duration::from_millis(100)).is_err());
        assert_eq!(shown(of(&silent).models()), CLAUDE_ALIASES);
    }

    #[test]
    fn a_picker_lists_each_familys_newest_active_model() {
        let mut models = answer(&NEW);
        let data = models["data"].as_array_mut().unwrap();
        // One on its way out never stands for its family, and a new family,
        // or a model naming none, comes last.
        data.extend([
            json!({"id": "claude-opus-5-7", "line": "opus", "lifecycle": "deprecated",
                "created_at": "2026-12-30T00:00:00Z"}),
            json!({"id": "claude-mythos-1", "line": "mythos", "created_at": "2026-12-01T00:00:00Z"}),
            json!({"id": "bare"}),
            json!({"id": "--model", "line": "flag"}),
        ]);
        let ids: Vec<_> = newest_of_each_line(&models)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids[..4], NEW_LIST.map(|(id, _)| id));
        assert_eq!(ids[4..], ["claude-mythos-1", "bare"]);
    }

    #[test]
    fn this_hosts_own_catalog_is_renewed_by_claude_without_a_message() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let config = directory.join("config");
        let cached = format!("{ORG}-0d72942d47fd-cc.json");
        let main = |id: &str| json!([{"id": id, "section": "main"}]);
        account(&config, json!([]));
        catalog(&config, &cached, 1, main("claude-opus-5-5"));
        // A stand-in `claude`: with a new catalog there it fetches it, as Claude
        // does at its start, and without one it ends, as offline.
        let program = directory.join("claude");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\ncd '{}'\nenv > env\necho \"$@\" > args\nread line\necho \"$line\" > sent\n\
                 mv next.json 'config/cache/model-catalog/{cached}' || exit 1\ncat >> sent\n",
                directory.display()
            ),
        )
        .unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&program, mode).unwrap();
        let own = |set: &str| {
            let request = ModelsRequest {
                environment: vec![
                    format!("CLAUDE_CONFIG_DIR={}", config.display()),
                    set.to_owned(),
                ],
                program: vec![program.to_str().unwrap().to_owned(), "--lead".into()],
                ..ModelsRequest::default()
            };
            List::of(&request, directory).unwrap()
        };
        // A key or a gateway has no catalog to renew, nor does a Claude told
        // to fetch none, here or in its settings.
        for name in NO_CATALOG {
            assert_eq!(own(&format!("{name}=1")).stale_ms(), None, "{name}");
            let settings = config.join("settings.json");
            write(&settings, &json!({"env": {name: "1"}}));
            assert_eq!(own("A=b").stale_ms(), None, "{name}");
            fs::remove_file(settings).unwrap();
        }
        // Nothing else of Anthropic's changes the login.
        let list = own("ANTHROPIC_MODEL=opus");
        assert!(list.stale_ms().unwrap() < now_ms());
        assert!(list.renew().is_err());
        assert_eq!(list.models()[0].id, "claude-opus-5-5");

        write(
            &directory.join("next.json"),
            &json!({"fetchedAt": now_ms(), "catalog": {"config": {"models": main("claude-opus-5-6")}}}),
        );
        Keeper::new().renew(&list);
        assert_eq!(list.models()[0].id, "claude-opus-5-6");
        assert!(list.stale_ms().unwrap() > now_ms());
        let told = |name: &str| fs::read_to_string(directory.join(name)).unwrap();
        assert_eq!(told("sent"), INITIALIZE, "no message, so no model turn");
        assert!(told("args").starts_with("--lead -p --safe-mode "));
        let environment = told("env");
        let set = |line: &str| environment.lines().any(|set| set == line);
        assert!(set("ANTHROPIC_MODEL=opus") && set("VENDETTA_INTERNAL=1"));
        assert!(!environment.contains("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"));
    }

    fn shown(models: Vec<Model>) -> Vec<(&'static str, &'static str)> {
        models
            .into_iter()
            .map(|m| (&*m.id.leak(), &*m.name.leak()))
            .collect()
    }
}
