//! Teams: a manager agent and the agents it manages. A manager is a
//! Master for part of the work, usually one project; its members show under
//! it in every client. Each agent is named by its conversation key, the
//! process key until its provider names a conversation, and keeps its place
//! across restarts and resumes. An agent may have several managers, each
//! hearing its events. Teams nest: a manager may be a member of other
//! managers' teams, to any depth, never in a cycle.
use crate::agents::kept::Store;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::SystemTime,
};
use vendetta_protocol::{State, agent::TeamMember, history, prompt_lines::TEAM_CHANGE};

/// The most agents, managers and members together, the store keeps.
pub(super) const LIMIT: usize = 4096;

/// Every manager by its key, with its members in the order they joined.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Teams {
    #[serde(default)]
    pub managers: BTreeMap<String, Team>,
    /// The order of the next member to join any team, so each member's
    /// managers list oldest first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub next: u64,
    /// Whether a manager's reply to a team update alerts the owner as any
    /// reply does (`Team::team_updates` overrides it); off is quiet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub team_updates: bool,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    #[serde(default)]
    pub members: Vec<String>,
    /// When each member joined, in `Teams::next` order; absent is first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub joined: BTreeMap<String, u64>,
    /// The manager took its brief: it knows it is one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub briefed: bool,
    /// The manager started with no request: the first prompt someone sends
    /// it after its brief names it, as an ordinary agent's first prompt does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
    /// What the agents it creates run with, by provider, unless its create
    /// names its own; a part left out is the workflows' `[team]`'s.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: BTreeMap<String, crate::agents::harnesses::Choice>,
    /// This manager's own setting for its replies to team updates, when the
    /// owner set one: it wins over `Teams::team_updates`, whatever that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_updates: Option<bool>,
}

/// What changed for one call: who joined or left which team.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// Members that joined the manager's team.
    pub joined: Vec<String>,
    /// Members that left, with the manager they left.
    pub left: Vec<(String, String)>,
    /// Managers that stopped managing.
    pub dismissed: Vec<String>,
    /// Whether the manager became one in this call.
    pub(super) new_manager: bool,
    /// Whether the manager had taken its brief before this call.
    pub briefed: bool,
}

impl Change {
    /// `key` joined `manager`'s team at its start, as the saved teams have
    /// it now.
    pub fn started(manager: &str, key: &str) -> Self {
        Self {
            joined: vec![key.to_owned()],
            briefed: current()
                .managers
                .get(manager)
                .is_some_and(|team| team.briefed),
            ..Self::default()
        }
    }
}

impl Teams {
    pub fn is_manager(&self, key: &str) -> bool {
        self.managers.contains_key(key)
    }

    /// The managers of `key`, oldest first; empty when it is in no team.
    pub fn managers_of(&self, key: &str) -> Vec<&str> {
        let mut managers: Vec<(u64, &str)> = self
            .managers
            .iter()
            .filter(|(_, team)| team.members.iter().any(|member| member == key))
            .map(|(manager, team)| (team.joined.get(key).copied().unwrap_or(0), manager.as_str()))
            .collect();
        managers.sort();
        managers.into_iter().map(|(_, manager)| manager).collect()
    }

    /// [`Self::managers_of`] the first of an agent's `keys`
    /// (`joining::keys`) that is in a team.
    pub fn managers_of_any(&self, keys: &[String]) -> Vec<&str> {
        keys.iter()
            .map(|key| self.managers_of(key))
            .find(|managers| !managers.is_empty())
            .unwrap_or_default()
    }

    /// Whether `manager` is one of `key`'s managers.
    pub fn manages(&self, manager: &str, key: &str) -> bool {
        self.members(manager).iter().any(|member| member == key)
    }

    pub fn members(&self, manager: &str) -> &[String] {
        self.managers
            .get(manager)
            .map_or(&[], |team| team.members.as_slice())
    }

    /// Every manager above `key` at any depth, nearest first. Stops at a
    /// cycle, which `assign` never makes.
    pub(super) fn above(&self, key: &str) -> Vec<&str> {
        let mut above: Vec<&str> = Vec::new();
        let mut next = 0;
        let mut current = key;
        loop {
            for manager in self.managers_of(current) {
                if manager != key && !above.contains(&manager) {
                    above.push(manager);
                }
            }
            let Some(manager) = above.get(next) else {
                return above;
            };
            current = manager;
            next += 1;
        }
    }

    /// Every agent beneath `manager`, at any depth, the nearest first and
    /// those as near in the order they joined. Each key is visited once, so a
    /// cycle ends.
    fn beneath(&self, manager: &str) -> Vec<&str> {
        let mut seen = std::collections::HashSet::from([manager]);
        let mut out: Vec<&str> = Vec::new();
        let mut next = 0;
        let mut above = manager;
        loop {
            for key in self.members(above) {
                if seen.insert(key) {
                    out.push(key);
                }
            }
            let Some(key) = out.get(next) else {
                return out;
            };
            above = key;
            next += 1;
        }
    }

    /// Every agent beneath `manager`, at any depth.
    pub fn descendants(&self, manager: &str) -> std::collections::HashSet<String> {
        self.beneath(manager)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// Whether an agent beneath `manager`, at any depth, is in `working`.
    pub fn tree_works(&self, manager: &str, working: &std::collections::HashSet<String>) -> bool {
        self.beneath(manager)
            .iter()
            .any(|key| working.contains(*key))
    }

    fn size(&self) -> usize {
        let mut keys = std::collections::HashSet::new();
        for (manager, team) in &self.managers {
            keys.insert(manager);
            keys.extend(&team.members);
        }
        keys.len()
    }

    /// Makes `manager` a manager, if it is not one, and adds it to each of
    /// `members`' managers; they keep the others. A member may manage a team
    /// of its own. Refuses, changing nothing, a member that is the manager
    /// itself or a manager above it: no agent is its own manager at any depth.
    pub fn assign(&mut self, manager: &str, members: &[String]) -> Result<Change> {
        ensure!(!manager.is_empty(), "A manager needs a conversation");
        let above = self.above(manager);
        for member in members {
            ensure!(
                !member.is_empty(),
                "An agent to manage needs a conversation"
            );
            ensure!(member != manager, "An agent cannot manage itself");
            ensure!(
                !above.contains(&member.as_str()),
                "An agent cannot join the team of a manager in its own team, at any depth"
            );
        }
        let mut change = Change {
            new_manager: !self.is_manager(manager),
            briefed: self.managers.get(manager).is_some_and(|team| team.briefed),
            ..Change::default()
        };
        let mut next = self.clone();
        next.managers.entry(manager.to_owned()).or_default();
        for member in members {
            if next.manages(manager, member) || change.joined.contains(member) {
                continue;
            }
            next.next += 1;
            let order = next.next;
            let team = next
                .managers
                .get_mut(manager)
                .expect("the manager has a team");
            team.members.push(member.clone());
            team.joined.insert(member.clone(), order);
            change.joined.push(member.clone());
        }
        ensure!(next.size() <= LIMIT, "Too many agents in teams");
        *self = next;
        Ok(change)
    }

    /// Takes `key` out of `manager`'s team, if it is in it.
    fn leave(&mut self, key: &str, manager: &str) -> bool {
        let Some(team) = self.managers.get_mut(manager) else {
            return false;
        };
        let before = team.members.len();
        team.members.retain(|member| member != key);
        team.joined.remove(key);
        before != team.members.len()
    }

    /// Takes each key out of `manager`'s team. With no manager named, out
    /// of every team instead; and a manager in no team then stops managing,
    /// freeing its members. A manager that leaves a team keeps its own.
    pub fn release(&mut self, keys: &[String], manager: Option<&str>) -> Change {
        let Some(manager) = manager else {
            return self.release_from(keys, |_| true);
        };
        let mut change = Change::default();
        for key in keys {
            if self.leave(key, manager) {
                change.left.push((key.clone(), manager.to_owned()));
            }
        }
        change
    }

    /// Releases as [`Self::release`] with no manager, for one who sees only
    /// the managers `shown` accepts: the others keep their members.
    pub fn release_from(&mut self, keys: &[String], shown: impl Fn(&str) -> bool) -> Change {
        let mut change = Change::default();
        for key in keys {
            let managers: Vec<String> = self
                .managers_of(key)
                .into_iter()
                .filter(|manager| shown(manager))
                .map(str::to_owned)
                .collect();
            if !managers.is_empty() {
                for manager in managers {
                    self.leave(key, &manager);
                    change.left.push((key.clone(), manager));
                }
            } else if let Some(team) = self.managers.remove(key) {
                for member in team.members {
                    change.left.push((member, key.clone()));
                }
                change.dismissed.push(key.clone());
            }
        }
        change
    }

    /// Renames each `(from, to)` key wherever it appears: a process key whose
    /// provider has since named its conversation. Whether anything changed.
    pub fn rename(&mut self, pairs: &[(String, String)]) -> bool {
        let mut changed = false;
        for (from, to) in pairs {
            if from == to {
                continue;
            }
            if let Some(team) = self.managers.remove(from) {
                // A manager its worker could not yet name (its Mod unheard)
                // may have started a team under its process key while its
                // conversation still leads one: the two join, never replace.
                match self.managers.entry(to.clone()) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(team);
                    }
                    std::collections::btree_map::Entry::Occupied(mut entry) => {
                        let kept = entry.get_mut();
                        for member in team.members {
                            if !kept.members.contains(&member) {
                                kept.members.push(member);
                            }
                        }
                        for (member, order) in team.joined {
                            let order = kept.joined.get(&member).map_or(order, |o| (*o).min(order));
                            kept.joined.insert(member, order);
                        }
                        kept.briefed |= team.briefed;
                        kept.unnamed &= team.unnamed;
                        kept.team_updates = kept.team_updates.or(team.team_updates);
                        for (provider, choice) in team.choices {
                            kept.choices.entry(provider).or_insert(choice);
                        }
                    }
                }
                changed = true;
            }
            for team in self.managers.values_mut() {
                for member in &mut team.members {
                    if member == from {
                        member.clone_from(to);
                        changed = true;
                    }
                }
                if let Some(order) = team.joined.remove(from) {
                    let kept = team.joined.entry(to.clone()).or_insert(order);
                    *kept = (*kept).min(order);
                }
                let mut seen = std::collections::HashSet::new();
                team.members.retain(|member| seen.insert(member.clone()));
            }
        }
        changed
    }

    /// What `manager`'s team runs `provider` agents with, if it chose.
    pub fn choice(
        &self,
        manager: &str,
        provider: &str,
    ) -> Option<&crate::agents::harnesses::Choice> {
        self.managers.get(manager)?.choices.get(provider)
    }

    /// Sets what `manager`'s team runs `provider` agents with; an empty
    /// choice leaves it to the workflows' `[team]`.
    pub fn set_choice(
        &mut self,
        manager: &str,
        provider: &str,
        choice: crate::agents::harnesses::Choice,
    ) -> Result<()> {
        let team = self
            .managers
            .get_mut(manager)
            .context("That agent manages no team")?;
        if choice.is_empty() {
            team.choices.remove(provider);
        } else {
            team.choices.insert(provider.to_owned(), choice);
        }
        Ok(())
    }

    /// Whether `manager`'s replies to team updates alert the owner: its own
    /// setting, else the global one.
    pub fn alerts(&self, manager: &str) -> bool {
        self.managers
            .get(manager)
            .and_then(|team| team.team_updates)
            .unwrap_or(self.team_updates)
    }

    /// Sets whether replies to team updates alert the owner: `manager`'s own
    /// setting, always stored as an override, or with none the global one,
    /// which leaves every override as it is. Whether anything changed;
    /// refuses an agent that leads no team.
    pub fn set_team_updates(&mut self, manager: Option<&str>, on: bool) -> Result<bool> {
        let before = self.clone();
        match manager {
            None => self.team_updates = on,
            Some(manager) => {
                self.managers
                    .get_mut(manager)
                    .context("That agent manages no team")?
                    .team_updates = Some(on);
            }
        }
        Ok(*self != before)
    }

    /// Records that a manager took its brief.
    pub fn mark_briefed(&mut self, manager: &str) {
        if let Some(team) = self.managers.get_mut(manager) {
            team.briefed = true;
        }
    }

    /// Records that a manager waits for the prompt that names it, or no
    /// longer does.
    pub fn set_unnamed(&mut self, manager: &str, unnamed: bool) {
        if let Some(team) = self.managers.get_mut(manager) {
            team.unnamed = unnamed;
        }
    }

    pub fn is_unnamed(&self, manager: &str) -> bool {
        self.managers.get(manager).is_some_and(|team| team.unnamed)
    }

    /// Drops every key `gone` says is gone for good: a process that ended
    /// before its provider named a conversation, or a deleted conversation.
    pub fn forget(&mut self, gone: impl Fn(&str) -> bool) -> bool {
        let before = self.clone();
        self.managers.retain(|manager, _| !gone(manager));
        for team in self.managers.values_mut() {
            team.members.retain(|member| !gone(member));
            team.joined.retain(|member, _| !gone(member));
        }
        *self != before
    }
}

vendetta_instance::instance_local! {
    static TEAMS: Store<Teams> = Store::new("teams.json", "teams.lock", "teams");
}

/// When the saved teams last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    TEAMS.stamp()
}

/// Every team, reread only when the file changes, with the agents starting
/// in a team in it (`joining`). Unreadable is empty: for showing only;
/// auto-delete reads `checked`.
pub fn current() -> Arc<Teams> {
    crate::agents::joining::teams(|| TEAMS.current())
}

/// Every team, or why the saved teams cannot be read.
pub(super) fn checked() -> Result<Arc<Teams>, String> {
    TEAMS.checked()
}

/// Changes the saved teams under their lock; saves only what `change`
/// accepted, and only when it changed something. A worker joined to a
/// coordinator changes the coordinator's (`worker/shared.rs`): `change` may run
/// again on a newer copy, and is refused while the coordinator is down.
pub fn update<T>(change: impl FnMut(&mut Teams) -> Result<T>) -> Result<T> {
    crate::agents::shared::update(&TEAMS, crate::agents::shared::TEAMS, change)
}

/// [`update`] for one made again later when it is not taken now: it never waits.
pub fn update_now<T>(change: impl FnMut(&mut Teams) -> Result<T>) -> Result<T> {
    let none = std::time::Duration::ZERO;
    crate::agents::shared::update_within(&TEAMS, crate::agents::shared::TEAMS, none, change)
}

/// The saved teams, as the coordinator's copy arrives.
pub fn store() -> &'static Store<Teams> {
    &TEAMS
}

/// A member as a manager's brief lists it.
#[derive(Clone, Debug)]
pub struct Listed {
    pub key: String,
    pub title: String,
    pub project: String,
    pub provider: String,
    pub state: String,
    pub muted: bool,
}

/// The most of an agent's title a brief or notice has.
const TITLE_CHARS: usize = 80;
/// And of its provider and its state.
const WORD_CHARS: usize = 20;

/// An agent's title as the worker's own prompts name it: one line.
fn title(listed: &Listed) -> Option<String> {
    Some(super::relay::line(&listed.title, TITLE_CHARS)).filter(|title| !title.is_empty())
}

/// A project's name as the worker's own prompts have it: one line.
fn project_name(project: &str) -> String {
    super::relay::line(project, TITLE_CHARS)
}

fn listing(members: &[Listed]) -> String {
    members
        .iter()
        .map(|member| {
            format!(
                "- {} ({}, {} in {}{}): {}",
                title(member).unwrap_or_else(|| "Untitled".into()),
                super::relay::line(&member.provider, WORD_CHARS),
                super::relay::line(&member.state, WORD_CHARS),
                project_name(&member.project),
                if member.muted { ", muted" } else { "" },
                member.key
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a manager's brief says of its muted members, whatever its instructions.
const RELAY: &str = "\n\nAgents you create join your team muted: they never alert the owner. \
Their finished turns, questions, approvals, errors, and exits reach you as \"Vendetta team \
update\" prompts.";

/// What a top manager's brief says of its replies.
const OWNER: &str = " Your reply to one alerts nobody unless you run `vendetta agent notify` in \
that turn, or the owner turned on Manager updates for you (each update says which): do so when \
the owner must know, grouping several members' news into one reply led \
by what needs them, with each agent's and reply's link. Replies to the owner's prompts always \
reach them.";

/// How a member ends its turns, since each one it ends reaches its managers.
const TURNS: &str = " End a turn only with a finished report, a blocker, or a question, \
never to say you are still waiting or one check passed: wait for background work inside the \
turn, and send one report per task, led by the result.";

/// The managers above a sub-manager as a brief names them.
fn naming(above: &[Listed]) -> String {
    let names: Vec<String> = above
        .iter()
        .map(|listed| format!("{}'s team ({})", shown_name(listed), listed.key))
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What a sub-manager's brief says of the managers above it, and of where
/// its replies go: to each of them when muted, else to the owner too.
fn reporting(above: &[Listed], muted: bool) -> String {
    let (who, it) = if above.len() > 1 {
        ("those managers lead", "each of them")
    } else {
        ("that manager leads", "it")
    };
    let mut text = format!(
        "\n\nYou are a member of {}: {who} you, not the owner directly.",
        naming(above)
    );
    text.push_str(&if muted {
        format!(
            " You are muted: your finished turns, questions, approvals, errors, and exit reach \
{it} as \"Vendetta team update\" prompts, never the owner, and so do your replies to their \
prompts and the owner's. A turn a team update of yours starts reaches them only when you run \
`vendetta agent notify` in that turn: do so when your managers must know, grouping your \
members' news into one reply led by what needs them."
        )
    } else {
        " You are not muted, so your own replies and alerts reach the owner as well.".to_owned()
    });
    text.push_str(TURNS);
    if !muted {
        text.push_str(OWNER);
    }
    text
}

/// A manager's title as a brief names it.
fn shown_name(listed: &Listed) -> String {
    title(listed).unwrap_or_else(|| "your manager".into())
}

/// The first prompt a new manager gets, or an agent that becomes one.
/// `above` are the managers whose teams it is in, and whether it is muted.
pub fn brief(
    project: &str,
    members: &[Listed],
    task: Option<&str>,
    above: Option<(&[Listed], bool)>,
) -> String {
    let above = above.filter(|(above, _)| !above.is_empty());
    let mut text = format!(
        "You are the manager for the {} project.",
        project_name(project)
    );
    if members.is_empty() {
        text.push_str(" Your team has no agents yet; create them as the work needs.");
    } else {
        text.push_str(&format!(" Your team:\n{}", listing(members)));
    }
    text.push_str(RELAY);
    match above {
        Some((above, muted)) => text.push_str(&reporting(above, muted)),
        None => text.push_str(OWNER),
    }
    if let Some(task) = task.map(str::trim).filter(|task| !task.is_empty()) {
        let from = match above {
            Some((above, _)) if above.len() > 1 => "Your managers'",
            Some(_) => "Your manager's",
            None => "The owner's",
        };
        text.push_str(&format!("\n\n{from} request:\n{task}"));
    } else if let Some((above, _)) = above {
        let names: Vec<String> = above.iter().map(shown_name).collect();
        text.push_str(&format!(
            "\n\nRead your team's agents, then wait for a request from {}.",
            names.join(" or ")
        ));
    } else {
        text.push_str("\n\nRead your team's agents, then wait for the owner's request.");
    }
    text
}

/// The request a [`brief`] carries.
pub fn request_in(brief: &str) -> Option<&str> {
    // The first is the brief's own: the request may quote another.
    ["The owner's", "Your manager's", "Your managers'"]
        .iter()
        .filter_map(|from| brief.split_once(&format!("\n\n{from} request:\n")))
        .min_by_key(|(before, _)| before.len())
        .map(|(_, request)| request)
}

/// What a briefed manager is told when it joins `above`'s team; `others`
/// says whether other managers lead it too.
pub fn joined(above: &Listed, muted: bool, others: bool) -> String {
    let mut text = format!(
        "{TEAM_CHANGE} you joined {}'s team ({}). That manager leads you now{}, not the \
owner directly; you keep leading your own team.",
        shown_name(above),
        above.key,
        if others {
            ", with your other managers"
        } else {
            ""
        }
    );
    text.push_str(if muted {
        " You are muted: your finished turns, questions, approvals, errors, and exit reach each \
of your managers as their \"Vendetta team update\" prompts, never the owner, and so do your \
replies to their prompts and the owner's. A turn a team update of yours starts reaches them only \
when you run `vendetta agent notify` in that turn."
    } else {
        " You are not muted, so your replies and alerts still reach the owner as well."
    });
    text.push_str(TURNS);
    text
}

/// What a briefed manager is told when it leaves `former`'s team;
/// `others` says whether other managers still lead it.
pub fn left(former: &Listed, muted: bool, others: bool) -> String {
    if others {
        return format!(
            "{TEAM_CHANGE} you left {}'s team ({}). Your other managers still lead you; \
you keep leading your own team.",
            shown_name(former),
            former.key
        );
    }
    let mut text = format!(
        "{TEAM_CHANGE} you left {}'s team ({}). You report to the owner again; you keep \
leading your own team.",
        shown_name(former),
        former.key
    );
    if muted {
        text.push_str(
            " You are still muted, so nothing you do alerts the owner until they unmute you.",
        );
    } else {
        text.push_str(OWNER);
    }
    text
}

/// What a manager is told when its team changes without its asking.
pub fn notice(joined: &[Listed], left: &[Listed]) -> Result<String> {
    let mut parts = Vec::new();
    if !joined.is_empty() {
        parts.push(format!(
            "the owner added these agents to your team:\n{}",
            listing(joined)
        ));
    }
    if !left.is_empty() {
        parts.push(format!(
            "these agents left your team; stop directing them:\n{}",
            listing(left)
        ));
    }
    if parts.is_empty() {
        bail!("Nothing changed in the team");
    }
    parts.push("`vendetta agent team` lists your team.".into());
    Ok(format!("{TEAM_CHANGE} {}", parts.join("\n\n")))
}

/// The most characters of a member's name in its manager's `team_member`:
/// what it needs stays in view after it.
const MEMBER_CHARS: usize = 48;

/// What an agent waits on a person for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    Approval,
    SignIn,
    Setup,
    Question,
    Error,
}

/// An agent with something going on: at work, or waiting on a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Busy {
    name: String,
    /// `None` while it works by itself.
    need: Option<Need>,
}

impl Busy {
    /// `None` for an agent with nothing going on. A turn it ended in `input`
    /// asks nothing ([`vendetta_protocol::history::asks`]).
    pub fn of(
        (title, provider): (&str, &str),
        state: State,
        question_pending: bool,
        detail: &str,
        starting: bool,
    ) -> Option<Self> {
        let need = if state == State::Approval {
            Some(Need::Approval)
        } else if question_pending || state == State::Input && history::asks(false, detail) {
            Some(match detail {
                history::SIGN_IN => Need::SignIn,
                history::SETUP => Need::Setup,
                _ if history::Activity::of(state, detail) == history::Activity::Error => {
                    Need::Error
                }
                _ => Need::Question,
            })
        } else if state == State::Running || starting {
            None
        } else {
            return None;
        };
        let title = super::relay::line(title, MEMBER_CHARS);
        let name = if title.is_empty() {
            format!(
                "Untitled {} agent",
                super::relay::line(provider, WORD_CHARS)
            )
        } else {
            title
        };
        Some(Self { name, need })
    }

    /// A listed agent's or live history entry's.
    pub fn listed(value: &serde_json::Value) -> Option<Self> {
        let text = |field: &str| value[field].as_str().unwrap_or_default();
        if value["exited"] == true {
            return None;
        }
        Self::of(
            (text("title"), text("provider")),
            State::deserialize(&value["state"]).unwrap_or_default(),
            value["question_pending"] == true,
            text("detail"),
            value["starting"] == true,
        )
    }
}

/// Whether a listed agent or live history entry has something going on
/// ([`Busy`]): running, asking, needing approval, or starting.
pub fn works(value: &serde_json::Value) -> bool {
    Busy::listed(value).is_some()
}

/// Those of `values` with something going on, by conversation.
pub fn busy<'a>(values: impl IntoIterator<Item = &'a serde_json::Value>) -> HashMap<String, Busy> {
    values
        .into_iter()
        .filter_map(|value| {
            let key = value["conversation_key"].as_str()?;
            Some((key.to_owned(), Busy::listed(value)?))
        })
        .collect()
}

/// The agent beneath `manager` a client names for its team, and whether any
/// there works by itself: one waiting on a person, what only the owner can
/// give first, else one at work.
fn member(
    teams: &Teams,
    manager: &str,
    busy: &HashMap<String, Busy>,
) -> Option<(TeamMember, bool)> {
    let beneath: Vec<(&str, &Busy)> = teams
        .beneath(manager)
        .into_iter()
        .filter_map(|key| Some((key, busy.get(key)?)))
        .collect();
    let working = beneath
        .iter()
        .filter(|(_, busy)| busy.need.is_none())
        .count();
    let rank = |need: Option<Need>| match need {
        Some(Need::Approval | Need::SignIn | Need::Setup) => 0,
        Some(Need::Question | Need::Error) => 1,
        None => 2,
    };
    // The first of the least rank: the nearest.
    let (key, busy) = beneath.iter().min_by_key(|(_, busy)| rank(busy.need))?;
    let name = &busy.name;
    let (state, text) = match busy.need {
        Some(Need::Approval) => (State::Approval, format!("{name} needs your approval")),
        Some(Need::SignIn) => (State::Input, format!("{name} needs a sign-in")),
        Some(Need::Setup) => (State::Input, format!("{name} needs setup")),
        Some(Need::Question) => (State::Input, format!("{name} has a question")),
        Some(Need::Error) => (State::Input, format!("{name} stopped on an error")),
        None if working > 1 => (
            State::Running,
            format!("{name} and {} more are working", working - 1),
        ),
        None => (State::Running, format!("{name} is working")),
    };
    let member = TeamMember {
        conversation_key: Some((*key).to_owned()),
        state,
        text,
    };
    Some((member, working > 0))
}

/// Marks each of `values` that is an idle, live manager with an agent beneath
/// it, at any depth, in `busy`: `team_member` names one, and `team_working`
/// says whether any works by itself. One waiting on a person is not at work.
pub fn mark_team_working(
    teams: &Teams,
    values: &mut [serde_json::Value],
    busy: &HashMap<String, Busy>,
) {
    for value in values {
        let key = value["conversation_key"].as_str().unwrap_or_default();
        let marked = (value["exited"] != true
            && !works(value)
            && matches!(value["state"].as_str(), Some("idle" | "input"))
            && teams.is_manager(key))
        .then(|| member(teams, key, busy))
        .flatten();
        value["team_working"] = serde_json::json!(marked.as_ref().is_some_and(|(_, works)| *works));
        match marked {
            Some((member, _)) => value["team_member"] = serde_json::json!(member),
            None => {
                if let Some(value) = value.as_object_mut() {
                    value.remove("team_member");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    /// `lead` manages `sub` and `docs`; `sub` manages `worker`.
    fn nested(states: &[(&str, serde_json::Value)]) -> Vec<(String, bool)> {
        listed(states)
            .iter()
            .map(|value| {
                let key = value["conversation_key"].as_str().unwrap().to_owned();
                (key, value["team_working"] == true)
            })
            .collect()
    }

    /// [`nested`]'s agents as listed, each titled by its key.
    fn listed(states: &[(&str, serde_json::Value)]) -> Vec<serde_json::Value> {
        let mut teams = Teams::default();
        teams.assign("lead", &keys(&["sub", "docs"])).unwrap();
        teams.assign("sub", &keys(&["worker"])).unwrap();
        let mut values: Vec<serde_json::Value> = ["lead", "sub", "docs", "worker"]
            .iter()
            .map(|key| {
                let mut value = serde_json::json!({"conversation_key": key, "title": key,
                    "provider": "codex", "state": "idle"});
                if let Some((_, extra)) = states.iter().find(|(name, _)| name == key) {
                    for (field, v) in extra.as_object().unwrap() {
                        value[field] = v.clone();
                    }
                }
                value
            })
            .collect();
        let working = busy(&values);
        mark_team_working(&teams, &mut values, &working);
        values
    }

    fn marked(rows: &[(String, bool)]) -> Vec<&str> {
        rows.iter()
            .filter(|(_, marked)| *marked)
            .map(|(key, _)| key.as_str())
            .collect()
    }

    #[test]
    fn an_idle_manager_works_while_any_agent_beneath_it_does() {
        use serde_json::json;
        let running = nested(&[("worker", json!({"state": "running"}))]);
        assert_eq!(marked(&running), ["lead", "sub"]);
        for waiting in [
            json!({"state": "input"}),
            json!({"state": "approval"}),
            json!({"question_pending": true}),
        ] {
            let rows = nested(&[("docs", waiting.clone())]);
            assert!(marked(&rows).is_empty(), "waits on a person: {waiting}");
        }
        // A turn omp ended in `input` asks nothing; such a manager is idle.
        let done = json!({"state": "input", "detail": "Turn complete · ready for you"});
        assert!(marked(&nested(&[("docs", done.clone())])).is_empty());
        let done_lead = nested(&[("lead", done), ("worker", json!({"state": "running"}))]);
        assert_eq!(marked(&done_lead), ["lead", "sub"]);
        let starting = nested(&[("docs", json!({"starting": true}))]);
        assert_eq!(marked(&starting), ["lead"]);
        assert!(marked(&nested(&[])).is_empty(), "all idle");
        let busy_lead = nested(&[
            ("lead", json!({"state": "running"})),
            ("worker", json!({"state": "running"})),
        ]);
        assert_eq!(
            marked(&busy_lead),
            ["sub"],
            "a running manager is not team working"
        );
        let ended = nested(&[("worker", json!({"state": "running", "exited": true}))]);
        assert!(
            marked(&ended).is_empty(),
            "an exited member works for nobody"
        );
    }

    #[test]
    fn an_idle_manager_names_the_member_its_team_waits_for() {
        use serde_json::json;
        let lead = |states: &[(&str, serde_json::Value)]| {
            let lead = listed(states).remove(0);
            (lead["team_working"] == true, lead["team_member"].clone())
        };
        let running = || json!({"state": "running"});
        let named = |key: &str, state: &str, text: &str| json!({"conversation_key": key, "state": state, "text": text});
        let sign_in =
            json!({"state": "input", "question_pending": true, "detail": history::SIGN_IN});
        assert_eq!(
            lead(&[("worker", sign_in.clone()), ("docs", running())]),
            (true, named("worker", "input", "worker needs a sign-in")),
            "the one waiting before the one at work"
        );
        let question = json!({"state": "input", "question_pending": true});
        assert_eq!(
            lead(&[("docs", question.clone())]),
            (false, named("docs", "input", "docs has a question"))
        );
        assert_eq!(
            lead(&[("docs", question), ("worker", json!({"state": "approval"}))]),
            (
                false,
                named("worker", "approval", "worker needs your approval")
            ),
            "what only the owner can give, before a nearer question"
        );
        assert_eq!(
            lead(&[("worker", running())]),
            (true, named("worker", "running", "worker is working"))
        );
        assert_eq!(
            lead(&[("worker", running()), ("docs", running())]),
            (
                true,
                named("docs", "running", "docs and 1 more are working")
            ),
            "the nearest"
        );
        let untitled = json!({"title": "", "state": "input", "detail": history::SETUP});
        assert_eq!(
            lead(&[("docs", untitled)]).1["text"],
            "Untitled codex agent needs setup"
        );
        assert_eq!(lead(&[]), (false, serde_json::Value::Null));
        assert!(
            lead(&[("lead", running()), ("worker", sign_in)])
                .1
                .is_null(),
            "a manager at work says its own state"
        );
    }

    #[test]
    fn a_managers_team_updates_setting_overrides_the_global_one() {
        let mut teams = Teams::default();
        teams.assign("m", &keys(&["a"])).unwrap();
        teams.assign("n", &keys(&["b"])).unwrap();
        assert!(!teams.alerts("m"), "off by default");
        assert!(!teams.alerts("nobody"));
        // A manager's own setting is always stored, equal to the global one or not.
        assert!(teams.set_team_updates(Some("m"), true).unwrap());
        assert!(teams.alerts("m") && !teams.alerts("n"));
        assert!(!teams.set_team_updates(Some("m"), true).unwrap(), "again");
        assert!(teams.set_team_updates(Some("m"), false).unwrap());
        assert_eq!(teams.managers["m"].team_updates, Some(false));
        // The global value never touches an override.
        assert!(teams.set_team_updates(None, true).unwrap());
        assert_eq!(teams.managers["m"].team_updates, Some(false));
        assert!(!teams.alerts("m") && teams.alerts("n"));
        teams.set_team_updates(Some("n"), true).unwrap();
        teams.set_team_updates(None, false).unwrap();
        assert_eq!(teams.managers["n"].team_updates, Some(true));
        assert!(teams.alerts("n") && !teams.alerts("m"));
        assert!(!teams.set_team_updates(None, false).unwrap(), "again");
        let error = teams.set_team_updates(Some("a"), true).unwrap_err();
        assert!(error.to_string().contains("manages no team"));
    }

    #[test]
    fn team_updates_settings_are_stored_only_when_set_and_follow_a_rename() {
        let mut teams = Teams::default();
        teams.assign("m", &keys(&["a"])).unwrap();
        let plain = serde_json::to_string(&teams).unwrap();
        assert!(!plain.contains("team_updates"));
        teams.set_team_updates(Some("m"), true).unwrap();
        teams.set_team_updates(None, true).unwrap();
        teams.set_team_updates(Some("m"), false).unwrap();
        let text = serde_json::to_string(&teams).unwrap();
        assert!(text.contains("\"team_updates\":true"), "{text}");
        assert_eq!(serde_json::from_str::<Teams>(&text).unwrap(), teams);
        // A manager's process key joins its conversation's team: the setting stays.
        teams.assign("conv", &keys(&["b"])).unwrap();
        assert!(teams.rename(&[("m".into(), "conv".into())]));
        assert_eq!(teams.managers["conv"].team_updates, Some(false));
    }

    #[test]
    fn a_team_loop_ends_where_it_meets_itself() {
        let mut teams = Teams::default();
        teams.assign("a", &keys(&["b"])).unwrap();
        teams.assign("b", &keys(&["c"])).unwrap();
        // `assign` refuses a loop; one in a stored file still ends.
        teams.managers.insert(
            "c".into(),
            Team {
                members: keys(&["a"]),
                ..Team::default()
            },
        );
        let none = std::collections::HashSet::new();
        assert!(!teams.tree_works("a", &none));
        let working = std::collections::HashSet::from(["c".to_owned()]);
        assert!(teams.tree_works("a", &working));
        assert!(teams.tree_works("b", &working));
        assert!(!teams.tree_works("c", &working), "c is not beneath itself");
        assert_eq!(
            teams.descendants("a"),
            std::collections::HashSet::from(["b".to_owned(), "c".to_owned()])
        );
    }

    #[test]
    fn a_managers_choices_follow_it_and_clear_when_empty() {
        use crate::agents::harnesses::Choice;
        let mut teams = Teams::default();
        let high = Choice {
            model: None,
            effort: Some("high".into()),
        };
        assert!(teams.set_choice("m1", "claude", high.clone()).is_err());
        teams.assign("m1", &keys(&["a"])).unwrap();
        teams.set_choice("m1", "claude", high.clone()).unwrap();
        assert_eq!(teams.choice("m1", "claude"), Some(&high));
        assert_eq!(teams.choice("m1", "codex"), None);
        let saved = serde_json::to_string(&teams).unwrap();
        assert!(
            saved.contains(r#""choices":{"claude":{"effort":"high"}}"#),
            "{saved}"
        );
        assert_eq!(serde_json::from_str::<Teams>(&saved).unwrap(), teams);
        assert!(teams.rename(&[("m1".into(), "c1".into())]));
        assert_eq!(teams.choice("c1", "claude"), Some(&high));
        teams.set_choice("c1", "claude", Choice::default()).unwrap();
        assert!(teams.managers["c1"].choices.is_empty());
        assert!(!serde_json::to_string(&teams).unwrap().contains("choices"));
    }

    #[test]
    fn assigning_adds_managers_and_refuses_cycles() {
        let mut teams = Teams::default();
        let change = teams.assign("m1", &keys(&["a", "b"])).unwrap();
        assert!(change.new_manager);
        assert_eq!(change.joined, keys(&["a", "b"]));
        assert_eq!(teams.members("m1"), keys(&["a", "b"]));
        assert_eq!(teams.managers_of("a"), vec!["m1"]);

        // A second manager adds itself; the first keeps the member.
        let change = teams.assign("m0", &keys(&["b"])).unwrap();
        assert_eq!(change.joined, keys(&["b"]));
        assert_eq!(teams.members("m1"), keys(&["a", "b"]));
        assert_eq!(teams.managers_of("b"), vec!["m1", "m0"], "oldest first");
        // Again is no change, and a manager with no members stays one.
        let again = teams.assign("m0", &keys(&["b"])).unwrap();
        assert!(again.joined.is_empty() && !again.new_manager);
        assert!(teams.assign("m3", &[]).unwrap().new_manager);
        assert!(teams.is_manager("m3"));

        // Teams nest: a manager joins others' teams, and a member manages.
        teams.assign("top", &keys(&["m1", "m0"])).unwrap();
        teams.assign("b", &keys(&["c"])).unwrap();
        assert_eq!(teams.above("c"), vec!["b", "m1", "m0", "top"]);
        assert!(teams.above("top").is_empty());

        let before = teams.clone();
        for (manager, member) in [("c", "top"), ("b", "m0"), ("c", "b"), ("m1", "top")] {
            assert!(
                teams.assign(manager, &keys(&[member])).is_err(),
                "{member} would manage {manager} at some depth"
            );
        }
        assert!(
            teams.assign("m1", &keys(&["m1"])).is_err(),
            "manages itself"
        );
        assert!(teams.assign("m1", &keys(&["d", ""])).is_err(), "no key");
        assert_eq!(teams, before, "a refused call changes nothing");
        let saved = serde_json::to_string(&teams).unwrap();
        assert_eq!(serde_json::from_str::<Teams>(&saved).unwrap(), teams);
    }

    #[test]
    fn a_sub_manager_released_leaves_its_team_and_keeps_its_own() {
        let mut teams = Teams::default();
        teams.assign("top", &keys(&["sub"])).unwrap();
        teams.assign("sub", &keys(&["a"])).unwrap();
        let change = teams.release(&keys(&["sub"]), None);
        assert_eq!(change.left, vec![("sub".into(), "top".into())]);
        assert!(change.dismissed.is_empty());
        assert_eq!(teams.members("sub"), keys(&["a"]));
        assert!(teams.managers_of("sub").is_empty());
        // In no team now, releasing it dismisses its team.
        let change = teams.release(&keys(&["sub"]), None);
        assert_eq!(change.dismissed, keys(&["sub"]));
        assert!(teams.managers_of("a").is_empty());
    }

    #[test]
    fn release_by_one_manager_keeps_the_others() {
        let mut teams = Teams::default();
        teams.assign("m1", &keys(&["a", "b"])).unwrap();
        teams.assign("m2", &keys(&["a", "c"])).unwrap();
        let change = teams.release(&keys(&["a", "c"]), Some("m1"));
        assert_eq!(change.left, vec![("a".into(), "m1".into())]);
        assert!(change.dismissed.is_empty());
        assert_eq!(teams.managers_of("a"), vec!["m2"]);
        assert_eq!(teams.managers_of("c"), vec!["m2"]);
        // Joining again is newest.
        teams.assign("m1", &keys(&["a"])).unwrap();
        assert_eq!(teams.managers_of("a"), vec!["m2", "m1"]);
        // Without a manager: out of every team.
        let change = teams.release(&keys(&["a"]), None);
        assert_eq!(
            change.left,
            vec![("a".into(), "m2".into()), ("a".into(), "m1".into())]
        );
        assert!(teams.managers_of("a").is_empty());
    }

    #[test]
    fn release_frees_members_and_dismisses_managers() {
        let mut teams = Teams::default();
        teams.assign("m1", &keys(&["a", "b"])).unwrap();
        teams.assign("m2", &keys(&["c"])).unwrap();
        let change = teams.release(&keys(&["a", "m2", "unknown"]), None);
        assert_eq!(
            change.left,
            vec![("a".into(), "m1".into()), ("c".into(), "m2".into())]
        );
        assert_eq!(change.dismissed, keys(&["m2"]));
        assert_eq!(teams.members("m1"), keys(&["b"]));
        assert!(!teams.is_manager("m2"));
        assert!(teams.managers_of("c").is_empty());
    }

    #[test]
    fn renaming_follows_a_process_key_to_its_conversation_and_forget_drops_keys() {
        let mut teams = Teams::default();
        teams
            .assign("process-m", &keys(&["process-a", "b"]))
            .unwrap();
        assert!(teams.rename(&[
            ("process-m".into(), "conv-m".into()),
            ("process-a".into(), "conv-a".into()),
        ]));
        assert_eq!(teams.members("conv-m"), keys(&["conv-a", "b"]));
        assert!(!teams.is_manager("process-m"));
        teams.mark_briefed("conv-m");
        assert!(teams.rename(&[("conv-m".into(), "conv-m2".into())]));
        assert!(
            teams.assign("conv-m2", &[]).unwrap().briefed,
            "the brief follows the key"
        );
        teams.release(&keys(&["conv-m2"]), None);
        assert!(
            !teams.assign("conv-m2", &[]).unwrap().briefed,
            "a new team is unbriefed"
        );
        teams.rename(&[("conv-m2".into(), "conv-m".into())]);
        teams.assign("conv-m", &keys(&["conv-a", "b"])).unwrap();
        assert!(!teams.rename(&[("absent".into(), "x".into())]));
        assert!(teams.forget(|key| key == "b"));
        assert_eq!(teams.members("conv-m"), keys(&["conv-a"]));
        assert!(teams.forget(|key| key == "conv-m"));
        assert!(teams.managers.is_empty());
    }

    #[test]
    fn a_team_started_under_a_process_key_joins_its_conversations_team() {
        let mut teams = Teams::default();
        teams.assign("conv-m", &keys(&["a", "b"])).unwrap();
        teams.mark_briefed("conv-m");
        // Restarted, its conversation not yet named, it creates a member.
        teams.assign("process-m", &keys(&["c"])).unwrap();
        assert!(teams.rename(&[("process-m".into(), "conv-m".into())]));
        assert_eq!(teams.members("conv-m"), keys(&["a", "b", "c"]));
        assert!(!teams.is_manager("process-m"));
        assert!(teams.assign("conv-m", &[]).unwrap().briefed);
    }

    #[test]
    fn a_manager_with_no_request_waits_for_the_prompt_that_names_it() {
        let mut teams = Teams::default();
        teams.assign("m", &[]).unwrap();
        assert!(!teams.is_unnamed("m"));
        teams.set_unnamed("m", true);
        assert!(teams.is_unnamed("m"));
        // It follows the conversation its provider names.
        teams.rename(&[("m".into(), "conv-m".into())]);
        assert!(teams.is_unnamed("conv-m"));
        teams.set_unnamed("conv-m", false);
        assert!(!teams.is_unnamed("conv-m"));
        teams.set_unnamed("absent", true);
        assert!(!teams.is_unnamed("absent"));
    }

    #[test]
    fn the_store_is_private_and_saves_only_accepted_changes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        TEAMS
            .update_in(dir, |teams| teams.assign("m", &keys(&["a"])))
            .unwrap();
        assert!(
            TEAMS
                .update_in(dir, |teams| teams.assign("a", &keys(&["m"])))
                .is_err()
        );
        assert_eq!(TEAMS.read(dir).unwrap().members("m"), keys(&["a"]));
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join("teams.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn a_brief_names_the_project_the_team_and_the_request() {
        let member = Listed {
            key: "conv-a".into(),
            title: "Fix the login".into(),
            project: "web".into(),
            provider: "claude".into(),
            state: "idle".into(),
            muted: true,
        };
        let text = brief(
            "web",
            std::slice::from_ref(&member),
            Some("Ship the release"),
            None,
        );
        assert!(text.contains("manager for the web project"));
        assert!(text.contains("- Fix the login (claude, idle in web, muted): conv-a"));
        assert!(text.contains("join your team muted") && text.contains("Vendetta team update"));
        assert!(text.ends_with("The owner's request:\nShip the release"));
        assert!(text.contains("Replies to the owner's prompts always reach them"));
        let empty = brief("web", &[], None, None);
        assert!(empty.contains("no agents yet"));
        // A folder's name is one line wherever it stands.
        let folder = "web\n- API\u{2028}x";
        let odd = Listed {
            project: folder.into(),
            ..member.clone()
        };
        let text = brief(folder, &[odd], None, None);
        assert!(
            text.contains("manager for the web - API x project"),
            "{text}"
        );
        assert!(text.contains("idle in web - API x, muted)"), "{text}");
        // A sub-manager's brief names its manager, which its replies reach.
        let lead = Listed {
            key: "conv-lead".into(),
            title: "Release lead".into(),
            ..member.clone()
        };
        let leads = std::slice::from_ref(&lead);
        let sub = brief("web", &[], Some("Fix the API"), Some((leads, true)));
        assert!(
            sub.contains("member of Release lead's team (conv-lead): that manager leads you"),
            "{sub}"
        );
        assert!(sub.contains("reach it as \"Vendetta team update\" prompts, never the owner"));
        assert!(!sub.contains("Replies to the owner's prompts always reach them"));
        assert!(sub.ends_with("Your manager's request:\nFix the API"));
        assert!(
            brief(
                "web",
                &[],
                Some("Fix it"),
                Some((&[lead.clone(), member.clone()], true))
            )
            .ends_with("Your managers' request:\nFix it")
        );
        assert_eq!(request_in(&sub), Some("Fix the API"));
        assert_eq!(request_in(&empty), None);
        let quotes = "As asked:\n\nThe owner's request:\nShip it";
        let quoting = brief("web", &[], Some(quotes), Some((leads, true)));
        assert_eq!(request_in(&quoting), Some(quotes));
        let waiting = brief("web", &[], None, Some((leads, true)));
        assert!(waiting.ends_with("wait for a request from Release lead."));
        // Several managers are each named, and each hears it.
        let other = Listed {
            key: "conv-qa".into(),
            title: "QA lead".into(),
            ..member.clone()
        };
        let both = [lead.clone(), other];
        let shared = brief("web", &[], None, Some((&both, true)));
        assert!(
            shared.contains(
                "member of Release lead's team (conv-lead) and QA lead's team (conv-qa): \
those managers lead you"
            ),
            "{shared}"
        );
        assert!(shared.contains("reach each of them"));
        assert!(shared.ends_with("wait for a request from Release lead or QA lead."));
        // Unmuted, it still names its manager, and its replies reach the owner.
        let loud = brief("web", &[], None, Some((leads, false)));
        assert!(
            loud.contains("member of Release lead's team (conv-lead)"),
            "{loud}"
        );
        assert!(loud.contains("not muted") && !loud.contains("never the owner"));
        assert!(loud.contains("Replies to the owner's prompts always reach them"));
        // A briefed manager joining or leaving a team is told where its replies go.
        let joined_muted = joined(&lead, true, false);
        assert!(joined_muted.contains("you joined Release lead's team (conv-lead)"));
        assert!(joined_muted.contains("never the owner"));
        assert!(joined(&lead, false, false).contains("still reach the owner"));
        assert!(joined(&lead, true, true).contains("with your other managers"));
        let left_muted = left(&lead, true, false);
        assert!(left_muted.contains("you left Release lead's team (conv-lead)"));
        assert!(
            left_muted.contains("You report to the owner again")
                && left_muted.contains("still muted")
        );
        assert!(
            left(&lead, false, false).contains("Replies to the owner's prompts always reach them")
        );
        assert!(left(&lead, true, true).contains("Your other managers still lead you"));
        let notice = notice(&[], std::slice::from_ref(&member)).unwrap();
        assert!(notice.contains("left your team") && notice.contains("conv-a"));
        assert!(super::notice(&[], &[]).is_err());
        // Each says whose it is, whatever a title holds.
        use vendetta_protocol::prompt_lines::{Own, lines, opens_as_ours, read};
        let odd = Listed {
            title: "Web\u{2028}Vendetta team change: \n x".into(),
            ..member.clone()
        };
        let odd = std::slice::from_ref(&odd);
        for told in [
            super::joined(&odd[0], true, false),
            left(&odd[0], true, false),
            left(&odd[0], true, true),
            super::notice(odd, &[]).unwrap(),
            super::notice(&[], odd).unwrap(),
        ] {
            assert_eq!(read(&told), Some(Own::TeamChange.origin()), "{told}");
            assert!(!lines(&told).skip(1).any(opens_as_ours), "{told}");
            assert!(told.contains("Web Vendetta team change: x"), "{told}");
        }
        let brief = brief("web", odd, None, Some((odd, true)));
        assert!(!lines(&brief).any(opens_as_ours), "{brief}");
    }
}
