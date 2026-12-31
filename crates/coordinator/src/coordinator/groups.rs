//! The group chats of the owner's computers, kept here while `[features] groups` is on
//! (docs/dev/plans/groups.md). `vendetta-group-host` does the keeping; here is what it needs of the
//! coordinator: a message log of its own, apart from the workers' copies, calls to the members over
//! the links, and what happens to their workers and chats.
//!
//! The groups are the owner's alone: their app here and, over the link, on each of their computers
//! may ask for them; each of those also asks for its own people, in the groups they are in. A host that Vendetta made, an agent, another plugin and another person never.
//! Nothing here runs in a link's loop: calls go on threads of their own.

use super::{message_logs, plugins, registry::Registry, serve::Coordinator};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use vendetta_agents::agents::{
    group_calls,
    message_log::reading::{self, Source},
    staged,
};
use vendetta_group_host::{Alert, Error as GroupError, Groups, Home};
use vendetta_message_log::{Chat, Error, Log, Room};
use vendetta_protocol::{
    Event, logged_key,
    rpc::{
        Request,
        chat_log::{COORDINATOR, LogComputer},
        coordinator::{GROUP_LOG, GROUPS_PROTOCOL},
        group_chats::{GroupChat, GroupChats, OWNERS},
        group_joining::{BroughtRow, GROUP_BRING, GROUP_HAND_OVER, GroupBring, GroupHandOver},
        group_people::{ForPerson, GROUP_FOR_PERSON, GROUP_PEOPLE, WorkersPeople},
        groups::{GroupKept, GroupLeave},
    },
    worker_identity, worker_key,
};

const OFF: &str = "group_off: Group chats are switched off on the coordinator";
const STARTING: &str = "group_failed: The coordinator is still starting. Try again";
/// A call is over when it is answered or its link is; this only bounds it.
const EVER: Duration = Duration::from_secs(24 * 60 * 60);
/// The most characters that a worker takes for an alert.
const ALERT: usize = 300;
/// How often the log is tried again: soon while the process before this one still has it.
const HELD: Duration = Duration::from_millis(200);
const AGAIN: Duration = Duration::from_secs(60);

type SharedLog = Arc<Mutex<Log>>;

/// The coordinator's groups.
pub struct Kept {
    on: bool,
    state: PathBuf,
    log: Arc<OnceLock<SharedLog>>,
    groups: OnceLock<Arc<Groups<Fleet>>>,
}

impl Kept {
    pub fn new(on: bool, state: &Path) -> Self {
        Self {
            on,
            state: state.to_owned(),
            log: Arc::default(),
            groups: OnceLock::new(),
        }
    }

    pub(super) fn is_on(&self) -> bool {
        self.on
    }

    /// The groups, once they are kept.
    pub(super) fn now(&self) -> Option<&Arc<Groups<Fleet>>> {
        self.groups.get()
    }

    /// The groups, or why there are none.
    fn asked(&self) -> Result<&Arc<Groups<Fleet>>> {
        ensure!(self.on, OFF);
        self.now().context(STARTING)
    }

    /// Opens the log, unless it is open; false while another process has it. Once open it stays so
    /// here, whatever fails after that: opened a second time it would be in use, by this process.
    fn opens_log(&self, room: Room) -> vendetta_message_log::Result<bool> {
        if self.log.get().is_some() {
            return Ok(true);
        }
        match Log::open(&self.state.join("group-log"), room) {
            Err(Error::InUse) => Ok(false),
            opened => {
                let log = opened?;
                self.log.get_or_init(|| Arc::new(Mutex::new(log)));
                Ok(true)
            }
        }
    }

    /// Where the files of messages that are to come are staged.
    fn staged(&self) -> PathBuf {
        vendetta_protocol::media_folder(&self.state.join("group-files.json"))
    }
}

/// The coordinator, as the keeper of groups. A line is a worker's id.
pub(super) struct Fleet {
    coordinator: Weak<Coordinator>,
    log: Arc<OnceLock<SharedLog>>,
}

impl Fleet {
    fn with<T: Default>(&self, work: impl FnOnce(&Arc<Coordinator>) -> T) -> T {
        self.coordinator
            .upgrade()
            .map(|coordinator| work(&coordinator))
            .unwrap_or_default()
    }

    /// The agent's key as the computer that has its chat now is named in it.
    fn present(&self, agent: &str) -> String {
        self.with(|coordinator| coordinator.homes.present(agent))
            .unwrap_or_else(|| agent.to_owned())
    }
}

impl Home for Fleet {
    fn keeps(&self) -> bool {
        true
    }

    fn log(&self) -> Option<SharedLog> {
        self.log.get().cloned()
    }

    fn wrote(&self) {
        self.with(|coordinator| {
            coordinator.message_logs.tell(COORDINATOR);
            tell_computers(
                coordinator,
                &Event::ChatLog {
                    worker: COORDINATOR.into(),
                },
            );
            look_at_disk(coordinator);
        });
    }

    fn line(&self, agent: &str) -> String {
        let present = self.present(agent);
        worker_identity(&present).map_or_else(String::new, |(worker, _)| worker.to_owned())
    }

    fn listed_as(&self, agent: &str) -> String {
        vendetta_protocol::on_its_worker(agent).to_owned()
    }

    fn is_made(&self, line: &str) -> bool {
        self.with(|coordinator| coordinator.registry.provisioned(line))
    }

    fn has_people(&self, line: &str) -> bool {
        self.with(|coordinator| coordinator.registry.is_owner_worker(line))
    }

    fn has_left(&self, line: &str) -> bool {
        // While the coordinator ends, nobody left.
        self.coordinator
            .upgrade()
            .is_some_and(|coordinator| coordinator.registry.record(line).is_none())
    }

    fn ask(&self, line: &str, method: &'static str, params: Value) -> Result<Value, String> {
        let coordinator = self.coordinator.upgrade();
        let coordinator = coordinator.ok_or("The coordinator ends")?;
        // Its memberships ended with its enrollment.
        if coordinator.registry.record(line).is_none()
            && [GroupLeave::METHOD, GroupKept::METHOD].contains(&method)
        {
            return Ok(json!({}));
        }
        ask(&coordinator, line, method, params).map_err(|error| format!("{error:#}"))
    }

    fn changed(&self) {
        self.with(|coordinator| {
            coordinator.subscribers.publish(&Event::Groups);
            tell_computers(coordinator, &Event::Groups);
        });
    }

    fn alert(&self, alert: Alert) {
        self.with(|coordinator| {
            let Some((_, link)) = plugins::pick(coordinator) else {
                return;
            };
            let text = format!("{}: {}", alert.title, alert.text);
            let text = vendetta_protocol::prompt_lines::one_line(&text);
            let text = text.chars().take(ALERT).collect();
            let target = json!({"kind": "group", "name": alert.group});
            message_logs::alert(link, text, target, || {});
        });
    }
}

/// One of the keeper's calls to worker `line`, its keys as that worker's own.
fn ask(coordinator: &Coordinator, line: &str, method: &str, mut params: Value) -> Result<Value> {
    let asked = params["agent"].as_str().map(str::to_owned);
    let own = asked.as_deref().map(vendetta_protocol::on_its_worker);
    if let Some(own) = own {
        params["agent"] = own.into();
    }
    let link = coordinator.router.link(line)?;
    let mut answer = (link.lease_for_caller(true)?).call(method, params, EVER)?;
    let now = answer["conversation"].as_str().unwrap_or_default();
    if !now.is_empty() {
        answer["conversation"] = match (&asked, own) {
            // The same one, also where its key here names the computer it was on before.
            (Some(asked), Some(own)) if own == now => asked.clone().into(),
            _ => worker_key(line, now)
                .context("Its worker names no conversation")?
                .into(),
        };
    }
    Ok(answer)
}

/// Whether worker `id` is the owner's, and may know that there are groups.
fn is_told(registry: &Registry, id: &str) -> bool {
    registry.is_owner_worker(id) && registry.speaks(id, GROUPS_PROTOCOL)
}

fn tell_computers(coordinator: &Coordinator, event: &Event) {
    for (id, _, link) in coordinator.router.all() {
        if is_told(&coordinator.registry, &id) {
            link.event(event);
        }
    }
}

fn look_at_disk(coordinator: &Coordinator) {
    message_logs::look_at_disk(coordinator, || {
        plugins::pick(coordinator).map(|(_, link)| link)
    });
}

/// Keeps the groups from now on, on threads of its own. The process before this one may still have
/// the log: nothing is read or asked until it let go.
pub(super) fn start(coordinator: &Arc<Coordinator>) -> std::io::Result<()> {
    if !coordinator.groups.on {
        return Ok(());
    }
    let coordinator = Arc::downgrade(coordinator);
    vendetta_instance::Builder::new()
        .name("coordinator groups".into())
        .spawn(move || {
            let mut said = false;
            while let Some(coordinator) = coordinator.upgrade() {
                let rest = match keep(&coordinator) {
                    Ok(true) => return,
                    Ok(false) => HELD,
                    Err(error) => {
                        if !std::mem::replace(&mut said, true) {
                            eprintln!("Coordinator: the group chats can't be kept now: {error:#}");
                        }
                        vendetta_protocol::timer("GROUP_LOG_AGAIN", AGAIN)
                    }
                };
                drop(coordinator);
                if super::serve::stopping().is_some() || vendetta_instance::ended() {
                    return;
                }
                std::thread::sleep(rest);
            }
        })
        .map(drop)
}

/// Opens what is not open yet; false while another process has it. Without the log the groups are
/// listed all the same, and say that they can't be used.
fn keep(coordinator: &Arc<Coordinator>) -> Result<bool> {
    let kept = &coordinator.groups;
    let opened = kept.opens_log(coordinator.message_logs.room());
    if let Ok(false) = opened {
        return Ok(false);
    }
    let groups = match kept.now() {
        Some(groups) => groups,
        None => {
            let fleet = Fleet {
                coordinator: Arc::downgrade(coordinator),
                log: kept.log.clone(),
            };
            let groups = Groups::start(fleet, kept.state.join("groups"))?;
            kept.groups.get_or_init(|| groups)
        }
    };
    groups.log_opened();
    // Those that linked before there was a keeper.
    for (id, ..) in coordinator.router.all() {
        linked(coordinator, &id);
    }
    opened?;
    Ok(true)
}

/// Worker `id` can be asked from now on.
pub(super) fn linked(coordinator: &Coordinator, id: &str) {
    if let Some(groups) = coordinator.groups.now() {
        groups.connected(id);
        listed(coordinator, id);
    }
}

/// Worker `id` told its agents anew.
pub(super) fn listed(coordinator: &Coordinator, id: &str) {
    if let Some(groups) = coordinator.groups.now().filter(|groups| groups.waits())
        && let Some(last) = coordinator.router.last_agents(id)
    {
        groups.listed(id, &last.agents);
    }
}

/// Whether a group waits for something of its members.
pub(super) fn waits(coordinator: &Coordinator) -> bool {
    (coordinator.groups.now()).is_some_and(|groups| groups.waits())
}

/// The copy of worker `id`'s log has new rows of these chats.
pub(super) fn logs_grew(coordinator: &Coordinator, id: &str, chats: &[(i64, Chat)]) {
    let keys = chats.iter().filter_map(|(_, chat)| {
        let conversation = chat.conversation.as_deref()?;
        Some(logged_key(&chat.harness, conversation))
    });
    let keys: Vec<_> = keys.collect();
    if let Some(groups) = coordinator.groups.now().filter(|_| !keys.is_empty()) {
        groups.grew(id, &keys);
    }
}

/// A worker is enrolled no more: its agents are no members. The groups stay.
pub(super) fn worker_left(coordinator: &Coordinator) {
    if let Some(groups) = coordinator.groups.now() {
        groups.workers_left();
    }
}

/// Worker `id` deleted these conversations, by its own keys.
pub(super) fn chats_deleted(
    coordinator: &Coordinator,
    id: &str,
    chats: impl IntoIterator<Item = String>,
) {
    if let Some(groups) = coordinator.groups.now() {
        groups.gone(id, chats);
    }
}

/// The owner's call `method`, asked at the app here or, over its link, at that of worker `from`,
/// where the agents of that worker go by their own keys.
pub(super) fn answer(
    coordinator: &Coordinator,
    from: Option<&str>,
    method: &str,
    mut params: Value,
) -> Result<Value> {
    let groups = coordinator.groups.asked()?;
    if method == "group_send" {
        look_at_disk(coordinator);
    }
    let known: Vec<String> = match params["group"].as_str() {
        Some(id) => (groups.list()?.groups.iter())
            .filter(|group| group.id == id)
            .flat_map(|group| group.members.iter().map(|member| member.agent.clone()))
            .collect(),
        None => Vec::new(),
    };
    let name = |agent: &mut Value| -> Result<()> {
        let Some(asked) = agent.as_str() else {
            return Ok(());
        };
        *agent = key_of(coordinator, from, &known, asked)?.into();
        Ok(())
    };
    match method {
        "group_add" => name(&mut params["agent"])?,
        "group_add_person" if !params["worker"].is_string() => {
            // Those of the worker whose people that app lists.
            let worker = match from {
                Some(from) => Some(from.to_owned()),
                None => plugins::pick(coordinator).map(|(id, _)| id),
            };
            let worker = worker.context("group_unreachable: No computer can be asked now")?;
            params["worker"] = worker.into();
        }
        "group_create" => {
            for agent in params["agents"].as_array_mut().into_iter().flatten() {
                name(&mut agent["agent"])?;
            }
        }
        _ => {}
    }
    let answer = group_calls::answer(groups, &coordinator.groups.staged(), method, params)?;
    let shown = |group: &mut GroupChat| {
        for member in &mut group.members {
            if let Some(present) = coordinator.homes.present(&member.agent) {
                member.agent = present;
            }
            if let Some((worker, own)) = worker_identity(&member.agent)
                && Some(worker) == from
            {
                member.agent = own.to_owned();
            }
        }
    };
    Ok(match method {
        "group_list" => {
            let mut all: GroupChats = serde_json::from_value(answer)?;
            all.groups.iter_mut().for_each(shown);
            serde_json::to_value(all)?
        }
        "group_delete" | "group_attach" | "group_send" => answer,
        _ => {
            let mut group: GroupChat = serde_json::from_value(answer)?;
            shown(&mut group);
            serde_json::to_value(group)?
        }
    })
}

/// The key of the agent that `asked` names: that of the member it is already, where its chat moved
/// since, too.
fn key_of(
    coordinator: &Coordinator,
    from: Option<&str>,
    known: &[String],
    asked: &str,
) -> Result<String> {
    let key = match (worker_identity(asked), from) {
        (None, Some(from)) => worker_key(from, asked),
        _ => Some(asked.to_owned()),
    };
    let key = key
        .map(|key| coordinator.homes.present(&key).unwrap_or(key))
        .filter(|key| {
            worker_identity(key).is_some_and(|(id, _)| coordinator.registry.record(id).is_some())
        });
    let Some(key) = key else {
        bail!("group_no_member: {asked}: gone: Its chat is not there");
    };
    let mut known = known.iter();
    let member = known.find(|one| coordinator.homes.present(one).as_ref() == Some(&key));
    Ok(member.cloned().unwrap_or(key))
}

/// Worker `id` brings a group that it kept itself until it joined.
fn brought(coordinator: &Coordinator, id: &str, method: &str, params: Value) -> Result<Value> {
    let groups = coordinator.groups.asked()?;
    let known = |worker: &str| {
        // One of an enrollment that is over, on its way since.
        ensure!(worker == id, "group_failed: It is another worker's");
        Ok(())
    };
    let wrong = || format!("group_invalid: {method} takes other parameters");
    if method == GROUP_HAND_OVER {
        let asked: GroupHandOver = serde_json::from_value(params).map_err(|_| anyhow!(wrong()))?;
        known(&asked.worker)?;
        return Ok(serde_json::to_value(groups.take(&asked)?)?);
    }
    let asked: GroupBring = serde_json::from_value(params).map_err(|_| anyhow!(wrong()))?;
    known(&asked.worker)?;
    look_at_disk(coordinator);
    let folder = coordinator.groups.staged();
    let paths = |row: &BroughtRow| -> Vec<String> {
        row.files.iter().map(|file| file.path.clone()).collect()
    };
    let brought = groups.bring(&asked, |row| {
        let mut files = staged::read(&folder, &paths(row)).map_err(|_| GroupError::Failed)?;
        for (file, said) in files.iter_mut().zip(&row.files) {
            file.media_type.clone_from(&said.media_type);
        }
        Ok(files)
    })?;
    // The log has them: they would take the room of the next.
    for row in &asked.rows {
        staged::forget(&folder, &paths(row));
    }
    Ok(serde_json::to_value(brought)?)
}

/// What worker `id` asks for its owner's app: the links' policy let it.
pub(super) fn call(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    mut params: Value,
) -> Result<Value> {
    if OWNERS.contains(&method) {
        return answer(coordinator, Some(id), method, params);
    }
    if [GROUP_BRING, GROUP_HAND_OVER].contains(&method) {
        return brought(coordinator, id, method, params);
    }
    if method == GROUP_FOR_PERSON {
        let asked: ForPerson = serde_json::from_value(params)
            .map_err(|_| anyhow!("group_invalid: {method} takes other parameters"))?;
        let groups = coordinator.groups.asked()?;
        return group_calls::answer_person(groups, id, asked.person, &asked.method, asked.params);
    }
    if method == GROUP_PEOPLE {
        let now: WorkersPeople = serde_json::from_value(params)?;
        let groups = coordinator.groups.asked()?;
        ensure!(
            groups.people_are(id, &now.people, now.as_of_ms),
            "group_failed: Someone who was removed may still be in a group. Tell it again"
        );
        return Ok(json!({}));
    }
    ensure!(
        method == GROUP_LOG,
        "Unknown method {method} on the coordinator's link"
    );
    let asked = params["method"].as_str().unwrap_or_default().to_owned();
    let params = params["params"].take();
    match asked.as_str() {
        "chat_log" => Ok(serde_json::to_value(log(coordinator).context(OFF)?)?),
        _ => {
            ensure!(
                reading::worker(&params) == COORDINATOR,
                "owner_only: a computer's copy is read at the coordinator's own app"
            );
            read(coordinator, &asked, params)
        }
    }
}

/// The coordinator's own log, among those its owner reads; none while groups are off.
pub(super) fn log(coordinator: &Coordinator) -> Option<LogComputer> {
    coordinator.groups.on.then(|| {
        let at = (coordinator.groups.log.get()).and_then(|log| {
            let log = reading::wait(log).ok()?;
            Source::Keeper(&log).place().ok()
        });
        LogComputer {
            worker: COORDINATOR.into(),
            failed: at.is_none(),
            at: at.flatten(),
            as_of_ms: None,
            earlier: 0,
        }
    })
}

/// One of `chat_log_*` from the coordinator's own log.
pub(super) fn read(coordinator: &Coordinator, method: &str, params: Value) -> Result<Value> {
    ensure!(coordinator.groups.on, OFF);
    let log = coordinator.groups.log.get();
    let log = reading::wait(log.context(STARTING)?)?;
    reading::answer(&Source::Keeper(&log), method, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_that_is_open_here_is_not_in_use_at_the_next_try() {
        let state = tempfile::tempdir().unwrap();
        let room = Room {
            accept: 0,
            delete: 0,
        };
        let kept = Kept::new(true, state.path());
        assert!(kept.opens_log(room).unwrap());
        assert!(kept.opens_log(room).unwrap(), "what came after it failed");
        let next = Kept::new(true, state.path());
        assert!(!next.opens_log(room).unwrap(), "another still has it");
        drop(kept);
        assert!(next.opens_log(room).unwrap());
    }
}
