//! Auto-delete: the worker deletes stopped conversations from Vendetta once
//! they have been stopped longer than `[auto_delete] after`, and the owner's
//! ephemeral ones once idle longer than `ephemeral_after`, stopping a live one
//! first, through the same path as a confirmed manual deletion: the history
//! entry, its app chat, Telegram topic, and Discord channel. Conversation
//! files stay. Kept conversations, other live ones, those a schedule
//! remembers, the Master, and a manager with members never go; nor does
//! anything while any of that cannot be read.
use crate::agents::deletion::Deleting;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use vendetta_protocol::rpc::deletions::{AutoDeleted, AutoDeletion};

use vendetta_base::settings::auto_delete::MINUTE_MS;
use vendetta_base::settings::auto_delete::{Policy, Settings};

/// The most conversations one pass deletes; the next pass takes the rest.
const PER_PASS: usize = 16;
/// The most ephemeral conversations one check deletes.
const PER_CHECK: usize = 4;
/// How often ephemeral conversations are checked.
const CHECK: Duration = Duration::from_secs(60);
/// The first pass after the worker starts, then one every `INTERVAL`.
const FIRST_PASS: Duration = Duration::from_secs(20);
const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// How long after the configuration changes a pass runs.
const SETTLE: Duration = Duration::from_secs(5);

/// Why `policy` leaves a project alone, if it does.
fn excludes(policy: &Policy, project: &str) -> Option<Reason> {
    if let Some(skip) = policy.skip.iter().find(|skip| skip.is_match(project)) {
        return Some(Reason::Skipped(skip.as_str().to_owned()));
    }
    (!policy.projects.is_empty() && !policy.projects.iter().any(|only| only.is_match(project)))
        .then_some(Reason::NotIncluded)
}

type Stamp = Option<(SystemTime, u64)>;

/// The configuration file and when it last changed, as far as it tells.
pub fn stamp() -> Result<(Option<PathBuf>, Stamp), String> {
    let path = vendetta_base::config::path(vendetta_base::config::running().map(ToOwned::to_owned))
        .map_err(|error| format!("{error:#}"))?;
    let stamp = path.as_ref().and_then(|path| {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    });
    Ok((path, stamp))
}

/// How long an ephemeral conversation stays idle before it goes, as the
/// configuration sets it now; the default when it cannot be read.
pub(super) fn ephemeral_after_ms() -> i64 {
    configured().map_or_else(
        |_| {
            Settings::default()
                .policy()
                .map_or(30 * MINUTE_MS, |policy| policy.ephemeral_ms)
        },
        |(_, policy)| policy.ephemeral_ms,
    )
}

/// Whether auto-delete is on, and the policy the configuration sets, on or
/// off; an error when the configuration cannot be read. Reread when the file
/// changes.
pub(super) fn configured() -> Result<(bool, Arc<Policy>), String> {
    type Cache = Option<(Option<PathBuf>, Stamp, Result<(bool, Arc<Policy>), String>)>;
    vendetta_instance::instance_local! {
        static CACHE: Mutex<Cache> = Mutex::new(None);
    }
    let (path, stamp) = stamp()?;
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached_path, cached, policy)) = cache.as_ref()
        && *cached_path == path
        && *cached == stamp
    {
        return policy.clone();
    }
    let policy = vendetta_base::config::Config::load(path.clone())
        .and_then(|config| {
            let policy = config.auto_delete.policy()?;
            Ok((config.auto_delete.enabled, Arc::new(policy)))
        })
        .map_err(|error| format!("{error:#}"));
    *cache = Some((path, stamp, policy.clone()));
    policy
}

/// Why auto-delete leaves a stopped conversation alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    /// The owner keeps it.
    Kept,
    /// Its project's `vendetta.toml` declares it.
    Declared,
    /// It is a member of a group chat.
    Member,
    /// Its conversation runs again.
    Live,
    /// It lives at another computer, or moves: here is what a move given up goes on with.
    Moved,
    Master,
    /// It manages a team that still has members.
    Manager,
    /// Its manager runs: the manager may resume it, and links its replies.
    Team,
    /// A schedule reuses it or targets it by session: the schedule's id.
    Schedule(String),
    /// `projects` is set and matches none of its project.
    NotIncluded,
    /// A `skip_projects` pattern matches its project.
    Skipped(String),
    /// A deletion was requested before and did not finish; never retried.
    Requested,
    /// Something auto-delete must read cannot be.
    Unreadable(String),
    /// Auto-delete is off, and it is not ephemeral.
    Off,
    /// An ephemeral one working, asking, waiting on an approval, or with a
    /// prompt waiting for it.
    Active,
}

impl Reason {
    pub(super) fn code(&self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Declared => "declared",
            Self::Member => "group",
            Self::Live => "live",
            Self::Moved => "moved",
            Self::Master => "master",
            Self::Manager => "manager",
            Self::Team => "team",
            Self::Schedule(_) => "schedule",
            Self::NotIncluded => "not_included",
            Self::Skipped(_) => "skipped",
            Self::Requested => "requested",
            Self::Unreadable(_) => "unreadable",
            Self::Off => "off",
            Self::Active => "active",
        }
    }

    pub(super) fn detail(&self) -> String {
        match self {
            Self::Kept => "Kept".into(),
            Self::Declared => "Its project's vendetta.toml declares it".into(),
            Self::Member => "It is a member of a group chat".into(),
            Self::Live => "Its conversation is running again".into(),
            Self::Moved => "It was moved to another computer, or may have been".into(),
            Self::Master => "The Master".into(),
            Self::Manager => "It manages a team that still has members".into(),
            Self::Team => "One of its managers is running".into(),
            Self::Schedule(id) => format!("Schedule {id} reuses or targets it"),
            Self::NotIncluded => "Its project matches none of auto_delete.projects".into(),
            Self::Skipped(pattern) => format!("Its project matches skip_projects {pattern:?}"),
            Self::Requested => {
                "A deletion was requested before and did not finish; it is not retried".into()
            }
            Self::Unreadable(why) => format!("Auto-delete cannot check it: {why}"),
            Self::Off => "Auto-delete is off".into(),
            Self::Active => "It is working, asking, or waiting on an approval or a prompt".into(),
        }
    }
}

/// Whether a conversation runs, and if so whether it is idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Activity {
    Stopped,
    /// Live, with no turn running, no question or approval open, and no
    /// prompt waiting.
    Idle,
    Busy,
}

/// What auto-delete judges one history entry or live agent by.
pub(super) struct Candidate<'a> {
    pub(super) conversation: &'a str,
    pub(super) process: &'a str,
    pub(super) provider: &'a str,
    pub(super) session_id: &'a str,
    pub(super) project: &'a str,
    pub(super) cwd: &'a str,
    /// Its last recorded activity: when it stopped, or last changed.
    pub(super) since_ms: i64,
    pub(super) activity: Activity,
}

impl<'a> Candidate<'a> {
    pub(super) fn of(
        entry: &'a crate::agents::history::Entry,
        conversation: &'a str,
        process: &'a str,
    ) -> Self {
        Self {
            conversation,
            process,
            provider: &entry.provider,
            session_id: &entry.session_id,
            project: &entry.project,
            cwd: &entry.cwd,
            since_ms: entry.updated_ms,
            activity: Activity::Stopped,
        }
    }
}

/// A listed live agent's activity and when it last changed, from its state
/// and the prompts sent it.
fn live_activity(entry: &Value, prompts: &HashMap<String, (i64, bool)>) -> (Activity, i64) {
    let (prompted_ms, waiting) = entry["conversation_key"]
        .as_str()
        .and_then(|key| prompts.get(key))
        .copied()
        .unwrap_or_default();
    let idle = entry["state"] == "idle"
        && entry["question_pending"] != true
        && entry["starting"] != true
        && !waiting;
    let since = entry["updated_ms"]
        .as_i64()
        .unwrap_or(i64::MAX)
        .max(prompted_ms);
    (if idle { Activity::Idle } else { Activity::Busy }, since)
}

/// The conversations with a deletion request, but for those that ran again
/// after their deletion: they are like any other.
pub(super) fn requested() -> anyhow::Result<HashSet<String>> {
    let requests = crate::agents::lifecycle::list(&crate::agents::lifecycle::directory())?;
    let standing = requests.iter().filter(|request| !request.ran_again);
    Ok(standing
        .map(|request| request.conversation_key.clone())
        .collect())
}

/// Everything a verdict needs, read once for a listing or a pass.
pub(super) struct Judge {
    pub(super) policy: Arc<Policy>,
    /// Whether auto-delete deletes conversations that are not ephemeral.
    enabled: bool,
    kept: Result<Arc<crate::agents::kept::Kept>, String>,
    /// The ephemeral ones; unreadable, none are.
    ephemeral: Arc<crate::agents::kept::Kept>,
    declared: Result<crate::agents::bindings::Store, String>,
    teams: Result<Arc<crate::agents::teams::Teams>, String>,
    groups: Result<Arc<crate::agents::group_members::Groups>, String>,
    /// Each schedule's id, provider, and the session it reuses or targets.
    schedules: Result<Vec<(String, String, String)>, String>,
    /// The conversations with a deletion request in the lifecycle journal.
    requested: Result<HashSet<String>, String>,
    master: Option<String>,
    /// The conversations running now.
    live: HashSet<String>,
    /// Those a message waits for, which may yet start them.
    waited_for: Result<HashSet<String>, String>,
}

/// The conversations with a message in the inbox their agents did not get.
fn waited_for() -> Result<HashSet<String>, String> {
    use crate::agents::message_log::inbox;
    if !inbox::is_kept() || inbox::never_opens() {
        return Ok(HashSet::new());
    }
    if inbox::hidden() {
        return Err("Waiting messages: the message log is not open".into());
    }
    let messages = inbox::unsettled().map_err(|error| format!("Waiting messages: {error}"))?;
    let waits = { messages.into_iter() }.filter(|message| message.state == inbox::State::Waiting);
    Ok(waits.map(|message| message.conversation_key()).collect())
}

impl Judge {
    /// The judge for the current configuration; an error when it cannot be
    /// read.
    pub(super) fn now(master: Option<&str>, live: HashSet<String>) -> Result<Self, String> {
        let (enabled, policy) = configured()?;
        Ok(Self::with(policy, enabled, master, live))
    }

    /// The judge for `policy`, deleting conversations that are not
    /// ephemeral only when `enabled`.
    fn with(
        policy: Arc<Policy>,
        enabled: bool,
        master: Option<&str>,
        live: HashSet<String>,
    ) -> Self {
        let schedules = vendetta_scheduler::records()
            .map(|records| {
                records
                    .iter()
                    .filter_map(|record| {
                        Some((
                            record.schedule.id.clone(),
                            record.schedule.provider.clone(),
                            record.target()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .map_err(|error| format!("Schedules: {error:#}"));
        Self {
            policy,
            enabled,
            ephemeral: crate::agents::kept::EPHEMERAL.current(),
            kept: crate::agents::kept::checked()
                .map_err(|error| format!("Kept conversations: {error}")),
            declared: crate::agents::bindings::store()
                .map_err(|error| format!("Declared agents: {error:#}")),
            teams: crate::agents::teams::checked().map_err(|error| format!("Teams: {error}")),
            groups: crate::agents::group_members::checked()
                .map_err(|error| format!("Group chats: {error}")),
            schedules,
            requested: requested().map_err(|error| format!("Deletion requests: {error:#}")),
            master: master.map(str::to_owned),
            live,
            waited_for: waited_for(),
        }
    }

    /// Whether a conversation is ephemeral.
    pub(super) fn is_ephemeral(&self, conversation: &str, process: &str) -> bool {
        crate::agents::kept::is_kept(&self.ephemeral, conversation, process)
    }

    /// When auto-delete deletes a conversation, or why it never will.
    pub(super) fn verdict(&self, candidate: &Candidate) -> Result<i64, Reason> {
        let kept = self
            .kept
            .as_ref()
            .map_err(|why| Reason::Unreadable(why.clone()))?;
        let teams = self
            .teams
            .as_ref()
            .map_err(|why| Reason::Unreadable(why.clone()))?;
        let schedules = self
            .schedules
            .as_ref()
            .map_err(|why| Reason::Unreadable(why.clone()))?;
        let requested = self
            .requested
            .as_ref()
            .map_err(|why| Reason::Unreadable(why.clone()))?;
        if candidate.conversation.is_empty() {
            return Err(Reason::Unreadable("It has no conversation key".into()));
        }
        let ephemeral = self.is_ephemeral(candidate.conversation, candidate.process);
        let stopped = candidate.activity == Activity::Stopped;
        if (stopped && self.live.contains(candidate.conversation)) || (!stopped && !ephemeral) {
            return Err(Reason::Live);
        }
        if requested.contains(candidate.conversation) {
            return Err(Reason::Requested);
        }
        if crate::agents::homes::ensure_here(candidate.conversation).is_err() {
            return Err(Reason::Moved);
        }
        if crate::agents::kept::is_kept(kept, candidate.conversation, candidate.process) {
            return Err(Reason::Kept);
        }
        let declared = self
            .declared
            .as_ref()
            .map_err(|why| Reason::Unreadable(why.clone()))?;
        let names = |key: &str| {
            !key.is_empty()
                && declared
                    .agents
                    .iter()
                    .any(|agent| agent.active() && agent.names(key))
        };
        if names(candidate.conversation) || names(candidate.process) {
            return Err(Reason::Declared);
        }
        let groups = (self.groups.as_ref()).map_err(|why| Reason::Unreadable(why.clone()))?;
        if (groups.members.iter()).any(|member| {
            member.conversation == candidate.conversation
                || !member.process.is_empty() && member.process == candidate.process
        }) {
            return Err(Reason::Member);
        }
        if crate::agents::master_start::is_master(
            self.master.as_deref(),
            candidate.project,
            candidate.cwd,
        ) {
            return Err(Reason::Master);
        }
        if [candidate.conversation, candidate.process]
            .iter()
            .any(|key| !teams.members(key).is_empty())
        {
            return Err(Reason::Manager);
        }
        if [candidate.conversation, candidate.process]
            .iter()
            .flat_map(|key| teams.managers_of(key))
            .any(|manager| self.live.contains(manager))
        {
            return Err(Reason::Team);
        }
        if !candidate.session_id.is_empty()
            && let Some((id, _, _)) = schedules.iter().find(|(_, provider, session)| {
                provider == candidate.provider && session == candidate.session_id
            })
        {
            return Err(Reason::Schedule(id.clone()));
        }
        let waited_for =
            (self.waited_for.as_ref()).map_err(|why| Reason::Unreadable(why.clone()))?;
        if candidate.activity == Activity::Busy || waited_for.contains(candidate.conversation) {
            return Err(Reason::Active);
        }
        let excluded = excludes(&self.policy, candidate.project);
        let after = (self.enabled && stopped && excluded.is_none())
            .then(|| candidate.since_ms.saturating_add(self.policy.after_ms));
        if ephemeral {
            let idle = candidate.since_ms.saturating_add(self.policy.ephemeral_ms);
            return Ok(after.map_or(idle, |after| after.min(idle)));
        }
        if !self.enabled {
            return Err(Reason::Off);
        }
        after.ok_or_else(|| excluded.unwrap_or(Reason::Live))
    }
}

/// Sets `ephemeral` on each `list_agents` or `list_history` entry, and
/// `deletes_ms` on each auto-delete will delete: exited ones, and live
/// ephemeral ones while idle; takes it off the rest.
pub fn mark(entries: &mut [Value], master: Option<&str>) {
    let ephemeral = crate::agents::kept::EPHEMERAL.current();
    let mut any = false;
    for entry in entries.iter_mut() {
        let marked = crate::agents::kept::is_kept(
            &ephemeral,
            entry["conversation_key"].as_str().unwrap_or_default(),
            entry["process_key"].as_str().unwrap_or_default(),
        );
        any |= marked;
        if let Some(fields) = entry.as_object_mut() {
            fields.remove("deletes_ms");
            fields.insert("ephemeral".into(), json!(marked));
        }
    }
    let enabled = matches!(configured(), Ok((true, _)));
    if !any && !(enabled && entries.iter().any(|entry| entry["exited"] == true)) {
        return;
    }
    let live = entries
        .iter()
        .filter(|entry| entry["exited"] != true)
        .filter_map(|entry| entry["conversation_key"].as_str())
        .map(str::to_owned)
        .collect();
    let Ok(judge) = Judge::now(master, live) else {
        return;
    };
    let prompts = crate::agents::prompts::activity();
    for entry in entries.iter_mut() {
        let exited = entry["exited"] == true;
        if !exited && entry["ephemeral"] != true {
            continue;
        }
        let text = |name: &str| entry[name].as_str().unwrap_or_default().to_owned();
        let (conversation, process, provider, session_id, project, cwd) = (
            text("conversation_key"),
            text("process_key"),
            text("provider"),
            text("session_id"),
            text("project"),
            text("cwd"),
        );
        let (activity, since_ms) = if exited {
            let Some(stopped_ms) = entry["updated_ms"].as_i64() else {
                continue;
            };
            (Activity::Stopped, stopped_ms)
        } else {
            live_activity(entry, &prompts)
        };
        if let Ok(at) = judge.verdict(&Candidate {
            conversation: &conversation,
            process: &process,
            provider: &provider,
            session_id: &session_id,
            project: &project,
            cwd: &cwd,
            since_ms,
            activity,
        }) {
            entry["deletes_ms"] = json!(at);
        }
    }
}

/// What the next pass would do: the stopped conversations it deletes, and
/// why each other one stays. While auto-delete is off, what it would do
/// once enabled, with `enabled: false`.
pub fn plan(
    entries: &[crate::agents::history::Entry],
    master: Option<&str>,
    now_ms: i64,
) -> AutoDeletion {
    let keys = |entry: &crate::agents::history::Entry| {
        (
            crate::agents::lifecycle::conversation(entry),
            vendetta_protocol::process_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
            ),
        )
    };
    let live = entries
        .iter()
        .filter(|entry| !entry.exited)
        .map(|entry| keys(entry).0)
        .collect();
    let (enabled, judge) = match configured() {
        Ok((enabled, policy)) => (enabled, Judge::with(policy, true, master, live)),
        Err(error) => {
            return AutoDeletion {
                enabled: false,
                error: Some(error),
                ..AutoDeletion::default()
            };
        }
    };
    let mut delete = Vec::new();
    let mut stay = Vec::new();
    for entry in entries.iter().filter(|entry| entry.exited) {
        let (conversation, process) = keys(entry);
        let mut shown = AutoDeleted {
            title: if crate::agents::master_start::is_master(master, &entry.project, &entry.cwd) {
                "Master".into()
            } else {
                entry.title.clone()
            },
            project: entry.project.clone(),
            provider: entry.provider.clone(),
            stopped_ms: entry.updated_ms,
            ephemeral: judge.is_ephemeral(&conversation, &process),
            conversation_key: conversation.clone(),
            ..AutoDeleted::default()
        };
        match judge.verdict(&Candidate::of(entry, &conversation, &process)) {
            Ok(at) if at <= now_ms && delete.len() < PER_PASS => {
                shown.deletes_ms = Some(at);
                delete.push(shown);
            }
            Ok(at) => {
                shown.deletes_ms = Some(at);
                shown.reason = Some(if at <= now_ms { "next_pass" } else { "recent" }.into());
                shown.detail = Some(if at <= now_ms {
                    format!("Due; a pass deletes at most {PER_PASS}")
                } else if shown.ephemeral {
                    format!("Stopped less than {} ago", judge.policy.ephemeral_after)
                } else {
                    format!("Stopped less than {} ago", judge.policy.after)
                });
                stay.push(shown);
            }
            Err(reason) => {
                shown.reason = Some(reason.code().into());
                shown.detail = Some(reason.detail());
                stay.push(shown);
            }
        }
    }
    AutoDeletion {
        enabled,
        error: None,
        after: Some(judge.policy.after.clone()),
        ephemeral_after: Some(judge.policy.ephemeral_after.clone()),
        delete,
        stay,
    }
}

/// One pass: deletes up to `limit` due conversations, each judged again
/// from fresh state right before it goes, live ephemeral ones first, each
/// stopped once idle. With `ephemeral_only`, only ephemeral ones. Returns
/// the conversation keys it deleted.
pub(super) fn pass(
    control: &mut dyn crate::agents::handle::Handle,
    heartbeat: &vendetta_protocol_rt::Heartbeat,
    limit: usize,
    ephemeral_only: bool,
) -> Result<Vec<String>> {
    let mut deleted = Vec::new();
    let mut failed: HashSet<String> = HashSet::new();
    while deleted.len() < limit {
        heartbeat.beat();
        // `list_agents` dates each idle ephemeral agent.
        let agents = control.call("list_agents", json!({}))?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let due_agent = agents["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|agent| {
                agent["ephemeral"] == true
                    && agent["deletes_ms"].as_i64().is_some_and(|at| at <= now_ms)
                    && agent["conversation_key"]
                        .as_str()
                        .is_some_and(|key| !key.is_empty() && !failed.contains(key))
            })
            .cloned();
        if let Some(agent) = due_agent {
            let conversation = agent["conversation_key"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            // A prompt sent since the listing keeps it.
            let (prompted_ms, waiting) = crate::agents::prompts::activity()
                .get(&conversation)
                .copied()
                .unwrap_or_default();
            if waiting || prompted_ms.saturating_add(ephemeral_after_ms()) > now_ms {
                failed.insert(conversation);
                continue;
            }
            let running: Vec<Value> = agents["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|other| other["conversation_key"] == conversation.as_str())
                .cloned()
                .collect();
            match control.stop_and_delete(&conversation, &running, false) {
                Ok(Ok(_)) => {
                    eprintln!("Auto-delete: stopped and deleted ephemeral {conversation}");
                    deleted.push(conversation);
                }
                Ok(Err(why)) => {
                    eprintln!("Auto-delete: left ephemeral {conversation}: {why}");
                    failed.insert(conversation);
                }
                Err(error) => {
                    eprintln!("Auto-delete: left ephemeral {conversation}: {error:#}");
                    failed.insert(conversation);
                }
            }
            continue;
        }
        let (entries, master, server) = control.auto_delete_view()?;
        let live = entries
            .iter()
            .filter(|entry| !entry.exited)
            .map(crate::agents::lifecycle::conversation)
            .collect();
        let judge = Judge::now(master, live).map_err(anyhow::Error::msg)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let due = entries
            .into_iter()
            .filter(|entry| entry.exited)
            .find(|entry| {
                let conversation = crate::agents::lifecycle::conversation(entry);
                let process = vendetta_protocol::process_key(
                    &entry.boot,
                    &entry.provider,
                    entry.pid,
                    &entry.process_start,
                );
                !failed.contains(&conversation)
                    && (!ephemeral_only || judge.is_ephemeral(&conversation, &process))
                    && judge
                        .verdict(&Candidate::of(entry, &conversation, &process))
                        .is_ok_and(|at| at <= now_ms)
            });
        let Some(entry) = due else {
            break;
        };
        let conversation = crate::agents::lifecycle::conversation(&entry);
        // Another Delete of it going on, or done since the history was read, is enough.
        let result = Deleting::now(&conversation).and_then(|_turn| {
            anyhow::ensure!(!crate::agents::deletion::gone(&conversation)?, "It is gone");
            let plan = crate::agents::deletion::exited(&server, entry)?;
            crate::agents::deletion::carry_out(&plan, control.terminals(), std::process::id(), true)
        });
        match result {
            Ok(_) => {
                eprintln!("Auto-delete: deleted {conversation}");
                deleted.push(conversation);
            }
            Err(error) => {
                eprintln!("Auto-delete: left {conversation}: {error:#}");
                failed.insert(conversation);
            }
        }
    }
    Ok(deleted)
}

/// What the worker's thread runs when a pass or a check is due: a `full`
/// pass, while auto-delete is on, deletes up to 16 due conversations; else
/// a check deletes up to 4 ephemeral ones, if there are any. Returns the
/// conversation keys it deleted.
pub fn tick(
    control: &mut dyn crate::agents::handle::Handle,
    heartbeat: &vendetta_protocol_rt::Heartbeat,
    full: bool,
) -> Result<Vec<String>> {
    let enabled = full && matches!(configured(), Ok((true, _)));
    if !enabled && crate::agents::kept::EPHEMERAL.current().is_empty() {
        return Ok(Vec::new());
    }
    let (limit, ephemeral_only) = if enabled {
        (PER_PASS, false)
    } else {
        (PER_CHECK, true)
    };
    pass(control, heartbeat, limit, ephemeral_only)
}

/// Runs a full pass soon after the worker starts, soon after `[auto_delete]`
/// changes, and every ten minutes while auto-delete is on, and a check of
/// ephemeral conversations every minute while there are any, on its own
/// watched thread.
pub fn start(tmux_socket: PathBuf) -> std::io::Result<()> {
    vendetta_instance::Builder::new()
        .name("auto-delete".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol_rt::Heartbeat::new("Auto-delete", Duration::from_secs(120));
            let mut control: Option<Box<dyn crate::agents::handle::Handle>> = None;
            let first = vendetta_protocol::timer("AUTO_DELETE_FIRST", FIRST_PASS);
            let every = vendetta_protocol::timer("AUTO_DELETE_CHECK", CHECK);
            let mut next = Instant::now() + first;
            let mut next_check = Instant::now() + first;
            let mut seen = stamp().ok();
            loop {
                heartbeat.beat();
                let now = stamp().ok();
                if now != seen {
                    seen = now;
                    next = next.min(Instant::now() + SETTLE);
                }
                let full = Instant::now() >= next;
                let check = Instant::now() >= next_check;
                if !full && !check {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                if full {
                    next = Instant::now() + INTERVAL;
                }
                next_check = Instant::now() + every;
                // Off with nothing ephemeral: no terminal host is opened for it.
                if !(full && matches!(configured(), Ok((true, _))))
                    && crate::agents::kept::EPHEMERAL.current().is_empty()
                {
                    continue;
                }
                if control.is_none() {
                    control = crate::terminals::terminal::open(Some(tmux_socket.clone()))
                        .ok()
                        .map(|host| {
                            crate::agents::handle::open(
                                host,
                                crate::agents::handle::Open {
                                    local_only: true,
                                    ..Default::default()
                                },
                            )
                        });
                }
                let Some(control) = control.as_deref_mut() else {
                    continue;
                };
                if let Err(error) = tick(control, &heartbeat, full) {
                    // It knows its agents soon, and nothing was judged yet.
                    if full && format!("{error:#}").starts_with(vendetta_protocol::WORKER_STARTING)
                    {
                        next = Instant::now() + Duration::from_secs(1);
                        continue;
                    }
                    eprintln!("Auto-delete: pass stopped: {error:#}");
                }
            }
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::settings::auto_delete::duration_ms;
    use vendetta_base::settings::auto_delete::{DAY_MS, HOUR_MS, validate};

    #[test]
    fn durations_take_days_hours_and_minutes_largest_first() {
        assert_eq!(duration_ms("72h").unwrap(), 72 * HOUR_MS);
        assert_eq!(duration_ms("3d").unwrap(), 3 * DAY_MS);
        assert_eq!(
            duration_ms(" 1d12h30m ").unwrap(),
            DAY_MS + 12 * HOUR_MS + 30 * MINUTE_MS
        );
        for bad in [
            "", "72", "h", "3x", "1h1d", "1h1h", "-1h", "1.5h", "1234567h",
        ] {
            assert!(duration_ms(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_validate_their_bounds_and_regexes() {
        let settings = |after: &str, projects: &[&str], skip: &[&str]| Settings {
            enabled: true,
            after: after.into(),
            projects: projects.iter().map(|value| (*value).to_owned()).collect(),
            skip_projects: skip.iter().map(|value| (*value).to_owned()).collect(),
            ephemeral_after: "30m".into(),
        };
        assert!(validate(&Settings::default()).is_ok());
        assert_eq!(Settings::default().policy().unwrap().after_ms, 72 * HOUR_MS);
        assert!(validate(&settings("6d", &["^work"], &["coach"])).is_ok());
        for (bad, why) in [
            (settings("7d", &[], &[]), "6d"),
            (settings("0m", &[], &[]), "1m"),
            (settings("soon", &[], &[]), "Invalid duration"),
            (settings("72h", &["("], &[]), "auto_delete.projects[0]"),
            (
                settings("72h", &[], &["ok", "[z-a]"]),
                "auto_delete.skip_projects[1]",
            ),
            (settings("72h", &[""], &[]), "empty"),
        ] {
            let error = format!("{:#}", validate(&bad).unwrap_err());
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn the_configuration_file_checks_auto_delete() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            "[auto_delete]\nenabled = true\nafter = \"3d\"\nprojects = [\"^work\"]\nskip_projects = [\"coach\"]\n",
        )
        .unwrap();
        let config = vendetta_base::config::Config::load(Some(file.path().into())).unwrap();
        assert!(config.auto_delete.enabled);
        assert_eq!(config.auto_delete.policy().unwrap().after_ms, 3 * DAY_MS);
        for (source, why) in [
            (
                "[auto_delete]\nskip_projects = [\"(\"]\n",
                "skip_projects[0]",
            ),
            ("[auto_delete]\nafter = \"8d\"\n", "6d"),
            ("[auto_delete]\nonly = []\n", "unknown field"),
        ] {
            std::fs::write(file.path(), source).unwrap();
            let error = format!(
                "{:#}",
                vendetta_base::config::Config::load(Some(file.path().into()))
                    .err()
                    .unwrap()
            );
            assert!(error.contains(why), "{error}");
        }
    }

    fn judge(policy: Policy) -> Judge {
        let mut teams = crate::agents::teams::Teams::default();
        teams.managers.insert(
            "manager".into(),
            crate::agents::teams::Team {
                members: vec!["member".into()],
                briefed: true,
                ..Default::default()
            },
        );
        teams
            .managers
            .insert("lone-manager".into(), crate::agents::teams::Team::default());
        // A running manager's exited member.
        teams.managers.insert(
            "running".into(),
            crate::agents::teams::Team {
                members: vec!["led".into(), "sub".into(), "empty-sub".into()],
                briefed: true,
                ..Default::default()
            },
        );
        // Nested teams: sub-managers in the running manager's team.
        teams.managers.insert(
            "sub".into(),
            crate::agents::teams::Team {
                members: vec!["deep".into()],
                ..Default::default()
            },
        );
        teams
            .managers
            .insert("empty-sub".into(), crate::agents::teams::Team::default());
        // Several managers: one stopped, one running.
        teams.managers.insert(
            "stopped".into(),
            crate::agents::teams::Team {
                members: vec!["shared".into(), "only-stopped".into()],
                ..Default::default()
            },
        );
        teams
            .managers
            .get_mut("running")
            .unwrap()
            .members
            .push("shared".into());
        Judge {
            policy: Arc::new(policy),
            enabled: true,
            ephemeral: Arc::new(crate::agents::kept::Kept::from([
                "fleeting".to_owned(),
                "fleeting-process".to_owned(),
                "fleeting-member".to_owned(),
            ])),
            kept: Ok(Arc::new(crate::agents::kept::Kept::from([
                "kept".to_owned(),
                "kept-process".to_owned(),
            ]))),
            teams: Ok(Arc::new(teams)),
            groups: Ok(Arc::new(crate::agents::group_members::Groups {
                members: vec![crate::agents::group_members::Membership {
                    group: "g".into(),
                    no: 1,
                    keeper: None,
                    place: vendetta_protocol::rpc::groups::Place::Own {},
                    conversation: "grouped".into(),
                    process: "grouped-process".into(),
                    stopped: None,
                }],
            })),
            declared: Ok(Default::default()),
            schedules: Ok(vec![(
                "daily".into(),
                "fixture".into(),
                "remembered".into(),
            )]),
            requested: Ok(HashSet::from(["blocked".to_owned()])),
            waited_for: Ok(HashSet::from(["written-to".to_owned()])),
            master: Some(vendetta_protocol::CHATS.into()),
            live: HashSet::from(["running".to_owned()]),
        }
    }

    fn candidate<'a>(
        conversation: &'a str,
        project: &'a str,
        session_id: &'a str,
    ) -> Candidate<'a> {
        Candidate {
            conversation,
            process: "process",
            provider: "fixture",
            session_id,
            project,
            cwd: "/work",
            since_ms: 1_000,
            activity: Activity::Stopped,
        }
    }

    /// The Master's folder, as a candidate's cwd.
    fn master_cwd() -> &'static str {
        Box::leak(
            vendetta_protocol_rt::master_directory()
                .to_string_lossy()
                .into_owned()
                .into_boxed_str(),
        )
    }

    #[test]
    fn verdicts_spare_every_exclusion_and_date_the_rest() {
        let policy = Settings {
            enabled: true,
            after: "1h".into(),
            projects: vec!["^work".into(), "^coach".into()],
            skip_projects: vec!["^coach$".into()],
            ephemeral_after: "30m".into(),
        }
        .policy()
        .unwrap();
        let judge = judge(policy);
        let at = |candidate: Candidate| judge.verdict(&candidate);
        assert_eq!(at(candidate("plain", "work", "s1")), Ok(1_000 + HOUR_MS));
        assert_eq!(at(candidate("member", "work", "s1")), Ok(1_000 + HOUR_MS));
        assert_eq!(
            at(candidate("lone-manager", "work", "s1")),
            Ok(1_000 + HOUR_MS)
        );
        assert_eq!(
            at(candidate("plain", "coach-old", "s1")),
            Ok(1_000 + HOUR_MS)
        );
        assert_eq!(at(candidate("kept", "work", "s1")), Err(Reason::Kept));
        assert_eq!(
            at(candidate("written-to", "work", "s1")),
            Err(Reason::Active)
        );
        assert_eq!(at(candidate("grouped", "work", "s1")), Err(Reason::Member));
        let mut by_process = candidate("unnamed", "work", "");
        by_process.process = "grouped-process";
        assert_eq!(at(by_process), Err(Reason::Member));
        let mut by_process = candidate("unnamed", "work", "");
        by_process.process = "kept-process";
        assert_eq!(at(by_process), Err(Reason::Kept));
        assert_eq!(at(candidate("running", "work", "s1")), Err(Reason::Live));
        assert_eq!(
            at(candidate("blocked", "work", "s1")),
            Err(Reason::Requested)
        );
        let mut master = candidate("plain", vendetta_protocol::CHATS, "s1");
        master.cwd = master_cwd();
        assert_eq!(at(master), Err(Reason::Master));
        // A chat beside the Master in Chats is an ordinary conversation.
        assert_ne!(
            at(candidate("plain", vendetta_protocol::CHATS, "s1")),
            Err(Reason::Master)
        );
        assert_eq!(at(candidate("manager", "work", "s1")), Err(Reason::Manager));
        // A member stays while its manager runs; one whose manager stopped goes.
        assert_eq!(at(candidate("led", "work", "s1")), Err(Reason::Team));
        let mut by_process = candidate("unnamed-led", "work", "");
        by_process.process = "led";
        assert_eq!(at(by_process), Err(Reason::Team));
        // At every level: a sub-manager with members stays, one with none
        // stays while its manager runs, and a member of a stopped
        // sub-manager goes.
        assert_eq!(at(candidate("sub", "work", "s1")), Err(Reason::Manager));
        assert_eq!(at(candidate("empty-sub", "work", "s1")), Err(Reason::Team));
        assert_eq!(at(candidate("deep", "work", "s1")), Ok(1_000 + HOUR_MS));
        // A member waits for any of its managers that runs.
        assert_eq!(at(candidate("shared", "work", "s1")), Err(Reason::Team));
        assert_eq!(
            at(candidate("only-stopped", "work", "s1")),
            Ok(1_000 + HOUR_MS)
        );
        assert_eq!(
            at(candidate("plain", "work", "remembered")),
            Err(Reason::Schedule("daily".into()))
        );
        let mut other_provider = candidate("plain", "work", "remembered");
        other_provider.provider = "claude";
        assert!(at(other_provider).is_ok());
        assert_eq!(
            at(candidate("plain", "coach", "s1")),
            Err(Reason::Skipped("^coach$".into()))
        );
        assert_eq!(
            at(candidate("plain", "home", "s1")),
            Err(Reason::NotIncluded)
        );
        assert!(matches!(
            at(candidate("", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
    }

    #[test]
    fn ephemeral_conversations_go_once_idle_enabled_or_not() {
        let policy = Settings {
            enabled: true,
            after: "1h".into(),
            projects: vec!["^work".into()],
            skip_projects: Vec::new(),
            ephemeral_after: "30m".into(),
        }
        .policy()
        .unwrap();
        let mut judge = judge(policy);
        let live = |conversation, activity| {
            let mut candidate = candidate(conversation, "home", "s1");
            candidate.activity = activity;
            candidate
        };
        let idle = 1_000 + 30 * MINUTE_MS;
        for enabled in [true, false] {
            judge.enabled = enabled;
            // Stopped or idle, in any project, ephemeral ones go once idle long enough.
            assert_eq!(
                judge.verdict(&candidate("fleeting", "home", "s1")),
                Ok(idle)
            );
            assert_eq!(judge.verdict(&live("fleeting", Activity::Idle)), Ok(idle));
            let mut by_process = live("unnamed", Activity::Idle);
            by_process.process = "fleeting-process";
            assert_eq!(judge.verdict(&by_process), Ok(idle));
            assert_eq!(
                judge.verdict(&live("fleeting", Activity::Busy)),
                Err(Reason::Active)
            );
            // Other live agents never go.
            assert_eq!(
                judge.verdict(&live("plain", Activity::Idle)),
                Err(Reason::Live)
            );
            // Exclusions stand: the Master, a manager with members, a
            // member while its manager runs.
            let mut master = live("fleeting", Activity::Idle);
            master.project = vendetta_protocol::CHATS;
            master.cwd = master_cwd();
            assert_eq!(judge.verdict(&master), Err(Reason::Master));
            let mut member = live("fleeting-member", Activity::Idle);
            member.process = "led";
            assert_eq!(judge.verdict(&member), Err(Reason::Team));
            let mut schedule = live("fleeting", Activity::Idle);
            schedule.session_id = "remembered";
            assert_eq!(
                judge.verdict(&schedule),
                Err(Reason::Schedule("daily".into()))
            );
        }
        // An ephemeral conversation also due by `after` goes at the earlier.
        judge.enabled = true;
        let short = Settings {
            enabled: true,
            after: "10m".into(),
            projects: Vec::new(),
            skip_projects: Vec::new(),
            ephemeral_after: "30m".into(),
        };
        judge.policy = Arc::new(short.policy().unwrap());
        assert_eq!(
            judge.verdict(&candidate("fleeting", "home", "s1")),
            Ok(1_000 + 10 * MINUTE_MS)
        );
        // Off, others stay.
        judge.enabled = false;
        assert_eq!(
            judge.verdict(&candidate("plain", "home", "s1")),
            Err(Reason::Off)
        );
    }

    #[test]
    fn live_activity_reads_state_questions_and_prompts() {
        let prompts = HashMap::from([
            ("waits".to_owned(), (5_000, true)),
            ("prompted".to_owned(), (9_000, false)),
        ]);
        let agent = |key: &str, state: &str, question: bool| {
            json!({"conversation_key": key, "state": state, "question_pending": question,
                "updated_ms": 2_000})
        };
        assert_eq!(
            live_activity(&agent("plain", "idle", false), &prompts),
            (Activity::Idle, 2_000)
        );
        assert_eq!(
            live_activity(&agent("prompted", "idle", false), &prompts),
            (Activity::Idle, 9_000)
        );
        for busy in [
            agent("waits", "idle", false),
            agent("plain", "running", false),
            agent("plain", "input", false),
            agent("plain", "approval", false),
            agent("plain", "unknown", false),
            agent("plain", "idle", true),
        ] {
            assert_eq!(live_activity(&busy, &prompts).0, Activity::Busy, "{busy}");
        }
    }

    #[test]
    fn ephemeral_after_is_bounded() {
        for (after, ok) in [("1m", true), ("6d", true), ("0m", false), ("7d", false)] {
            let settings = Settings {
                ephemeral_after: after.into(),
                ..Settings::default()
            };
            assert_eq!(validate(&settings).is_ok(), ok, "{after}");
        }
        assert_eq!(
            Settings::default().policy().unwrap().ephemeral_ms,
            30 * MINUTE_MS
        );
    }

    #[test]
    fn anything_unreadable_spares_everything() {
        let policy = Settings::default().policy().unwrap();
        let mut unreadable = judge(policy);
        unreadable.kept = Err("Kept conversations: damaged".into());
        assert!(matches!(
            unreadable.verdict(&candidate("plain", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
        let mut unreadable = judge(Settings::default().policy().unwrap());
        unreadable.schedules = Err("Schedules: damaged".into());
        assert!(matches!(
            unreadable.verdict(&candidate("plain", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
        let mut unreadable = judge(Settings::default().policy().unwrap());
        unreadable.requested = Err("Deletion requests: damaged".into());
        assert!(matches!(
            unreadable.verdict(&candidate("plain", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
        let mut unreadable = judge(Settings::default().policy().unwrap());
        unreadable.groups = Err("Group members: damaged".into());
        assert!(matches!(
            unreadable.verdict(&candidate("plain", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
        let mut unreadable = judge(Settings::default().policy().unwrap());
        unreadable.teams = Err("Teams: damaged".into());
        assert!(matches!(
            unreadable.verdict(&candidate("plain", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
    }

    #[test]
    fn a_log_that_never_opens_holds_no_chat_and_one_not_open_yet_every() {
        use crate::agents::message_log::{self, inbox};
        let instance = vendetta_instance::Instance::new("waited-for");
        let _entered = instance.enter();
        assert_eq!(waited_for(), Ok(HashSet::new()), "none is kept here");
        message_log::begin();
        assert!(waited_for().is_err());
        inbox::closed(&inbox::Error::Damaged);
        assert_eq!(waited_for(), Ok(HashSet::new()));
    }
}
