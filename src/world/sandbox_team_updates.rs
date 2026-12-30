//! Manager updates for a sandbox's own manager:
//!
//! - the owner sets its own setting through the host, by either of its keys,
//!   and only the owner does;
//! - the host's global setting reaches the sandbox, and a sandbox that
//!   strays from it is brought back;
//! - the turn a team update starts is listed quiet unless its setting is on,
//!   and its quiet reply, heard of through the activity feed, alerts nobody
//!   on the host while a loud one does.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};

const NAME: &str = "demo";

const NOTICE: &str = "Vendetta team update";

struct Pair {
    host: Host,
    /// The host's owner, one process for all its calls: starting one is slow
    /// on a busy host.
    owner: super::Agent,
    manager: Value,
    members: Vec<Value>,
    manager_pid: u32,
    /// The sandbox's fixture agents, held: one ends when dropped.
    manager_agent: super::Agent,
    member_agents: Vec<super::Agent>,
    /// Kept subscribed: a worker keeps notifications only while one is.
    _listener: vendetta_protocol_rt::Client,
}

/// A sandbox with a manager and one member, both idle.
fn pair() -> Pair {
    team(1)
}

/// A sandbox with a manager and two muted members, all idle: a turn's news is told once
/// per member and reply.
fn quiet_team() -> Pair {
    let pair = team(2);
    pair.as_owner(
        "mute_agents",
        json!({"agents": pair.members, "muted": true}),
    )
    .unwrap();
    pair
}

/// A sandbox with a manager and `members`, all idle.
fn team(members: usize) -> Pair {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "100"),
            ("VENDETTA_TEST_RELAY_WINDOW_MS", "400"),
        ],
    );
    // It starts while the sandbox is made.
    let owner = host.worker.owner();
    host.create(NAME);
    let repo = &host.repos[NAME];
    for _ in 0..=members {
        host.worker
            .call(
                "create_agent",
                json!({"project": NAME, "provider": "fixture", "cwd": repo}),
            )
            .unwrap();
    }
    let mut agents = Vec::new();
    wait("the sandbox's agents idle", || {
        agents = host
            .agents(NAME)
            .into_iter()
            .filter(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .collect();
        agents.len() == members + 1
    });
    let manager = agents.remove(0);
    let members: Vec<Value> = agents
        .iter()
        .map(|member| member["conversation_key"].clone())
        .collect();
    host.worker
        .as_agent(
            &owner,
            "assign_agents",
            json!({"manager": manager["conversation_key"], "members": members}),
        )
        .unwrap();
    let pid = |agent: &Value| agent["sandbox"]["pid"].as_u64().unwrap() as u32;
    let inside = host.inside(NAME);
    let listener = host
        .worker
        .subscribed(&[vendetta_protocol::Topic::Notifications]);
    Pair {
        _listener: listener,
        manager_agent: inside.agent_at(pid(&manager)),
        member_agents: agents
            .iter()
            .map(|member| inside.agent_at(pid(member)))
            .collect(),
        manager_pid: pid(&manager),
        manager: manager["conversation_key"].clone(),
        members,
        owner,
        host,
    }
}

impl Pair {
    fn as_owner(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.host.worker.as_agent(&self.owner, method, params)
    }

    /// The manager's `team_updates` as the host's `teams` lists it.
    fn shown(&self) -> Value {
        let teams = self.host.worker.call("teams", json!({})).unwrap();
        teams["teams"]
            .as_array()
            .unwrap()
            .iter()
            .find(|team| team["manager"] == self.manager)
            .map_or(Value::Null, |team| team["team_updates"].clone())
    }

    fn inside_global(&self) -> Value {
        self.host.inside(NAME).call("teams", json!({})).unwrap()["team_updates"].clone()
    }

    /// What the sandbox's agent `pid` was typed.
    fn typed(&self, pid: u32) -> String {
        std::fs::read_to_string(
            self.host
                .home(NAME)
                .join(format!(".local/state/world/input-{pid}.log")),
        )
        .unwrap_or_default()
    }

    /// A turn of `agent`, a sandbox's fixture agent held by this pair.
    fn turn(&self, agent: &super::Agent, text: &str) {
        let inside = self.host.inside(NAME);
        inside.status(agent, json!({"state": "running", "detail": "Working"}));
        wait("the agent runs", || {
            inside.call("list_agents", json!({})).is_ok_and(|listing| {
                listing["agents"].as_array().is_some_and(|agents| {
                    agents
                        .iter()
                        .any(|listed| listed["pid"] == agent.pid && listed["state"] == "running")
                })
            })
        });
        inside.seen_running(agent);
        super::worker::Worker::reply_in(
            &self
                .host
                .home(NAME)
                .join(".local/state/world/fixture-home/sessions/fixture"),
            agent,
            text,
        );
        inside.status(agent, json!({"state": "idle", "detail": "Done"}));
        // Its notifications heard the turn end before another begins.
        inside.seen_ended(agent);
        wait("the agent listed idle", || {
            inside.call("list_agents", json!({})).is_ok_and(|listing| {
                listing["agents"].as_array().is_some_and(|agents| {
                    agents
                        .iter()
                        .any(|listed| listed["pid"] == agent.pid && listed["state"] == "idle")
                })
            })
        });
    }
}

#[test]
fn a_sandbox_managers_setting_is_set_through_the_host_by_either_key_and_only_by_the_owner() {
    let pair = pair();
    wait("the sandbox's team listed", || pair.shown() == json!(false));

    // The manager's own setting is the sandbox's, set through the host.
    let set = pair
        .as_owner(
            "set_team_updates",
            json!({"agent": pair.manager, "on": true}),
        )
        .unwrap();
    assert_eq!(set, json!({"agent": pair.manager, "on": true}));
    wait("the override listed", || pair.shown() == json!(true));
    assert_eq!(pair.inside_global(), json!(false));

    // Named by its process key, the answer names its conversation, wrapped.
    let process = pair
        .host
        .agents(NAME)
        .into_iter()
        .find(|agent| agent["conversation_key"] == pair.manager)
        .unwrap()["process_key"]
        .clone();
    let set = pair
        .as_owner("set_team_updates", json!({"agent": process, "on": false}))
        .unwrap();
    assert_eq!(set, json!({"agent": pair.manager, "on": false}));
    wait("the override gone", || pair.shown() == json!(false));

    // A member leads no team, as on the host.
    let refused = pair.as_owner(
        "set_team_updates",
        json!({"agent": pair.members[0], "on": true}),
    );
    assert!(format!("{:#}", refused.unwrap_err()).contains("manages no team"));

    // An agent, the host's own or a sandbox's, never sets it.
    let host_agent = pair
        .host
        .worker
        .start_agent(&pair.host.repos[NAME], "host-agent");
    for params in [
        json!({"agent": pair.manager, "on": true}),
        json!({"on": true}),
    ] {
        let refused = pair
            .host
            .worker
            .as_agent(&host_agent, "set_team_updates", params);
        assert!(
            format!("{:#}", refused.unwrap_err()).contains("owner_only"),
            "an agent set Manager updates"
        );
    }
    assert_eq!(pair.shown(), json!(false));
}

#[test]
fn a_sandbox_follows_the_hosts_global_setting_and_a_sandbox_that_strays_returns() {
    let pair = pair();
    wait("the sandbox's team listed", || pair.shown() == json!(false));

    // The host commits its own, then each sandbox follows on its own refresh.
    let set = pair
        .as_owner("set_team_updates", json!({"on": true}))
        .unwrap();
    assert_eq!(set, json!({"on": true}));
    wait("the sandbox follows the global setting", || {
        pair.inside_global() == json!(true) && pair.shown() == json!(true)
    });

    // One set inside to differ is brought back to the host's.
    let inside = pair.host.inside(NAME);
    inside
        .as_agent(&inside.owner(), "set_team_updates", json!({"on": false}))
        .unwrap();
    wait("the sandbox is brought back", || {
        pair.inside_global() == json!(true)
    });

    // A manager's own setting is stored whatever the global one is, and no
    // change of the global one touches it.
    pair.as_owner(
        "set_team_updates",
        json!({"agent": pair.manager, "on": false}),
    )
    .unwrap();
    wait("the override listed", || pair.shown() == json!(false));
    assert_eq!(pair.inside_global(), json!(true));
    for global in [false, true] {
        pair.as_owner("set_team_updates", json!({"on": global}))
            .unwrap();
        wait("the sandbox follows", || {
            pair.inside_global() == json!(global)
        });
        assert_eq!(pair.shown(), json!(false), "the override stays");
    }

    // A refused call changes nothing in a sandbox.
    let refused = pair.as_owner("set_team_updates", json!({"on": "yes"}));
    assert!(refused.is_err());
    assert_eq!(pair.inside_global(), json!(true));
    assert_eq!(pair.shown(), json!(false));
}

#[test]
fn a_sandbox_managers_turn_for_a_team_update_is_quiet_unless_its_setting_is_on() {
    let pair = quiet_team();
    wait("the sandbox's team listed", || pair.shown() == json!(false));
    let quiet = || {
        pair.host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["conversation_key"] == pair.manager)
            .map(|agent| agent["quiet"].clone())
    };
    let told = |from: usize| {
        pair.typed(pair.manager_pid)
            .get(from..)
            .is_some_and(|text| text.contains(NOTICE))
    };

    // Off: the sandbox's relay sends the update quietly, and the host lists
    // the manager's turn so.
    let before = pair.typed(pair.manager_pid).len();
    pair.turn(&pair.member_agents[0], "MEMBER_ONE");
    wait("the manager told", || told(before));
    wait("its turn is quiet", || quiet() == Some(json!(true)));
    pair.turn(&pair.manager_agent, "MANAGER_ONE");

    // On, for this manager: the turn an update starts alerts as any does.
    pair.as_owner(
        "set_team_updates",
        json!({"agent": pair.manager, "on": true}),
    )
    .unwrap();
    let before = pair.typed(pair.manager_pid).len();
    pair.turn(&pair.member_agents[1], "MEMBER_TWO");
    wait("the manager told again", || told(before));
    wait("its turn is no quiet one", || quiet() == Some(json!(false)));
}

/// The turn the sandbox's `agent` ends, as a harness's hook journals it: the
/// sandbox's own worker routes it, and the host hears of it through the
/// activity feed.
fn journal_turn(pair: &Pair, agent: &super::Agent, title: &str) {
    let inside = pair.host.inside(NAME);
    let listed = inside.call("list_agents", json!({})).unwrap()["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["pid"] == agent.pid)
        .cloned()
        .unwrap();
    let text = |field: &str| listed[field].as_str().unwrap_or_default().to_owned();
    let process = text("process_key");
    let (boot, provider, pid, start) = vendetta_protocol::process_identity(&process).unwrap();
    let entry = vendetta_protocol::history::Entry {
        boot: boot.to_owned(),
        server: String::new(),
        managed: false,
        pane: String::new(),
        tmux_session: String::new(),
        provider: provider.to_owned(),
        pid,
        process_start: start.to_owned(),
        session_id: text("session_id"),
        cwd: text("cwd"),
        session_file: String::new(),
        session_profile_id: None,
        exited: false,
        state: vendetta_protocol::State::Input,
        activity: Some(vendetta_protocol::history::Activity::Completed),
        detail: "Turn complete".into(),
        background: Vec::new(),
        turn: None,
        updated_ms: chrono::Utc::now().timestamp_millis(),
        title: title.into(),
        project: NAME.into(),
        tab: String::new(),
    };
    let directory = inside.run(vendetta_agents::agents::history::directory);
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join(format!(
        "hook-fixture-{}-{}.json",
        agent.pid, entry.updated_ms
    ));
    std::fs::write(file, serde_json::to_vec(&[entry]).unwrap()).unwrap();
}

#[test]
fn a_sandbox_managers_quiet_reply_stays_silent_on_the_host_through_the_activity_feed() {
    let pair = quiet_team();
    wait("the sandbox's team listed", || pair.shown() == json!(false));
    let alerts = || -> Vec<String> {
        pair.host.worker.call("notifications", json!({})).unwrap()["notifications"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|alert| alert["agent"].as_str().map(str::to_owned))
            .collect()
    };
    let told = |from: usize| {
        pair.typed(pair.manager_pid)
            .get(from..)
            .is_some_and(|text| text.contains(NOTICE))
    };

    // Off: the turn a team update starts ends quietly, and the host's owner
    // hears nothing of it.
    let before = pair.typed(pair.manager_pid).len();
    pair.turn(&pair.member_agents[0], "MEMBER_ONE");
    wait("the manager told", || told(before));
    let quiet = |quiet: bool| {
        let mut agents = pair.host.agents(NAME).into_iter();
        agents.any(|agent| agent["conversation_key"] == pair.manager && agent["quiet"] == quiet)
    };
    wait("its turn is quiet", || quiet(true));
    journal_turn(&pair, &pair.manager_agent, "QUIET_MANAGER");
    pair.turn(&pair.manager_agent, "MANAGER_ONE");

    // On: the next one alerts as any reply does, which proves the first was
    // heard of, and passed over.
    pair.as_owner(
        "set_team_updates",
        json!({"agent": pair.manager, "on": true}),
    )
    .unwrap();
    let before = pair.typed(pair.manager_pid).len();
    pair.turn(&pair.member_agents[1], "MEMBER_TWO");
    wait("the manager told again", || told(before));
    // The last turn's mark goes once the send returns, after its text is typed.
    wait("its turn is not quiet", || quiet(false));
    journal_turn(&pair, &pair.manager_agent, "LOUD_MANAGER");
    wait("the loud reply alerts", || {
        alerts().iter().any(|agent| agent == "LOUD_MANAGER")
    });
    assert!(
        !alerts().iter().any(|agent| agent == "QUIET_MANAGER"),
        "the quiet reply alerted the host's owner: {:?}",
        alerts()
    );
}
