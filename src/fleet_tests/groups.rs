//! Group chats that the coordinator keeps for the workers that joined it: one over two computers,
//! read and written at the coordinator's app and at a worker's, over cut links, restarts, and
//! workers that go; one that a worker had before it joined; and who is refused.

use super::{
    contained::{key, made},
    served::{bridge, of_coordinator},
    *,
};
use crate::world::{people, sandbox::Host};
use vendetta_agents::agents::group_cli::{Command, run};
use vendetta_protocol::{
    Event, Topic, logged_key,
    prompt_lines::Own as Line,
    rpc::{
        chat_log::COORDINATOR,
        coordinator::{GROUP_LOG, GROUPS_PROTOCOL},
        group_chats::{AskIs, GroupChat, GroupChats, HARNESS, OWNERS, OutOfUse},
        group_people::{GROUP_FOR_PERSON, GROUP_PEOPLE},
    },
    worker_key,
};
use vendetta_protocol_rt::Client;

const GROUP: &str = "7c1f09ab52e6d344";
const QUICK: &[(&str, &str)] = &[
    ("INBOX_AGAIN", "50"),
    ("INBOX_RARELY", "50"),
    ("GROUP_SETTLE", "500"),
    ("GROUP_RETRY", "50"),
    ("GROUP_AGAIN", "50"),
    ("GROUP_RARELY", "500"),
    ("AGENT_SCAN", "50"),
    ("COORDINATOR_POLL", "50"),
    // No stand-in has devices of its own to tell of.
    ("ADOPT_DEVICES", "0"),
];

/// A coordinator that keeps groups, with an app.
struct Keeper {
    coordinator: Coordinator,
    toml: String,
    socket: PathBuf,
    _scratch: tempfile::TempDir,
}

impl Keeper {
    fn start(plugins: &str) -> Self {
        let scratch = vendetta_layers_testing::tempdir().unwrap();
        let (app, socket) = bridge(scratch.path(), "app", None);
        let toml = format!("{}{plugins}", of_coordinator(&app));
        Self {
            coordinator: Coordinator::start(&toml),
            toml,
            socket,
            _scratch: scratch,
        }
    }

    /// Restarts it, and does `meanwhile` while it is gone.
    fn restart(&mut self, variables: &[(&str, &str)], meanwhile: impl FnOnce()) {
        let (toml, socket) = (self.toml.clone(), self.socket.clone());
        self.coordinator.restart(&toml, variables, || {
            std::fs::remove_file(socket).unwrap();
            meanwhile();
        });
        self.serves();
    }

    fn serves(&self) {
        wait(
            || "the coordinator's app is served".into(),
            || self.ask("group_list", json!({})).ok(),
        );
    }
}

/// Who may call for the owner: the coordinator's app, or the owner at a worker.
trait Owner {
    fn ask(&self, method: &str, params: Value) -> Result<Value>;

    fn does(&self, method: &str, params: Value) -> Value {
        self.ask(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    /// Sends `text` and gives its number.
    fn send(&self, id: &str, text: &str) -> i64 {
        let new = json!({"group": GROUP, "client_id": id, "text": text});
        self.does("group_send", new)["n"].as_i64().unwrap()
    }

    fn group(&self) -> GroupChat {
        let listed: GroupChats =
            serde_json::from_value(self.does("group_list", json!({}))).unwrap();
        listed.groups.into_iter().next().expect("the group")
    }

    /// Waits until the ask of `member` in message `row` is `state`.
    fn asked(&self, (row, member): (i64, u32), state: AskIs) -> GroupChat {
        let last = std::cell::RefCell::new(GroupChat::default());
        wait(
            || format!("{member} in {row} is {state:?}: {:?}", last.borrow().asks),
            || {
                let now = self.group();
                let mut asks = now.asks.iter();
                let ask = asks.find(|ask| (ask.row, ask.member) == (row, member));
                let is = ask.is_some_and(|ask| ask.state == state);
                *last.borrow_mut() = now.clone();
                is.then_some(now)
            },
        )
    }

    /// The messages and replies of the group: who said it, and what.
    fn said(&self) -> Vec<(u64, String)> {
        let listed = self.does("chat_log_chats", json!({"worker": COORDINATOR}));
        let key = logged_key(HARNESS, GROUP);
        let mut chats = listed["chats"].as_array().unwrap().iter();
        let chat = chats
            .find(|chat| chat["conversation"] == key)
            .expect("its chat");
        let page = json!({"worker": COORDINATOR, "chat": chat["id"]});
        let page = self.does("chat_log_page", page);
        let rows = page["rows"].as_array().unwrap().iter();
        rows.filter(|row| row["kind"] != "notice")
            .map(|row| {
                let text = row["text"].as_str().unwrap().to_owned();
                (row["data"]["from"].as_u64().unwrap(), text)
            })
            .collect()
    }

    /// What its `chat_log` says of the coordinator's own log: whether that can't be read now.
    fn log_failed(&self) -> Option<bool> {
        let logs = self.does("chat_log", json!({}));
        let mut logs = logs["computers"].as_array().unwrap().iter();
        let own = logs.find(|log| log["worker"] == COORDINATOR)?;
        Some(own["failed"] == true)
    }
}

impl Owner for Keeper {
    /// As its app does: for a chat's words on a connection of its own kind.
    fn ask(&self, method: &str, params: Value) -> Result<Value> {
        let plugin = match method.starts_with("chat_log") {
            true => "message-log",
            false => "app",
        };
        Client::connect(&self.socket, plugin)?.call(method, params)
    }
}

/// A joined worker with one agent at rest.
struct Place {
    worker: Worker,
    id: String,
    agent: crate::world::Agent,
    /// Its agent's conversation, as this worker names it.
    own: String,
}

impl Owner for Place {
    fn ask(&self, method: &str, params: Value) -> Result<Value> {
        self.worker.try_owner(method, params)
    }
}

impl Place {
    fn join(coordinator: &Coordinator, name: &str) -> Self {
        let mut place = Self::alone(name);
        place.id = place.worker.join(coordinator, name);
        place
    }

    /// One that has not joined, and has no id.
    fn alone(name: &str) -> Self {
        let worker = Worker::start(name, "");
        let (agent, own) = super::message_logs::agent(&worker, name, "OWN_BEFORE");
        Self {
            worker,
            id: String::new(),
            agent,
            own,
        }
    }

    /// One that joined with a group of its own, whose agent works on a turn, and the message that
    /// asked for that.
    fn with_group(keeper: &Keeper, name: &str) -> (Self, i64) {
        let mut place = Self::alone(name);
        let members = json!([{"agent": place.own, "name": "api"}]);
        let new = json!({"group": GROUP, "title": "Launch", "agents": members});
        place.does("group_create", new);
        let first = place.send("first", "@api How far is it?");
        place.works(1, "How far is it?");
        place.asked((first, 1), AskIs::Given);
        place.id = place.worker.join(&keeper.coordinator, name);
        keeper.serves();
        let folder = place.worker.0.run(vendetta_protocol_rt::state_directory);
        wait(
            || "its group went over".into(),
            || {
                let mut left = std::fs::read_dir(folder.join("groups")).ok()?;
                left.next().is_none().then_some(())
            },
        );
        let group = keeper.asked((first, 1), AskIs::Given);
        assert_eq!(agents(&group), [place.key()]);
        assert_eq!(agents(&place.group()), [&*place.own]);
        assert_eq!(place.said(), [own(0, "@api How far is it?")]);
        assert_eq!(place.send("first", "@api How far is it?"), first);
        (place, first)
    }

    /// Its agent, as everyone else names it.
    fn key(&self) -> String {
        worker_key(&self.id, &self.own).unwrap()
    }

    /// An app there, which hears of groups and of what is written in chats.
    fn app(&self) -> Client {
        self.hears(&[Topic::Groups, Topic::ChatLog])
    }

    fn hears(&self, topics: &[Topic]) -> Client {
        let app = self.worker.0.run(|| {
            let socket = vendetta_protocol_rt::socket_path().unwrap();
            Client::connect(&socket, "world").unwrap()
        });
        app.subscribe(topics).unwrap();
        app
    }

    /// Until its owner is answered by the keeper.
    fn linked(&self) {
        wait(
            || "its keeper answers".into(),
            || self.ask("group_list", json!({})).ok(),
        );
    }

    fn taken(&self) -> Vec<String> {
        let mut taken = self.agent.received();
        taken.retain(|text| text.starts_with(Line::Group.line()));
        taken
    }

    /// Its agent took its `nth` turn, which says `text`, and works on it.
    fn works(&self, nth: usize, text: &str) {
        wait(
            || format!("turn {nth} arrives: {:?}", self.taken()),
            || (self.taken().len() == nth).then_some(()),
        );
        let prompt = self.taken().pop().unwrap();
        assert!(prompt.contains(text), "{prompt}");
        self.worker.0.prompt_record(&self.agent, &prompt);
        let running = json!({"state": "running", "detail": "Working"});
        self.worker.0.status(&self.agent, running);
        self.worker.0.seen_running(&self.agent);
    }

    fn answers(&self, text: &str) {
        self.worker.0.answer_record(&self.agent, text);
        let idle = json!({"state": "idle", "detail": "Done"});
        self.worker.0.status(&self.agent, idle);
    }

    /// Asks as its own agent would.
    fn as_agent(&self, method: &str, params: Value) -> Result<Value> {
        self.worker.0.as_agent(&self.agent, method, params)
    }
}

/// A group of the agents of `a` and `b`, made at `a`'s app.
fn create(a: &Place, b: &Place) -> GroupChat {
    let agents = json!([{"agent": a.own, "name": "api"}, {"agent": b.key(), "name": "web"}]);
    let new = json!({"group": GROUP, "title": "Launch", "agents": agents});
    serde_json::from_value(a.does("group_create", new)).unwrap()
}

fn world() -> (Keeper, Place, Place) {
    timers(QUICK);
    let keeper = Keeper::start("");
    let a = Place::join(&keeper.coordinator, "a");
    let b = Place::join(&keeper.coordinator, "b");
    keeper.serves();
    (keeper, a, b)
}

fn agents(group: &GroupChat) -> Vec<&str> {
    let members = group.members.iter();
    members.map(|member| member.agent.as_str()).collect()
}

fn own(who: u64, text: &str) -> (u64, String) {
    (who, text.to_owned())
}

/// The owner is told `text` of the group at the coordinator's app and at `b`'s, and nobody else.
fn only_the_owner_is_told(keeper: &Keeper, b: &Place, text: &str) {
    let of_group = |listed: Value| listed.to_string().contains(text);
    wait(
        || "the coordinator's app lists it".into(),
        || of_group(keeper.does("alerts", json!({}))).then_some(()),
    );
    wait(
        || "the owner lists it at another computer".into(),
        || of_group(b.does("alerts", json!({}))).then_some(()),
    );
    assert!(!of_group(b.worker.call("alerts", json!({}))));
}

fn refused(who: &str, answer: Result<Value>, with: &str) {
    // Not with the answer: it has a chat's words.
    assert!(answer.is_err(), "{who} was answered");
    let error = format!("{:#}", answer.unwrap_err());
    assert!(error.contains(with), "{who}: {error}");
}

#[test]
fn a_reply_that_comes_to_the_log_after_its_agent_rests_is_heard_at_once() {
    timers(QUICK);
    // Nothing but the copy of its computer's log says so.
    timers(&[("GROUP_AGAIN", "600000"), ("GROUP_SETTLE", "600000")]);
    let keeper = Keeper::start("");
    let a = Place::join(&keeper.coordinator, "a");
    keeper.serves();
    let agents = json!([{"agent": a.own, "name": "api"}]);
    a.does(
        "group_create",
        json!({"group": GROUP, "title": "Launch", "agents": agents}),
    );
    let first = a.send("first", "@api How far is it?");
    a.works(1, "How far is it?");
    a.asked((first, 1), AskIs::Given);
    let idle = json!({"state": "idle", "detail": "Done"});
    a.worker.0.status(&a.agent, idle);
    wait(
        || "the coordinator hears that it rests".into(),
        || {
            let agents = keeper.does("list_agents", json!({}));
            (agents["agents"][0]["state"] == "idle").then_some(())
        },
    );
    a.worker.0.answer_record(&a.agent, "Nearly.");
    a.asked((first, 1), AskIs::Answered);
}

#[test]
fn a_group_over_two_computers_is_one_at_every_app_and_goes_on_over_a_cut_link() {
    let (keeper, a, b) = world();
    let made = create(&a, &b);
    let app = a.app();
    // What ntfy and the desktop read; the coordinator tells of its groups there.
    let _notices = a.hears(&[Topic::Notifications]);
    // Each app names an agent as the lists there do.
    assert_eq!(agents(&made), [&*a.own, &*b.key()]);
    assert_eq!(agents(&b.group()), [&*a.key(), &*b.own]);
    assert_eq!(agents(&keeper.group()), [&*a.key(), &*b.key()]);

    let first = b.send("first", "@api How far is it?");
    // What another computer's app wrote is told of at each.
    let worker = COORDINATOR.to_owned();
    let mut untold = vec![Event::Groups, Event::ChatLog { worker }];
    wait(
        || "a's app hears of the group and of its words".into(),
        || {
            let event = app.next_event(Duration::from_millis(100)).unwrap();
            untold.retain(|told| Some(told) != event.as_ref());
            untold.is_empty().then_some(())
        },
    );
    a.works(1, "How far is it?");
    a.answers("Nearly. @web, is the page done?");
    a.asked((first, 1), AskIs::Answered);
    only_the_owner_is_told(&keeper, &b, "Launch: api replied to you.");
    let noticed = |listed: Value| listed.to_string().matches("Launch: api replied").count();
    assert_eq!(noticed(a.does("notifications", json!({}))), 1);
    assert_eq!(noticed(a.worker.call("notifications", json!({}))), 0);
    b.works(1, "is the page done?");

    // Its links go while a turn runs.
    keeper.coordinator.cut();
    let away = || {
        let error = a.ask("group_list", json!({})).err()?;
        error.to_string().starts_with("group_away").then_some(())
    };
    wait(|| "a says that the keeper is away".into(), away);
    let late = json!({"group": GROUP, "client_id": "late", "text": "@api And now?"});
    refused("away", a.ask("group_send", late), "group_away");
    assert_eq!(a.log_failed(), Some(true));
    b.answers("WEB_REPLY");
    keeper.coordinator.restore();
    let all = [
        own(0, "@api How far is it?"),
        own(1, "Nearly. @web, is the page done?"),
        own(2, "WEB_REPLY"),
    ];
    wait(
        || "the reply that was said meanwhile".into(),
        || (keeper.said() == all).then_some(()),
    );
    // The same words at each app once they are linked again, and each turn was given once.
    for place in [&a, &b] {
        wait(
            || "its link is back".into(),
            || (place.log_failed() == Some(false)).then_some(()),
        );
        assert_eq!(place.said(), all);
        assert_eq!(place.taken().len(), 1);
    }
    let second = a.send("second", "@api And now?");
    assert_eq!(a.send("second", "@api And now?"), second);
    a.works(2, "And now?");
    a.answers("NOW");
    keeper.asked((second, 1), AskIs::Answered);

    // No copy of a computer's log has any of it.
    let copies = super::message_logs::Copies(&keeper.coordinator);
    wait(
        || "both logs are copied".into(),
        || copies.holds("OWN_BEFORE").then_some(()),
    );
    let logs = keeper.does("chat_log", json!({}));
    for log in logs["computers"].as_array().unwrap() {
        if log["worker"] != COORDINATOR {
            let chats = keeper.does("chat_log_chats", json!({"worker": log["worker"]}));
            let mut chats = chats["chats"].as_array().unwrap().iter();
            assert!(chats.all(|chat| chat["harness"] != HARNESS));
        }
    }

    b.does("group_delete", json!({"group": GROUP}));
    for listed in [
        keeper.does("group_list", json!({})),
        a.does("group_list", json!({})),
    ] {
        assert_eq!(listed, json!({"groups": []}));
    }
}

/// The group has `all`, at `a`'s app too, after `taken` turns, and its `first` message sent again is
/// no other.
fn each_once(
    keeper: &Keeper,
    ([a, b], taken): ([&Place; 2], [usize; 2]),
    first: i64,
    all: &[(u64, String)],
) {
    wait(
        || format!("each once: {:?}", keeper.said()),
        || (keeper.said() == all).then_some(()),
    );
    assert_eq!([a.taken().len(), b.taken().len()], taken);
    a.linked();
    assert_eq!(a.send("first", "@api How far is it?"), first);
    assert_eq!(a.said(), all);
}

#[test]
fn a_restart_of_the_coordinator_before_a_turn_is_given_does_each_thing_once() {
    let (mut keeper, a, b) = world();
    create(&a, &b);
    let first = keeper.send("first", "@api How far is it?");
    keeper.restart(&[], || {});
    a.works(1, "How far is it?");
    a.answers("Nearly.");
    keeper.asked((first, 1), AskIs::Answered);
    let all = [own(0, "@api How far is it?"), own(1, "Nearly.")];
    each_once(&keeper, ([&a, &b], [1, 0]), first, &all);
}

/// A reply asks on, while the coordinator is away or right before that restarts.
fn asks_on_over_a_restart(is_away: bool) {
    let (mut keeper, a, b) = world();
    create(&a, &b);
    let first = keeper.send("first", "@api How far is it?");
    a.works(1, "How far is it?");
    keeper.asked((first, 1), AskIs::Given);
    let answers = || a.answers("Nearly. @web, is the page done?");
    if is_away {
        keeper.restart(&[], answers);
        keeper.asked((first, 1), AskIs::Answered);
    } else {
        answers();
        keeper.asked((first, 1), AskIs::Answered);
        keeper.restart(&[], || {});
    }
    b.works(1, "is the page done?");
    b.answers("WEB_REPLY");
    let all = [
        own(0, "@api How far is it?"),
        own(1, "Nearly. @web, is the page done?"),
        own(2, "WEB_REPLY"),
    ];
    each_once(&keeper, ([&a, &b], [1, 1]), first, &all);
}

#[test]
fn a_reply_that_asks_on_while_the_coordinator_is_away_does_each_thing_once() {
    asks_on_over_a_restart(true);
}

#[test]
fn a_restart_of_the_coordinator_after_a_reply_that_asks_on_does_each_thing_once() {
    asks_on_over_a_restart(false);
}

#[test]
fn agents_other_plugins_and_made_hosts_ask_for_no_group_and_hear_of_none() {
    timers(QUICK);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (webhooks, other) = bridge(scratch.path(), "webhooks", None);
    let keeper = Keeper::start(&webhooks);
    let owners = StandIn::join(&keeper.coordinator, "owners");
    let link = owners.link(&keeper.coordinator, refuse_all());
    let lab = made(&keeper.coordinator, &owners, &link, "lab");
    let of_lab = lab.link(&keeper.coordinator, refuse_all());
    let (a, b) = (
        Place::join(&keeper.coordinator, "a"),
        Place::join(&keeper.coordinator, "b"),
    );
    keeper.serves();
    create(&a, &b);
    keeper.send("first", "@api How far is it?");
    a.works(1, "How far is it?");

    let webhooks = wait(
        || "the other plugin connects".into(),
        || Client::connect(&other, "webhooks").ok(),
    );
    let hears = |client: &Client| {
        let asked = json!({"topics": [Topic::Agents, Topic::Groups]});
        client.call("subscribe", asked)
    };
    refused("another plugin", hears(&webhooks), "owner_only");
    hears(&Client::connect(&keeper.socket, "app").unwrap()).unwrap();
    let read = json!({"worker": COORDINATOR});
    for method in OWNERS.iter().copied() {
        let params = json!({"group": GROUP});
        refused("an agent", a.as_agent(method, params.clone()), "owner_only");
        let plugin = webhooks.call(method, params.clone());
        refused("another plugin", plugin, "is not served");
        refused(
            "a made host",
            of_lab.call(method, params),
            "provisioned_host",
        );
    }
    for method in ["chat_log", "chat_log_chats"] {
        let asked = json!({"method": method, "params": read});
        refused("an agent", a.as_agent(method, read.clone()), "owner_only");
        let plugin = webhooks.call(method, read.clone());
        refused("another plugin", plugin, "is not served");
        refused(
            "a made host",
            of_lab.call(GROUP_LOG, asked),
            "provisioned_host",
        );
    }
    // Nor does it speak for people, or have any.
    let bob = json!({"name": "bob", "created_ms": 1});
    let asks = json!({"person": bob, "method": "person_groups", "params": {}});
    let has = json!({"people": [bob], "as_of_ms": 1});
    for (method, params) in [(GROUP_FOR_PERSON, asks), (GROUP_PEOPLE, has)] {
        let plugin = webhooks.call(method, params.clone());
        refused("another plugin", plugin, "is not served");
        let answer = of_lab.call(method, params);
        refused("a made host", answer, "provisioned_host");
    }
    // An owner's computer reads the groups over its link, and no other computer's log.
    let asked = |worker: &str| json!({"method": "chat_log_chats", "params": {"worker": worker}});
    let groups = link.call(GROUP_LOG, asked(COORDINATOR)).unwrap();
    assert_eq!(groups["chats"].as_array().unwrap().len(), 1);
    for worker in [&b.id, ""] {
        let copy = link.call(GROUP_LOG, asked(worker));
        refused("an owner's worker", copy, "owner_only");
    }
    // Its own link heard that there is a group; the made host's did not.
    let told = |link: &Linked| {
        let log = Event::ChatLog {
            worker: COORDINATOR.into(),
        };
        let events = link.events.lock().unwrap();
        [Event::Groups, log].map(|event| events.contains(&event))
    };
    wait(
        || "its own link is told".into(),
        || (told(&link) == [true; 2]).then_some(()),
    );
    assert_eq!(told(&of_lab), [false; 2]);
}

/// `web` at `b` has its own work, so that its turn waits.
fn has_own_work(b: &Place) {
    b.worker.0.prompt_record(&b.agent, "Go on");
    let running = json!({"state": "running", "detail": "Working"});
    b.worker.0.status(&b.agent, running);
    b.worker.0.seen_running(&b.agent);
}

fn left(group: &GroupChat) -> Vec<u32> {
    let gone = group.members.iter().filter(|one| one.left);
    gone.map(|one| one.no).collect()
}

#[test]
fn a_worker_that_goes_takes_its_agents_out_and_the_group_stays() {
    let (keeper, a, b) = world();
    let c = Place::join(&keeper.coordinator, "c");
    create(&a, &b);
    c.does(
        "group_add",
        json!({"group": GROUP, "agent": c.own, "name": "docs"}),
    );
    has_own_work(&b);
    let first = keeper.send("first", "@api @web How far is it?");
    a.works(1, "How far is it?");

    b.worker.0.leave_coordinator().unwrap();
    let group = keeper.asked((first, 2), AskIs::Cancelled);
    assert_eq!(left(&group), [2]);
    // It works alone, and shows its own groups: none.
    wait(
        || "b keeps its own groups".into(),
        || {
            let listed = b.ask("group_list", json!({})).ok()?;
            (listed == json!({"groups": []})).then_some(())
        },
    );
    a.answers("NEARLY");
    keeper.asked((first, 1), AskIs::Answered);
    let words = c.said();
    assert!(words.contains(&own(1, "NEARLY")), "{words:?}");
}

#[test]
fn a_worker_that_joins_again_is_in_no_group_until_its_agent_is_added_as_a_new_member() {
    let (keeper, a, b) = world();
    create(&a, &b);
    has_own_work(&b);
    let first = keeper.send("first", "@web How far is it?");
    b.worker.0.leave_coordinator().unwrap();
    keeper.asked((first, 2), AskIs::Cancelled);

    let id = b.worker.join(&keeper.coordinator, "b");
    b.linked();
    assert_eq!(left(&b.group()), [2]);
    b.does(
        "group_add",
        json!({"group": GROUP, "agent": b.own, "name": "page"}),
    );
    b.answers("OWN_REPLY");
    let second = keeper.send("second", "@page And now?");
    b.works(1, "And now?");
    b.answers("NOW");
    let group = keeper.asked((second, 3), AskIs::Answered);
    assert_eq!(group.members[2].agent, worker_key(&id, &b.own).unwrap());
    let words = a.said();
    assert!(words.contains(&own(3, "NOW")), "{words:?}");
    let is_own = |(_, text): &(u64, String)| text == "OWN_REPLY";
    assert!(!words.iter().any(is_own), "{words:?}");
}

#[test]
fn a_worker_removed_while_its_agent_works_ends_the_turn_and_its_words_stay() {
    let (keeper, a, b) = world();
    create(&a, &b);
    let first = keeper.send("first", "@api How far is it?");
    a.works(1, "How far is it?");
    a.answers("NEARLY");
    keeper.asked((first, 1), AskIs::Answered);
    let second = keeper.send("second", "@api Go on");
    a.works(2, "Go on");
    keeper.asked((second, 1), AskIs::Given);
    let remove = json!({"id": a.id});
    keeper.coordinator.call("coordinator_remove", remove);
    let group = b.asked((second, 1), AskIs::Cancelled);
    let gone: Vec<bool> = group.members.iter().map(|one| one.left).collect();
    assert_eq!(gone, [true, false]);
    let words = b.said();
    assert!(words.contains(&own(1, "NEARLY")), "{words:?}");
}

#[test]
fn a_worker_of_an_older_build_has_no_members_and_says_why() {
    timers(QUICK);
    let keeper = Keeper::start("");
    let old = StandIn::join(&keeper.coordinator, "old");
    let unknown: Answer = Arc::new(|method, _| anyhow::bail!("Unknown method {method}"));
    let link = old.link_speaking(&keeper.coordinator, GROUPS_PROTOCOL - 1, unknown);
    let a = Place::join(&keeper.coordinator, "a");
    keeper.serves();
    let agents = json!([{"agent": a.own}, {"agent": key(&old.id, "agent")}]);
    let new = json!({"group": GROUP, "title": "Launch", "agents": agents});
    refused("an older worker", a.ask("group_create", new), "older");
    let none = a.does("group_list", json!({}));
    assert_eq!(none, json!({"groups": []}));
    // Nor is it told of groups.
    assert!(!link.events.lock().unwrap().contains(&Event::Groups));
}

#[test]
fn a_full_coordinator_takes_no_message_and_still_deletes() {
    let (mut keeper, a, b) = world();
    create(&a, &b);
    keeper.send("first", "@api How far is it?");
    a.works(1, "How far is it?");
    let full = u64::MAX.to_string();
    keeper.restart(&[("VENDETTA_TEST_LOG_ROOM", &full)], || {});
    a.linked();
    let new = json!({"group": GROUP, "client_id": "second", "text": "And now?"});
    refused("a full disk", a.ask("group_send", new), "group_no_room");
    let told = || {
        let alerts = a.worker.call("alerts", json!({})).to_string();
        alerts.matches("The coordinator has").count()
    };
    wait(
        || "the owner is told".into(),
        || (told() == 1).then_some(()),
    );
    a.does("group_delete", json!({"group": GROUP}));
    let none = keeper.does("group_list", json!({}));
    assert_eq!(none, json!({"groups": []}));
}

/// A joined worker with a sandbox, one agent at rest in it.
struct Boxed {
    host: Host,
    owner: crate::world::Agent,
    agent: crate::world::Agent,
    /// Its agent's conversation, as this worker names it.
    own: String,
}

impl Owner for Boxed {
    fn ask(&self, method: &str, params: Value) -> Result<Value> {
        self.host.worker.as_agent(&self.owner, method, params)
    }
}

impl Boxed {
    const NAME: &str = "demo";

    fn join(coordinator: &Coordinator, name: &str) -> Self {
        let vars = [("VENDETTA_TEST_LINK_REFRESH_MS", "200")];
        let host = Host::start_with(name, &[Self::NAME], "", &vars);
        let code = coordinator.invite(name);
        let joined = host.worker.enroll(&coordinator.url, &code, Some(name), &[]);
        joined.unwrap();
        host.worker.linked_to(&coordinator.world, name);
        host.create(Self::NAME);
        let owner = host.worker.owner();
        let inside = host.inside(Self::NAME);
        let clone = inside.run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
        let agent = inside.start_agent(std::path::Path::new(&clone), "boxed");
        inside.status(&agent, json!({"state": "idle"}));
        let own = wait(
            || format!("{name}'s agent is at rest: {:?}", host.agents(Self::NAME)),
            || {
                let mut agents = host.agents(Self::NAME).into_iter();
                let agent = agents.find(|listed| {
                    listed["session_id"] == *agent.session && listed["state"] == "idle"
                })?;
                Some(agent["conversation_key"].as_str()?.to_owned())
            },
        );
        Self {
            host,
            owner,
            agent,
            own,
        }
    }
}

/// Its host answers for it, whose inbox and log have its chat.
#[test]
fn agents_of_one_sandbox_have_a_group_and_nobody_outside_joins_it() {
    timers(QUICK);
    let keeper = Keeper::start("");
    let boxed = Boxed::join(&keeper.coordinator, "c");
    let a = Place::join(&keeper.coordinator, "a");
    keeper.serves();
    let agents = json!([{"agent": boxed.own, "name": "boxed"}]);
    let new = json!({"group": GROUP, "title": "Inside", "agents": agents});
    let made: GroupChat = serde_json::from_value(boxed.does("group_create", new)).unwrap();
    assert_eq!(made.members[0].agent, boxed.own);
    let add = json!({"group": GROUP, "agent": a.own, "name": "api"});
    refused("one outside", a.ask("group_add", add), "place");
}

#[test]
fn an_agent_of_a_sandbox_answers_its_group() {
    timers(QUICK);
    let keeper = Keeper::start("");
    let boxed = Boxed::join(&keeper.coordinator, "c");
    keeper.serves();
    let agents = json!([{"agent": boxed.own, "name": "boxed"}]);
    let new = json!({"group": GROUP, "title": "Inside", "agents": agents});
    boxed.does("group_create", new);
    let first = keeper.send("first", "@boxed How far is it?");
    let inside = boxed.host.inside(Boxed::NAME);
    let prompt = wait(
        || "its turn arrives".into(),
        || {
            let mut taken = boxed.agent.received().into_iter();
            taken.find(|text| text.starts_with(Line::Group.line()))
        },
    );
    inside.prompt_record(&boxed.agent, &prompt);
    inside.answer_record(&boxed.agent, "BOXED_REPLY");
    inside.status(&boxed.agent, json!({"state": "idle", "detail": "Done"}));
    keeper.asked((first, 1), AskIs::Answered);
    let all = [own(0, "@boxed How far is it?"), own(1, "BOXED_REPLY")];
    assert_eq!(boxed.said(), all);
}

#[test]
fn a_computer_that_joins_brings_its_group_along_while_a_turn_runs() {
    timers(QUICK);
    let keeper = Keeper::start("");
    let (a, first) = Place::with_group(&keeper, "a");
    a.answers("NEARLY");
    keeper.asked((first, 1), AskIs::Answered);
    let second = keeper.send("second", "@api And now?");
    a.works(2, "And now?");
    a.answers("NOW");
    keeper.asked((second, 1), AskIs::Answered);
    let all = [
        own(0, "@api How far is it?"),
        own(1, "NEARLY"),
        own(0, "@api And now?"),
        own(1, "NOW"),
    ];
    assert_eq!(a.said(), all);
    // It stays there when the computer leaves.
    a.worker.0.leave_coordinator().unwrap();
    wait(
        || "its agent has left the group".into(),
        || keeper.group().members[0].left.then_some(()),
    );
    wait(
        || "a has no group of its own".into(),
        || {
            let listed = a.ask("group_list", json!({})).ok()?;
            (listed == json!({"groups": []})).then_some(())
        },
    );
    assert_eq!(keeper.said(), all);
}

/// A person of a computer that joined: the coordinator keeps the group, and that computer says
/// who they are.
#[test]
fn a_person_of_a_joined_computer_writes_through_it_and_leaves_with_it() {
    timers(QUICK);
    timers(&[("PEER_RELOAD", "200")]);
    let mut keeper = Keeper::start("");
    let mut a = Place::alone("a");
    people::registry(&a.worker.state(), &[("ana", "Ana"), ("bob", "Bob")]);
    let mut ana = people::Linked::to_admin(&a.worker.0, "ana", "ana");
    let mut bob = people::Linked::to_admin(&a.worker.0, "bob", "bob");
    // Of a group she was in before it joined.
    let members = json!([{"agent": a.own, "name": "api"}]);
    let new = json!({"group": GROUP, "title": "Launch", "agents": members});
    a.does("group_create", new);
    a.does("group_add_person", json!({"group": GROUP, "person": "ana"}));
    a.id = a.worker.join(&keeper.coordinator, "a");
    keeper.serves();
    let mut ask = |method: &str, params: Value| ana.call(method, params);
    wait(
        || "the coordinator's group has her".into(),
        || {
            let listed: Value = keeper.ask("group_list", json!({})).ok()?;
            let person = &listed["groups"][0]["people"][0];
            (person["person"] == "ana" && person["worker"] == *a.id).then_some(())
        },
    );
    let write = |id: &str, text: &str| json!({"group": GROUP, "client_id": id, "text": text});
    let first = wait(
        || "she writes through her computer".into(),
        || {
            let sent = ask("person_group_send", write("first", "@api How far?")).ok()?;
            sent["n"].as_i64()
        },
    );
    a.works(1, "The person \"Ana\" asks you; the owner has not.");
    keeper.asked((first, 1), AskIs::Given);
    let of_bob = bob.call("person_groups", json!({})).unwrap();
    assert_eq!(of_bob, json!({"groups": []}));

    // Its link goes: she is told, and what she sends again is once there, in order.
    keeper.coordinator.cut();
    wait(
        || "she is told that it is away".into(),
        || {
            let answer = ask("person_group_send", write("second", "And then?"));
            let error = answer.err()?;
            error.starts_with("group_away:").then_some(())
        },
    );
    keeper.coordinator.restore();
    keeper.restart(&[], || a.answers("NEARLY"));
    for (id, text) in [("second", "And then?"), ("third", "Thanks")] {
        wait(
            || format!("{id} is sent"),
            || ask("person_group_send", write(id, text)).ok(),
        );
    }
    ask("person_group_send", write("second", "And then?")).unwrap();
    keeper.asked((first, 1), AskIs::Answered);
    let mut said = keeper.said();
    // The reply came while the coordinator was away: before or after what she wrote.
    let reply = said.iter().position(|one| *one == own(1, "NEARLY"));
    said.remove(reply.expect("the reply"));
    let hers = [
        own(2, "@api How far?"),
        own(2, "And then?"),
        own(2, "Thanks"),
    ];
    assert_eq!(said, hers);

    // Removed from that computer, she is in the group no more.
    people::registry(&a.worker.state(), &[("bob", "Bob")]);
    let left = |no: usize| {
        wait(
            || format!("person {no} is out"),
            || keeper.group().people.get(no)?.left.then_some(()),
        );
    };
    left(0);
    // As are all of them once it leaves.
    let add = json!({"group": GROUP, "person": "bob", "worker": a.id});
    keeper.does("group_add_person", add);
    wait(
        || "bob is in it".into(),
        || {
            let groups = bob.call("person_groups", json!({})).ok()?;
            groups["groups"][0]["you"].as_u64()
        },
    );
    a.worker.0.leave_coordinator().unwrap();
    left(1);
    let of_bob = wait(
        || "his computer keeps its own groups".into(),
        || bob.call("person_groups", json!({})).ok(),
    );
    assert_eq!(of_bob, json!({"groups": []}));
}

/// Their link carries their chats and agents too: its `subscribe`, which their worker gives 10 s,
/// never waits for a coordinator whose link is up and which answers no hello.
#[test]
fn a_persons_link_comes_up_while_the_coordinator_answers_no_hello() {
    timers(QUICK);
    timers(&[("PEER_GROUPS", "1000")]);
    let keeper = Keeper::start("");
    let a = Place::join(&keeper.coordinator, "a");
    keeper.serves();
    a.linked();
    people::registry(&a.worker.state(), &[("ana", "Ana")]);
    let mut ana = people::Linked::to_admin(&a.worker.0, "ana", "ana");
    wait(
        || "she is answered".into(),
        || ana.call("person_groups", json!({})).ok(),
    );
    keeper.coordinator.hold(true);
    let began = Instant::now();
    ana.call("subscribe", json!({"topics": ["groups", "people"]}))
        .unwrap();
    let waited = began.elapsed();
    keeper.coordinator.hold(false);
    assert!(waited >= Duration::from_secs(1), "it asked: {waited:?}");
    assert!(waited < Duration::from_secs(9), "{waited:?}");
    // What stood was not reached, so a change is news even though the group is not hers.
    let members = json!([{"agent": a.own, "name": "api"}]);
    let new = json!({"group": GROUP, "title": "Launch", "agents": members});
    a.does("group_create", new);
    ana.events_until("groups");
}

#[test]
fn a_group_that_cannot_go_is_still_shown_on_its_computer_and_takes_nothing() {
    timers(QUICK);
    let coordinator = Coordinator::start("[features]\ngroups = false\n");
    let mut a = Place::alone("a");
    let members = json!([{"agent": a.own, "name": "api"}]);
    let new = json!({"group": GROUP, "title": "Launch", "agents": members});
    a.does("group_create", new);
    a.id = a.worker.join(&coordinator, "a");
    wait(
        || "the owner is told".into(),
        || {
            // Others don't hear of groups.
            let alerts = a.does("alerts", json!({})).to_string();
            alerts
                .contains("switched off on the coordinator")
                .then_some(())
        },
    );
    let group = a.group();
    let listed = a.does("group_list", json!({}));
    assert_eq!(listed["partial"], true, "the coordinator's are missing");
    assert_eq!(group.out_of_use, Some(OutOfUse::Joining));
    assert_eq!((group.title.as_str(), group.members.len()), ("Launch", 1));
    let send = json!({"group": GROUP, "client_id": "first", "text": "Hello"});
    refused("on its way", a.ask("group_send", send), "group_failed");
    // Its rows are still here, and `vendetta group read` reads them here.
    let read = Command::Read {
        group: "Launch".into(),
        limit: None,
        before: None,
    };
    let read = run(&|method, params| a.ask(method, params), read).unwrap();
    assert_eq!(read["messages"][0]["notice"], "api joined", "{read}");
    a.worker.0.leave_coordinator().unwrap();
    wait(
        || "it goes on here".into(),
        || {
            let listed = a.ask("group_list", json!({})).ok()?;
            let group = &listed["groups"][0];
            let is_whole = listed.get("partial").is_none();
            (is_whole && group["id"] == GROUP && group.get("out_of_use").is_none()).then_some(())
        },
    );
    a.send("first", "Hello");
}

/// All of it in one run, a sandbox beside the group, which one computer had before it joined.
#[test]
#[ignore = "nightly: tests/map.toml runs it"]
fn a_group_goes_on_over_a_cut_link_and_a_restart_and_no_sandbox_takes_part() {
    timers(QUICK);
    let mut keeper = Keeper::start("");
    let (a, first) = Place::with_group(&keeper, "a");
    let b = Place::join(&keeper.coordinator, "b");
    let boxed = Boxed::join(&keeper.coordinator, "c");
    let add = json!({"group": GROUP, "agent": b.own, "name": "web"});
    b.does("group_add", add);
    // Its agent is no member of a group outside, and reads and writes none.
    assert_eq!(agents(&boxed.group()), [&*a.key(), &*b.key()]);
    let add = json!({"group": GROUP, "agent": boxed.own, "name": "boxed"});
    refused("one in a sandbox", boxed.ask("group_add", add), "place");
    let inside = boxed.host.inside(Boxed::NAME);
    for method in OWNERS.iter().copied() {
        let answer = inside.as_agent(&boxed.agent, method, json!({"group": GROUP}));
        refused("an agent in a sandbox", answer, "owner_only");
    }

    // The links go while a turn runs.
    keeper.coordinator.cut();
    keeper.coordinator.restore();
    keeper.asked((first, 1), AskIs::Given);
    keeper.restart(&[], || a.answers("Nearly. @web, is the page done?"));
    b.works(1, "is the page done?");
    keeper.coordinator.cut();
    b.answers("WEB_REPLY");
    keeper.coordinator.restore();
    let all = [
        own(0, "@api How far is it?"),
        own(1, "Nearly. @web, is the page done?"),
        own(2, "WEB_REPLY"),
    ];
    wait(
        || format!("each once: {:?}", keeper.said()),
        || (keeper.said() == all).then_some(()),
    );
    b.linked();
    assert_eq!(b.said(), all);
    assert_eq!([a.taken().len(), b.taken().len()], [1, 1]);
    let took = boxed.agent.received();
    assert!(took.iter().all(|text| !text.contains("How far")));
}
