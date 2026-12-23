//! Background worker connection, page polling/patching, and team roster loading for plugin pages.
#[cfg(test)]
use super::text;
use super::{Read, Shown, links, list};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use vendetta_kit::ui::{Page, Patch};
use vendetta_ui_common::team;

/// The worker, which the screen's actions go through.
#[derive(Clone)]
pub(super) enum Worker {
    Socket(PathBuf),
    /// On a connection of its own ([`Worker::own`]).
    Own(Arc<crate::server::Server>),
    /// Records calls instead, answering `list_agents` with its agents,
    /// `send_message` with their `sent`,
    /// `ui_page` with their `page`, and `bound_topics` with their `bound`
    /// chats by process.
    #[cfg(test)]
    Log(Arc<Mutex<Vec<(String, Value)>>>, Value),
}

impl Worker {
    /// The worker on a connection of its own, for a message: it may wait for a
    /// sandbox's next link, and the shared connection's calls behind it.
    pub(super) fn own(&self) -> Result<Self, (String, bool)> {
        let Self::Socket(socket) = self else {
            return Ok(self.clone());
        };
        crate::server::dedicated(socket)
            .map(|server| Self::Own(Arc::new(server)))
            .map_err(|error| (format!("Nothing was sent: {error:#}"), true))
    }

    /// Puts `text` on the terminal's clipboard; the test worker records it.
    pub(super) fn copy(&self, text: &str) {
        match self {
            Self::Socket(_) | Self::Own(_) => crate::clipboard::copy(text),
            #[cfg(test)]
            Self::Log(log, _) => log.lock().unwrap().push(("copy".into(), json!(text))),
        }
    }

    /// Opens a link with the system's opener; the test worker records it.
    pub(super) fn open(&self, link: &str) -> bool {
        match self {
            Self::Socket(_) | Self::Own(_) => links::open_link(link),
            #[cfg(test)]
            Self::Log(log, _) => {
                log.lock().unwrap().push(("open".into(), json!(link)));
                true
            }
        }
    }

    pub(super) fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.ask(method, params)
            .map_err(|error| format!("{error:#}"))
    }

    /// As [`Self::call`], its error telling a refusal from an unknown outcome.
    pub(super) fn ask(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        match self {
            Self::Socket(socket) => crate::server::shared(socket)?.call(method, params),
            Self::Own(server) => server.call(method, params),
            #[cfg(test)]
            Self::Log(log, agents) => {
                log.lock()
                    .unwrap()
                    .push((method.to_owned(), params.clone()));
                Ok(match method {
                    "list_agents" => agents.clone(),
                    "ui_page" => agents["page"].clone(),
                    "services" => agents["services"].clone(),
                    "service_call" => agents["bound"][text(&params["args"]["process_key"])].clone(),
                    "send_message" if agents["sent"].is_object() => agents["sent"].clone(),
                    "send_message" => json!({"submitted": true}),
                    "interrupt_agent" => json!({"id": params["id"], "interrupt_sent": true}),
                    "answer_agent_question" => json!({"id": params["id"], "submitted": true}),
                    "answer_agent_approval" => json!({"id": params["id"], "answered": true}),
                    "read_agent_question" => json!({"id": params["id"], "question": {
                        "id": "q1", "questions": [{"id": "i1", "question": "Ship it?",
                            "options": [{"label": "Yes"}, {"label": "No"}]}]}}),
                    "read_agent_approval" => {
                        let open = match &agents["approvals"] {
                            Value::Null => json!([{"id": "a1", "tool": "Bash",
                                "input": {"command": "cargo test"},
                                "full": {"command": "cargo test"}, "whole": true, "reason": null}]),
                            open => open.clone(),
                        };
                        // Those answered are closed.
                        let log = log.lock().unwrap();
                        let closed = |id: &Value| {
                            log.iter().any(|(method, params)| {
                                method == "answer_agent_approval" && params["approval_id"] == *id
                            })
                        };
                        let open: Vec<Value> = list(&open)
                            .iter()
                            .filter(|open| !closed(&open["id"]))
                            .cloned()
                            .collect();
                        json!({"id": params["id"], "approvals": open})
                    }
                    "ui_call" => json!({"notice": "Done"}),
                    "app_address" => agents["app_address"].clone(),
                    "secret_decide" => json!({"grant": "g1"}),
                    _ => json!({}),
                })
            }
        }
    }
}

/// The page as `ui_page` answers: patches since `held`, applied to it, or
/// the whole page. `None` once the page is gone.
pub(super) fn page_from(
    reply: Result<Value, String>,
    held: Option<&Page>,
) -> Result<Option<Page>, String> {
    let reply = match reply {
        Ok(reply) => reply,
        Err(error) if error.contains("ui_page_unknown") => return Ok(None),
        Err(error) => return Err(error),
    };
    if let (Some(patches), Some(held)) = (reply["patches"].as_array(), held) {
        let mut page = held.clone();
        for patch in patches {
            let patch: Patch =
                serde_json::from_value(patch.clone()).map_err(|error| error.to_string())?;
            vendetta_kit::ui::apply(&mut page, &patch);
        }
        if let Some(rev) = reply["rev"].as_u64() {
            page.rev = rev;
        }
        return Ok(Some(page));
    }
    serde_json::from_value(reply)
        .map(Some)
        .map_err(|error| format!("The page did not read: {error}"))
}

/// Reads the contributions, the wanted page, the colours, and who manages
/// whom at once, then again on each change: the page on its plugin's `ui`
/// event, at once; the rest at most once a second.
pub(super) fn watch(
    socket: &Path,
    sender: &mpsc::SyncSender<Read>,
    refresh: &mpsc::Receiver<()>,
    wanted: &Mutex<Option<Shown>>,
    stop: &AtomicBool,
    wake: Option<&mpsc::SyncSender<()>>,
) {
    use vendetta_protocol::{Event, Topic};
    let mut watcher: Option<crate::server::Server> = None;
    let mut held: Option<(Shown, Page)> = None;
    let (mut contributions, mut page, mut colors, mut teams) = (true, true, true, true);
    let mut secrets = true;
    let mut last_teams = Instant::now() - Duration::from_secs(10);
    while !stop.load(Ordering::Acquire) {
        if watcher.as_ref().is_none_or(crate::server::Server::closed) {
            match crate::server::watch(
                socket,
                &[
                    Topic::Ui,
                    Topic::Agents,
                    Topic::History,
                    Topic::Teams,
                    Topic::Canvas,
                    Topic::Secrets,
                    Topic::Resync,
                ],
            ) {
                Ok(connection) => {
                    watcher = Some(connection);
                    (contributions, page, colors, teams, secrets) = (true, true, true, true, true);
                    held = None;
                }
                Err(error) => {
                    let _ = sender.send(Read {
                        error: Some(format!("{error:#}")),
                        ..Read::default()
                    });
                    if let Some(wake) = wake {
                        let _ = wake.try_send(());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }
        }
        let Some(connection) = watcher.as_ref() else {
            continue;
        };
        let call = |method: &str, params: Value| {
            connection
                .call(method, params)
                .map_err(|error| format!("{error:#}"))
        };
        let send = |read: Read| {
            let sent = sender.send(read).is_ok();
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
            sent
        };
        let mut read = Read::default();
        let mut shown = wanted.lock().unwrap().clone();
        if held.as_ref().map(|(at, _)| at) != shown.as_ref() {
            held = None;
            page = true;
        }
        if contributions {
            contributions = false;
            match call("ui_contributions", json!({})) {
                Ok(listed) => read.contributions = Some(listed),
                Err(error) => read.error = Some(error),
            }
            // With no page chosen yet, the contributions choose one: they go
            // at once, and the page comes before the rest.
            if shown.is_none() && read.contributions.is_some() {
                if !send(std::mem::take(&mut read)) {
                    return;
                }
                if refresh.recv_timeout(Duration::from_millis(250)).is_ok() {
                    shown = wanted.lock().unwrap().clone();
                    page = true;
                }
            }
        }
        if page && let Some(shown) = &shown {
            page = false;
            let mut params = json!({"plugin": shown.plugin, "page": shown.page});
            if let Some((_, page)) = &held {
                params["since"] = json!(page.rev);
            }
            let result = page_from(call("ui_page", params), held.as_ref().map(|(_, page)| page));
            held = match &result {
                Ok(Some(page)) => Some((shown.clone(), page.clone())),
                _ => None,
            };
            read.page = Some((shown.clone(), result));
        }
        if colors {
            colors = false;
            // A worker just started may answer them later than the page.
            let first = read.contributions.is_some() || read.page.is_some();
            if first && !send(std::mem::take(&mut read)) {
                return;
            }
            read.colors = call("project_colors", json!({})).ok();
        }
        if teams && last_teams.elapsed() >= Duration::from_secs(1) {
            teams = false;
            last_teams = Instant::now();
            read.teams = roster(&call);
        }
        if secrets {
            secrets = false;
            // A worker that refuses, or has no secrets, has no requests here:
            // a card never answers one the chooser no longer reads.
            read.secrets = Some(
                call("secret_requests", json!({}))
                    .and_then(|reply| crate::secrets_ui::parse(&reply))
                    .unwrap_or_default(),
            );
        }
        let sent = read.contributions.is_some()
            || read.page.is_some()
            || read.colors.is_some()
            || read.teams.is_some()
            || read.secrets.is_some()
            || read.error.is_some();
        if sent && !send(read) {
            return;
        }
        // Waits for a change.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                // The clock-driven parts: who manages whom, the colours, and
                // requests that expired.
                (teams, colors, secrets) = (true, true, true);
                break;
            }
            if refresh.try_recv().is_ok() {
                (page, colors) = (true, true);
                break;
            }
            match connection.next_event(Duration::from_millis(250)) {
                Ok(Some(Event::Ui { plugin })) => {
                    contributions = true;
                    if shown.as_ref().is_some_and(|shown| shown.plugin == plugin) {
                        page = true;
                    }
                    break;
                }
                Ok(Some(Event::Canvas)) => {
                    colors = true;
                    break;
                }
                Ok(Some(Event::Secrets { changed })) => {
                    if changed.contains(&vendetta_protocol::secrets::Changed::Requests) {
                        secrets = true;
                        break;
                    }
                }
                Ok(Some(Event::Resync)) => {
                    (contributions, page, colors, teams, secrets) = (true, true, true, true, true);
                    held = None;
                    break;
                }
                Ok(Some(_)) => {
                    teams = true;
                    if last_teams.elapsed() >= Duration::from_secs(1) {
                        break;
                    }
                }
                Ok(None) => {
                    if teams && last_teams.elapsed() >= Duration::from_secs(1) {
                        break;
                    }
                }
                Err(_) => {
                    watcher = None;
                    break;
                }
            }
        }
    }
}

/// Who manages whom, from the worker's agents and then its history, so a
/// live agent's name is the one the tags use.
pub(super) fn roster(call: &dyn Fn(&str, Value) -> Result<Value, String>) -> Option<team::Roster> {
    let agents = call("list_agents", json!({})).ok()?;
    let history = call("list_history", json!({"limit": 2000})).ok()?;
    Some(team::Roster::listed(
        list(&agents["agents"])
            .iter()
            .chain(list(&history["entries"])),
    ))
}
