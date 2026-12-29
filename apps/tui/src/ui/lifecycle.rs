//! Process, deletion, history-restore, and window-focus lifecycle helpers for the chooser.
use super::clean;
use crate::terminal::{Pane, TerminalRef};
use anyhow::{Context, Result};
use std::time::Duration;
use vendetta_protocol::deletion::{Deletion, Kind};
use vendetta_protocol::rpc::{
    Request,
    deletions::{DeleteHistory, DeleteSelection},
    launch::ResumeAgent,
};
use vendetta_protocol::{State, agent::Agent};

pub(in crate::ui) fn project_key(project: &str, panes: &[Pane]) -> String {
    panes
        .iter()
        .find(|pane| pane.session_name == project)
        .map(|pane| format!("{:?}/{}", pane.server, pane.session))
        .unwrap_or_else(|| format!("archive-{project}"))
}

// The same unfiltered projection defines both displayed archive parents and
// parent-selection deletion scope. Topic lookup still uses exact identities.

/// How long the preview waits before asking again to fit a pane.
pub(in crate::ui) const PREVIEW_REFIT: Duration = Duration::from_secs(3);

/// Each history entry with whether it exited: as the worker says, or, for a
/// sandbox's, once its process is no longer among the listed agents, which the
/// sandbox's history may say a few seconds later.
pub(in crate::ui) fn sandbox_entries_exited<'a>(
    recorded: &'a [serde_json::Value],
    listed: &'a [serde_json::Value],
) -> impl Iterator<Item = (&'a serde_json::Value, bool)> {
    recorded.iter().map(move |value| {
        let gone = value["sandbox"].is_object()
            && !listed
                .iter()
                .any(|agent| agent["process_key"] == value["process_key"]);
        (value, value["exited"] == true || gone)
    })
}

/// Whether a history entry is a live agent in no host pane: one outside tmux,
/// a headless agent, or a sandbox's, whose `server` names its sandbox.
pub(in crate::ui) fn live_unplaced(entry: &vendetta_protocol::history::Entry) -> bool {
    !entry.exited && (entry.pane.is_empty() || crate::sandboxes_ui::is_handle(entry.pid))
}

pub(in crate::ui) fn archive_location(
    entry: &vendetta_protocol::history::Entry,
    panes: &[Pane],
    server: &str,
) -> Option<(String, u32)> {
    // A sandbox conversation is never at a host tab: history lists it.
    if !entry.exited
        || crate::sandboxes_ui::is_handle(entry.pid)
        || entry.project.is_empty()
        || (!entry.server.is_empty()
            && !vendetta_protocol::pane::same_server(&entry.server, server))
    {
        return None;
    }
    let index = entry.tab.split_once(':')?.0.parse::<u32>().ok()?;
    let project_panes = panes.iter().filter(|pane| pane.project() == entry.project);
    if !entry.managed
        && project_panes.clone().any(|pane| {
            pane.managed_project.is_none()
                && pane.window_index == index
                && !pane.dead
                && (!pane.agents.is_empty() || !crate::terminal::is_shell(&pane.command))
        })
    {
        return None;
    }
    Some((project_key(&entry.project, panes), index))
}

#[derive(Clone)]
pub(in crate::ui) struct StopTarget {
    pub(super) provider: String,
    pub(super) pid: u32,
    pub(super) start: String,
    /// A sandbox agent's wrapped process key: the worker pins it, not `/proc` here.
    pub(super) process_key: Option<String>,
    pub(super) title: String,
    pub(super) project: String,
    pub(super) state: State,
    /// When a Stop reached it, while it has not exited: past
    /// `FORCE_STOP_AFTER_MS`, confirming force stops it (`kill_agent`).
    pub(super) stopping_ms: Option<i64>,
    pub(super) headless: bool,
    pub(super) master: bool,
    pub(super) sandbox: bool,
    pub(super) shared: bool,
    pub(super) declared: bool,
    pub(super) worker: Option<String>,
    pub(super) unreachable: bool,
}

/// A target's name for a notice: its title, else its provider.
pub(in crate::ui) fn target_name(target: &StopTarget) -> String {
    if target.title.is_empty() {
        crate::harnesses::name(&target.provider)
    } else {
        clean(&target.title)
    }
}

/// What a restart came to.
pub(in crate::ui) enum Restarted {
    /// It resumed, as the notice says.
    Done(String),
    /// Refused as busy: confirming again forces it.
    Busy(StopTarget, Option<bool>),
    /// Refused or failed, and why.
    Failed(String),
}

/// How a confirmation names a planned topic: by its platform's word for it.
pub(in crate::ui) fn topic_kind(
    deletion: &Deletion,
    topic: &vendetta_protocol::TopicRef,
) -> &'static str {
    match deletion.place(topic).map(|place| place.platform.as_str()) {
        Some("telegram") => "Telegram topic",
        Some("discord") => "Discord channel",
        Some("app") => "app chat",
        _ => "topic",
    }
}

/// What a carried-out deletion did, and the topics and chats the plugin
/// serving them has yet to delete.
pub(in crate::ui) fn deletion_done(deletion: &Deletion) -> String {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    if !deletion.targets.is_empty() {
        parts.push(format!(
            "Closed {}",
            count(deletion.targets.len(), "terminal", "terminals")
        ));
    }
    if !deletion.entries.is_empty() {
        parts.push(format!(
            "{} {}",
            if parts.is_empty() {
                "Deleted"
            } else {
                "deleted"
            },
            count(deletion.entries.len(), "conversation", "conversations")
        ));
    }
    let mut done = parts.join(" and ");
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for topic in deletion.entries.iter().flat_map(|(_, topics)| topics) {
        let kind = topic_kind(deletion, topic);
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, n)) => *n += 1,
            None => kinds.push((kind, 1)),
        }
    }
    if !kinds.is_empty() {
        let kinds: Vec<String> = kinds
            .into_iter()
            .map(|(kind, n)| count(n, kind, &format!("{kind}s")))
            .collect();
        done += &format!(
            "; the plugin serving them has yet to delete {}",
            kinds.join(" and ")
        );
    }
    done
}

/// Puts each agent the worker listed into the tmux panes that show it, and
/// returns those outside every pane.
pub(in crate::ui) fn place_agents(panes: &mut [Pane], listed: &[serde_json::Value]) -> Vec<Agent> {
    let mut unplaced = Vec::new();
    for value in listed {
        let Ok(agent) = serde_json::from_value::<vendetta_protocol::agent::Agent>(value.clone())
        else {
            continue;
        };
        let pane = value["pane"].as_str().unwrap_or_default();
        // A sandbox agent is never a host pane's, whatever it says.
        if pane.is_empty() || crate::sandboxes_ui::is_handle(agent.pid) {
            unplaced.push(agent);
            continue;
        }
        let server = value["server_key"].as_str().unwrap_or_default();
        for target in panes
            .iter_mut()
            .filter(|target| target.id == pane && target.server == server)
        {
            target.agents.push(agent.clone());
        }
    }
    unplaced
}

/// Text as a search compares it: without case or diacritics, as the apps do.
pub(crate) trait Folded {
    fn folded(&self) -> String;
}

impl Folded for str {
    fn folded(&self) -> String {
        vendetta_kit::fold::fold(self)
    }
}

/// A live agent's conversation key, as `list_agents` reports it.
pub(crate) fn live_key(provider: &str, pid: u32, session_id: &str) -> String {
    let start = if session_id.is_empty() {
        vendetta_ui_common::process::process_start(pid)
    } else {
        String::new()
    };
    vendetta_protocol::conversation_key(
        vendetta_ui_common::process::boot_id(),
        provider,
        pid,
        &start,
        session_id,
    )
}

/// Brings forward the desktop window that holds process `pid`, through the
/// worker, which asks whichever plugin serves the desktop.
pub(crate) fn focus_window(pid: u32) -> Result<()> {
    let worker =
        vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "desktop")
            .context("Bringing a window forward needs the worker")?;
    worker.call_timeout(
        vendetta_protocol::rpc::desktop::FOCUS_WINDOW,
        serde_json::json!({ "pid": pid }),
        Duration::from_secs(6),
    )?;
    Ok(())
}

/// The worker's deletion plan for `targets` and `entries`, with the topics
/// and chats bound to each and the selection's `scopes`: the plan the owner
/// confirms and hands back to `delete_selection`.
pub(in crate::ui) fn planned(
    server: &str,
    targets: Vec<(Kind, TerminalRef)>,
    panes: &[Pane],
    entries: Vec<vendetta_protocol::history::Entry>,
    scopes: Vec<vendetta_protocol::deletion::SelectionScope>,
) -> Result<Deletion> {
    if cfg!(test) {
        // Unit tests never reach a worker: the plan as it would come, with no chats.
        let mut plan = vendetta_protocol_rt::deletion::new(
            server,
            targets,
            panes,
            entries
                .into_iter()
                .map(|entry| (entry, Vec::new()))
                .collect(),
        );
        plan.scoped_members = vendetta_protocol_rt::deletion::scope_members(&scopes, panes);
        plan.scopes = scopes;
        return Ok(plan);
    }
    let worker =
        vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "chooser")
            .context("Deleting needs the worker; start it with `vendetta notify start`")?;
    let planned = worker.request(&vendetta_protocol::rpc::deletions::PlanSelection {
        targets,
        entries,
        scopes,
    })?;
    let mut plan = planned.plan;
    plan.places = planned.places;
    Ok(plan)
}

/// A project header's session, from the worker: the existing one, or a new
/// shell in the directory it recorded.
pub(in crate::ui) fn open_project(
    socket: &std::path::Path,
    entry: vendetta_protocol::history::Entry,
) -> Result<TerminalRef> {
    crate::server::shared(socket)?
        .request(&vendetta_protocol::rpc::desktop::OpenProject { entry })?
        .location
        .context("The worker opened no session for this project")
}

/// Restores an exited conversation through the worker's `resume_agent`, which
/// revalidates the exact entry and claims it once before launching.
/// What deleting a sandbox conversation shows, and the plan that goes back:
/// the worker's `plan_history_deletion` answer is `{sandbox, inner, host}`,
/// the sandbox's own plan with the host's topics and chats as a [`Deletion`].
pub(in crate::ui) fn sandbox_deletion(
    planned: &vendetta_protocol::rpc::deletions::HistoryDeletionPlan,
    entry: &vendetta_protocol::history::Entry,
) -> Result<(Deletion, serde_json::Value)> {
    let vendetta_protocol::rpc::deletions::HistoryPlan::Sandbox { host, .. } = &planned.plan else {
        anyhow::bail!("The worker's plan has no host part to confirm");
    };
    let mut deletion: Deletion = host.clone();
    anyhow::ensure!(
        deletion.only_one_conversation(),
        "The worker planned more than this conversation"
    );
    // Shown as the chooser lists it; the worker's own plan is what is sent.
    deletion.entries[0].0 = entry.clone();
    deletion.places = deletion.entries[0]
        .1
        .iter()
        .cloned()
        .zip(planned.topics.iter().cloned())
        .collect();
    Ok((deletion, serde_json::to_value(&planned.plan)?))
}

/// The worker call a confirmed deletion makes. A sandbox conversation goes
/// only as the worker's own plan (`delete_history`), which deletes it inside
/// its sandbox; `delete_selection` deletes only here, so it never carries one.
pub(in crate::ui) fn deletion_request(
    deletion: &Deletion,
    sandbox_plan: Option<&serde_json::Value>,
) -> Result<(&'static str, serde_json::Value)> {
    match sandbox_plan {
        Some(plan) => Ok((
            <DeleteHistory>::METHOD,
            DeleteHistory {
                plan,
                unless_kept: false,
            }
            .params()?,
        )),
        None => {
            anyhow::ensure!(
                !deletion
                    .entries
                    .iter()
                    .any(|(entry, _)| crate::sandboxes_ui::is_handle(entry.pid)),
                "A sandbox's conversation is deleted on its own, inside its sandbox; select it alone."
            );
            Ok((
                <DeleteSelection>::METHOD,
                DeleteSelection { plan: deletion }.params()?,
            ))
        }
    }
}

pub(in crate::ui) fn restore(
    socket: &std::path::Path,
    server_key: &str,
    entry: &vendetta_protocol::history::Entry,
) -> Result<crate::launch_ui::LaunchedTarget> {
    let server = crate::server::shared(socket)?;
    let id = history_id(&server, entry)?;
    let receipt = server.request(&ResumeAgent { id, cwd: None })?;
    restored(&receipt, |key| {
        crate::sandboxes_ui::focus(socket, server_key, key)
    })
}

/// Resumes a conversation another person shares, in their sandbox, through
/// the worker, which forwards it to theirs. Nothing here shows it: it is
/// listed once it starts.
pub(in crate::ui) fn resume_shared(
    socket: &std::path::Path,
    entry: &vendetta_protocol::history::Entry,
) -> Result<()> {
    let server = crate::server::shared(socket)?;
    let id = history_id(&server, entry)?;
    server.request(&ResumeAgent { id, cwd: None })?;
    Ok(())
}

/// The worker's id for a history entry on `server`'s connection.
pub(super) fn history_id(
    server: &crate::server::Server,
    entry: &vendetta_protocol::history::Entry,
) -> Result<String> {
    let listed = server.call("list_history", serde_json::json!({}))?;
    let mut entries = listed["entries"].as_array().cloned().unwrap_or_default();
    // Sandbox conversations match by their handles, as the chooser lists them.
    crate::sandboxes_ui::assign(&mut entries);
    entries
        .iter()
        .find(|value| {
            serde_json::from_value::<vendetta_protocol::history::Entry>(serde_json::Value::clone(
                value,
            ))
            .is_ok_and(|found| {
                found.agent_key() == entry.agent_key() && found.session_id == entry.session_id
            })
        })
        .and_then(|value| value["id"].as_str())
        .context("This conversation is no longer in the worker's history")
        .map(str::to_owned)
}

/// Where a `resume_agent` receipt says the conversation resumed. One resumed
/// in its sandbox opens through `open_sandbox`, the worker's
/// `focus_sandbox_agent`: the receipt's `server_key`, `target`, and `pane`
/// are the sandbox's own, never a place here.
pub(in crate::ui) fn restored(
    receipt: &vendetta_protocol::rpc::launch::Resumed,
    open_sandbox: impl FnOnce(&str) -> Result<TerminalRef>,
) -> Result<crate::launch_ui::LaunchedTarget> {
    if receipt.sandbox.is_some() {
        if let Some(key) = &receipt.process_key {
            return Ok(crate::launch_ui::LaunchedTarget::Pane(open_sandbox(key)?));
        }
        // Not listed yet: the host attach pane the receipt names, as the sandbox last selected it.
        anyhow::ensure!(
            !receipt.target.is_empty(),
            "It resumed in its sandbox, which has no attach pane open here yet"
        );
    }
    if receipt.target.is_empty() {
        let key = receipt
            .process_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .context("Restore receipt has no target")?;
        return Ok(crate::launch_ui::LaunchedTarget::Process(key.to_owned()));
    }
    let field = |key: &str, value: &str| {
        anyhow::ensure!(!value.is_empty(), "Restore receipt has no {key}");
        Ok(value.to_owned())
    };
    Ok(crate::launch_ui::LaunchedTarget::Pane(TerminalRef::new(
        field("server_key", &receipt.server_key)?,
        field("target", &receipt.target)?,
    )))
}

/// "deletes in 2d": whole days, hours under a day, minutes under an hour,
/// rounded down as the apps show it; "deletes soon" under a minute or once due.
pub(in crate::ui) fn deletes_in(at_ms: i64, now_ms: i64) -> String {
    let minutes = (at_ms - now_ms).div_euclid(60_000);
    if minutes < 1 {
        "deletes soon".into()
    } else if minutes < 60 {
        format!("deletes in {minutes}m")
    } else if minutes < 1440 {
        format!("deletes in {}h", minutes / 60)
    } else {
        format!("deletes in {}d", minutes / 1440)
    }
}

pub(in crate::ui) fn chooser_ancestor(pid: u32) -> bool {
    let mut current = std::process::id();
    for _ in 0..128 {
        if current == pid {
            return true;
        }
        let Some((parent, _)) = vendetta_protocol_rt::process::info(current) else {
            return false;
        };
        if parent == 0 || parent == current {
            return false;
        }
        current = parent;
    }
    false
}
