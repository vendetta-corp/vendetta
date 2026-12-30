//! Moving a chat to another of the owner's computers: which computers can take
//! it, whether a harness supports it, what the confirmation and banner say, and
//! how refusals (`copy_lacks`, `copy_unclear`, `project_unknown`) are handled.
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{
    Harness, PlaceKind, ProjectPlace, ProjectRefusal, WorkerAddress, WorkerState,
};

/// Delay between status polls while a chat is waiting to move or moving.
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

/// One computer entry in the Details → Host dropdown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostOption {
    pub id: String,
    pub name: String,
    pub os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Checked: the computer the chat is on (or moving to while a move is under way).
    pub current: bool,
    /// When set, the computer stands grey with this reason under its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The banner shown in a chat while it waits to move or moves to another computer.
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
        .filter(|w| !w.no_agents && here.is_none_or(|id| w.id != id))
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

/// Whether the chat can move (Details → Host dropdown on web/iOS, chat menu on TUI).
/// Matches the server: ended chats can move, chats on a run host cannot.
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub fn can_move_chat(
    workers: &[WorkerAddress],
    harnesses: &[Harness],
    provider: Option<&str>,
    topic_worker_id: Option<&str>,
    self_worker: Option<&str>,
    master: bool,
    has_sandbox: bool,
    declared: bool,
    shared: bool,
    starting: bool,
    move_unsupported: bool,
    moving: bool,
) -> bool {
    if master || has_sandbox || declared || shared || starting || move_unsupported {
        return false;
    }
    let here = topic_worker_id.or(self_worker);
    if here.is_some_and(|id| workers.iter().any(|w| w.id == id && w.run.is_some())) {
        return false;
    }
    if !harness_moves(provider, harnesses) {
        return false;
    }
    let takes = |w: &&WorkerAddress| w.run.is_none() && (!w.no_agents || here == Some(&*w.id));
    moving || workers.iter().filter(takes).count() > 1
}

/// Computers listed in Details → Host, with the current one checked and any
/// computer that cannot take the chat disabled with the reason under its name.
///
/// Mirrors the coordinator's `can_start_at`: `chats` and `git:` projects can be
/// cloned on any linked, up-to-date computer; only local projects require an
/// existing host checkout on the target computer.
pub fn host_options(
    workers: &[WorkerAddress],
    topic_worker_id: Option<&str>,
    self_worker: Option<&str>,
    moving_to: Option<&str>,
    project_id: Option<&str>,
    project_places: Option<&[ProjectPlace]>,
) -> Vec<HostOption> {
    let here = topic_worker_id.or(self_worker);
    let local_places = project_places
        .filter(|_| project_id.is_some_and(|id| id != "chats" && !id.starts_with("git:")));
    workers
        .iter()
        .filter(|w| w.run.is_none())
        .map(|w| {
            let current = match moving_to {
                Some(to) => w.name == to,
                None => here.is_some_and(|id| w.id == id),
            };
            (w, current)
        })
        // One without agents is listed only for a chat that is there.
        .filter(|(w, current)| *current || !w.no_agents)
        .map(|(w, current)| {
            let reason = if current {
                None
            } else if moving_to.is_some() {
                Some("Move in progress".to_owned())
            } else if w.needs_update {
                Some("Needs an update".to_owned())
            } else if w.state != WorkerState::Linked {
                Some("Offline".to_owned())
            } else if let Some(places) = local_places {
                if worker_has_local_checkout(places, w, self_worker) {
                    None
                } else {
                    Some("Project unknown there".to_owned())
                }
            } else {
                None
            };
            HostOption {
                id: w.id.clone(),
                name: w.name.clone(),
                os: w.os.clone(),
                icon: w.icon.clone(),
                current,
                reason,
            }
        })
        .collect()
}

fn worker_has_local_checkout(
    places: &[ProjectPlace],
    worker: &WorkerAddress,
    self_worker: Option<&str>,
) -> bool {
    let own = self_worker.is_some_and(|id| id == worker.id);
    places.iter().any(|p| {
        if p.kind == Some(PlaceKind::Sandbox) {
            return false;
        }
        let matches_worker = p.place == worker.name
            || p.place == worker.id
            || (own && p.place == crate::launch::HOST);
        if !matches_worker {
            return false;
        }
        if matches!(
            p.refused,
            Some(
                ProjectRefusal::ProjectNoCheckout
                    | ProjectRefusal::ProjectUnknown
                    | ProjectRefusal::PlaceUnknown
            )
        ) {
            return false;
        }
        p.checkout.is_some()
    })
}

/// The short status shown beside the target computer on the Details → Host row
/// while a move waits or runs.
pub fn host_status(state: Option<&str>, waiting: Option<&str>) -> String {
    if state == Some("waiting") {
        match waiting {
            Some("background") => "when background work ends".to_owned(),
            Some("turn") => "when this turn ends".to_owned(),
            _ => "Moving…".to_owned(),
        }
    } else {
        "Moving…".to_owned()
    }
}

/// What the confirmation step says stays behind before moving to `to`.
pub fn confirm_sentence(to: &str, in_turn: bool) -> String {
    if in_turn {
        format!(
            "Moves to {to} when this turn ends. Move now stops this turn first. Work that was \
             not pushed and what runs in the background stay behind."
        )
    } else {
        "Work that was not pushed and what runs in the background stay behind.".to_owned()
    }
}

/// What a chat shows while it waits to move or moves to `to` from `from`.
pub fn banner(
    to: &str,
    from: Option<&str>,
    state: Option<&str>,
    waiting: Option<&str>,
    trouble: Option<&str>,
) -> Banner {
    let title = if state == Some("waiting") {
        match waiting {
            Some("background") => format!("Moves to {to} when background work ends"),
            Some("turn") => format!("Moves to {to} when this turn ends"),
            _ => format!("Moving to {to}…"),
        }
    } else {
        format!("Moving to {to}…")
    };
    Banner {
        title,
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
pub fn decide(reason: Option<&str>, message: &str) -> Decision {
    match reason {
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
            no_agents: false,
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
    fn a_computer_without_agents_is_offered_to_no_chat_but_named_for_its_own() {
        let mut closed = worker("w2", "hub", WorkerState::Linked, false);
        closed.no_agents = true;
        let workers = vec![worker("w1", "desk", WorkerState::Linked, false), closed];
        let harnesses = vec![Harness {
            id: "claude".into(),
            name: "Claude".into(),
            logo: None,
            capabilities: vec!["transcript_cwd".into()],
            efforts: vec![],
            launchable: true,
            running: true,
        }];
        let moves = |here: &str| {
            let (no, claude) = (false, Some("claude"));
            can_move_chat(
                &workers,
                &harnesses,
                claude,
                Some(here),
                None,
                no,
                no,
                no,
                no,
                no,
                no,
                no,
            )
        };
        let names = |here: &str| -> Vec<String> {
            let options = host_options(&workers, Some(here), None, None, None, None);
            options.into_iter().map(|option| option.name).collect()
        };
        assert!(targets(&workers, Some("w1"), None).is_empty());
        assert_eq!((moves("w1"), names("w1")), (false, vec!["desk".into()]));
        // A chat already there leaves it.
        assert_eq!(targets(&workers, Some("w2"), None)[0].name, "desk");
        let both = vec!["desk".into(), "hub".into()];
        assert_eq!((moves("w2"), names("w2")), (true, both));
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
    fn decide_classifies_refusals() {
        assert_eq!(
            decide(Some("copy_lacks"), "lacks 1 file"),
            Decision::ConfirmCopy {
                knowing: "copy_lacks".into(),
                message: "lacks 1 file".into(),
            }
        );
        assert_eq!(
            decide(Some("copy_unclear"), "unclear"),
            Decision::ConfirmCopy {
                knowing: "copy_unclear".into(),
                message: "unclear".into(),
            }
        );
        assert_eq!(
            decide(Some("project_unknown"), "name it"),
            Decision::PickProject {
                message: "name it".into(),
            }
        );
        assert_eq!(
            decide(Some("worker_unreachable"), "away"),
            Decision::Failed {
                message: "away".into(),
            }
        );
        assert_eq!(
            decide(None, "Unsupported agent action"),
            Decision::Failed {
                message: "Unsupported agent action".into(),
            }
        );
    }

    #[test]
    fn banner_and_confirm_sentence_wording() {
        assert_eq!(
            confirm_sentence("mini", false),
            "Work that was not pushed and what runs in the background stay behind."
        );
        assert_eq!(
            confirm_sentence("mini", true),
            "Moves to mini when this turn ends. Move now stops this turn first. Work that was \
             not pushed and what runs in the background stay behind."
        );
        assert_eq!(
            banner(
                "mini",
                Some("desk"),
                Some("moving"),
                None,
                Some("mini is away")
            ),
            Banner {
                title: "Moving to mini…".into(),
                trouble: Some("mini is away".into()),
                cancel: "Stay on desk".into(),
            }
        );
        assert_eq!(
            banner("mini", Some("desk"), Some("waiting"), Some("turn"), None),
            Banner {
                title: "Moves to mini when this turn ends".into(),
                trouble: None,
                cancel: "Stay on desk".into(),
            }
        );
        assert_eq!(
            banner(
                "mini",
                Some("desk"),
                Some("waiting"),
                Some("background"),
                None
            ),
            Banner {
                title: "Moves to mini when background work ends".into(),
                trouble: None,
                cancel: "Stay on desk".into(),
            }
        );
        assert_eq!(
            banner(
                "mini",
                Some("desk"),
                Some("waiting"),
                None,
                Some("copy_unclear: Whether the copy of this chat is whole can't be told")
            ),
            Banner {
                title: "Moving to mini…".into(),
                trouble: Some(
                    "copy_unclear: Whether the copy of this chat is whole can't be told".into()
                ),
                cancel: "Stay on desk".into(),
            }
        );
        assert_eq!(
            host_status(Some("waiting"), Some("turn")),
            "when this turn ends"
        );
        assert_eq!(
            host_status(Some("waiting"), Some("background")),
            "when background work ends"
        );
        assert_eq!(host_status(Some("waiting"), None), "Moving…");
        assert_eq!(host_status(Some("moving"), None), "Moving…");
    }

    #[test]
    fn host_options_mark_current_and_disable_unavailable_computers() {
        // Real servers report a worker needing an update as Unreachable with needs_update: true.
        let mut old = worker("w4", "old", WorkerState::Unreachable, false);
        old.needs_update = true;
        let workers = vec![
            worker("w1", "desk", WorkerState::Linked, false),
            worker("w2", "mini", WorkerState::Linked, false),
            worker("w3", "away", WorkerState::Unreachable, false),
            old,
            worker("w5", "no-proj", WorkerState::Linked, false),
            worker("w6", "run-1", WorkerState::Linked, true),
        ];
        let places = vec![
            ProjectPlace {
                place: "host".into(),
                kind: Some(PlaceKind::Host),
                on: None,
                os: "linux".into(),
                tags: vec![],
                checkout: Some("/repo".into()),
                clonable: false,
                refused: None,
                reason: None,
            },
            ProjectPlace {
                place: "mini".into(),
                kind: Some(PlaceKind::Host),
                on: None,
                os: "macos".into(),
                tags: vec![],
                checkout: Some("/mini/repo".into()),
                clonable: false,
                refused: None,
                reason: None,
            },
        ];
        // A local project requires a host checkout on the target computer.
        let opts = host_options(
            &workers,
            Some("w1"),
            Some("w1"),
            None,
            Some("local:api"),
            Some(&places),
        );
        assert_eq!(opts.len(), 5);
        assert!(opts[0].current && opts[0].reason.is_none());
        assert!(!opts[1].current && opts[1].reason.is_none());
        assert_eq!(opts[2].reason.as_deref(), Some("Offline"));
        assert_eq!(opts[3].reason.as_deref(), Some("Needs an update"));
        assert_eq!(opts[4].reason.as_deref(), Some("Project unknown there"));

        // A git: project clones on any linked, up-to-date computer even without a checkout there.
        let git_opts = host_options(
            &workers,
            Some("w1"),
            Some("w1"),
            None,
            Some("git:https://forge.example/me/repo"),
            Some(&places),
        );
        assert_eq!(git_opts[4].reason, None);
        assert_eq!(git_opts[3].reason.as_deref(), Some("Needs an update"));

        let moving = host_options(
            &workers,
            Some("w1"),
            Some("w1"),
            Some("mini"),
            Some("local:api"),
            Some(&places),
        );
        assert!(!moving[0].current && moving[0].reason.is_some());
        assert!(moving[1].current && moving[1].reason.is_none());
    }

    #[test]
    fn can_move_chat_excludes_ineligible_chats_run_hosts_and_single_host() {
        let harnesses = vec![Harness {
            id: "claude".into(),
            name: "Claude".into(),
            logo: None,
            capabilities: vec!["transcript_cwd".into()],
            efforts: vec![],
            launchable: true,
            running: true,
        }];
        let one = vec![worker("w1", "desk", WorkerState::Linked, false)];
        let two = vec![
            worker("w1", "desk", WorkerState::Linked, false),
            worker("w2", "away", WorkerState::Unreachable, false),
            worker("w3", "run-1", WorkerState::Linked, true),
        ];
        assert!(!can_move_chat(
            &one,
            &harnesses,
            Some("claude"),
            Some("w1"),
            Some("w1"),
            false,
            false,
            false,
            false,
            false,
            false,
            false
        ));
        assert!(can_move_chat(
            &two,
            &harnesses,
            Some("claude"),
            Some("w1"),
            Some("w1"),
            false,
            false,
            false,
            false,
            false,
            false,
            false
        ));
        // A chat on a computer made for a run cannot move.
        assert!(!can_move_chat(
            &two,
            &harnesses,
            Some("claude"),
            Some("w3"),
            Some("w1"),
            false,
            false,
            false,
            false,
            false,
            false,
            false
        ));
        assert!(!can_move_chat(
            &two,
            &harnesses,
            Some("claude"),
            Some("w1"),
            Some("w1"),
            true,
            false,
            false,
            false,
            false,
            false,
            false
        ));
        assert!(!can_move_chat(
            &two,
            &harnesses,
            Some("claude"),
            Some("w1"),
            Some("w1"),
            false,
            true,
            false,
            false,
            false,
            false,
            false
        ));
        assert!(!can_move_chat(
            &two,
            &harnesses,
            Some("claude"),
            Some("w1"),
            Some("w1"),
            false,
            false,
            true,
            false,
            false,
            false,
            false
        ));
        assert!(!can_move_chat(
            &two,
            &harnesses,
            Some("claude"),
            Some("w1"),
            Some("w1"),
            false,
            false,
            false,
            true,
            false,
            false,
            false
        ));
        assert!(!can_move_chat(
            &two,
            &harnesses,
            Some("codex"),
            Some("w1"),
            Some("w1"),
            false,
            false,
            false,
            false,
            false,
            false,
            false
        ));
    }
}
