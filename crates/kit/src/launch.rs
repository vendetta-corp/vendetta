//! Starting an agent as both apps word and decide it: the places a project's
//! agent can start on, what `agents create` names for one, the projects a
//! search finds, a typed model's check, what a model and effort pick keeps
//! across providers, and what a change or a deletion says. Its cases are
//! `fixtures/kit/launch.json`.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use vendetta_app_wire::{AUTO, PlaceKind, ProjectPlace, ProjectRefusal};

use crate::agent_toasts::AgentToast;

/// The worker's own place.
pub const HOST: &str = "host";

/// The computer Vendetta runs on, where nothing names it.
pub const THIS_COMPUTER: &str = "This computer";

/// A place as a picker names it: on a coordinator a worker by its name and a
/// sandbox as "build on vm"; on a direct pairing the worker's own as "This computer".
pub fn place_title(place: &str) -> String {
    if place == HOST {
        return THIS_COMPUTER.into();
    }
    if place == AUTO {
        return "Auto".into();
    }
    match place.split_once('/') {
        Some((worker, sandbox)) => format!("{sandbox} on {worker}"),
        None => place.into(),
    }
}

fn is_sandbox(place: &ProjectPlace) -> bool {
    place.kind == Some(PlaceKind::Sandbox)
}

fn is_new_sandbox(place: &ProjectPlace) -> bool {
    is_sandbox(place) && place.checkout.is_none()
}

/// Whether it makes a new run: a machine a plugin starts for the agent.
pub fn is_new_run(place: &ProjectPlace) -> bool {
    place.kind == Some(PlaceKind::Run)
}

/// A kind of run (`ProjectChoices::runs`) in words; its mark is the app's to draw.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct RunWords {
    pub kind: String,
    /// "Acme run".
    pub name: String,
}

/// The kind of a new run's place: its last part.
fn run_kind(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or(place)
}

/// "New Acme run", by its kind's own name.
fn new_run_name(place: &str, runs: &[RunWords]) -> String {
    let kind = run_kind(place);
    match runs.iter().find(|run| run.kind == kind) {
        Some(run) => format!("New {}", run.name),
        None => format!("New {kind} run"),
    }
}

/// The kind of the run a worker's name says it is: `KIND-NAME`.
fn named_run<'a>(worker: &str, runs: &'a [RunWords]) -> Option<&'a RunWords> {
    runs.iter().find(|run| {
        let name = worker.strip_prefix(run.kind.as_str());
        name.is_some_and(|name| name.starts_with('-') && !name.contains('/'))
    })
}

/// The run `name` typed for a new one on `place`, as a worker is named.
pub fn typed_run(place: &str, name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| run_place(run_kind(place), name))
}

/// The place `create` takes for a new run on `place`: with a `name` typed the
/// run of that name, else one named after the project.
pub fn run_place(place: &str, name: &str) -> String {
    match name.trim() {
        "" => place.into(),
        name => format!("{place}-{name}"),
    }
}

/// The longest name a run's worker may have, its kind included.
const RUN_NAME_MOST: usize = 63;

/// Why no run on `place` can have the `name` typed (docs/protocol.md,
/// "Projects"); none when it can, or nothing is typed.
pub fn run_name_problem(place: &str, name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let most = RUN_NAME_MOST.saturating_sub(run_kind(place).len() + 1);
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        Some("A run's name has only a-z, 0-9 and -.".into())
    } else if name.ends_with('-') {
        Some("A run's name cannot end with -.".into())
    } else if name.len() > most {
        Some(format!("A run's name is at most {most} characters."))
    } else {
        None
    }
}

/// The worker a place is on, or a new run is made by; none for the one
/// Vendetta runs on.
fn host_name(place: &ProjectPlace) -> Option<&str> {
    if is_sandbox(place) || is_new_run(place) {
        place.on.as_deref()
    } else {
        (place.place != HOST).then_some(place.place.as_str())
    }
}

/// A folder as people read it, with the home folder as `~`.
pub fn short_path(path: &str) -> String {
    for home in ["/home/", "/Users/"] {
        if let Some(rest) = path.strip_prefix(home) {
            let end = rest.find('/').unwrap_or(rest.len());
            if end > 0 {
                return format!("~{}", &rest[end..]);
            }
        }
    }
    path.into()
}

/// The computer whose turn it is, once an agent starts.
fn is_auto(place: &ProjectPlace) -> bool {
    place.place == AUTO
}

/// Whether an agent can start there: in Chats, any place that does not refuse.
pub fn starts(place: &ProjectPlace, chats: bool) -> bool {
    place.refused.is_none()
        && (place.checkout.is_some() || place.clonable || (chats && !is_new_run(place)))
}

/// What a start there does, or why it cannot.
pub fn status(place: &ProjectPlace, chats: bool) -> String {
    if is_auto(place) {
        let here = place.reason.clone();
        return here.unwrap_or_else(|| "Your computers in turn".into());
    }
    if place.refused.is_none() {
        if is_new_run(place) && place.clonable {
            return "Starts one for this agent".into();
        }
        if chats && !is_new_run(place) {
            return "In a folder of its own there".into();
        }
        if let Some(checkout) = &place.checkout {
            return format!("In {}", short_path(checkout));
        }
        if place.clonable {
            return if is_sandbox(place) {
                "Made first, with its own clone"
            } else {
                "Clones it there first"
            }
            .into();
        }
    }
    if let Some(reason) = place
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        return reason.into();
    }
    match place.refused {
        Some(ProjectRefusal::ProjectNoCheckout) => "No checkout there, and it cannot be cloned",
        Some(ProjectRefusal::ProjectUnreachable) => "Its remote does not answer from there",
        Some(ProjectRefusal::WorkerUnreachable) => "Not reachable now",
        Some(ProjectRefusal::PlaceUnknown) => "No longer listed",
        Some(ProjectRefusal::ProjectUnknown) => "No such project",
        None if is_new_run(place) => "None can be made now",
        None => "No checkout there",
    }
    .into()
}

/// A place as a picker and the new chat show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PlaceView {
    pub place: String,
    /// The place as a picker titles it (`place_title`).
    pub title: String,
    /// Its name in a picker: a host by its title, a sandbox by its own name,
    /// one not made yet as "New sandbox for vendetta", a new run as "New Acme run".
    pub name: String,
    /// The computer it is on, by its worker's name; none for the one Vendetta
    /// runs on, which an app names when it knows how, and for a new run.
    pub host: Option<String>,
    /// The sandbox beside its computer: "vendetta", "new sandbox".
    pub sandbox_name: Option<String>,
    /// Where a sandbox is, then its system and tags: "Sandbox on mac · Linux".
    pub detail: String,
    /// What starting there brings about first, or why it cannot, under the
    /// new agent's choices; empty when there is neither.
    pub note: String,
    /// What a start there does, or why it cannot, in a picker's row.
    pub status: String,
    pub starts: bool,
    pub sandbox: bool,
    pub new_sandbox: bool,
    /// The kind of the new run it makes, or of the run it was until that
    /// ended, whose mark it is drawn with in the icon's place.
    pub run: Option<String>,
    /// It can be its project's default: a new run is asked for each time.
    pub can_be_default: bool,
    /// Its icon: `auto`, `sandbox`, `laptop` (a Mac), or `desktop`.
    pub glyph: String,
}

/// How `place` reads for an agent of `of`, one of its places or one it lists
/// no more.
pub fn place_view(place: &ProjectPlace, of: &LaunchProject) -> PlaceView {
    let (project, chats, runs) = (of.name.as_str(), of.chats, of.runs.as_slice());
    let sandbox = is_sandbox(place);
    let new_sandbox = is_new_sandbox(place);
    let new_run = is_new_run(place);
    let name = if new_run {
        new_run_name(&place.place, runs)
    } else if !sandbox {
        place_title(&place.place)
    } else if new_sandbox {
        format!("New sandbox for {project}")
    } else {
        place
            .place
            .rsplit('/')
            .next()
            .unwrap_or(&place.place)
            .into()
    };
    let host = match is_auto(place) {
        true => Some(name.clone()),
        false => host_name(place).map(str::to_owned),
    };
    let sandbox_name = sandbox.then(|| {
        if new_sandbox {
            "new sandbox".to_owned()
        } else {
            name.clone()
        }
    });
    let os = Some(crate::names::os_name(&place.os)).filter(|os| !os.is_empty());
    let at = sandbox.then(|| {
        let on = host.as_deref().unwrap_or("this computer");
        if new_sandbox {
            format!("On {on}")
        } else {
            format!("Sandbox on {on}")
        }
    });
    let from = host
        .as_ref()
        .filter(|_| {
            // Said only where another worker makes them too.
            new_run
                && of.places.iter().any(|other| {
                    is_new_run(other)
                        && other.place != place.place
                        && run_kind(&other.place) == run_kind(&place.place)
                })
        })
        .map(|on| format!("From {on}"));
    let tags = (!place.tags.is_empty()).then(|| place.tags.join(", "));
    let detail = [at, from, os, tags]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let starts = starts(place, chats);
    let status = status(place, chats);
    let note = if place.refused == Some(ProjectRefusal::WorkerUnreachable) {
        format!(
            "{} is unreachable",
            host.as_deref()
                .unwrap_or(if sandbox { &name } else { THIS_COMPUTER })
        )
    } else if place.refused == Some(ProjectRefusal::PlaceUnknown) {
        // A sandbox often has its project's name, so it says which it is.
        if sandbox && !new_sandbox {
            format!("Sandbox {name} is no longer listed")
        } else {
            format!("{name} is no longer listed")
        }
    } else if !starts {
        format!("Can't start here: {status}")
    } else if chats || place.checkout.is_some() || is_auto(place) {
        String::new()
    } else if new_sandbox {
        format!("Makes a sandbox for {project} first")
    } else if new_run {
        format!("Starts a {} first", name.replacen("New", "new", 1))
    } else {
        format!("Clones {project} there first")
    };
    let glyph = if is_auto(place) {
        "auto"
    } else if sandbox {
        "sandbox"
    } else if place.os == "macos" {
        "laptop"
    } else {
        "desktop"
    };
    PlaceView {
        place: place.place.clone(),
        title: if new_run {
            name.clone()
        } else {
            place_title(&place.place)
        },
        name,
        host: host.filter(|_| !new_run),
        sandbox_name,
        detail,
        note,
        status,
        starts,
        sandbox,
        new_sandbox,
        run: if new_run {
            Some(run_kind(&place.place).to_owned())
        } else if !sandbox && place.refused == Some(ProjectRefusal::PlaceUnknown) {
            named_run(&place.place, runs).map(|run| run.kind.clone())
        } else {
            None
        },
        can_be_default: !new_run,
        glyph: glyph.into(),
    }
}

/// A project a new agent can start in, as much of it as starting needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct LaunchProject {
    pub name: String,
    #[serde(default)]
    pub cwd: String,
    /// Its record's id; none for a shared project and an unlisted sandbox project.
    #[serde(default)]
    pub record: Option<String>,
    /// Another person's project, by its group here.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub default_place: String,
    #[serde(default)]
    pub places: Vec<ProjectPlace>,
    /// The kinds of run its places make.
    #[serde(default)]
    pub runs: Vec<RunWords>,
    /// One's own Chats.
    #[serde(default)]
    pub chats: bool,
    /// Who shares it.
    #[serde(default)]
    pub by: Option<String>,
    /// Its chats run in a sandbox: read only where it lists no place.
    #[serde(default)]
    pub sandbox: bool,
    /// Picked, and no longer listed since; a shared one's sharer may only be away.
    #[serde(default)]
    pub gone: bool,
    /// Its sharer shares it no more.
    #[serde(default)]
    pub unshared: bool,
}

impl LaunchProject {
    /// It with the place `auto` first, and its default unless `pinned`.
    pub fn with_auto(mut self, auto: ProjectPlace, pinned: bool) -> Self {
        self.places.insert(0, auto);
        if !pinned {
            self.default_place = AUTO.into();
        }
        self
    }

    /// Where an agent starts unless a place is picked: the default when
    /// listed, else the first; none for a shared project, and one that lists
    /// no place.
    fn default_shown(&self) -> Option<&ProjectPlace> {
        if self.group.is_some() {
            return None;
        }
        self.places
            .iter()
            .find(|p| p.place == self.default_place)
            .or_else(|| self.places.first())
    }

    /// The place shown for the pick `chosen`: that one, refused once it is no
    /// longer listed and as it was last `seen`, never another in its stead;
    /// with none picked, where an agent starts.
    pub fn shown(
        &self,
        chosen: Option<&str>,
        seen: Option<&ProjectPlace>,
    ) -> Option<Cow<'_, ProjectPlace>> {
        let Some(chosen) = chosen.filter(|_| self.group.is_none()) else {
            return self.default_shown().map(Cow::Borrowed);
        };
        if let Some(place) = self.places.iter().find(|p| p.place == chosen) {
            return Some(Cow::Borrowed(place));
        }
        // No computer that went: where an agent starts without it.
        if chosen == AUTO {
            return self.default_shown().map(Cow::Borrowed);
        }
        let mut place = seen
            .filter(|seen| seen.place == chosen)
            .cloned()
            .unwrap_or_else(|| {
                let on = chosen.split_once('/').map(|(worker, _)| worker.to_owned());
                ProjectPlace {
                    place: chosen.into(),
                    kind: on.is_some().then_some(PlaceKind::Sandbox),
                    on,
                    os: String::new(),
                    tags: Vec::new(),
                    checkout: None,
                    clonable: false,
                    refused: None,
                    reason: None,
                }
            });
        let made_there = is_sandbox(&place) || is_new_run(&place);
        // A run's machine goes with it: one no longer listed ended.
        let ended = !made_there && named_run(&place.place, &self.runs).is_some();
        let gone = ended || made_there && self.reaches(place.on.as_deref());
        place.refused = Some(if gone {
            ProjectRefusal::PlaceUnknown
        } else {
            ProjectRefusal::WorkerUnreachable
        });
        place.reason = None;
        Some(Cow::Owned(place))
    }

    /// Its places as a picker lists them: hosts, a new run after them, then
    /// sandboxes, each in the order given.
    pub fn views(&self) -> Vec<PlaceView> {
        let mut places: Vec<&ProjectPlace> = self.places.iter().collect();
        places.sort_by_key(|place| (is_sandbox(place), is_new_run(place)));
        let view = |place| place_view(place, self);
        places.into_iter().map(view).collect()
    }

    /// Whether the computer `on`, this one when none, is listed and answers.
    fn reaches(&self, on: Option<&str>) -> bool {
        self.places.iter().any(|p| {
            !is_sandbox(p)
                && !is_new_run(p)
                && p.place == on.unwrap_or(HOST)
                && p.refused != Some(ProjectRefusal::WorkerUnreachable)
        })
    }

    /// Whether an agent on `shown` starts in a sandbox: by that place's kind,
    /// and by the project's own only where it lists none.
    pub fn in_sandbox(&self, shown: Option<&ProjectPlace>) -> bool {
        self.group.is_some() || shown.map_or(self.sandbox, is_sandbox)
    }

    /// Whether starting here asks where: one's own record with more than one place.
    pub fn offers_places(&self) -> bool {
        !self.chats && self.group.is_none() && self.record.is_some() && self.places.len() > 1
    }

    /// Whether a new agent picks a place: one's own record, or Chats, with more than one.
    pub fn picks_place(&self) -> bool {
        (self.chats || (self.group.is_none() && self.record.is_some())) && self.places.len() > 1
    }

    /// What `create` names for an agent on `chosen`: a shared project its
    /// name, folder, and group; a record its id and the place shown, the
    /// default too, so a change of it elsewhere moves no start; Chats that
    /// lists no place nothing; a project with no record its name and folder.
    pub fn create_args(&self, chosen: Option<&str>) -> Value {
        if let Some(group) = &self.group {
            return json!({"project": self.name, "cwd": self.cwd, "group": group});
        }
        // Auto picked, and no longer offered, is where an agent starts without it.
        let listed = |place: &&str| *place != AUTO || self.places.iter().any(is_auto);
        let shown = chosen
            .filter(listed)
            .or_else(|| self.default_shown().map(|p| p.place.as_str()));
        if self.chats {
            return match shown {
                Some(place) => {
                    json!({"project_id": self.record.as_deref().unwrap_or("chats"), "place": place})
                }
                None => json!({}),
            };
        }
        let Some(record) = &self.record else {
            return json!({"project": self.name, "cwd": self.cwd});
        };
        let mut args = Map::new();
        args.insert("project_id".into(), record.as_str().into());
        if let Some(shown) = shown {
            args.insert("place".into(), shown.into());
        }
        Value::Object(args)
    }
}

/// The projects matching `query` in their name or folder, ignoring case and
/// accents, by index: names that start with it, then names that contain it,
/// then folders as people read them (`~` for home) that do, each in the order given.
/// Without a query, all of them in that order.
pub fn search(projects: &[(String, String)], query: &str) -> Vec<u32> {
    let needle = crate::fold::fold(query.trim());
    if needle.is_empty() {
        return (0..projects.len() as u32).collect();
    }
    let mut ranked: Vec<(u8, u32)> = projects
        .iter()
        .enumerate()
        .filter_map(|(index, (name, cwd))| {
            let name = crate::fold::fold(name);
            let rank = if name.starts_with(&needle) {
                0
            } else if name.contains(&needle) {
                1
            } else if crate::fold::fold(&short_path(cwd)).contains(&needle) {
                2
            } else {
                return None;
            };
            Some((rank, index as u32))
        })
        .collect();
    ranked.sort();
    ranked.into_iter().map(|(_, index)| index).collect()
}

/// Why the worker would refuse a typed model; none when it takes it (or
/// nothing is typed): one word, no control characters, not starting with
/// `-`, at most 256 bytes.
pub fn model_problem(typed: &str) -> Option<String> {
    let model = typed.trim();
    if model.is_empty() {
        return None;
    }
    if model.len() > 256 {
        return Some("A model name is at most 256 bytes.".into());
    }
    if model.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("A model name is one word.".into());
    }
    if model.starts_with('-') {
        return Some("A model name cannot start with -.".into());
    }
    None
}

/// A typed model as the worker takes it; none when it is empty or refused.
pub fn typed_model(typed: &str) -> Option<String> {
    let model = typed.trim();
    (!model.is_empty() && model_problem(model).is_none()).then(|| model.to_owned())
}

/// A model and effort picked; none is the provider's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitLaunchPick {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

/// What a pick keeps when the provider changes: everything for the same
/// provider, else a model the new one suggests and an effort it takes.
pub fn kept_pick(
    pick: &KitLaunchPick,
    same: bool,
    models: &[String],
    efforts: &[String],
) -> KitLaunchPick {
    if same {
        return pick.clone();
    }
    KitLaunchPick {
        model: pick.model.clone().filter(|model| models.contains(model)),
        effort: pick
            .effort
            .clone()
            .filter(|effort| efforts.contains(effort)),
    }
}

/// What an unset choice shows: "Default", with the config's fallback when there is one.
pub fn default_label(fallback: Option<&str>) -> String {
    match fallback.filter(|f| !f.is_empty()) {
        Some(fallback) => format!("Default ({fallback})"),
        None => "Default".into(),
    }
}

/// What the owner is told once a running agent took another model or
/// effort, or will once its turn ends. `model` is as its picker names it.
pub fn choice_summary(model: Option<&str>, effort: Option<&str>, queued: bool) -> String {
    let pair = [
        model.map(str::to_owned),
        effort.map(|e| format!("{e} effort")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    if queued {
        format!("Switches to {pair} when this turn ends")
    } else {
        format!("Now on {pair}")
    }
}

/// What a manager's agents of a provider run on: each chosen part, else the
/// fallback's marked as the default, else the provider's own.
pub fn team_summary(pick: &KitLaunchPick, fallback: &KitLaunchPick) -> String {
    let model = pick
        .model
        .clone()
        .or_else(|| fallback.model.as_ref().map(|m| format!("{m} (default)")))
        .unwrap_or_else(|| "its default model".into());
    let effort = pick
        .effort
        .as_ref()
        .map(|e| format!("{e} effort"))
        .or_else(|| {
            fallback
                .effort
                .as_ref()
                .map(|e| format!("{e} effort (default)"))
        })
        .unwrap_or_else(|| "its default effort".into());
    format!("{model}, {effort}")
}

/// Deleting agents' chats, as the confirmation and its toast say it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DeletionWords {
    /// "Delete Release?", "Delete 3 chats?".
    pub question: String,
    /// What goes, and what stays.
    pub message: String,
}

pub fn deletion_words(titles: &[String]) -> DeletionWords {
    let question = match titles {
        [one] => format!("Delete {one}?"),
        _ => format!("Delete {} chats?", titles.len()),
    };
    let message = if titles.len() > 1 {
        "This deletes the chats and their history in Vendetta, with their Telegram topics and Discord channels. Files on disk stay."
    } else {
        "This deletes the chat and its history in Vendetta, with its Telegram topics and Discord channels. Files on disk stay."
    };
    DeletionWords {
        question,
        message: message.into(),
    }
}

/// A chat the owner deleted, as the toast names it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DeletedChat {
    pub title: String,
    /// Why what its agent was doing goes on without it (the answer's `continues`).
    #[serde(default)]
    pub continues: Option<String>,
}

/// A chat whose deletion waits for its computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct WaitingChat {
    pub title: String,
    /// Its computer's name (the answer's `computer`).
    #[serde(default)]
    pub computer: Option<String>,
    /// The owner keeps it, as far as is known here.
    #[serde(default)]
    pub kept: bool,
}

/// A chat the owner chose to delete that was not, or may not have been.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct StayedChat {
    pub title: String,
    pub why: String,
    /// Whether it was deleted is not known, as `why` says.
    #[serde(default)]
    pub uncertain: bool,
}

/// Titles in a sentence: "a", "a and b", "a, b and 3 more".
fn named(titles: &[&str]) -> String {
    match titles {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] if titles.len() <= 3 => format!("{} and {last}", first.join(", ")),
        _ => format!("{} and {} more", titles[..2].join(", "), titles.len() - 2),
    }
}

/// Why each of several chats stayed, those of one reason together.
fn stayed_words(stayed: &[StayedChat]) -> Vec<String> {
    let mut reasons: Vec<(&str, bool, Vec<&str>)> = Vec::new();
    for chat in stayed {
        // The rest may well have been.
        let why = chat.why.trim_end();
        let why = why.strip_suffix(" Nothing was deleted.").unwrap_or(why);
        let why = why.strip_suffix('.').unwrap_or(why);
        match reasons
            .iter_mut()
            .find(|(said, uncertain, _)| *said == why && *uncertain == chat.uncertain)
        {
            Some((.., titles)) => titles.push(&chat.title),
            None => reasons.push((why, chat.uncertain, vec![&chat.title])),
        }
    }
    reasons
        .into_iter()
        .map(|(why, uncertain, titles)| {
            let names = named(&titles);
            match (uncertain, titles.len()) {
                (true, _) => format!("{names}: {why}."),
                (false, 1) => format!("{names} was not deleted: {why}."),
                (false, _) => format!("{names} were not deleted: {why}."),
            }
        })
        .collect()
}

/// Which chats go once their computers are back, those of one computer together.
fn waiting_words(waiting: &[WaitingChat]) -> Vec<String> {
    let mut computers: Vec<(&WaitingChat, Vec<&str>)> = Vec::new();
    for chat in waiting {
        let same = |of: &&mut (&WaitingChat, _)| {
            (&of.0.computer, of.0.kept) == (&chat.computer, chat.kept)
        };
        match computers.iter_mut().find(same) {
            Some((_, titles)) => titles.push(&chat.title),
            None => computers.push((chat, vec![&chat.title])),
        }
    }
    (computers.into_iter())
        .map(|(chat, titles)| {
            let one = titles.len() == 1;
            let computer = chat.computer.as_deref();
            let computer = computer.unwrap_or(if one {
                "its computer"
            } else {
                "their computer"
            });
            let kept = match (chat.kept, one) {
                (false, _) => "",
                (true, true) => ", unless it is still kept",
                (true, false) => ", unless they are still kept",
            };
            format!(
                "{} will be deleted when {computer} is back{kept}",
                named(&titles)
            )
        })
        .collect()
}

/// The toast once deletions are done: how many went, which wait for their
/// computers, which of several stayed and why, and whose work goes on, named
/// among several.
pub fn deletion_outcome(
    deleted: &[DeletedChat],
    waiting: &[WaitingChat],
    stayed: &[StayedChat],
) -> AgentToast {
    let total = deleted.len() + waiting.len() + stayed.len();
    let mut text = match (stayed, deleted) {
        _ if !waiting.is_empty() => {
            let waits = waiting_words(waiting);
            if let (1, [], []) = (waits.len(), stayed, deleted) {
                waits.concat()
            } else {
                let gone =
                    (!deleted.is_empty()).then(|| format!("Deleted {} of {total}.", deleted.len()));
                let waits = waits.into_iter().map(|words| words + ".");
                let said: Vec<_> = (gone.into_iter().chain(waits))
                    .chain(stayed_words(stayed))
                    .collect();
                said.join(" ")
            }
        }
        ([], [one]) => format!("Deleted {}", one.title),
        ([], _) => format!("Deleted {} chats", deleted.len()),
        ([one], []) => one.why.clone(),
        (_, []) => stayed_words(stayed).join(" "),
        _ => format!(
            "Deleted {} of {total}. {}",
            deleted.len(),
            stayed_words(stayed).join(" ")
        ),
    };
    let mut goes_on = false;
    for chat in deleted {
        let Some(why) = chat.continues.as_deref().filter(|why| !why.is_empty()) else {
            continue;
        };
        goes_on = true;
        text += if text.ends_with('.') { " " } else { ". " };
        if total > 1 {
            text += &format!("{}: ", chat.title);
        }
        text += why;
    }
    let tone = match stayed {
        [_, ..] => "error",
        [] if goes_on => "warning",
        [] => "done",
    };
    AgentToast {
        text,
        tone: tone.into(),
        stays: goes_on || !waiting.is_empty() || (total > 1 && !stayed.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct PlaceCase {
        place: ProjectPlace,
        project: String,
        #[serde(default)]
        runs: Vec<RunWords>,
        #[serde(default)]
        chats: bool,
        /// The project's other places.
        #[serde(default)]
        beside: Vec<ProjectPlace>,
        view: Value,
    }

    #[derive(Deserialize)]
    struct ArgsCase {
        name: String,
        project: LaunchProject,
        chosen: Option<String>,
        args: Value,
        #[serde(default)]
        offers: Option<bool>,
        #[serde(default)]
        picks: Option<bool>,
    }

    #[derive(Deserialize)]
    struct SearchCase {
        projects: Vec<(String, String)>,
        query: String,
        found: Vec<u32>,
    }

    #[derive(Deserialize)]
    struct ModelCase {
        typed: String,
        problem: Option<String>,
        model: Option<String>,
    }

    #[derive(Deserialize)]
    struct DeletionCase {
        deleted: Vec<DeletedChat>,
        #[serde(default)]
        waiting: Vec<WaitingChat>,
        stayed: Vec<StayedChat>,
        toast: (String, String),
        /// It stays as long as a warning.
        #[serde(default)]
        stays: bool,
    }

    #[derive(Deserialize)]
    struct RunNameCase {
        place: String,
        typed: String,
        becomes: Option<String>,
        problem: Option<String>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        titles: Vec<[String; 2]>,
        paths: Vec<[String; 2]>,
        places: Vec<PlaceCase>,
        run_names: Vec<RunNameCase>,
        args: Vec<ArgsCase>,
        search: Vec<SearchCase>,
        models: Vec<ModelCase>,
        deletions: Vec<DeletionCase>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../fixtures/kit/launch.json")).unwrap()
    }

    #[test]
    fn places_read_as_the_fixture_says() {
        let fixture = fixture();
        for [place, title] in fixture.titles {
            assert_eq!(place_title(&place), title);
        }
        for [path, short] in fixture.paths {
            assert_eq!(short_path(&path), short);
        }
        for case in fixture.places {
            let project = LaunchProject {
                name: case.project,
                runs: case.runs,
                chats: case.chats,
                places: case.beside,
                ..LaunchProject::default()
            };
            let view = place_view(&case.place, &project);
            let got = serde_json::to_value(view).unwrap();
            for (key, want) in case.view.as_object().unwrap() {
                assert_eq!(&got[key], want, "{}: {key}", case.place.place);
            }
        }
    }

    #[test]
    fn a_picker_lists_hosts_then_a_new_run_then_sandboxes() {
        let place = |place: &str, kind: &str| json!({"place": place, "kind": kind, "os": "", "tags": [], "clonable": true});
        let project: LaunchProject = serde_json::from_value(json!({"name": "shop", "places": [
            place("acme", "run"), place("shop", "sandbox"), place("host", "host"),
            place("vm", "host"),
        ]}))
        .unwrap();
        let views = project.views();
        let read = |view: &PlaceView| (view.place.clone(), view.can_be_default);
        assert_eq!(
            views.iter().map(read).collect::<Vec<_>>(),
            [
                ("host", true),
                ("vm", true),
                ("acme", false),
                ("shop", true)
            ]
            .map(|(place, default)| (place.to_owned(), default))
        );
    }

    #[test]
    fn a_run_is_named_as_its_worker_may_be() {
        for case in fixture().run_names {
            let problem = run_name_problem(&case.place, &case.typed);
            assert_eq!(problem, case.problem, "{:?}", case.typed);
            let becomes = problem
                .is_none()
                .then(|| run_place(&case.place, &case.typed));
            assert_eq!(becomes, case.becomes, "{:?}", case.typed);
        }
        // Its kind counts: `github-` and 56 more are 63.
        let longest = "a".repeat(56);
        assert_eq!(run_name_problem("desk/github", &longest), None);
        assert_eq!(
            run_name_problem("desk/github", &(longest + "a")).as_deref(),
            Some("A run's name is at most 56 characters.")
        );
    }

    #[test]
    fn create_names_what_the_fixture_says() {
        for case in fixture().args {
            assert_eq!(
                case.project.create_args(case.chosen.as_deref()),
                case.args,
                "{}",
                case.name
            );
            if let Some(offers) = case.offers {
                assert_eq!(case.project.offers_places(), offers, "{}", case.name);
            }
            if let Some(picks) = case.picks {
                assert_eq!(case.project.picks_place(), picks, "{}", case.name);
            }
        }
    }

    #[test]
    fn search_ranks_as_the_fixture_says() {
        for case in fixture().search {
            assert_eq!(
                search(&case.projects, &case.query),
                case.found,
                "{}",
                case.query
            );
        }
    }

    #[test]
    fn typed_models_are_checked_as_the_worker_checks_them() {
        for case in fixture().models {
            assert_eq!(model_problem(&case.typed), case.problem, "{:?}", case.typed);
            assert_eq!(typed_model(&case.typed), case.model, "{:?}", case.typed);
        }
    }

    #[test]
    fn deletions_say_what_went() {
        for case in fixture().deletions {
            let said = deletion_outcome(&case.deleted, &case.waiting, &case.stayed);
            assert_eq!(said.stays, case.stays, "{}", said.text);
            assert_eq!((said.text, said.tone), case.toast);
        }
        let one = deletion_words(&["Release".into()]);
        assert_eq!(one.question, "Delete Release?");
        assert!(one.message.starts_with("This deletes the chat and its"));
        assert_eq!(
            deletion_words(&["a".into(), "b".into()]).question,
            "Delete 2 chats?"
        );
    }

    #[test]
    fn a_pick_keeps_what_the_new_provider_takes() {
        let pick = KitLaunchPick {
            model: Some("opus".into()),
            effort: Some("high".into()),
        };
        assert_eq!(kept_pick(&pick, true, &[], &[]), pick);
        let kept = kept_pick(&pick, false, &["sonnet".into()], &["high".into()]);
        assert_eq!(
            kept,
            KitLaunchPick {
                model: None,
                effort: Some("high".into())
            }
        );
        assert_eq!(
            choice_summary(Some("Opus"), Some("high"), true),
            "Switches to Opus, high effort when this turn ends"
        );
        assert_eq!(
            choice_summary(None, Some("low"), false),
            "Now on low effort"
        );
        assert_eq!(default_label(Some("high")), "Default (high)");
        assert_eq!(default_label(None), "Default");
        let fallback = KitLaunchPick {
            model: Some("sonnet".into()),
            effort: None,
        };
        assert_eq!(
            team_summary(&KitLaunchPick::default(), &fallback),
            "sonnet (default), its default effort"
        );
        assert_eq!(team_summary(&pick, &fallback), "opus, high effort");
    }
}
