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

/// The start as both apps show it, at `now_ms`.
pub fn start_view(start: &Start, now_ms: i64) -> KitStartView {
    let who = if start.manager { "manager" } else { "agent" };
    let slow = now_ms - start.since_ms >= SLOW_AFTER_MS;
    let (phase, title, detail, tone, spinner) = match start.phase {
        StartPhase::Launching => (
            "launching",
            format!("Starting the {who}…"),
            slow.then(|| "This is taking longer than usual.".to_owned()),
            "quiet",
            true,
        ),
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
