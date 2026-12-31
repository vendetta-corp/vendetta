//! What a chat's actions menus list, in sections, each item with its title
//! and whether it is destructive or can be chosen now: on a chat row, in the
//! overview, on the board (its window's menu puts the chat and a voice note
//! first), and in the chooser's Alt+. menu ([`menu`]); in the open chat's bar
//! ([`bar`]); and as a row's swipe actions ([`swipes`]). The apps map each
//! action to their glyph and handler, draw a rule between sections, and leave
//! out what they cannot do.
use crate::models::{AgentState, Topic};
use crate::team;
use serde::{Deserialize, Serialize};
use vendetta_app_wire::DeletionState;

/// Where the menu shows and what the app knows beyond the chat's topic.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Context {
    /// On the board: Open chat and a voice note first.
    pub window: bool,
    /// Interrupt, which ends the turn, where the agent's terminal shows.
    pub interrupt: bool,
    /// Vendetta transcribes voice, so voice notes are offered.
    pub voice: bool,
    /// Voice mode can talk with the chat.
    pub voice_mode: bool,
    /// The chat, or a manager's team at any depth, has something unread.
    pub unread: bool,
    /// Its agent is out of reach, by its worker, its sandbox or its sharer: the chat is read-only.
    pub unreachable: bool,
    /// Its computer is what is out of reach: a Delete waits for it.
    pub host_away: bool,
    /// The owner pinned its agent.
    pub pinned: bool,
    /// The row's manager, beneath whom it is drawn: Remove from manager leaves that one's team.
    pub under: Option<String>,
    /// Actions on their way to the server, chosen again only once answered.
    pub pending: Vec<String>,
    /// The bar's chat is the root chat, with no agent of its own.
    pub root: bool,
    /// Its harness supports moving and at least one other linked computer exists.
    pub can_move: bool,
    /// The chat's harness declares `headless`.
    pub harness_headless: bool,
    /// The server's `agents restart` takes `headless`.
    pub restart_headless: bool,
}

/// What the menu reads of the chat itself.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Chat {
    pub master: bool,
    pub manager: bool,
    /// A manager's replies to team updates alert the owner (its effective
    /// Manager updates setting).
    pub team_updates: bool,
    /// Its managers' chats.
    pub managers: Vec<String>,
    pub muted: bool,
    pub kept: bool,
    pub ephemeral: bool,
    /// The owner snoozed it.
    pub snoozed: bool,
    /// The owner settled it, or it settled on its own.
    pub settled: bool,
    /// Its project's vendetta.toml declares it.
    pub declared: bool,
    /// A declared agent paused, idle-stopped, or failed, which Start starts again.
    pub startable: bool,
    /// A new agent starts (`Topic.start`).
    pub starting: bool,
    /// Its start failed and can run again.
    pub retry: bool,
    /// Its agent works a turn, or one of the owner's own waits on an approval: Interrupt ends it.
    pub running: bool,
    /// Its agent is gone.
    pub exited: bool,
    /// Its conversation can't go on (`Topic.ended`): nobody would hear what is said in it.
    pub over: bool,
    /// Another person shares it, and whether their Vendetta answers.
    pub shared: Option<bool>,
    /// The owner's Stop reached it, while it runs on.
    pub stopping: bool,
    /// It runs an older build of its harness than a launch starts now.
    pub update: bool,
    /// Its deletion waits for its computer, and can be taken back.
    pub delete_waits: bool,
    /// Its computer is deleting it.
    pub delete_sent: bool,
    /// Its agent runs in a sandbox.
    pub sandbox: bool,
    /// Its agent is in the middle of a turn (running, asking, waiting on approval, or starting).
    pub in_turn: bool,
    /// Its agent runs without a terminal.
    pub headless: bool,
    /// A chat of several agents (`Topic.group_chat`), with none of its own.
    pub group: bool,
    /// Who keeps the group can't be reached: it is neither stopped nor changed.
    pub group_away: bool,
    /// The group takes nothing more (`TopicGroup.out_of_use`): it is only read or deleted.
    pub group_closed: bool,
    /// Another keeps the group and this person is in it (`TopicGroup.you`): they may only leave.
    pub group_guest: bool,
}

impl Chat {
    pub fn of(topic: &Topic) -> Chat {
        let declared = topic.declared.as_ref();
        let deletion = topic.deletion.as_ref().map(|deletion| deletion.state);
        Chat {
            master: topic.master,
            manager: topic.manager,
            team_updates: topic.team_updates.unwrap_or(false),
            managers: topic.managers.clone(),
            muted: topic.muted,
            kept: topic.kept,
            ephemeral: topic.ephemeral,
            snoozed: topic.snoozed_until_ms.is_some(),
            settled: topic.settled.is_some(),
            declared: declared.is_some(),
            startable: declared.is_some_and(|d| d.paused || d.idle_stopped || d.failed.is_some()),
            starting: topic.start.is_some(),
            retry: topic
                .start
                .as_ref()
                .is_some_and(|s| s.phase == vendetta_app_wire::StartPhase::Failed && s.retry),
            running: topic.state == AgentState::Running
                || topic.state == AgentState::Approval && topic.linked().is_none(),
            exited: topic.state == AgentState::Exited,
            over: topic.ended.is_some(),
            shared: topic.linked(),
            stopping: topic.stopping_ms.is_some(),
            update: topic.stale_build.is_some(),
            delete_waits: deletion == Some(DeletionState::Waits),
            delete_sent: deletion == Some(DeletionState::Sent),
            sandbox: topic.sandbox.is_some(),
            in_turn: matches!(
                topic.state,
                AgentState::Running
                    | AgentState::Approval
                    | AgentState::Question
                    | AgentState::Starting
            ),
            headless: topic.headless,
            group: topic.group_chat.is_some(),
            group_away: topic.group_chat.as_ref().is_some_and(|group| group.away),
            group_closed: (topic.group_chat.as_ref()).is_some_and(|g| g.out_of_use.is_some()),
            group_guest: (topic.group_chat.as_ref())
                .is_some_and(|g| g.you != vendetta_app_wire::GROUP_OWNER),
        }
    }
}

/// One item of the menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// What it does: `open`, `voiceNote`, `interrupt`, `read`, `pin`, `unpin`,
    /// `mute`, `unmute`, `teamUpdatesOn`, `teamUpdatesOff`, `snooze`, `unsnooze`, `settle`, `unsettle`, `keep`, `unkeep`, `ephemeral`, `notEphemeral`,
    /// `usage`, `terminal`, `voiceMode`, `rename`, `picture`,
    /// `removeFromManager`, `managers`, `teamChoices`, `stopManaging`,
    /// `start`, `retry`, `restart`, `goHeadless`, `goTerminal`, `pause`, `stop`, `delete`, `takeBack`.
    pub action: &'static str,
    pub title: String,
    /// Stopping and deleting end the agent; both ask first.
    pub destructive: bool,
    pub enabled: bool,
    /// Counted on the menu's button: a waiting update for Restart.
    pub badge: Option<String>,
    /// A toggle's state, for an action that is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

/// What a chat offers none of while its agent starts.
const STARTING_HIDDEN: &[&str] = &[
    "interrupt",
    "voiceNote",
    "voiceMode",
    "restart",
    "goHeadless",
    "goTerminal",
    "stop",
    "pause",
];
/// What a read-only chat keeps while its agent is out of reach: reading it,
/// and the owner's own mute and read marker.
const UNREACHABLE_KEPT: &[&str] = &[
    "open",
    "read",
    "mute",
    "unmute",
    "snooze",
    "unsnooze",
    "settle",
    "unsettle",
    "teamUpdatesOn",
    "teamUpdatesOff",
    "takeBack",
];

/// The base action a pending entry names for a toggled one.
fn base(action: &str) -> &str {
    match action {
        "unpin" => "pin",
        "unmute" => "mute",
        "teamUpdatesOn" | "teamUpdatesOff" => "teamUpdates",
        "unkeep" => "keep",
        "unsnooze" => "snooze",
        "unsettle" => "settle",
        "notEphemeral" => "ephemeral",
        "goHeadless" | "goTerminal" => "restart",
        "pause" => "stop",
        other => other,
    }
}

/// What a chat's menus call an action.
pub fn title(action: &str) -> &'static str {
    match action {
        "open" => "Open chat",
        "interrupt" => "Interrupt",
        "voiceNote" => "Send voice note",
        "read" => "Mark as read",
        "pin" => "Pin",
        "unpin" => "Unpin",
        "mute" => "Mute",
        "unmute" => "Unmute",
        "teamUpdatesOn" => "Notify on team updates",
        "teamUpdatesOff" => "Quiet team updates",
        "snooze" => "Snooze…",
        "unsnooze" => "Unsnooze",
        "settle" => "Settle",
        "unsettle" => "Unsettle",
        "keep" => "Keep",
        "unkeep" => "Don't keep",
        "ephemeral" => "Make ephemeral",
        "notEphemeral" => "Not ephemeral",
        "usage" => "Usage & context",
        "terminal" => "View terminal",
        "voiceMode" => "Voice mode",
        "rename" => "Rename…",
        "move" => "Move to another computer…",
        "picture" => "Change picture…",
        "removeFromManager" => "Remove from manager",
        "managers" => "Managers…",
        "teamChoices" => "Team model & effort…",
        "stopManaging" => "Stop managing…",
        "retry" => "Retry start",
        "start" => "Start",
        "restart" => "Restart",
        "goHeadless" => "Go on headless",
        "goTerminal" => "Go on in a terminal",
        "pause" => "Pause agent",
        "stop" => "Stop agent",
        "delete" => "Delete agent…",
        "takeBack" => "Take back deletion",
        "photos" => "Photos and videos",
        "refresh" => "Refresh",
        "search" => "Search in chat",
        "agents" => "Agents",
        "leaveGroup" => "Leave group…",
        "newInTeam" => "New agent in team…",
        _ => "",
    }
}

/// The manager whose team Remove from manager leaves: the one it is drawn
/// beneath, else its only one; none for every team.
pub fn leaving<'a>(topic: &'a Chat, under: Option<&str>) -> Option<&'a str> {
    under
        .and_then(|under| topic.managers.iter().find(|m| *m == under))
        .or_else(|| (topic.managers.len() == 1).then(|| &topic.managers[0]))
        .map(String::as_str)
}

/// Notify on team updates, or Quiet team updates once they notify: a manager's
/// own setting, which overrides the global Manager updates one.
fn team_updates(topic: &Chat) -> &'static str {
    if topic.team_updates {
        "teamUpdatesOff"
    } else {
        "teamUpdatesOn"
    }
}

/// Snooze and Settle, or what undoes them: the owner's own, for any chat but the Master.
fn lifecycle(topic: &Chat) -> Vec<&'static str> {
    if topic.master {
        return vec![];
    }
    vec![
        if topic.snoozed { "unsnooze" } else { "snooze" },
        if topic.settled { "unsettle" } else { "settle" },
    ]
}

/// Delete, or while a deletion waits for the chat's computer what takes it back; none once that
/// computer is deleting it.
fn deletion(topic: &Chat) -> Option<&'static str> {
    match topic {
        Chat {
            delete_waits: true, ..
        } => Some("takeBack"),
        Chat {
            delete_sent: true, ..
        } => None,
        _ => Some("delete"),
    }
}

/// Stop for a group's whole chat, where that is taken now.
fn group_stop(topic: &Chat) -> Option<&'static str> {
    (!topic.group_away && !topic.group_closed).then_some("interrupt")
}

/// Mute or Unmute: a group's is its keeper's for the owner, for who is only in it their own app's.
fn group_mute(topic: &Chat) -> Option<&'static str> {
    let is_taken = topic.group_guest || !(topic.group_away || topic.group_closed);
    is_taken.then_some(if topic.muted { "unmute" } else { "mute" })
}

/// Rename and Delete of a group, or for who is only in it Leave, where they are taken now.
fn group_changes(topic: &Chat) -> Vec<&'static str> {
    match topic {
        Chat {
            group_away: true, ..
        } => vec![],
        Chat {
            group_guest: true, ..
        } => vec!["leaveGroup"],
        Chat {
            group_closed: true, ..
        } => vec!["delete"],
        _ => vec!["rename", "delete"],
    }
}

/// [`actions`] of a group: what a chat has, and nothing an agent has.
fn group_actions(topic: &Chat, c: &Context) -> Vec<Vec<&'static str>> {
    let mut rest = if c.unread { vec!["read"] } else { vec![] };
    rest.extend(group_mute(topic));
    rest.extend(lifecycle(topic));
    rest.extend(group_changes(topic));
    let first = if c.window { vec!["open"] } else { vec![] };
    let stop = group_stop(topic).filter(|_| c.interrupt);
    let mut sections = vec![first, stop.into_iter().collect(), rest];
    sections.retain(|section| !section.is_empty());
    sections
}

/// [`bar_actions`] of a group.
fn group_bar(topic: &Chat, c: &Context) -> Vec<Vec<&'static str>> {
    let mut reads: Vec<&'static str> = group_stop(topic).into_iter().collect();
    reads.extend(["photos", "refresh", "search"]);
    let mut own = lifecycle(topic);
    own.extend(group_mute(topic));
    if c.unread {
        own.push("read");
    }
    let mut sections = vec![reads, own, group_changes(topic)];
    sections.retain(|section| !section.is_empty());
    sections
}

/// The actions of a chat's menu in sections: Open chat and a voice note
/// where nothing else opens it, Interrupt where the agent's terminal shows,
/// then the rest. The Master is never renamed, kept, or deleted, and an
/// exited agent is not stopped. A declared agent is named and teamed by its
/// file; its stop is Pause, and Start shows while it is paused or failed. A
/// chat another person shares keeps reading it, its mute, and, while the
/// sharer answers, what drives it. While its agent starts it is neither
/// interrupted, stopped, nor talked to; nor is one whose conversation can't go
/// on. While its agent is out of reach it keeps only opening it, its mute, and
/// its read marker, and Delete while it is its computer that is away.
pub fn actions(topic: &Chat, c: &Context) -> Vec<Vec<&'static str>> {
    if topic.group {
        return group_actions(topic, c);
    }
    let drives = topic.shared.unwrap_or(true);
    let manages = topic.shared.is_none();
    let hears = drives && !topic.over;
    let voice = c.voice && hears;
    let mut rest: Vec<&'static str> = Vec::new();
    if !c.window && voice {
        rest.push("voiceNote");
    }
    if c.unread {
        rest.push("read");
    }
    let mute = if topic.muted { "unmute" } else { "mute" };
    let declared = topic.declared;
    if !manages {
        rest.extend([mute, "usage"]);
        if !topic.headless {
            rest.push("terminal");
        }
        if c.voice_mode && hears {
            rest.push("voiceMode");
        }
        rest.extend(lifecycle(topic));
    } else {
        // Pins are the owner's own agents': never a shared chat's or the Master's.
        if !topic.master {
            rest.push(if c.pinned { "unpin" } else { "pin" });
        }
        rest.push(mute);
        // Auto-delete never removes the Master, so it is never kept.
        if !topic.master {
            rest.push(if topic.kept { "unkeep" } else { "keep" });
            if !declared {
                rest.push(if topic.ephemeral {
                    "notEphemeral"
                } else {
                    "ephemeral"
                });
            }
        }
        rest.push("usage");
        if !topic.headless {
            rest.push("terminal");
        }
        if c.voice_mode && hears {
            rest.push("voiceMode");
        }
        let teamed = !topic.master && !declared;
        if teamed {
            rest.push("rename");
        }
        if teamed && !topic.sandbox && !topic.starting && c.can_move {
            rest.push("move");
        }
        rest.push("picture");
        // After the items that always had a place, so none of them moves.
        rest.extend(lifecycle(topic));
        if teamed && !topic.managers.is_empty() {
            rest.push("removeFromManager");
        }
        if teamed {
            rest.push("managers");
        }
        if !topic.master && topic.manager {
            rest.push(team_updates(topic));
            rest.push("teamChoices");
            if topic.managers.is_empty() && !declared {
                rest.push("stopManaging");
            }
        }
        if declared && topic.startable {
            rest.push("start");
        }
        if topic.retry {
            rest.push("retry");
        }
        if !topic.exited {
            rest.push("restart");
            if can_switch_headless(topic, c) {
                rest.push(switch_action(topic));
            }
            rest.push(if declared { "pause" } else { "stop" });
        }
        if !topic.master {
            rest.extend(deletion(topic));
        }
    }
    let first = if !c.window {
        vec![]
    } else if voice {
        vec!["open", "voiceNote"]
    } else {
        vec!["open"]
    };
    let interrupt = if c.interrupt && drives {
        vec!["interrupt"]
    } else {
        vec![]
    };
    let mut sections = vec![first, interrupt, rest];
    for section in &mut sections {
        if topic.starting {
            section.retain(|a| !STARTING_HIDDEN.contains(a));
        }
        if c.unreachable {
            section.retain(|a| {
                UNREACHABLE_KEPT.contains(a) || c.host_away && matches!(*a, "delete" | "move")
            });
        }
    }
    sections.retain(|s| !s.is_empty());
    sections
}

/// The chat's menu as it shows now; `title_of` names another chat, for
/// Remove from manager.
pub fn menu(
    topic: &Chat,
    c: &Context,
    title_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<Vec<Item>> {
    actions(topic, c)
        .into_iter()
        .map(|section| {
            section
                .into_iter()
                .map(|action| item(topic, c, title_of, action))
                .collect()
        })
        .collect()
}

fn item(
    topic: &Chat,
    c: &Context,
    title_of: &dyn Fn(&str) -> Option<String>,
    action: &'static str,
) -> Item {
    let pending = c.pending.iter().any(|p| base(p) == base(action));
    let enabled = !pending
        && match action {
            "interrupt" => topic.running,
            // Not while its Stop is on its way.
            "restart" | "goHeadless" | "goTerminal" => !topic.stopping,
            // An exited agent has nothing left to stop.
            "stop" | "pause" => !topic.exited,
            _ => true,
        };
    let update = action == "restart" && topic.update;
    let title = match action {
        "removeFromManager" => match leaving(topic, c.under.as_deref()) {
            None => "Remove from every team".to_owned(),
            Some(from) => match title_of(from) {
                Some(name) => format!(
                    "Remove from {}'s team",
                    team::shortened(&name, team::NAME_LIMIT)
                ),
                None => title(action).to_owned(),
            },
        },
        "interrupt" if topic.group => "Stop".to_owned(),
        "delete" if topic.group => "Delete group…".to_owned(),
        "restart" if update => "Restart · update available".to_owned(),
        _ => title(action).to_owned(),
    };
    Item {
        action,
        title,
        destructive: matches!(action, "stop" | "pause" | "delete" | "leaveGroup"),
        enabled,
        badge: update.then(|| "1".to_owned()),
        checked: None,
    }
}

/// Whether an agent's chat can restart it: the owner's own, live, in reach, not starting.
fn restartable(topic: &Chat, unreachable: bool) -> bool {
    !topic.group && !topic.exited && !topic.starting && topic.shared.is_none() && !unreachable
}

/// Whether a live agent's chat can switch between headless and a terminal:
/// the server supports it, the harness declares `headless`, and the chat is
/// not the Master's, not in a sandbox, not shared by another person, and not
/// declared by a project file.
pub fn can_switch_headless(topic: &Chat, c: &Context) -> bool {
    restartable(topic, c.unreachable)
        && c.restart_headless
        && c.harness_headless
        && !topic.master
        && !topic.sandbox
        && !topic.declared
}

/// The switch action for a chat: Go on in a terminal when headless, Go on headless otherwise.
pub fn switch_action(topic: &Chat) -> &'static str {
    if topic.headless {
        "goTerminal"
    } else {
        "goHeadless"
    }
}

/// Whether the open chat's bar offers Restart, enabled, for an agent's chat,
/// without building the menu.
pub fn restart_offered(topic: &Chat, unreachable: bool) -> bool {
    restartable(topic, unreachable) && !topic.stopping
}

/// Whether an agent's details offer another login: where Restart is, on a
/// server that takes one (`features.restart_login`), and not where a project
/// file or a sandbox decides it.
pub fn login_offered(topic: &Chat, unreachable: bool, restart_login: bool) -> bool {
    restart_login && restart_offered(topic, unreachable) && !topic.sandbox && !topic.declared
}

/// The open chat's bar menu: a waiting update's Restart first; then what
/// reads and drives it; then its pin, mute, and the plugins' items
/// (`plugins`); then, for the owner's own chat in reach, what changes or
/// ends it.
pub fn bar_actions(topic: &Chat, c: &Context) -> Vec<Vec<&'static str>> {
    if topic.group {
        return group_bar(topic, c);
    }
    let drives = topic.shared.unwrap_or(true);
    let manages = topic.shared.is_none();
    let away = c.unreachable;
    let agent = !c.root;
    let restartable = agent && restartable(topic, away);
    let mut update = vec![];
    if restartable && topic.update {
        update.push("restart");
    }
    let mut reads = vec![];
    // Always first in an agent's chat, so it never moves.
    if agent && drives && !away {
        reads.push("interrupt");
    }
    if c.voice_mode && drives && !topic.over && !away {
        reads.push("voiceMode");
    }
    if agent && !away && !topic.headless {
        reads.push("terminal");
    }
    reads.extend(["photos", "refresh", "search"]);
    if agent {
        reads.push("usage");
    }
    if c.root {
        reads.push("agents");
    }
    let mut own = vec![];
    let mut changes = vec![];
    if agent {
        if !topic.master && manages && !away {
            own.push(if c.pinned { "unpin" } else { "pin" });
        }
        own.extend(lifecycle(topic));
        own.push(if topic.muted { "unmute" } else { "mute" });
        if manages && topic.manager && !topic.master {
            own.push(team_updates(topic));
        }
        if away {
            if c.unread {
                own.push("read");
            }
        } else {
            own.push("plugins");
        }
        if manages && !away {
            let declared = topic.declared;
            if !topic.master {
                changes.push(if topic.kept { "unkeep" } else { "keep" });
                if !declared {
                    changes.push(if topic.ephemeral {
                        "notEphemeral"
                    } else {
                        "ephemeral"
                    });
                    changes.extend(["rename", "managers"]);
                    if !topic.sandbox && !topic.starting && c.can_move {
                        changes.push("move");
                    }
                }
            }
            if c.unread {
                changes.push("read");
            }
            if topic.manager && !topic.master {
                changes.extend(["teamChoices", "newInTeam"]);
            }
            changes.push("picture");
            if declared && topic.startable {
                changes.push("start");
            }
            if restartable && !topic.update {
                changes.push("restart");
            }
            if agent && can_switch_headless(topic, c) {
                changes.push(switch_action(topic));
            }
            if !(topic.exited && declared) {
                changes.push(if declared { "pause" } else { "stop" });
            }
            changes.extend(deletion(topic));
        } else if manages && !topic.master && (c.host_away || topic.delete_waits) {
            if c.host_away && !topic.declared && !topic.sandbox && !topic.starting && c.can_move {
                changes.push("move");
            }
            changes.extend(deletion(topic));
        }
    }
    let mut sections = vec![update, reads, own, changes];
    sections.retain(|s| !s.is_empty());
    sections
}

/// [`bar_actions`] as it shows now.
pub fn bar(topic: &Chat, c: &Context) -> Vec<Vec<Item>> {
    bar_actions(topic, c)
        .into_iter()
        .map(|section| {
            section
                .into_iter()
                .map(|action| {
                    let mut item = item(topic, c, &|_| None, action);
                    item.title = match action {
                        "pause" => "Pause agent".to_owned(),
                        "stop" => "Stop agent".to_owned(),
                        "delete" if !topic.group => "Delete agent and chat…".to_owned(),
                        _ => item.title,
                    };
                    // Keeping and making ephemeral clear each other: one at a time.
                    if action == "ephemeral" || action == "notEphemeral" {
                        item.enabled &= !c.pending.iter().any(|p| p == "keep");
                    }
                    item
                })
                .collect()
        })
        .collect()
}

/// A row's swipe actions: Read toward the leading edge while it has
/// something unread; Delete first (a full swipe deletes), Stop or Pause, Pin or Unpin, Snooze,
/// Settle and a voice note toward the trailing one. Snooze and Settle stay on any chat but the Master; a shared chat otherwise
/// keeps only its voice note while the sharer answers; a read-only one, only Read, and Delete
/// while its computer is away. The apps word Stop by its
/// stop control while a stop is on its way.
pub fn swipes(topic: &Chat, c: &Context) -> [Vec<Item>; 2] {
    let drives = topic.shared.unwrap_or(true);
    let manages = topic.shared.is_none();
    let away = c.unreachable;
    let leading = if c.unread { vec!["read"] } else { vec![] };
    let mut trailing = vec![];
    if topic.group {
        trailing.extend(group_changes(topic).into_iter().filter(|a| *a != "rename"));
    } else if manages && !topic.master && (!away || c.host_away || topic.delete_waits) {
        trailing.extend(deletion(topic));
    }
    if !away && !topic.group {
        if manages && !topic.exited && !topic.starting {
            trailing.push(if topic.declared { "pause" } else { "stop" });
        }
        if manages && !topic.master {
            trailing.push(if c.pinned { "unpin" } else { "pin" });
        }
    }
    // Snooze and Settle follow, so a full swipe still deletes.
    trailing.extend(lifecycle(topic));
    if !away && !topic.group && drives && c.voice && !topic.starting && !topic.over {
        trailing.push("voiceNote");
    }
    [leading, trailing].map(|side| {
        side.into_iter()
            .map(|action| {
                let mut item = item(topic, c, &|_| None, action);
                item.title = match action {
                    "read" => "Read",
                    "delete" => "Delete",
                    "leaveGroup" => "Leave",
                    "stop" => "Stop",
                    "pause" => "Pause",
                    "voiceNote" => "Voice note",
                    "takeBack" => "Take back",
                    other => title(other),
                }
                .to_owned();
                item
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Every case in `fixtures/kit/chat_menu.json`: the chat, the
    /// app's context, and the sections its menu lists.
    #[test]
    fn every_case_lists_its_sections() {
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/kit/chat_menu.json");
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut wrong = Vec::new();
        for case in fixture["cases"].as_array().unwrap() {
            let t: Chat = serde_json::from_value(case["chat"].clone()).unwrap();
            let c: Context = serde_json::from_value(case["context"].clone()).unwrap();
            let titles = |id: &str| case["titles"][id].as_str().map(str::to_owned);
            let shown = match case["menu"].as_str() {
                Some("bar") => bar(&t, &c),
                Some("swipes") => swipes(&t, &c).into(),
                _ => menu(&t, &c, &titles),
            };
            let got: Vec<Vec<String>> = shown
                .iter()
                .map(|s| s.iter().map(|i| i.action.to_owned()).collect())
                .collect();
            let expected: Vec<Vec<String>> =
                serde_json::from_value(case["sections"].clone()).unwrap();
            // The bar's one flag agrees with the bar it stands for.
            if case["menu"].as_str() == Some("bar")
                && !c.root
                && !c.pending.iter().any(|p| p == "restart")
            {
                let offered = shown
                    .iter()
                    .flatten()
                    .any(|i| i.action == "restart" && i.enabled);
                if restart_offered(&t, c.unreachable) != offered {
                    wrong.push(format!(
                        "{}: restart_offered is not {offered}",
                        case["name"]
                    ));
                }
            }
            if got != expected {
                wrong.push(format!(
                    "{}\n  want: {expected:?}\n  got:  {got:?}",
                    case["name"]
                ));
            }
            for (action, want) in case["items"].as_object().into_iter().flatten() {
                let Some(item) = shown.iter().flatten().find(|i| i.action == action) else {
                    wrong.push(format!("{}: no {action}", case["name"]));
                    continue;
                };
                let got = serde_json::to_value(item).unwrap();
                for (k, v) in want.as_object().unwrap() {
                    if got[k] != *v {
                        wrong.push(format!(
                            "{}: {action}.{k} is {}, not {v}",
                            case["name"], got[k]
                        ));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} cases differ:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn interrupt_ends_a_turn_that_waits_on_an_approval_of_the_owners_own_agent_alone() {
        let offered = |state: AgentState, linked: bool| {
            let topic = Topic {
                state,
                shared: linked
                    .then(|| serde_json::from_str(r#"{"by": "Ana", "state": "linked"}"#).unwrap()),
                ..Topic::default()
            };
            let chat = Chat::of(&topic);
            assert_eq!(chat.shared.is_some(), linked);
            let ctx = Context {
                interrupt: true,
                ..Context::default()
            };
            menu(&chat, &ctx, &|_| None)
                .into_iter()
                .flatten()
                .any(|item| item.action == "interrupt" && item.enabled)
        };
        assert!(offered(AgentState::Running, false) && offered(AgentState::Approval, false));
        assert!(offered(AgentState::Running, true) && !offered(AgentState::Approval, true));
        assert!(!offered(AgentState::Idle, false) && !offered(AgentState::Question, false));
    }

    #[test]
    fn move_stays_offered_when_host_is_away_and_stays_hidden_for_shared_or_sandbox() {
        let off_ctx = Context {
            unreachable: true,
            host_away: true,
            can_move: true,
            ..Context::default()
        };
        let running = Chat {
            in_turn: true,
            running: true,
            ..Chat::default()
        };
        // Both bar and menu offer Move enabled mid-turn, both online and while host is away.
        let online_ctx = Context {
            can_move: true,
            ..Context::default()
        };
        for ctx in [&online_ctx, &off_ctx] {
            for shown in [bar(&running, ctx), menu(&running, ctx, &|_| None)] {
                let item = shown
                    .iter()
                    .flatten()
                    .find(|i| i.action == "move")
                    .expect("move offered");
                assert!(item.enabled);
                assert_eq!(item.title, "Move to another computer…");
            }
        }
        // Hidden when unreachable for another reason (not host_away), for a sandbox, or for another person's chat.
        let other_unreachable = Context {
            unreachable: true,
            host_away: false,
            can_move: true,
            ..Context::default()
        };
        let sandbox = Chat {
            sandbox: true,
            ..Chat::default()
        };
        let shared = Chat {
            shared: Some(true),
            ..Chat::default()
        };
        for (chat, ctx) in [
            (&running, &other_unreachable),
            (&sandbox, &off_ctx),
            (&shared, &off_ctx),
        ] {
            assert!(bar(chat, ctx).iter().flatten().all(|i| i.action != "move"));
            assert!(
                menu(chat, ctx, &|_| None)
                    .iter()
                    .flatten()
                    .all(|i| i.action != "move")
            );
        }
    }

    #[test]
    fn headless_chat_omits_view_terminal_from_menus() {
        let regular = Chat::default();
        let headless = Chat {
            headless: true,
            ..Chat::default()
        };
        let c = Context::default();
        assert!(
            actions(&regular, &c)
                .iter()
                .flatten()
                .any(|a| *a == "terminal")
        );
        assert!(
            !actions(&headless, &c)
                .iter()
                .flatten()
                .any(|a| *a == "terminal")
        );
        assert!(
            bar_actions(&regular, &c)
                .iter()
                .flatten()
                .any(|a| *a == "terminal")
        );
        assert!(
            !bar_actions(&headless, &c)
                .iter()
                .flatten()
                .any(|a| *a == "terminal")
        );
    }

    #[test]
    fn another_login_is_offered_where_a_restart_can_take_one() {
        let agent = Chat {
            master: true,
            ..Chat::default()
        };
        assert!(login_offered(&agent, false, true));
        assert!(!login_offered(&agent, false, false));
        assert!(!login_offered(&agent, true, true));
        let fixed: [fn(&mut Chat); 5] = [
            |chat| chat.sandbox = true,
            |chat| chat.declared = true,
            |chat| chat.exited = true,
            |chat| chat.stopping = true,
            |chat| chat.shared = Some(true),
        ];
        for change in fixed {
            let mut chat = Chat::default();
            change(&mut chat);
            assert!(!login_offered(&chat, false, true), "{chat:?}");
        }
    }

    #[test]
    fn switch_headless_shows_only_when_allowed_and_matches_current_kind() {
        let allowed = Context {
            harness_headless: true,
            restart_headless: true,
            ..Context::default()
        };
        let regular = Chat::default();
        let headless = Chat {
            headless: true,
            ..Chat::default()
        };
        // Regular -> "Go on headless" right beside Restart in both menus.
        for shown in [menu(&regular, &allowed, &|_| None), bar(&regular, &allowed)] {
            let flat: Vec<&Item> = shown.iter().flatten().collect();
            let pos = flat.iter().position(|i| i.action == "restart").unwrap();
            assert_eq!(flat[pos + 1].action, "goHeadless");
            assert_eq!(flat[pos + 1].title, "Go on headless");
            assert!(flat[pos + 1].enabled);
            assert!(!flat[pos + 1].destructive);
        }
        // Headless -> "Go on in a terminal" right beside Restart in both menus.
        for shown in [
            menu(&headless, &allowed, &|_| None),
            bar(&headless, &allowed),
        ] {
            let flat: Vec<&Item> = shown.iter().flatten().collect();
            let pos = flat.iter().position(|i| i.action == "restart").unwrap();
            assert_eq!(flat[pos + 1].action, "goTerminal");
            assert_eq!(flat[pos + 1].title, "Go on in a terminal");
            assert!(flat[pos + 1].enabled);
        }
        // Hidden when server or harness lacks support, or chat is excluded.
        let has_switch = |t: &Chat, c: &Context| {
            let in_menu = actions(t, c)
                .iter()
                .flatten()
                .any(|a| *a == "goHeadless" || *a == "goTerminal");
            let in_bar = bar_actions(t, c)
                .iter()
                .flatten()
                .any(|a| *a == "goHeadless" || *a == "goTerminal");
            in_menu || in_bar
        };
        assert!(!has_switch(
            &regular,
            &Context {
                harness_headless: true,
                restart_headless: false,
                ..Context::default()
            }
        ));
        assert!(!has_switch(
            &regular,
            &Context {
                harness_headless: false,
                restart_headless: true,
                ..Context::default()
            }
        ));
        for excluded in [
            Chat {
                master: true,
                ..Chat::default()
            },
            Chat {
                sandbox: true,
                ..Chat::default()
            },
            Chat {
                shared: Some(true),
                ..Chat::default()
            },
            Chat {
                declared: true,
                ..Chat::default()
            },
            Chat {
                exited: true,
                ..Chat::default()
            },
            Chat {
                starting: true,
                ..Chat::default()
            },
        ] {
            assert!(!has_switch(&excluded, &allowed), "{excluded:?}");
        }
        assert!(!has_switch(
            &regular,
            &Context {
                unreachable: true,
                ..allowed.clone()
            }
        ));
        // Disabled while stopping or while a restart is already pending.
        let stopping = Chat {
            stopping: true,
            ..Chat::default()
        };
        let item = menu(&stopping, &allowed, &|_| None)
            .into_iter()
            .flatten()
            .find(|i| i.action == "goHeadless")
            .unwrap();
        assert!(!item.enabled);
        let pending = Context {
            pending: vec!["restart".into()],
            ..allowed
        };
        let item = menu(&regular, &pending, &|_| None)
            .into_iter()
            .flatten()
            .find(|i| i.action == "goHeadless")
            .unwrap();
        assert!(!item.enabled);
    }
}
