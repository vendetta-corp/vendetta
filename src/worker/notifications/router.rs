//! Alert routing, message and HUD formatting, transcript reply lookup,
//! sandbox alert budgets, and activity feed entries.

use super::EXPIRY;
use super::transitions::{Awaiting, Observed};
use crate::control::server::Server;
use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_agents::agents::history::Activity;
#[cfg(test)]
use vendetta_agents::agents::history::Entry;
use vendetta_agents::agents::message_log::turns;
use vendetta_agents::agents::relay::{self, Relay};
use vendetta_base::settings::notifications::{Settings, visible};
pub(super) struct Message {
    pub(super) title: String,
    pub(super) body: String,
    /// The conversation's app link hash; the key itself never leaves the sandbox.
    pub(super) chat: Option<String>,
}

impl Message {
    #[cfg(test)]
    pub(super) fn from_entry(
        entry: &Entry,
        master: Option<&str>,
        settings: &Settings,
    ) -> Option<Self> {
        let key = vendetta_protocol::conversation_key(
            &entry.boot,
            &entry.provider,
            entry.pid,
            &entry.process_start,
            &entry.session_id,
        );
        let reply = (settings.include_reply && entry.activity == Some(Activity::Completed))
            .then(|| {
                let hint = (!entry.session_file.is_empty()).then(|| Path::new(&entry.session_file));
                latest_reply(&entry.provider, &entry.session_id, hint)
            })
            .flatten();
        Self::from_parts(
            &entry.provider,
            entry.activity?,
            &entry.title,
            &key,
            reply.as_deref(),
            vendetta_agents::agents::master_start::is_master(master, &entry.project, &entry.cwd),
            settings,
        )
    }

    pub(super) fn from_parts(
        provider: &str,
        activity: Activity,
        title: &str,
        key: &str,
        reply: Option<&str>,
        master: bool,
        settings: &Settings,
    ) -> Option<Self> {
        let provider = provider_label(provider)?;
        let event = event_label(activity)?;
        // Master is a role, not private text, and its terminal title is often a
        // stale task name: name it, never its title.
        let name = if master {
            Some("Master".to_owned())
        } else if settings.include_title {
            Some(display_title(title)).filter(|name| !name.is_empty())
        } else {
            None
        };
        // The agent is the heading; a finished turn needs no more than its name.
        let heading = match (&name, activity) {
            (Some(name), Activity::Completed) => name.clone(),
            (Some(name), _) => format!("{name} · {event}"),
            (None, _) => format!("Vendetta · {provider} {event}"),
        };
        let mut body = reply
            .filter(|_| matches!(activity, Activity::Completed | Activity::Limited))
            .unwrap_or_default()
            .to_owned();
        if body.trim().is_empty() {
            body.clear();
            body.push_str("Open Vendetta to view the session.");
        }
        if !settings.label.is_empty() {
            body.push('\n');
            body.push_str(settings.label.trim());
        }
        Some(Self {
            title: heading,
            body,
            chat: Some(opens(key)),
        })
    }
}

impl Message {
    /// What plugins that deliver alerts, such as ntfy, send: private by
    /// default as `[notifications]` says, and until when it is worth sending.
    pub(super) fn push(&self, deadline: Instant) -> vendetta_protocol::rpc::plugins::Push {
        let expires_ms = chrono::Utc::now().timestamp_millis()
            + i64::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
            )
            .unwrap_or(i64::MAX / 2);
        vendetta_protocol::rpc::plugins::Push {
            title: self.title.clone(),
            body: self.body.clone(),
            chat: self.chat.clone(),
            expires_ms,
            test: false,
        }
    }
}

fn provider_label(provider: &str) -> Option<&'static str> {
    let harness = vendetta_base::harnesses::get(provider)?;
    harness
        .capabilities
        .launchable
        .then_some(harness.declaration.name.as_str())
}

fn event_label(activity: Activity) -> Option<&'static str> {
    Some(match activity {
        Activity::Input => "needs input",
        Activity::Approval => "needs approval",
        Activity::Completed => "finished",
        Activity::Error => "reported an error",
        Activity::Limited => "hit its usage limit",
        _ => return None,
    })
}

/// A terminal title without the provider status glyphs that lead it, such as ✳.
fn display_title(title: &str) -> String {
    let name: String = title
        .chars()
        .filter(|character| visible(*character))
        .skip_while(|character| !character.is_alphanumeric())
        .take(120)
        .collect();
    name.trim().to_owned()
}

/// Characters of a final reply an alert shows; phones and lock screens show less.
pub(super) const REPLY_CHARS: usize = 400;
/// How long an alert waits for its reply's text; past it, it goes without.
const REPLY_WAIT: Duration = Duration::from_secs(2);
/// How long a sandbox agent's reply is read through its link, at most.
const SANDBOX_REPLY_WAIT: Duration = Duration::from_secs(4);

/// A conversation's newest final reply, when its exact transcript ends with
/// one written in the last few minutes.
#[cfg(test)]
pub(super) fn last_reply(provider: &str, session_id: &str, hint: Option<&Path>) -> Option<String> {
    last_final(provider, session_id, hint, i64::MAX, None, None).map(|(text, _)| text)
}

/// [`last_reply`] with its reference anchor, over all its text.
/// The turn ending at `ended_ms`: for agy, prompts written about then or after
/// are the next turn's (agy runs its turn's end as it starts the prompts queued
/// behind it), not what the turn ended with. So they are for any harness whose
/// next turn began, at `next_ms`, and all written since is that turn's.
pub(super) fn last_final(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    ended_ms: i64,
    started_ms: Option<i64>,
    next_ms: Option<i64>,
) -> Option<(String, String)> {
    if session_id.is_empty() {
        return None;
    }
    // This loop waits on no harness: its own thread reads, for at most a while.
    let skip_queued = provider == "agy" || next_ms.is_some();
    let (provider, session_id, hint) = (
        provider.to_owned(),
        session_id.to_owned(),
        hint.map(Path::to_path_buf),
    );
    let entries = vendetta_agents::agents::harness_link::within(REPLY_WAIT, move || {
        vendetta_agents::agents::transcripts::history(
            &provider,
            &session_id,
            hint.as_deref(),
            NEXT_PROMPTS + 1,
            false,
        )
    })?
    .ok()??;
    let shape: Vec<(bool, i64)> = entries
        .iter()
        .map(|entry| (entry.owner, entry.ts_ms))
        .take_while(|(_, ts_ms)| next_ms.is_none_or(|next| *ts_ms < next))
        .collect();
    let last = &entries[turn_reply(&shape, ended_ms, started_ms, skip_queued)?];
    if chrono::Utc::now().timestamp_millis() - last.ts_ms > 5 * 60 * 1000 {
        return None;
    }
    let anchor = last
        .anchor
        .clone()
        .unwrap_or_else(|| vendetta_protocol::reference::reply_anchor(&last.text));
    Some((last.text.clone(), anchor))
}

/// How many prompts written as a turn ended its reply is looked for behind.
const NEXT_PROMPTS: usize = 3;
/// How long before a turn's end a prompt may be written and still be the
/// next turn's: transcripts time records to the second, and agy writes the
/// next prompt as it runs the turn's end.
const NEXT_PROMPT_SLACK_MS: i64 = 2_000;

/// Which of `entries` (whether the owner wrote it, and when, oldest first)
/// a turn ending at `ended_ms` ended with: the newest, or for `skip_queued`
/// (`agy`, which writes queued prompts as its turn ends, or a turn the next
/// followed) the newest before
/// those prompts when it belongs to this turn (`started_ms`, when known);
/// none when a prompt came before it.
pub(super) fn turn_reply(
    entries: &[(bool, i64)],
    ended_ms: i64,
    started_ms: Option<i64>,
    skip_queued: bool,
) -> Option<usize> {
    if !skip_queued || ended_ms == i64::MAX {
        return entries
            .last()
            .is_some_and(|&(owner, _)| !owner)
            .then(|| entries.len() - 1);
    }
    let next = ended_ms.saturating_sub(NEXT_PROMPT_SLACK_MS);
    let index = entries
        .iter()
        .rposition(|&(owner, ts_ms)| !(owner && ts_ms >= next))?;
    let &(owner, reply_ts) = &entries[index];
    if owner {
        return None;
    }
    if index + 1 < entries.len() {
        // agy's transcript times are whole seconds; floor `started_ms` to the
        // second so a reply in the same second stays while an earlier turn's
        // reply is rejected.
        if started_ms.is_some_and(|start| reply_ts < start - start.rem_euclid(1_000)) {
            return None;
        }
        if entries[index + 1..]
            .iter()
            .any(|&(_, prompt_ts)| prompt_ts < reply_ts)
        {
            return None;
        }
    }
    Some(index)
}

/// The start of a conversation's newest final reply as one plain paragraph.
#[cfg(test)]
pub(super) fn latest_reply(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
) -> Option<String> {
    last_reply(provider, session_id, hint)
        .map(|text| excerpt(&text))
        .filter(|excerpt| !excerpt.is_empty())
}

/// Characters of a reply the HUD shows, all of it but the longest.
pub(super) const HUD_CHARS: usize = 4000;

/// The project a listed agent is shown in: its record's name, else its
/// session or folder.
pub(super) fn shown_project(agent: &serde_json::Value) -> String {
    [&agent["project_name"], &agent["project"]]
        .into_iter()
        .filter_map(serde_json::Value::as_str)
        .find(|name| !name.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// What the HUD shows of an alert: which agent, in which project and pane,
/// what happened, and all it said or asks, in its Markdown. The worker keeps it
/// in memory only.
pub(super) fn hud_notice(
    provider: &str,
    activity: Activity,
    (title, project, pane): (&str, &str, &str),
    master: bool,
    text: &str,
) -> Option<vendetta_protocol::rpc::plugins::Notification> {
    let provider = provider_label(provider)?;
    let event = event_label(activity)?;
    let agent = if master {
        "Master".to_owned()
    } else {
        Some(display_title(title))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| provider.to_owned())
    };
    let mut shown: String = text
        .trim()
        .chars()
        .filter(|character| *character == '\n' || visible(*character))
        .take(HUD_CHARS)
        .collect();
    if text.trim().chars().count() > HUD_CHARS {
        shown.push('…');
    }
    Some(vendetta_protocol::rpc::plugins::Notification {
        agent,
        project: project.to_owned(),
        pane: pane.to_owned(),
        provider: provider.to_owned(),
        event: event.to_owned(),
        text: shown,
        ..Default::default()
    })
}

/// How many alerts one sandbox's agents may send the owner a minute: a
/// sandbox's agents and states are its own to say, so they are bounded.
pub(super) const SANDBOX_ALERTS_PER_MINUTE: usize = 6;

#[derive(Default)]
pub(super) struct SandboxBudget(HashMap<String, std::collections::VecDeque<Instant>>);

impl SandboxBudget {
    pub(super) fn allow(&mut self, process: &str, now: Instant) -> bool {
        let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(process) else {
            return true;
        };
        let sent = self.0.entry(sandbox.to_owned()).or_default();
        while sent
            .front()
            .is_some_and(|at| now.duration_since(*at) > Duration::from_secs(60))
        {
            sent.pop_front();
        }
        if sent.len() >= SANDBOX_ALERTS_PER_MINUTE {
            return false;
        }
        sent.push_back(now);
        true
    }
}

/// Whether the process a process key names has ended.
/// What a sandbox's activity entry says happened.
pub(super) fn sandbox_activity(kind: vendetta_protocol::rpc::activity::ActivityKind) -> Activity {
    use vendetta_protocol::rpc::activity::ActivityKind;
    match kind {
        ActivityKind::Finished => Activity::Completed,
        ActivityKind::Question => Activity::Input,
        ActivityKind::Approval => Activity::Approval,
        ActivityKind::Error => Activity::Error,
        ActivityKind::Limited => Activity::Limited,
        ActivityKind::Exited => Activity::Stopped,
    }
}

/// Whether `process` ended: a zombie has, though its parent has not reaped it.
pub(super) fn process_gone(process: &str) -> bool {
    vendetta_protocol::process_identity(process).is_some_and(|(boot, _, pid, start)| {
        boot != vendetta_ui_common::process::boot_id()
            || vendetta_agents::agents::history::process_exited(pid, start)
    })
}

/// A sandbox's agent its sandbox mutes, as the host's listing shows it. A
/// host agent's mute is the host's mutes' to say, current at each event.
pub(super) fn muted_there(agent: &serde_json::Value) -> bool {
    agent["muted"] == true
        && agent["process_key"]
            .as_str()
            .is_some_and(|process| vendetta_protocol::sandbox_identity(process).is_some())
}

/// What an agent did that may alert: its finished turn, question, approval,
/// or error, or for its manager alone, its exit.
pub(super) struct Happened<'a> {
    /// Its conversation and process keys.
    pub(super) key: String,
    pub(super) process: String,
    pub(super) provider: &'a str,
    pub(super) activity: Activity,
    pub(super) title: &'a str,
    pub(super) project: &'a str,
    /// It is the Master.
    pub(super) master: bool,
    pub(super) pane: &'a str,
    pub(super) session: &'a str,
    pub(super) session_file: Option<&'a Path>,
    pub(super) detail: &'a str,
    pub(super) updated_ms: i64,
    /// How long its alert stays worth sending.
    pub(super) expiry: Duration,
    /// When this turn started, if a `Working` hook or running poll saw it.
    pub(super) turn_started_ms: Option<i64>,
    /// A finished turn's background work still running, servers aside: only
    /// its managers hear of it now; the owner when that work ends.
    pub(super) background: usize,
    /// Muted where it runs: a sandbox's agent its sandbox mutes, which the
    /// host's mutes do not hold (an owner's mute of one in no host team is
    /// the sandbox's, #262).
    pub(super) muted: bool,
    /// Its reply is a quiet one where it runs (a sandbox's manager answering
    /// a team update that sandbox sent): the host alerts nobody for it.
    pub(super) quiet: bool,
    /// A failure whose note is in its chat already.
    pub(super) noted: bool,
    /// A finished turn soon after another event, or that the next followed at
    /// once: no alert, but its managers hear every turn.
    pub(super) managers_only: bool,
    /// When its agent's next turn began, if it has: what was written since is
    /// not this turn's reply.
    pub(super) next_started_ms: Option<i64>,
}

impl Happened<'_> {
    /// A turn that finished with background work still running: its end is
    /// told once that work ends. A failed one is told now, and only now.
    pub(super) fn early(&self) -> bool {
        self.activity == Activity::Completed && self.background > 0
    }

    /// When it happened, as it is told: now for an agent that never reported.
    pub(super) fn at_ms(&self) -> i64 {
        if self.updated_ms > 0 {
            self.updated_ms
        } else {
            chrono::Utc::now().timestamp_millis()
        }
    }
}

/// The members an exited manager leaves in its team, saved under any of `keys`.
pub(super) fn members_left(keys: &[String]) -> usize {
    let teams = vendetta_agents::agents::teams::current();
    keys.iter()
        .map(|key| teams.members(key).len())
        .max()
        .unwrap_or(0)
}

/// The owner's alert that a manager exited with members still in its team.
fn manager_left(happened: &Happened, left: usize, settings: &Settings) -> Alert {
    let name = Some(display_title(happened.title))
        .filter(|name| settings.include_title && !name.is_empty())
        .unwrap_or_else(|| "A manager".into());
    let members = if left == 1 { "1 member" } else { "members" };
    let mut body = format!(
        "{} still in its team. Resume it, or release or delete them.",
        if left == 1 {
            "1 member is".to_owned()
        } else {
            format!("{left} members are")
        }
    );
    if !settings.label.is_empty() {
        body.push('\n');
        body.push_str(settings.label.trim());
    }
    Alert {
        key: happened.key.clone(),
        updated_ms: happened.updated_ms,
        message: Arc::new(Message {
            title: format!("{name} · exited with {members} left"),
            body,
            chat: Some(opens(&happened.key)),
        }),
        hud: None,
        expiry: happened.expiry,
    }
}

/// An alert for the owner: what the HUD shows and what is held for the
/// plugins that push it.
pub(super) struct Alert {
    pub(super) key: String,
    pub(super) updated_ms: i64,
    pub(super) message: Arc<Message>,
    pub(super) hud: Option<vendetta_protocol::rpc::plugins::Notification>,
    pub(super) expiry: Duration,
}

/// What a hook record's agent is called: its name, else as the worker last
/// listed it, else the record's title. agy's records carry no title.
pub(super) fn shown_title(recorded: &str, key: &str, listed: Option<&Observed>) -> String {
    vendetta_agents::agents::names::current()
        .get(key)
        .cloned()
        .or_else(|| listed.map(|listed| listed.title.clone()))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| recorded.to_owned())
}

/// Where an agent's alert goes: to the owner, nowhere when the owner muted
/// it, or to its manager when it is a muted team member.
pub(super) struct Router<'a> {
    pub(super) settings: &'a Settings,
    /// The project that holds the Master, when there is one.
    pub(super) master: Option<&'static str>,
    pub(super) control: Option<&'a Server>,
    pub(super) relay: Option<&'a Relay<Alert>>,
    pub(super) feed: Option<&'a vendetta_agents::agents::command_feed::Feed>,
}

impl Router<'_> {
    /// Whether the event is one that alerts.
    pub(super) fn route(&self, happened: Happened, awaiting: &mut Awaiting) -> bool {
        let kind = match happened.activity {
            Activity::Completed => relay::Kind::Finished,
            // Its harness's sign-in is the owner's to do, as an approval is.
            Activity::Input if vendetta_protocol::history::owner_only(happened.detail) => {
                relay::Kind::Approval
            }
            Activity::Input => relay::Kind::Question,
            Activity::Approval => relay::Kind::Approval,
            Activity::Error => relay::Kind::Error,
            Activity::Limited => relay::Kind::Limited,
            Activity::Stopped => relay::Kind::Exited,
            _ => return false,
        };
        let exited = kind == relay::Kind::Exited;
        if !exited
            && (provider_label(happened.provider).is_none()
                || event_label(happened.activity).is_none())
        {
            return false;
        }
        // A failed turn leaves no reply: its chat says so, or the prompt would
        // read as ignored. A sandbox's own worker writes its agents' notes.
        if happened.activity == Activity::Error
            && !happened.noted
            && vendetta_protocol::sandbox_identity(&happened.process).is_none()
        {
            vendetta_agents::agents::annotations::worker_note(
                &happened.key,
                &failed_note(happened.detail),
            );
        }
        let mutes = vendetta_agents::agents::mutes::current();
        let keys = vendetta_agents::agents::joining::keys(&happened.key, &happened.process);
        let muted = happened.muted || keys.iter().any(|key| mutes.contains(key));
        let managers: Vec<String> = if muted {
            let teams = vendetta_agents::agents::teams::current();
            let managers = teams.managers_of_any(&keys);
            managers.into_iter().map(str::to_owned).collect()
        } else {
            Vec::new()
        };
        let manager = (!managers.is_empty()).then_some(());
        // A turn that ended with background work still running: its managers hear
        // it finished now; everyone else once that work ends.
        let unalerted = happened.early() || happened.managers_only;
        if unalerted && (manager.is_none() || self.relay.is_none()) {
            return false;
        }
        let master = happened.master;
        let activity = self.control.filter(|control| control.activity_wanted());
        let devices = vendetta_agents::agents::command_feed::devices() > 0;
        let scope = (activity.is_some() || devices).then(|| {
            let teams = vendetta_agents::agents::teams::current();
            vendetta_agents::agents::command_feed::Scope {
                master,
                member: !teams.managers_of_any(&keys).is_empty(),
                manager: keys.iter().any(|key| teams.is_manager(key)),
                muted,
            }
        });
        // While a device is in command mode, the Master hears of it too.
        let feed = self.feed.filter(|_| devices && !unalerted).filter(|_| {
            scope.is_some_and(|scope| vendetta_agents::agents::command_feed::covered(kind, scope))
        });
        // A manager's reply to a team update alerts nobody unless it flagged it, and one to a
        // group alerts there.
        let quiet = happened.activity == Activity::Completed
            && (happened.quiet
                || relay::quiet(&happened.key, chrono::Utc::now().timestamp_millis())
                    && !relay::marked_after(&happened.key, happened.updated_ms)
                || turns::was_quiet(&happened.key, happened.updated_ms));
        // A manager that exits with members left, in no team itself, tells
        // the owner: nobody else hears of them now.
        if exited && manager.is_none() && !muted && !master {
            let left = members_left(&keys);
            if left > 0 {
                self.alert_owner(manager_left(&happened, left, self.settings), awaiting);
            }
        }
        // The owner hears of no other exit, and of nothing a muted agent with
        // no manager does.
        let silent = quiet || muted && manager.is_none() || exited && manager.is_none();
        let wanted = self.control.is_some_and(Server::notifications_wanted);
        let read = if silent {
            activity.is_some()
        } else {
            self.settings.include_reply
                || wanted
                || manager.is_some()
                || feed.is_some()
                || activity.is_some()
        };
        let reply = (happened.activity == Activity::Completed && read)
            .then(
                || match vendetta_protocol::sandbox_identity(&happened.process) {
                    // A sandbox's transcript is read through its link.
                    Some(_) => vendetta_people::people::sandboxes::route::last_reply(
                        &happened.process,
                        SANDBOX_REPLY_WAIT,
                    ),
                    None => last_final(
                        happened.provider,
                        happened.session,
                        happened.session_file,
                        happened.updated_ms,
                        happened.turn_started_ms,
                        happened.next_started_ms,
                    ),
                },
            )
            .flatten();
        let (reply, anchor) =
            reply.map_or((None, String::new()), |(text, anchor)| (Some(text), anchor));
        let text = match happened.activity {
            Activity::Completed => reply.clone().unwrap_or_default(),
            _ => asked(happened.detail).to_owned(),
        };
        // Where it went is filled in once the owner and managers are told.
        let recorded = activity.zip(scope).map(|(control, scope)| {
            (
                control,
                activity_entry(&happened, kind, &text, &anchor, scope, quiet),
            )
        });
        if silent {
            if let Some(feed) = feed.filter(|_| !quiet) {
                feed.tell(self.feed_event(&happened, kind, String::new(), String::new()));
            }
            if let Some((control, entry)) = recorded {
                control.record_activity(entry);
            }
            // A quiet turn's end is no alert, nor does it hold back the next.
            // With background work running, the turn woken when it ends is
            // another that alerts.
            if quiet && happened.background == 0 {
                let ended = (
                    happened.process,
                    held_by(&happened.key),
                    happened.updated_ms,
                );
                awaiting.quiet_ended.push(ended);
            }
            return !quiet;
        }
        let alert = (!exited)
            .then(|| {
                // A limit's reset time is no private text: it always goes.
                let excerpt = if happened.activity == Activity::Limited {
                    Some(text.clone())
                } else {
                    reply
                        .as_deref()
                        .filter(|_| self.settings.include_reply)
                        .map(excerpt)
                }
                .filter(|excerpt| !excerpt.is_empty());
                let message = Message::from_parts(
                    happened.provider,
                    happened.activity,
                    happened.title,
                    &happened.key,
                    excerpt.as_deref(),
                    master,
                    self.settings,
                )?;
                let hud = hud_notice(
                    happened.provider,
                    happened.activity,
                    (happened.title, happened.project, happened.pane),
                    master,
                    &text,
                );
                Some(Alert {
                    key: happened.key.clone(),
                    updated_ms: happened.updated_ms,
                    message: Arc::new(message),
                    hud,
                    expiry: happened.expiry,
                })
            })
            .flatten();
        if let Some(feed) = feed {
            feed.tell(self.feed_event(&happened, kind, text.clone(), anchor.clone()));
        }
        let mut owner_alerted = false;
        let mut relayed = Vec::new();
        match (manager, self.relay) {
            (Some(()), Some(relay)) => {
                // Only the owner answers an approval: it alerts them as well as the managers.
                let (alert, owner) = if kind == relay::Kind::Approval {
                    let heard = relay.owner_heard(&happened.process, happened.updated_ms);
                    (None, alert.filter(|_| !heard))
                } else if unalerted {
                    // Though no manager took it: the owner hears once the work
                    // ends, or not at all of a turn so soon after another event.
                    (None, None)
                } else {
                    (alert, None)
                };
                if let Some(owner) = owner {
                    owner_alerted = self.alert_owner(owner, awaiting);
                }
                // A turn that ended with background work running waits for the
                // member's next event, or `hold_background`; a turn its managers
                // heard of while its background work ran is not told again when
                // that work ends.
                let hold = happened.early() && relay::hold_ms() > 0;
                let told = kind != relay::Kind::Finished
                    || hold
                    || relay::first_telling(&happened.key, happened.updated_ms, &anchor, &text);
                if told {
                    relayed.clone_from(&managers);
                    let event = relay::Event {
                        managers,
                        member: happened.key.clone(),
                        process: happened.process.clone(),
                        title: if master { "Master" } else { happened.title }.to_owned(),
                        provider: happened.provider.to_owned(),
                        project: happened.project.to_owned(),
                        kind,
                        text,
                        anchor,
                        at_ms: happened.at_ms(),
                        change: None,
                        background: happened.background,
                        hold,
                        superseded: 0,
                        members_left: if exited { members_left(&keys) } else { 0 },
                        fallback: alert,
                    };
                    if let Some(alert) = relay.relay(event) {
                        owner_alerted = self.alert_owner(alert, awaiting);
                    }
                }
            }
            _ => {
                if let Some(alert) = alert {
                    owner_alerted = self.alert_owner(alert, awaiting);
                }
            }
        }
        if let Some((control, mut entry)) = recorded {
            entry.route.owner = owner_alerted;
            entry.route.managers = relayed;
            control.record_activity(entry);
        }
        true
    }

    /// The event as the command feed tells the Master of it.
    fn feed_event(
        &self,
        happened: &Happened,
        kind: relay::Kind,
        text: String,
        anchor: String,
    ) -> relay::Event<()> {
        relay::Event {
            managers: Vec::new(),
            member: happened.key.clone(),
            process: happened.process.clone(),
            title: happened.title.to_owned(),
            provider: happened.provider.to_owned(),
            project: happened.project.to_owned(),
            kind,
            text,
            anchor,
            at_ms: happened.at_ms(),
            change: None,
            background: happened.background,
            hold: false,
            superseded: 0,
            members_left: 0,
            fallback: None,
        }
    }

    /// The owner's alert for an event no manager took that a restart left without
    /// one: none for an exit, nor for an approval, which alerted them at once.
    pub(super) fn kept_alert(
        &self,
        event: &relay::Event<()>,
        listed: &HashMap<String, Observed>,
    ) -> Option<Alert> {
        let activity = match event.kind {
            relay::Kind::Finished => Activity::Completed,
            relay::Kind::Question => Activity::Input,
            relay::Kind::Error => Activity::Error,
            relay::Kind::Limited => Activity::Limited,
            relay::Kind::Approval | relay::Kind::Exited => return None,
        };
        let listed = listed.get(&event.process);
        let title = shown_title(&event.title, &event.member, listed);
        let master = listed.is_some_and(|listed| listed.master);
        let pane = listed.map_or("", |listed| listed.pane.as_str());
        let message = Message::from_parts(
            &event.provider,
            activity,
            &title,
            &event.member,
            None,
            master,
            self.settings,
        )?;
        let named = (title.as_str(), event.project.as_str(), pane);
        Some(Alert {
            key: event.member.clone(),
            updated_ms: event.at_ms,
            message: Arc::new(message),
            hud: hud_notice(&event.provider, activity, named, master, &event.text),
            expiry: EXPIRY,
        })
    }

    /// Alerts the owner, unless a sandbox's agents spent their budget: it
    /// bounds only what reaches the owner, never a member's report to its
    /// managers (#413). Whether the owner is alerted.
    pub(super) fn alert_owner(&self, alert: Alert, awaiting: &mut Awaiting) -> bool {
        let now = Instant::now();
        if !awaiting.budget.allow(&alert.key, now) {
            eprintln!("A sandbox's alerts exceed their budget; one was dropped");
            return false;
        }
        let notice = alert
            .hud
            .zip(self.control)
            .and_then(|(notice, control)| control.notify(notice));
        awaiting.hold(
            (alert.key, alert.updated_ms),
            alert.message,
            now + alert.expiry,
            notice,
            now,
        );
        true
    }
}

/// The activity feed's entry for what happened and where it went.
fn activity_entry(
    happened: &Happened,
    kind: relay::Kind,
    text: &str,
    anchor: &str,
    scope: vendetta_agents::agents::command_feed::Scope,
    quiet: bool,
) -> vendetta_protocol::rpc::activity::ActivityEntry {
    use vendetta_protocol::rpc::activity::{ActivityEntry, ActivityKind, ActivityRoute};
    ActivityEntry {
        seq: 0,
        at_ms: happened.at_ms(),
        kind: match kind {
            relay::Kind::Finished => ActivityKind::Finished,
            relay::Kind::Question => ActivityKind::Question,
            relay::Kind::Approval => ActivityKind::Approval,
            relay::Kind::Error => ActivityKind::Error,
            relay::Kind::Limited => ActivityKind::Limited,
            relay::Kind::Exited => ActivityKind::Exited,
        },
        conversation_key: happened.key.clone(),
        process_key: happened.process.clone(),
        provider: happened.provider.to_owned(),
        project: happened.project.to_owned(),
        title: display_title(happened.title),
        text: excerpt(text),
        anchor: anchor.to_owned(),
        route: ActivityRoute {
            owner: false,
            managers: Vec::new(),
            muted: scope.muted,
            member: scope.member,
            manager: scope.manager,
            master: scope.master,
            quiet,
        },
    }
}

/// What an agent asks or reports, unless it marks a native bridge's own
/// records (`{id}-native-{state}`).
pub(super) fn asked(detail: &str) -> &str {
    let native = detail.split_once("-native-").is_some_and(|(id, state)| {
        !id.is_empty() && vendetta_harness::native::STATES.contains(&state)
    });
    if native { "" } else { detail }
}

/// The chat note for a turn that ended on an error, with the cause its harness
/// gave in its own fixed words, if any.
fn failed_note(detail: &str) -> String {
    let detail = asked(detail);
    let cause = detail
        .strip_prefix("Agent error")
        .unwrap_or(detail)
        .trim_start_matches([' ', '·']);
    let cause: String = cause
        .chars()
        .filter(|character| visible(*character))
        .take(120)
        .collect();
    match cause.as_str() {
        "" | "needs attention" | "ready for you" => {
            "The agent's turn failed with an error; its terminal says why".to_owned()
        }
        cause => format!("The agent's turn failed: {cause}"),
    }
}

/// Markdown reduced to one plain, visible paragraph of at most REPLY_CHARS.
pub(crate) fn excerpt(text: &str) -> String {
    let text = text.replace("**", "").replace('`', "");
    let mut parts: Vec<String> = Vec::new();
    let mut row = false;
    for line in text.lines().map(str::trim) {
        // A table row reads as its cells, apart; rules and heading marks say nothing.
        if let Some(cells) = line.strip_prefix('|') {
            let cells: Vec<&str> = cells
                .trim_end_matches('|')
                .split('|')
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .collect();
            if !cells
                .iter()
                .all(|cell| cell.chars().all(|character| matches!(character, '-' | ':')))
            {
                if row {
                    parts.push("·".into());
                }
                parts.push(cells.join(" · "));
                row = true;
            }
            continue;
        }
        row = false;
        if line.len() >= 3 && line.chars().all(|character| character == '-') {
            continue;
        }
        parts.extend(
            line.split_whitespace()
                .filter(|word| !word.chars().all(|character| character == '#'))
                .map(str::to_owned),
        );
    }
    let plain = parts.join(" ");
    let mut excerpt: String = plain
        .chars()
        .filter(|character| visible(*character))
        .take(REPLY_CHARS)
        .collect();
    if plain.chars().count() > REPLY_CHARS {
        excerpt.push('…');
    }
    excerpt
}

/// What a conversation's alerts hold back its next ones by: its key's own
/// hash, which joining or leaving a coordinator between two does not change.
pub(super) fn held_by(key: &str) -> String {
    vendetta_protocol::reference::key_hash(key)
}

/// What a tapped alert opens: this very agent's chat, on any endpoint of the
/// fleet, never its session's copy elsewhere.
fn opens(key: &str) -> String {
    let own = vendetta_base::enrollment::worker_id();
    vendetta_protocol::reference::place_hash(key, own.as_deref())
}
