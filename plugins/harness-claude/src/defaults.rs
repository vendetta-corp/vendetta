//! What Claude Code starts with when nobody picks, by its documented order
//! (code.claude.com/docs/en/model-config): what its arguments and variables
//! name, else its settings files, managed ones first, else its account's
//! default model at that model's own effort. Where that default is not known,
//! the first model its login lists is chosen, for the start to name.

use crate::{
    models::{List, extra_name, is_alias, newest_catalog, organization},
    usage::{EFFORTS, Listed, account_json, catalog, settled},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    usage::{label, read_json},
    wire::{DefaultsRequest, OfferedModel, StartDefault},
};

const SETTINGS_BYTES: u64 = 4 * 1024 * 1024;
const LONG: &str = "[1m]";
/// Where an organization's own settings are.
const MANAGED: [&str; 2] = [
    "/Library/Application Support/ClaudeCode/managed-settings.json",
    "/etc/claude-code/managed-settings.json",
];
/// The first model of each family that takes no `effortLevel` from the user's
/// own settings file.
const OWN_EFFORT_UNTIL: [(&str, (u32, u32)); 4] = [
    ("opus", (5, 5)),
    ("sonnet", (5, 5)),
    ("haiku", (5, 5)),
    ("fable", (5, 2)),
];

pub(crate) fn of(request: &DefaultsRequest) -> Vec<StartDefault> {
    let state = vendetta_protocol_rt::state_directory();
    let managed = MANAGED.map(PathBuf::from);
    of_with(request, &state, &managed, |name| std::env::var(name).ok())
}

/// [`of`], `inherited` giving the variables an agent gets from this process.
fn of_with(
    request: &DefaultsRequest,
    state: &Path,
    managed: &[PathBuf],
    inherited: impl Fn(&str) -> Option<String>,
) -> Vec<StartDefault> {
    let environment = &request.agent.environment;
    let folder = vendetta_harness::config_folder(environment, "CLAUDE_CONFIG_DIR", ".claude");
    let (Some(config), Some(list)) = (folder, List::of(&request.agent, state)) else {
        return vec![StartDefault::default()];
    };
    let settings = |path: &Path| read_json(path, SETTINGS_BYTES);
    let mut above: Vec<Value> = managed.iter().filter_map(|path| settings(path)).collect();
    // `--settings` takes a file or the JSON itself.
    above.extend(request.flag(&["--settings"]).and_then(|given| {
        serde_json::from_str(given)
            .ok()
            .or_else(|| settings(Path::new(given)))
    }));
    let user = settings(&config.join("settings.json"));
    // On a proxied login this host's own account says nothing.
    let own = matches!(list, List::Own { .. });
    let account = own.then(|| account_json(&config)).flatten();
    let cached = catalog(&config)
        .into_iter()
        .filter(|listed| own || listed.published);
    // It was told some time ago, of a Claude with no settings: a start names it.
    let told = list.told().filter(|_| !request.starting);
    let (default, aliases, told) = match told {
        Some(told) => (told.default, told.aliases, told.models),
        None => {
            let catalog = account
                .as_ref()
                .and_then(organization)
                .and_then(|organization| newest_catalog(&config, &organization))
                .map(|mut catalog| catalog["catalog"].take())
                .unwrap_or_default();
            let (default, aliases) = of_catalog(&catalog);
            (default, aliases, Vec::new())
        }
    };
    let known = Known {
        models: list.models(),
        listed: told.into_iter().chain(cached).collect(),
        own,
        default,
        aliases,
        organization_sets: account
            .is_some_and(|account| !account["orgModelDefaultCache"].is_null()),
    };
    request.answered(|folder| {
        let mut layers = above.clone();
        if let Some(folder) = folder {
            let read = |folder: &Path, name: &str| settings(&folder.join(".claude").join(name));
            let main = main_checkout(folder);
            layers.extend(main.and_then(|main| read(&main, "settings.local.json")));
            layers.extend(read(folder, "settings.local.json"));
            layers.extend(read(folder, "settings.json"));
        }
        let shared = layers.len();
        layers.extend(user.clone());
        Start {
            request,
            known: &known,
            layers: &layers,
            shared,
            inherited: &inherited,
        }
        .default()
    })
}

/// The model an account's own catalog starts on, and what its aliases stand for.
fn of_catalog(catalog: &Value) -> (Option<String>, BTreeMap<String, String>) {
    let state = &catalog["state"];
    let source = state["selection_source"].as_str().unwrap_or_default();
    let default = source
        .ends_with("default")
        .then(|| label(&state["model"]))
        .flatten();
    let targets = catalog["config"]["provider_alias_targets"].as_object();
    let aliases = targets
        .into_iter()
        .flatten()
        .filter_map(|(alias, target)| Some((alias.clone(), label(&target["default"])?)))
        .collect();
    (default, aliases)
}

/// The main checkout of the worktree at `folder`: Claude keeps a repository's
/// local settings there.
fn main_checkout(folder: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(folder.join(".git")).ok()?;
    let git = PathBuf::from(link.trim().strip_prefix("gitdir:")?.trim());
    let common = git.ancestors().nth(2)?;
    (common.file_name()? == ".git").then(|| common.parent().map(Path::to_owned))?
}

/// What Claude keeps of the login's models.
struct Known {
    /// What its picker offers.
    models: Vec<OfferedModel>,
    listed: Vec<Listed>,
    /// It is this host's own login, not a proxied one.
    own: bool,
    /// The model its account starts on, and what each alias stands for.
    default: Option<String>,
    aliases: BTreeMap<String, String>,
    /// Its organization sets a default model, which Claude alone weighs.
    organization_sets: bool,
}

/// One start: the settings that hold for it, highest first.
struct Start<'a> {
    request: &'a DefaultsRequest,
    known: &'a Known,
    layers: &'a [Value],
    /// How many of them stand above the user's own file.
    shared: usize,
    inherited: &'a dyn Fn(&str) -> Option<String>,
}

impl Start<'_> {
    /// What the settings set variable `name` to.
    fn set(&self, name: &str) -> Option<String> {
        let set = |layer: &Value| layer["env"][name].as_str().map(str::to_owned);
        self.layers.iter().find_map(set)
    }

    fn variable(&self, name: &str) -> Option<String> {
        self.set(name)
            .or_else(|| self.request.agent.variable(name).map(str::to_owned))
            .or_else(|| (self.inherited)(name))
            .filter(|value| !value.is_empty())
    }

    fn default(&self) -> StartDefault {
        let said = self.model();
        let chosen = said.is_none().then(|| self.chosen()).flatten();
        // A start names it: Claude left alone may take another.
        let model = said.or(chosen.filter(|_| !self.request.starting));
        let offered = self.known.models.iter().map(|model| &model.id);
        let efforts = offered
            .chain(&model)
            .filter_map(|id| Some((id.clone(), self.effort(id)?)))
            .collect();
        StartDefault {
            name: model.as_deref().map(|id| self.name(id)),
            model,
            // A model in no catalog still runs at what its start names.
            effort: self.asked_effort().flatten(),
            efforts,
            ..StartDefault::default()
        }
    }

    fn model(&self) -> Option<String> {
        let own = |model: &String| !model.eq_ignore_ascii_case("default");
        let flag = self.request.flag(&["--model"]).map(str::to_owned);
        let named = flag.or_else(|| self.variable("ANTHROPIC_MODEL"));
        if let Some(model) = named.filter(own) {
            return Some(self.meant(&model));
        }
        if self.known.organization_sets {
            return None;
        }
        self.set_model()
            // A key's or a gateway's login has another default.
            .or_else(|| self.known.default.clone().filter(|_| self.accounts_own()))
    }

    /// The model the settings name.
    fn set_model(&self) -> Option<String> {
        let own = |model: &String| !model.eq_ignore_ascii_case("default");
        self.layers
            .iter()
            .find_map(|layer| label(&layer["model"]))
            .filter(own)
            .or_else(|| self.variable("ANTHROPIC_DEFAULT_MODEL").filter(own))
            .map(|model| self.meant(&model))
    }

    /// The model chosen where Claude alone knows which it starts on: the one
    /// the settings name, else the first its login lists. Another provider's
    /// models are not in that list.
    fn chosen(&self) -> Option<String> {
        if let Some(set) = self.set_model() {
            return Some(set);
        }
        let first = self.known.models.first().filter(|model| !is_alias(model))?;
        let elsewhere = [
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
        ];
        let here = elsewhere.iter().all(|name| !self.sets_login(name));
        here.then(|| first.id.clone())
    }

    /// Whether the agent runs on the account its models are listed for.
    fn accounts_own(&self) -> bool {
        crate::models::OTHER_LOGINS
            .iter()
            .all(|name| !self.sets_login(name))
    }

    /// Whether `name` gives it another login: a proxied one is itself given by
    /// the start's variables, so there only the settings can.
    fn sets_login(&self, name: &str) -> bool {
        match self.known.own {
            true => self.variable(name).is_some(),
            false => self.set(name).is_some_and(|value| !value.is_empty()),
        }
    }

    /// The model an alias stands for, else `model` as it is.
    fn meant(&self, model: &str) -> String {
        let lower = model.to_ascii_lowercase();
        let (alias, long) = match lower.strip_suffix(LONG) {
            Some(base) => (base, LONG),
            None => (lower.as_str(), ""),
        };
        if !["opus", "sonnet", "haiku", "fable"].contains(&alias) {
            return model.to_owned();
        }
        let set = format!("ANTHROPIC_DEFAULT_{}_MODEL", alias.to_ascii_uppercase());
        let target = || {
            let target = self.known.aliases.get(alias).cloned();
            target.filter(|_| self.accounts_own())
        };
        self.variable(&set).or_else(target).map_or_else(
            || model.to_owned(),
            |target| match target.ends_with(LONG) {
                true => target,
                false => target + long,
            },
        )
    }

    fn name(&self, id: &str) -> String {
        let offered = self.known.models.iter().find(|model| model.id == id);
        if let Some(model) = offered {
            return model.name.clone();
        }
        let listed = self
            .known
            .listed
            .iter()
            .find(|listed| listed.id == plain(id));
        match listed {
            Some(listed) if id.ends_with(LONG) => format!("{} (1M context)", listed.name),
            Some(listed) => listed.name.clone(),
            None => extra_name(id, &Value::Null, &self.known.models),
        }
    }

    /// The effort the start itself names for whichever model runs: `None`
    /// inside when it asks for the model's own, none when it names none.
    fn asked_effort(&self) -> Option<Option<String>> {
        let named = self.variable("CLAUDE_CODE_EFFORT_LEVEL");
        named
            .or_else(|| self.request.flag(&["--effort"]).map(str::to_owned))
            .map(|level| EFFORTS.contains(&level.as_str()).then_some(level))
    }

    /// The effort `id` starts at.
    fn effort(&self, id: &str) -> Option<String> {
        let id = plain(id);
        let entry = self.known.listed.iter().find(|listed| listed.id == id)?;
        let of_model = |layer: &Value, key: &str| {
            let models = layer["modelSettings"].as_object()?;
            let own = models
                .iter()
                .find(|(name, _)| plain(&self.meant(name)) == id);
            label(&own?.1[key])
        };
        let wanted = self.asked_effort().unwrap_or_else(|| {
            self.layers.iter().enumerate().find_map(|(at, layer)| {
                of_model(layer, "effortLevel").or_else(|| {
                    (at < self.shared || takes_own_effort(id))
                        .then(|| label(&layer["effortLevel"]))?
                })
            })
        });
        let caps = self.layers.iter().flat_map(|layer| {
            [
                of_model(layer, "maxEffortLevel"),
                label(&layer["maxEffortLevel"]),
            ]
        });
        let rank = |level: &String| EFFORTS.iter().position(|known| known == level);
        let cap = caps
            .flatten()
            .filter(|level| rank(level).is_some())
            .min_by_key(rank);
        settled(entry, wanted.as_deref(), cap.as_deref())
    }
}

/// `id` without its long context and its date.
pub(crate) fn plain(id: &str) -> &str {
    let id = id.strip_suffix(LONG).unwrap_or(id);
    match id.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => id,
    }
}

/// Whether `id` takes the `effortLevel` of the user's own settings file.
fn takes_own_effort(id: &str) -> bool {
    let mut parts = id.strip_prefix("claude-").unwrap_or(id).split('-');
    let line = parts.next().unwrap_or_default();
    // The oldest names lead with their version.
    if line.starts_with(|first: char| first.is_ascii_digit()) {
        return true;
    }
    let mut number = || parts.next().and_then(|part| part.parse().ok());
    let version: (u32, u32) = (number().unwrap_or(u32::MAX), number().unwrap_or(0));
    OWN_EFFORT_UNTIL
        .iter()
        .any(|(known, until)| *known == line && version < *until)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use vendetta_harness::wire::ModelsRequest;

    const ORG: &str = "725d59b1-be24-4e4f-a8a7-0daf76665fa0";

    fn write(path: PathBuf, value: Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    /// A signed-in Claude whose account's default is Opus 5.6.
    fn signed_in() -> tempfile::TempDir {
        let config = tempfile::tempdir().unwrap();
        write(
            config.path().join(".claude.json"),
            json!({"oauthAccount": {"organizationUuid": ORG}}),
        );
        let model = |id: &str, name: &str, effort: &str| {
            json!({"id": id, "name": name, "section": "main", "runtime":
                {"default_effort": effort, "effort_levels": ["low", "medium", "high", "xhigh", "max"]}})
        };
        write(
            config
                .path()
                .join(format!("cache/model-catalog/{ORG}-0d-cc.json")),
            json!({"fetchedAt": 1, "catalog": {
            "state": {"model": "claude-opus-5-6", "selection_source": "global_default"},
            "config": {
                "models": [
                    model("claude-opus-5-6", "Opus 5.6", "medium"),
                    model("claude-sonnet-5", "Sonnet 5", "high"),
                ],
                "provider_alias_targets": {"sonnet": {"default": "claude-sonnet-5"}},
            }}}),
        );
        config
    }

    struct Asked<'a> {
        config: &'a Path,
        environment: &'a [&'a str],
        configured: &'a [&'a str],
        folder: Option<&'a Path>,
        managed: Option<PathBuf>,
        starting: bool,
    }

    impl<'a> Asked<'a> {
        fn of(config: &'a Path) -> Self {
            Self {
                config,
                environment: &[],
                configured: &[],
                folder: None,
                managed: None,
                starting: false,
            }
        }

        fn answers(&self) -> Vec<StartDefault> {
            let mut environment = vec![format!("CLAUDE_CONFIG_DIR={}", self.config.display())];
            environment.extend(self.environment.iter().map(|&set| set.to_owned()));
            let request = DefaultsRequest {
                agent: ModelsRequest {
                    environment,
                    ..ModelsRequest::default()
                },
                configured: self.configured.iter().map(|&set| set.to_owned()).collect(),
                starting: self.starting,
                folders: self
                    .folder
                    .iter()
                    .map(|folder| folder.to_str().unwrap().to_owned())
                    .collect(),
            };
            let managed: Vec<_> = self.managed.iter().cloned().collect();
            of_with(&request, self.config, &managed, |_| None)
        }

        /// The model, its name and its effort, in the folder if one is given.
        fn shown(&self) -> [String; 3] {
            let last = self.answers().pop().unwrap();
            let effort = last.effort_on(None).map(str::to_owned);
            [last.model, last.name, effort].map(|said| said.unwrap_or("?".into()))
        }
    }

    #[test]
    fn claude_starts_on_its_accounts_default_until_something_names_another() {
        let config = signed_in();
        let config = config.path();
        let settings = |value: Value| write(config.join("settings.json"), value);
        let asked = || Asked::of(config);
        assert_eq!(asked().shown(), ["claude-opus-5-6", "Opus 5.6", "medium"]);
        let first = asked().answers().remove(0);
        assert_eq!(first.effort_on(Some("claude-sonnet-5")), Some("high"));
        settings(json!({"model": "sonnet"}));
        assert_eq!(asked().shown(), ["claude-sonnet-5", "Sonnet 5", "high"]);
        settings(json!({"model": "sonnet[1m]"}));
        assert_eq!(
            asked().shown(),
            ["claude-sonnet-5[1m]", "Sonnet 5 (1M context)", "high"]
        );
        let variable = Asked {
            environment: &["ANTHROPIC_MODEL=claude-opus-5-6"],
            ..asked()
        };
        assert_eq!(variable.shown()[0], "claude-opus-5-6");
        let flag = Asked {
            configured: &["--model", "claude-sonnet-5", "--effort=low"],
            ..variable
        };
        assert_eq!(flag.shown(), ["claude-sonnet-5", "Sonnet 5", "low"]);
        // A key's account has a default of its own, not known here: the first
        // model listed is chosen, and a start has to name it.
        settings(json!({}));
        let key = Asked {
            environment: &["ANTHROPIC_API_KEY=k"],
            ..asked()
        };
        assert_eq!(key.shown(), ["claude-opus-5-6", "Opus 5.6", "medium"]);
        let starting = Asked {
            starting: true,
            ..key
        };
        assert_eq!(starting.shown()[0], "?");
        // Another provider's models are not those listed.
        let elsewhere = Asked {
            environment: &["CLAUDE_CODE_USE_BEDROCK=1"],
            ..asked()
        };
        assert_eq!(elsewhere.shown()[0], "?");
        // So has an organization, by rules Claude alone knows.
        write(
            config.join(".claude.json"),
            json!({"oauthAccount": {"organizationUuid": ORG}, "orgModelDefaultCache": {"model": "x"}}),
        );
        assert_eq!(asked().shown()[0], "claude-opus-5-6");
        let starting = Asked {
            starting: true,
            ..asked()
        };
        assert_eq!(starting.shown()[0], "?");
        // The user's own setting mostly stands above the organization's.
        settings(json!({"model": "sonnet"}));
        assert_eq!(asked().shown(), ["claude-sonnet-5", "Sonnet 5", "high"]);
        assert_eq!(starting.shown()[0], "?");
    }

    #[test]
    fn a_proxied_login_says_nothing_of_this_hosts_account() {
        let config = signed_in();
        let proxied = Asked {
            environment: &["ANTHROPIC_UNIX_SOCKET=/s"],
            ..Asked::of(config.path())
        };
        assert_eq!(proxied.shown(), ["?", "?", "?"]);
        write(
            config.path().join("settings.json"),
            json!({"model": "claude-opus-5-6"}),
        );
        assert_eq!(proxied.shown()[0], "claude-opus-5-6");
    }

    #[test]
    fn a_proxied_login_starts_on_what_claude_told_of_it() {
        let config = signed_in();
        let config = config.path();
        let settings = |value: Value| write(config.join("settings.json"), value);
        let list = |told: Value| {
            let models = json!([
                ["claude-opus-5-7", "Opus 5.7"],
                ["claude-sonnet-5-7", "Sonnet 5.7"]
            ]);
            write(
                config.join("claude-models.json"),
                json!({"socket": "/s", "models": models, "told": told}),
            );
        };
        let model = |id: &str, name: &str, effort: &str| json!({"id": id, "name": name, "effort": effort, "efforts": ["low", "medium", "high"]});
        list(json!({
            "fetched_ms": 1,
            "default": "claude-sonnet-5-7",
            "aliases": {"opus": "claude-opus-5-7"},
            "models": [
                model("claude-opus-5-7", "Opus 5.7", "medium"),
                model("claude-sonnet-5-7", "Sonnet 5.7", "high"),
            ],
        }));
        let proxied = |starting: bool| Asked {
            environment: &[
                "ANTHROPIC_UNIX_SOCKET=/s",
                "ANTHROPIC_BASE_URL=http://localhost",
            ],
            starting,
            ..Asked::of(config)
        };
        // Claude's own default when it was asked: a start names it, as the
        // Claude that starts may have another.
        assert_eq!(
            proxied(false).shown(),
            ["claude-sonnet-5-7", "Sonnet 5.7", "high"]
        );
        assert_eq!(proxied(true).shown(), ["?", "?", "?"]);
        settings(json!({"model": "opus"}));
        assert_eq!(
            proxied(false).shown(),
            ["claude-opus-5-7", "Opus 5.7", "medium"]
        );
        // An alias may stand for another by then too.
        let started = &proxied(true).answers()[0];
        assert_eq!(started.model.as_deref(), Some("opus"));
        assert_eq!(started.effort_on(Some("claude-opus-5-7")), None);
        // The settings may send it to another account.
        settings(json!({"env": {"ANTHROPIC_API_KEY": "k"}}));
        assert_eq!(proxied(false).shown()[0], "claude-opus-5-7");
        assert_eq!(proxied(true).shown()[0], "?");
        // Claude told nothing yet: the first listed, which a start names.
        settings(json!({}));
        list(Value::Null);
        assert_eq!(proxied(false).shown()[..2], ["claude-opus-5-7", "Opus 5.7"]);
        assert_eq!(proxied(true).shown()[0], "?");
    }

    #[test]
    fn the_highest_file_that_sets_a_models_effort_decides() {
        let config = signed_in();
        let config = config.path();
        let folder = tempfile::tempdir().unwrap();
        let settings = |value: Value| write(config.join("settings.json"), value);
        let effort = |asked: Asked, model: &str| {
            let last = asked.answers().pop().unwrap();
            last.effort_on(Some(model)).unwrap().to_owned()
        };
        // The user's own file's level holds for older models alone.
        settings(json!({"effortLevel": "low"}));
        assert_eq!(effort(Asked::of(config), "claude-opus-5-6"), "medium");
        assert_eq!(effort(Asked::of(config), "claude-sonnet-5"), "low");
        settings(json!({"modelSettings": {"claude-opus-5-6": {"effortLevel": "high"}}}));
        assert_eq!(effort(Asked::of(config), "claude-opus-5-6"), "high");
        let there = || Asked {
            folder: Some(folder.path()),
            ..Asked::of(config)
        };
        assert_eq!(there().answers().len(), 1);
        write(
            folder.path().join(".claude/settings.json"),
            json!({"effortLevel": "xhigh"}),
        );
        assert_eq!(effort(there(), "claude-opus-5-6"), "xhigh");
        assert_eq!(effort(Asked::of(config), "claude-opus-5-6"), "high");
        let managed = folder.path().join("managed.json");
        write(managed.clone(), json!({"maxEffortLevel": "medium"}));
        let capped = Asked {
            managed: Some(managed),
            ..there()
        };
        assert_eq!(effort(capped, "claude-opus-5-6"), "medium");
    }

    #[test]
    fn a_worktree_takes_its_main_checkouts_local_settings() {
        let config = signed_in();
        let folder = tempfile::tempdir().unwrap();
        let (main, tree) = (folder.path().join("main"), folder.path().join("tree"));
        fs::create_dir_all(&tree).unwrap();
        let git = format!("gitdir: {}/.git/worktrees/tree\n", main.display());
        fs::write(tree.join(".git"), git).unwrap();
        write(
            main.join(".claude/settings.local.json"),
            json!({"model": "claude-sonnet-5"}),
        );
        let there = Asked {
            folder: Some(&tree),
            ..Asked::of(config.path())
        };
        assert_eq!(there.shown()[0], "claude-sonnet-5");
    }
}
