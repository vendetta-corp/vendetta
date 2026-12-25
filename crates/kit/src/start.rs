//! A new agent's start as both apps show it in its chat: the words, the
//! spinner, Retry, and whether the composer queues (`Topic::start`).
use serde::Serialize;
use vendetta_app_wire::{RunKind, Start, StartPhase, WorkerAddress};

use crate::launch::place_title;

/// After this long launching or waiting, the start says it is slow.
pub const SLOW_AFTER_MS: i64 = 20_000;

/// What the chat shows of a start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitStartView {
    /// `launching`, `waiting`, `needs_you`, or `failed`.
    pub phase: String,
    /// The line beside the spinner or warning.
    pub title: String,
    /// The sentence under it, if any.
    pub detail: Option<String>,
    /// `quiet` while starting, `attention` while it needs the owner, `error` once failed.
    pub tone: String,
    pub spinner: bool,
    /// Offer Retry (`agents retry {topic}`).
    pub retry: bool,
    /// The composer adds to the chat's queue instead of sending.
    pub queues: bool,
}

/// What the job making an agent's place first is doing (`Start::steps`), and
/// how far it is where it has several steps: a run's, a clone's, a sandbox's.
fn making(start: &Start) -> Option<(String, Option<String>)> {
    let steps = &start.steps;
    let step = start.step.as_deref()?;
    let at = steps.iter().position(|known| known == step)?;
    let run = start.run.is_some() || steps.iter().any(|step| step == "enroll");
    let at_place = start.place.as_deref().map(place_title);
    let title = if run {
        let name = at_place
            .or_else(|| Some(format!("the {}", start.run.as_ref()?.name)))
            .unwrap_or_else(|| "the run".into());
        match step {
            "create" => format!("Starting {name}…"),
            "enroll" => format!("Waiting for {name}…"),
            _ => format!("Preparing the project on {name}…"),
        }
    } else if step == "clone" {
        format!("Cloning the project{}…", on(start))
    } else {
        let name = at_place.map(|name| format!(" {name}")).unwrap_or_default();
        format!("Making the sandbox{name}…")
    };
    let far = (steps.len() > 1).then(|| format!("Step {} of {}", at + 1, steps.len()));
    Some((title, far))
}

/// " on vm", " in shop on vm": where the agent starts, unless that is this
/// computer or a run with no name yet.
fn on(start: &Start) -> String {
    match start.place.as_deref() {
        Some(place) if place.contains('/') => format!(" in {}", place_title(place)),
        Some(place) => format!(" on {place}"),
        None => String::new(),
    }
}

/// Where a start's agent will run, as its chat names it once it does
/// (`place::Facts`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitStartPlace {
    /// Its computer; a run with no name yet by its kind, "Acme run".
    pub host: Option<String>,
    pub sandbox: Option<String>,
    /// The run `host` is, whose mark it is drawn with: the one made for the
    /// agent, or one going that it joins, which only the worker list tells.
    pub run: Option<RunKind>,
}

/// `workers` are those listed: off a coordinator there is no other, and a
/// place is a sandbox.
pub fn start_place(start: &Start, workers: &[WorkerAddress]) -> KitStartPlace {
    let listed = |name: &str| workers.iter().find(|worker| worker.name == name);
    let (host, sandbox) = match start.place.as_deref() {
        None => (start.run.as_ref().map(|run| run.name.clone()), None),
        Some(place) => match place.split_once('/') {
            Some((worker, sandbox)) => (Some(worker.to_owned()), Some(sandbox.to_owned())),
            None if start.run.is_some() || listed(place).is_some() => {
                (Some(place.to_owned()), None)
            }
            None => (None, Some(place.to_owned())),
        },
    };
    let run = start
        .run
        .as_ref()
        .or_else(|| listed(host.as_deref()?)?.run.as_ref())
        .cloned();
    KitStartPlace { host, sandbox, run }
}

/// The start as both apps show it from `from_ms` on, each view until the next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitTimedStart {
    pub from_ms: i64,
    pub view: KitStartView,
}

/// Every view the start shows as time passes, the first from always: an app
/// keeps them as the start changes and picks one as its clock ticks.
pub fn start_views(start: &Start) -> Vec<KitTimedStart> {
    let first = KitTimedStart {
        from_ms: i64::MIN,
        view: start_view(start, start.since_ms),
    };
    let slow_at = start.since_ms + SLOW_AFTER_MS;
    let slow = start_view(start, slow_at);
    if slow == first.view {
        return vec![first];
    }
    vec![
        first,
        KitTimedStart {
            from_ms: slow_at,
            view: slow,
        },
    ]
}

/// The start as both apps show it, at `now_ms`.
pub fn start_view(start: &Start, now_ms: i64) -> KitStartView {
    let who = if start.manager { "manager" } else { "agent" };
    let slow = now_ms - start.since_ms >= SLOW_AFTER_MS;
    let (phase, title, detail, tone, spinner) = match start.phase {
        StartPhase::Launching => {
            let slow = slow.then(|| "This is taking longer than usual.".to_owned());
            let (title, detail) = match making(start) {
                // How far it is says more than that it takes a while.
                Some((title, far)) => (title, far.or(slow)),
                None => (format!("Starting the {who}{}…", on(start)), slow),
            };
            ("launching", title, detail, "quiet", true)
        }
        StartPhase::Waiting => (
            "waiting",
            format!("Waiting for the {who} to take input…"),
            slow.then(|| "This is taking longer than usual.".to_owned()),
            "quiet",
            true,
        ),
        StartPhase::NeedsYou => (
            "needs_you",
            "Answer the prompt in its terminal".to_owned(),
            start.reason.clone(),
            "attention",
            true,
        ),
        StartPhase::Failed => (
            "failed",
            format!("The {who} didn't start"),
            start.reason.clone(),
            "error",
            false,
        ),
    };
    KitStartView {
        phase: phase.to_owned(),
        title,
        detail,
        tone: tone.to_owned(),
        spinner,
        retry: start.phase == StartPhase::Failed && start.retry,
        queues: true,
    }
}
