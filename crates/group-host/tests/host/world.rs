//! A process that keeps groups, made up but for its log and files: agents that answer as their
//! worker would, and what the owner is told.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use vendetta_group_host::{Alert, Groups, Home, Message, PersonIs, not_over_in};
use vendetta_instance::Instance;
use vendetta_message_log::{Log, Room, Row};
use vendetta_protocol::{
    conversation_key, on_its_worker,
    rpc::group_chats::{GroupAgent, GroupAsk, GroupChat, HARNESS},
    worker_identity, worker_key,
};

pub const ID: &str = "00000000000000aa";

#[derive(Default)]
pub struct Agent {
    /// The worker it runs on.
    pub line: String,
    /// The number it is a member as.
    pub member: Option<u64>,
    pub sandbox: Option<String>,
    pub no_member: Option<&'static str>,
    /// Its turns, in order: how each stands.
    pub turns: Vec<Turn>,
}

#[derive(Clone)]
pub struct Turn {
    pub id: String,
    pub prompt: String,
    pub state: &'static str,
    pub reply: Option<String>,
    pub waits_for: Option<&'static str>,
}

#[derive(Default)]
pub struct World {
    pub log: Option<Arc<Mutex<Log>>>,
    pub agents: BTreeMap<String, Agent>,
    /// The people here, and when each was made.
    pub people: BTreeMap<String, i64>,
    /// The workers that left for good.
    pub left: BTreeSet<String>,
    /// The worker answers nothing.
    pub down: bool,
    /// The groups are kept elsewhere now.
    pub elsewhere: bool,
    /// The answer to the next call of this method is lost on its way, the call is not.
    pub lose: Option<&'static str>,
    /// The next call of this method is refused so.
    pub refuse: Option<(&'static str, &'static str)>,
    /// Calls of this method stay without an answer, and do nothing, for as long as it stands here.
    pub hangs: Option<&'static str>,
    /// Such calls are taken up after that, however late.
    pub late: bool,
    pub calls: Vec<(&'static str, Value)>,
    /// The worker each went to.
    pub asked_at: Vec<String>,
    pub alerts: Vec<Alert>,
    pub changes: usize,
    /// The bytes of all files that members were given.
    pub staged: Vec<u8>,
    /// Who keeps the memberships here: a coordinator by the id it knows this worker by, or nobody
    /// but this worker.
    pub keeper: Option<String>,
    /// Of a coordinator: its worker, and where that has its groups.
    pub worker: Option<(Shared, PathBuf)>,
}

pub type Shared = Arc<(Mutex<World>, Condvar)>;

pub struct Desk(Shared);

impl Desk {
    fn tell(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.0.0.lock().unwrap());
        self.0.1.notify_all();
    }
}

impl Home for Desk {
    fn keeps(&self) -> bool {
        !self.0.0.lock().unwrap().elsewhere
    }

    fn log(&self) -> Option<Arc<Mutex<Log>>> {
        self.0.0.lock().unwrap().log.clone()
    }

    fn wrote(&self) {}

    fn line(&self, agent: &str) -> String {
        if let Some((worker, _)) = worker_identity(agent) {
            return worker.to_owned();
        }
        let world = self.0.0.lock().unwrap();
        (world.agents.get(agent)).map_or_else(String::new, |agent| agent.line.clone())
    }

    fn listed_as(&self, agent: &str) -> String {
        agent.to_owned()
    }

    fn is_made(&self, line: &str) -> bool {
        line.starts_with("made")
    }

    fn has_people(&self, line: &str) -> bool {
        !line.starts_with("made")
    }

    fn has_left(&self, line: &str) -> bool {
        self.0.0.lock().unwrap().left.contains(line)
    }

    fn ask(&self, line: &str, method: &'static str, params: Value) -> Result<Value, String> {
        let mut world = self.0.0.lock().unwrap();
        world.calls.push((method, params.clone()));
        world.asked_at.push(line.to_owned());
        if world.hangs == Some(method) {
            self.0.1.notify_all();
            let hangs = |world: &mut World| world.hangs == Some(method);
            world = self.0.1.wait_while(world, hangs).unwrap();
            if !world.late {
                return Err("the link dropped".into());
            }
        }
        let answer = match world.worker.clone() {
            Some((worker, folder)) => {
                drop(world);
                let answer = asked_over(&worker, &folder, line, method, params);
                worker.1.notify_all();
                answer
            }
            None => {
                let answer = world.answer(None, method, &params);
                drop(world);
                answer
            }
        };
        self.0.1.notify_all();
        answer
    }

    fn changed(&self) {
        self.tell(|world| world.changes += 1);
    }

    fn alert(&self, alert: Alert) {
        self.tell(|world| world.alerts.push(alert));
    }
}

/// The coordinator's call to the worker it knows as `line`, which answers as `group_kept` does in
/// `src/control/methods/groups.rs`.
fn asked_over(
    worker: &Shared,
    folder: &Path,
    line: &str,
    method: &'static str,
    mut params: Value,
) -> Result<Value, String> {
    let mut world = worker.0.lock().unwrap();
    if method == "group_kept" {
        let named = params["groups"].as_array().unwrap().contains(&json!(ID));
        let own = not_over_in(folder, line).unwrap();
        let ends = !named && !own.contains_key(ID) && world.keeper.as_deref() == Some(line);
        if ends {
            let agents = world.agents.values_mut();
            agents.for_each(|agent| agent.member = None);
        }
        return match !named && own.get(ID) == Some(&true) {
            true => Err("group_failed: it is being handed over".into()),
            false => Ok(json!({})),
        };
    }
    if let Some(agent) = params["agent"].as_str() {
        params["agent"] = on_its_worker(agent).into();
    }
    let mut answer = world.answer(Some(line), method, &params)?;
    if let Some(now) = answer["conversation"].as_str() {
        answer["conversation"] = worker_key(line, now).into();
    }
    Ok(answer)
}

impl World {
    fn answer(
        &mut self,
        by: Option<&str>,
        method: &'static str,
        params: &Value,
    ) -> Result<Value, String> {
        if by != self.keeper.as_deref() {
            return Err("group_member: another keeps it".into());
        }
        if self.down {
            return Err("no link".into());
        }
        if let Some((_, said)) = self.refuse.take_if(|(of, _)| *of == method) {
            return Err(said.into());
        }
        let came = self.answer_of(method, params);
        if self.lose.take_if(|lost| *lost == method).is_some() {
            return Err("the link dropped".into());
        }
        came
    }

    fn answer_of(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        if method == "group_kept" {
            let groups = params["groups"].as_array().unwrap();
            if !groups.contains(&json!(ID)) {
                self.agents
                    .values_mut()
                    .for_each(|agent| agent.member = None);
            }
            return Ok(json!({}));
        }
        if method == "group_leave" {
            assert!(params.get("agent").is_none());
            let agents = self.agents.values_mut();
            for agent in agents.filter(|agent| agent.member == params["no"].as_u64()) {
                agent.member = None;
            }
            return Ok(json!({}));
        }
        if method == "group_person" {
            let name = params["person"].as_str().unwrap();
            let made = self.people.get(name);
            let made = made.ok_or("group_no_person: no such person")?;
            let shown = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
            return Ok(json!({"name": name, "display_name": shown, "created_ms": made}));
        }
        let key = params["agent"].as_str().unwrap();
        let agent = self.agents.get_mut(key).ok_or("no such agent")?;
        if method == "group_member" {
            if let Some(reason) = agent.no_member {
                return Ok(json!({"ok": false, "reason": reason}));
            }
            if let Some(join) = params.get("join") {
                agent.member = join["no"].as_u64();
            }
            let place = match &agent.sandbox {
                Some(name) => json!({"kind": "sandbox", "name": name, "created_ms": 5}),
                None => json!({"kind": "own"}),
            };
            return Ok(json!({
                "ok": true, "name": agent_name(key), "harness": "test",
                "conversation": key, "place": place,
            }));
        }
        if agent.member != params["no"].as_u64() {
            return Err("group_member: not this one".into());
        }
        if method == "group_file" {
            if agent.sandbox.is_some() {
                return Err("sandbox_unsupported: no files".into());
            }
            let piece = STANDARD.decode(params["file"]["data"].as_str().unwrap());
            let piece = piece.unwrap();
            let end = params["file"]["offset"].as_u64().unwrap() + piece.len() as u64;
            self.staged.extend(piece);
            let whole = params["file"]["size"] == end;
            let path = whole.then(|| {
                let extension = params["file"]["extension"].as_str().unwrap();
                format!("/files/{}.{extension}", self.staged.len())
            });
            return Ok(json!({"id": "", "upload": "u", "path": path}));
        }
        let id = params["turn"].as_str().unwrap();
        let there = agent.turns.iter().position(|turn| turn.id == id);
        let at = match (there, method) {
            (Some(at), _) => at,
            (None, "group_turn") => {
                agent.turns.push(Turn {
                    id: id.into(),
                    prompt: params["text"].as_str().unwrap().into(),
                    state: "running",
                    reply: None,
                    waits_for: None,
                });
                agent.turns.len() - 1
            }
            (None, _) => return Ok(json!({"state": "unknown", "conversation": key})),
        };
        let turn = &mut agent.turns[at];
        if method == "group_stop" {
            let waits = turn.state == "waiting";
            turn.state = if waits { "cancelled" } else { "over" };
            return Ok(json!({"state": if waits { "cancelled" } else { "given" }}));
        }
        let have = params
            .get("have")
            .is_some_and(|have| have.as_array() == Some(&vec![json!("r")]));
        let replies: Vec<Value> = (turn.reply.iter().filter(|_| !have))
            .map(|text| json!({"part": "r", "at_ms": 7, "text": text}))
            .collect();
        Ok(json!({
            "state": turn.state, "conversation": key, "replies": replies,
            "closed": turn.state == "over", "waits_for": turn.waits_for,
        }))
    }

    pub fn count(&self, method: &str) -> usize {
        self.calls.iter().filter(|(of, _)| *of == method).count()
    }
}

/// The process, and the folder that outlives it.
pub struct Life {
    pub folder: tempfile::TempDir,
    pub shared: Shared,
    pub groups: Arc<Groups<Desk>>,
    pub instance: Arc<Instance>,
}

impl Life {
    /// With agents of these names, none of them in a group.
    pub fn of(names: &[&str]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let shared = Shared::default();
        for name in names {
            let agents = &mut shared.0.lock().unwrap().agents;
            agents.insert(key(name), Agent::default());
        }
        let instance = Self::instance();
        shared.0.lock().unwrap().log = Some(open(&folder, 0));
        let groups = Self::begin(&folder, &shared, &instance);
        Self {
            folder,
            shared,
            groups,
            instance,
        }
    }

    /// With all of them in a group, each asked to join.
    pub fn group_of(names: &[&str]) -> Self {
        let life = Self::of(names);
        life.create(names).unwrap();
        life.until(|world| world.agents.values().all(|agent| agent.member.is_some()));
        life
    }

    fn instance() -> Arc<Instance> {
        let instance = Instance::new("groups");
        // What a test waits for is told; only what it is about has a timer.
        instance.set_var("VENDETTA_TEST_GROUP_RETRY_MS", "20");
        instance.set_var("VENDETTA_TEST_GROUP_AGAIN_MS", "600000");
        instance.set_var("VENDETTA_TEST_GROUP_RARELY_MS", "600000");
        instance
    }

    fn begin(
        folder: &tempfile::TempDir,
        shared: &Shared,
        instance: &Arc<Instance>,
    ) -> Arc<Groups<Desk>> {
        let folder = folder.path().join("groups");
        let groups = instance.run(|| Groups::start(Desk(shared.clone()), folder).unwrap());
        groups.connected("");
        groups
    }

    /// The process ends and another one begins.
    pub fn restarts(&mut self) {
        self.dies();
        self.lives();
    }

    pub fn dies(&mut self) {
        self.instance.end();
        // Wakes the thread, which sees that it is over.
        self.groups.connected("");
        self.shared.0.lock().unwrap().log = None;
    }

    pub fn lives(&mut self) {
        self.opens_log(0);
        self.instance = Self::instance();
        self.groups = Self::begin(&self.folder, &self.shared, &self.instance);
    }

    /// The log opens and leaves `room` bytes of the disk.
    pub fn opens_log(&self, room: u64) {
        self.shared.0.lock().unwrap().log = None;
        self.shared.0.lock().unwrap().log = Some(open(&self.folder, room));
        self.groups.log_opened();
    }

    /// Asks for something as the owner, in this process.
    pub fn ask<T>(&self, ask: impl FnOnce(&Groups<Desk>) -> T) -> T {
        self.instance.run(|| ask(&self.groups))
    }

    pub fn create(&self, names: &[&str]) -> Result<GroupChat, vendetta_group_host::Error> {
        let agents: Vec<GroupAgent> = names.iter().map(|name| agent(name)).collect();
        self.ask(|groups| groups.create(ID, "Release", &agents))
    }

    pub fn send(&self, text: &str) -> i64 {
        self.try_send(&format!("c{}", self.rows().len()), text)
            .unwrap()
    }

    pub fn try_send(&self, id: &str, text: &str) -> Result<i64, vendetta_group_host::Error> {
        let message = self.message(id, text);
        self.ask(|groups| groups.send(ID, message))
    }

    pub fn message(&self, id: &str, text: &str) -> Message {
        Message {
            client_id: id.into(),
            text: text.into(),
            re: None,
            files: Vec::new(),
        }
    }

    /// Who a person of this worker is.
    pub fn person(&self, worker: &str, name: &str, created_ms: i64) -> PersonIs {
        PersonIs {
            worker: worker.into(),
            name: name.into(),
            created_ms,
        }
    }

    pub fn until(&self, is: impl Fn(&World) -> bool) {
        let world = self.shared.0.lock().unwrap();
        let (world, timeout) = (self.shared.1)
            .wait_timeout_while(world, Duration::from_secs(20), |world| !is(world))
            .unwrap();
        let calls: Vec<_> = world.calls.iter().map(|(method, _)| method).collect();
        assert!(!timeout.timed_out(), "never so, after {calls:?}");
    }

    /// Waits until the group is as `is` says.
    pub fn until_group(&self, is: impl Fn(&GroupChat) -> bool) -> GroupChat {
        let mut world = self.shared.0.lock().unwrap();
        loop {
            let seen = world.changes;
            drop(world);
            let group = self.group();
            if is(&group) {
                return group;
            }
            let waited = (self.shared.1)
                .wait_timeout_while(
                    self.shared.0.lock().unwrap(),
                    Duration::from_secs(20),
                    |world| world.changes == seen,
                )
                .unwrap();
            assert!(!waited.1.timed_out(), "it stays {group:?}");
            world = waited.0;
        }
    }

    /// Waits until the groups took up all they were answered, which nobody is told of.
    pub fn until_nothing_waits(&self) {
        let limit = Instant::now() + Duration::from_secs(20);
        while self.groups.waits() {
            assert!(Instant::now() < limit, "it waits on: {:?}", self.group());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn group(&self) -> GroupChat {
        let groups = self.groups.list().unwrap().groups;
        groups.into_iter().find(|group| group.id == ID).unwrap()
    }

    pub fn asks(&self) -> Vec<GroupAsk> {
        self.group().asks
    }

    /// The agent's last turn ends with this reply, and its worker lists it anew.
    pub fn replies(&self, name: &str, text: &str) {
        self.with_turn(name, |turn| {
            turn.state = "over";
            turn.reply = Some(text.into());
        });
        self.listed(name, "idle");
    }

    pub fn with_turn(&self, name: &str, change: impl FnOnce(&mut Turn)) {
        let mut world = self.shared.0.lock().unwrap();
        let agent = world.agents.get_mut(&key(name)).unwrap();
        change(agent.turns.last_mut().unwrap());
    }

    pub fn listed(&self, name: &str, state: &str) {
        let agent = json!({"conversation_key": key(name), "state": state});
        self.groups.listed("", &[agent]);
    }

    /// Waits until the agent has `count` turns, and gives the last one's prompt.
    pub fn asked(&self, name: &str, count: usize) -> String {
        let key = key(name);
        self.until(|world| world.agents[&key].turns.len() >= count);
        let world = self.shared.0.lock().unwrap();
        assert_eq!(world.agents[&key].turns.len(), count);
        world.agents[&key].turns[count - 1].prompt.clone()
    }

    pub fn rows(&self) -> Vec<Row> {
        let log = self.shared.0.lock().unwrap().log.clone().unwrap();
        let log = log.lock().unwrap();
        let chat = log.chat_of(HARNESS, ID).unwrap();
        chat.map_or_else(Vec::new, |chat| {
            log.page(&chat.id, None, 1000).unwrap().rows
        })
    }

    pub fn words(&self) -> Vec<String> {
        let rows = self.rows().into_iter().map(|row| row.text);
        rows.filter(|text| !text.is_empty()).collect()
    }

    pub fn alerts(&self) -> Vec<String> {
        let world = self.shared.0.lock().unwrap();
        world
            .alerts
            .iter()
            .map(|alert| alert.text.clone())
            .collect()
    }

    pub fn file(&self) -> PathBuf {
        self.folder.path().join("groups").join(format!("{ID}.json"))
    }

    pub fn calls(&self) -> HashMap<&'static str, usize> {
        let mut counts = HashMap::new();
        for (method, _) in &self.shared.0.lock().unwrap().calls {
            *counts.entry(*method).or_default() += 1;
        }
        counts
    }
}

impl Drop for Life {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().hangs = None;
        self.shared.1.notify_all();
        self.instance.end();
        self.groups.connected("");
    }
}

/// The key of the agent of this name.
pub fn key(name: &str) -> String {
    conversation_key("", "test", 0, "", name)
}

fn agent_name(of: &str) -> &str {
    let is = |name: &&str| !name.is_empty() && key(name) == of;
    let mut names = of.split(|c: char| !c.is_ascii_alphanumeric());
    names.find(is).unwrap()
}

pub fn agent(name: &str) -> GroupAgent {
    GroupAgent {
        agent: key(name),
        name: None,
    }
}

/// The log of the folder, once whoever had it before let go.
fn open(folder: &tempfile::TempDir, accept: u64) -> Arc<Mutex<Log>> {
    let folder = folder.path().join("log");
    let room = Room { accept, delete: 0 };
    let end = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        match Log::open(&folder, room) {
            Err(vendetta_message_log::Error::InUse) if end > std::time::Instant::now() => {
                std::thread::yield_now();
            }
            log => return Arc::new(Mutex::new(log.unwrap())),
        }
    }
}
