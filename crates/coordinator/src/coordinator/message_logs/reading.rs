//! The owner's app reads the copies here, whether or not a computer is linked: on a connection of
//! its own, which goes to no worker. No other plugin, person or worker does.

use super::{MessageLogs, lock};
use crate::coordinator::{groups, plugins::Taken, serve::Coordinator, waiting_deletions};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};
use vendetta_agents::agents::message_log::reading::{Source, answer, worker};
use vendetta_message_log::Error;
use vendetta_protocol::{
    Event, Frame, Subscribe, Topic, Welcome,
    rpc::{
        chat_log::{COORDINATOR, ChatLog, ChatLogs, LogComputer},
        coordinator::WorkerState,
        deletions::DELETED_LATER,
        teams::{AgentDeleted, DeleteAgent},
    },
    worker_identity,
};

/// The name in the hello of the app's connections that read the copies.
pub(crate) const READER: &str = "message-log";
/// How long a worker has to delete an agent: it may have to stop it first.
const DELETE: Duration = Duration::from_secs(120);

/// Which copies have something new, for each connection that follows them.
#[derive(Default)]
pub(super) struct Readers {
    next: AtomicU64,
    news: Mutex<HashMap<u64, BTreeSet<String>>>,
    woken: Condvar,
}

impl Readers {
    pub(super) fn tell(&self, worker: &str) {
        for news in lock(&self.news).values_mut() {
            news.insert(worker.to_owned());
        }
        self.woken.notify_all();
    }

    fn add(&self) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.news).insert(id, BTreeSet::new());
        id
    }

    fn remove(&self, id: u64) {
        lock(&self.news).remove(&id);
        self.woken.notify_all();
    }

    /// Waits for news; none once the connection ended.
    fn wait(&self, id: u64) -> Option<BTreeSet<String>> {
        let quiet = |news: &mut HashMap<u64, BTreeSet<String>>| {
            news.get(&id).is_some_and(BTreeSet::is_empty)
        };
        let mut news = (self.woken)
            .wait_while(lock(&self.news), quiet)
            .unwrap_or_else(|poison| poison.into_inner());
        news.get_mut(&id).map(std::mem::take)
    }
}

/// One such connection, whose hello was request `id`.
pub(crate) fn serve(coordinator: &Coordinator, id: u64, (mut reader, writer): Taken) -> Result<()> {
    let send = |frame: &Frame| vendetta_protocol::write_frame(&mut *lock(&writer), frame);
    let welcome = Welcome {
        protocol: vendetta_protocol::PROTOCOL,
        tmux_socket: Default::default(),
        build: Default::default(),
    };
    send(&Frame::response(id, Ok(serde_json::to_value(welcome)?), ""))?;
    let logs = &coordinator.message_logs;
    let mut following = None;
    while let Ok(Some(Frame::Request { id, method, params })) =
        vendetta_protocol::read_frame(&mut reader)
    {
        let result = match method.as_str() {
            "subscribe" => serde_json::from_value(params).map_err(Into::into).and_then(
                |Subscribe { topics }| {
                    ensure!(topics == [Topic::ChatLog], "Only chat_log is told here");
                    if following.is_none() {
                        following = Some(follow(logs, writer.clone())?);
                    }
                    Ok(json!({}))
                },
            ),
            "delete_agent" => delete(coordinator, params),
            "chat_log" => computers(coordinator, params),
            _ => read(coordinator, &method, params),
        };
        if send(&Frame::response(id, result, "The answer is too large")).is_err() {
            break;
        }
    }
    let _ = lock(&writer).shutdown(std::net::Shutdown::Both);
    if let Some((id, thread)) = following {
        logs.readers.remove(id);
        let _ = thread.join();
    }
    Ok(())
}

/// Tells `writer` which copies have something new, on a thread of its own: no worker waits for it.
fn follow(
    logs: &Arc<MessageLogs>,
    writer: Arc<Mutex<std::os::unix::net::UnixStream>>,
) -> Result<(u64, std::thread::JoinHandle<()>)> {
    let id = logs.readers.add();
    let of = logs.clone();
    let spawned = vendetta_instance::Builder::new()
        .name("coordinator log news".into())
        .spawn(move || {
            while let Some(news) = of.readers.wait(id) {
                for worker in news {
                    let event = Frame::Event {
                        seq: 0,
                        event: Event::ChatLog { worker },
                    };
                    if vendetta_protocol::write_frame(&mut *lock(&writer), &event).is_err() {
                        return;
                    }
                }
            }
        });
    match spawned {
        Ok(thread) => Ok((id, thread)),
        Err(error) => {
            logs.readers.remove(id);
            Err(error.into())
        }
    }
}

/// The workers with a copy here, also those that left the fleet since.
fn computers(coordinator: &Coordinator, params: Value) -> Result<Value> {
    let ChatLog { people } = serde_json::from_value(params)?;
    ensure!(
        !people,
        "What people share is read at the worker they share it with"
    );
    let logs = &coordinator.message_logs;
    let listed = coordinator.registry.list();
    let mut computers = Vec::new();
    for worker in copied(logs)? {
        let known = listed.iter().find(|known| known.id == worker);
        let as_of_ms = match known {
            Some(known) if known.state == WorkerState::Linked => None,
            Some(known) => Some(known.last_seen_ms),
            None => Some(changed_ms(logs, &worker)),
        };
        let at = logs.with(&worker, |copied| {
            let source = Source::Copy(copied);
            Ok((source.place()?, source.earlier()?))
        });
        if let Err(error) = &at {
            eprintln!("Coordinator: worker {worker}'s message log copy can't be read: {error}");
        }
        let failed = at.is_err();
        let (at, earlier) = at.unwrap_or_default();
        computers.push(LogComputer {
            worker,
            as_of_ms,
            failed,
            at,
            earlier,
        });
    }
    computers.extend(groups::log(coordinator));
    Ok(serde_json::to_value(ChatLogs { computers })?)
}

/// A name that is none here makes no copy.
pub(super) fn known(logs: &MessageLogs, worker: &str) -> Result<()> {
    ensure!(
        copied(logs)?.iter().any(|known| known == worker),
        "There is no copy of that computer's chats"
    );
    Ok(())
}

fn copied(logs: &MessageLogs) -> Result<Vec<String>> {
    let mut workers = Vec::new();
    for folder in std::fs::read_dir(&logs.folder)? {
        let folder = folder?;
        if folder.file_type()?.is_dir()
            && let Ok(name) = folder.file_name().into_string()
        {
            workers.push(name);
        }
    }
    workers.sort();
    Ok(workers)
}

/// When its copy last changed.
fn changed_ms(logs: &MessageLogs, worker: &str) -> i64 {
    let changed = std::fs::metadata(logs.folder.join(worker)).and_then(|copy| copy.modified());
    let since = changed
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_millis() as i64)
}

fn read(coordinator: &Coordinator, method: &str, params: Value) -> Result<Value> {
    let logs = &coordinator.message_logs;
    let worker = worker(&params).to_owned();
    if worker == COORDINATOR {
        return groups::read(coordinator, method, params);
    }
    known(logs, &worker)?;
    logs.with(&worker, |copied| {
        answer(&Source::Copy(copied), method, params)
            .map(Ok)
            .or_else(|error| {
                error
                    .downcast::<Error>()
                    .map_or_else(|other| Ok(Err(other)), Err)
            })
    })?
}

/// `delete_agent`: at its worker, which alone can say whether it is at work, once that is back when it
/// is off; and here, what that has no more.
fn delete(coordinator: &Coordinator, params: Value) -> Result<Value> {
    let asked: DeleteAgent = serde_json::from_value(params)?;
    let (id, agent) = worker_identity(&asked.agent).context("It names no worker's agent")?;
    let logs = &coordinator.message_logs;
    if let Ok(link) = coordinator.router.link(id) {
        let answer = link
            .lease()?
            .call("delete_agent", json!({ "agent": agent }), DELETE);
        match answer {
            Err(error) if error.to_string().starts_with("unknown_agent") => {}
            answer => {
                let answer: AgentDeleted = serde_json::from_value(answer?)?;
                return Ok(serde_json::to_value(AgentDeleted {
                    agent: asked.agent.clone(),
                    ..answer
                })?);
            }
        }
    } else if coordinator.registry.is_owner_worker(id) {
        return Ok(serde_json::to_value(AgentDeleted {
            agent: asked.agent.clone(),
            reason: Some(DELETED_LATER.into()),
            deletion: Some(waiting_deletions::ask(coordinator, &asked)?),
            ..Default::default()
        })?);
    }
    if !copied(logs)?.iter().any(|copied| copied == id) {
        bail!("unknown_agent: Unknown agent {}", asked.agent);
    }
    waiting_deletions::forget(coordinator, &asked.agent)?;
    Ok(serde_json::to_value(AgentDeleted {
        agent: asked.agent.clone(),
        deleted: true,
        ..Default::default()
    })?)
}
