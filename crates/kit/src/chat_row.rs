//! What a chat's row shows, decided once for both apps (iOS's rules): the
//! state its mark draws and its tone, whether it is dimmed, its unread dot
//! and count, the mark after its title while something is on its way, and
//! what VoiceOver reads; a manager's team strip; and a project's counts by
//! state, as its header shows them.
use crate::models::AgentState;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use vendetta_app_wire::DeletionState;

/// How a state is coloured: each app maps a tone to its own colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Live,
    Ready,
    Ask,
    Alarm,
    Limit,
    Quiet,
}

pub fn tone(state: AgentState) -> Tone {
    match state {
        AgentState::Running | AgentState::TeamWorking => Tone::Live,
        AgentState::Idle => Tone::Ready,
        AgentState::Question => Tone::Ask,
        AgentState::Approval => Tone::Alarm,
        AgentState::Limited => Tone::Limit,
        AgentState::Starting | AgentState::Unknown | AgentState::Exited => Tone::Quiet,
    }
}

/// The owner's changes on their way to a chat, as its app holds them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Busy {
    pub deleting: bool,
    pub stopping: bool,
    /// A header names it; a row reads it as stopping.
    pub force_stopping: bool,
    pub restarting: bool,
    /// A header's alone: a row leaves it out.
    pub interrupting: bool,
    pub renaming: bool,
    pub muting: bool,
    pub keeping: bool,
    pub team_updating: bool,
}

/// What a row is drawn from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct RowFacts {
    pub state: Option<AgentState>,
    /// Its worker is out of reach.
    pub away: bool,
    /// Its sandbox is not running.
    pub sandbox_down: bool,
    /// Shared with the owner, and the share is not linked.
    pub unlinked: bool,
    pub muted: bool,
    pub kept: bool,
    pub unread: u32,
    /// Its agent is starting: the start mark shows.
    pub starting: bool,
    /// Anyone in its team, at any depth, is at work ([`AgentState::working`]).
    pub team_works: bool,
    /// Its declared agent failed to start, and why.
    pub failed: Option<String>,
    /// What it says of its deletion that waits ([`crate::models::Topic::deletion_note`]).
    pub deletion: Option<crate::deletion::Note>,
    pub busy: Busy,
    /// Drawn in a chat's header rather than its row.
    pub header: bool,
}

/// After the title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mark {
    /// The start mark (`start::view`).
    Start,
    /// A warning in alarm: its start failed, or its computer didn't delete it.
    Failed { label: String },
    /// A small spinner, named.
    Busy { label: String },
    /// A small bin: it goes once its computer is back.
    Deletes { label: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RowLook {
    /// The state its mark draws: unknown while its worker is out of reach, and while its sandbox or
    /// the share is, unless it ended.
    pub state: AgentState,
    pub tone: Tone,
    /// The ring of an agent at work has a dot: its team works, whether it does itself or waits for them.
    pub team: bool,
    /// A ring around the picture; none for an unknown state.
    pub ring: bool,
    /// The picture dims: out of reach, a sandbox down, a share not linked.
    pub dimmed: bool,
    /// The title is bold (otherwise medium) and in ink, with the dot before it.
    pub unread: bool,
    /// The count at the end, from two: one unread is the dot alone.
    pub count: Option<String>,
    pub mark: Option<Mark>,
    /// What VoiceOver reads after the title: "Ready, muted, 3 unread".
    pub spoken: String,
}

pub fn look(facts: &RowFacts) -> RowLook {
    let known = facts.state.unwrap_or(AgentState::Unknown);
    let gone = facts.sandbox_down || facts.unlinked;
    let state = if facts.away || gone && known != AgentState::Exited {
        AgentState::Unknown
    } else {
        known
    };
    let busy = &facts.busy;
    let mark = if facts.starting {
        Some(Mark::Start)
    } else if let Some(failed) = &facts.failed {
        Some(Mark::Failed {
            label: format!("Failed to start: {}", crate::files::reason_label(failed)),
        })
    } else {
        let label = if busy.deleting {
            Some("Deleting")
        } else if busy.stopping || busy.force_stopping && !facts.header {
            Some("Stopping")
        } else if busy.force_stopping {
            Some("Force stopping")
        } else if busy.restarting {
            Some("Restarting")
        } else if busy.interrupting && facts.header {
            Some("Interrupting")
        } else if busy.renaming {
            Some("Renaming")
        } else if busy.muting {
            Some(if facts.muted { "Unmuting" } else { "Muting" })
        } else if busy.team_updating {
            Some("Changing team updates")
        } else if busy.keeping {
            Some(if facts.kept {
                "No longer keeping"
            } else {
                "Keeping"
            })
        } else {
            None
        };
        // The chat's own note says it beneath its header.
        let deletion = facts.deletion.clone().filter(|_| !facts.header);
        match (label, deletion) {
            (Some(label), _) => Some(Mark::Busy {
                label: label.into(),
            }),
            (None, Some(note)) => Some(match note.state {
                DeletionState::Waits => Mark::Deletes { label: note.text },
                DeletionState::Sent => Mark::Busy { label: note.text },
                DeletionState::Refused => Mark::Failed { label: note.text },
            }),
            (None, None) => None,
        }
    };
    let mut spoken = state.label().to_string();
    if facts.muted {
        spoken.push_str(", muted");
    }
    if facts.unread > 0 {
        spoken.push_str(&format!(", {} unread", facts.unread));
    }
    RowLook {
        state,
        tone: tone(state),
        team: state == AgentState::TeamWorking || facts.team_works && state.working(),
        ring: state != AgentState::Unknown,
        dimmed: facts.away || facts.sandbox_down || facts.unlinked,
        unread: facts.unread > 0,
        count: (facts.unread > 1).then(|| unread_count(facts.unread)),
        mark,
        spoken,
    }
}

/// The row's right column: how long it has waited, then its git.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Right {
    /// "now", "5m", "2h", "3d": a question's wait, else since its last activity.
    pub waited: Option<String>,
    /// `+14 −2`, or `#412` when it has a pull request.
    pub git: Option<String>,
    /// The pull request's state, for its colour: merged and closed are quiet.
    pub pull: Option<vendetta_app_wire::PullState>,
}

/// A time an app holds; 0 is none, as of a chat nothing is known to have happened in.
pub fn known(ms: Option<i64>) -> Option<i64> {
    ms.filter(|ms| *ms > 0)
}

/// A span as a row writes it.
pub fn waited(since_ms: i64, now_ms: i64) -> String {
    let secs = (now_ms - since_ms).max(0) / 1000;
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The right column; a pull request shows in place of line counts.
pub fn right(
    since_ms: Option<i64>,
    now_ms: i64,
    git: Option<&vendetta_app_wire::TopicGit>,
) -> Right {
    let (text, pull) = match git {
        Some(g) if g.pr.is_some() => {
            let pr = g.pr.expect("checked");
            (Some(format!("#{}", pr.number)), Some(pr.state))
        }
        Some(g) if g.added > 0 || g.removed > 0 => {
            (Some(format!("+{} \u{2212}{}", g.added, g.removed)), None)
        }
        _ => (None, None),
    };
    Right {
        waited: known(since_ms).map(|since| waited(since, now_ms)),
        git: text,
        pull,
    }
}

/// What a row says in words beneath its title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Words {
    /// On a line of its own, for a row that waits on the owner or on a limit:
    /// the question, the call an approval holds, when the limit resets.
    pub ask: Option<String>,
    /// A manager's team: "1 needs you", "2 of 4 working", "4 agents".
    pub team: Option<TeamWords>,
    /// "3 subagents", its own helpers at work.
    pub subagents: Option<String>,
    /// A finished chat's last words, while they are unread; the Master's always.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// Put away, or over with nothing unread: its row says its name alone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rests: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TeamWords {
    pub text: String,
    pub tone: Tone,
}

/// What a row's words are read from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WordFacts {
    pub state: Option<AgentState>,
    /// What it asks while it waits on the owner (`Chat::asking`), else its newest message in
    /// one line (`Chat::row_preview`).
    pub preview: Option<String>,
    /// When its usage limit resets.
    pub resets_ms: Option<i64>,
    pub now_ms: i64,
    /// The states of everyone in its team, at any depth.
    pub team: Vec<AgentState>,
    pub subagents: u32,
    pub master: bool,
    pub unread: bool,
    /// Its agent is starting, or failed to.
    pub starting: bool,
    /// The owner settled it, or snoozed it and that has not ended.
    pub put_away: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Call {
    pub name: String,
    #[serde(default)]
    pub detail: Option<String>,
}

impl Call {
    /// What it acts on, in one line: a command written over several reads on.
    fn detail(&self) -> String {
        let text = self.detail.as_deref().unwrap_or("");
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The same where the owner decides on it ([`on_one_line`]).
    fn marked(&self) -> String {
        on_one_line(self.detail.as_deref().unwrap_or(""))
    }
}

/// A line break within a text shown in one line.
const BREAK: &str = " \u{21b5} ";

/// A command or a request in one line, its line breaks marked: beside an Allow button a second
/// command never reads as the end of the first, or of a comment before it.
pub fn on_one_line(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(BREAK)
}

/// The same as it is said aloud.
pub fn said_on_one_line(text: &str) -> String {
    text.split(BREAK)
        .map(|line| line.trim_end_matches(','))
        .collect::<Vec<_>>()
        .join(", next line ")
}

/// What a held call would do, before its argument and without it: `("run", "run a command")`;
/// none for a tool known by its name alone.
fn asks_to(call: &Call) -> Option<(&'static str, &'static str)> {
    use crate::markdown::ToolKind;
    let search = call.name.to_lowercase().contains("search");
    match crate::markdown::tool_kind(&call.name) {
        ToolKind::Terminal => Some(("run", "run a command")),
        ToolKind::Read => Some(("read", "read a file")),
        ToolKind::Edit => Some(("edit", "edit a file")),
        ToolKind::Web if search => Some(("search the web for", "search the web")),
        ToolKind::Web => Some(("open", "open a page")),
        _ => None,
    }
}

/// The call an approval holds: its tool with all its arguments but an edit's text, a line or more
/// each. Its name is empty where the dialog doesn't say which tool asks. The mark of a line break
/// goes by its code where a text holds one.
pub fn held(approval: &vendetta_app_wire::Approval) -> Call {
    if approval.plan {
        // Read in its chat alone, not in a line of one.
        return Call {
            name: "Plan".into(),
            detail: None,
        };
    }
    let arguments = [&approval.code, &approval.path, &approval.args];
    let said: Vec<String> = arguments
        .into_iter()
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .map(|text| crate::secret_card::visible(text).replace(BREAK.trim(), "\\u{21b5}"))
        .collect();
    Call {
        name: crate::secret_card::visible(approval.tool.trim()),
        detail: (!said.is_empty()).then(|| said.join("\n")),
    }
}

/// Whether the line [`asks`] makes says all of a request, so it may be allowed beside that line
/// alone: nothing of the call is missing, no edit has lines to read, no line of it could read as
/// an argument it isn't, and the line keeps every space but those that set a line in.
pub fn says_all(approval: &vendetta_app_wire::Approval) -> bool {
    let text = |part: &Option<String>| part.as_deref().unwrap_or("").trim().to_owned();
    let (code, path) = (text(&approval.code), text(&approval.path));
    // A text of several lines stands set in beneath its name.
    let args = approval.args.as_deref().unwrap_or("");
    let set_in = args.lines().any(|line| line.starts_with("  "));
    let apart = if path.is_empty() && args.is_empty() {
        !code.lines().skip(1).any(reads_as_argument)
    } else {
        code.lines().count() < 2 && path.lines().count() < 2 && !set_in
    };
    let kept = |line: &str| on_one_line(line) == line.trim_start();
    !approval.partial
        && !approval.plan
        && approval.old.is_none()
        && approval.new.is_none()
        && apart
        && held(approval)
            .detail
            .is_none_or(|text| text.lines().all(kept))
}

/// Whether a line begins as a call's arguments do, `name: value`, the name in quotes where it is
/// not a plain one.
fn reads_as_argument(line: &str) -> bool {
    let line = line.trim_start();
    let plain = |c: char| c.is_alphanumeric() || "_-.$".contains(c);
    let named = match line.strip_prefix('"') {
        Some(rest) => rest.split_once("\":"),
        None => line
            .split_once(':')
            .filter(|(name, _)| name.chars().all(plain)),
    };
    named.is_some_and(|(name, value)| {
        !name.is_empty() && (value.is_empty() || value.starts_with(char::is_whitespace))
    })
}

/// What an approval asks for, in one line: the call it holds, under the subagent that makes it
/// where the main conversation doesn't. None while nothing is known of it.
pub fn asks(approval: &vendetta_app_wire::Approval) -> Option<String> {
    let request = request(approval)?;
    Some(match subagent(approval) {
        Some(who) => format!("{who} {}", uncapitalized(&request)),
        None => request,
    })
}

/// The same in a list's row, short so its call stays in sight: a subagent goes unnamed there, and
/// unsaid where several are `waiting`.
pub fn asks_in_row(approval: &vendetta_app_wire::Approval, waiting: usize) -> Option<String> {
    let request = request(approval)?;
    Some(match subagent(approval) {
        Some(_) if waiting < 2 => format!("Subagent {}", uncapitalized(&request)),
        _ => among(waiting, request),
    })
}

/// What an approval asks, with how many its chat has open where that is not the only one.
pub fn among(waiting: usize, asks: String) -> String {
    match waiting {
        2.. => format!("{waiting} approvals \u{b7} {asks}"),
        _ => asks,
    }
}

/// "Subagent “Link check”", which makes an approval's call. Its task is its agent's words beside
/// an Allow: in quotes it can't close, nothing in it hidden, and short, so the call stays in sight.
pub fn subagent(approval: &vendetta_app_wire::Approval) -> Option<String> {
    let name = crate::secret_card::visible(approval.agent.as_deref().unwrap_or(""));
    let name = crate::command::clip(&crate::secret_card::single_quotes(&name), 40);
    (!name.is_empty()).then(|| format!("Subagent \u{201c}{name}\u{201d}"))
}

/// "wants to run" of "Wants to run", for the middle of a sentence.
pub fn uncapitalized(text: &str) -> String {
    let mut rest = text.chars();
    rest.next()
        .map(|first| first.to_lowercase().chain(rest).collect())
        .unwrap_or_default()
}

/// What an approval asks for, whoever makes its call. One without an argument adds what
/// its agent says it is for, in quotes: those are the agent's words, not the call's.
pub fn request(approval: &vendetta_app_wire::Approval) -> Option<String> {
    if approval.plan {
        return Some("Wants you to approve its plan".into());
    }
    let call = held(approval);
    let title = on_one_line(approval.title.as_deref().unwrap_or(""));
    if call.detail.is_some() || title.is_empty() {
        let known = call.detail.is_some() || !call.name.is_empty();
        return known.then(|| wants(&call));
    }
    let separator = if call.name.is_empty() { " for" } else { ":" };
    Some(format!(
        "{}{separator} \u{201c}{title}\u{201d}",
        wants(&call)
    ))
}

/// "Wants to run git push origin main", "Wants to use mail_send: to Ana": a held call as a
/// request, with all it acts on.
pub fn wants(call: &Call) -> String {
    let detail = call.marked();
    match asks_to(call) {
        Some((verb, _)) if !detail.is_empty() => format!("Wants to {verb} {detail}"),
        _ if detail.is_empty() => wants_over(call),
        _ if call.name.is_empty() => format!("{} for {detail}", wants_over(call)),
        _ => format!("{}: {detail}", wants_over(call)),
    }
}

/// "Wants to run a command": the same over the call itself.
pub fn wants_over(call: &Call) -> String {
    match asks_to(call) {
        Some((_, act)) if !call.detail().is_empty() => format!("Wants to {act}"),
        _ if call.name.is_empty() => "Wants your approval".into(),
        _ => format!("Wants to use {}", call.name),
    }
}

/// "Usage limit · resets in 2h 10m", without the time when nobody knows it.
fn out_of_usage(resets_ms: Option<i64>, now_ms: i64) -> String {
    let label = AgentState::Limited.label();
    match crate::words::limit_resets(resets_ms, now_ms) {
        resets if resets.is_empty() => label.to_owned(),
        resets => format!("{label} \u{b7} {}", resets.to_lowercase()),
    }
}

pub fn words(facts: &WordFacts) -> Words {
    let state = facts.state.unwrap_or(AgentState::Unknown);
    let said = || facts.preview.clone().filter(|line| !line.trim().is_empty());
    let ask = match state {
        AgentState::Question | AgentState::Approval => {
            Some(said().unwrap_or_else(|| state.label().into()))
        }
        AgentState::Limited => Some(out_of_usage(facts.resets_ms, facts.now_ms)),
        _ => None,
    };
    let size = facts.team.len();
    let waiting = facts.team.iter().filter(|s| s.waits_on_owner()).count();
    let working = facts.team.iter().filter(|s| s.working()).count();
    let team = (size > 0).then(|| match (waiting, working) {
        (0, 0) => TeamWords {
            text: if size == 1 {
                "1 agent".into()
            } else {
                format!("{size} agents")
            },
            tone: Tone::Quiet,
        },
        (0, n) => TeamWords {
            text: format!("{n} of {size} working"),
            tone: Tone::Live,
        },
        (n, _) => TeamWords {
            text: format!("{n} need{} you", if n == 1 { "s" } else { "" }),
            tone: Tone::Ask,
        },
    });
    let subagents = match facts.subagents {
        0 => None,
        1 => Some("1 subagent".into()),
        n => Some(format!("{n} subagents")),
    };
    let finished = facts.unread
        && matches!(
            state,
            AgentState::Idle | AgentState::Unknown | AgentState::Exited
        );
    let last = (ask.is_none() && !facts.starting && (facts.master || finished))
        .then(said)
        .flatten()
        .filter(|line| line != state.label());
    Words {
        ask,
        team,
        subagents,
        last,
        // One that ended with something unread still has it to say.
        rests: (facts.put_away || state == AgentState::Exited && !facts.unread)
            && !facts.starting
            && !facts.master,
    }
}

/// The line on a message box's top edge: what the agent is at, whenever it
/// isn't simply ready.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Strip {
    pub state: AgentState,
    pub text: String,
    /// The app counts up from here beside the text; none where the text says the time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// The chat a tap on the text opens: the member a team waits for or works through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StripFacts {
    pub state: Option<AgentState>,
    /// Its host's name, when it can't be reached.
    pub away: Option<String>,
    /// Its sandbox's name and why it is down.
    pub sandbox: Option<String>,
    pub sandbox_down: Option<String>,
    /// A card in the chat takes the answer it waits for (`Chat::asking` names its message):
    /// the card says so, and the line isn't there to say it again.
    pub asked: bool,
    /// Who shares it: an approval of its agent is theirs to give.
    pub sharer: Option<String>,
    /// The plan's step in hand.
    pub step: Option<String>,
    /// The tool call a running turn has in flight.
    pub call: Option<Call>,
    /// Whom an idle manager's team waits for or works through, as the server words it.
    pub member: Option<vendetta_app_wire::TopicMember>,
    /// Background jobs that keep an ended turn going, and since when.
    pub jobs: u32,
    pub jobs_since_ms: Option<i64>,
    pub resets_ms: Option<i64>,
    /// Since when it compacts its conversation, if it does.
    pub compacting_ms: Option<i64>,
    /// When the turn started, or when it began to wait.
    pub since_ms: Option<i64>,
    /// An ended conversation that a message can't start again.
    pub over: bool,
    pub now_ms: i64,
}

/// "Editing session.ts", "Running cargo test": a call that is going on.
pub fn doing(call: &Call) -> String {
    use crate::markdown::ToolKind;
    let detail = call.detail();
    let file = detail.rsplit('/').next().unwrap_or(&detail);
    match (crate::markdown::tool_kind(&call.name), detail.as_str()) {
        (ToolKind::Todo, _) => "Planning".into(),
        (ToolKind::Agent, _) => "Starting an agent".into(),
        (ToolKind::Terminal, "") => "Running a command".into(),
        (ToolKind::Read, "") => "Reading".into(),
        (ToolKind::Edit, "") => "Editing".into(),
        (ToolKind::Search, "") => "Searching".into(),
        (ToolKind::Web, "") => "Reading the web".into(),
        (ToolKind::Terminal, detail) => format!("Running {detail}"),
        (ToolKind::Read, _) => format!("Reading {file}"),
        (ToolKind::Edit, _) => format!("Editing {file}"),
        (ToolKind::Search, detail) => format!("Searching {detail}"),
        (ToolKind::Web, detail) => format!("Reading {detail}"),
        (ToolKind::Other, _) => format!("Using {}", call.name),
    }
}

/// What an agent that compacts its conversation is at.
pub const COMPACTING: &str = "Compacting\u{2026}";

/// Whether a compaction is what an agent in `state` shows.
pub fn compacts(state: AgentState) -> bool {
    matches!(
        state,
        AgentState::Running
            | AgentState::Idle
            | AgentState::TeamWorking
            | AgentState::Limited
            | AgentState::Unknown
    )
}

/// None for an agent that is ready: there is nothing to say.
pub fn strip(facts: &StripFacts) -> Option<Strip> {
    let state = facts.state.unwrap_or(AgentState::Unknown);
    let say = |state, text: String, since_ms| {
        Some(Strip {
            state,
            text,
            since_ms: known(since_ms),
            opens: None,
        })
    };
    if let Some(host) = &facts.away {
        return say(AgentState::Unknown, format!("{host} is unreachable"), None);
    }
    // An ended one runs nowhere: its sandbox down says nothing of it.
    if let (Some(sandbox), Some(why)) = (&facts.sandbox, &facts.sandbox_down)
        && state != AgentState::Exited
    {
        return say(AgentState::Unknown, format!("{sandbox} is {why}"), None);
    }
    // Beside a turn or between two: it is what the agent is at. What waits for the owner is said
    // first, and one starting or ended compacts nothing.
    if facts.compacting_ms.is_some() && compacts(state) {
        return say(AgentState::Running, COMPACTING.into(), facts.compacting_ms);
    }
    let step = || {
        facts
            .step
            .clone()
            .filter(|step| !step.trim().is_empty())
            .or_else(|| facts.call.as_ref().map(doing))
    };
    match state {
        AgentState::Question | AgentState::Approval if facts.asked => None,
        AgentState::Question => say(state, "Waiting for your answer".into(), facts.since_ms),
        AgentState::Approval => say(
            state,
            match &facts.sharer {
                Some(name) => format!("Waiting for {name}'s approval"),
                None => "Waiting for your approval".into(),
            },
            facts.since_ms,
        ),
        AgentState::Limited => say(state, out_of_usage(facts.resets_ms, facts.now_ms), None),
        AgentState::Running if facts.jobs > 0 => say(
            state,
            crate::words::background_head(facts.jobs),
            facts.jobs_since_ms,
        ),
        AgentState::Running => say(
            state,
            step().unwrap_or_else(|| state.label().into()),
            facts.since_ms,
        ),
        AgentState::Starting => say(state, "Starting".into(), facts.since_ms),
        AgentState::Idle | AgentState::TeamWorking => match &facts.member {
            Some(member) => Some(Strip {
                state: member.state.into(),
                text: member.text.clone(),
                since_ms: None,
                opens: member.topic.clone(),
            }),
            None if state == AgentState::Idle => None,
            None => say(state, "Its team is working".into(), None),
        },
        AgentState::Exited if facts.over => say(state, state.label().to_owned(), None),
        AgentState::Exited => say(
            state,
            format!("{}, a message starts it again", state.label()),
            None,
        ),
        AgentState::Unknown => None,
    }
}

/// An unread count as rows and badges show it: "99+" past 99.
pub fn unread_count(count: u32) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

/// The order counts go in: what needs the owner first, exited last.
pub const COUNTED: [AgentState; 9] = [
    AgentState::Approval,
    AgentState::Question,
    AgentState::Running,
    AgentState::Starting,
    AgentState::TeamWorking,
    AgentState::Limited,
    AgentState::Idle,
    AgentState::Unknown,
    AgentState::Exited,
];

/// States counted in `COUNTED`'s order, only those there are.
pub fn counts(states: impl IntoIterator<Item = AgentState>) -> Vec<(AgentState, u32)> {
    let mut by = [0u32; 9];
    for state in states {
        if let Some(at) = COUNTED.iter().position(|s| *s == state) {
            by[at] += 1;
        }
    }
    COUNTED
        .iter()
        .zip(by)
        .filter(|(_, n)| *n > 0)
        .map(|(s, n)| (*s, n))
        .collect()
}

/// "2 working, 1 question waiting, 3 ended", or "No agents".
pub fn spoken(counts: &[(AgentState, u32)]) -> String {
    let parts: Vec<String> = counts
        .iter()
        .map(|(state, n)| format!("{n} {}", state.label().trim_end_matches('…').to_lowercase()))
        .collect();
    if parts.is_empty() {
        "No agents".into()
    } else {
        parts.join(", ")
    }
}

/// A manager's team strip: `members` each once, at any depth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TeamFold {
    /// "3 members", folded "3 members hidden, 1 needs you".
    pub summary: String,
    /// "Expand team" while folded, else "Collapse team".
    pub action: String,
    /// Folded, its members by state; open, none.
    pub counts: Vec<(AgentState, u32)>,
    /// Folded, how many hidden members need the owner.
    pub waiting: u32,
    /// Its members by state, read aloud: "2 working, 1 starting".
    pub spoken: String,
}

pub fn team_fold(members: &[AgentState], folded: bool) -> TeamFold {
    let n = members.len();
    let noun = if n == 1 {
        "1 member".to_string()
    } else {
        format!("{n} members")
    };
    let waiting = if folded {
        members.iter().filter(|s| s.waits_on_owner()).count() as u32
    } else {
        0
    };
    let summary = match (folded, waiting) {
        (false, _) => noun,
        (true, 0) => format!("{noun} hidden"),
        (true, w) => format!(
            "{noun} hidden, {w} need{} you",
            if w == 1 { "s" } else { "" }
        ),
    };
    TeamFold {
        summary,
        action: if folded {
            "Expand team"
        } else {
            "Collapse team"
        }
        .into(),
        counts: if folded {
            counts(members.iter().copied())
        } else {
            Vec::new()
        },
        waiting,
        spoken: spoken(&counts(members.iter().copied())),
    }
}

/// An exited conversation history lists.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Ended {
    /// Its project, as the list titles its section.
    pub project: String,
    #[serde(default)]
    pub topic: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Live agents by state, in `COUNTED`'s order, exited left out.
    pub counts: Vec<(AgentState, u32)>,
    /// Exited chats here, and history's exited conversations here whose chat no list holds.
    pub exited: u32,
    /// The state that waits on the owner here, the most urgent of them.
    pub attention: Option<AgentState>,
    /// What VoiceOver reads after the name.
    pub spoken: String,
}

/// A project's header counts: `states` are its chats' (each once), `ended`
/// history's exited conversations, `held` every chat the app holds.
pub fn summary(
    name: &str,
    states: &[AgentState],
    ended: &[Ended],
    held: &HashSet<&str>,
) -> Summary {
    let counts = counts(states.iter().copied().filter(|s| *s != AgentState::Exited));
    let exited = states.iter().filter(|s| **s == AgentState::Exited).count()
        + ended
            .iter()
            .filter(|e| e.project == name && !e.topic.as_deref().is_some_and(|t| held.contains(t)))
            .count();
    let mut all = counts.clone();
    if exited > 0 {
        all.push((AgentState::Exited, exited as u32));
    }
    Summary {
        attention: counts.iter().map(|(s, _)| *s).find(|s| s.waits_on_owner()),
        spoken: spoken(&all),
        counts,
        exited: exited as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../../fixtures/kit/chat_row.json")).unwrap()
    }

    fn states(v: &Value) -> Vec<AgentState> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| AgentState::parse(s.as_str().unwrap()))
            .collect()
    }

    fn counted(counts: &[(AgentState, u32)]) -> Vec<String> {
        counts
            .iter()
            .map(|(s, n)| format!("{n} {}", s.name()))
            .collect()
    }

    #[test]
    fn rows() {
        for case in fixture()["rows"].as_array().unwrap() {
            let facts: RowFacts = serde_json::from_value(case["facts"].clone()).unwrap();
            let got = serde_json::to_value(look(&facts)).unwrap();
            assert_eq!(got, case["look"], "{}", case["name"]);
        }
    }

    #[test]
    fn a_strip_says_what_the_agent_is_at() {
        for case in fixture()["strips"].as_array().unwrap() {
            let facts: StripFacts = serde_json::from_value(case["facts"].clone()).unwrap();
            assert_eq!(
                serde_json::to_value(strip(&facts)).unwrap(),
                case["strip"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn an_approval_asks_for_the_call_it_holds() {
        for case in fixture()["asks"].as_array().unwrap() {
            let approval = serde_json::from_value(case["approval"].clone()).unwrap();
            assert_eq!(
                serde_json::to_value(asks(&approval)).unwrap(),
                case["asks"],
                "{}",
                case["name"]
            );
            let whole = case["whole"].as_bool().unwrap_or(true);
            assert_eq!(says_all(&approval), whole, "{}", case["name"]);
        }
    }

    #[test]
    fn words_say_what_waits_the_team_and_the_subagents() {
        for case in fixture()["words"].as_array().unwrap() {
            let facts: WordFacts = serde_json::from_value(case["facts"].clone()).unwrap();
            let got = serde_json::to_value(words(&facts)).unwrap();
            assert_eq!(got, case["words"], "{}", case["name"]);
        }
    }

    #[test]
    fn teams() {
        for case in fixture()["teams"].as_array().unwrap() {
            let fold = team_fold(&states(&case["members"]), case["folded"].as_bool().unwrap());
            assert_eq!(
                fold.summary,
                case["summary"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                fold.action,
                case["action"].as_str().unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                counted(&fold.counts),
                case["counts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c.as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                fold.spoken,
                case["spoken"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn summaries() {
        for case in fixture()["summaries"].as_array().unwrap() {
            let ended: Vec<Ended> = serde_json::from_value(case["ended"].clone()).unwrap();
            let held: Vec<String> = serde_json::from_value(case["held"].clone()).unwrap();
            let held: HashSet<&str> = held.iter().map(String::as_str).collect();
            let s = summary(
                case["project"].as_str().unwrap(),
                &states(&case["states"]),
                &ended,
                &held,
            );
            let name = &case["name"];
            assert_eq!(
                counted(&s.counts),
                case["counts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c.as_str().unwrap().to_string())
                    .collect::<Vec<_>>(),
                "{name}"
            );
            assert_eq!(s.exited as u64, case["exited"].as_u64().unwrap(), "{name}");
            assert_eq!(
                s.attention.map(|a| a.name()),
                case["attention"].as_str(),
                "{name}"
            );
            assert_eq!(s.spoken, case["spoken"].as_str().unwrap(), "{name}");
        }
    }
}

#[cfg(test)]
mod right_tests {
    use super::*;
    use vendetta_app_wire::{PullState, TopicGit, TopicPull};

    #[test]
    fn the_right_column_reads_the_wait_then_the_git() {
        assert_eq!(waited(0, 30_000), "now");
        assert_eq!(waited(0, 29 * 60_000), "29m");
        assert_eq!(waited(0, 3 * 3_600_000), "3h");
        assert_eq!(waited(0, 3 * 86_400_000), "3d");
        assert_eq!(waited(5, 0), "now");
        let lines = TopicGit {
            added: 214,
            removed: 88,
            pr: None,
        };
        assert_eq!(
            right(Some(1), 60_001, Some(&lines)),
            Right {
                waited: Some("1m".into()),
                git: Some("+214 \u{2212}88".into()),
                pull: None,
            }
        );
        let pr = TopicGit {
            added: 9,
            removed: 0,
            pr: Some(TopicPull {
                number: 412,
                state: PullState::Merged,
            }),
        };
        let shown = right(None, 0, Some(&pr));
        assert_eq!(
            (shown.git.as_deref(), shown.pull),
            (Some("#412"), Some(PullState::Merged))
        );
        assert_eq!(shown.waited, None);
        let none = TopicGit {
            added: 0,
            removed: 0,
            pr: None,
        };
        assert_eq!(right(None, 0, Some(&none)).git, None);
    }

    /// A chat without messages whose creation is not known has the time 0.
    #[test]
    fn a_time_of_zero_is_no_time() {
        let now = 1_798_000_000_000;
        assert_eq!(right(Some(0), now, None).waited, None);
        let mut facts = StripFacts {
            state: Some(AgentState::Approval),
            since_ms: Some(0),
            ..Default::default()
        };
        assert_eq!(strip(&facts).unwrap().since_ms, None);
        facts.since_ms = Some(now);
        assert_eq!(strip(&facts).unwrap().since_ms, Some(now));
    }
}
