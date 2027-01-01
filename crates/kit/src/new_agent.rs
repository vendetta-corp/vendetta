//! A new agent's form, for both apps: from what the owner picked, what it
//! shows, what it refuses and why, and what `agents create` names, so that
//! what the form shows is what it sends. Its cases are
//! `fixtures/kit/new_agent.json`.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use vendetta_app_wire::{
    AUTO, AgentLogin, Harness, LaunchOptions, LaunchProvider, PlaceKind, ProjectPlace, StartDefault,
};

use crate::launch::{self, HOST, KitLaunchPick, LaunchProject, PlaceView, THIS_COMPUTER};
use crate::logins::{self, KitLoginEntry};
use crate::placement;
use crate::start_defaults::{self, KitStartDefault, Spot};
use crate::words::provider_name;

/// What the owner picked so far.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct NewAgentAsk {
    pub project: Option<LaunchProject>,
    /// The place picked; none is the project's default.
    pub place: Option<String>,
    /// That place as the project last listed it, which words it once it is gone.
    pub seen: Option<ProjectPlace>,
    /// The name typed for the new run a place makes; empty is its project's.
    pub run_name: String,
    /// The workers that are runs, by name: each decides its login itself.
    pub run_workers: Vec<String>,
    /// The harness picked; empty is the server's default.
    pub provider: String,
    /// The harness the form shows, which a tap on a row starts: a sandbox's
    /// may not be the one picked. Read by `rows`.
    pub shown: Option<String>,
    /// The harness the login, model, effort and team below were picked for.
    pub picked_for: String,
    pub login: Option<AgentLogin>,
    pub pick: KitLaunchPick,
    pub team: KitLaunchPick,
    pub manager: bool,
    /// It joins a manager's team, which chose these by harness.
    pub in_team: Option<HashMap<String, KitLaunchPick>>,
    /// What that team chose is not read yet: the form is not settled, and
    /// names nothing unpicked, which the worker takes from the team.
    pub team_unread: bool,
    /// Starting the Master, which is always regular.
    pub master: bool,
    /// The owner's choice of headless (`Some(true)` = Headless, `Some(false)` =
    /// Regular); `None` takes the computer's default.
    pub headless: Option<bool>,
    /// A harness or login the place refuses stays picked and starts nothing,
    /// saying why, as the chooser's keys step onto one; else it gives way.
    pub keep: bool,
    /// The app's own computer by name, when known.
    pub own: Option<String>,
}

/// The computer an agent starts on, in words, and its sandbox there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitHostWords {
    /// "vm", "This computer", "New Acme run"; for a shared project "Ana's sandbox".
    pub host: String,
    /// "shop", "new sandbox", or "sandbox" where its name is not known.
    pub sandbox: Option<String>,
    /// Both, as a screen reader says them: "vm, sandbox shop".
    pub said: String,
}

/// The name of the new run the place makes, as the form asks for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitRunName {
    /// The field's name.
    pub label: String,
    /// What it shows while empty.
    pub placeholder: String,
    /// Why the name typed cannot be one.
    pub problem: Option<String>,
}

/// A harness the form offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitHarnessChoice {
    /// Empty for the server's default.
    pub id: String,
    /// "Codex", "Default (Claude)".
    pub name: String,
    /// Why the place shown refuses it: it shows grayed.
    pub reason: Option<String>,
}

/// The Regular / Headless choice, when the chosen harness on the chosen
/// computer can run headless and the launch allows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitHeadless {
    /// Selected value: `true` for Headless, `false` for Regular.
    pub headless: bool,
    /// One line under the control saying what the selected value means.
    pub note: String,
}

/// The form for what was picked.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitNewAgent {
    /// Where it starts; none for a shared project and one that lists no place.
    pub place: Option<PlaceView>,
    /// The place picked is no longer among the project's: why, as a place's
    /// `refused` names it.
    pub lost: Option<String>,
    /// The place makes a new run, whose name may be typed.
    pub run: Option<KitRunName>,
    pub host: KitHostWords,
    /// It starts in a sandbox, which decides its login itself.
    pub sandbox: bool,
    pub harnesses: Vec<KitHarnessChoice>,
    /// The one of `harnesses` it starts with.
    pub provider: String,
    /// The harness that is, the default by its id; empty when none runs there.
    pub runs: String,
    /// The Login row, the login a start takes selected; empty in a sandbox and on a run.
    pub logins: Vec<KitLoginEntry>,
    /// The login picked gave way to that one.
    pub login_dropped: bool,
    /// The harness's models offered there, by index.
    pub models: Vec<u32>,
    pub pick: KitLaunchPick,
    pub team: KitLaunchPick,
    /// What it starts with for what `pick` leaves out, which `create` names.
    pub default: KitStartDefault,
    /// The efforts of the model it starts with; empty shows no effort.
    pub efforts: Vec<String>,
    /// The same of its team, for what `team` leaves out.
    pub team_default: KitStartDefault,
    pub team_efforts: Vec<String>,
    /// The Regular / Headless choice; none when not offered for this launch.
    pub headless: Option<KitHeadless>,
    /// What starting there brings about first, or why the project or place cannot.
    pub note: String,
    /// What the place's rules refuse, a line each.
    pub notes: Vec<String>,
    /// Why nothing starts as picked; none when Start does.
    pub refused: Option<String>,
    /// What `create` names of all this, as JSON.
    pub create: String,
    /// The options and harnesses are known, so picks this form dropped are gone.
    pub settled: bool,
}

/// A project's row in the form's list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitProjectRow {
    /// Where its agents start: "desk · sandbox shop", "Shared by Ana, in their sandbox".
    pub host: String,
    /// What starting there does in the folder's place: Chats' new folder, a clone first.
    pub status: Option<String>,
    /// Its folder as people read it.
    pub folder: String,
    /// All of it on one line.
    pub line: String,
    /// Why it cannot be picked: no place of it starts the harness picked.
    pub no_pick: Option<String>,
    /// Why a tap cannot start it at once, on its own place.
    pub no_start: Option<String>,
}

/// Words the form's two layouts share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitNewAgentWords {
    pub team_empty: String,
    /// Under a project's places, where it has a default to change.
    pub default_place: String,
    /// The Master's button, and its name for a screen reader.
    pub to_master: String,
    pub to_master_said: String,
}

pub fn words() -> KitNewAgentWords {
    KitNewAgentWords {
        team_empty: "No agents yet: it can start its own.".into(),
        default_place: "Change the default in the project's settings.".into(),
        to_master: "To Master".into(),
        to_master_said: "Send to Master".into(),
    }
}

const CHATS_NOTE: &str = "A new folder for each chat";
const REGULAR_NOTE: &str = "Runs in a terminal you can open.";
const HEADLESS_NOTE: &str = "Runs without a terminal. Lighter, and all in the apps.";

/// Whether `provider` can run headless on `place` (with `own` naming `host`),
/// and if so, whether headless is that computer's default (`true`) or regular
/// is (`false`).
fn headless_on(
    options: &LaunchOptions,
    place: &str,
    own: Option<&str>,
    provider: &str,
) -> Option<bool> {
    if provider.is_empty() {
        return None;
    }
    let map = start_defaults::at(&options.headless, place, own)?;
    map.get(provider).copied()
}

/// "Codex can't start here: Codex stays off the GPU box".
pub fn cannot_start(name: &str, reason: &str) -> String {
    format!("{name} can't start here: {reason}")
}

/// "Claude on mac can't be used here: The Mac keeps its Claude".
pub fn cannot_use(label: &str, reason: &str) -> String {
    format!("{label} can't be used here: {reason}")
}

fn shared_by(project: &LaunchProject) -> Option<&str> {
    project.group.as_ref()?;
    Some(project.by.as_deref().unwrap_or("someone"))
}

/// What every form and row reads: the server's options and harnesses.
struct Known<'a> {
    options: Option<&'a LaunchOptions>,
    harnesses: &'a [Harness],
}

impl Known<'_> {
    fn default_provider(&self) -> &str {
        self.options.map_or("", |options| &options.default_provider)
    }

    /// A pick by its harness's id.
    fn effective<'a>(&'a self, provider: &'a str) -> &'a str {
        if provider.is_empty() {
            self.default_provider()
        } else {
            provider
        }
    }

    fn name(&self, provider: &str) -> String {
        provider_name(self.harnesses, provider)
    }

    fn listed(&self, provider: &str) -> Option<&LaunchProvider> {
        self.options?
            .providers
            .iter()
            .find(|p| p.provider == provider)
    }

    /// The harnesses a sandbox runs.
    fn sandboxed(&self) -> Vec<&Harness> {
        self.harnesses
            .iter()
            .filter(|h| h.launchable && h.capabilities.iter().any(|c| c == "sandboxes"))
            .collect()
    }

    /// The harnesses a host runs, the `picked` one too until they are known.
    fn launchable(&self, picked: &str) -> Vec<String> {
        if self.options.is_none() && self.harnesses.is_empty() && !picked.is_empty() {
            return vec![picked.to_owned()];
        }
        match self.options {
            Some(options) => options
                .providers
                .iter()
                .map(|p| p.provider.clone())
                .collect(),
            None => self
                .harnesses
                .iter()
                .filter(|h| h.launchable)
                .map(|h| h.id.clone())
                .collect(),
        }
    }

    /// Why rules keep `provider` off `place`.
    fn denied(&self, place: Option<&str>, provider: &str) -> Option<String> {
        placement::denied(self.options?, place?, self.effective(provider))
    }

    /// Why the pick `provider` does not run in a sandbox.
    fn out_of_sandbox(&self, provider: &str) -> Option<String> {
        if self.harnesses.is_empty() {
            return None;
        }
        let sandboxed = self.sandboxed();
        if sandboxed.is_empty() {
            return Some("Its sandbox runs no agents".into());
        }
        if provider.is_empty() || sandboxed.iter().any(|h| h.id == provider) {
            return None;
        }
        let names: Vec<&str> = sandboxed.iter().map(|h| h.name.as_str()).collect();
        Some(format!("Its sandbox runs {} only", names.join(", ")))
    }
}

/// A place's `refused` as the wire names it.
fn refusal_name(place: &ProjectPlace) -> Option<String> {
    let name = serde_json::to_value(place.refused.as_ref()?).ok()?;
    name.as_str().map(str::to_owned)
}

/// The place rules read: this worker's host with no project, none in a shared
/// project or a sandbox no place names.
fn ruled(shown: Option<&ProjectPlace>, sandbox: bool) -> Option<&str> {
    match shown {
        Some(place) => Some(&place.place),
        None => (!sandbox).then_some(HOST),
    }
}

/// Why a project no longer listed starts nothing.
fn gone(project: &LaunchProject) -> Option<String> {
    project.gone.then(|| match shared_by(project) {
        Some(_) if project.unshared => format!("{} is no longer shared with you", project.name),
        Some(by) => format!("{by}'s Vendetta is unreachable"),
        None => format!("{} is no longer listed", project.name),
    })
}

/// A share starts agents at the sharer's, never a manager: one's own projects take those.
fn own_only(project: &LaunchProject, manager: bool) -> Option<String> {
    (manager && shared_by(project).is_some())
        .then(|| "A manager starts in your own projects only".into())
}

fn host_words(
    project: Option<&LaunchProject>,
    place: Option<&PlaceView>,
    sandbox: bool,
    own: Option<&str>,
) -> KitHostWords {
    if let Some(by) = project.and_then(shared_by) {
        let host = format!("{by}'s sandbox");
        return KitHostWords {
            said: host.clone(),
            host,
            sandbox: None,
        };
    }
    let host = place
        .and_then(|place| match &place.run {
            Some(_) => Some(place.name.as_str()),
            None => place.host.as_deref(),
        })
        .or(own)
        .unwrap_or(THIS_COMPUTER);
    let inside = place
        .and_then(|place| place.sandbox_name.clone())
        .or_else(|| sandbox.then(|| "sandbox".to_owned()));
    let said = match &inside {
        Some(name) if name.ends_with("sandbox") => format!("{host}, {name}"),
        Some(name) => format!("{host}, sandbox {name}"),
        None => host.to_owned(),
    };
    KitHostWords {
        host: host.to_owned(),
        sandbox: inside,
        said,
    }
}

/// The places Auto could start an agent of `project` on, sandboxes too.
fn auto_places<'a>(project: Option<&'a LaunchProject>, ask: &NewAgentAsk) -> Vec<&'a ProjectPlace> {
    let chats = project.is_some_and(|p| p.chats);
    project
        .into_iter()
        .flat_map(|p| &p.places)
        .filter(|p| {
            p.place != AUTO
                && !launch::is_new_run(p)
                && !ask.run_workers.contains(&p.place)
                && launch::starts(p, chats)
        })
        .collect()
}

/// The form for `ask`.
pub fn new_agent(
    ask: &NewAgentAsk,
    options: Option<&LaunchOptions>,
    harnesses: &[Harness],
) -> KitNewAgent {
    let known = Known { options, harnesses };
    let own = ask.own.as_deref();
    let project = ask.project.as_ref();
    let shown = project.and_then(|p| p.shown(ask.place.as_deref(), ask.seen.as_ref()));
    let lost = match &shown {
        Some(Cow::Owned(place)) => refusal_name(place),
        _ => None,
    };
    let shown = shown.as_deref();
    let sandbox = project.is_some_and(|p| p.in_sandbox(shown));
    let place = project
        .zip(shown)
        .map(|(p, place)| launch::place_view(place, p));
    let ruled = ruled(shown, sandbox);
    let new_run = shown.filter(|place| launch::is_new_run(place));
    // No login is on a run: its worker takes the coordinator's.
    let on_run = place.as_ref().is_some_and(|place| place.run.is_some())
        || shown.is_some_and(|place| ask.run_workers.contains(&place.place));
    let run = new_run
        .filter(|_| place.as_ref().is_some_and(|place| place.starts))
        .map(|new_run| KitRunName {
            label: "Run name".into(),
            placeholder: "Run name, or the project's".into(),
            problem: launch::run_name_problem(&new_run.place, &ask.run_name),
        });
    // A worker already called what was typed takes the agent.
    let typed = new_run.and_then(|place| launch::typed_run(&place.place, &ask.run_name));
    let going = typed.as_ref().and_then(|name| {
        let project = project?;
        let listed = project.places.iter().find(|place| place.place == *name);
        let view = listed.map(|place| launch::place_view(place, project));
        (view.is_some() || ask.run_workers.contains(name)).then_some((name, view))
    });
    let host = host_words(project, place.as_ref(), sandbox, ask.own.as_deref());

    let offered: Vec<(String, String)> = if sandbox {
        known
            .sandboxed()
            .iter()
            .map(|h| (h.id.clone(), h.name.clone()))
            .collect()
    } else {
        let default = known.default_provider();
        let named = (!default.is_empty()).then(|| known.name(default));
        std::iter::once((String::new(), launch::default_label(named.as_deref())))
            .chain(known.launchable(&ask.provider).into_iter().map(|id| {
                let name = known.name(&id);
                (id, name)
            }))
            .collect()
    };
    let choices: Vec<KitHarnessChoice> = offered
        .into_iter()
        .map(|(id, name)| KitHarnessChoice {
            reason: known.denied(ruled, &id),
            id,
            name,
        })
        .collect();
    // The harness picked while it is offered there, else the default, else
    // Claude in a sandbox, else the first; each only where the rules let it.
    let order = if sandbox {
        [ask.provider.as_str(), known.default_provider(), "claude"]
    } else {
        [ask.provider.as_str(), "", ""]
    };
    let listed = |id: &str| choices.iter().find(|choice| choice.id == id);
    let held = listed(&ask.provider).filter(|_| ask.keep);
    let allowed = order
        .iter()
        .filter_map(|id| listed(id))
        .chain(&choices)
        .find(|choice| choice.reason.is_none());
    let chosen = held
        .or(allowed)
        .or_else(|| order.iter().find_map(|id| listed(id)).or(choices.first()));
    let provider = chosen.map(|choice| choice.id.clone()).unwrap_or_default();
    let runs = if chosen.is_some() {
        known.effective(&provider).to_owned()
    } else {
        String::new()
    };

    let same = known.effective(&ask.picked_for) == runs;
    // The computer by its name, or none where nothing names it.
    let computer = place
        .as_ref()
        .and_then(|place| place.host.as_deref())
        .or(ask.own.as_deref());
    let mut entries = match (options, ruled) {
        // The computer Auto picks takes its own.
        (Some(options), Some(place)) if !sandbox && !on_run && place != AUTO => {
            logins::row(options, place, &runs, computer)
        }
        _ => Vec::new(),
    };
    let kept = ask.login.as_ref().filter(|_| same).and_then(|login| {
        entries
            .iter()
            .position(|entry| (entry.allowed || ask.keep) && entry.is(login))
    });
    if let Some(kept) = kept {
        for (index, entry) in entries.iter_mut().enumerate() {
            entry.selected = index == kept;
        }
    }
    let taken = entries.iter().find(|entry| entry.selected);

    let models = known.listed(&runs).map_or(&[][..], |p| &p.models);
    let on_login = match (options, taken) {
        (Some(options), Some(login)) => {
            logins::models(options, &runs, &login.provider, &login.source)
        }
        _ => (0..models.len() as u32).collect(),
    };
    let ids: Vec<String> = models.iter().map(|model| model.id.clone()).collect();
    let efforts = harnesses
        .iter()
        .find(|h| h.id == runs)
        .map_or(&[][..], |h| &h.efforts);
    let mut pick = launch::kept_pick(&ask.pick, same, &ids, efforts);
    // A suggested model another login runs gives way; a typed one stays.
    if let Some(model) = &pick.model
        && ids.contains(model)
        && !on_login.iter().any(|index| ids[*index as usize] == *model)
    {
        pick.model = None;
    }
    let mut team = launch::kept_pick(&ask.team, same, &ids, efforts);

    // What it starts with where nothing is picked, on each computer it may go to.
    let folder = match shown {
        Some(place) => place.checkout.as_deref(),
        None => project.map(|p| p.cwd.as_str()),
    };
    let login = taken.and_then(|login| login.login());
    let each: Vec<&StartDefault> = match (options, ruled) {
        (Some(options), Some(AUTO)) => auto_places(project, ask)
            .into_iter()
            .filter(|place| known.denied(Some(&place.place), &runs).is_none())
            .filter_map(|place| {
                let spot = Spot {
                    place: &place.place,
                    folder: place.checkout.as_deref(),
                };
                start_defaults::on(options, own, &runs, &spot, None)
            })
            .collect(),
        (Some(options), Some(place)) => {
            let spot = Spot { place, folder };
            start_defaults::on(options, own, &runs, &spot, login.as_ref())
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    };
    // Its team's settings, as the worker reads them. A shared project's are its sharer's.
    let of = project.filter(|p| p.group.is_none());
    let team_set = start_defaults::team_settings(options, &runs, of.map(|p| p.name.as_str()));
    let set_for = match &ask.in_team {
        Some(chosen) => {
            let chosen = chosen.get(&runs).cloned().unwrap_or_default();
            let model = chosen.model.as_ref().or(team_set.model.as_ref());
            let effort = chosen.effort.as_ref().or(team_set.effort.as_ref());
            KitLaunchPick {
                model: model.cloned(),
                effort: effort.cloned(),
            }
        }
        None => KitLaunchPick::default(),
    };
    let typed_model = pick.model.as_deref().and_then(launch::typed_model);
    let of = start_defaults::Offered {
        options,
        own,
        provider: &runs,
        models,
        on_login: &on_login,
        efforts,
    };
    let default = if ask.team_unread {
        KitStartDefault::default()
    } else {
        start_defaults::unpicked(&of, &each, &set_for, typed_model.as_deref())
    };
    // With no model named, none of its efforts is known either.
    let efforts_of = |model: Option<&str>| {
        model.map_or_else(Vec::new, |model| {
            start_defaults::offered(efforts, models, Some(model))
        })
    };
    let offers = efforts_of(typed_model.as_deref().or(default.model.as_deref()));
    let team_model = team.model.as_deref().and_then(launch::typed_model);
    let team_default = start_defaults::unpicked(&of, &each, &team_set, team_model.as_deref());
    let team_started = team_model.as_deref().or(team_default.model.as_deref());
    let team_offers = efforts_of(team_started);
    // An effort the model it was picked for took, and this one does not.
    // Which model that is, a team not read yet does not say.
    pick.effort = pick
        .effort
        .filter(|effort| ask.team_unread || offers.contains(effort));
    team.effort = team.effort.filter(|effort| team_offers.contains(effort));
    let headless = if project.is_none()
        || ask.master
        || sandbox
        || project.and_then(shared_by).is_some()
        || runs.is_empty()
    {
        None
    } else if let (Some(options), Some(place)) = (options, ruled) {
        let default = if place == AUTO {
            // On Auto: not offered when any place it could go to is a sandbox;
            // otherwise offered when every eligible host computer supports headless,
            // defaulting to Headless only when every one of them defaults to headless.
            let hosts = auto_places(project, ask);
            let sandbox = |place: &&ProjectPlace| place.kind == Some(PlaceKind::Sandbox);
            if hosts.is_empty() || hosts.iter().any(sandbox) {
                None
            } else {
                let defaults: Option<Vec<bool>> = hosts
                    .iter()
                    .map(|candidate| {
                        headless_on(options, &candidate.place, ask.own.as_deref(), &runs)
                    })
                    .collect();
                defaults.map(|all| all.into_iter().all(|d| d))
            }
        } else {
            headless_on(options, place, ask.own.as_deref(), &runs)
        };
        default.map(|default_headless| {
            let selected = ask.headless.unwrap_or(default_headless);
            KitHeadless {
                headless: selected,
                note: if selected {
                    HEADLESS_NOTE.into()
                } else {
                    REGULAR_NOTE.into()
                },
            }
        })
    } else {
        None
    };

    let mut notes = Vec::new();
    for choice in choices.iter().filter(|choice| !choice.id.is_empty()) {
        if let Some(reason) = &choice.reason {
            notes.push(cannot_start(&choice.name, reason));
        }
    }
    let harness_denied = chosen.and_then(|choice| choice.reason.as_deref());
    if harness_denied.is_none() {
        notes.extend(entries.iter().filter_map(|login| {
            let reason = login.reason.as_deref()?;
            Some(cannot_use(&login.label, reason))
        }));
    }
    let blocked = project
        .and_then(|project| gone(project).or_else(|| own_only(project, ask.manager)))
        .or_else(|| {
            let place = place.as_ref()?;
            (!place.starts).then(|| place.note.clone())
        })
        .or_else(|| {
            let (_, view) = going.as_ref()?;
            view.as_ref()
                .filter(|view| !view.starts)
                .map(|view| view.note.clone())
        });
    let note = blocked
        .clone()
        .or_else(|| Some(format!("The agent joins {}", going.as_ref()?.0)))
        .or_else(|| place.as_ref().map(|place| place.note.clone()))
        .unwrap_or_default();
    let problem = |pick: &KitLaunchPick| pick.model.as_deref().and_then(launch::model_problem);
    let refused = if project.is_none() {
        Some("Choose a project first".into())
    } else {
        blocked
            .or_else(|| run.as_ref()?.problem.clone())
            .or_else(|| sandbox.then(|| known.out_of_sandbox("")).flatten())
            .or_else(|| harness_denied.map(|reason| cannot_start(&known.name(&runs), reason)))
            .or_else(|| {
                let login = taken?;
                Some(cannot_use(&login.label, login.reason.as_deref()?))
            })
            .or_else(|| problem(&pick))
            .or_else(|| ask.manager.then(|| problem(&team)).flatten())
    };

    let mut create = match project.map(|p| p.create_args(ask.place.as_deref())) {
        Some(Value::Object(args)) => args,
        _ => Map::new(),
    };
    if let Some(new_run) = new_run
        && create.contains_key("place")
    {
        let named = launch::run_place(&new_run.place, &ask.run_name);
        create.insert("place".into(), named.into());
    }
    if !provider.is_empty() {
        create.insert("provider".into(), provider.as_str().into());
    }
    // What it shows is what starts, on whichever computer.
    create.extend(set(&KitLaunchPick {
        model: typed_model.or_else(|| default.model.clone()),
        effort: pick.effort.clone().or_else(|| default.effort.clone()),
    }));
    if let Some(login) = taken {
        create.insert(
            "login".into(),
            json!({"provider": login.provider, "source": login.source}),
        );
    }
    let set_team = set(&team);
    if ask.manager && !set_team.is_empty() && !runs.is_empty() {
        create.insert("team".into(), json!({ runs.as_str(): set_team }));
    }
    if let Some(ref choice) = headless {
        create.insert(
            "placement".into(),
            if choice.headless { "headless" } else { "tmux" }.into(),
        );
    }
    KitNewAgent {
        place,
        lost,
        run,
        host,
        sandbox,
        provider,
        runs,
        login_dropped: ask.login.is_some() && kept.is_none(),
        models: on_login,
        pick,
        team,
        default,
        efforts: offers,
        team_default,
        team_efforts: team_offers,
        headless,
        note,
        notes,
        refused,
        create: Value::Object(create).to_string(),
        settled: options.is_some() && !harnesses.is_empty() && !ask.team_unread,
        harnesses: choices,
        logins: entries,
    }
}

/// The parts of a pick `create` names.
fn set(pick: &KitLaunchPick) -> Map<String, Value> {
    let model = pick.model.as_deref().and_then(launch::typed_model);
    let effort = pick.effort.clone().filter(|effort| !effort.is_empty());
    [("model", model), ("effort", effort)]
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.into())))
        .collect()
}

/// Each project's row, for the harness picked and the one shown in `ask`; its
/// project and place are not read: a row speaks for its own.
pub fn rows(
    projects: &[LaunchProject],
    ask: &NewAgentAsk,
    options: Option<&LaunchOptions>,
    harnesses: &[Harness],
) -> Vec<KitProjectRow> {
    let known = Known { options, harnesses };
    projects
        .iter()
        .map(|project| row(project, ask, &known))
        .collect()
}

fn row(project: &LaunchProject, ask: &NewAgentAsk, known: &Known) -> KitProjectRow {
    let shown = project.shown(None, None);
    let shown = shown.as_deref();
    let view = shown.map(|place| launch::place_view(place, project));
    let sandbox = project.in_sandbox(shown);
    let words = host_words(Some(project), view.as_ref(), sandbox, ask.own.as_deref());
    let folder = launch::short_path(&project.cwd);
    let (host, status, folder) = if let Some(by) = shared_by(project) {
        (
            format!("Shared by {by}, in their sandbox"),
            None,
            String::new(),
        )
    } else {
        let host = match words.sandbox.as_deref() {
            Some("sandbox") => format!("{} · sandbox", words.host),
            Some(name) => format!("{} · sandbox {name}", words.host),
            None => words.host,
        };
        // Its folder is another host's while the one it starts on has none.
        let status = if project.chats {
            Some(CHATS_NOTE.to_owned())
        } else {
            view.as_ref()
                .filter(|_| shown.is_some_and(|place| place.checkout.is_none()))
                .map(|view| view.status.clone())
        };
        (host, status, folder)
    };
    let end = status.as_deref().unwrap_or(&folder);
    let line = if end.is_empty() {
        host.clone()
    } else {
        format!("{host} · {end}")
    };
    let own_only = own_only(project, ask.manager);
    // Another of its places may still take the pick.
    let no_pick = own_only.clone().or_else(|| {
        takes_not(project, shown, &ask.provider, known).filter(|_| {
            project
                .places
                .iter()
                .all(|place| takes_not(project, Some(place), &ask.provider, known).is_some())
        })
    });
    KitProjectRow {
        host,
        status,
        folder,
        line,
        no_pick,
        no_start: own_only.or_else(|| {
            stops(
                project,
                shown,
                ask.shown.as_deref().unwrap_or(&ask.provider),
                known,
            )
        }),
    }
}

/// Why nothing starts in `project` at `place`, whatever the harness.
fn cannot(project: &LaunchProject, place: Option<&ProjectPlace>) -> Option<String> {
    gone(project).or_else(|| {
        let view = launch::place_view(place?, project);
        (!view.starts).then_some(view.note)
    })
}

/// Why the form at `place` cannot keep the pick `provider`: the default gives
/// way to a harness the place takes, a pick does not.
fn takes_not(
    project: &LaunchProject,
    place: Option<&ProjectPlace>,
    provider: &str,
    known: &Known,
) -> Option<String> {
    let sandbox = project.in_sandbox(place);
    let ruled = ruled(place, sandbox);
    let gives_way = provider.is_empty()
        && !sandbox
        && cannot(project, place).is_none()
        && known
            .launchable("")
            .iter()
            .any(|id| known.denied(ruled, id).is_none());
    stops(project, place, provider, known).filter(|_| !gives_way)
}

/// Why `provider`, as picked, starts nothing in `project` at `place`.
fn stops(
    project: &LaunchProject,
    place: Option<&ProjectPlace>,
    provider: &str,
    known: &Known,
) -> Option<String> {
    let sandbox = project.in_sandbox(place);
    let ruled = ruled(place, sandbox);
    cannot(project, place)
        .or_else(|| sandbox.then(|| known.out_of_sandbox(provider)).flatten())
        .or_else(|| {
            // A sandbox left to choose runs one it can.
            if sandbox && provider.is_empty() {
                let mut reasons = known.sandboxed().into_iter().map(|h| {
                    known
                        .denied(ruled, &h.id)
                        .map(|reason| cannot_start(&h.name, &reason))
                });
                let first = reasons.next()??;
                return reasons.all(|reason| reason.is_some()).then_some(first);
            }
            let reason = known.denied(ruled, provider)?;
            Some(cannot_start(
                &known.name(known.effective(provider)),
                &reason,
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        ask: NewAgentAsk,
        /// The parts of the form it holds, each as it must be.
        form: Map<String, Value>,
        create: Value,
    }

    #[derive(Deserialize)]
    struct RowCase {
        name: String,
        project: LaunchProject,
        #[serde(default)]
        provider: String,
        #[serde(default)]
        shown: Option<String>,
        #[serde(default)]
        manager: bool,
        row: Map<String, Value>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        options: LaunchOptions,
        harnesses: Vec<Harness>,
        forms: Vec<Case>,
        rows: Vec<RowCase>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../fixtures/kit/new_agent.json")).unwrap()
    }

    /// The form's value at a key; `harnesses` as `id: reason`, `logins` as
    /// the one selected.
    fn part(form: &Value, key: &str) -> Value {
        match key {
            "harnesses" => form[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| (h["id"].as_str().unwrap().to_owned(), h["reason"].clone()))
                .collect::<Map<_, _>>()
                .into(),
            "logins" => form[key]
                .as_array()
                .unwrap()
                .iter()
                .find(|login| login["selected"] == true)
                .map_or(Value::Null, |login| login["label"].clone()),
            "place" => form[key]["place"].clone(),
            "said" => form["host"]["said"].clone(),
            "run_problem" => form["run"]["problem"].clone(),
            _ => form[key].clone(),
        }
    }

    #[test]
    fn the_form_shows_and_sends_what_the_fixture_says() {
        let fixture = fixture();
        for case in fixture.forms {
            let form = new_agent(&case.ask, Some(&fixture.options), &fixture.harnesses);
            let shown = serde_json::to_value(&form).unwrap();
            for (key, want) in &case.form {
                assert_eq!(&part(&shown, key), want, "{}: {key}", case.name);
            }
            let create: Value = serde_json::from_str(&form.create).unwrap();
            assert_eq!(create, case.create, "{}", case.name);
        }
    }

    #[test]
    fn a_row_speaks_for_its_own_project() {
        let fixture = fixture();
        for case in fixture.rows {
            let ask = NewAgentAsk {
                provider: case.provider,
                shown: case.shown,
                manager: case.manager,
                own: Some("desk".into()),
                ..NewAgentAsk::default()
            };
            let rows = rows(
                &[case.project],
                &ask,
                Some(&fixture.options),
                &fixture.harnesses,
            );
            let row = serde_json::to_value(&rows[0]).unwrap();
            for (key, want) in &case.row {
                assert_eq!(&row[key], want, "{}: {key}", case.name);
            }
        }
    }

    /// A row can be started exactly where its project's own form starts the
    /// harness shown, and picked exactly where one of its places' forms starts
    /// the one picked.
    #[test]
    fn a_row_takes_what_its_forms_start() {
        let fixture = fixture();
        for case in fixture.rows {
            let starts = |place: Option<&str>, provider: &str, gives_way: bool| {
                let ask = NewAgentAsk {
                    project: Some(case.project.clone()),
                    place: place.map(str::to_owned),
                    provider: provider.to_owned(),
                    manager: case.manager,
                    ..NewAgentAsk::default()
                };
                let form = new_agent(&ask, Some(&fixture.options), &fixture.harnesses);
                let kept =
                    form.provider == provider || provider.is_empty() && (gives_way || form.sandbox);
                form.refused.is_none() && kept
            };
            let ask = NewAgentAsk {
                provider: case.provider.clone(),
                shown: case.shown.clone(),
                manager: case.manager,
                ..NewAgentAsk::default()
            };
            let row = &rows(
                std::slice::from_ref(&case.project),
                &ask,
                Some(&fixture.options),
                &fixture.harnesses,
            )[0];
            let shown = case.shown.as_deref().unwrap_or(&case.provider);
            assert_eq!(
                row.no_start.is_none(),
                starts(None, shown, false),
                "{}: started",
                case.name
            );
            let picked = starts(None, &case.provider, true)
                || case
                    .project
                    .places
                    .iter()
                    .any(|place| starts(Some(&place.place), &case.provider, true));
            assert_eq!(row.no_pick.is_none(), picked, "{}: picked", case.name);
        }
    }

    /// Before the options and harnesses are read, the pick stands and nothing
    /// is said to be dropped.
    #[test]
    fn until_the_options_are_known_the_pick_stands() {
        let ask = NewAgentAsk {
            project: Some(LaunchProject {
                name: "shop".into(),
                record: Some("p1".into()),
                sandbox: true,
                ..LaunchProject::default()
            }),
            provider: "codex".into(),
            ..NewAgentAsk::default()
        };
        let form = new_agent(&ask, None, &[]);
        assert!(!form.settled);
        assert_eq!(form.refused, None);
        let host = NewAgentAsk {
            project: Some(LaunchProject {
                sandbox: false,
                ..ask.project.clone().unwrap()
            }),
            ..ask
        };
        assert_eq!(new_agent(&host, None, &[]).provider, "codex");
    }

    /// What nobody picked is shown by name wherever it is known, and sent as
    /// what was shown.
    #[test]
    fn the_unpicked_model_and_effort_are_those_it_starts_with() {
        let mut fixture = fixture();
        let options: Value = json!({
            "providers": [
                {"provider": "claude", "team": {"effort": "max"}, "models": [
                    {"id": "opus", "name": "Opus"},
                    {"id": "sonnet", "name": "Sonnet"},
                ], "logins": [
                    {"provider": "claude", "source": "own", "label": "Claude"},
                    {"provider": "claude", "source": "coordinator", "label": "Claude"},
                ], "default_login": {"provider": "claude", "source": "own"}},
                {"provider": "agy", "team": {}, "models": [
                    {"id": "neon", "name": "Neon", "efforts": ["low", "high"]},
                    {"id": "helium", "name": "Helium", "efforts": ["low", "medium"]},
                    {"id": "conductor", "name": "Conductor", "efforts": []},
                ]},
                {"provider": "omp", "team": {}, "models": []},
            ],
            "default_provider": "claude",
            "project_teams": {"shop": {"claude": {"model": "sonnet"}}},
            "defaults": {
                "desk": {
                    "claude": [
                        {"model": "opus", "efforts": {"opus": "high", "sonnet": "low"}},
                        {"model": "sonnet", "efforts": {"sonnet": "low"}, "folder": "/w/shop"},
                        {"model": "house", "name": "House", "effort": "low",
                            "login": {"provider": "claude", "source": "coordinator"}},
                    ],
                    "agy": [{"model": "neon", "efforts": {"neon": "high", "helium": "medium"}}],
                },
                "mac": {"claude": [{"model": "opus", "efforts": {"opus": "max"}}]},
            },
            "ephemeral_after_ms": 1,
        });
        let options: LaunchOptions = serde_json::from_value(options).unwrap();
        let agy = fixture
            .harnesses
            .iter_mut()
            .find(|h| h.id == "agy")
            .unwrap();
        agy.launchable = true;
        agy.capabilities.push("launch".into());
        agy.efforts = ["low", "medium", "high"].map(str::to_owned).to_vec();

        let ask = |ask: Value| -> NewAgentAsk {
            let mut whole = json!({"own": "desk"});
            whole
                .as_object_mut()
                .unwrap()
                .extend(ask.as_object().unwrap().clone());
            serde_json::from_value(whole).unwrap()
        };
        let shop = |place: &str, checkout: &str| {
            json!({"name": "shop", "cwd": checkout, "record": "p1", "default_place": place,
            "places": [
                {"place": AUTO, "kind": "host", "os": "", "tags": [], "clonable": true},
                    {"place": "desk", "kind": "host", "os": "linux", "tags": [], "clonable": false, "checkout": checkout},
                {"place": "mac", "kind": "host", "os": "macos", "tags": [], "clonable": false, "checkout": checkout},
            ]})
        };
        let all = ["low", "high", "max"];
        // Each: the ask, the model and effort unpicked, the efforts, and what is sent.
        type Case<'a> = (
            Value,
            [Option<&'a str>; 2],
            &'a [&'a str],
            [Option<&'a str>; 2],
        );
        let cases: Vec<Case> = vec![
            (
                json!({}),
                [Some("Opus"), Some("high")],
                &all,
                [Some("opus"), Some("high")],
            ),
            // Another model starts at its own effort.
            (
                json!({"pick": {"model": "sonnet"}}),
                [Some("Opus"), Some("low")],
                &all,
                [Some("sonnet"), Some("low")],
            ),
            (
                json!({"pick": {"model": "sonnet", "effort": "max"}}),
                [Some("Opus"), Some("low")],
                &all,
                [Some("sonnet"), Some("max")],
            ),
            // Its project's own, its computer's, and the login's.
            (
                json!({"project": shop("desk", "/w/shop")}),
                [Some("Sonnet"), Some("low")],
                &all,
                [Some("sonnet"), Some("low")],
            ),
            (
                json!({"project": shop("desk", "/w/shop"), "place": "mac"}),
                [Some("Opus"), Some("max")],
                &all,
                [Some("opus"), Some("max")],
            ),
            (
                json!({"login": {"provider": "claude", "source": "coordinator"}}),
                [Some("House"), Some("low")],
                &all,
                [Some("house"), Some("low")],
            ),
            // Auto: the first computer's, where as many say another.
            (
                json!({"project": shop(AUTO, "/w/other")}),
                [Some("Opus"), Some("high")],
                &all,
                [Some("opus"), Some("high")],
            ),
            // The efforts are the model's own.
            (
                json!({"provider": "agy"}),
                [Some("Neon"), Some("high")],
                &["low", "high"],
                [Some("neon"), Some("high")],
            ),
            (
                json!({"provider": "agy", "picked_for": "agy",
                    "pick": {"model": "helium", "effort": "high"}}),
                [Some("Neon"), Some("medium")],
                &["low", "medium"],
                [Some("helium"), Some("medium")],
            ),
            (
                json!({"provider": "agy", "picked_for": "agy",
                    "pick": {"model": "conductor", "effort": "high"}}),
                [Some("Neon"), None],
                &[],
                [Some("conductor"), None],
            ),
            // One that lists no model and says none.
            (json!({"provider": "omp"}), [None, None], &[], [None, None]),
            // A manager's agent: its team's choice, its project's, its harness's.
            (
                json!({"project": shop("desk", "/w/other"), "in_team": {"claude": {"effort": "max"}, "agy": {"model": "neon"}}}),
                [Some("Sonnet"), Some("max")],
                &all,
                [Some("sonnet"), Some("max")],
            ),
            // An effort of theirs that the model picked does not take is left out.
            (
                json!({"provider": "agy", "picked_for": "agy", "pick": {"model": "helium"},
                    "in_team": {"agy": {"model": "neon", "effort": "high"}}}),
                [Some("Neon"), Some("medium")],
                &["low", "medium"],
                [Some("helium"), Some("medium")],
            ),
            (
                json!({"in_team": {}}),
                [Some("Opus"), Some("max")],
                &all,
                [Some("opus"), Some("max")],
            ),
            // Until its team's choices are read, the worker takes them.
            (
                json!({"in_team": {}, "team_unread": true}),
                [None, None],
                &[],
                [None, None],
            ),
            (
                json!({"provider": "claude", "picked_for": "claude", "pick": {"effort": "low"},
                    "in_team": {}, "team_unread": true}),
                [None, None],
                &[],
                [None, Some("low")],
            ),
        ];
        for (asked, unpicked, efforts, sent) in cases {
            let form = new_agent(&ask(asked.clone()), Some(&options), &fixture.harnesses);
            let default = &form.default;
            let label = default.model.as_ref().map(|_| default.model_label.as_str());
            assert_eq!([label, default.effort.as_deref()], unpicked, "{asked}");
            assert_eq!(form.efforts, efforts, "{asked}");
            let create: Value = serde_json::from_str(&form.create).unwrap();
            let named = ["model", "effort"].map(|part| create[part].as_str());
            assert_eq!(named, sent, "{asked}");
        }

        // An effort the picked model does not take is never sent.
        let asked = ask(json!({"provider": "agy", "picked_for": "agy",
            "pick": {"model": "helium", "effort": "high"},
            "team": {"model": "conductor", "effort": "low"}, "manager": true}));
        let form = new_agent(&asked, Some(&options), &fixture.harnesses);
        assert_eq!((form.pick.effort, form.team.effort), (None, None));
        assert!(form.team_efforts.is_empty());

        // Those a running agent is offered, and when the options are asked again.
        let own = Some("desk");
        let offer = |id, model, team| {
            start_defaults::offer(Some(&options), &fixture.harnesses, id, model, team, own)
        };
        let offers = |id, model| offer(id, model, None).efforts;
        assert_eq!(offers("agy", None), ["low", "high"]);
        assert_eq!(offers("agy", Some("helium")), ["low", "medium"]);
        assert_eq!(offers("agy", Some("typed")), Vec::<String>::new());
        assert_eq!(offers("claude", Some("typed")), all);
        let team = |project| offer("claude", None, Some(project)).default;
        let said = |default: KitStartDefault| (default.model_label, default.effort);
        assert_eq!(said(team("shop")), ("Sonnet".into(), Some("low".into())));
        assert_eq!(said(team("")), ("Opus".into(), Some("max".into())));
        let up = fixture.harnesses.clone();
        let down = |id: &str| {
            let mut before = up.clone();
            before.iter_mut().for_each(|h| h.running &= h.id != id);
            before
        };
        let missing = |before: &[Harness], now: &[Harness]| {
            start_defaults::missing(Some(&options), before, now, own)
        };
        assert!(missing(&down("omp"), &up));
        // One that said it, one that goes, and one that ran and never says.
        assert!(!missing(&down("agy"), &up));
        assert!(!missing(&up, &down("omp")));
        assert!(!missing(&up, &up));
    }

    /// #1893: computers that differ, one without Claude, one that says nothing, and a sandbox Auto
    /// could make: the form still names a model and an effort, and sends both.
    #[test]
    fn auto_names_what_most_computers_start_with_whoever_is_silent() {
        let fixture = fixture();
        let says =
            |model: &str, effort: &str| json!([{"model": model, "efforts": {model: effort}}]);
        let form = |defaults: Value, rules: Value, more: Value| {
            let options = json!({
                "providers": [
                    {"provider": "claude", "team": {}, "models": [
                        {"id": "fable", "name": "Fable"},
                        {"id": "opus", "name": "Opus"},
                        {"id": "sonnet", "name": "Sonnet"},
                    ]},
                ],
                "default_provider": "claude", "ephemeral_after_ms": 1,
                "defaults": defaults, "placement": rules,
            });
            let options: LaunchOptions = serde_json::from_value(options).unwrap();
            let host = |name: &str| json!({"place": name, "kind": "host", "os": "linux", "tags": [], "clonable": true});
            let mut asked = json!({"own": "edge", "project": {
            "name": "shop", "cwd": "/w/shop", "record": "p1", "default_place": AUTO,
            "places": [
                host(AUTO), host("edge"), host("mini"), host("mac"), host("arch"), host("quiet"),
                {"place": "arch/shop", "kind": "sandbox", "on": "arch", "os": "linux", "tags": [], "clonable": true},
                {"place": "github", "kind": "run", "os": "", "tags": [], "clonable": true},
            ]}});
            let fields = asked.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            let asked: NewAgentAsk = serde_json::from_value(asked).unwrap();
            let form = new_agent(&asked, Some(&options), &fixture.harnesses);
            let create: Value = serde_json::from_str(&form.create).unwrap();
            let sent = ["model", "effort"].map(|part| create[part].as_str().unwrap().to_owned());
            let shown = [&form.pick.model, &form.pick.effort];
            let unpicked = [&form.default.model, &form.default.effort];
            for (at, sent) in sent.iter().enumerate() {
                assert_eq!(shown[at].as_ref().or(unpicked[at].as_ref()), Some(sent));
            }
            sent.join(" ")
        };
        let differ = json!({
            "edge": {"codex": says("gpt-6", "low")},
            "mini": {"claude": says("sonnet", "low")},
            "mac": {"claude": says("opus", "high")},
            "arch": {"claude": says("opus", "high")},
        });
        let none = || json!({});
        assert_eq!(form(differ.clone(), none(), none()), "opus high");
        // A sandbox, or a run, that says nothing is taken to do as the computers do.
        for place in ["arch/shop", "github", "quiet"] {
            let on = json!({"place": place});
            assert_eq!(form(differ.clone(), none(), on), "opus high", "{place}");
        }
        // One whose rules keep Claude off is not asked.
        let rules = json!({"mac": {"claude": {"reason": "No"}}});
        assert_eq!(form(differ.clone(), rules, none()), "sonnet low");
        let low = json!({"pick": {"effort": "low"}, "picked_for": "claude"});
        assert_eq!(form(differ, none(), low), "opus low");
        // Nobody says anything: the first listed.
        assert_eq!(form(none(), none(), none()), "fable high");
    }

    #[test]
    fn headless_choice_follows_harness_place_default_and_exclusions() {
        let mut fixture = fixture();
        fixture.options.headless = std::collections::HashMap::from([
            (
                "host".into(),
                std::collections::HashMap::from([("claude".into(), false)]),
            ),
            (
                "mac".into(),
                std::collections::HashMap::from([("claude".into(), true)]),
            ),
        ]);
        let host_place = |name: &str| ProjectPlace {
            place: name.into(),
            kind: Some(vendetta_app_wire::PlaceKind::Host),
            on: None,
            os: "linux".into(),
            tags: Vec::new(),
            checkout: Some("/w/shop".into()),
            clonable: true,
            refused: None,
            reason: None,
        };
        let sandbox_place = ProjectPlace {
            place: "shop".into(),
            kind: Some(vendetta_app_wire::PlaceKind::Sandbox),
            on: None,
            os: "linux".into(),
            tags: Vec::new(),
            checkout: Some("/w/shop".into()),
            clonable: false,
            refused: None,
            reason: None,
        };
        let project = |places: Vec<ProjectPlace>, default_place: &str| LaunchProject {
            name: "shop".into(),
            record: Some("p1".into()),
            default_place: default_place.into(),
            places,
            ..LaunchProject::default()
        };
        let create = |form: &KitNewAgent| -> Value { serde_json::from_str(&form.create).unwrap() };

        // Offered for Claude on host (default Regular): always sends placement: "tmux".
        let p = project(
            vec![host_place("host"), host_place("mac"), sandbox_place.clone()],
            "host",
        );
        let base = NewAgentAsk {
            project: Some(p.clone()),
            place: Some("host".into()),
            provider: "claude".into(),
            ..NewAgentAsk::default()
        };
        let form = new_agent(&base, Some(&fixture.options), &fixture.harnesses);
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: false,
                note: REGULAR_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "tmux");

        // Switching to Headless sends placement: "headless".
        let form = new_agent(
            &NewAgentAsk {
                headless: Some(true),
                ..base.clone()
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: true,
                note: HEADLESS_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "headless");

        // On mac (default Headless): initial pick is Headless and sends placement: "headless".
        let on_mac = NewAgentAsk {
            place: Some("mac".into()),
            ..base.clone()
        };
        let form = new_agent(&on_mac, Some(&fixture.options), &fixture.harnesses);
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: true,
                note: HEADLESS_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "headless");

        // Changing mac's pick to Regular sends placement: "tmux".
        let form = new_agent(
            &NewAgentAsk {
                headless: Some(false),
                ..on_mac
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: false,
                note: REGULAR_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "tmux");

        // Managers also get the choice, without touching their team model/effort.
        let manager_form = new_agent(
            &NewAgentAsk {
                manager: true,
                headless: Some(true),
                team: KitLaunchPick {
                    model: Some("opus".into()),
                    effort: Some("high".into()),
                },
                ..base.clone()
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(
            manager_form.headless,
            Some(KitHeadless {
                headless: true,
                note: HEADLESS_NOTE.into(),
            })
        );
        let manager_create = create(&manager_form);
        assert_eq!(manager_create["placement"], "headless");
        assert_eq!(
            manager_create["team"],
            json!({"claude": {"model": "opus", "effort": "high"}})
        );

        // Not offered with no project yet, for Codex, Master, sandbox, or older worker.
        for (label, ask) in [
            (
                "no project",
                NewAgentAsk {
                    project: None,
                    place: None,
                    headless: Some(true),
                    ..base.clone()
                },
            ),
            (
                "codex",
                NewAgentAsk {
                    provider: "codex".into(),
                    headless: Some(true),
                    ..base.clone()
                },
            ),
            (
                "master",
                NewAgentAsk {
                    master: true,
                    headless: Some(true),
                    ..base.clone()
                },
            ),
            (
                "sandbox",
                NewAgentAsk {
                    place: Some("shop".into()),
                    headless: Some(true),
                    ..base.clone()
                },
            ),
            (
                "old worker",
                NewAgentAsk {
                    project: Some(project(vec![host_place("oldbox")], "oldbox")),
                    place: Some("oldbox".into()),
                    headless: Some(true),
                    ..base.clone()
                },
            ),
        ] {
            let form = new_agent(&ask, Some(&fixture.options), &fixture.harnesses);
            assert_eq!(form.headless, None, "{label}");
            assert!(create(&form).get("placement").is_none(), "{label}");
        }

        // Auto when eligible hosts have mixed defaults (host: false, mac: true): offered with Regular default.
        let auto_mixed = project(
            vec![
                ProjectPlace::auto(false),
                host_place("host"),
                host_place("mac"),
            ],
            AUTO,
        );
        let ask_auto = NewAgentAsk {
            project: Some(auto_mixed),
            place: Some(AUTO.into()),
            ..base.clone()
        };
        let form = new_agent(&ask_auto, Some(&fixture.options), &fixture.harnesses);
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: false,
                note: REGULAR_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "tmux");
        let form = new_agent(
            &NewAgentAsk {
                headless: Some(true),
                ..ask_auto
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(create(&form)["placement"], "headless");

        // Auto when every eligible host defaults to headless: initial pick is Headless.
        let mut all_headless_options = fixture.options.clone();
        all_headless_options
            .headless
            .get_mut("host")
            .unwrap()
            .insert("claude".into(), true);
        let form = new_agent(
            &NewAgentAsk {
                project: Some(project(
                    vec![
                        ProjectPlace::auto(false),
                        host_place("host"),
                        host_place("mac"),
                    ],
                    AUTO,
                )),
                place: Some(AUTO.into()),
                ..base.clone()
            },
            Some(&all_headless_options),
            &fixture.harnesses,
        );
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: true,
                note: HEADLESS_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "headless");

        // Auto when an eligible place is a sandbox: not offered.
        let auto_with_sandbox = project(
            vec![
                ProjectPlace::auto(false),
                host_place("host"),
                host_place("mac"),
                sandbox_place.clone(),
            ],
            AUTO,
        );
        let form = new_agent(
            &NewAgentAsk {
                project: Some(auto_with_sandbox),
                place: Some(AUTO.into()),
                headless: Some(true),
                ..base.clone()
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(form.headless, None);
        assert!(create(&form).get("placement").is_none());

        // Auto when an older worker is among the candidates: not offered.
        let auto_old = project(
            vec![
                ProjectPlace::auto(false),
                host_place("host"),
                host_place("oldbox"),
            ],
            AUTO,
        );
        let form = new_agent(
            &NewAgentAsk {
                project: Some(auto_old),
                place: Some(AUTO.into()),
                headless: Some(true),
                ..base.clone()
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(form.headless, None);
        assert!(create(&form).get("placement").is_none());

        // Own computer named by its worker name ("desk") matches "host" in options.headless.
        let named_own = project(vec![host_place("desk")], "desk");
        let form = new_agent(
            &NewAgentAsk {
                project: Some(named_own),
                place: Some("desk".into()),
                own: Some("desk".into()),
                ..base
            },
            Some(&fixture.options),
            &fixture.harnesses,
        );
        assert_eq!(
            form.headless,
            Some(KitHeadless {
                headless: false,
                note: REGULAR_NOTE.into(),
            })
        );
        assert_eq!(create(&form)["placement"], "tmux");
    }
}
