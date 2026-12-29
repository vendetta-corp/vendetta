//! Moving a chat to another of the owner's computers: which computers can take
//! it, whether a harness supports it, what the confirmation and banner say, and
//! how refusals (`copy_lacks`, `copy_unclear`, `project_unknown`) are handled.
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{Harness, WorkerAddress, WorkerState};

/// How long `copy_lacks` is asked again after stopping a live agent before showing it.
pub const COPY_LACKS_RETRY_MS: u32 = 20_000;
/// Delay between `copy_lacks` retries right after stopping an agent.
pub const COPY_LACKS_POLL_MS: u32 = 2_000;
/// Delay between status polls while a chat is moving.
pub const MOVE_POLL_MS: u32 = 2_000;

/// One linked computer of the owner's that a chat can move to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub id: String,
    pub name: String,
    pub os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// The banner shown in a chat while it moves to another computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Banner {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    pub cancel: String,
}

/// What a client does when `agents move` is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Decision {
    /// Its agent still runs and no stop was done yet: ask to stop it first.
    ConfirmStop,
    /// Right after stopping a live agent, ask again shortly for up to 20 s.
    Retry,
    /// Show the server's sentence with "Move anyway" (sending `knowing`) and "Cancel".
    ConfirmCopy { knowing: String, message: String },
    /// Offer the owner's projects so they can name the chat's project.
    PickProject { message: String },
    /// Show the server's refusal sentence.
    Failed { message: String },
}

/// The owner's linked computers without the one the chat is on.
pub fn targets(
    workers: &[WorkerAddress],
    topic_worker_id: Option<&str>,
    self_worker: Option<&str>,
) -> Vec<Target> {
    let here = topic_worker_id.or(self_worker);
    workers
        .iter()
        .filter(|w| w.state == WorkerState::Linked && w.run.is_none())
        .filter(|w| here.is_none_or(|id| w.id != id))
        .map(|w| Target {
            id: w.id.clone(),
            name: w.name.clone(),
            os: w.os.clone(),
            icon: w.icon.clone(),
        })
        .collect()
}

/// The name of the computer the chat is currently on, if known.
pub fn current_computer(
    workers: &[WorkerAddress],
    topic_worker_id: Option<&str>,
    topic_worker_name: Option<&str>,
    self_worker: Option<&str>,
) -> Option<String> {
    if let Some(name) = topic_worker_name.filter(|s| !s.is_empty()) {
        return Some(name.to_owned());
    }
    let here = topic_worker_id.or(self_worker)?;
    workers
        .iter()
        .find(|w| w.id == here)
        .map(|w| w.name.clone())
}

/// Whether the harness `provider` declares `transcript_cwd` and can move.
pub fn harness_moves(provider: Option<&str>, harnesses: &[Harness]) -> bool {
    let Some(provider) = provider else {
        return false;
    };
    harnesses
        .iter()
        .any(|h| h.id == provider && h.capabilities.iter().any(|c| c == "transcript_cwd"))
}

/// One sentence shown before stopping an idle agent to move its chat.
pub fn stop_sentence(to: &str) -> String {
    format!("The agent ends here and goes on at {to}.")
}

/// What a chat shows while it is moving to `to` from `from`.
pub fn banner(to: &str, from: Option<&str>, trouble: Option<&str>) -> Banner {
    Banner {
        title: format!("Moving to {to}…"),
        trouble: trouble
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        cancel: match from.filter(|s| !s.is_empty()) {
            Some(from) => format!("Stay on {from}"),
            None => "Cancel move".to_owned(),
        },
    }
}

/// Decides how to handle a refusal from `agents move`.
pub fn decide(
    reason: Option<&str>,
    message: &str,
    stopped_just_now: bool,
    elapsed_ms: u32,
) -> Decision {
    match reason {
        Some("chat_runs") if !stopped_just_now => Decision::ConfirmStop,
        Some("copy_lacks" | "chat_runs")
            if stopped_just_now && elapsed_ms < COPY_LACKS_RETRY_MS =>
        {
            Decision::Retry
        }
        Some("copy_lacks") => Decision::ConfirmCopy {
            knowing: "copy_lacks".to_owned(),
            message: message.to_owned(),
        },
        Some("copy_unclear") => Decision::ConfirmCopy {
            knowing: "copy_unclear".to_owned(),
            message: message.to_owned(),
        },
        Some("project_unknown") => Decision::PickProject {
            message: message.to_owned(),
        },
        _ => Decision::Failed {
            message: message.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_app_wire::RunKind;

    fn worker(id: &str, name: &str, state: WorkerState, run: bool) -> WorkerAddress {
        WorkerAddress {
            id: id.into(),
            name: name.into(),
            os: "linux".into(),
            icon: None,
            run: run.then(RunKind::default),
            url: None,
            state,
            needs_update: false,
        }
    }

    #[test]
    fn targets_keep_only_other_linked_owner_computers() {
        let workers = vec![
            worker("w1", "desk", WorkerState::Linked, false),
            worker("w2", "mini", WorkerState::Linked, false),
            worker("w3", "away", WorkerState::Unreachable, false),
            worker("w4", "run-1", WorkerState::Linked, true),
        ];
        let got = targets(&workers, Some("w1"), None);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "mini");
        // Falls back to self_worker when topic has no worker id.
        let got = targets(&workers, None, Some("w2"));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "desk");
    }

    #[test]
    fn harness_moves_requires_transcript_cwd() {
        let harnesses = vec![
            Harness {
                id: "claude".into(),
                name: "Claude".into(),
                logo: None,
                capabilities: vec!["launch".into(), "transcript_cwd".into()],
                efforts: vec![],
                launchable: true,
                running: true,
            },
            Harness {
                id: "other".into(),
                name: "Other".into(),
                logo: None,
                capabilities: vec!["launch".into()],
                efforts: vec![],
                launchable: true,
                running: true,
            },
        ];
        assert!(harness_moves(Some("claude"), &harnesses));
        assert!(!harness_moves(Some("other"), &harnesses));
        assert!(!harness_moves(None, &harnesses));
    }

    #[test]
    fn decide_asks_stop_on_chat_runs_before_stop_retries_after_and_classifies_refusals() {
        assert_eq!(
            decide(Some("chat_runs"), "runs on desk", false, 0),
            Decision::ConfirmStop
        );
        assert_eq!(
            decide(Some("copy_lacks"), "lacks 1 file", true, 5_000),
            Decision::Retry
        );
        assert_eq!(
            decide(Some("chat_runs"), "runs on desk", true, 2_000),
            Decision::Retry
        );
        assert_eq!(
            decide(Some("chat_runs"), "runs on desk", true, 20_000),
            Decision::Failed {
                message: "runs on desk".into(),
            }
        );
        assert_eq!(
            decide(Some("copy_lacks"), "lacks 1 file", true, 20_000),
            Decision::ConfirmCopy {
                knowing: "copy_lacks".into(),
                message: "lacks 1 file".into(),
            }
        );
        assert_eq!(
            decide(Some("copy_lacks"), "lacks 1 file", false, 0),
            Decision::ConfirmCopy {
                knowing: "copy_lacks".into(),
                message: "lacks 1 file".into(),
            }
        );
        assert_eq!(
            decide(Some("copy_unclear"), "unclear", true, 0),
            Decision::ConfirmCopy {
                knowing: "copy_unclear".into(),
                message: "unclear".into(),
            }
        );
        assert_eq!(
            decide(Some("project_unknown"), "name it", false, 0),
            Decision::PickProject {
                message: "name it".into(),
            }
        );
        assert_eq!(
            decide(Some("worker_unreachable"), "away", false, 0),
            Decision::Failed {
                message: "away".into(),
            }
        );
        assert_eq!(
            decide(None, "Unsupported agent action", false, 0),
            Decision::Failed {
                message: "Unsupported agent action".into(),
            }
        );
    }

    #[test]
    fn banner_and_stop_sentence_wording() {
        assert_eq!(
            stop_sentence("mini"),
            "The agent ends here and goes on at mini."
        );
        assert_eq!(
            banner("mini", Some("desk"), Some("mini is away")),
            Banner {
                title: "Moving to mini…".into(),
                trouble: Some("mini is away".into()),
                cancel: "Stay on desk".into(),
            }
        );
    }
}
