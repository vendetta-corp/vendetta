//! A group as the apps show it: the words of its members and asks, whom a message would ask, and
//! which agents can join.
use serde_json::{Value, json};
use vendetta_app_wire::{GroupInvite, Harness, TopicGroup};
use vendetta_kit::group::{self, ASKS_NOBODY, AskAction, GroupView, Joins};
use vendetta_kit::models::{Message, Topic};
use vendetta_kit::{row_look, rows};

const NOW: i64 = 1_800_000_000_000;

fn group(value: Value) -> TopicGroup {
    let mut full = json!({"members": [
        {"no": 1, "name": "Ana", "topic": "t1", "harness": "claude", "left": false, "busy": false},
        {"no": 2, "name": "Bo", "topic": "t2", "harness": "codex", "left": false, "busy": false},
        {"no": 3, "name": "Cy", "harness": "omp", "left": true, "busy": false},
    ], "people": [
        {"no": 4, "name": "Dee", "person": "dee"},
        {"no": 5, "name": "Eli", "person": "eli", "left": true},
    ], "asks": [], "away": false});
    for (key, value) in value.as_object().unwrap() {
        full[key] = value.clone();
    }
    serde_json::from_value(full).unwrap()
}

/// With every member's own chat here.
fn shows(group: &TopicGroup, now_ms: i64) -> GroupView {
    group::view(group, |_| true, now_ms)
}

fn ask(state: &str, from: u32, why: Option<&str>, again: bool) -> Value {
    json!({"row": 7, "from": from, "member": 2, "state": state, "why": why, "again": again})
}

/// What the ask's line says, its press, and whether it can be cancelled.
fn said(
    state: &str,
    from: u32,
    why: Option<&str>,
    again: bool,
) -> (String, Option<AskAction>, bool) {
    let group = group(json!({"asks": [ask(state, from, why, again)]}));
    let mut asks = shows(&group, NOW).asks;
    let line = asks.remove(0);
    assert_eq!((line.row, line.member), (7, 2));
    (line.words, line.action, line.cancels)
}

#[test]
fn each_ask_says_how_it_stands_and_offers_what_can_be_done() {
    let resend = Some(AskAction::Resend);
    let cases = [
        (("waiting", 0, None, false), ("Bo is next", None, true)),
        (("given", 0, None, false), ("Bo is answering", None, false)),
        (
            ("held", 0, None, false),
            ("Bo waits for you", Some(AskAction::LetAnswer), true),
        ),
        (
            ("held", 1, None, false),
            ("Ana asks Bo", Some(AskAction::LetAnswer), true),
        ),
        (
            ("own_chat", 0, None, false),
            ("Bo answered in its own chat", None, false),
        ),
        (
            ("may_have_arrived", 0, None, true),
            ("Bo may not have got this", resend, false),
        ),
        (
            ("unanswered", 0, Some("error"), true),
            ("Bo stopped on an error", resend, false),
        ),
        (
            ("unanswered", 0, Some("a new why"), true),
            ("Bo didn't answer", resend, false),
        ),
        (
            ("cancelled", 0, Some("owner"), false),
            ("You took back what Bo was asked", None, false),
        ),
        (
            ("cancelled", 4, Some("author"), false),
            ("Dee took back what Bo was asked", None, false),
        ),
        (
            ("unanswered", 0, Some("stopped"), true),
            ("Bo was stopped", resend, false),
        ),
        (
            ("held", 4, None, false),
            ("Dee asks Bo", Some(AskAction::LetAnswer), true),
        ),
    ];
    for ((state, from, why, again), (words, action, cancels)) in cases {
        let want = (words.to_owned(), action, cancels);
        assert_eq!(said(state, from, why, again), want, "{state} {why:?}");
    }
    // Answered here: the answer says it. One this app doesn't know says nothing.
    for state in ["answered", "a new state"] {
        let group = group(json!({"asks": [ask(state, 0, None, true)]}));
        assert!(shows(&group, NOW).asks.is_empty(), "{state}");
    }
}

#[test]
fn what_holds_a_member_up_is_said_at_its_ask_and_in_its_row() {
    let words = |waits_for: &str, state: &str| {
        let mut group = group(json!({"asks": [ask(state, 0, None, false)]}));
        group.members[1].waits_for = Some(waits_for.into());
        let view = shows(&group, NOW);
        (view.asks[0].words.clone(), view.members[1].words.clone())
    };
    let both = |ask: &str, row: &str| (ask.to_owned(), row.to_owned());
    assert_eq!(
        words("approval", "given"),
        both("Bo needs your approval", "Needs your approval")
    );
    assert_eq!(
        words("question", "given"),
        both("Bo has a question for you", "Has a question for you")
    );
    assert_eq!(
        words("working", "waiting"),
        both("Bo is busy with something else", "Busy with something else")
    );
    assert_eq!(words("working", "given").0, "Bo is answering");
    assert_eq!(
        words("limit", "waiting"),
        both("Bo is at its usage limit", "At its usage limit")
    );
    assert_eq!(words("something new", "waiting").0, "Bo is next");
}

#[test]
fn a_member_whose_chat_is_not_here_is_gone_only_while_the_group_is_reached() {
    let words = |more: Value| {
        let mut group = group(more);
        // Whose chat it is isn't known here.
        group.members[1].topic = None;
        let view = group::view(&group, |own| own != "t1", NOW);
        [0, 1].map(|at| view.members[at].words.clone())
    };
    let both = |says: &str| [says.to_owned(), says.to_owned()];
    assert_eq!(words(json!({})), both("Its chat is gone"));
    assert_eq!(words(json!({"away": true})), both("Can't be reached now"));
    // A person hears nothing of another's chats.
    assert_eq!(words(json!({"you": 4})), both(""));
    assert_eq!(
        shows(&group(json!({"away": true})), NOW).members[0].words,
        ""
    );
}

#[test]
fn stop_shows_while_something_waits_or_runs_and_nothing_is_offered_while_the_group_is_away() {
    assert!(!shows(&group(json!({})), NOW).stops);
    let held = json!({"asks": [ask("held", 1, None, false), ask("unanswered", 0, None, true)]});
    let mut one = group(held);
    let view = shows(&one, NOW);
    assert!(view.stops && view.note.is_none() && !view.closed);
    assert_eq!(view.members.len(), 2, "who left has no row");
    one.members[0].busy = true;
    assert!(shows(&one, NOW).members[0].stops);
    one.away = true;
    let away = shows(&one, NOW);
    assert!(!away.stops && !away.members[0].stops && !away.closed);
    assert!(away.note.unwrap().contains("can't be reached"));
    assert!(
        away.asks
            .iter()
            .all(|ask| ask.action.is_none() && !ask.cancels)
    );
    one.rests = Some("It needs an update.".into());
    let rests = shows(&one, NOW);
    assert_eq!(rests.note.as_deref(), Some("It needs an update."));
    assert!(!rests.closed && !rests.stops, "what is written waits");
    one.away = false;
    one.out_of_use = Some("Its messages are gone.".into());
    let closed = shows(&one, NOW);
    assert!(closed.closed && !closed.stops);
    assert_eq!(closed.note.as_deref(), Some("Its messages are gone."));
}

/// The `n`th message of the group's chat, written by `by`.
fn message(n: u32, by: u32, reply_to: Option<u32>) -> Message {
    let from = if by == 0 { "owner" } else { "agent" };
    Message::from_json(
        json!({"id": n.to_string(), "ts": NOW + i64::from(n), "from": from,
        "kind": "text", "rev": 0, "format": "markdown", "topic": "g", "text": "words",
        "reply_to": reply_to.map(|n| n.to_string()), "in_group": {"n": n, "by": by, "to": []}}),
    )
    .unwrap()
}

#[test]
fn a_run_ends_where_another_member_writes_and_a_quote_names_who_wrote_it() {
    let list = [
        message(1, 1, None),
        message(2, 1, None),
        message(3, 2, Some(2)),
        message(4, 1, Some(3)),
    ];
    let options = rows::RowsOptions {
        rows: 60,
        show_thinking: false,
        show_tool_calls: true,
        show_live_diffs: true,
        running: false,
        mode: vendetta_kit::transcript::ViewMode::All,
    };
    let drawn = rows::chat_rows(&list, &options);
    let group = group(json!({}));
    let looks = row_look::looks(&list, &drawn, |_| 0, Some(&group));
    let runs: Vec<_> = looks.iter().map(|look| (look.first, look.last)).collect();
    assert_eq!(
        runs,
        [(true, false), (false, true), (true, true), (true, true)]
    );
    let quoted: Vec<_> = looks
        .iter()
        .map(|look| look.quote_from.as_deref())
        .collect();
    assert_eq!(quoted, [None, None, Some("Ana"), Some("Bo")]);
    // Its name and picture stand over the first of a run.
    let writers: Vec<_> = (looks.iter())
        .map(|look| look.writer.as_ref().map(|writer| writer.name.as_str()))
        .collect();
    assert_eq!(writers, [Some("Ana"), None, Some("Bo"), Some("Ana")]);
    let own = message(5, 0, None);
    assert_eq!(row_look::sender_name(&own, Some(&group)), "You");
}

#[test]
fn a_message_that_names_nobody_says_so_before_it_goes() {
    assert!(ASKS_NOBODY.contains('@'));
    let group = group(json!({}));
    let nobody = |text: &str, replied: Option<u32>| {
        let replied = replied.map(|by| message(1, by, None));
        group::asks_nobody(&group, text, replied.as_ref())
    };
    assert!(nobody("what do you think?", None));
    assert!(!nobody("@Bo what do you think?", None));
    // Who left is asked nothing, nor is the owner, by name or by a reply.
    assert!(nobody("@Cy and @owner", None));
    assert!(!nobody("and why?", Some(2)));
    assert!(nobody("and why?", Some(3)) && nobody("and why?", Some(0)));
    assert!(!nobody("@Ana, and why?", Some(3)));
}

/// The same group as Dee has it: only who is in it now, and only her asks.
fn dees(asks: Value) -> TopicGroup {
    serde_json::from_value(json!({"you": 4, "asks": asks,
        "members": [{"no": 1, "name": "Ana"}, {"no": 2, "name": "Bo"}],
        "people": [{"no": 4, "name": "Dee"}, {"no": 6, "name": "Fay"}]}))
    .unwrap()
}

#[test]
fn a_person_is_offered_nothing_that_is_the_owners() {
    let says = |state: &str, why: Option<&str>, again: bool| {
        let view = shows(&dees(json!([ask(state, 4, why, again)])), NOW);
        let line = view.asks.into_iter().next().unwrap();
        assert_eq!(line.card, None);
        (line.words, line.action, line.cancels)
    };
    let held = "Bo answers once the owner lets it";
    assert_eq!(says("held", None, true), (held.to_owned(), None, true));
    let took = "The owner took back what Bo was asked";
    assert_eq!(
        says("cancelled", Some("owner"), false),
        (took.to_owned(), None, false)
    );
    let took = "You took back what Bo was asked";
    assert_eq!(says("cancelled", Some("author"), false).0, took);
    let failed = says("unanswered", Some("failed"), true);
    let resend = Some(AskAction::Resend);
    assert_eq!(failed, ("Bo couldn't answer".to_owned(), resend, false));

    let mut group = dees(json!([ask("given", 4, None, false)]));
    let row = |group: &TopicGroup| {
        let view = shows(group, NOW);
        (view.asks[0].words.clone(), view.members[1].words.clone())
    };
    group.members[1].waits_for = Some("owner".into());
    let waits = ("Bo waits for the owner", "Waits for the owner");
    assert_eq!(row(&group), (waits.0.to_owned(), waits.1.to_owned()));
    group.members[1].waits_for = Some("turn".into());
    assert_eq!(row(&group).1, "Waits its turn");

    let view = shows(&group, NOW);
    assert!(!view.changes && view.leaves && view.stops);
    let people: Vec<_> = (view.people.iter())
        .map(|row| (row.no, row.name.as_str(), row.words.as_str()))
        .collect();
    let there = [(0, "The owner", ""), (4, "Dee", "You"), (6, "Fay", "")];
    assert_eq!(people, there);
    group.away = true;
    assert!(!shows(&group, NOW).leaves);
    // No chat of theirs is any of the group's.
    let titles = ["Notes".to_owned(), "Bo".to_owned()];
    assert_eq!(group::read_as_members(&group, &titles), [0, 1]);
}

/// One who wrote it, and what each reader is told of who did.
#[test]
fn every_row_is_told_by_name_and_a_person_never_as_an_agent_or_the_owner() {
    let said = |by: u32, more: Value| {
        let mut said = json!({"n": by + 1, "by": by});
        for (key, value) in more.as_object().unwrap() {
            said[key] = value.clone();
        }
        let is_agent = (1..4).contains(&by);
        let from = if is_agent { "agent" } else { "owner" };
        let mut message = json!({"id": format!("m{by}"), "ts": NOW, "from": from, "kind": "text", "rev": 0, "format": "markdown",
            "text": "words", "in_group": said});
        if !is_agent && more["yours"] != true {
            message["origin"] = json!({"kind": "person", "name": "Then"});
        }
        Message::from_json(message).unwrap()
    };
    let look = |group: &TopicGroup, message: &Message| {
        let options = rows::RowsOptions {
            rows: 60,
            show_thinking: false,
            show_tool_calls: true,
            show_live_diffs: true,
            running: false,
            mode: vendetta_kit::transcript::ViewMode::Reply,
        };
        let list = [message.clone()];
        let drawn = rows::chat_rows(&list, &options);
        row_look::looks(&list, &drawn, |_| 0, Some(group)).remove(0)
    };
    let writer = |group: &TopicGroup, message: &Message| {
        let look = look(group, message);
        (look.kind, look.writer.map(|writer| writer.name))
    };
    use row_look::RowKind::{Bubble, Origin};
    let owners = group(json!({}));
    let none = || json!({});
    let dee = said(4, none());
    assert_eq!(writer(&owners, &dee), (Origin, Some("Dee".into())));
    assert_eq!(row_look::sender_name(&dee, Some(&owners)), "Dee");
    assert_eq!(
        writer(&owners, &said(1, none())),
        (Bubble, Some("Ana".into()))
    );
    let own = said(0, json!({"yours": true}));
    assert_eq!(writer(&owners, &own), (Bubble, None));

    let hers = dees(json!([]));
    let own = said(4, json!({"yours": true}));
    assert_eq!(writer(&hers, &own), (Bubble, None));
    assert_eq!(row_look::sender_name(&own, Some(&hers)), "You");
    let owner = said(0, none());
    assert_eq!(writer(&hers, &owner), (Origin, Some("the owner".into())));
    assert_eq!(row_look::sender_name(&owner, Some(&hers)), "The owner");
    // One who left is told by the name they had.
    let left = said(3, json!({"name": "Cy"}));
    assert_eq!(writer(&hers, &left), (Bubble, Some("Cy".into())));

    let more = json!({"cut": true, "re_earlier": true, "linked": 2,
        "withheld": [{"mime": "text/plain", "size": 9}]});
    let look = look(&hers, &said(1, more));
    assert_eq!(look.quote.as_deref(), Some("An earlier message"));
    assert_eq!(
        look.marks,
        [
            "It was longer. The rest stays with the owner.",
            "A file (9 bytes) only the owner can open.",
            "2 linked files stay with the owner."
        ]
    );
}

#[test]
fn a_person_is_added_with_what_that_means_said() {
    let invite = |person: &str, name: &str| GroupInvite {
        person: person.into(),
        name: name.into(),
    };
    let mut group = group(json!({}));
    let people = [
        invite("dee", "Dee"),
        invite("eli", "Eli"),
        invite("al", "al"),
    ];
    let rows = group::invites(&group, &people);
    let rows: Vec<_> = (rows.iter())
        .map(|row| (row.person.as_str(), row.why.as_deref()))
        .collect();
    let there = Some("In the group already");
    assert_eq!(rows, [("al", None), ("eli", None), ("dee", there)]);
    assert_eq!(
        group::adding_person(&group, "Eli", false),
        "Eli can read what is said here from now on and ask these agents, which answer from all \
         they know. Approvals stay yours. These agents work with your files."
    );
    group.sandbox = Some("play".into());
    assert_eq!(
        group::adding_person(&group, "Eli", true),
        "Eli can read all that was said here and ask these agents, which answer from all they \
         know. Approvals stay yours."
    );
    let dee = group.people[0].clone();
    group.people = vec![dee; 32];
    assert!(shows(&group, NOW).full_of_people.is_some());
    let why = group::invites(&group, &people)[0].why.clone();
    assert_eq!(why.as_deref(), Some("A group has 32 people at most"));
}

/// "Backend", and "Backend API" as the last of the others.
fn backends(others: Value) -> TopicGroup {
    let mut members = vec![json!({"no": 1, "name": "Backend", "topic": "t1", "harness": "claude"})];
    members.extend(others.as_array().unwrap().iter().cloned());
    group(json!({ "members": members }))
}

#[test]
fn the_name_of_one_that_left_asks_nobody_until_another_has_it() {
    let left = json!({"no": 2, "name": "Backend API", "harness": "codex", "left": true});
    let gone = backends(json!([left]));
    assert!(group::asks_nobody(&gone, "@Backend API go on", None));
    assert!(!group::asks_nobody(&gone, "@Backend go on", None));
    let new = json!({"no": 3, "name": "Backend API", "topic": "t3", "harness": "codex"});
    let again = backends(json!([left, new]));
    assert!(!group::asks_nobody(&again, "@Backend API go on", None));
}

#[test]
fn the_menu_leaves_out_what_would_ask_a_member() {
    let titles = [
        "Backend API",
        "backend",
        "Backend cleanup",
        "Backends",
        "The Backend",
    ];
    let titles = titles.map(str::to_owned);
    let alone = backends(json!([]));
    assert_eq!(group::read_as_members(&alone, &titles), [0, 1, 2]);
    // One that left has its name read as its own: it asks nobody, so it may stand.
    let left = json!({"no": 2, "name": "Backend API", "harness": "codex", "left": true});
    assert_eq!(
        group::read_as_members(&backends(json!([left])), &titles),
        [1, 2]
    );
}

fn topic(id: &str, title: &str, more: Value) -> Topic {
    let mut topic = Topic {
        id: id.into(),
        title: title.into(),
        provider: Some("claude".into()),
        ..Topic::default()
    };
    if let Some(name) = more["sandbox"].as_str() {
        let sandbox = json!({"name": name, "state": "running"});
        topic.sandbox = Some(serde_json::from_value(sandbox).unwrap());
    }
    if more["ended"].is_string() {
        topic.ended = Some("over".into());
    }
    if let Some(provider) = more["provider"].as_str() {
        topic.provider = Some(provider.into());
    }
    if more["group"].is_object() {
        topic.group_chat = Some(group(more["group"].clone()));
    }
    topic
}

fn harnesses() -> Vec<Harness> {
    let harness = |id: &str, capabilities: Value| {
        serde_json::from_value(json!({"id": id, "name": id, "capabilities": capabilities,
            "efforts": [], "launchable": true, "running": true}))
        .unwrap()
    };
    vec![
        harness("claude", json!(["transcripts"])),
        harness("bare", json!([])),
    ]
}

fn why<'a>(rows: &'a [Joins], topic: &str) -> Option<&'a str> {
    let row = rows.iter().find(|row| row.topic == topic).unwrap();
    row.why.as_deref()
}

#[test]
fn an_agent_that_cannot_join_says_why_and_stands_last() {
    let topics = [
        topic("t9", "Zed", json!({})),
        topic("t1", "Ana", json!({})),
        topic("s", "Boxed", json!({"sandbox": "play"})),
        topic("e", "Old", json!({"ended": "over"})),
        topic("b", "Bare", json!({"provider": "bare"})),
        topic("g", "A group", json!({"group": {}})),
    ];
    let known = harnesses();
    // A new group: the first one picked says where all of them work.
    let rows = group::joins(topics.iter(), None, &[], &known);
    let order: Vec<&str> = rows.iter().map(|row| row.topic.as_str()).collect();
    assert_eq!(order, ["t1", "s", "t9", "b", "e"], "a group is none");
    assert_eq!(why(&rows, "b"), Some("Its messages aren't kept"));
    assert_eq!(why(&rows, "e"), Some("Its conversation can't go on"));
    let rows = group::joins(topics.iter(), None, &["t9"], &known);
    assert_eq!(
        why(&rows, "s"),
        Some("It works in a sandbox, the others don't")
    );
    let rows = group::joins(topics.iter(), None, &["s"], &known);
    assert_eq!(why(&rows, "s"), None, "one picked can be taken out");
    assert_eq!(why(&rows, "t9"), Some("The others work in a sandbox"));
    // One that is: its members, and its place.
    let one = group(json!({}));
    let rows = group::joins(topics.iter(), Some(&one), &[], &known);
    assert_eq!(why(&rows, "t1"), Some("In the group already"));
    assert_eq!(why(&rows, "t9"), None);
}

#[test]
fn eight_agents_fill_a_group() {
    let topics: Vec<Topic> = (0..9)
        .map(|n| topic(&format!("t{n}"), &format!("Agent {n}"), json!({})))
        .collect();
    let picked = ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"];
    let rows = group::joins(topics.iter(), None, &picked, &harnesses());
    assert_eq!(why(&rows, "t8"), Some("A group has 8 agents at most"));
    assert_eq!(why(&rows, "t0"), None);
    let rows = group::joins(topics.iter(), None, &picked[1..], &harnesses());
    assert_eq!(why(&rows, "t8"), None);
}

#[test]
fn a_member_that_asks_the_owner_has_its_card_under_the_newest_message_it_answers() {
    let given = |row: u64| json!({"row": row, "from": 0, "member": 2, "state": "given"});
    let mut group = group(json!({"asks": [given(7), given(9)]}));
    let cards = |group: &TopicGroup| -> Vec<Option<String>> {
        let asks = shows(group, NOW).asks;
        asks.into_iter().map(|ask| ask.card).collect()
    };
    assert_eq!(cards(&group), [None, None], "it only works");
    for waits_for in ["question", "approval"] {
        group.members[1].waits_for = Some(waits_for.into());
        assert_eq!(cards(&group), [None, Some("t2".to_owned())], "{waits_for}");
    }
    // What it asks in its own chat, for work that isn't the group's, stays there.
    for ask in &mut group.asks {
        ask.state = "waiting".into();
    }
    assert_eq!(cards(&group), [None, None]);
}

#[test]
fn a_group_says_first_what_waits_for_the_owner() {
    let ask = |member: u32, state: &str| json!({"row": 7, "from": 0, "member": member, "state": state, "why": "error"});
    let says = |asks: Value| shows(&group(json!({"asks": asks})), NOW).says;
    assert_eq!(says(json!([])), None);
    assert_eq!(says(json!([ask(1, "unanswered")])), None, "it is over");
    assert_eq!(says(json!([ask(1, "given")])).unwrap(), "Ana is answering");
    assert_eq!(
        says(json!([ask(1, "given"), ask(2, "held")])).unwrap(),
        "Bo waits for you · 1 more"
    );
}

#[test]
fn what_members_ask_counts_in_their_chats_or_once_in_the_group_while_one_has_none_here() {
    use vendetta_app_wire::GroupMember;
    use vendetta_kit::models::AgentState;
    let counted = |state, members: &[(Option<&str>, Option<&str>, bool)]| {
        let members = members.iter().map(|(waits_for, topic, left)| GroupMember {
            topic: topic.map(str::to_owned),
            waits_for: waits_for.map(str::to_owned),
            left: *left,
            ..GroupMember::default()
        });
        let group = TopicGroup {
            members: members.collect(),
            ..TopicGroup::default()
        };
        let topic = Topic {
            state,
            group_chat: Some(group),
            ..Topic::default()
        };
        topic.counted()
    };
    for (state, word) in [
        (AgentState::Question, "question"),
        (AgentState::Approval, "approval"),
    ] {
        let seen = (Some(word), Some("t1"), false);
        let unseen = (Some(word), None, false);
        assert_eq!(counted(state, &[seen]), AgentState::Running);
        assert_eq!(counted(state, &[unseen]), state);
        assert_eq!(counted(state, &[seen, unseen]), state);
        // One without a chat that waits for nothing of the owner's, or left, changes nothing.
        let others = [seen, (Some("limit"), None, false), (Some(word), None, true)];
        assert_eq!(counted(state, &others), AgentState::Running);
        // Counted nowhere it would be lost.
        assert_eq!(counted(state, &[]), state);
    }
    assert_eq!(counted(AgentState::Idle, &[]), AgentState::Idle);
}

#[test]
fn a_group_says_who_else_reads_what_it_asks() {
    let says = |names: Value| shows(&group(json!({"read_by": names})), NOW).read_by;
    assert_eq!(says(json!([])), None);
    assert_eq!(
        says(json!(["Ana", "Bo"])).unwrap(),
        "Ana and Bo can read these agents' own chats, and what is asked of them here."
    );
}
