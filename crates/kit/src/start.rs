//! A new agent's start as both apps show it in its chat: the words, the
//! spinner, Retry, and whether the composer queues (`Topic::start`).
use serde::Serialize;
use vendetta_app_wire::{Start, StartPhase};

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
    let run = steps.iter().any(|step| step == "enroll");
    let title = match step {
        "create" if run => "Starting the run…",
        "enroll" => "Waiting for its machine…",
        "linked" => "Preparing the project there…",
        "clone" => "Cloning the project…",
        _ => "Making the sandbox…",
    };
    let far = (steps.len() > 1).then(|| format!("Step {} of {}", at + 1, steps.len()));
    Some((title.into(), far))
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
                None => (format!("Starting the {who}…"), slow),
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
