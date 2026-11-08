//! Auto-delete: the worker deletes stopped conversations from Muxscope once
//! they have been stopped longer than `[auto_delete] after`, through the same
//! path as a confirmed manual deletion: the history entry, its app chat,
//! Telegram topic, and Discord channel. Conversation files stay. Kept
//! conversations, live ones, those a schedule remembers, the Master, and a
//! manager with members never go; nor does anything while any of that cannot
//! be read.
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

const MINUTE_MS: i64 = 60 * 1000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
/// The shortest `after`.
const MIN_AFTER_MS: i64 = MINUTE_MS;
/// The longest `after`: the history keeps a stopped conversation seven days
/// from its last activity, and a pass can delete only what it still lists.
const MAX_AFTER_MS: i64 = 6 * DAY_MS;
/// The most conversations one pass deletes; the next pass takes the rest.
const PER_PASS: usize = 16;
/// The first pass after the worker starts, then one every `INTERVAL`.
const FIRST_PASS: Duration = Duration::from_secs(20);
const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// How long after the configuration changes a pass runs.
const SETTLE: Duration = Duration::from_secs(5);

/// `[auto_delete]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    /// How long a conversation stays after it stopped, as `72h`, `3d`, or `1d12h`.
    pub after: String,
    /// Regexes over project names; empty means every project.
    pub projects: Vec<String>,
    /// Regexes over project names; a match is never auto-deleted.
    pub skip_projects: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            after: "72h".into(),
            projects: Vec::new(),
            skip_projects: Vec::new(),
        }
    }
}

/// The checked settings.
#[derive(Debug)]
pub(crate) struct Policy {
    pub after: String,
    pub after_ms: i64,
    projects: Vec<Regex>,
    skip: Vec<Regex>,
}

impl Settings {
    pub(crate) fn policy(&self) -> Result<Policy> {
        let after_ms = duration_ms(&self.after).context("auto_delete.after")?;
        ensure!(
            (MIN_AFTER_MS..=MAX_AFTER_MS).contains(&after_ms),
            "auto_delete.after must be from 1m to 6d: the history keeps a stopped conversation seven days"
        );
        let compile = |name: &str, patterns: &[String]| {
            patterns
                .iter()
                .enumerate()
                .map(|(index, pattern)| {
                    ensure!(
                        !pattern.is_empty(),
                        "auto_delete.{name}[{index}] is empty; it would match every project"
                    );
                    Regex::new(pattern).with_context(|| {
                        format!("auto_delete.{name}[{index}] {pattern:?} is not a valid regex")
                    })
                })
                .collect::<Result<Vec<_>>>()
        };
        Ok(Policy {
            after: self.after.trim().to_owned(),
            after_ms,
            projects: compile("projects", &self.projects)?,
            skip: compile("skip_projects", &self.skip_projects)?,
        })
    }
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    settings.policy().map(drop)
}

/// A duration of days, hours, and minutes, largest first, each at most
/// once: `72h`, `3d`, `90m`, `1d12h`.
pub(crate) fn duration_ms(text: &str) -> Result<i64> {
    let invalid = || format!("Invalid duration {text:?}; use a form like 72h, 3d, 90m, or 1d12h");
    let mut total = 0i64;
    let mut number = String::new();
    let mut last = 0;
    for character in text.trim().chars() {
        if character.is_ascii_digit() {
            number.push(character);
            continue;
        }
        let (rank, unit) = match character {
            'd' => (3, DAY_MS),
            'h' => (2, HOUR_MS),
            'm' => (1, MINUTE_MS),
            _ => bail!(invalid()),
        };
        ensure!(
            !number.is_empty() && number.len() <= 6 && (last == 0 || rank < last),
            invalid()
        );
        last = rank;
        total += number
            .parse::<i64>()
            .map_err(|_| anyhow::anyhow!(invalid()))?
            * unit;
        number.clear();
    }
    ensure!(number.is_empty() && last != 0, invalid());
    Ok(total)
}

impl Policy {
    /// Why a project is left alone, if it is.
    fn excludes(&self, project: &str) -> Option<Reason> {
        if let Some(skip) = self.skip.iter().find(|skip| skip.is_match(project)) {
            return Some(Reason::Skipped(skip.as_str().to_owned()));
        }
        (!self.projects.is_empty() && !self.projects.iter().any(|only| only.is_match(project)))
            .then_some(Reason::NotIncluded)
    }
}

type Stamp = Option<(SystemTime, u64)>;

/// The configuration file and when it last changed, as far as it tells.
pub(crate) fn stamp() -> Result<(Option<PathBuf>, Stamp), String> {
    let path = crate::config::path(crate::master_start::config_path().map(ToOwned::to_owned))
        .map_err(|error| format!("{error:#}"))?;
    let stamp = path.as_ref().and_then(|path| {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    });
    Ok((path, stamp))
}

/// The policy the configuration sets now: `None` while auto-delete is off,
/// an error when the configuration cannot be read.
pub(crate) fn current() -> Result<Option<Arc<Policy>>, String> {
    configured().map(|(enabled, policy)| enabled.then_some(policy))
}

/// Whether auto-delete is on, and the policy the configuration sets, on or
/// off; an error when the configuration cannot be read. Reread when the file
/// changes.
pub(crate) fn configured() -> Result<(bool, Arc<Policy>), String> {
    type Cache = Option<(Option<PathBuf>, Stamp, Result<(bool, Arc<Policy>), String>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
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
    let policy = crate::config::Config::load(path.clone())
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
pub(crate) enum Reason {
    /// The owner keeps it.
    Kept,
    /// Its project's `muxscope.toml` declares it.
    Declared,
    /// Its conversation runs again.
    Live,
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
}

impl Reason {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Declared => "declared",
            Self::Live => "live",
            Self::Master => "master",
            Self::Manager => "manager",
            Self::Team => "team",
            Self::Schedule(_) => "schedule",
            Self::NotIncluded => "not_included",
            Self::Skipped(_) => "skipped",
            Self::Requested => "requested",
            Self::Unreadable(_) => "unreadable",
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            Self::Kept => "Kept".into(),
            Self::Declared => "Its project's muxscope.toml declares it".into(),
            Self::Live => "Its conversation is running again".into(),
            Self::Master => "The Master".into(),
            Self::Manager => "It manages a team that still has members".into(),
            Self::Team => "Its manager is running".into(),
            Self::Schedule(id) => format!("Schedule {id} reuses or targets it"),
            Self::NotIncluded => "Its project matches none of auto_delete.projects".into(),
            Self::Skipped(pattern) => format!("Its project matches skip_projects {pattern:?}"),
            Self::Requested => {
                "A deletion was requested before and did not finish; it is not retried".into()
            }
            Self::Unreadable(why) => format!("Auto-delete cannot check it: {why}"),
        }
    }
}

/// What auto-delete judges one history entry by.
pub(crate) struct Candidate<'a> {
    pub conversation: &'a str,
    pub process: &'a str,
    pub provider: &'a str,
    pub session_id: &'a str,
    pub project: &'a str,
    /// Its last recorded activity: when it stopped.
    pub stopped_ms: i64,
}

impl<'a> Candidate<'a> {
    pub(crate) fn of(
        entry: &'a crate::history::Entry,
        conversation: &'a str,
        process: &'a str,
    ) -> Self {
        Self {
            conversation,
            process,
            provider: &entry.provider,
            session_id: &entry.session_id,
            project: &entry.project,
            stopped_ms: entry.updated_ms,
        }
    }
}

/// Everything a verdict needs, read once for a listing or a pass.
pub(crate) struct Judge {
    pub policy: Arc<Policy>,
    kept: Result<Arc<crate::kept::Kept>, String>,
    declared: Result<crate::project_file::Store, String>,
    teams: Result<Arc<crate::teams::Teams>, String>,
    /// Each schedule's id, provider, and the session it reuses or targets.
    schedules: Result<Vec<(String, String, String)>, String>,
    /// The conversations with a deletion request in the lifecycle journal.
    requested: Result<HashSet<String>, String>,
    master: Option<String>,
    /// The conversations running now.
    live: HashSet<String>,
}

impl Judge {
    /// The judge for the current configuration, or `None` while auto-delete
    /// is off; an error when the configuration cannot be read.
    pub(crate) fn now(master: Option<&str>, live: HashSet<String>) -> Result<Option<Self>, String> {
        Ok(current()?.map(|policy| Self::with(policy, master, live)))
    }

    /// The judge for `policy`, enabled or not.
    fn with(policy: Arc<Policy>, master: Option<&str>, live: HashSet<String>) -> Self {
        let schedules = crate::scheduling::records()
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
            kept: crate::kept::checked().map_err(|error| format!("Kept conversations: {error}")),
            declared: crate::project_file::store()
                .map_err(|error| format!("Declared agents: {error:#}")),
            teams: crate::teams::checked().map_err(|error| format!("Teams: {error}")),
            schedules,
            requested: crate::lifecycle::list(&crate::lifecycle::directory())
                .map(|requests| {
                    requests
                        .into_iter()
                        .map(|request| request.conversation_key)
                        .collect()
                })
                .map_err(|error| format!("Deletion requests: {error:#}")),
            master: master.map(str::to_owned),
            live,
        }
    }

    /// When auto-delete deletes a stopped conversation, or why it never will.
    pub(crate) fn verdict(&self, candidate: &Candidate) -> Result<i64, Reason> {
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
        if self.live.contains(candidate.conversation) {
            return Err(Reason::Live);
        }
        if requested.contains(candidate.conversation) {
            return Err(Reason::Requested);
        }
        if crate::kept::is_kept(kept, candidate.conversation, candidate.process) {
            return Err(Reason::Kept);
        }
        let declared = self
            .declared
            .as_ref()
            .map_err(|why| Reason::Unreadable(why.clone()))?;
        if declared.agents.iter().any(|agent| {
            agent.active()
                && (agent.names(candidate.conversation)
                    || (!candidate.process.is_empty() && agent.names(candidate.process)))
        }) {
            return Err(Reason::Declared);
        }
        if self.master.as_deref() == Some(candidate.project) {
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
            .filter_map(|key| teams.manager_of(key))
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
        if let Some(reason) = self.policy.excludes(candidate.project) {
            return Err(reason);
        }
        Ok(candidate.stopped_ms.saturating_add(self.policy.after_ms))
    }
}

/// Sets `deletes_ms` on each exited `list_history` entry auto-delete will
/// delete; takes it off the rest.
pub(crate) fn mark(entries: &mut [Value], master: Option<&str>) {
    for entry in entries.iter_mut() {
        if let Some(fields) = entry.as_object_mut() {
            fields.remove("deletes_ms");
        }
    }
    let live = entries
        .iter()
        .filter(|entry| entry["exited"] != true)
        .filter_map(|entry| entry["conversation_key"].as_str())
        .map(str::to_owned)
        .collect();
    let Ok(Some(judge)) = Judge::now(master, live) else {
        return;
    };
    for entry in entries.iter_mut().filter(|entry| entry["exited"] == true) {
        let text = |name: &str| entry[name].as_str().unwrap_or_default().to_owned();
        let (conversation, process, provider, session_id, project) = (
            text("conversation_key"),
            text("process_key"),
            text("provider"),
            text("session_id"),
            text("project"),
        );
        let Some(stopped_ms) = entry["updated_ms"].as_i64() else {
            continue;
        };
        if let Ok(at) = judge.verdict(&Candidate {
            conversation: &conversation,
            process: &process,
            provider: &provider,
            session_id: &session_id,
            project: &project,
            stopped_ms,
        }) {
            entry["deletes_ms"] = json!(at);
        }
    }
}

/// What the next pass would do: the stopped conversations it deletes, and
/// why each other one stays. While auto-delete is off, what it would do
/// once enabled, with `enabled: false`.
pub(crate) fn plan(
    entries: &[crate::history::Entry],
    master: Option<&str>,
    now_ms: i64,
) -> Result<Value> {
    let keys = |entry: &crate::history::Entry| {
        (
            crate::lifecycle::conversation(entry),
            crate::mcp_control::process_key(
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
        Ok((enabled, policy)) => (enabled, Judge::with(policy, master, live)),
        Err(error) => {
            return Ok(json!({"enabled": false, "error": error, "delete": [], "stay": []}));
        }
    };
    let mut delete = Vec::new();
    let mut stay = Vec::new();
    for entry in entries.iter().filter(|entry| entry.exited) {
        let (conversation, process) = keys(entry);
        let mut shown = json!({
            "conversation_key": conversation,
            "title": if master == Some(entry.project.as_str()) { "Master".into() } else { entry.shown_title() },
            "project": entry.project,
            "provider": entry.provider,
            "stopped_ms": entry.updated_ms,
        });
        match judge.verdict(&Candidate::of(entry, &conversation, &process)) {
            Ok(at) if at <= now_ms && delete.len() < PER_PASS => {
                shown["deletes_ms"] = json!(at);
                delete.push(shown);
            }
            Ok(at) => {
                shown["deletes_ms"] = json!(at);
                shown["reason"] = json!(if at <= now_ms { "next_pass" } else { "recent" });
                shown["detail"] = json!(if at <= now_ms {
                    format!("Due; a pass deletes at most {PER_PASS}")
                } else {
                    format!("Stopped less than {} ago", judge.policy.after)
                });
                stay.push(shown);
            }
            Err(reason) => {
                shown["reason"] = json!(reason.code());
                shown["detail"] = json!(reason.detail());
                stay.push(shown);
            }
        }
    }
    Ok(json!({
        "enabled": enabled,
        "after": judge.policy.after,
        "delete": delete,
        "stay": stay,
    }))
}

/// One pass: deletes up to `PER_PASS` due conversations, each judged again
/// from fresh state right before it goes. Returns the conversation keys it
/// deleted.
pub(crate) fn pass(
    control: &mut crate::mcp_control::Control,
    heartbeat: &muxscope_protocol::Heartbeat,
) -> Result<Vec<String>> {
    let mut deleted = Vec::new();
    let mut failed: HashSet<String> = HashSet::new();
    while deleted.len() < PER_PASS {
        heartbeat.beat();
        let (entries, master, server) = control.auto_delete_view()?;
        let live = entries
            .iter()
            .filter(|entry| !entry.exited)
            .map(crate::lifecycle::conversation)
            .collect();
        let Some(judge) = Judge::now(master, live).map_err(anyhow::Error::msg)? else {
            break;
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let due = entries
            .into_iter()
            .filter(|entry| entry.exited)
            .find(|entry| {
                let conversation = crate::lifecycle::conversation(entry);
                let process = crate::mcp_control::process_key(
                    &entry.boot,
                    &entry.provider,
                    entry.pid,
                    &entry.process_start,
                );
                !failed.contains(&conversation)
                    && judge
                        .verdict(&Candidate::of(entry, &conversation, &process))
                        .is_ok_and(|at| at <= now_ms)
            });
        let Some(entry) = due else {
            break;
        };
        let conversation = crate::lifecycle::conversation(&entry);
        let result = crate::deletion::Deletion::exited(&server, entry).and_then(|plan| {
            crate::deletion::Deletion::carry_out(&plan, control.hosts(), std::process::id())
        });
        match result {
            Ok(()) => {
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

/// Runs a pass soon after the worker starts, soon after `[auto_delete]`
/// changes, and every ten minutes, on its own watched thread.
pub(crate) fn start(tmux_socket: PathBuf) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("auto-delete".into())
        .spawn(move || {
            let heartbeat =
                muxscope_protocol::Heartbeat::new("Auto-delete", Duration::from_secs(120));
            let mut control: Option<crate::mcp_control::Control> = None;
            let mut next = Instant::now() + FIRST_PASS;
            let mut seen = stamp().ok();
            loop {
                heartbeat.beat();
                let now = stamp().ok();
                if now != seen {
                    seen = now;
                    next = next.min(Instant::now() + SETTLE);
                }
                if Instant::now() < next {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                next = Instant::now() + INTERVAL;
                if !matches!(current(), Ok(Some(_))) {
                    continue;
                }
                if control.is_none() {
                    control = crate::host::open(Some(tmux_socket.clone()))
                        .ok()
                        .map(|host| crate::mcp_control::Control::new(host).local_only());
                }
                let Some(control) = control.as_mut() else {
                    continue;
                };
                if let Err(error) = pass(control, &heartbeat) {
                    eprintln!("Auto-delete: pass stopped: {error:#}");
                }
            }
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let config = crate::config::Config::load(Some(file.path().into())).unwrap();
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
                crate::config::Config::load(Some(file.path().into()))
                    .err()
                    .unwrap()
            );
            assert!(error.contains(why), "{error}");
        }
    }

    fn judge(policy: Policy) -> Judge {
        let mut teams = crate::teams::Teams::default();
        teams.managers.insert(
            "manager".into(),
            crate::teams::Team {
                members: vec!["member".into()],
                briefed: true,
                ..Default::default()
            },
        );
        teams
            .managers
            .insert("lone-manager".into(), crate::teams::Team::default());
        // A running manager's exited member.
        teams.managers.insert(
            "running".into(),
            crate::teams::Team {
                members: vec!["led".into(), "sub".into(), "empty-sub".into()],
                briefed: true,
                ..Default::default()
            },
        );
        // Nested teams: sub-managers in the running manager's team.
        teams.managers.insert(
            "sub".into(),
            crate::teams::Team {
                members: vec!["deep".into()],
                ..Default::default()
            },
        );
        teams
            .managers
            .insert("empty-sub".into(), crate::teams::Team::default());
        Judge {
            policy: Arc::new(policy),
            kept: Ok(Arc::new(crate::kept::Kept::from([
                "kept".to_owned(),
                "kept-process".to_owned(),
            ]))),
            teams: Ok(Arc::new(teams)),
            declared: Ok(crate::project_file::Store::default()),
            schedules: Ok(vec![("daily".into(), "omp".into(), "remembered".into())]),
            requested: Ok(HashSet::from(["blocked".to_owned()])),
            master: Some("master".into()),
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
            provider: "omp",
            session_id,
            project,
            stopped_ms: 1_000,
        }
    }

    #[test]
    fn verdicts_spare_every_exclusion_and_date_the_rest() {
        let policy = Settings {
            enabled: true,
            after: "1h".into(),
            projects: vec!["^work".into(), "^coach".into()],
            skip_projects: vec!["^coach$".into()],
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
        let mut by_process = candidate("unnamed", "work", "");
        by_process.process = "kept-process";
        assert_eq!(at(by_process), Err(Reason::Kept));
        assert_eq!(at(candidate("running", "work", "s1")), Err(Reason::Live));
        assert_eq!(
            at(candidate("blocked", "work", "s1")),
            Err(Reason::Requested)
        );
        assert_eq!(at(candidate("plain", "master", "s1")), Err(Reason::Master));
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
        unreadable.teams = Err("Teams: damaged".into());
        assert!(matches!(
            unreadable.verdict(&candidate("plain", "work", "s1")),
            Err(Reason::Unreadable(_))
        ));
    }
}
