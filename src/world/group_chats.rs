//! A group chat on a running worker that keeps it itself (docs/protocol.md, "Group chats"): the
//! owner writes, an agent asks another, a restart comes in between, and Stop ends what runs.

use super::{
    team_relay::{SOON, Team},
    *,
};
use vendetta_protocol::{
    logged_key,
    prompt_lines::Own,
    rpc::group_chats::{AskEnd, AskIs, GroupChat, GroupChats, HARNESS},
};

pub(super) const GROUP: &str = "7c1f09ab52e6d344";

/// `api` and `web` at rest on a worker that keeps groups.
pub(super) fn team() -> Team {
    Team::placed_with(
        "[features]\ngroups = true\n",
        &["api", "web"],
        |worker, _| (worker.dir.join("work"), None),
        &[
            ("VENDETTA_TEST_INBOX_AGAIN_MS", "50"),
            ("VENDETTA_TEST_INBOX_RARELY_MS", "50"),
            ("VENDETTA_TEST_GROUP_SETTLE_MS", "500"),
            ("VENDETTA_TEST_GROUP_RETRY_MS", "50"),
            ("VENDETTA_TEST_GROUP_AGAIN_MS", "50"),
            ("VENDETTA_TEST_GROUP_RARELY_MS", "500"),
            ("VENDETTA_TEST_PEER_RELOAD_MS", "200"),
        ]
        .into_iter()
        .chain(SOON)
        .collect::<Vec<_>>(),
    )
}

pub(super) fn owner(team: &Team, method: &str, params: Value) -> Value {
    let answer = team.as_owner(method, params);
    answer.unwrap_or_else(|error| panic!("{method}: {error:#}"))
}

pub(super) fn create(team: &Team) {
    let agents: Vec<Value> = ["api", "web"]
        .iter()
        .map(|name| json!({"agent": team.key[*name]}))
        .collect();
    let new = json!({"group": GROUP, "title": "Launch", "agents": agents});
    let made: GroupChat = serde_json::from_value(owner(team, "group_create", new)).unwrap();
    let names: Vec<&str> = made.members.iter().map(|one| one.name.as_str()).collect();
    assert_eq!(names, ["api", "web"]);
}

/// Sends `text` and gives its number.
pub(super) fn send(team: &Team, id: &str, text: &str, re: Option<i64>) -> i64 {
    let new = json!({"group": GROUP, "client_id": id, "text": text, "re": re});
    owner(team, "group_send", new)["n"].as_i64().unwrap()
}

pub(super) fn group(team: &Team) -> GroupChat {
    let listed: GroupChats = serde_json::from_value(owner(team, "group_list", json!({}))).unwrap();
    listed.groups.into_iter().next().expect("the group")
}

/// Waits until the ask of `member` in message `row` is `state`.
pub(super) fn asked(team: &Team, (row, member): (i64, u32), state: AskIs) -> GroupChat {
    let mut last = GroupChat::default();
    wait(&format!("{member} in {row} is {state:?}"), || {
        last = group(team);
        let ask = last
            .asks
            .iter()
            .find(|ask| (ask.row, ask.member) == (row, member));
        ask.is_some_and(|ask| ask.state == state)
    });
    last
}

/// The group's chat, as the log lists it.
fn chat(team: &Team) -> Option<String> {
    let listed = owner(team, "chat_log_chats", json!({}));
    let key = logged_key(HARNESS, GROUP);
    let mut chats = listed["chats"].as_array().unwrap().iter();
    let chat = chats.find(|chat| chat["harness"] == HARNESS && chat["conversation"] == key)?;
    Some(chat["id"].as_str().unwrap().to_owned())
}

/// The messages and replies of the group: who said it, its number, and what.
fn said(team: &Team) -> Vec<(u64, i64, String)> {
    let page = owner(team, "chat_log_page", json!({"chat": chat(team).unwrap()}));
    let rows = page["rows"].as_array().unwrap().iter();
    rows.filter(|row| row["kind"] != "notice")
        .map(|row| {
            let from = row["data"]["from"].as_u64().unwrap();
            let text = row["text"].as_str().unwrap().to_owned();
            (from, row["n"].as_i64().unwrap(), text)
        })
        .collect()
}

fn taken(team: &Team, name: &str) -> Vec<String> {
    let mut taken = team.agent(name).received();
    taken.retain(|text| text.starts_with(Own::Group.line()));
    taken
}

/// `name` took its `nth` turn, which says `text`, and works on it.
pub(super) fn works(team: &Team, name: &str, nth: usize, text: &str) {
    wait(&format!("{name}'s turn arrives"), || {
        taken(team, name).len() == nth
    });
    let prompt = taken(team, name).pop().unwrap();
    assert!(prompt.contains(text), "{prompt}");
    team.worker.prompt_record(team.agent(name), &prompt);
    team.run(name);
}

pub(super) fn answers(team: &Team, name: &str, text: &str) {
    team.worker.answer_record(team.agent(name), text);
    team.set(name, json!({"state": "idle", "detail": "Done"}));
}

/// What the owner was told of the group, oldest first; nobody else reads any of it.
fn alerts(team: &Team) -> Vec<String> {
    let of_group = |kept: Value| -> Vec<String> {
        let alerts = kept["alerts"].as_array().unwrap().iter().rev();
        let opens = json!({"kind": "group", "name": GROUP});
        alerts
            .filter(|alert| alert["origin"]["target"] == opens)
            .map(|alert| alert["text"].as_str().unwrap().to_owned())
            .collect()
    };
    let others = team.worker.call("alerts", json!({})).unwrap();
    assert!(of_group(others).is_empty());
    of_group(team.as_owner("alerts", json!({})).unwrap())
}

#[test]
fn a_group_goes_on_over_a_restart_and_one_agent_asks_the_other() {
    let team = team();
    create(&team);
    let first = send(&team, "first", "@api How far is it?", None);
    assert_eq!(send(&team, "first", "@api How far is it?", None), first);
    works(&team, "api", 1, "How far is it?");
    asked(&team, (first, 1), AskIs::Given);

    let team = team.restarted();
    team.worker.seen_running(team.agent("api"));
    answers(&team, "api", "Nearly. @web, is the page done?");
    asked(&team, (first, 1), AskIs::Answered);
    works(&team, "web", 1, "is the page done?");
    answers(&team, "web", "WEB_REPLY");
    wait("the other's reply", || said(&team).len() == 3);
    let rows = said(&team);
    let texts: Vec<_> = rows.iter().map(|(who, _, text)| (*who, &**text)).collect();
    let expected = [
        (0, "@api How far is it?"),
        (1, "Nearly. @web, is the page done?"),
        (2, "WEB_REPLY"),
    ];
    assert_eq!(texts, expected);
    asked(&team, (rows[1].1, 2), AskIs::Answered);

    // A reply asks whose message it answers.
    let second = send(&team, "second", "Show me", Some(rows[2].1));
    works(&team, "web", 2, "Show me");
    answers(&team, "web", "SHOWN");
    asked(&team, (second, 2), AskIs::Answered);
    assert_eq!(taken(&team, "api").len(), 1);
    // Of each reply to them, and of the last of a round. It says who, and never what.
    wait("the owner is told", || alerts(&team).len() == 3);
    let told = [
        "Launch: api replied to you.",
        "Launch: web replied. Nothing else runs.",
        "Launch: web replied to you.",
    ];
    assert_eq!(alerts(&team), told);
    // Neither alerted for its own chat.
    assert_eq!(team.alerted("api"), Vec::<Value>::new());
    assert_eq!(team.alerted("web"), Vec::<Value>::new());

    // Its words are in the log alone.
    let file = team.worker.run(|| {
        let folder = vendetta_protocol_rt::state_directory().join("groups");
        std::fs::read_to_string(folder.join(format!("{GROUP}.json"))).unwrap()
    });
    for words in ["How far", "Nearly", "WEB_REPLY", "Show me", "SHOWN"] {
        assert!(!file.contains(words), "{file}");
    }

    owner(&team, "group_delete", json!({"group": GROUP}));
    let left = owner(&team, "group_list", json!({}));
    assert_eq!(left, json!({"groups": []}));
    assert_eq!(chat(&team), None);
}

#[test]
fn stop_ends_what_runs_and_cancels_what_waits() {
    let team = team();
    create(&team);
    // `web` has its own work, so that its turn waits.
    team.worker.prompt_record(team.agent("web"), "Go on");
    team.run("web");
    let n = send(&team, "first", "@api @web How far is it?", None);
    works(&team, "api", 1, "How far is it?");
    asked(&team, (n, 1), AskIs::Given);
    owner(&team, "group_interrupt", json!({"group": GROUP}));
    let stopped = asked(&team, (n, 2), AskIs::Cancelled);
    let web = stopped.asks.iter().find(|ask| ask.member == 2).unwrap();
    assert_eq!(web.why, Some(AskEnd::Stopped));

    // Its harness ends the turn, and then the group is at rest.
    wait("it is interrupted", || {
        team.set("api", json!({"state": "idle", "detail": "Interrupted"}));
        !group(&team).members.iter().any(|one| one.busy)
    });
    answers(&team, "web", "OWN_REPLY");
    let next = send(&team, "second", "@web And now?", None);
    works(&team, "web", 1, "And now?");
    answers(&team, "web", "NOW");
    asked(&team, (next, 2), AskIs::Answered);
    let said: Vec<String> = said(&team).into_iter().map(|(_, _, text)| text).collect();
    assert!(!said.iter().any(|text| text == "OWN_REPLY"), "{said:?}");
}

/// `vendetta group LINE` at the terminal of whom `call` asks for.
fn typed(call: vendetta_agents::agents::group_cli::Call, line: &[&str]) -> anyhow::Result<Value> {
    use clap::Parser;
    use vendetta_agents::agents::group_cli::{Group, run};
    run(call, Group::parse_from([&["group"], line].concat()).command)
}

#[test]
fn the_command_makes_reads_and_deletes_a_group_for_the_owner_alone() {
    let team = team();
    let owner = |line: &[&str]| {
        let answer = typed(&|method, params| team.as_owner(method, params), line);
        answer.unwrap_or_else(|error| panic!("{line:?}: {error:#}"))
    };
    let (api, web) = (team.key["api"].as_str(), team.key["web"].as_str());
    assert_eq!(owner(&["list"]), json!({"groups": []}));
    let made = owner(&["make", "Launch", api]);
    assert_eq!(made["members"][0]["name"], "api");
    let id = made["id"].as_str().unwrap().to_owned();
    owner(&["add", "launch", web, "--name", "Site"]);
    let sent = owner(&["send", "Launch", "@Site How far is it?"]);
    works(&team, "web", 1, "How far is it?");
    answers(&team, "web", "NEARLY");
    let mut said = Vec::new();
    wait("the reply is read", || {
        let page = owner(&["read", &id]);
        assert_eq!(
            (&page["group"], &page["title"]),
            (&json!(id), &json!("Launch"))
        );
        said = page["messages"].as_array().unwrap().clone();
        said.last().unwrap()["text"] == "NEARLY"
    });
    let notices: Vec<_> = said
        .iter()
        .filter_map(|one| one["notice"].as_str())
        .collect();
    assert_eq!(notices, ["api joined", "Site joined"]);
    let [.., asked, reply] = &said[..] else {
        panic!("{said:?}")
    };
    assert_eq!((&asked["n"], &asked["name"]), (&sent["n"], &json!("owner")));
    assert_eq!(asked["to"], json!(["Site"]));
    assert_eq!((&reply["name"], &reply["re"]), (&json!("Site"), &sent["n"]));
    // Older ones, a page at a time.
    let n = sent["n"].to_string();
    let page = owner(&["read", "Launch", "--before", &n, "--limit", "1"]);
    assert_eq!(page["messages"][0]["notice"], "Site joined");
    assert_eq!(page["more"], true);

    let by_agent =
        |method: &str, params: Value| team.worker.as_agent(team.agent("api"), method, params);
    for line in [
        &["list"][..],
        &["read", &id],
        &["send", &id, "@Site go on"],
        &["delete", &id],
    ] {
        let error = typed(&by_agent, line).unwrap_err().to_string();
        assert!(error.starts_with("owner_only"), "{line:?}: {error}");
    }

    owner(&["rename", "Launch", "Page", "--who", "Site"]);
    owner(&["rename", "Launch", "Release"]);
    let left = owner(&["remove", "Release", "Page"]);
    assert_eq!(left["members"][1]["left"], true);
    owner(&["stop", "Release"]);
    owner(&["delete", "Release"]);
    assert_eq!(owner(&["list"]), json!({"groups": []}));
}
