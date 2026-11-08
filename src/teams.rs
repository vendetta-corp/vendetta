//! Teams: a manager agent and the agents it manages. A manager is a
//! Master for part of the work, usually one project; its members show under
//! it in every client. Each agent is named by its conversation key, the
//! process key until its provider names a conversation, and keeps its place
//! across restarts and resumes. Teams nest: a manager may be a member of
//! another manager's team, to any depth, never in a cycle.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

const FILE: &str = "teams.json";
const LOCK: &str = "teams.lock";
/// The most agents, managers and members together, the store keeps.
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Every manager by its key, with its members in the order they joined.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Teams {
    #[serde(default)]
    pub managers: BTreeMap<String, Team>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    #[serde(default)]
    pub members: Vec<String>,
    /// The manager took its brief: it knows it is one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub briefed: bool,
    /// The manager started with no request: the first prompt someone sends
    /// it after its brief names it, as an ordinary agent's first prompt does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
    /// What the agents it creates run with, by provider, unless its create
    /// names its own; a part left out is `[harnesses.PROVIDER] team`'s.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: BTreeMap<String, crate::harnesses::Choice>,
}

/// What changed for one call: who joined or left which team.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// Members that joined, with the manager they left, if any.
    pub joined: Vec<(String, Option<String>)>,
    /// Members that left, with the manager they left.
    pub left: Vec<(String, String)>,
    /// Managers that stopped managing.
    pub dismissed: Vec<String>,
    /// Whether the manager became one in this call.
    pub new_manager: bool,
    /// Whether the manager had taken its brief before this call.
    pub briefed: bool,
}

impl Teams {
    pub fn is_manager(&self, key: &str) -> bool {
        self.managers.contains_key(key)
    }

    /// The manager of `key`, if it is a member.
    pub fn manager_of(&self, key: &str) -> Option<&str> {
        self.managers
            .iter()
            .find(|(_, team)| team.members.iter().any(|member| member == key))
            .map(|(manager, _)| manager.as_str())
    }

    pub fn members(&self, manager: &str) -> &[String] {
        self.managers
            .get(manager)
            .map_or(&[], |team| team.members.as_slice())
    }

    /// The managers above `key`, its own first, up to the top of its tree.
    /// Stops at a cycle, which `assign` never makes.
    pub fn chain(&self, key: &str) -> Vec<&str> {
        let mut chain: Vec<&str> = Vec::new();
        let mut current = key;
        while let Some(manager) = self.manager_of(current) {
            if manager == key || chain.contains(&manager) {
                break;
            }
            chain.push(manager);
            current = manager;
        }
        chain
    }

    fn size(&self) -> usize {
        let mut keys = std::collections::HashSet::new();
        for (manager, team) in &self.managers {
            keys.insert(manager);
            keys.extend(&team.members);
        }
        keys.len()
    }

    /// Makes `manager` a manager, if it is not one, and moves `members` into
    /// its team from any other. A member may manage a team of its own.
    /// Refuses, changing nothing, a member that is the manager itself or a
    /// manager above it: teams never form a cycle.
    pub fn assign(&mut self, manager: &str, members: &[String]) -> Result<Change> {
        ensure!(!manager.is_empty(), "A manager needs a conversation");
        let above = self.chain(manager);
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
            let previous = next.manager_of(member).map(str::to_owned);
            if previous.as_deref() == Some(manager) {
                continue;
            }
            if let Some(previous) = &previous {
                next.managers
                    .get_mut(previous)
                    .expect("a member's manager has a team")
                    .members
                    .retain(|key| key != member);
            }
            next.managers
                .get_mut(manager)
                .expect("the manager has a team")
                .members
                .push(member.clone());
            change.joined.push((member.clone(), previous));
        }
        ensure!(next.size() <= LIMIT, "Too many agents in teams");
        *self = next;
        Ok(change)
    }

    /// Takes each key out of its team; a manager in no team stops managing,
    /// and its members are then free. A manager that leaves a team keeps
    /// its own.
    pub fn release(&mut self, keys: &[String]) -> Change {
        let mut change = Change::default();
        for key in keys {
            if let Some(manager) = self.manager_of(key).map(str::to_owned) {
                self.managers
                    .get_mut(&manager)
                    .expect("a member's manager has a team")
                    .members
                    .retain(|member| member != key);
                change.left.push((key.clone(), manager));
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
                self.managers.insert(to.clone(), team);
                changed = true;
            }
            for team in self.managers.values_mut() {
                for member in &mut team.members {
                    if member == from {
                        member.clone_from(to);
                        changed = true;
                    }
                }
                let mut seen = std::collections::HashSet::new();
                team.members.retain(|member| seen.insert(member.clone()));
            }
        }
        changed
    }

    /// What `manager`'s team runs `provider` agents with, if it chose.
    pub fn choice(&self, manager: &str, provider: &str) -> Option<&crate::harnesses::Choice> {
        self.managers.get(manager)?.choices.get(provider)
    }

    /// Sets what `manager`'s team runs `provider` agents with; an empty
    /// choice leaves it to `[harnesses.PROVIDER] team`.
    pub fn set_choice(
        &mut self,
        manager: &str,
        provider: &str,
        choice: crate::harnesses::Choice,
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
        }
        *self != before
    }
}

fn directory() -> PathBuf {
    muxscope_protocol::state_directory()
}

/// When the saved teams last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(directory().join(FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Every team, reread only when the file changes. Unreadable is empty:
/// for showing only; auto-delete reads `checked`.
pub fn current() -> Arc<Teams> {
    checked().unwrap_or_default()
}

/// Every team, or why the saved teams cannot be read.
pub fn checked() -> Result<Arc<Teams>, String> {
    type Cache = Option<(Option<(SystemTime, u64)>, Result<Arc<Teams>, String>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let stamp = stamp();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, teams)) = cache.as_ref()
        && *cached == stamp
    {
        return teams.clone();
    }
    let teams = read(&directory())
        .map(Arc::new)
        .map_err(|error| format!("{error:#}"));
    *cache = Some((stamp, teams.clone()));
    teams
}

/// Changes the saved teams under their lock; saves only what `change`
/// accepted, and only when it changed something.
pub fn update<T>(change: impl FnOnce(&mut Teams) -> Result<T>) -> Result<T> {
    update_in(&directory(), change)
}

fn update_in<T>(dir: &Path, change: impl FnOnce(&mut Teams) -> Result<T>) -> Result<T> {
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, LOCK, true)?;
    lock.lock()?;
    let before = read(dir)?;
    let mut teams = before.clone();
    let result = change(&mut teams)?;
    if teams != before {
        write(dir, &teams)?;
    }
    Ok(result)
}

fn read(dir: &Path) -> Result<Teams> {
    let file = match muxscope_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Teams::default());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Saved teams exceed their size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved teams")
}

fn write(dir: &Path, teams: &Teams) -> Result<()> {
    let raw = serde_json::to_vec(teams)?;
    let temporary = dir.join(format!("{}.teams.tmp", muxscope_protocol::process::uuid()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, dir.join(FILE))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// The manager's standing instructions: the owner's
/// `~/.config/muxscope/manager-prompt.md`, or the one Muxscope ships.
pub fn instructions() -> String {
    let owner = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|dir| dir.join("muxscope/manager-prompt.md"))
        .and_then(|path| fs::read_to_string(path).ok())
        .filter(|text| !text.trim().is_empty());
    owner.unwrap_or_else(|| include_str!("../integrations/manager-prompt.md").to_owned())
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

fn listing(members: &[Listed]) -> String {
    members
        .iter()
        .map(|member| {
            format!(
                "- {} ({}, {} in {}{}): {}",
                if member.title.is_empty() {
                    "Untitled"
                } else {
                    &member.title
                },
                member.provider,
                member.state,
                member.project,
                if member.muted { ", muted" } else { "" },
                member.key
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a manager's brief says of its muted members, whatever its instructions.
const RELAY: &str = "\n\nAgents you create join your team muted: they never alert the owner. \
Their finished turns, questions, approvals, errors, and exits reach you as \"Muxscope team \
update\" prompts.";

/// What a top manager's brief says of its replies.
const OWNER: &str = " Your reply to one alerts nobody unless you run `muxscope agent notify` in \
that turn: do so when the owner must know, grouping several members' news into one reply led \
by what needs them, with each agent's and reply's link. Replies to the owner's prompts always \
reach them.";

/// What a sub-manager's brief says of the manager above it, and of where
/// its replies go: to that manager when muted, else to the owner too.
fn reporting(above: &Listed, muted: bool) -> String {
    let mut text = format!(
        "\n\nYou are a member of {}'s team ({}): that manager leads you, not the owner directly.",
        shown_name(above),
        above.key
    );
    text.push_str(if muted {
        " You are muted: your finished turns, questions, approvals, errors, and exit reach it as \
its \"Muxscope team update\" prompts, never the owner, and so do your replies to its prompts \
and the owner's. A turn a team update of yours starts reaches it only when you run `muxscope \
agent notify` in that turn: do so when your manager must know, grouping your members' news into \
one reply led by what needs it."
    } else {
        " You are not muted, so your own replies and alerts reach the owner as well."
    });
    if !muted {
        text.push_str(OWNER);
    }
    text
}

/// A manager's title as a brief names it.
fn shown_name(listed: &Listed) -> &str {
    if listed.title.is_empty() {
        "your manager"
    } else {
        &listed.title
    }
}

/// The first prompt a new manager gets, or an agent that becomes one.
/// `above` is the manager whose team it is in, and whether it is muted.
pub fn brief(
    project: &str,
    members: &[Listed],
    task: Option<&str>,
    above: Option<(&Listed, bool)>,
) -> String {
    let mut text = format!(
        "{}\n\nYou are the manager for the {project} project.",
        instructions().trim_end()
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
        let from = if above.is_some() {
            "Your manager's"
        } else {
            "The owner's"
        };
        text.push_str(&format!("\n\n{from} request:\n{task}"));
    } else if let Some((above, _)) = above {
        text.push_str(&format!(
            "\n\nRead your team's agents, then wait for a request from {}.",
            shown_name(above)
        ));
    } else {
        text.push_str("\n\nRead your team's agents, then wait for the owner's request.");
    }
    text
}

/// What a briefed manager is told when it joins `above`'s team.
pub fn joined(above: &Listed, muted: bool) -> String {
    let mut text = format!(
        "Muxscope team change: you joined {}'s team ({}). That manager leads you now, not the \
owner directly; you keep leading your own team.",
        shown_name(above),
        above.key
    );
    text.push_str(if muted {
        " You are muted: your finished turns, questions, approvals, errors, and exit reach it as \
its \"Muxscope team update\" prompts, never the owner, and so do your replies to its prompts \
and the owner's. A turn a team update of yours starts reaches it only when you run `muxscope \
agent notify` in that turn."
    } else {
        " You are not muted, so your replies and alerts still reach the owner as well."
    });
    text
}

/// What a briefed manager is told when it leaves `former`'s team.
pub fn left(former: &Listed, muted: bool) -> String {
    let mut text = format!(
        "Muxscope team change: you left {}'s team ({}). You report to the owner again; you keep \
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
            "The owner added these agents to your team:\n{}",
            listing(joined)
        ));
    }
    if !left.is_empty() {
        parts.push(format!(
            "These agents left your team; stop directing them:\n{}",
            listing(left)
        ));
    }
    if parts.is_empty() {
        bail!("Nothing changed in the team");
    }
    parts.push("`muxscope agent team` lists your team.".into());
    Ok(parts.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn a_managers_choices_follow_it_and_clear_when_empty() {
        use crate::harnesses::Choice;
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
    fn assigning_moves_members_between_teams_and_refuses_cycles() {
        let mut teams = Teams::default();
        let change = teams.assign("m1", &keys(&["a", "b"])).unwrap();
        assert!(change.new_manager);
        assert_eq!(change.joined, vec![("a".into(), None), ("b".into(), None)]);
        assert_eq!(teams.members("m1"), keys(&["a", "b"]));
        assert_eq!(teams.manager_of("a"), Some("m1"));

        let change = teams.assign("m2", &keys(&["b"])).unwrap();
        assert_eq!(change.joined, vec![("b".into(), Some("m1".into()))]);
        assert_eq!(teams.members("m1"), keys(&["a"]));
        assert_eq!(teams.manager_of("b"), Some("m2"));
        // Again is no change, and a manager with no members stays one.
        let again = teams.assign("m2", &keys(&["b"])).unwrap();
        assert!(again.joined.is_empty() && !again.new_manager);
        assert!(teams.assign("m3", &[]).unwrap().new_manager);
        assert!(teams.is_manager("m3"));

        // Teams nest: a manager joins another's team, and a member manages.
        teams.assign("m1", &keys(&["m2"])).unwrap();
        teams.assign("b", &keys(&["c"])).unwrap();
        assert_eq!(teams.chain("c"), vec!["b", "m2", "m1"]);
        assert_eq!(teams.chain("m1"), Vec::<&str>::new());
        assert!(teams.is_manager("b") && teams.manager_of("b") == Some("m2"));

        let before = teams.clone();
        for (manager, member) in [("c", "m1"), ("b", "m2"), ("m2", "m1"), ("c", "b")] {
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
        // A sub-manager moves, its team with it.
        teams.assign("m3", &keys(&["m2"])).unwrap();
        assert_eq!(teams.chain("c"), vec!["b", "m2", "m3"]);
    }

    #[test]
    fn a_sub_manager_released_leaves_its_team_and_keeps_its_own() {
        let mut teams = Teams::default();
        teams.assign("top", &keys(&["sub"])).unwrap();
        teams.assign("sub", &keys(&["a"])).unwrap();
        let change = teams.release(&keys(&["sub"]));
        assert_eq!(change.left, vec![("sub".into(), "top".into())]);
        assert!(change.dismissed.is_empty());
        assert_eq!(teams.members("sub"), keys(&["a"]));
        assert_eq!(teams.manager_of("sub"), None);
        // In no team now, releasing it dismisses its team.
        let change = teams.release(&keys(&["sub"]));
        assert_eq!(change.dismissed, keys(&["sub"]));
        assert_eq!(teams.manager_of("a"), None);
    }

    #[test]
    fn release_frees_members_and_dismisses_managers() {
        let mut teams = Teams::default();
        teams.assign("m1", &keys(&["a", "b"])).unwrap();
        teams.assign("m2", &keys(&["c"])).unwrap();
        let change = teams.release(&keys(&["a", "m2", "unknown"]));
        assert_eq!(
            change.left,
            vec![("a".into(), "m1".into()), ("c".into(), "m2".into())]
        );
        assert_eq!(change.dismissed, keys(&["m2"]));
        assert_eq!(teams.members("m1"), keys(&["b"]));
        assert!(!teams.is_manager("m2"));
        assert_eq!(teams.manager_of("c"), None);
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
        teams.release(&keys(&["conv-m2"]));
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
        update_in(dir, |teams| teams.assign("m", &keys(&["a"]))).unwrap();
        assert!(update_in(dir, |teams| teams.assign("a", &keys(&["m"]))).is_err());
        assert_eq!(read(dir).unwrap().members("m"), keys(&["a"]));
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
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
        assert!(text.contains("join your team muted") && text.contains("Muxscope team update"));
        assert!(text.ends_with("The owner's request:\nShip the release"));
        assert!(text.contains("Replies to the owner's prompts always reach them"));
        let empty = brief("web", &[], None, None);
        assert!(empty.contains("no agents yet"));
        // A sub-manager's brief names its manager, which its replies reach.
        let lead = Listed {
            key: "conv-lead".into(),
            title: "Release lead".into(),
            ..member.clone()
        };
        let sub = brief("web", &[], Some("Fix the API"), Some((&lead, true)));
        assert!(
            sub.contains("member of Release lead's team (conv-lead)"),
            "{sub}"
        );
        assert!(sub.contains("reach it as its \"Muxscope team update\" prompts, never the owner"));
        assert!(!sub.contains("Replies to the owner's prompts always reach them"));
        assert!(sub.ends_with("Your manager's request:\nFix the API"));
        let waiting = brief("web", &[], None, Some((&lead, true)));
        assert!(waiting.ends_with("wait for a request from Release lead."));
        // Unmuted, it still names its manager, and its replies reach the owner.
        let loud = brief("web", &[], None, Some((&lead, false)));
        assert!(
            loud.contains("member of Release lead's team (conv-lead)"),
            "{loud}"
        );
        assert!(loud.contains("not muted") && !loud.contains("never the owner"));
        assert!(loud.contains("Replies to the owner's prompts always reach them"));
        // A briefed manager joining or leaving a team is told where its replies go.
        let joined_muted = joined(&lead, true);
        assert!(joined_muted.contains("you joined Release lead's team (conv-lead)"));
        assert!(joined_muted.contains("never the owner"));
        assert!(joined(&lead, false).contains("still reach the owner"));
        let left_muted = left(&lead, true);
        assert!(left_muted.contains("you left Release lead's team (conv-lead)"));
        assert!(
            left_muted.contains("You report to the owner again")
                && left_muted.contains("still muted")
        );
        assert!(left(&lead, false).contains("Replies to the owner's prompts always reach them"));
        let notice = notice(&[], std::slice::from_ref(&member)).unwrap();
        assert!(notice.contains("left your team") && notice.contains("conv-a"));
        assert!(super::notice(&[], &[]).is_err());
    }
}
