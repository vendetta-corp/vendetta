//! People in a group chat of a running worker (docs/protocol.md, "People in group chats"): what
//! one reads and writes over their own link and through their own worker, and what they never do.

use super::{
    group_chats::{GROUP, answers, asked, create, group, owner, send, team, works},
    people::{Linked, registry},
    team_relay::Team,
    worker_agents::{scripted_app, scripted_plugin},
    *,
};
use vendetta_protocol::rpc::{
    group_chats::{AskEnd, AskIs, OWNERS},
    group_people::{GROUP_FOR_PERSON, GROUP_PEOPLE, PERSONS},
};

/// The two agents' group, on a worker with the people ana and bob, who are in none.
fn with_people() -> Team {
    let team = team();
    create(&team);
    registry(&team.worker.state(), &[("ana", "Ana"), ("bob", "Bob")]);
    team
}

/// Adds ana and gives her number.
fn add_ana(team: &Team, all: bool) -> u32 {
    let new = json!({"group": GROUP, "person": "ana", "all": all});
    let added = owner(team, "group_add_person", new);
    let person = added["people"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&person["name"], &person["person"]),
        (&json!("Ana"), &json!("ana"))
    );
    u32::try_from(person["no"].as_u64().unwrap()).unwrap()
}

fn link(team: &Team, name: &str) -> Linked {
    Linked::to_admin(&team.worker, name, name)
}

fn in_group(more: Value) -> Value {
    let mut params = json!({ "group": GROUP });
    let more = more.as_object().unwrap().clone();
    params.as_object_mut().unwrap().extend(more);
    params
}

fn refused(what: &str, answer: Result<Value, String>, with: &str) {
    // Not with the answer: it has a chat's words.
    assert!(answer.is_err(), "{what} was answered");
    let error = answer.unwrap_err();
    assert!(error.contains(with), "{what}: {error}");
    for secret in ["Launch", "SECRET", "/"] {
        assert!(!error.contains(secret), "{what}: {error}");
    }
}

/// What ana reads, `(from, text)` of each message and reply.
fn read(ana: &mut Linked) -> Vec<(u64, String)> {
    let page = ana.call("person_group_read", in_group(json!({}))).unwrap();
    let rows = page["rows"].as_array().unwrap().iter();
    rows.filter(|row| ["message", "reply"].contains(&row["kind"].as_str().unwrap()))
        .map(|row| {
            let text = row["text"].as_str().unwrap();
            (row["from"].as_u64().unwrap(), text.to_owned())
        })
        .collect()
}

#[test]
fn a_person_reads_and_writes_from_their_first_row_on_and_nothing_else() {
    let team = with_people();
    let early = send(&team, "early", "SECRET plans", None);
    let no = add_ana(&team, false);
    let (mut ana, mut bob) = (link(&team, "ana"), link(&team, "bob"));

    // What was said before she came, by row, by page, by file, and quoted.
    let groups = ana.call("person_groups", json!({})).unwrap();
    assert_eq!(
        (&groups["groups"][0]["id"], &groups["groups"][0]["you"]),
        (&json!(GROUP), &json!(no))
    );
    assert_eq!(read(&mut ana), []);
    for (method, more) in [
        ("person_group_read", json!({"before": early + 1})),
        ("person_group_file", json!({"n": early, "file": 0})),
        (
            "person_group_send",
            json!({"client_id": "q", "text": "What?", "re": early}),
        ),
    ] {
        refused(
            method,
            ana.call(method, in_group(more)),
            "group_no_message:",
        );
    }

    // The owner's calls, and what only a worker says to its keeper.
    for method in OWNERS.iter().chain([&GROUP_FOR_PERSON, &GROUP_PEOPLE]) {
        refused(method, ana.call(method, in_group(json!({}))), "");
    }
    // One who is in no group hears the same as of a group that is not there.
    assert_eq!(
        bob.call("person_groups", json!({})).unwrap(),
        json!({"groups": []})
    );
    for method in PERSONS.iter().filter(|method| **method != "person_groups") {
        let more = json!({"client_id": "b", "text": "Hi", "n": 1, "file": 0});
        let answer = bob.call(method, in_group(more.clone()));
        let mut other = in_group(more);
        other["group"] = json!("0c1f09ab52e6d344");
        assert_eq!(answer, bob.call(method, other), "{method}");
        if *method != "person_group_leave" {
            refused(method, answer, "group_none:");
        }
    }

    // A call that names somebody else is hers all the same.
    let forged = json!({
        "client_id": "hers", "text": "@api How far is it?", "from": 0, "person": "bob",
        "who": {"no": 0}, "worker": "",
    });
    let sent = ana.call("person_group_send", in_group(forged)).unwrap();
    let n = sent["n"].as_i64().unwrap();
    works(
        &team,
        "api",
        1,
        "The person \"Ana\" asks you; the owner has not.",
    );
    asked(&team, (n, 1), AskIs::Given);

    // The agent asks its owner something. She learns that it does, and not what.
    let question = json!({"state": "input", "question_pending": true, "detail": "SECRET_QUESTION"});
    team.set("api", question);
    wait("ana sees that it waits for the owner", || {
        let groups = ana.call("person_groups", json!({})).unwrap();
        assert!(!groups.to_string().contains("SECRET"), "{groups}");
        groups["groups"][0]["members"][0]["state"] == "waits_for_owner"
    });
    for method in [
        "answer_question",
        "respond_approval",
        "interrupt",
        "read_agent_live",
    ] {
        let pressed = json!({"agent": team.key["api"], "id": team.key["api"]});
        refused(method, ana.call(method, pressed), "");
    }
    team.run("api");
    answers(&team, "api", "NEARLY");
    asked(&team, (n, 1), AskIs::Answered);
    let all = [
        (u64::from(no), "@api How far is it?".to_owned()),
        (1, "NEARLY".to_owned()),
    ];
    assert_eq!(read(&mut ana), all);
}

#[test]
fn a_person_who_is_removed_is_out_at_once_and_a_namesake_is_somebody_else() {
    let team = with_people();
    send(&team, "early", "SHOWN", None);
    let no = add_ana(&team, true);
    let mut ana = link(&team, "ana");
    assert_eq!(read(&mut ana), [(0, "SHOWN".to_owned())]);
    // One of hers runs, one waits behind it.
    let mut write = |id: &str, text: &str| {
        let new = json!({"client_id": id, "text": text});
        let sent = ana.call("person_group_send", in_group(new)).unwrap();
        sent["n"].as_i64().unwrap()
    };
    let first = write("first", "@api How far is it?");
    works(&team, "api", 1, "How far is it?");
    asked(&team, (first, 1), AskIs::Given);
    let second = write("second", "@api And now?");
    asked(&team, (second, 1), AskIs::Waiting);
    owner(&team, "group_remove", in_group(json!({"no": no})));
    let read_now = |ana: &mut Linked| ana.call("person_group_read", in_group(json!({})));
    refused("one who is out", read_now(&mut ana), "group_none:");
    assert_eq!(
        ana.call("person_groups", json!({})).unwrap(),
        json!({"groups": []})
    );
    let after = asked(&team, (second, 1), AskIs::Cancelled);
    let ask = after.asks.iter().find(|ask| ask.row == second).unwrap();
    assert_eq!(ask.why, Some(AskEnd::Author));

    // In again, and then removed from the host and made anew under the same name.
    let no = add_ana(&team, true);
    read_now(&mut ana).unwrap();
    let file = team.worker.state().join("instances.json");
    let people = std::fs::read_to_string(&file).unwrap();
    let anew = people.replace("2026-11-22", "2026-11-23");
    assert_ne!(anew, people);
    std::fs::write(&file, anew).unwrap();
    refused("a namesake", read_now(&mut ana), "group_none:");
    // Her group is told once this worker sees that she is gone.
    registry(&team.worker.state(), &[("bob", "Bob")]);
    wait("the first one is out", || {
        let people = group(&team).people;
        people.iter().any(|one| one.no == no && one.left)
    });
}

/// Their worker starts without them while its log can't be opened: nothing changes any more that
/// would have it told again.
#[test]
fn one_removed_while_the_log_is_in_use_is_out_once_it_opens() {
    use vendetta_message_log::{Log, Room};
    let mut team = with_people();
    let no = add_ana(&team, false);
    // `api` has its own work, so that what she asks waits.
    team.worker.prompt_record(team.agent("api"), "Go on");
    team.run("api");
    let new = in_group(json!({"client_id": "hers", "text": "@api How far is it?"}));
    let sent = link(&team, "ana").call("person_group_send", new).unwrap();
    let n = sent["n"].as_i64().unwrap();
    asked(&team, (n, 1), AskIs::Waiting);

    let runtime = PathBuf::from(team.worker.instance.var_os("XDG_RUNTIME_DIR").unwrap());
    let state = team.worker.state();
    let folder = state.join("log");
    let next = team.worker.leave(&[]).unwrap();
    people::links_end(&runtime, &people::admin());
    registry(&state, &[("bob", "Bob")]);
    let mut held = None;
    wait("the log is let go", || {
        held = Log::open(
            &folder,
            Room {
                accept: 0,
                delete: 0,
            },
        )
        .ok();
        held.is_some()
    });
    team.worker.come_back(next).unwrap();
    team.worker.seen_running(team.agent("api"));
    wait("the group is out of use", || {
        let listed = team.as_owner("group_list", json!({}));
        listed.is_ok_and(|listed| listed["groups"][0]["out_of_use"] == "log")
    });
    assert!(!group(&team).people[0].left);
    drop(held);
    wait("ana is out", || {
        let people = group(&team).people;
        people.iter().any(|one| one.no == no && one.left)
    });
    let after = asked(&team, (n, 1), AskIs::Cancelled);
    assert_eq!(after.asks[0].why, Some(AskEnd::Author));
}

/// Ana's worker with her app, which has the group.
fn with_her_app(team: &Team) -> super::worker::Worker {
    let no = add_ana(team, false);
    let ana = people::person(&team.worker, "ana", |ana, path| {
        // Her link notices soon that its other end is gone.
        ana.set_var("VENDETTA_TEST_PEER_REFRESH_MS", "500");
        scripted_app(ana, path) + &scripted_plugin(ana, path)
    });
    wait("her app is answered", || {
        app(&ana, "person_groups", json!({})).is_ok_and(|groups| groups["groups"][0]["you"] == no)
    });
    ana
}

fn app(ana: &super::worker::Worker, method: &str, params: Value) -> Result<Value, String> {
    let answer = ana.app_call(method, params);
    answer.map_err(|error| format!("{error:#}"))
}

#[test]
fn a_persons_app_asks_through_their_worker_and_nothing_else_there_does() {
    let team = with_people();
    let ana = with_her_app(&team);
    // Whoever else calls there, as an agent or another plugin does.
    let other = ana.owner();
    for method in PERSONS {
        let answer = ana.as_agent(&other, method, in_group(json!({})));
        let another = ana.plugin_call(Some((method, in_group(json!({})))));
        for answer in [answer, another] {
            let answer = answer.map_err(|error| format!("{error:#}"));
            refused(method, answer, "owner_only:");
        }
        // Hers is answered, or told what is wrong with it.
        let hers = app(&ana, method, json!({"group": "0c1f09ab52e6d344"}));
        assert!(!hers.is_err_and(|error| error.starts_with("owner_only:")));
    }

    let new = in_group(json!({"client_id": "first", "text": "@web Is it done?"}));
    let n = app(&ana, "person_group_send", new).unwrap()["n"].clone();
    works(&team, "web", 1, "Is it done?");
    asked(&team, (n.as_i64().unwrap(), 2), AskIs::Given);
}

#[test]
fn a_persons_app_sends_the_same_message_again_once_the_host_is_back_and_leaves() {
    let mut team = with_people();
    let ana = with_her_app(&team);
    let new = in_group(json!({"client_id": "first", "text": "@web Is it done?"}));
    let n = app(&ana, "person_group_send", new.clone()).unwrap()["n"].clone();
    // The host is gone, and back.
    let runtime = PathBuf::from(team.worker.instance.var_os("XDG_RUNTIME_DIR").unwrap());
    let next = team.worker.leave(&[]).unwrap();
    people::links_end(&runtime, &people::admin());
    wait("her app is told so", || {
        let answer = app(&ana, "person_groups", json!({}));
        answer.is_err_and(|error| error.starts_with("group_away:"))
    });
    team.worker.come_back(next).unwrap();
    // Sent again it is the same message.
    wait("her app is answered again", || {
        app(&ana, "person_group_send", new.clone()).is_ok_and(|sent| sent["n"] == n)
    });
    // Just back, its link may still go once more: what is `group_away` is asked again.
    let again = |method: &str, params: Value| {
        let mut last = Value::Null;
        wait(&format!("{method} is answered"), || {
            match app(&ana, method, params.clone()) {
                Ok(answer) => last = answer,
                Err(error) => {
                    assert!(error.starts_with("group_away:"), "{method}: {error}");
                    return false;
                }
            }
            true
        });
        last
    };
    again("person_group_leave", in_group(json!({})));
    again("person_group_leave", in_group(json!({})));
    assert_eq!(again("person_groups", json!({})), json!({"groups": []}));
    assert!(group(&team).people[0].left);
}

/// Her app reads on by this alone: a message that asks nobody changes nothing else.
#[test]
fn a_persons_link_tells_of_their_groups_and_of_no_other() {
    let team = with_people();
    let hears = |name: &str| {
        let mut linked = link(&team, name);
        let topics = json!({"topics": ["groups", "people"]});
        linked.call("subscribe", topics).unwrap();
        linked
    };
    let (mut ana, mut bob) = (hears("ana"), hears("bob"));
    let no = add_ana(&team, false);
    assert_eq!(ana.events_until("groups"), ["groups"]);
    send(&team, "nobody", "To nobody", None);
    assert_eq!(ana.events_until("groups"), ["groups"]);
    owner(&team, "group_remove", in_group(json!({"no": no})));
    assert_eq!(ana.events_until("groups"), ["groups"]);
    // What comes now is the first that bob hears.
    wait("bob's worker rests", || {
        registry(&team.worker.state(), &[("bob", "Bob")]);
        true
    });
    assert_eq!(bob.events_until("people"), ["people"]);
}
