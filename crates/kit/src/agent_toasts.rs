//! What the toast says after an action on an agent (`agents` requests):
//! done, refused, or unknown, in both apps' words. The app sends the request,
//! names the agent, and draws the toast in the tone given. Cases:
//! `fixtures/kit/agent_toasts.json`.

use serde::{Deserialize, Serialize};

/// How a request went, as the app's request tracking says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
    Uncertain,
    /// Done, but its answer could not be read.
    Unread,
}

/// What a toast is about, beyond how it went.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ToastSubject {
    /// The agent's (or manager's, or entry's) name as the app shows it.
    #[serde(default)]
    pub name: String,
    /// How many agents it was about (assign), or managers set (managers).
    #[serde(default)]
    pub count: u32,
    /// Muted, kept, made ephemeral; for release, that a manager was named; for
    /// set-choice, that the agent is still switching; for a deletion taken back, that it was refused.
    #[serde(default)]
    pub on: bool,
    /// More words: why a stopped or restarted agent's work goes on, an ephemeral chat's idle time, a team's summary, a
    /// set-choice summary, where a kept chat shows, a release's dismissals.
    #[serde(default)]
    pub detail: String,
    /// The server did not tell a manager: its reason.
    #[serde(default)]
    pub unnotified: Option<String>,
    /// For a restart that switched where the agent runs: headless, or in a terminal.
    #[serde(default)]
    pub headless: Option<bool>,
    /// For a restart on another login: that login, as shown.
    #[serde(default)]
    pub login: Option<String>,
}

/// A toast's words and tone: `done`, `warning`, or `error`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct AgentToast {
    pub text: String,
    pub tone: String,
    /// It says something to read, not only how it went: a warning, or a
    /// refusal that also says whose work goes on. It stays longer.
    pub stays: bool,
}

fn toast(text: impl Into<String>, tone: &str) -> Option<AgentToast> {
    Some(AgentToast {
        text: text.into(),
        tone: tone.into(),
        stays: tone == "warning",
    })
}

/// The codes a refusal begins with: a start's, given before anything starts,
/// and a busy agent's.
const REFUSAL_CODES: [&str; 24] = [
    "harness_denied",
    "harness_not_ready",
    "login_denied",
    "login_unavailable",
    "login_sandbox",
    "project_unknown",
    "project_no_checkout",
    "project_unreachable",
    "place_unknown",
    "worker_unreachable",
    "login_missing",
    "contained",
    "sandbox_stopped",
    "sandbox_unavailable",
    "sandbox_unsupported",
    "sandbox_updating",
    "share_none",
    "share_revoked",
    "busy",
    "already",
    "unsupported",
    "gone",
    "master",
    "stopped",
];

/// A refusal's words without its leading code; none for any other message,
/// after which the action may have happened.
pub fn refused(message: &str) -> Option<&str> {
    let (code, rest) = message.split_once(": ")?;
    let rest = rest.trim();
    (REFUSAL_CODES.contains(&code) && !rest.is_empty()).then_some(rest)
}

/// A refusal's words without its leading code, as in "busy: It is in a turn";
/// any other message as it came, so "codex: no such model" keeps its harness.
pub fn refusal_words(message: &str) -> String {
    refused(message).unwrap_or(message).to_owned()
}

/// What an answer starts with when its worker's link ended before it came.
const CUT: &str = "worker_uncertain: ";

/// The codes of a link that ended, which such an answer may wrap.
const LINK_CODES: [&str; 5] = [
    "worker_uncertain",
    "worker_unreachable",
    "coordinator_unreachable",
    "peer_unreachable",
    "sandbox_unreachable",
];

/// A message without the code that a cut link's says, at its start or after ": ", and those it
/// wraps: that it may have happened is in its words, and in the reply's `uncertain`.
pub fn without_cut_code(message: &str) -> String {
    let mut found = message.match_indices(CUT).map(|(at, _)| at);
    let Some(at) = found.find(|&at| at == 0 || message[..at].ends_with(": ")) else {
        return message.to_owned();
    };
    let (before, mut rest) = (&message[..at], &message[at + CUT.len()..]);
    while let Some((_, inner)) =
        (rest.split_once(": ")).filter(|(code, _)| LINK_CODES.contains(code))
    {
        rest = inner;
    }
    if rest.trim().is_empty() {
        return message.to_owned();
    }
    format!("{before}{rest}")
}

/// How long an ephemeral chat may stay idle, in words: "30 min", "2 h", "1 d".
pub fn idle_words(ms: i64) -> String {
    let minutes = ((ms + 30_000) / 60_000).max(1);
    if minutes % (24 * 60) == 0 {
        format!("{} d", minutes / (24 * 60))
    } else if minutes % 60 == 0 {
        format!("{} h", minutes / 60)
    } else {
        format!("{minutes} min")
    }
}

/// What an unknown outcome adds after its message, by action.
fn uncertain_note(action: &str, subject: &ToastSubject) -> Option<String> {
    Some(match action {
        "create" => "It may have started; check the project before trying again.".into(),
        "project_set" | "set_team_choice" | "set_choice" => "It may have changed.".into(),
        "mute" | "ephemeral" | "set_team_updates" => {
            "It may have changed; the chat shows which.".into()
        }
        "keep" => format!("It may have changed; {} shows which.", subject.detail),
        "resume" => "It may have resumed; check before trying again.".into(),
        "delete" => "It may have been deleted; check before trying again.".into(),
        "take_back_deletion" => "It may have been taken back; the chat shows which.".into(),
        _ => return None,
    })
}

/// What the done toast says, by action; none when the app shows nothing.
fn done(action: &str, s: &ToastSubject) -> Option<AgentToast> {
    let name = &s.name;
    match action {
        "restart" => {
            let went = match (&s.login, s.headless) {
                (Some(login), _) => format!("{name} goes on with {login}"),
                (None, Some(true)) => format!("{name} goes on headless"),
                (None, Some(false)) => format!("{name} goes on in a terminal"),
                (None, None) => format!("Restarted {name}"),
            };
            if s.detail.is_empty() {
                toast(went, "done")
            } else {
                toast(format!("{went}. {}", s.detail), "warning")
            }
        }
        "stop" if !s.detail.is_empty() => toast(s.detail.clone(), "warning"),
        "mute" => toast(
            format!("{} {name}", if s.on { "Muted" } else { "Unmuted" }),
            "done",
        ),
        "set_team_updates" if s.on => toast(format!("{name} notifies on team updates"), "done"),
        "set_team_updates" => toast(format!("{name} keeps team updates quiet"), "done"),
        "keep" if s.on => toast(format!("Keeping {name}"), "done"),
        "keep" => toast(format!("No longer keeping {name}"), "done"),
        "ephemeral" if s.on => toast(format!("{name} deletes after {} idle", s.detail), "done"),
        "ephemeral" => toast(format!("{name} is no longer ephemeral"), "done"),
        // Put away after it was refused, there is nothing left to say.
        "take_back_deletion" if s.on => None,
        "take_back_deletion" => toast(format!("{name} stays"), "done"),
        "resume" => toast(format!("Resuming {name}"), "done"),
        "set_choice" if s.on => toast(
            "The agent is still switching; its details show the new model once it has.",
            "done",
        ),
        "set_choice" => toast(s.detail.clone(), "done"),
        "set_team_choice" => toast(format!("{name} agents run on {}", s.detail), "done"),
        "assign" => match &s.unnotified {
            Some(reason) => toast(
                format!("Added to {name}'s team, but {name} was not told: {reason}"),
                "warning",
            ),
            None if s.count == 1 => toast(format!("Added to {name}'s team"), "done"),
            None => toast(format!("Added {} agents to {name}'s team", s.count), "done"),
        },
        "release" => match &s.unnotified {
            Some(reason) => toast(
                format!("Done, but a manager was not told: {reason}"),
                "warning",
            ),
            None if s.on => toast(format!("Removed from {name}'s team"), "done"),
            None if !s.detail.is_empty() => toast("Stopped managing", "done"),
            None => toast("Removed from every team", "done"),
        },
        "managers" => match &s.unnotified {
            Some(reason) => toast(
                format!("Managers changed, but a manager was not told: {reason}"),
                "warning",
            ),
            None if s.count == 0 => toast("No managers", "done"),
            None if s.count == 1 => toast(format!("Managed by {name}"), "done"),
            None => toast(format!("{} managers", s.count), "done"),
        },
        _ => None,
    }
}

/// The toast after `action` (an `agents` action) went as `outcome`, with the
/// server's `message` for a refusal or an unknown outcome; none when the app
/// shows none.
pub fn agent_toast(
    action: &str,
    outcome: Outcome,
    message: &str,
    subject: &ToastSubject,
) -> Option<AgentToast> {
    match outcome {
        Outcome::Done => done(action, subject),
        Outcome::Unread => toast(
            match action {
                "set_choice" => "Vendetta's answer could not be read; the model may have changed.",
                "set_team_choice" => {
                    "Vendetta's answer could not be read; the choices may have changed."
                }
                _ => "Vendetta's answer could not be read.",
            },
            "error",
        ),
        // These refusals' codes are the server's, not the owner's.
        Outcome::Failed if matches!(action, "create" | "restart" | "set_choice") => {
            toast(refusal_words(message), "error")
        }
        Outcome::Uncertain if action == "restart" => toast(refusal_words(message), "error"),
        Outcome::Failed => toast(message, "error"),
        Outcome::Uncertain => match uncertain_note(action, subject) {
            Some(note) => {
                let end = if message.ends_with(['.', '!', '?']) {
                    ""
                } else {
                    "."
                };
                toast(format!("{message}{end} {note}"), "error")
            }
            None => toast(message, "error"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        action: String,
        outcome: Outcome,
        #[serde(default)]
        message: String,
        #[serde(default)]
        subject: ToastSubject,
        toast: Option<(String, String)>,
    }

    #[derive(Deserialize)]
    struct Fixture {
        toasts: Vec<Case>,
        refusals: Vec<[String; 2]>,
        cut: Vec<[String; 2]>,
        idle: Vec<(i64, String)>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../fixtures/kit/agent_toasts.json")).unwrap()
    }

    #[test]
    fn toasts_say_what_the_fixture_says() {
        for case in fixture().toasts {
            let got = agent_toast(&case.action, case.outcome, &case.message, &case.subject);
            if let Some(toast) = &got {
                assert_eq!(toast.stays, toast.tone == "warning", "{}", toast.text);
            }
            let got = got.map(|t| (t.text, t.tone));
            assert_eq!(got, case.toast, "{} {:?}", case.action, case.outcome);
        }
    }

    #[test]
    fn refusal_codes_are_stripped() {
        for [message, words] in fixture().refusals {
            assert_eq!(refusal_words(&message), words);
        }
        assert_eq!(
            refusal_words("already: It runs without a terminal already; nothing was restarted."),
            "It runs without a terminal already; nothing was restarted."
        );
        assert_eq!(
            refusal_words("unsupported: No terminal is there to start it in."),
            "No terminal is there to start it in."
        );
        assert_eq!(
            refusal_words("gone: It is no longer running; nothing was restarted."),
            "It is no longer running; nothing was restarted."
        );
        assert_eq!(
            refusal_words("master: The Master is not restarted this way; nothing was restarted."),
            "The Master is not restarted this way; nothing was restarted."
        );
        assert_eq!(
            refusal_words("stopped: It is being stopped; nothing was restarted."),
            "It is being stopped; nothing was restarted."
        );
    }

    #[test]
    fn a_cut_links_code_is_not_shown() {
        for [message, words] in fixture().cut {
            assert_eq!(without_cut_code(&message), words);
        }
    }

    #[test]
    fn idle_times_read_in_their_largest_whole_unit() {
        for (ms, words) in fixture().idle {
            assert_eq!(idle_words(ms), words, "{ms}");
        }
    }
}
