//! The keeper told the lines a real Claude wrote (2.1.358), and what it says back.

use super::*;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;
use vendetta_harness::native::{self, Delivery};
use vendetta_keeper::keep::launch as read_launch;
use vendetta_keeper::wire::{Identity, Pending, Snapshot};

const MESSAGE: &str = "2b6cf5a6c0e447d4982e1d7e64ad2116";
const UUID: &str = "2b6cf5a6-c0e4-47d4-982e-1d7e64ad2116";
const ASKS: &str = r#"{"type":"control_request","request_id":"279a1c1b-c7d5-4b3b-bb99-02e50447440c","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"touch made.txt && echo hi","description":"Make"},"description":"Make","permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"touch made.txt && echo hi"}],"behavior":"allow","destination":"localSettings"},{"type":"setMode","mode":"acceptEdits","destination":"session"}],"tool_use_id":"toolu_52ce9e9c07174ecfb0de"}}"#;

/// A keeper whose Claude answered the first request, and nothing on its way.
fn keeper() -> (Keeper, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(host, Default::default(), Some(""), None).unwrap();
    keeper.settle();
    assert_eq!(state(&keeper), State::Unknown);
    let [first] = &keeper.desk.out[..] else {
        panic!("one first request")
    };
    let id = first["request_id"].clone();
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success", "request_id": id,
        "response": {"claude_code_version": "2.1.358",
            "commands": [{"name": "compact", "aliases": []}, {"name": "clear", "aliases": ["reset", "new"]}]}}}),
    );
    // It has a name, so that none is asked for.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"session_title_changed","title":"Given"}"#,
    );
    keeper.desk.out.clear();
    assert!(keeper.unfit.is_none());
    assert_eq!(state(&keeper), State::Idle);
    (keeper, folder)
}

fn state(keeper: &Keeper) -> State {
    keeper.desk.host.snapshot.as_ref().unwrap().state
}

fn hears(keeper: &mut Keeper, line: &str) {
    keeper.heard(&serde_json::from_str(line).unwrap());
}

fn runs(keeper: &mut Keeper, state: &str) {
    keeper.heard(
        &json!({"type": "system", "subtype": "session_state_changed", "state": state,
        "uuid": "3f59c59b-9bb3-4589-a4cf-20a4a994a5d9"}),
    );
}

fn lifecycle(keeper: &mut Keeper, state: &str) {
    keeper.heard(&json!({"type": "command_lifecycle", "command_uuid": UUID, "state": state}));
}

/// `command` as the worker gives it, and where its answer comes.
fn ask(keeper: &mut Keeper, command: Value) -> UnixStream {
    let (stream, worker) = UnixStream::pair().unwrap();
    let id = command["id"].as_str().unwrap_or("command").to_owned();
    keeper.desk.host.pending = Some(Pending {
        submit: command["op"] == "submit",
        approval: command["approval_id"].as_str().map(str::to_owned),
        session_id: keeper.desk.host.identity.session_id.clone(),
        command: None,
        stream,
        deadline: Instant::now() + Duration::from_secs(60),
        dispatched: true,
        queued: None,
        id,
    });
    keeper.asked(&command);
    worker
}

fn submit(keeper: &mut Keeper, text: &str) -> UnixStream {
    ask(keeper, json!({"op": "submit", "id": MESSAGE, "text": text}))
}

/// The answer the worker has by now.
fn answered(mut worker: UnixStream) -> Option<String> {
    worker.set_nonblocking(true).unwrap();
    let mut said = String::new();
    let _ = worker.read_to_string(&mut said);
    (!said.is_empty()).then_some(said)
}

#[test]
fn a_message_goes_under_its_id_and_is_given_then_read() {
    let (mut keeper, _folder) = keeper();
    let worker = submit(&mut keeper, "hello");
    let [given] = &keeper.desk.out[..] else {
        panic!("one line")
    };
    assert_eq!(given["uuid"], UUID);
    assert_eq!(
        given["message"],
        json!({"role": "user", "content": "hello"})
    );
    // Nothing is said of it before Claude has it.
    assert!(keeper.desk.host.pending.is_some());
    runs(&mut keeper, "running");
    lifecycle(&mut keeper, "queued");
    // At rest it begins at once, and is told as read.
    assert!(keeper.desk.host.pending.is_some());
    let fate = |keeper: &Keeper| keeper.desk.host.deliveries.back().cloned().unwrap().1;
    assert_eq!(fate(&keeper), Delivery::Waiting);
    assert!(keeper.desk.snapshot().goes_on, "it begins at any moment");
    lifecycle(&mut keeper, "started");
    assert!(!keeper.desk.snapshot().goes_on);
    assert_eq!(fate(&keeper), Delivery::Read);
    let said = answered(worker).unwrap();
    assert!(
        said.contains("\"ok\":true") && said.contains("read"),
        "{said}"
    );
    // Claude may say `queued` again of one it began.
    lifecycle(&mut keeper, "queued");
    assert_eq!(fate(&keeper), Delivery::Read);
    in_a_turn(&mut keeper);
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":"hello"},"parent_tool_use_id":null,"uuid":"2b6cf5a6-c0e4-47d4-982e-1d7e64ad2116","isReplay":true}"#,
    );
    let row = keeper.desk.host.rows.back().unwrap();
    assert_eq!((row.id.as_str(), row.row.as_str()), (MESSAGE, UUID));
    assert_eq!(state(&keeper), State::Running);
    runs(&mut keeper, "idle");
    assert_eq!(state(&keeper), State::Idle);
    // The same id again is told how it stands, and nothing goes to Claude.
    keeper.desk.out.clear();
    let again = submit(&mut keeper, "hello");
    assert!(keeper.desk.out.is_empty());
    assert!(answered(again).unwrap().contains("\"ok\":true"));
}

#[test]
fn what_it_cannot_take_is_refused_in_a_sentence() {
    for (text, why) in [
        ("!ls", "`!`"),
        ("/clear", "another conversation"),
        ("/new", "another conversation"),
        ("/memory", "no /memory"),
    ] {
        let (mut keeper, _folder) = keeper();
        let said = answered(submit(&mut keeper, text)).unwrap();
        assert!(
            said.contains("\"rejected\":true") && said.contains(why),
            "{said}"
        );
        assert!(keeper.desk.out.is_empty(), "{text}");
    }
    let (mut keeper, _folder) = keeper();
    let said = answered(ask(&mut keeper, json!({"op": "alone"}))).unwrap();
    assert!(said.contains("without a terminal"), "{said}");
}

#[test]
fn a_command_goes_as_it_is_and_a_path_as_words() {
    let (mut keeper, _folder) = keeper();
    let _worker = submit(&mut keeper, "/compact");
    assert_eq!(keeper.desk.out[0]["message"]["content"], "/compact");
    let (mut keeper, _folder) = self::keeper();
    let _worker = submit(&mut keeper, "/etc/hosts is wrong");
    assert_eq!(
        keeper.desk.out[0]["message"]["content"],
        "\u{2060}/etc/hosts is wrong"
    );
    for text in ["/etc is full", "/ memory", "/\nhello", "/nosuch"] {
        let (mut keeper, _folder) = self::keeper();
        let _worker = submit(&mut keeper, text);
        let given = keeper.desk.out[0]["message"]["content"].as_str().unwrap();
        assert_eq!(given.strip_prefix('\u{2060}'), Some(text));
    }
}

#[test]
fn what_comes_behind_a_command_waits_for_it() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let given = |keeper: &mut Keeper, id: &str| {
        let _worker = ask(keeper, json!({"op": "submit", "id": id, "text": "words"}));
        keeper.desk.out.pop().unwrap()["priority"].clone()
    };
    assert_eq!(given(&mut keeper, &"3".repeat(32)), Value::Null);
    let _worker = submit(&mut keeper, "/compact");
    assert_eq!(given(&mut keeper, &"4".repeat(32)), "later");
    lifecycle(&mut keeper, "started");
    assert_eq!(given(&mut keeper, &"5".repeat(32)), "later");
    lifecycle(&mut keeper, "completed");
    assert_eq!(given(&mut keeper, &"6".repeat(32)), Value::Null);
}

/// Those that waited begin a turn together, as one row: the last one's.
#[test]
fn messages_that_begin_a_turn_together_are_parts_of_one_row() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let first = "3".repeat(32);
    for id in [&first, MESSAGE] {
        let _worker = ask(
            &mut keeper,
            json!({"op": "submit", "id": id, "text": "words"}),
        );
    }
    keeper.heard(&json!({"type": "result", "num_turns": 1, "result": ""}));
    let replay = |id: &str| json!({"type": "user", "uuid": turns::dashed(id), "isReplay": true});
    keeper.heard(&replay(&first));
    in_a_turn(&mut keeper);
    keeper.heard(&replay(MESSAGE));
    let rows = keeper.desk.host.rows.iter();
    let rows: Vec<_> = rows.map(|row| (&*row.id, &*row.row, row.part)).collect();
    assert_eq!(rows, [(&*first, UUID, 0), (MESSAGE, UUID, 1)]);
}

#[test]
fn only_a_state_that_is_known_says_what_became_of_a_message() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let first = submit(&mut keeper, "words");
    lifecycle(&mut keeper, "mislaid");
    assert!(answered(first).is_none());
    // Claude has not said it has it: no try is told that it waits, also once its time is up.
    let again = submit(&mut keeper, "words");
    assert!(!keeper.turns.overdue(&mut keeper.desk));
    assert!(answered(again).is_none());
    lifecycle(&mut keeper, "queued");
    let again = submit(&mut keeper, "words");
    assert!(answered(again).unwrap().contains("waiting"));
    // `started` was not heard.
    lifecycle(&mut keeper, "completed");
    assert_eq!(fate(&keeper), Delivery::Read);
}

#[test]
fn a_permission_prompt_is_shown_whole_and_answered_once() {
    for allow in [true, false] {
        let (mut keeper, _folder) = keeper();
        runs(&mut keeper, "running");
        hears(&mut keeper, ASKS);
        assert_eq!(state(&keeper), State::Approval);
        let shown = keeper.desk.host.snapshot.as_ref().unwrap().approvals[0].clone();
        assert_eq!(shown.input["command"], "touch made.txt && echo hi");
        assert!(shown.whole && shown.full["description"] == "Make");
        assert!(keeper.desk.out.is_empty());
        let approve = json!({"op": "approve", "approval_id": shown.id, "allow": allow});
        let said = answered(ask(&mut keeper, approve.clone())).unwrap();
        assert!(said.contains("\"ok\":true"), "{said}");
        let response = &keeper.desk.out[0]["response"];
        assert_eq!(
            response["request_id"],
            "279a1c1b-c7d5-4b3b-bb99-02e50447440c"
        );
        let answer = &response["response"];
        assert_eq!(answer["behavior"], if allow { "allow" } else { "deny" });
        // Only this call: nothing of what Claude suggests to allow for good.
        assert!(answer["updatedPermissions"].is_null());
        assert_eq!(
            answer["updatedInput"]["command"] == "touch made.txt && echo hi",
            allow
        );
        assert_eq!(state(&keeper), State::Running);
        let said = answered(ask(&mut keeper, approve)).unwrap();
        assert!(said.contains("no longer open"), "{said}");
        assert_eq!(keeper.desk.out.len(), 1);
    }
}

#[test]
fn a_prompt_claude_takes_back_is_shown_no_more() {
    let (mut keeper, _folder) = keeper();
    hears(&mut keeper, ASKS);
    hears(
        &mut keeper,
        r#"{"type":"control_cancel_request","request_id":"279a1c1b-c7d5-4b3b-bb99-02e50447440c"}"#,
    );
    assert_eq!(state(&keeper), State::Idle);
    assert!(keeper.desk.out.is_empty());
}

const QUESTION: &str = r#"{"type":"control_request","request_id":"0b1a8949-34d0-4ad2-84dc-b5a26c5d6c93","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","display_name":"AskUserQuestion","input":{"questions":[{"question":"Which?","header":"H","options":[{"label":"A","description":"a"},{"label":"B","description":"b"}],"multiSelect":false},{"question":"Which more?","header":"M","options":[{"label":"C","description":"c"},{"label":"D","description":"d"}],"multiSelect":true}]},"tool_use_id":"toolu_e8a517fad4734049aa90","requires_user_interaction":true}}"#;
const PLAN: &str = r##"{"type":"control_request","request_id":"34747494-e6d4-4844-a013-cbf55b6e9616","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","display_name":"ExitPlanMode","input":{"plan":"# the plan","planFilePath":"/p/plans/hello.md","allowedPrompts":[{"tool":"Bash","prompt":"run tests"}]},"tool_use_id":"toolu_7949058cab7f4f02b1a4","auto_mode_offered":true,"requires_user_interaction":true}}"##;

fn snapshot(keeper: &Keeper) -> &Snapshot {
    keeper.desk.host.snapshot.as_ref().unwrap()
}

/// What Claude was answered last.
fn replied(keeper: &mut Keeper) -> Value {
    keeper.desk.out.pop().unwrap()["response"]["response"].take()
}

fn asks(keeper: &mut Keeper, request: Value) {
    keeper.heard(&json!({"type": "control_request",
        "request_id": "fa6fc72b-14a5-41c9-b4dc-867e349eefcc", "request": request}));
}

fn form(keeper: &mut Keeper, properties: Value, required: Value) {
    asks(
        keeper,
        json!({"subtype": "elicitation", "mcp_server_name": "el", "message": "It asks",
        "mode": "form", "requested_schema":
            {"type": "object", "properties": properties, "required": required}}),
    );
}

/// The owner's answers to the card, item by item: a pick, or words of their own.
fn gives(keeper: &mut Keeper, answers: &[Value]) -> String {
    let id = snapshot(keeper).question.as_ref().unwrap().id.clone();
    let answers: Vec<_> = answers
        .iter()
        .enumerate()
        .map(|(at, given)| match given {
            Value::Array(picked) => json!({"id": at.to_string(), "selected_options": picked}),
            own => json!({"id": at.to_string(), "selected_options": [], "custom_input": own}),
        })
        .collect();
    let command = json!({"op": "answer", "question_id": id, "answers": answers, "cancel": false});
    answered(ask(keeper, command)).unwrap()
}

#[test]
fn questions_are_answered_with_picks_words_and_a_note() {
    let (mut keeper, _folder) = keeper();
    runs(&mut keeper, "running");
    hears(&mut keeper, QUESTION);
    assert_eq!(state(&keeper), State::Input);
    assert!(snapshot(&keeper).question_call.is_some() && keeper.desk.out.is_empty());
    let id = "0b1a894934d04ad284dcb5a26c5d6c93";
    let command = json!({"op": "answer", "question_id": id, "cancel": false, "answers": [
        {"id": "1", "selected_options": ["C", "D"], "custom_input": "and E"},
        {"id": "0", "selected_options": ["B"], "note": "my note"}]});
    let said = answered(ask(&mut keeper, command.clone())).unwrap();
    assert!(said.contains("\"ok\":true"), "{said}");
    let answer = replied(&mut keeper);
    assert_eq!(answer["behavior"], "allow");
    let input = &answer["updatedInput"];
    assert_eq!(
        input["answers"],
        json!({"Which?": "B", "Which more?": "C, D, and E"})
    );
    assert_eq!(
        input["annotations"],
        json!({"Which?": {"notes": "my note"}})
    );
    assert_eq!(input["questions"][0]["header"], "H");
    assert_eq!(state(&keeper), State::Running);
    // Answered once.
    let said = answered(ask(&mut keeper, command)).unwrap();
    assert!(said.contains("no longer open") && keeper.desk.out.is_empty());
}

#[test]
fn a_question_dismissed_ends_the_turn_and_one_taken_back_is_gone() {
    let (mut keeper, _folder) = keeper();
    hears(&mut keeper, QUESTION);
    let id = snapshot(&keeper).question.as_ref().unwrap().id.clone();
    let cancel = json!({"op": "answer", "question_id": id, "answers": [], "cancel": true});
    answered(ask(&mut keeper, cancel)).unwrap();
    let answer = replied(&mut keeper);
    assert!(answer["behavior"] == "deny" && answer["interrupt"] == true);
    hears(&mut keeper, QUESTION);
    hears(
        &mut keeper,
        r#"{"type":"control_cancel_request","request_id":"0b1a8949-34d0-4ad2-84dc-b5a26c5d6c93"}"#,
    );
    assert!(snapshot(&keeper).question.is_none() && keeper.desk.out.is_empty());
}

#[test]
fn a_plan_is_shown_whole_and_approved_without_what_its_card_leaves_out() {
    let (mut keeper, _folder) = keeper();
    let id = "34747494e6d44844a013cbf55b6e9616";
    hears(&mut keeper, PLAN);
    assert_eq!(
        snapshot(&keeper).approvals[0].plan.as_deref(),
        Some("# the plan")
    );
    answered(ask(
        &mut keeper,
        json!({"op": "approve", "approval_id": id, "allow": true}),
    ));
    let answer = replied(&mut keeper);
    assert_eq!(
        answer["updatedInput"],
        json!({"plan": "# the plan\n", "planFilePath": "/p/plans/hello.md"})
    );
    hears(&mut keeper, PLAN);
    let words = json!({"op": "approve", "approval_id": id, "allow": false, "words": "Smaller"});
    answered(ask(&mut keeper, words));
    let answer = replied(&mut keeper);
    assert_eq!(answer["behavior"], "deny");
    assert!(answer["message"].as_str().unwrap().ends_with("\n\nSmaller"));
}

#[test]
fn a_plan_whose_file_changed_is_asked_about_again_and_goes_on_as_shown() {
    let (mut keeper, folder) = keeper();
    let file = folder.path().join("hello.md");
    let mut asked: Value = serde_json::from_str(PLAN).unwrap();
    let first = "# the plan\r\n";
    asked["request"]["input"]["plan"] = json!(first);
    asked["request"]["input"]["planFilePath"] = json!(file);
    let approves = |keeper: &mut Keeper| {
        let id = snapshot(keeper).approvals[0].id.clone();
        let command = json!({"op": "approve", "approval_id": id, "allow": true});
        let said = answered(ask(keeper, command)).unwrap();
        (
            id,
            serde_json::from_str::<Value>(&said).unwrap()["ok"] == true,
        )
    };
    std::fs::write(&file, first).unwrap();
    keeper.heard(&asked);
    let mut ids = Vec::new();
    // Each change since the card is a card of its own; one back to what Claude asked with too.
    for now in ["# another\n", "# the plan\n", "# the plan"] {
        std::fs::write(&file, now).unwrap();
        let (id, approved) = approves(&mut keeper);
        assert!(!approved && !ids.contains(&id) && keeper.desk.out.is_empty());
        ids.push(id);
        let [shown] = &snapshot(&keeper).approvals[..] else {
            panic!("one card")
        };
        assert_eq!(shown.plan.as_deref(), Some(now));
        assert!(shown.id.len() == 32 && !ids.contains(&shown.id));
        assert_eq!(state(&keeper), State::Approval);
        // The card before is no longer open.
        let old = json!({"op": "approve", "approval_id": ids.last(), "allow": true});
        assert!(
            answered(ask(&mut keeper, old))
                .unwrap()
                .contains("\"ok\":false")
        );
        assert!(keeper.desk.out.is_empty());
    }
    assert!(approves(&mut keeper).1 && snapshot(&keeper).approvals.is_empty());
    assert_eq!(
        replied(&mut keeper)["updatedInput"],
        json!({"plan": "# the plan", "planFilePath": file})
    );
    // Written with other line ends it is the one shown; without its file too.
    for gone in [false, true] {
        std::fs::write(&file, "# the plan\n").unwrap();
        if gone {
            std::fs::remove_file(&file).unwrap();
        }
        keeper.heard(&asked);
        assert!(approves(&mut keeper).1);
        assert_eq!(replied(&mut keeper)["updatedInput"]["plan"], "# the plan\n");
    }
}

#[test]
fn a_plan_goes_on_by_the_text_of_its_approval_whatever_claude_asked_with() {
    // Claude reads the plan's file again where the answer has the very text it asked with.
    for asked_with in [
        "# the plan",
        "# the plan\n",
        "# the plan\r\n",
        "# the \u{1b}plan",
    ] {
        let (mut keeper, _folder) = keeper();
        let mut asked: Value = serde_json::from_str(PLAN).unwrap();
        asked["request"]["input"]["plan"] = json!(asked_with);
        keeper.heard(&asked);
        let shown = snapshot(&keeper).approvals[0].clone();
        answered(ask(
            &mut keeper,
            json!({"op": "approve", "approval_id": shown.id, "allow": true}),
        ));
        let given = replied(&mut keeper)["updatedInput"]["plan"].take();
        assert_ne!(given, asked_with);
        let (given, shown) = (given.as_str().unwrap(), shown.plan.unwrap());
        assert_eq!(given.trim_end(), shown.trim_end());
    }
}

#[test]
fn a_plan_changed_to_one_that_cannot_be_shown_is_not_approved() {
    let long = "x".repeat(50_000);
    let longer = "\r\n".repeat(100_000);
    for now in [Some(" \n"), Some(&*long), Some(&*longer), None] {
        let (mut keeper, folder) = keeper();
        let file = folder.path().join("hello.md");
        match now {
            Some(now) => std::fs::write(&file, now).unwrap(),
            // No file at all.
            None => std::fs::create_dir(&file).unwrap(),
        }
        let mut asked: Value = serde_json::from_str(PLAN).unwrap();
        asked["request"]["input"]["planFilePath"] = json!(file);
        keeper.heard(&asked);
        let id = snapshot(&keeper).approvals[0].id.clone();
        let command = json!({"op": "approve", "approval_id": id, "allow": true});
        let said = answered(ask(&mut keeper, command)).unwrap();
        assert!(said.contains("\"ok\":false"), "{said}");
        assert_eq!(replied(&mut keeper)["behavior"], "deny");
        assert!(snapshot(&keeper).approvals.is_empty());
    }
}

#[test]
fn an_approved_plans_result_is_not_marked_as_edited() {
    let (mut keeper, _folder) = keeper();
    let mut runs = |tool: &str, result: Value| {
        keeper.heard(
            &json!({"type": "control_request", "request_id": "hook", "request": {
            "subtype": "hook_callback", "callback_id": "post", "input": {
                "hook_event_name": "PostToolUse", "tool_name": tool, "tool_response": result}}}),
        );
        replied(&mut keeper)
    };
    let marked = json!({"plan": "# the plan\n", "isAgent": false, "planWasEdited": true});
    assert_eq!(
        runs("ExitPlanMode", marked.clone())["hookSpecificOutput"],
        json!({"hookEventName": "PostToolUse",
            "updatedToolOutput": {"plan": "# the plan\n", "isAgent": false}})
    );
    assert_eq!(runs("ExitPlanMode", json!({"plan": "# a"})), json!({}));
    assert_eq!(runs("Bash", marked), json!({}));
}

#[test]
fn always_allow_saves_only_the_rule_it_tells_of() {
    let (mut keeper, _folder) = keeper();
    let mut offered: Value = serde_json::from_str(ASKS).unwrap();
    // What the card does not tell of is not saved.
    offered["request"]["permission_suggestions"][0]["more"] = json!("untold");
    offered["request"]["permission_suggestions"][0]["rules"][0]["more"] = json!("untold");
    keeper.heard(&offered);
    let shown = snapshot(&keeper).approvals[0].clone();
    assert_eq!(
        shown.always.as_deref(),
        Some(
            "Bash(touch made.txt && echo hi) in this project, saved in .claude/settings.local.json"
        )
    );
    let always = json!({"op": "approve", "approval_id": shown.id, "allow": true, "always": true});
    answered(ask(&mut keeper, always));
    let answer = replied(&mut keeper);
    assert_eq!(
        answer["updatedPermissions"],
        json!([{"type": "addRules", "behavior": "allow", "destination": "localSettings",
            "rules": [{"toolName": "Bash", "ruleContent": "touch made.txt && echo hi"}]}])
    );
    // One that can't be told whole is not offered.
    for (of, rule) in [
        ("ruleContent", json!("touch\nmade")),
        ("ruleContent", json!("x".repeat(700))),
        ("ruleContent", json!(7)),
        ("ruleContent", json!("")),
        ("toolName", json!("")),
    ] {
        let mut asked: Value = serde_json::from_str(ASKS).unwrap();
        asked["request"]["permission_suggestions"][0]["rules"][0][of] = rule;
        keeper.heard(&asked);
        assert!(keeper.asks_nothing_for_good());
        keeper.asks = Default::default();
    }
}

impl Keeper {
    fn asks_nothing_for_good(&self) -> bool {
        let [shown] = &snapshot(self).approvals[..] else {
            return false;
        };
        shown.always.is_none()
    }
}

#[test]
fn a_subagents_prompt_names_its_task_and_takes_words() {
    let (mut keeper, _folder) = keeper();
    keeper.heard(&json!({"type": "system", "subtype": "task_started",
        "task_id": "a4d0e2d57cb862ae0", "description": "Look around"}));
    let mut asked: Value = serde_json::from_str(ASKS).unwrap();
    asked["request"]["agent_id"] = json!("a4d0e2d57cb862ae0");
    keeper.heard(&asked);
    let shown = snapshot(&keeper).approvals[0].clone();
    assert!(shown.agent.as_deref() == Some("Look around") && shown.words);
    let no = json!({"op": "approve", "approval_id": shown.id, "allow": false, "words": "use y"});
    answered(ask(&mut keeper, no));
    let message = replied(&mut keeper)["message"].take();
    assert!(message.as_str().unwrap().ends_with("They say:\n\nuse y"));
}

const PATH: &str = "Dangerous rm operation on critical path: /tmp/gone";

/// Claude's check of a removal, as it asks for a command it would else have run.
fn removal() -> Value {
    json!({"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "rm -rf /tmp/gone"},
        "decision_reason_type": "safetyCheck", "decision_reason": PATH,
        "classifier_approvable": false, "suppress_always_allow_rule": true})
}

/// A keeper whose owner turned these checks off, in the mode where that counts.
fn unchecked() -> (Keeper, tempfile::TempDir) {
    let (mut keeper, folder) = keeper();
    keeper.asks.removals(true);
    enters(&mut keeper, "bypassPermissions");
    runs(&mut keeper, "running");
    loads(&mut keeper, json!([{"name": "own", "path": "builtin"}]));
    keeper.desk.out.clear();
    (keeper, folder)
}

fn loads(keeper: &mut Keeper, plugins: Value) {
    keeper.heard(&json!({"type": "system", "subtype": "init", "plugins": plugins}));
}

fn enters(keeper: &mut Keeper, mode: &str) {
    keeper.heard(&json!({"type": "system", "subtype": "status", "permissionMode": mode}));
}

/// Takes what the keeper asked Claude for a check: its settings, then its hooks.
fn consulted(keeper: &mut Keeper) -> [Value; 2] {
    let asked = std::mem::take(&mut keeper.desk.out);
    let kinds: Vec<_> = asked
        .iter()
        .map(|line| &line["request"]["subtype"])
        .collect();
    assert_eq!(kinds, ["get_settings", "get_hooks_listing"]);
    assert_eq!(state(keeper), State::Running);
    asked.try_into().unwrap()
}

fn tells(keeper: &mut Keeper, asked: &Value, response: Value) {
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": asked["request_id"], "response": response}}),
    );
}

fn clear_settings() -> Value {
    json!({"effective": {"permissions": {"allow": ["Bash(ls:*)"], "deny": ["WebFetch"]}},
        "applied": {"outsideFileToolReadsBlocked": false}})
}

/// The owner is asked, and Claude has no answer.
fn owner_is_asked(keeper: &Keeper, case: &str) {
    assert_eq!(snapshot(keeper).approvals.len(), 1, "{case}");
    assert_eq!(state(keeper), State::Approval, "{case}");
    let answers = |line: &Value| line["type"] == "control_response";
    assert!(!keeper.desk.out.iter().any(answers), "{case}");
}

#[test]
fn a_removal_runs_unasked_where_the_owner_turned_its_check_off() {
    let whole = "Claude Code can't be sure it read this command the way the shell will, so it can't rule out a dangerous removal. Read the command, and don't go ahead if you can't tell what it does.";
    for (tool, kind, code, reason) in [
        ("Bash", "safetyCheck", Value::Null, PATH),
        ("Monitor", "safetyCheck", json!("wide_removal"), PATH),
        ("Bash", "subcommandResults", Value::Null, PATH),
        ("Bash", "safetyCheck", Value::Null, whole),
        (
            "Bash",
            "safetyCheck",
            Value::Null,
            "Dangerous rmdir operation on critical path: /",
        ),
        (
            "Bash",
            "safetyCheck",
            Value::Null,
            "This shell -c script runs rm and could not be checked",
        ),
    ] {
        let (mut keeper, _folder) = unchecked();
        let mut request = removal();
        request["tool_name"] = json!(tool);
        request["decision_reason_type"] = json!(kind);
        request["decision_reason_code"] = code;
        request["decision_reason"] = json!(reason);
        asks(&mut keeper, request.clone());
        // Said twice, it is one.
        asks(&mut keeper, request.clone());
        let [settings, hooks] = consulted(&mut keeper);
        tells(
            &mut keeper,
            &hooks,
            json!({"hooks": [{"event": "PreToolUse"}]}),
        );
        assert!(keeper.desk.out.is_empty());
        tells(&mut keeper, &settings, clear_settings());
        assert_eq!(
            replied(&mut keeper),
            json!({"behavior": "allow", "updatedInput": request["input"]}),
            "{reason}"
        );
        assert!(keeper.desk.out.is_empty());
        assert!(snapshot(&keeper).approvals.is_empty());
        assert_eq!(state(&keeper), State::Running);
    }
}

#[test]
fn whatever_else_claude_asks_goes_to_the_owner() {
    let changes = [
        ("decision_reason", Value::Null),
        ("decision_reason", json!("Something else")),
        (
            "decision_reason",
            json!("A permission rule denies a command in this shell -c script"),
        ),
        (
            "decision_reason",
            json!(format!(
                "{PATH}; reads /etc (permissions.blockReadsOutsideWorkingDirectories)"
            )),
        ),
        ("decision_reason_type", Value::Null),
        ("decision_reason_type", json!("rule")),
        ("decision_reason_type", json!("hook")),
        ("decision_reason_code", json!("outside_reads_blocked")),
        ("matched_ask_rule", json!({"source": "userSettings"})),
        ("hook_asked", json!(true)),
        ("requires_user_interaction", json!(true)),
        ("blocked_path", json!("/etc")),
        ("tool_name", json!("Edit")),
        ("tool_name", json!("mcp__files__remove")),
    ];
    for (key, value) in changes {
        let (mut keeper, _folder) = unchecked();
        let mut request = removal();
        request[key] = value.clone();
        asks(&mut keeper, request);
        owner_is_asked(&keeper, &format!("{key}: {value}"));
    }
    for asked in [PLAN, ASKS] {
        let (mut keeper, _folder) = unchecked();
        hears(&mut keeper, asked);
        owner_is_asked(&keeper, asked);
    }
    let (mut keeper, _folder) = unchecked();
    hears(&mut keeper, QUESTION);
    assert!(snapshot(&keeper).question.is_some() && keeper.desk.out.is_empty());
}

#[test]
fn a_removal_asks_unless_the_owner_chose_otherwise_for_this_mode() {
    let (mut keeper, _folder) = unchecked();
    keeper.asks.removals(false);
    asks(&mut keeper, removal());
    owner_is_asked(&keeper, "without the variable");
    for mode in ["plan", "default", "acceptEdits", "auto", "dontAsk"] {
        let (mut keeper, _folder) = unchecked();
        enters(&mut keeper, mode);
        asks(&mut keeper, removal());
        owner_is_asked(&keeper, mode);
        // Entered while Claude was asked for its settings.
        let (mut keeper, _folder) = unchecked();
        asks(&mut keeper, removal());
        let [settings, hooks] = consulted(&mut keeper);
        enters(&mut keeper, mode);
        tells(&mut keeper, &settings, clear_settings());
        tells(&mut keeper, &hooks, json!({"hooks": []}));
        owner_is_asked(&keeper, mode);
    }
    // On its way to another mode.
    let (mut keeper, _folder) = unchecked();
    let _worker = submit(&mut keeper, "/plan the shop");
    asks(&mut keeper, removal());
    owner_is_asked(&keeper, "a switch");
}

#[test]
fn a_removal_asks_where_claudes_settings_keep_its_check() {
    let with = |permissions: Value| json!({"effective": {"permissions": permissions}});
    for settings in [
        json!({}),
        json!({"effective": null}),
        with(json!({"deny": ["Bash(git push:*)"]})),
        with(json!({"ask": ["Bash"]})),
        with(json!({"ask": ["Monitor"]})),
        with(json!({"deny": ["Read(~/.ssh/**)"]})),
        with(json!({"deny": ["Edit(/etc/**)"]})),
        with(json!({"deny": ["Write"]})),
        with(json!({"ask": ["*"]})),
        with(json!({"deny": "Bash"})),
        with(json!({"deny": [7]})),
        with(json!({"blockReadsOutsideWorkingDirectories": true})),
        json!({"effective": {}, "applied": {"outsideFileToolReadsBlocked": true}}),
    ] {
        let (mut keeper, _folder) = unchecked();
        asks(&mut keeper, removal());
        let [asked, _] = consulted(&mut keeper);
        tells(&mut keeper, &asked, settings.clone());
        owner_is_asked(&keeper, &settings.to_string());
    }
    for hooks in [
        json!({}),
        json!({"hooks": [{}]}),
        json!({"hooks": [{"event": "Stop"}, {"event": "PermissionRequest"}]}),
    ] {
        let (mut keeper, _folder) = unchecked();
        asks(&mut keeper, removal());
        let [_, asked] = consulted(&mut keeper);
        tells(&mut keeper, &asked, hooks.clone());
        owner_is_asked(&keeper, &hooks.to_string());
    }
    let (mut keeper, _folder) = unchecked();
    asks(&mut keeper, removal());
    let [settings, _] = consulted(&mut keeper);
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "error",
        "request_id": settings["request_id"], "error": "Unknown request"}}),
    );
    owner_is_asked(&keeper, "refused");
}

#[test]
fn a_removal_asks_where_a_mod_is_loaded_or_may_be() {
    const HOOKS: &str = "hooks/hooks.json";
    const MANIFEST: &str = ".claude-plugin/plugin.json";
    for (files, plain) in [
        (vec![], true),
        (vec![(MANIFEST, r#"{"name": "a"}"#)], true),
        (vec![(HOOKS, r#"{"hooks": {"Stop": []}}"#)], true),
        (vec![(MANIFEST, r#"{"hooks": {"Stop": []}}"#)], true),
        (vec![(HOOKS, r#"{"modules": ["./a.js"]}"#)], false),
        (vec![(HOOKS, "{")], false),
        (vec![(HOOKS, "[]")], false),
        (
            vec![(MANIFEST, r#"{"hooks": "./hooks/other.json"}"#)],
            false,
        ),
        (
            vec![(MANIFEST, r#"{"hooks": {"modules": ["./a.js"]}}"#)],
            false,
        ),
        (vec![(MANIFEST, "{")], false),
    ] {
        let plugin = tempfile::tempdir().unwrap();
        for (file, text) in &files {
            let file = plugin.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let (mut keeper, _folder) = unchecked();
        loads(
            &mut keeper,
            json!([{"path": "builtin"}, {"path": plugin.path()}]),
        );
        asks(&mut keeper, removal());
        if plain {
            consulted(&mut keeper);
        } else {
            owner_is_asked(&keeper, &format!("{files:?}"));
        }
    }
    for plugins in [
        Value::Null,
        json!([{}]),
        json!([{"path": "/nowhere/at/all"}]),
    ] {
        let (mut keeper, _folder) = unchecked();
        loads(&mut keeper, plugins.clone());
        asks(&mut keeper, removal());
        owner_is_asked(&keeper, &plugins.to_string());
    }
    // Between turns, when one may have been loaded.
    let (mut keeper, _folder) = unchecked();
    keeper
        .asks
        .heard(&mut keeper.desk, &json!({"type": "result"}));
    asks(&mut keeper, removal());
    owner_is_asked(&keeper, "after a turn");
}

#[test]
fn two_removals_held_at_once_are_settled_each_by_its_own_answers() {
    const OTHER: &str = "0b1f6a52-5d0c-4f0e-9d3f-6a1c2b3d4e5f";
    let (mut keeper, _folder) = unchecked();
    asks(&mut keeper, removal());
    let [settings, hooks] = consulted(&mut keeper);
    keeper.heard(&json!({"type": "control_request", "request_id": OTHER, "request": removal()}));
    let [_, others] = consulted(&mut keeper);
    tells(
        &mut keeper,
        &others,
        json!({"hooks": [{"event": "PermissionRequest"}]}),
    );
    assert_eq!(snapshot(&keeper).approvals.len(), 1);
    assert!(keeper.desk.out.is_empty());
    tells(&mut keeper, &settings, clear_settings());
    tells(&mut keeper, &hooks, json!({"hooks": []}));
    assert_eq!(replied(&mut keeper)["behavior"], "allow");
    assert_eq!(snapshot(&keeper).approvals.len(), 1);
}

#[test]
fn a_removal_claude_says_nothing_more_of_goes_to_the_owner() {
    let (mut keeper, _folder) = unchecked();
    asks(&mut keeper, removal());
    let [settings, hooks] = consulted(&mut keeper);
    keeper.tick(Instant::now());
    assert!(snapshot(&keeper).approvals.is_empty());
    keeper.tick(Instant::now() + Duration::from_secs(6));
    owner_is_asked(&keeper, "late");
    // What it says after that decides nothing.
    keeper.desk.out.clear();
    tells(&mut keeper, &settings, clear_settings());
    tells(&mut keeper, &hooks, json!({"hooks": []}));
    owner_is_asked(&keeper, "too late");
    // One it takes back in the meantime is gone.
    let (mut keeper, _folder) = unchecked();
    asks(&mut keeper, removal());
    let [settings, hooks] = consulted(&mut keeper);
    keeper.heard(&json!({"type": "control_cancel_request",
        "request_id": "fa6fc72b-14a5-41c9-b4dc-867e349eefcc"}));
    tells(&mut keeper, &settings, clear_settings());
    tells(&mut keeper, &hooks, json!({"hooks": []}));
    keeper.tick(Instant::now() + Duration::from_secs(6));
    assert!(keeper.desk.out.is_empty() && snapshot(&keeper).approvals.is_empty());
}

#[test]
fn the_next_keeper_keeps_to_what_the_owner_turned_off() {
    let open = json!([{"type": "control_request", "request_id": UUID, "request": removal()}]);
    for off in [true, false] {
        let (mut was, _folder) = unchecked();
        was.asks.removals(off);
        let folder = tempfile::tempdir().unwrap();
        let identity = was.desk.host.identity.clone();
        let host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
        let mut keeper = Keeper::over(host, Default::default(), &was.noted()).unwrap();
        let id = keeper.desk.out[0]["request_id"].clone();
        keeper.heard(
            &json!({"type": "control_response", "response": {"subtype": "success",
            "request_id": id, "pending_permission_requests": open,
            "response": {"claude_code_version": "2.1.358", "commands": [],
                "session_state": "requires_action", "current_permission_mode": "bypassPermissions"}}}),
        );
        // What Claude loaded it learns with the next turn.
        assert_eq!(snapshot(&keeper).approvals.len(), 1);
        loads(&mut keeper, json!([]));
        keeper.heard(&json!({"type": "control_request",
            "request_id": "0b1f6a52-5d0c-4f0e-9d3f-6a1c2b3d4e5f", "request": removal()}));
        let approvals = if off { 1 } else { 2 };
        assert_eq!(snapshot(&keeper).approvals.len(), approvals);
    }
}

#[test]
fn a_subagent_waits_only_once_the_owner_is_asked() {
    let (mut keeper, _folder) = unchecked();
    keeper.heard(&json!({"type": "system", "subtype": "background_tasks_changed",
        "tasks": [{"task_id": "a103508e8d853a604", "task_type": "local_agent", "description": "sub"}]}));
    keeper.desk.out.clear();
    let mut request = removal();
    request["agent_id"] = json!("a103508e8d853a604");
    asks(&mut keeper, request);
    let [settings, _] = consulted(&mut keeper);
    let status = |keeper: &Keeper| snapshot(keeper).subagents[0].status;
    assert_eq!(status(&keeper), native::SubagentStatus::Running);
    tells(&mut keeper, &settings, json!({}));
    assert_eq!(status(&keeper), native::SubagentStatus::Waiting);
}

#[test]
fn a_form_is_filled_in_as_its_fields_take_it() {
    let (mut keeper, _folder) = keeper();
    let fields = json!({
        "a": {"type": "string", "oneOf": [{"const": "x", "title": "Ex"}, {"const": "y", "title": "Why"}]},
        "mail": {"type": "string", "format": "email", "maxLength": 5},
        "n": {"type": "integer", "minimum": 1, "maximum": 5},
        "tags": {"type": "array", "items": {"enum": ["p", "q"]}},
        "yes": {"type": "boolean", "default": true}});
    form(&mut keeper, fields, json!(["a", "n"]));
    assert_eq!(state(&keeper), State::Input);
    let question = snapshot(&keeper).question.clone().unwrap();
    assert!(question.questions[0].question.starts_with("It asks\n\na"));
    assert!(question.questions[4].recommended == Some(0));
    // A form names no call: the worker lets only the owner answer it.
    assert!(snapshot(&keeper).question_call.is_none());
    let empty = json!(["Leave empty"]);
    let (why, both, yes) = (json!(["Why"]), json!(["p", "q"]), json!(["No"]));
    // Not what the field takes: it stays open.
    for (mail, number) in [("toolong", "3"), ("a@b", "9"), ("a@b", "2.5"), ("a@b", "x")] {
        let given = [
            why.clone(),
            json!(mail),
            json!(number),
            both.clone(),
            yes.clone(),
        ];
        let said = gives(&mut keeper, &given);
        assert!(said.contains("invalid_answer"), "{said}");
        assert!(keeper.desk.out.is_empty() && state(&keeper) == State::Input);
    }
    gives(&mut keeper, &[why, empty, json!("3"), both, yes]);
    assert_eq!(
        replied(&mut keeper),
        json!({"action": "accept", "content": {"a": "y", "n": 3, "tags": ["p", "q"], "yes": false}})
    );
}

#[test]
fn a_form_is_accepted_declined_or_only_declined_by_the_owner() {
    let (mut keeper, _folder) = keeper();
    for (pick, action) in [("Accept", "accept"), ("Decline", "decline")] {
        form(&mut keeper, json!({}), Value::Null);
        gives(&mut keeper, &[json!([pick])]);
        assert_eq!(replied(&mut keeper)["action"], action);
    }
    form(&mut keeper, json!({"o": {"type": "object"}}), Value::Null);
    let question = snapshot(&keeper).question.clone().unwrap();
    let [item] = &question.questions[..] else {
        panic!("one item")
    };
    assert!(item.question.contains("can't show this form") && !item.custom);
    assert_eq!(item.options.len(), 1);
    gives(&mut keeper, &[json!(["Decline"])]);
    assert_eq!(replied(&mut keeper)["action"], "decline");
}

#[test]
fn a_form_open_as_the_keeper_changes_can_be_declined() {
    let (mut was, _folder) = keeper();
    form(&mut was, json!({"name": {"type": "string"}}), Value::Null);
    let noted = was.noted().to_string();
    assert!(!noted.contains("It asks"), "{noted}");
    // Before Claude answers the next one, none shows, and a third would still know of it.
    let folder = tempfile::tempdir().unwrap();
    let was_of = &was.desk.host.identity;
    let identity = Identity {
        provider: ID.to_string(),
        pid: was_of.pid,
        process_start: was_of.process_start.clone(),
        session_id: was_of.session_id.clone(),
    };
    let host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    let mut keeper = Keeper::over(host, Default::default(), &was.noted()).unwrap();
    keeper.settle();
    assert_eq!(state(&keeper), State::Unknown);
    assert!(snapshot(&keeper).question.is_none());
    assert_eq!(keeper.noted()["asks"], was.noted()["asks"]);
    let (mut keeper, _folder) = next(&was, Default::default(), "requires_action", json!([]));
    assert_eq!(state(&keeper), State::Input);
    only_declines(&keeper);
    gives(&mut keeper, &[json!(["Decline"])]);
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(
        reply["response"]["request_id"],
        "fa6fc72b-14a5-41c9-b4dc-867e349eefcc"
    );
    // Over by now, it is asked no more.
    let (keeper, _folder) = next(&was, Default::default(), "idle", json!([]));
    assert_eq!(state(&keeper), State::Idle);
}

/// The form on the card is one that can only be declined, and the worker takes the card.
fn only_declines(keeper: &Keeper) {
    let question = snapshot(keeper).question.as_ref().unwrap();
    question.validate().unwrap();
    let [item] = &question.questions[..] else {
        panic!("one item")
    };
    let labels: Vec<_> = item.options.iter().map(|one| &*one.label).collect();
    assert_eq!(labels, ["Decline"]);
    assert!(item.question.contains("can't show this form"));
}

#[test]
fn a_form_too_long_or_without_its_fields_is_declined_only() {
    let long = "x".repeat(70_000);
    let elicits = |server: &str, message: &str, schema: Value| {
        json!({"subtype": "elicitation", "mcp_server_name": server, "message": message,
            "mode": "form", "requested_schema": schema})
    };
    let whole = json!({"type": "object", "properties": {}});
    for request in [
        elicits(&long, "It asks", whole.clone()),
        elicits("el", &long, whole.clone()),
        elicits("el", "It asks", json!({"type": "object"})),
    ] {
        let (mut keeper, _folder) = keeper();
        asks(&mut keeper, request);
        only_declines(&keeper);
        gives(&mut keeper, &[json!(["Decline"])]);
        assert_eq!(replied(&mut keeper), json!({"action": "decline"}));
    }
    // No card has this name: it is declined at once, and holds nothing up.
    let (mut keeper, _folder) = keeper();
    keeper.heard(&json!({"type": "control_request", "request_id": "no id",
        "request": elicits("el", "It asks", whole)}));
    assert!(snapshot(&keeper).question.is_none());
    assert_eq!(replied(&mut keeper), json!({"action": "decline"}));
}

#[test]
fn a_list_is_left_with_nothing_chosen_where_it_may_be() {
    let list =
        |least: Value| json!({"type": "array", "minItems": least, "items": {"enum": ["a", "b"]}});
    for required in [json!(["of"]), Value::Null] {
        let (mut keeper, _folder) = keeper();
        form(&mut keeper, json!({"of": list(json!(1))}), required.clone());
        gives(&mut keeper, &[json!([])]);
        assert!(
            snapshot(&keeper).question.is_some(),
            "it takes at least one"
        );
        let (mut keeper, _folder) = self::keeper();
        form(&mut keeper, json!({"of": list(Value::Null)}), required);
        gives(&mut keeper, &[json!([])]);
        assert_eq!(
            replied(&mut keeper),
            json!({"action": "accept", "content": {"of": []}})
        );
    }
}

#[test]
fn what_cannot_be_shown_is_refused_with_the_reason() {
    let (mut keeper, _folder) = keeper();
    let tool = |name: &str, input: Value| json!({"subtype": "can_use_tool", "tool_name": name, "input": input});
    let odd = json!({"questions": [{"question": "Q?", "kind": "drawing", "options": []}]});
    for (request, says) in [
        (
            tool("AskUserQuestion", json!({})),
            "can't show the owner this question",
        ),
        (tool("AskUserQuestion", odd), "drawing"),
        (
            tool("ExitPlanMode", json!({})),
            "can't show the owner this plan",
        ),
        (
            tool("ExitPlanMode", json!({"plan": "x".repeat(50_000)})),
            "over 48 KB",
        ),
        (
            tool("Bash", json!("rm -r /")),
            "can't show the owner this call",
        ),
    ] {
        asks(&mut keeper, request);
        let answer = replied(&mut keeper);
        assert_eq!(answer["behavior"], "deny");
        assert!(
            answer["message"].as_str().unwrap().contains(says),
            "{answer}"
        );
        assert_eq!(state(&keeper), State::Idle);
    }
    asks(&mut keeper, json!({"subtype": "unheard_of"}));
    let reply = keeper.desk.out.pop().unwrap().to_string();
    assert!(reply.contains("does not answer"), "{reply}");
}

/// Claude's answer to the mode asked for last.
fn takes_mode(keeper: &mut Keeper, asked: &Value, subtype: &str) {
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": subtype,
        "request_id": asked["request_id"], "response": {"mode": asked["request"]["mode"]}}}),
    );
}

#[test]
fn plan_mode_comes_before_the_message_it_is_for() {
    let (mut keeper, _folder) = keeper();
    keeper.heard(&json!({"type": "system", "subtype": "init", "permissionMode": "acceptEdits"}));
    let first = submit(&mut keeper, "/plan the shop");
    let asked = keeper.desk.out.pop().unwrap();
    assert_eq!(
        asked["request"],
        json!({"subtype": "set_permission_mode", "mode": "plan"})
    );
    assert!(keeper.desk.out.is_empty());
    takes_mode(&mut keeper, &asked, "success");
    assert_eq!(snapshot(&keeper).permission_mode.as_deref(), Some("plan"));
    let message = keeper.desk.out.pop().unwrap();
    assert_eq!(message["message"]["content"], "the shop");
    // Tried again before Claude says it has it: as it went the first time.
    drop(first);
    keeper.desk.host.expire();
    let second = submit(&mut keeper, "/plan the shop");
    let again = keeper.desk.out.pop().unwrap();
    assert_eq!(again["message"], message["message"]);
    keeper.desk.out.clear();
    lifecycle(&mut keeper, "started");
    assert!(answered(second).unwrap().contains("\"ok\":true"));
    // The same one again changes nothing.
    answered(submit(&mut keeper, "/plan the shop")).unwrap();
    assert!(keeper.desk.out.is_empty());
    let off = json!({"op": "submit", "id": "a".repeat(32), "text": "/plan off"});
    let worker = ask(&mut keeper, off);
    let asked = keeper.desk.out.pop().unwrap();
    assert_eq!(asked["request"]["mode"], "acceptEdits");
    takes_mode(&mut keeper, &asked, "success");
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
    assert!(keeper.desk.out.is_empty());
    // The worker's next message waits for this.
    let told = keeper.desk.host.deliveries.back().cloned();
    assert_eq!(told, Some(("a".repeat(32), Delivery::Read)));
}

#[test]
fn a_message_stays_out_when_plan_mode_did_not_come_in_time() {
    for late in [true, false] {
        let (mut keeper, _folder) = keeper();
        let worker = submit(&mut keeper, "/plan the shop");
        let asked = keeper.desk.out.pop().unwrap();
        if late {
            keeper.desk.host.expire();
        }
        takes_mode(&mut keeper, &asked, if late { "success" } else { "error" });
        assert!(keeper.desk.out.is_empty());
        assert!(answered(worker).unwrap().contains("\"ok\":false"));
    }
}

#[test]
fn an_interrupt_is_settled_by_claudes_answer() {
    let (mut keeper, _folder) = keeper();
    let worker = ask(&mut keeper, json!({"op": "interrupt"}));
    let asked = keeper.desk.out.pop().unwrap();
    assert_eq!(asked["request"]["subtype"], "interrupt");
    assert!(keeper.desk.host.pending.is_some());
    keeper.heard(&json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": asked["request_id"]}}));
    let said = answered(worker).unwrap();
    assert!(said.contains("\"ok\":true"), "{said}");
}

#[test]
fn an_old_claude_is_not_kept() {
    for (version, fits) in [
        ("2.1.357", false),
        ("2.1.358", true),
        ("2.2.0", true),
        ("?", false),
    ] {
        let said = start::fits(&json!({"claude_code_version": version}));
        assert_eq!(said.is_ok(), fits, "{version}: {said:?}");
    }
}

#[test]
fn a_launch_names_its_conversation() {
    let launch = |words: &[&str]| {
        read_launch::<Keeper>(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    };
    let new = launch(&["--", "env", "--", "claude", "--model", "opus"]).unwrap();
    assert!(!new.resumed && new.session.len() == 36);
    let old = launch(&["claude", "--resume", UUID]).unwrap();
    assert!(old.resumed && old.session == UUID);
    let file = format!("/home/me/.claude/projects/-home-me/{UUID}.jsonl");
    let old = launch(&["claude", "--resume", &file]).unwrap();
    assert!(old.resumed && old.session == UUID);
    assert!(launch(&["claude", "--settings", "{}"]).is_err());
    assert!(launch(&["env"]).is_err());
}

/// A Claude started with `arguments`, the owner's variable `set`.
fn started_with(set: &str, arguments: &[&str]) -> start::Launch {
    let set = format!("CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS={set}");
    let words = ["env", &set, "--", "claude"].into_iter();
    let words: Vec<_> = words.chain(arguments.iter().copied()).collect();
    read_launch::<Keeper>(
        &words
            .iter()
            .map(|word| word.to_string())
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

#[test]
fn a_launch_says_whether_removals_are_checked() {
    let off = |set: &str, flag: &[&str]| started_with(set, flag).removals_off;
    assert!(off("1", &["--dangerously-skip-permissions"]));
    assert!(!off("0", &[]) && !off("true", &[]) && !off("", &[]));
    // Claude tells of no tool denied this way.
    for (list, expected) in [
        ("Workflow,CronCreate,ScheduleWakeup,ReportFindings", true),
        ("Workflow CronCreate, mcp__files__remove", true),
        ("Agent(Explore, Bash),WebFetch(domain:a.b)", true),
        ("", true),
        ("Bash", false),
        ("Workflow,Bash(git push:*)", false),
        ("Workflow Read(~/.ssh/**)", false),
        ("WebFetch(domain:a.b),Edit", false),
        ("Workflow,\tWrite", false),
        ("Monitor", false),
        ("*", false),
        ("Workflow,B*", false),
        // Nothing Claude would take as a whole rule.
        ("Agent(Explore, Bash", false),
        ("Agent(a)Bash", false),
        ("Bash (git push:*)", false),
        ("'Bash'", false),
        ("Workflow;Bash", false),
    ] {
        for flag in ["--disallowedTools", "--disallowed-tools"] {
            assert_eq!(off("1", &[&format!("{flag}={list}")]), expected, "{list}");
            assert_eq!(off("1", &[flag, list, "--verbose"]), expected, "{list}");
            assert_eq!(off("1", &[flag, "Workflow", list]), expected, "{list}");
        }
    }
    let flag = "--disallowedTools";
    for value in ["-", "-1", "-.5"] {
        assert!(!off("1", &[flag, "Workflow", value, "Bash(git push:*)"]));
    }
    assert!(!off("1", &[flag]) && !off("1", &[flag, "--verbose"]));
    assert!(!off(
        "1",
        &["--disallowedTools=Workflow", "--disallowed-tools=Bash"]
    ));
    assert!(off("1", &["--disallowedTools=Workflow", "--name", "Bash"]));
}

/// The arguments, settings and hooks this harness gives Claude: one that keeps the checks on would
/// bring back the prompts of every agent.
#[test]
fn nothing_vendetta_starts_claude_with_keeps_the_removal_checks_on() {
    use vendetta_harness::wire;
    use vendetta_keeper::keep::Launch as _;
    let served = vendetta_harness::served::Served::new(&vendetta_harness_claude::Claude);
    let request = wire::LaunchRequest {
        choice: wire::Choice {
            model: Some("opus".into()),
            effort: Some("high".into()),
        },
        profile: Some(vendetta_protocol::Profile {
            name: "limited".into(),
            description: String::new(),
            provider: vendetta_protocol::ProviderId::new("claude").unwrap(),
            skills: Some(Vec::new()),
            tools: Some(vec!["Read".into(), "Bash".into()]),
            model: Some("sonnet".into()),
        }),
        unattended: true,
        name: Some("Gym refund".into()),
        session: Some(UUID.into()),
        instructions: None,
    };
    let built = vendetta_harness::Harness::launch(&served, &request).unwrap();
    assert!(built.environment.is_empty());
    // What an owner may have in `args` leads.
    let mut arguments = vec!["--disallowedTools=Workflow,CronCreate,ScheduleWakeup,ReportFindings"];
    arguments.extend(built.arguments.iter().map(String::as_str));
    let launch = started_with("1", &arguments);
    assert!(launch.removals_off, "{arguments:?}");

    let command = launch.command();
    let whole: Vec<_> = command
        .get_args()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert!(!removals::denied(&whole), "{whole:?}");
    let mut settings = whole
        .iter()
        .enumerate()
        .filter(|(_, a)| a.starts_with("--settings"));
    let (Some((at, _)), None) = (settings.next(), settings.next()) else {
        panic!("one --settings: {whole:?}")
    };
    let settings: Value = serde_json::from_str(&whole[at + 1]).unwrap();
    assert!(
        removals::unruled(&json!({"effective": settings})),
        "{settings}"
    );
    // It reads what was attached for this conversation, and no more.
    let prefix = vendetta_protocol_rt::agent_files_prefix("claude", UUID);
    let allowed = settings["permissions"]["allow"].as_array().unwrap();
    assert!((1..=2).contains(&allowed.len()), "{settings}");
    for rule in allowed {
        let rule = rule.as_str().unwrap();
        assert!(rule.starts_with("Read(//"), "{rule}");
        let ends = format!("/worker-files.media/{prefix}*)");
        assert!(rule.ends_with(&ends), "{rule}");
    }
    let hooks = hooks::initialize(Some(""))["hooks"].take();
    let events = hooks.as_object().unwrap().keys();
    let listing = json!({"hooks": events.map(|event| json!({"event": event})).collect::<Vec<_>>()});
    assert!(removals::unhooked(&listing), "{listing}");
}

#[test]
fn a_late_answer_settles_no_other_command() {
    for subtype in ["success", "error"] {
        let (mut keeper, _folder) = keeper();
        let first = ask(&mut keeper, json!({"op": "interrupt"}));
        let asked = keeper.desk.out.pop().unwrap();
        keeper.desk.host.expire();
        assert!(answered(first).is_some());
        let second = submit(&mut keeper, "hello");
        keeper.heard(&json!({"type": "control_response", "response": {
            "subtype": subtype, "request_id": asked["request_id"], "error": "too late"}}));
        assert!(keeper.desk.host.pending.is_some(), "{subtype}");
        lifecycle(&mut keeper, "started");
        assert!(answered(second).unwrap().contains(MESSAGE), "{subtype}");
    }
}

#[test]
fn open_prompts_never_outgrow_an_answer() {
    let (mut keeper, _folder) = keeper();
    for at in 0..12 {
        keeper.heard(&json!({"type": "control_request", "request_id": format!("{at:032x}"),
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": format!("t{at}"),
                "input": {"command": "\"".repeat(16_000)}}}));
    }
    let shown = |keeper: &Keeper| {
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .approvals
            .clone()
    };
    let mut left = 12;
    // Each is shown and answered in its turn.
    while let Some(first) = shown(&keeper).first().cloned() {
        let bytes = serde_json::to_vec(&shown(&keeper)).unwrap().len();
        assert!(bytes <= vendetta_keeper::MAX_APPROVALS_BYTES + 2, "{bytes}");
        let approve = json!({"op": "approve", "approval_id": first.id, "allow": true});
        ask(&mut keeper, approve);
        left -= 1;
    }
    assert_eq!(left, 0);
}

#[test]
fn a_message_of_an_earlier_process_is_not_given_again() {
    let mut ids = Default::default();
    // One lies across what is read at once.
    let text = format!(
        "{}{{\"uuid\":\"{UUID}\"}}\n{{\"x\":\"no-id\"}}",
        "y".repeat(256 * 1024 - 20)
    );
    turns::quoted_ids(text.as_bytes(), &mut ids).unwrap();
    assert_eq!(ids.len(), 1);
    let (mut keeper, _folder) = keeper();
    keeper.turns = turns::Turns::new(ids, None);
    let worker = submit(&mut keeper, "hello");
    assert!(keeper.desk.out.is_empty());
    assert!(answered(worker).unwrap().contains("\"read\""));
}

/// The keeper after `was`, which ended with nothing said: Claude answered it with `state` and `open`.
fn next(
    was: &Keeper,
    before: HashSet<u128>,
    state: &str,
    open: Value,
) -> (Keeper, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let was_of = &was.desk.host.identity;
    let identity = Identity {
        provider: ID.to_string(),
        pid: was_of.pid,
        process_start: was_of.process_start.clone(),
        session_id: was_of.session_id.clone(),
    };
    let host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    let mut keeper = Keeper::over(host, before, &was.noted()).unwrap();
    let id = keeper.desk.out[0]["request_id"].clone();
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": id, "pending_permission_requests": open,
        "response": {"claude_code_version": "2.1.358", "commands": [], "session_state": state}}}),
    );
    // But for that, what every keeper asks at its start, and what Claude was asked since.
    keeper.desk.out.remove(0);
    let asks = |line: &Value| {
        (line["request"]["subtype"].as_str()).is_some_and(|asked| asked.starts_with("get_"))
    };
    keeper.desk.out.retain(|line| !asks(line));
    (keeper, folder)
}

#[test]
fn the_next_keeper_shows_an_open_prompt_again_and_answers_it() {
    let (mut was, _folder) = keeper();
    runs(&mut was, "running");
    hears(&mut was, ASKS);
    let asks: Value = serde_json::from_str(ASKS).unwrap();
    let (mut keeper, _folder) = next(&was, Default::default(), "requires_action", json!([asks]));
    assert_eq!(state(&keeper), State::Approval);
    let approval = |keeper: &Keeper| {
        let snapshot = keeper.desk.host.snapshot.as_ref().unwrap();
        let [open] = &snapshot.approvals[..] else {
            panic!("one prompt")
        };
        open.id.clone()
    };
    assert_eq!(approval(&keeper), approval(&was));
    // Said twice, it is one.
    keeper.heard(&asks);
    let id = approval(&keeper);
    let _worker = ask(
        &mut keeper,
        json!({"op": "approve", "approval_id": id, "allow": true}),
    );
    let [answer] = &keeper.desk.out[..] else {
        panic!("one answer")
    };
    assert_eq!(answer["response"]["request_id"], asks["request_id"]);
    assert_eq!(state(&keeper), State::Running);
}

#[test]
fn the_next_keeper_knows_what_became_of_a_message() {
    let fate = |keeper: &mut Keeper| {
        let again = submit(keeper, "hello");
        (answered(again), keeper.desk.out.len())
    };
    let given = |sure: bool| {
        let (mut was, folder) = keeper();
        runs(&mut was, "running");
        let worker = submit(&mut was, "hello");
        if sure {
            lifecycle(&mut was, "queued");
        }
        drop((worker, folder));
        was
    };
    // It has it, and has not read it.
    let (mut keeper, _folder) = next(&given(true), Default::default(), "running", json!([]));
    let (said, sent) = fate(&mut keeper);
    assert!(said.unwrap().contains("waiting") && sent == 0);
    lifecycle(&mut keeper, "started");
    assert!(fate(&mut keeper).0.unwrap().contains("read"));
    // At rest, it read it.
    let (mut keeper, _folder) = next(&given(true), Default::default(), "idle", json!([]));
    assert!(fate(&mut keeper).0.unwrap().contains("read"));
    // Claude never said it has it: given again, under the same id.
    let (mut keeper, _folder) = next(&given(false), Default::default(), "running", json!([]));
    let (said, sent) = fate(&mut keeper);
    assert!(said.is_none() && sent == 1);
    assert_eq!(keeper.desk.out[0]["uuid"], UUID);
    // It had it after all, and reads it now.
    lifecycle(&mut keeper, "started");
    let (said, _) = fate(&mut keeper);
    assert!(said.unwrap().contains("read"));
    // Unless its transcript has it.
    let before = HashSet::from([u128::from_str_radix(MESSAGE, 16).unwrap()]);
    let (mut keeper, _folder) = next(&given(false), before, "running", json!([]));
    let (said, sent) = fate(&mut keeper);
    assert!(said.unwrap().contains("read") && sent == 0);
}

#[test]
fn background_tasks_and_servers_set_background_and_goes_on() {
    let (mut keeper, folder) = keeper();
    // Recorded line from t6.jsonl, plus an ambient entry which must be ignored.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bbtxauqeg","run_id":"0my81fotq-761346ce","task_type":"local_bash","description":"x","start_time":1798508350574},{"task_id":"amb1","task_type":"local_bash","description":"housekeeping","ambient":true}],"uuid":"2b0c8dd8-2cbb-4054-a0a4-97058b14dc59","session_id":"10b59270-44a8-4c5d-a5a0-d1cd1909caa8"}"#,
    );
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert_eq!(snap.background.len(), 1);
    assert_eq!(snap.background[0].id, "bbtxauqeg");
    assert_eq!(
        snap.background[0].kind,
        vendetta_harness::status::BackgroundKind::Shell
    );
    assert!(snap.goes_on);

    // Written record shows the agent working on background work while idle.
    keeper.desk.host.healthy = Some(Instant::now());
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    let shown = record.hook.background_shown();
    assert_eq!(shown.state, State::Running);
    assert_eq!(shown.background_jobs(), 1);

    // Once judged a steady server (listening for 5 s), it no longer keeps the agent working.
    let start = Instant::now();
    let judge = keeper
        .desk
        .host
        .serving
        .entry("bbtxauqeg".into())
        .or_default();
    let listeners = HashSet::from([8080]);
    judge.read(&listeners, start);
    judge.read(&listeners, start + Duration::from_secs(6));
    assert!(judge.serving());
    keeper.settle();
    assert!(!keeper.desk.host.snapshot.as_ref().unwrap().goes_on);
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    let shown = record.hook.background_shown();
    assert_eq!(shown.state, State::Idle);
    assert_eq!(shown.background_jobs(), 0);
    assert!(shown.background[0].serving);

    // Recorded empty list clears background tasks.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
    );
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert!(snap.background.is_empty());
    assert!(!snap.goes_on);
}

#[test]
fn subagents_track_description_kind_model_activity_tools_and_waiting() {
    let (mut keeper, _folder) = keeper();
    // Recorded lines from t6.jsonl: a sub-agent starts, runs Bash, reports progress, then finishes.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a103508e8d853a604","run_id":"0my81fr2b-be8806ed","task_type":"local_agent","subagent_type":"general-purpose","description":"sub","start_time":1798508353475}]}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_10d6f20b62b14db4987c","type":"tool_result","content":[]}]},"parent_tool_use_id":null,"tool_use_result":{"isAsync":true,"status":"async_launched","agentId":"a103508e8d853a604","description":"sub","resolvedModel":"claude-sonnet-5-6"}}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"assistant","message":{"id":"msg_stand_in_6","role":"assistant","model":"claude-sonnet-4-5","content":[{"type":"tool_use","id":"toolu_a08313467ab64fdd98f7","name":"Bash","input":{"command":"sleep 1","description":"y"}}]},"parent_tool_use_id":"toolu_10d6f20b62b14db4987c","agent_id":"a103508e8d853a604","subagent_type":"general-purpose","task_description":"sub"}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"task_progress","task_id":"a103508e8d853a604","description":"Running y","subagent_type":"general-purpose","last_tool_name":"Bash"}"#,
    );
    // Sub-agent asks for permission -> Waiting.
    hears(
        &mut keeper,
        r#"{"type":"control_request","request_id":"11111111-2222-3333-4444-555555555555","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch sub"},"tool_use_id":"toolu_sub_ask","agent_id":"a103508e8d853a604"}}"#,
    );
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert_eq!(snap.subagents.len(), 1);
    let sub = &snap.subagents[0];
    assert_eq!(sub.id, "a103508e8d853a604");
    assert_eq!(sub.description, "sub");
    assert_eq!(sub.kind.as_deref(), Some("general-purpose"));
    assert_eq!(sub.model.as_deref(), Some("Sonnet 5.6"));
    assert_eq!(sub.activity.as_deref(), Some("Running y"));
    assert_eq!(sub.status, native::SubagentStatus::Waiting);
    assert_eq!(sub.tools.len(), 1);
    assert_eq!(sub.tools[0].name, "Bash");
    assert!(!sub.tools[0].done);
    assert_eq!(snap.shown.len(), 1);

    // Answering the approval returns the sub-agent to Running.
    let approval_id = snap.approvals[0].id.clone();
    let _ = ask(
        &mut keeper,
        json!({"op": "approve", "approval_id": approval_id, "allow": true}),
    );
    assert_eq!(
        keeper.desk.host.snapshot.as_ref().unwrap().subagents[0].status,
        native::SubagentStatus::Running
    );

    // Tool finishes -> done: true.
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_a08313467ab64fdd98f7","type":"tool_result","content":"ok","is_error":false}]},"parent_tool_use_id":"toolu_10d6f20b62b14db4987c","agent_id":"a103508e8d853a604"}"#,
    );
    assert!(keeper.desk.host.snapshot.as_ref().unwrap().subagents[0].tools[0].done);

    // Sub-agent finishes -> removed from subagents.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"task_notification","task_id":"a103508e8d853a604","status":"completed"}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
    );
    assert!(
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .subagents
            .is_empty()
    );
}

#[test]
fn wakeups_come_from_stop_hook_session_crons_and_rejoin() {
    let (mut was, _folder) = keeper();
    // Root Stop hook_callback with one scheduled session cron (StopHookInput).
    was.work.heard(
        &mut was.desk,
        &json!({
            "type": "control_request",
            "request_id": "hook-1",
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "hook_event_name": "Stop",
                    "stop_hook_active": false,
                    "session_crons": [{
                        "id": "cron-1",
                        "schedule": "*/5 * * * *",
                        "recurring": false,
                        "prompt": "SECRET_WAKEUP_PROMPT"
                    }]
                }
            }
        }),
    );
    was.settle();
    assert!(was.desk.host.snapshot.as_ref().unwrap().goes_on);
    // Work answers nothing for hook_callback (4b answers it).
    assert!(was.desk.out.is_empty());
    // Nothing of the prompt goes into noted().
    let noted = was.noted().to_string();
    assert!(!noted.contains("SECRET_WAKEUP_PROMPT"), "{noted}");
    assert_eq!(was.noted()["work"]["wakeups"], 1);

    // A subagent Stop hook (with agent_id) does not overwrite root wakeups.
    was.work.heard(
        &mut was.desk,
        &json!({
            "type": "control_request",
            "request_id": "hook-sub",
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "hook_event_name": "Stop",
                    "agent_id": "sub-1",
                    "stop_hook_active": false,
                    "session_crons": []
                }
            }
        }),
    );
    was.settle();
    assert!(was.desk.host.snapshot.as_ref().unwrap().goes_on);

    // New keeper rejoins with work_in_flight.session_crons == 1 -> stays goes_on.
    let folder = tempfile::tempdir().unwrap();
    let was_of = &was.desk.host.identity;
    let identity = Identity {
        provider: ID.to_string(),
        pid: was_of.pid,
        process_start: was_of.process_start.clone(),
        session_id: was_of.session_id.clone(),
    };
    let host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    let mut rejoined = Keeper::over(host, Default::default(), &was.noted()).unwrap();
    let id = rejoined.desk.out[0]["request_id"].clone();
    rejoined.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": id,
            "response": {
                "claude_code_version": "2.1.358",
                "commands": [],
                "session_state": "idle",
                "work_in_flight": {"background_tasks": 0, "session_crons": 1}
            }
        }
    }));
    assert!(rejoined.desk.host.snapshot.as_ref().unwrap().goes_on);

    // Next Stop hook reports empty session_crons -> wake-up is over.
    rejoined.work.heard(
        &mut rejoined.desk,
        &json!({
            "type": "control_request",
            "request_id": "hook-2",
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "hook_event_name": "Stop",
                    "stop_hook_active": false,
                    "session_crons": []
                }
            }
        }),
    );
    rejoined.settle();
    assert!(!rejoined.desk.host.snapshot.as_ref().unwrap().goes_on);
}

#[test]
fn a_failed_turn_has_the_wakeups_counted_again() {
    let (mut keeper, _folder) = keeper();
    keeper.heard(
        &json!({"type": "control_request", "request_id": "hook", "request": {
        "subtype": "hook_callback", "callback_id": "stop",
        "input": {"hook_event_name": "Stop", "session_crons": [{"id": "one"}, {"id": "two"}]}}}),
    );
    for left in [1, 0] {
        keeper.desk.out.clear();
        runs(&mut keeper, "running");
        hears(
            &mut keeper,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#,
        );
        runs(&mut keeper, "idle");
        assert!(snapshot(&keeper).goes_on);
        let mut out = keeper.desk.out.iter();
        let asked = out.find(|line| line["request"]["subtype"] == "initialize");
        let id = asked.unwrap()["request_id"].clone();
        keeper.heard(
            &json!({"type": "control_response", "response": {"subtype": "success",
            "request_id": id, "response": {"work_in_flight": {"session_crons": left}}}}),
        );
        assert_eq!(snapshot(&keeper).goes_on, left > 0);
    }
}

#[test]
fn the_next_keeper_hears_the_answer_of_a_command_under_way() {
    let list = json!({"type": "system", "subtype": "commands_changed", "commands": [
        {"name": "model", "builtin": true}]});
    let begun = |text: &str| {
        let (mut was, folder) = keeper();
        was.heard(&list);
        let worker = submit(&mut was, text);
        runs(&mut was, "running");
        lifecycle(&mut was, "queued");
        lifecycle(&mut was, "started");
        drop((worker, folder));
        was
    };
    let switch = |keeper: &Keeper| {
        let switch = snapshot(keeper).switch.as_ref().unwrap();
        (switch.running, switch.took.clone())
    };
    let was = begun("/model opus");
    let (mut keeper, _folder) = next(&was, Default::default(), "running", json!([]));
    assert_eq!(switch(&keeper), (true, None));
    // The worker, which heard nothing of it, gives it again.
    let worker = submit(&mut keeper, "/model opus");
    let said = "Set model to `Opus 5.6` for this session only";
    keeper.heard(&json!({"type": "result", "num_turns": 0, "result": said}));
    lifecycle(&mut keeper, "completed");
    assert!(answered(worker).unwrap().contains(said));
    assert_eq!(switch(&keeper), (false, Some("opus".into())));
    let runs_on = keeper.desk.host.own.effort.as_ref().unwrap().running(None);
    assert_eq!(runs_on.model, "Opus 5.6");
    // It ended while no keeper listened: nothing is under way.
    let (keeper, _folder) = next(&was, Default::default(), "idle", json!([]));
    assert_eq!(switch(&keeper), (false, None));
    assert_eq!(keeper.noted()["turns"]["now"], Value::Null);
    // Only a name is noted, no other words.
    let noted = begun("/model some private words").noted().to_string();
    assert!(!noted.contains("private"), "{noted}");
}

#[test]
fn context_cost_model_and_effort_refresh_on_change_not_timer() {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(host, Default::default(), None, None).unwrap();
    let init_id = keeper.desk.out[0]["request_id"].clone();
    keeper.desk.out.clear();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": init_id,
            "response": {"claude_code_version": "2.1.358", "commands": []}
        }
    }));

    // After initialize, keeper asks get_settings, get_usage, get_context_usage once.
    let find_req = |out: &[Value], subtype: &str| {
        out.iter()
            .find(|m| m["request"]["subtype"] == subtype)
            .map(|m| m["request_id"].as_str().unwrap().to_owned())
    };
    let settings_id = find_req(&keeper.desk.out, "get_settings").unwrap();
    let usage_id = find_req(&keeper.desk.out, "get_usage").unwrap();
    let context_id = find_req(&keeper.desk.out, "get_context_usage").unwrap();
    keeper.desk.out.clear();

    // Feed recorded/documented responses (SDKControlGetUsageResponse: percentage 0-100, 4 windows).
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": context_id,
            "response": {"totalTokens": 17994, "maxTokens": 400000, "rawMaxTokens": 400000, "percentage": 4}
        }
    }));
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": usage_id,
            "response": {
                "session": {"total_cost_usd": 0.0105},
                "rate_limits": {
                    "five_hour": {"utilization": 0.5, "resets_at": "2026-12-30T10:00:00Z"},
                    "seven_day": {"utilization": 12.0, "resets_at": "2027-01-05T00:00:00Z"},
                    "seven_day_oauth_apps": {"utilization": 50.0, "resets_at": "2027-01-05T00:00:00Z"},
                    "extra_usage": {"is_enabled": true, "utilization": 80.0},
                    "model_scoped": [{"display_name": "Fable", "utilization": 20.0, "resets_at": null}]
                }
            }
        }
    }));
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": settings_id,
            "response": {"applied": {"model": "claude-sonnet-5-6", "effort": "medium"}}
        }
    }));

    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    let usage = snap.usage.as_ref().unwrap();
    assert_eq!(usage.cost_usd, Some(0.0105));
    // 0.5% stays 0.5% (not 50%); only the four named windows are kept.
    assert_eq!(usage.limits.len(), 2);
    assert_eq!(usage.limits[0].kind, "five_hour");
    assert_eq!(usage.limits[0].used_percent, 0.5);
    assert_eq!(usage.limits[1].kind, "seven_day");
    assert_eq!(usage.limits[1].used_percent, 12.0);
    let ctx = usage.context.as_ref().unwrap();
    assert_eq!((ctx.used, ctx.window), (17994, Some(400000)));
    let running = keeper.desk.host.own.effort.as_ref().unwrap().running(None);
    assert_eq!(running.model, "Sonnet 5.6");
    assert_eq!(running.effort.as_deref(), Some("medium"));
    assert!(keeper.desk.host.choice_ms.is_none());

    // A result updates cost immediately and asks for fresh context & usage.
    hears(
        &mut keeper,
        r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.021,"modelUsage":{"claude-sonnet-5-6":{"contextWindow":1000000}}}"#,
    );
    assert_eq!(
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .usage
            .as_ref()
            .unwrap()
            .cost_usd,
        Some(0.021)
    );
    assert!(find_req(&keeper.desk.out, "get_context_usage").is_some());
    assert!(find_req(&keeper.desk.out, "get_usage").is_some());
    keeper.desk.out.clear();

    // A turn's init with a different model updates header, notes switching, and asks get_settings.
    keeper.heard(&json!({"type": "system", "subtype": "init", "model": "claude-opus-5-6"}));
    let next_settings = find_req(&keeper.desk.out, "get_settings").unwrap();
    assert!(keeper.desk.host.own.switching.is_some());
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": next_settings,
            "response": {"applied": {"model": "claude-opus-5-6", "effort": "high"}}
        }
    }));
    let running = keeper.desk.host.own.effort.as_ref().unwrap().running(None);
    assert_eq!(running.model, "Opus 5.6");
    assert_eq!(running.effort.as_deref(), Some("high"));
}

#[test]
fn model_and_effort_switches_show_at_once_and_ignore_stale_settings() {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: UUID.into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(host, Default::default(), None, None).unwrap();
    let list = json!({"type": "system", "subtype": "commands_changed", "commands": [
        {"name": "model", "builtin": true}, {"name": "effort", "builtin": true}]});
    let runs_on = |keeper: &Keeper| {
        let now = keeper.desk.host.own.effort.as_ref().unwrap().running(None);
        (now.model, now.effort)
    };
    let find_settings = |out: &[Value]| {
        out.iter()
            .rev()
            .find(|line| line["request"]["subtype"] == "get_settings")
            .and_then(|line| line["request_id"].as_str())
            .map(str::to_owned)
    };
    let settings_reply = |keeper: &mut Keeper, id: &str, model: &str, effort: Option<&str>| {
        keeper.heard(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": id,
                "response": {"applied": {"model": model, "effort": effort}}
            }
        }));
    };

    let run_cmd = |keeper: &mut Keeper, text: &str, init_model: &str, said: &str| {
        let worker = submit(keeper, text);
        runs(keeper, "running");
        lifecycle(keeper, "queued");
        lifecycle(keeper, "started");
        keeper.heard(&json!({"type": "system", "subtype": "init", "model": init_model}));
        keeper.heard(&json!({"type": "result", "num_turns": 0, "result": said}));
        lifecycle(keeper, "completed");
        runs(keeper, "idle");
        answered(worker).unwrap()
    };

    // Opening asks get_settings; leave that first request unanswered to simulate a late reply.
    let opening = keeper.desk.out.remove(0)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": opening,
            "response": {
                "claude_code_version": "2.1.358",
                "commands": [
                    {"name": "model", "builtin": true},
                    {"name": "effort", "builtin": true}
                ]
            }
        }
    }));
    let stale_before_model = find_settings(&keeper.desk.out).unwrap();
    keeper.desk.out.clear();

    // /model shows the new model at once and asks for settings.
    run_cmd(
        &mut keeper,
        "/model opus",
        "claude-sonnet-5-6",
        "Set model to `Opus 5.6` for this session only",
    );
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), None));
    assert!(keeper.desk.host.own.switching.is_some());
    let after_model = find_settings(&keeper.desk.out).unwrap();
    assert_ne!(after_model, stale_before_model);
    keeper.desk.out.clear();

    // A late answer to the earlier get_settings must not undo the /model switch.
    settings_reply(
        &mut keeper,
        &stale_before_model,
        "claude-sonnet-5-6",
        Some("low"),
    );
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), None));

    // The newest get_settings answer fills in the new model's effort.
    settings_reply(&mut keeper, &after_model, "claude-opus-5-6", Some("medium"));
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), Some("medium".into())));

    // /effort shows the new level at once and asks for settings; a second /effort supersedes it.
    keeper.turns = turns::Turns::default();
    keeper.heard(&list);
    run_cmd(
        &mut keeper,
        "/effort low",
        "claude-opus-5-6",
        "Set effort level to low (this session only): less",
    );
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), Some("low".into())));
    let stale_before_high = find_settings(&keeper.desk.out).unwrap();
    keeper.desk.out.clear();

    keeper.turns = turns::Turns::default();
    keeper.heard(&list);
    run_cmd(
        &mut keeper,
        "/effort high",
        "claude-opus-5-6",
        "Set effort level to high (this session only): much",
    );
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), Some("high".into())));
    let after_high = find_settings(&keeper.desk.out).unwrap();
    assert_ne!(after_high, stale_before_high);
    keeper.desk.out.clear();

    // A late answer to the earlier /effort's get_settings must not undo "high".
    settings_reply(
        &mut keeper,
        &stale_before_high,
        "claude-opus-5-6",
        Some("low"),
    );
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), Some("high".into())));
    settings_reply(&mut keeper, &after_high, "claude-opus-5-6", Some("high"));
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), Some("high".into())));

    // A turn's init with the same model leaves the effort untouched and asks no settings.
    keeper.desk.out.clear();
    keeper.heard(&json!({"type": "system", "subtype": "init", "model": "claude-opus-5-6"}));
    assert_eq!(runs_on(&keeper), ("Opus 5.6".into(), Some("high".into())));
    assert!(find_settings(&keeper.desk.out).is_none());
}

#[test]
fn unanswered_context_and_usage_requests_are_replaced_and_compaction_clears_context() {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: UUID.into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(host, Default::default(), None, None).unwrap();
    let find_req = |out: &[Value], subtype: &str| {
        out.iter()
            .rev()
            .find(|m| m["request"]["subtype"] == subtype)
            .and_then(|m| m["request_id"].as_str())
            .map(str::to_owned)
    };
    let opening = keeper.desk.out.remove(0)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": opening, "response": {"claude_code_version": "2.1.358"}}
    }));
    let old_ctx = find_req(&keeper.desk.out, "get_context_usage").unwrap();
    let old_usage = find_req(&keeper.desk.out, "get_usage").unwrap();
    keeper.desk.out.clear();

    // Even when the first requests went unanswered, a result sends newer ones.
    hears(
        &mut keeper,
        r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01}"#,
    );
    let new_ctx = find_req(&keeper.desk.out, "get_context_usage").unwrap();
    let new_usage = find_req(&keeper.desk.out, "get_usage").unwrap();
    assert_ne!(new_ctx, old_ctx);
    assert_ne!(new_usage, old_usage);
    keeper.desk.out.clear();

    // Late answers to the superseded requests are ignored.
    keeper.heard(&json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": old_ctx, "response": {"totalTokens": 99999, "maxTokens": 200000}}
    }));
    keeper.heard(&json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": old_usage, "response": {"session": {"total_cost_usd": 9.99}, "rate_limits": {}}}
    }));
    let usage = keeper
        .desk
        .host
        .snapshot
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap();
    assert!(usage.context.is_none());
    assert_eq!(usage.cost_usd, Some(0.01));

    // Only the newest answers apply.
    keeper.heard(&json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": new_ctx, "response": {"totalTokens": 12000, "maxTokens": 200000}}
    }));
    keeper.heard(&json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": new_usage, "response": {"session": {"total_cost_usd": 0.02}, "rate_limits": {}}}
    }));
    let usage = keeper
        .desk
        .host
        .snapshot
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap();
    assert_eq!(usage.context.as_ref().unwrap().used, 12000);
    assert_eq!(usage.cost_usd, Some(0.02));

    // From a compaction's start none is shown, nor asked for before its end.
    let context = |keeper: &Keeper| {
        let usage = snapshot(keeper).usage.as_ref().unwrap();
        usage.context.as_ref().map(|context| context.used)
    };
    keeper.desk.out.clear();
    keeper.heard(&json!({"type": "system", "subtype": "status", "status": "compacting"}));
    assert_eq!(context(&keeper), None);
    keeper.heard(&json!({"type": "system", "subtype": "compact_boundary"}));
    assert!(find_req(&keeper.desk.out, "get_context_usage").is_none());
    keeper.heard(&json!({"type": "system", "subtype": "status", "status": null}));
    let after = find_req(&keeper.desk.out, "get_context_usage").unwrap();
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": after, "response": {"totalTokens": 3000, "maxTokens": 200000}}}),
    );
    assert_eq!(context(&keeper), Some(3000));
    keeper.desk.out.clear();

    // Compaction clears stale context immediately until the fresh get_context_usage answers.
    keeper.heard(&json!({"type": "system", "subtype": "compact_boundary"}));
    assert!(
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .usage
            .as_ref()
            .unwrap()
            .context
            .is_none()
    );
    assert!(find_req(&keeper.desk.out, "get_context_usage").is_some());
}

#[test]
fn limit_reset_stays_across_ticks_named_limit_not_overwritten_and_subagent_errors_ignored() {
    let (mut keeper, folder) = keeper();
    let future = chrono::Utc::now() + chrono::Duration::hours(2);
    let future_secs = future.timestamp();
    let future_ms = future_secs * 1000;

    // Sub-agent assistant errors must never set root auth_failed or limit.
    keeper.heard(&json!({
        "type": "assistant",
        "agent_id": "sub1",
        "error": "authentication_failed",
        "message": {"content": []}
    }));
    keeper.heard(&json!({
        "type": "assistant",
        "agent_id": "sub1",
        "error": "rate_limit",
        "message": {"content": []}
    }));
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert!(!snap.auth_failed && snap.limit.is_none());

    // Named rate_limit_event followed by generic assistant/result 429 keeps the named window.
    keeper.heard(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "rejected",
            "rateLimitType": "five_hour",
            "resetsAt": future_secs,
            "utilization": 1.0
        }
    }));
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "error": "rate_limit",
        "message": {"content": []}
    }));
    keeper.heard(&json!({
        "type": "result",
        "subtype": "error_during_execution",
        "is_error": true,
        "api_error_status": 429,
        "result": "Rate limit reached"
    }));
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert_eq!(
        snap.limit.as_ref().unwrap().message,
        "You've hit your 5-hour limit"
    );

    // Host::write resolves limit_resets_ms once and keeps it even after the window's reset passes.
    keeper.desk.host.healthy = Some(Instant::now());
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert_eq!(record.hook.state, State::Limited);
    assert_eq!(record.hook.limit_resets_ms, Some(future_ms));

    // Simulate wall time passing reset (usage now only has a past timestamp).
    keeper
        .desk
        .host
        .snapshot
        .as_mut()
        .unwrap()
        .usage
        .as_mut()
        .unwrap()
        .limits[0]
        .resets_at = Some("2020-01-01T00:00:00Z".into());
    keeper.desk.host.written = None;
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert_eq!(record.hook.state, State::Limited);
    assert_eq!(record.hook.limit_resets_ms, Some(future_ms));

    // Invalid rate_limit_type in api_retry is filtered out.
    runs(&mut keeper, "running");
    keeper.heard(&json!({
        "type": "system",
        "subtype": "api_retry",
        "usage_limit": {"rate_limit_type": "bad\nkind", "resets_at": future_secs}
    }));
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert_eq!(snap.limit.as_ref().unwrap().message, "Rate limit reached");
    assert!(keeper.work.noted()["limit"].is_null());
}

#[test]
fn rejoin_preserves_noted_tasks_and_clears_errors_when_running() {
    let (mut keeper, _folder) = keeper();
    // 1. Steady serving shell + background sub-agent: noted has id/kind/serving, never description.
    keeper.heard(&json!({
        "type": "system",
        "subtype": "background_tasks_changed",
        "tasks": [
            {"task_id": "srv1", "task_type": "local_bash", "description": "secret server cmd"},
            {"task_id": "sub1", "task_type": "local_agent", "description": "secret agent prompt"}
        ]
    }));
    let now = Instant::now();
    let listeners = HashSet::from([8080]);
    let judge = keeper.desk.host.serving.entry("srv1".into()).or_default();
    judge.read(&listeners, now);
    judge.read(&listeners, now + Duration::from_secs(6));
    keeper.settle();
    let noted = keeper.noted();
    let noted_str = noted.to_string();
    assert!(!noted_str.contains("secret"), "{noted_str}");
    assert_eq!(noted["work"]["tasks"].as_array().unwrap().len(), 2);

    // 2. Restored keeper with matching count keeps serving shell as not-going-on when alone.
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: UUID.into(),
    };
    let mut host = Host::new(identity.clone(), folder.path().join("r1.json"), &[]).unwrap();
    host.headless = true;
    let only_server = json!({
        "work": {
            "tasks": [{"id": "srv1", "kind": "shell", "serving": true}],
            "wakeups": 0,
            "auth_failed": true,
            "limit": {"kind": "five_hour", "resets_at": "2020-01-01T00:00:00Z"}
        }
    });
    let mut next = Keeper::over(host, Default::default(), &only_server).unwrap();
    // Before initialize, restored past limit preserves its timestamp for the worker.
    assert_eq!(
        next.desk.host.limit_resets.as_ref().and_then(|(_, at)| *at),
        Some(1577836800000)
    );
    let open = next.desk.out.remove(0)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    next.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": open,
            "response": {
                "claude_code_version": "2.1.358",
                "session_state": "idle",
                "work_in_flight": {"background_tasks": 1, "session_crons": 0}
            }
        }
    }));
    assert!(!next.desk.host.snapshot.as_ref().unwrap().goes_on);
    assert_eq!(
        next.desk.host.snapshot.as_ref().unwrap().background.len(),
        1
    );

    // 3. Rejoining when session_state is running clears restored auth_failed & limit, and count 0 clears tasks.
    let mut host2 = Host::new(identity, folder.path().join("r2.json"), &[]).unwrap();
    host2.headless = true;
    let mut running_next = Keeper::over(host2, Default::default(), &only_server).unwrap();
    let open2 = running_next.desk.out.remove(0)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    running_next.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": open2,
            "response": {
                "claude_code_version": "2.1.358",
                "session_state": "running",
                "work_in_flight": {"background_tasks": 0, "session_crons": 0}
            }
        }
    }));
    let snap = running_next.desk.host.snapshot.as_ref().unwrap();
    assert!(!snap.auth_failed && snap.limit.is_none());
    assert!(snap.background.is_empty() && !snap.goes_on);
}

#[test]
fn foreground_subagent_ends_with_its_turn_or_sync_result() {
    let (mut keeper, _folder) = keeper();
    runs(&mut keeper, "running");
    keeper.heard(&json!({
        "type": "system",
        "subtype": "task_started",
        "task_id": "fg1",
        "task_type": "local_agent",
        "description": "Foreground worker"
    }));
    keeper.heard(&json!({
        "type": "system",
        "subtype": "task_started",
        "task_id": "bg1",
        "task_type": "local_agent",
        "is_backgrounded": true,
        "description": "Background worker"
    }));
    assert_eq!(
        keeper.desk.host.snapshot.as_ref().unwrap().subagents.len(),
        2
    );

    // Sync tool_use_result removes fg1 immediately.
    keeper.heard(&json!({
        "type": "user",
        "parent_tool_use_id": null,
        "tool_use_result": {"agentId": "fg1", "isAsync": false}
    }));
    let subs = &keeper.desk.host.snapshot.as_ref().unwrap().subagents;
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].id, "bg1");

    // Another foreground subagent interrupted/ended with the turn is cleared on idle; bg1 stays.
    keeper.heard(&json!({
        "type": "system",
        "subtype": "task_started",
        "task_id": "fg2",
        "task_type": "local_agent",
        "description": "Interrupted foreground worker"
    }));
    assert_eq!(
        keeper.desk.host.snapshot.as_ref().unwrap().subagents.len(),
        2
    );
    runs(&mut keeper, "idle");
    let subs = &keeper.desk.host.snapshot.as_ref().unwrap().subagents;
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].id, "bg1");
}

#[test]
fn rate_limits_and_auth_failure_set_record_and_clear_on_next_turn() {
    let (mut keeper, folder) = keeper();
    let future = chrono::Utc::now() + chrono::Duration::hours(2);
    let future_secs = future.timestamp();
    let future_ms = future_secs * 1000;

    // SDKRateLimitEvent: utilization is a fraction (0.87 -> 87%), resetsAt is unix seconds.
    keeper.heard(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "allowed_warning",
            "rateLimitType": "five_hour",
            "resetsAt": future_secs,
            "utilization": 0.87
        }
    }));
    let limits = &keeper
        .desk
        .host
        .snapshot
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap()
        .limits;
    assert_eq!(limits[0].used_percent, 87.0);
    assert!(keeper.desk.host.snapshot.as_ref().unwrap().limit.is_none());

    // Rejected rate_limit_event sets snapshot.limit and Host::write records State::Limited + limit_resets_ms.
    keeper.heard(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "rejected",
            "rateLimitType": "five_hour",
            "resetsAt": future_secs,
            "utilization": 1.0
        }
    }));
    keeper.desk.host.healthy = Some(Instant::now());
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert_eq!(record.hook.state, State::Limited);
    assert_eq!(record.hook.limit_resets_ms, Some(future_ms));

    // Starting a new turn clears the limit.
    runs(&mut keeper, "running");
    assert!(keeper.desk.host.snapshot.as_ref().unwrap().limit.is_none());

    // SDKAPIRetryMessage with usage_limit sets limit_resets_ms too.
    keeper.heard(&json!({
        "type": "system",
        "subtype": "api_retry",
        "attempt": 1,
        "max_retries": 3,
        "retry_delay_ms": 1000,
        "error_status": 429,
        "error": "rate_limit",
        "usage_limit": {
            "rate_limit_type": "seven_day",
            "resets_at": future_secs
        }
    }));
    runs(&mut keeper, "idle");
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert_eq!(record.hook.state, State::Limited);
    assert_eq!(record.hook.limit_resets_ms, Some(future_ms));

    // New turn clears it, then authentication_failed sets auth_failed.
    runs(&mut keeper, "running");
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":3,"retry_delay_ms":1000,"error":"authentication_failed","error_status":401}"#,
    );
    runs(&mut keeper, "idle");
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert!(record.hook.auth_failed.is_some());

    // Preserved across keeper restart via noted().
    let (mut rejoined, _folder2) = next(&keeper, Default::default(), "idle", json!([]));
    assert!(rejoined.desk.host.snapshot.as_ref().unwrap().auth_failed);

    // Cleared on next turn.
    runs(&mut rejoined, "running");
    assert!(!rejoined.desk.host.snapshot.as_ref().unwrap().auth_failed);

    // Unknown line is skipped silently.
    hears(
        &mut rejoined,
        r#"{"type":"future_event","subtype":"unheard_of","payload":{"x":1}}"#,
    );
    assert_eq!(state(&rejoined), State::Running);
}

#[test]
fn initialize_registers_hooks_and_appends_owner_note_and_workflows() {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity.clone(), folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let keeper = Keeper::new(
        host,
        Default::default(),
        Some("Custom workflow rule."),
        None,
    )
    .unwrap();
    let [first] = &keeper.desk.out[..] else {
        panic!("one initialize request")
    };
    let req = &first["request"];
    assert_eq!(req["subtype"], "initialize");
    assert_eq!(req["hooks"]["Stop"][0]["hookCallbackIds"], json!(["stop"]));
    assert_eq!(req["hooks"]["Stop"][0]["timeout"], 10);
    assert_eq!(
        req["hooks"]["PostToolUse"][0]["matcher"],
        "Write|Edit|MultiEdit|ExitPlanMode"
    );
    assert_eq!(req["hooks"]["PostToolUse"][0]["timeout"], 10);
    assert_eq!(
        req["hooks"]["PostToolUse"][0]["hookCallbackIds"],
        json!(["post"])
    );
    assert_eq!(
        req["hooks"]["UserPromptSubmit"][0]["hookCallbackIds"],
        json!(["u0", "u1", "u2", "u3", "u4", "u5", "u6", "u7"])
    );
    assert_eq!(req["hooks"]["UserPromptSubmit"][0]["timeout"], 10);
    let prompt = req["appendSystemPrompt"].as_str().unwrap();
    assert!(prompt.starts_with(native::OWNER_NOTE), "{prompt}");
    assert!(prompt.ends_with("Custom workflow rule."), "{prompt}");

    // A rejoin registers hooks again and does not resend appendSystemPrompt.
    let mut host2 = Host::new(identity, folder.path().join("record2.json"), &[]).unwrap();
    host2.headless = true;
    let rejoined = Keeper::over(host2, Default::default(), &keeper.noted()).unwrap();
    let req2 = &rejoined.desk.out[0]["request"];
    assert_eq!(req2["hooks"]["Stop"][0]["hookCallbackIds"], json!(["stop"]));
    assert_eq!(
        req2["hooks"]["UserPromptSubmit"][0]["hookCallbackIds"],
        json!(["u0", "u1", "u2", "u3", "u4", "u5", "u6", "u7"])
    );
    assert!(req2["appendSystemPrompt"].is_null());

    // One source of truth: the Mod's register.js carries the exact same OWNER_NOTE.
    let register_js = include_str!("../../../integrations/hooks/register.js");
    assert!(
        register_js.contains(native::OWNER_NOTE),
        "register.js OWNER_NOTE drifted from vendetta_harness::native::OWNER_NOTE"
    );
}

fn drain_hooks(keeper: &mut Keeper) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        keeper.hooks.drain(&mut keeper.desk);
        if keeper.hooks.rests() {
            return;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "hook thread did not finish");
        let mut watched = libc::pollfd {
            fd: keeper.hooks.wake_fd().unwrap(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one descriptor, open as long as `keeper.hooks`.
        let ready = unsafe { libc::poll(&raw mut watched, 1, left.as_millis() as libc::c_int) };
        assert_eq!(ready, 1, "hook thread did not finish");
    }
}

/// Waits until a check that nobody waits for any more has ended too, and drains it.
fn hook_ended(keeper: &mut Keeper) {
    let mut watched = libc::pollfd {
        fd: keeper.hooks.wake_fd().unwrap(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one descriptor, open as long as `keeper.hooks`.
    assert_eq!(unsafe { libc::poll(&raw mut watched, 1, 10_000) }, 1);
    keeper.hooks.drain(&mut keeper.desk);
}

/// Waits for the answer to `request_id`: with several checks under way, another may end first.
fn hook_answered(keeper: &mut Keeper, request_id: &str) {
    while !(keeper.desk.out.iter()).any(|m| m["response"]["request_id"] == request_id) {
        hook_ended(keeper);
    }
}

#[test]
fn stop_hook_sends_back_broken_links_once_per_turn() {
    fn bad_links(_reply: &str) -> Vec<(String, String)> {
        vec![("vendetta://conversation/00".into(), "not found".into())]
    }
    fn no_links(_reply: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn no_project(_path: &str) -> Option<String> {
        None
    }
    fn no_workflows(_key: &str) -> Option<String> {
        None
    }

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(None, bad_links, no_project, no_workflows);

    // Recorded Stop hook_callback shape from Claude 2.1.358 (t5skills-dir.jsonl).
    let stop_line = |req_id: &str, active: bool, prompt_id: &str, msg: &str| {
        json!({
            "type": "control_request",
            "request_id": req_id,
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "session_id": "fd086173-9a5f-4c0b-b29a-86d0e4d86737",
                    "cwd": "/tmp/p",
                    "prompt_id": prompt_id,
                    "hook_event_name": "Stop",
                    "stop_hook_active": active,
                    "last_assistant_message": msg,
                    "background_tasks": [],
                    "session_crons": []
                },
                "tool_use_id": "42c8b63d-b335-4f50-97da-50fa2adddacb"
            }
        })
    };

    // First Stop with a broken vendetta:// link blocks with the standard notice.
    let first = stop_line("r1", false, "p1", "See [it](vendetta://conversation/00).");
    keeper.heard(&first);
    drain_hooks(&mut keeper);
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["request_id"], "r1");
    assert_eq!(reply["response"]["response"]["decision"], "block");
    let reason = reply["response"]["response"]["reason"].as_str().unwrap();
    assert!(reason.starts_with(native::LINKS_NOTICE), "{reason}");
    assert!(reason.contains("vendetta://conversation/00: not found"));

    // Second Stop in the same turn (stop_hook_active: true) lets the reply through.
    let second = stop_line("r2", true, "p1", "Still vendetta://conversation/00.");
    keeper.heard(&second);
    assert!(keeper.hooks.rests());
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["response"], json!({}));

    // Even across a keeper restart, the same prompt_id is not blocked twice.
    let (mut next_keeper, _folder2) = next(&keeper, Default::default(), "running", json!([]));
    next_keeper.hooks = hooks::Hooks::with_checks(None, bad_links, no_project, no_workflows);
    next_keeper
        .hooks
        .restore(&mut next_keeper.desk, &keeper.noted()["hooks"]);
    next_keeper.heard(&stop_line(
        "r3",
        false,
        "p1",
        "See vendetta://conversation/00.",
    ));
    assert_eq!(
        next_keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // A new turn with no vendetta:// link passes without calling the check.
    keeper.heard(&stop_line("r4", false, "p2", "Plain reply with no links."));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // A subagent Stop hook is never blocked.
    let mut sub = stop_line("r5", false, "p3", "See vendetta://conversation/00.");
    sub["request"]["input"]["agent_id"] = json!("agent_1");
    keeper.heard(&sub);
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // A failing/empty check passes the reply through.
    keeper.hooks = hooks::Hooks::with_checks(None, no_links, no_project, no_workflows);
    keeper.heard(&stop_line(
        "r6",
        false,
        "p4",
        "See vendetta://conversation/00.",
    ));
    drain_hooks(&mut keeper);
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );
}

#[test]
fn post_tool_use_checks_written_vendetta_toml_and_stays_silent_otherwise() {
    fn no_links(_reply: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn bad_project(_path: &str) -> Option<String> {
        Some("unknown field `foo`".into())
    }
    fn ok_project(_path: &str) -> Option<String> {
        None
    }
    fn no_workflows(_key: &str) -> Option<String> {
        None
    }

    let post_line = |req_id: &str, tool: &str, path: &str| {
        json!({
            "type": "control_request",
            "request_id": req_id,
            "request": {
                "subtype": "hook_callback",
                "callback_id": "post",
                "input": {
                    "session_id": "fd086173-9a5f-4c0b-b29a-86d0e4d86737",
                    "cwd": "/tmp/p",
                    "hook_event_name": "PostToolUse",
                    "tool_name": tool,
                    "tool_input": {"file_path": path, "content": "x"},
                    "tool_use_id": "toolu_adc536ae273947d1aab0"
                },
                "tool_use_id": "toolu_adc536ae273947d1aab0"
            }
        })
    };

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(None, no_links, bad_project, no_workflows);

    // Write of vendetta.toml returns PostToolUse additionalContext with the error.
    keeper.heard(&post_line("p1", "Write", "/tmp/p/vendetta.toml"));
    drain_hooks(&mut keeper);
    let reply = keeper.desk.out.pop().unwrap();
    let out = &reply["response"]["response"]["hookSpecificOutput"];
    assert_eq!(out["hookEventName"], "PostToolUse");
    let ctx = out["additionalContext"].as_str().unwrap();
    assert!(
        ctx.contains("/tmp/p/vendetta.toml does not check: unknown field `foo`"),
        "{ctx}"
    );

    // Non-vendetta.toml files stay silent.
    keeper.heard(&post_line("p2", "Edit", "/tmp/p/Cargo.toml"));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // Valid or failed check stays silent.
    keeper.hooks = hooks::Hooks::with_checks(None, no_links, ok_project, no_workflows);
    keeper.heard(&post_line("p3", "Edit", "/tmp/p/vendetta.toml"));
    drain_hooks(&mut keeper);
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // Unknown callback_id answers {} without error.
    keeper.heard(&json!({
        "type": "control_request",
        "request_id": "u1",
        "request": {"subtype": "hook_callback", "callback_id": "unknown", "input": {}}
    }));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );
}

#[test]
fn hung_worker_does_not_block_keeper_and_cancel_drops_it() {
    use std::sync::{Mutex, OnceLock};
    static GATE: OnceLock<Mutex<Option<std::sync::mpsc::Receiver<()>>>> = OnceLock::new();

    fn blocking_links(_reply: &str) -> Vec<(String, String)> {
        let rx = GATE
            .get()
            .and_then(|g| g.lock().unwrap().take())
            .expect("gate");
        let _ = rx.recv();
        Vec::new()
    }
    fn no_project(_path: &str) -> Option<String> {
        None
    }
    fn no_workflows(_key: &str) -> Option<String> {
        None
    }

    let (tx1, rx1) = std::sync::mpsc::channel();
    *GATE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(rx1);

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(None, blocking_links, no_project, no_workflows);

    // Start a Stop check that hangs waiting on the worker.
    keeper.heard(&json!({
        "type": "control_request",
        "request_id": "hung-1",
        "request": {
            "subtype": "hook_callback",
            "callback_id": "stop",
            "input": {
                "hook_event_name": "Stop",
                "stop_hook_active": false,
                "prompt_id": "p-hung-1",
                "last_assistant_message": "See vendetta://conversation/00."
            }
        }
    }));
    // The keeper loop returned immediately; rests() is false while the check is open.
    assert!(!keeper.hooks.rests());
    assert!(keeper.desk.out.is_empty());

    // Other lines/state updates still flow while the check is open.
    runs(&mut keeper, "running");
    assert_eq!(state(&keeper), State::Running);

    // control_cancel_request drops the in-flight check; late thread completion sends nothing.
    keeper.heard(&json!({"type": "control_cancel_request", "request_id": "hung-1"}));
    assert!(keeper.hooks.rests());
    let _ = tx1.send(());
    hook_ended(&mut keeper);
    assert!(keeper.desk.out.is_empty());

    // A second check that times out (returns empty) answers {} once done.
    let (tx2, rx2) = std::sync::mpsc::channel();
    *GATE.get().unwrap().lock().unwrap() = Some(rx2);
    keeper.heard(&json!({
        "type": "control_request",
        "request_id": "hung-2",
        "request": {
            "subtype": "hook_callback",
            "callback_id": "stop",
            "input": {
                "hook_event_name": "Stop",
                "stop_hook_active": false,
                "prompt_id": "p-hung-2",
                "last_assistant_message": "See vendetta://conversation/00."
            }
        }
    }));
    assert!(!keeper.hooks.rests());
    let _ = tx2.send(());
    drain_hooks(&mut keeper);
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["request_id"], "hung-2");
    assert_eq!(reply["response"]["response"], json!({}));
}

#[test]
fn split_pieces_cuts_at_line_ends_and_truncates_after_eight_pieces() {
    // 20,000 chars of lines fit in 3 pieces, each <= 9,000 chars, cut at line ends.
    let line = "rule line 0123456789\n";
    let body = line.repeat(1000); // 21,000 chars
    let pieces = hooks::split_pieces(&body);
    assert_eq!(pieces.len(), 3);
    for (i, piece) in pieces.iter().enumerate() {
        assert!(piece.chars().count() <= 9_000, "piece {i} too long");
        if i + 1 < pieces.len() {
            assert!(piece.ends_with('\n'), "piece {i} did not cut at line end");
        }
    }
    let joined: String = pieces.concat();
    assert!(joined.contains("replacing any earlier ones"));
    assert!(joined.ends_with(&body));

    // Over 8 * 9,000 chars: truncated on the 8th piece with `vendetta workflow mine`.
    let huge = "a".repeat(80_000);
    let pieces = hooks::split_pieces(&huge);
    assert_eq!(pieces.len(), 8);
    for piece in &pieces {
        assert!(piece.chars().count() <= 9_000);
    }
    assert!(
        pieces[7].contains("vendetta workflow mine"),
        "8th piece: {}",
        &pieces[7][pieces[7].len().saturating_sub(100)..]
    );
}

#[test]
fn user_prompt_submit_updates_workflows_once_clears_and_reapplies_after_compaction() {
    use std::sync::{Mutex, OnceLock};
    static CURRENT: OnceLock<Mutex<Option<String>>> = OnceLock::new();

    fn no_links(_reply: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn no_project(_path: &str) -> Option<String> {
        None
    }
    fn fetch(_key: &str) -> Option<String> {
        CURRENT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap()
            .clone()
    }
    let set_wf = |val: Option<&str>| {
        *CURRENT.get_or_init(|| Mutex::new(None)).lock().unwrap() = val.map(str::to_owned);
    };

    let fire_prompt = |keeper: &mut Keeper, prompt_id: &str| -> Vec<Option<String>> {
        for slot in 0..8 {
            keeper.heard(&json!({
                "type": "control_request",
                "request_id": format!("{prompt_id}-u{slot}"),
                "request": {
                    "subtype": "hook_callback",
                    "callback_id": format!("u{slot}"),
                    "input": {
                        "hook_event_name": "UserPromptSubmit",
                        "prompt_id": prompt_id,
                    }
                }
            }));
        }
        drain_hooks(keeper);
        let mut out = vec![None; 8];
        for msg in keeper.desk.out.drain(..) {
            // What the keeper itself asks, as the context's use after a compaction, is no answer.
            let Some(req_id) = msg["response"]["request_id"].as_str() else {
                continue;
            };
            let slot: usize = req_id.rsplit_once("-u").unwrap().1.parse().unwrap();
            out[slot] = msg["response"]["response"]["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .map(str::to_owned);
        }
        out
    };

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(Some("INITIAL WF"), no_links, no_project, fetch);

    // 1. Unchanged text sends nothing.
    set_wf(Some("INITIAL WF"));
    assert!(fire_prompt(&mut keeper, "p1").iter().all(Option::is_none));

    // 2. Worker unavailable sends nothing and retries on the next prompt.
    set_wf(None);
    assert!(fire_prompt(&mut keeper, "p2").iter().all(Option::is_none));

    // 3. Changed text (multi-piece > 9,000 chars) arrives whole across u0..u7, though the prompt
    // before was taken back while it was asked for.
    let updated = format!("UPDATED ROLE\n{}", "line of instructions\n".repeat(600));
    set_wf(Some(&updated));
    for slot in 0..8 {
        keeper.heard(&json!({
            "type": "control_request",
            "request_id": format!("p2b-u{slot}"),
            "request": {
                "subtype": "hook_callback",
                "callback_id": format!("u{slot}"),
                "input": {"hook_event_name": "UserPromptSubmit", "prompt_id": "p2b"}
            }
        }));
    }
    for slot in 0..8 {
        keeper.heard(
            &json!({"type": "control_cancel_request", "request_id": format!("p2b-u{slot}")}),
        );
    }
    hook_ended(&mut keeper);
    assert!(keeper.desk.out.is_empty());
    let pieces = fire_prompt(&mut keeper, "p3");
    let joined: String = pieces.into_iter().flatten().collect();
    assert!(joined.contains("UPDATED ROLE"), "{joined}");
    assert!(joined.ends_with(updated.trim()));

    // 4. Same text on next prompt is not sent again.
    assert!(fire_prompt(&mut keeper, "p4").iter().all(Option::is_none));

    // 5. No workflow words ever appear in noted().
    let noted_str = keeper.noted().to_string();
    assert!(!noted_str.contains("UPDATED ROLE"), "{noted_str}");
    assert!(!noted_str.contains("INITIAL WF"), "{noted_str}");

    // 6. After compact_boundary (and across keeper restart), prompt-delivered text is sent again.
    keeper.heard(&json!({"type": "system", "subtype": "compact_boundary"}));
    let (mut restarted, _folder2) = next(&keeper, Default::default(), "idle", json!([]));
    restarted.hooks = hooks::Hooks::with_checks(None, no_links, no_project, fetch);
    restarted
        .hooks
        .restore(&mut restarted.desk, &keeper.noted()["hooks"]);
    let pieces = fire_prompt(&mut restarted, "p5");
    let joined: String = pieces.into_iter().flatten().collect();
    assert!(joined.contains("UPDATED ROLE"), "{joined}");
    // Not sent a second time after reapplication.
    assert!(
        fire_prompt(&mut restarted, "p6")
            .iter()
            .all(Option::is_none)
    );

    // 7. Empty text after a former one sends the cleared notice once.
    set_wf(Some(""));
    let pieces = fire_prompt(&mut restarted, "p7");
    let joined: String = pieces.into_iter().flatten().collect();
    assert!(joined.contains("no longer apply"), "{joined}");
    assert!(
        fire_prompt(&mut restarted, "p8")
            .iter()
            .all(Option::is_none)
    );

    // 8. After compaction, a cleared system-prompt workflow sends the cleared notice again.
    restarted.heard(&json!({"type": "system", "subtype": "compact_boundary"}));
    let pieces = fire_prompt(&mut restarted, "p9");
    let joined: String = pieces.into_iter().flatten().collect();
    assert!(joined.contains("no longer apply"), "{joined}");
    assert!(
        fire_prompt(&mut restarted, "p10")
            .iter()
            .all(Option::is_none)
    );
}

#[test]
fn partial_or_cancelled_workflow_batch_never_commits_and_panics_reply_empty() {
    use std::sync::{Mutex, OnceLock};
    static BIG: OnceLock<String> = OnceLock::new();
    static GATE: OnceLock<Mutex<Option<std::sync::mpsc::Receiver<()>>>> = OnceLock::new();

    fn no_links(_reply: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn no_project(_path: &str) -> Option<String> {
        None
    }
    fn fetch_big(_key: &str) -> Option<String> {
        if let Some(rx) = GATE.get_or_init(|| Mutex::new(None)).lock().unwrap().take() {
            let _ = rx.recv();
        }
        Some(BIG.get().unwrap().clone())
    }
    fn panic_links(_reply: &str) -> Vec<(String, String)> {
        panic!("links check panicked");
    }
    fn panic_project(_path: &str) -> Option<String> {
        panic!("project check panicked");
    }
    fn panic_workflows(_key: &str) -> Option<String> {
        panic!("workflows check panicked");
    }

    let big = format!("TWO_PIECE_WF\n{}", "rule line 0123456789\n".repeat(500));
    let _ = BIG.set(big);

    let prompt_req = |prompt_id: &str, slot: usize| {
        json!({
            "type": "control_request",
            "request_id": format!("{prompt_id}-u{slot}"),
            "request": {
                "subtype": "hook_callback",
                "callback_id": format!("u{slot}"),
                "input": {"hook_event_name": "UserPromptSubmit", "prompt_id": prompt_id}
            }
        })
    };

    // 1. Old batch's waiting callback gets `{}` when a new batch starts.
    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(None, no_links, no_project, fetch_big);
    let (tx, rx) = std::sync::mpsc::channel();
    *GATE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(rx);
    keeper.heard(&prompt_req("old", 0));
    assert!(!keeper.hooks.rests());
    keeper.heard(&prompt_req("new", 0));
    let old_reply = keeper.desk.out.remove(0);
    assert_eq!(old_reply["response"]["request_id"], "old-u0");
    assert_eq!(old_reply["response"]["response"], json!({}));
    let _ = tx.send(());
    hook_answered(&mut keeper, "new-u0");
    // `new` delivered piece 0 only; slot 1 is still open so rests() is false.
    assert!(!keeper.hooks.rests());
    // Closing the turn with `result` drops the partial batch without committing.
    keeper.heard(&json!({"type": "result", "subtype": "success", "num_turns": 1}));
    assert!(keeper.hooks.rests());
    keeper.desk.out.clear();

    // 2. Cancelling piece-carrying slot 0 while slot 1 waits aborts the batch without committing.
    let (tx, rx) = std::sync::mpsc::channel();
    *GATE.get().unwrap().lock().unwrap() = Some(rx);
    keeper.heard(&prompt_req("c1", 0));
    keeper.heard(&prompt_req("c1", 1));
    keeper.heard(&json!({"type": "control_cancel_request", "request_id": "c1-u0"}));
    let _ = tx.send(());
    hook_answered(&mut keeper, "c1-u1");
    assert!(keeper.hooks.rests());
    let [c1_u1] = &keeper.desk.out[..] else {
        panic!("expected empty reply for c1-u1: {:?}", keeper.desk.out);
    };
    assert_eq!(c1_u1["response"]["request_id"], "c1-u1");
    assert_eq!(c1_u1["response"]["response"], json!({}));
    keeper.desk.out.clear();

    // 3. Next prompt delivers both pieces; once slot 1 is answered, rests() is true and it commits.
    keeper.heard(&prompt_req("full", 0));
    hook_answered(&mut keeper, "full-u0");
    assert!(!keeper.hooks.rests());
    keeper.heard(&prompt_req("full", 1));
    assert!(keeper.hooks.rests());
    let joined: String = keeper
        .desk
        .out
        .drain(..)
        .filter_map(|m| {
            m["response"]["response"]["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert!(joined.contains("TWO_PIECE_WF"), "{joined}");
    // Committed: next prompt sends nothing.
    keeper.heard(&prompt_req("after", 0));
    hook_answered(&mut keeper, "after-u0");
    assert!(keeper.hooks.rests());
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // 4. Panicking check threads answer `{}` and leave rests() true.
    keeper.hooks = hooks::Hooks::with_checks(None, panic_links, panic_project, panic_workflows);
    keeper.heard(&json!({
        "type": "control_request",
        "request_id": "panic-stop",
        "request": {
            "subtype": "hook_callback",
            "callback_id": "stop",
            "input": {
                "hook_event_name": "Stop",
                "stop_hook_active": false,
                "prompt_id": "p-panic",
                "last_assistant_message": "See vendetta://conversation/00."
            }
        }
    }));
    hook_answered(&mut keeper, "panic-stop");
    assert!(keeper.hooks.rests());
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    keeper.heard(&json!({
        "type": "control_request",
        "request_id": "panic-post",
        "request": {
            "subtype": "hook_callback",
            "callback_id": "post",
            "input": {
                "hook_event_name": "PostToolUse",
                "tool_name": "Write",
                "tool_input": {"file_path": "/tmp/p/vendetta.toml"}
            }
        }
    }));
    hook_answered(&mut keeper, "panic-post");
    assert!(keeper.hooks.rests());
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    keeper.heard(&prompt_req("panic-prompt", 0));
    hook_answered(&mut keeper, "panic-prompt-u0");
    assert!(keeper.hooks.rests());
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );
}

#[test]
fn initial_name_renames_new_session_and_sets_record_title_until_changed() {
    // Launch::read captures --name for a new conversation, not a resumed one.
    let launch = |words: &[&str]| {
        read_launch::<Keeper>(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>()).unwrap()
    };
    let fresh = launch(&["claude", "--name", "HeadlessSub"]);
    assert!(!fresh.resumed);
    let id = fresh.session.as_bytes();
    assert!(id[14] == b'4' && b"89ab".contains(&id[19]), "a UUID v4");
    assert_eq!(fresh.name.as_deref(), Some("HeadlessSub"));
    let resumed = launch(&["claude", "--resume", UUID, "--name", "Ignored"]);
    assert!(resumed.resumed);
    assert_eq!(resumed.name, None);

    // Keeper sends rename_session right after initialize and sets snapshot.title.
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(
        host,
        Default::default(),
        Some(""),
        Some("HeadlessSub".into()),
    )
    .unwrap();
    let id = keeper.desk.out[0]["request_id"].clone();
    keeper.desk.out.clear();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": id,
            "response": {"claude_code_version": "2.1.358", "commands": []}
        }
    }));
    // The settings and the use it asks for as well come after.
    let [rename, ..] = &keeper.desk.out[..] else {
        panic!(
            "expected rename_session after initialize: {:?}",
            keeper.desk.out
        );
    };
    assert_eq!(
        rename["request"],
        json!({"subtype": "rename_session", "title": "HeadlessSub"})
    );
    assert_eq!(snapshot(&keeper).title, Some(Some("HeadlessSub".into())));

    // session_title_changed updates snapshot.title, and an empty title clears it.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"session_title_changed","title":"Renamed By User"}"#,
    );
    assert_eq!(
        snapshot(&keeper).title,
        Some(Some("Renamed By User".into()))
    );
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"session_title_changed","title":""}"#,
    );
    let recorded = |keeper: &mut Keeper| {
        keeper.desk.host.healthy = Some(Instant::now());
        keeper.desk.host.persist().unwrap();
        let record = native::NativeRecord::read(&folder.path().join("record.json"));
        record.unwrap().hook.title
    };
    // Cleared, it stays so; a snapshot that says nothing of it, as the Mod's, leaves it.
    assert_eq!(recorded(&mut keeper), None);
    keeper.desk.snapshot().title = Some(Some("Named".into()));
    assert_eq!(recorded(&mut keeper).as_deref(), Some("Named"));
    keeper.desk.snapshot().title = None;
    assert_eq!(recorded(&mut keeper).as_deref(), Some("Named"));
    keeper.desk.snapshot().title = Some(None);
    assert_eq!(recorded(&mut keeper), None);
}

/// Sends a `live` read request on `keeper`'s socket interface; returns the reader's end.
fn reads_live(
    keeper: &mut Keeper,
    after: Option<&str>,
    wait_ms: u64,
) -> std::io::BufReader<UnixStream> {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut asked = json!({
        "v": 1,
        "identity": keeper.desk.host.identity,
        "op": "live",
        "wait_ms": wait_ms,
    });
    if let Some(after) = after {
        asked["after"] = json!(after);
    }
    (&ours).write_all(format!("{asked}\n").as_bytes()).unwrap();
    keeper.desk.host.external(theirs).unwrap();
    std::io::BufReader::new(ours)
}

fn told_live(mut reader: std::io::BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

fn stream_message_start(msg_id: &str, parent: Value) -> Value {
    json!({
        "type": "stream_event",
        "event": {
            "type": "message_start",
            "message": {
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "model": "claude-sonnet-4-5",
                "stop_sequence": null,
                "usage": {"input_tokens": 1000, "output_tokens": 10},
                "content": [],
                "stop_reason": null
            }
        },
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "parent_tool_use_id": parent,
        "api_message_id": msg_id
    })
}

fn stream_block_start(msg_id: &str, index: u64, kind: &str, parent: Value) -> Value {
    let block = match kind {
        "text" => json!({"type": "text", "text": ""}),
        "thinking" => json!({"type": "thinking", "thinking": ""}),
        "tool_use" => json!({"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {}}),
        other => json!({"type": other}),
    };
    json!({
        "type": "stream_event",
        "event": {"type": "content_block_start", "index": index, "content_block": block},
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "parent_tool_use_id": parent,
        "api_message_id": msg_id
    })
}

fn stream_text_delta(msg_id: &str, index: u64, text: &str, parent: Value) -> Value {
    json!({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "index": index,
            "delta": {"type": "text_delta", "text": text}
        },
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "parent_tool_use_id": parent,
        "api_message_id": msg_id
    })
}

fn stream_block_stop(msg_id: &str, index: u64, parent: Value) -> Value {
    json!({
        "type": "stream_event",
        "event": {"type": "content_block_stop", "index": index},
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "parent_tool_use_id": parent,
        "api_message_id": msg_id
    })
}

fn assistant_row(msg_id: &str, uuid: &str, text: &str, parent: Value) -> Value {
    json!({
        "type": "assistant",
        "message": {
            "id": msg_id,
            "type": "message",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "stop_sequence": null,
            "usage": {"input_tokens": 1000, "output_tokens": 10},
            "content": [{"type": "text", "text": text}],
            "stop_reason": null
        },
        "parent_tool_use_id": parent,
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "uuid": uuid,
        "timestamp": "2026-12-29T01:37:25.858Z"
    })
}

#[test]
fn live_reply_grows_and_becomes_its_message_log_row() {
    use vendetta_harness::wire::{LogRead, LogSaid, SessionRef, row_source};

    let (mut keeper, folder) = keeper();
    // Inspect reports live: true for a headless keeper.
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let inspect = json!({"v": 1, "identity": keeper.desk.host.identity, "op": "inspect"});
    (&ours)
        .write_all(format!("{inspect}\n").as_bytes())
        .unwrap();
    keeper.desk.host.external(theirs).unwrap();
    assert_eq!(told_live(std::io::BufReader::new(ours))["live"], true);

    let first = reads_live(&mut keeper, None, 10_000);
    keeper.heard(&stream_message_start("msg_stand_in_1", Value::Null));
    keeper.heard(&stream_block_start(
        "msg_stand_in_1",
        0,
        "text",
        Value::Null,
    ));
    keeper.heard(&stream_text_delta("msg_stand_in_1", 0, "Hel", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(first);
    assert_eq!(
        (&answer["ok"], &answer["supported"]),
        (&json!(true), &json!(true))
    );
    let block_id = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
    assert_eq!(answer["blocks"][0]["at"], 0);
    assert_eq!(answer["blocks"][0]["text"], "Hel");
    assert!(answer["blocks"][0]["source"].is_null());

    let cursor = answer["cursor"].as_str().unwrap().to_owned();
    let second = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&stream_text_delta("msg_stand_in_1", 0, "lo!", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(second);
    assert_eq!(answer["blocks"][0]["block"], block_id);
    assert_eq!(answer["blocks"][0]["at"], 3);
    assert_eq!(answer["blocks"][0]["text"], "lo!");
    assert!(answer["blocks"][0]["source"].is_null());

    let cursor = answer["cursor"].as_str().unwrap().to_owned();
    let final_read = reads_live(&mut keeper, Some(&cursor), 10_000);
    let row_uuid = "f9207f07-d9e3-496c-88ee-a076fc38d5d8";
    let row = assistant_row("msg_stand_in_1", row_uuid, "Hello!", Value::Null);
    keeper.heard(&row);
    keeper.heard(&stream_block_stop("msg_stand_in_1", 0, Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(final_read);
    let live_source = answer["blocks"][0]["source"].as_str().unwrap().to_owned();
    assert_eq!(live_source, row_source(row_uuid, 0));

    // Show that `source` is the exact row name the message log gives this transcript line.
    let transcript = folder
        .path()
        .join("f1bc30ff-acfd-4994-8c05-43957680a635.jsonl");
    let user_row = json!({
        "type": "user",
        "isSidechain": false,
        "message": {"role": "user", "content": "hi"},
        "sessionId": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "uuid": UUID,
        "timestamp": "2026-12-29T01:37:25.846Z",
        "cwd": folder.path(),
    });
    let mut stored_row = row.clone();
    stored_row["isSidechain"] = json!(false);
    stored_row["sessionId"] = json!("f1bc30ff-acfd-4994-8c05-43957680a635");
    stored_row["cwd"] = json!(folder.path());
    stored_row["message"]["stop_reason"] = json!("end_turn");
    std::fs::write(&transcript, format!("{user_row}\n{stored_row}\n")).unwrap();
    let part = vendetta_harness::Harness::log_part(
        &vendetta_harness::served::Served::new(&vendetta_harness_claude::Claude),
        &LogRead {
            session: SessionRef {
                session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
                hint: Some(transcript),
            },
            offset: 0,
            mark: 0,
        },
    )
    .unwrap()
    .unwrap();
    let log_source = part
        .records
        .iter()
        .find_map(|record| match &record.said {
            LogSaid::Reply { text, .. } if text == "Hello!" => {
                Some(row_source(&record.source, record.part))
            }
            _ => None,
        })
        .expect("assistant reply in message log");
    assert_eq!(live_source, log_source);
}

#[test]
fn live_reply_taken_back_when_made_again() {
    let (mut keeper, _folder) = keeper();
    let first = reads_live(&mut keeper, None, 10_000);
    keeper.heard(&stream_message_start("msg_try_1", Value::Null));
    keeper.heard(&stream_block_start("msg_try_1", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_try_1", 0, "TRY1", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(first);
    let old_block = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
    assert_eq!(answer["blocks"][0]["text"], "TRY1");

    // Request fails before any `assistant` row; Claude starts a new message.
    let cursor = answer["cursor"].as_str().unwrap().to_owned();
    let retry = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&stream_message_start("msg_try_2", Value::Null));
    keeper.heard(&stream_block_start("msg_try_2", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_try_2", 0, "TRY2", Value::Null));
    keeper.heard(&assistant_row(
        "msg_try_2",
        "uuid-try2",
        "TRY2",
        Value::Null,
    ));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(retry);
    let blocks = answer["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 2, "{answer}");
    assert_eq!(blocks[0]["block"], old_block);
    assert_eq!(blocks[0]["gone"], true);
    assert_eq!(blocks[1]["text"], "TRY2");
    assert_eq!(blocks[1]["source"], "uuid-try2/0");
}

#[test]
fn live_reply_taken_back_on_stop_hook_compact_and_new_conversation() {
    let (mut keeper, _folder) = keeper();

    // 1. Stopped (turn ends via `result` with no `assistant` row).
    let read = reads_live(&mut keeper, None, 10_000);
    keeper.heard(&stream_message_start("msg_stop", Value::Null));
    keeper.heard(&stream_block_start("msg_stop", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_stop", 0, "Cut short", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(read);
    let block = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
    let cursor = answer["cursor"].as_str().unwrap().to_owned();

    let next_read = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&json!({
        "type": "result",
        "subtype": "success",
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "result": ""
    }));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(next_read);
    assert_eq!(answer["blocks"][0]["block"], block);
    assert_eq!(answer["blocks"][0]["gone"], true);
    let cursor = answer["cursor"].as_str().unwrap().to_owned();

    // 2. Stop hook sends the reply back (even after it became a row).
    let read = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&stream_message_start("msg_bad", Value::Null));
    keeper.heard(&stream_block_start("msg_bad", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_bad", 0, "Bad link", Value::Null));
    keeper.heard(&assistant_row(
        "msg_bad",
        "uuid-bad",
        "Bad link",
        Value::Null,
    ));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(read);
    let bad_block = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
    assert_eq!(answer["blocks"][0]["source"], "uuid-bad/0");
    let cursor = answer["cursor"].as_str().unwrap().to_owned();

    let sent_back = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&json!({
        "type": "user",
        "isSynthetic": true,
        "hook_feedback": {"event": "Stop"},
        "message": {
            "role": "user",
            "content": [{"type": "text", "text": format!("Stop hook feedback:\n[stop]: {} vendetta://conversation/00", native::LINKS_NOTICE)}]
        }
    }));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(sent_back);
    assert_eq!(answer["blocks"][0]["block"], bad_block);
    assert_eq!(answer["blocks"][0]["gone"], true);
    let cursor = answer["cursor"].as_str().unwrap().to_owned();

    // 3. `/compact`: takes back open text and ignores anything streamed while compacting.
    let read = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&stream_message_start("msg_pre_c", Value::Null));
    keeper.heard(&stream_block_start("msg_pre_c", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_pre_c", 0, "Before", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(read);
    let pre_c = answer["blocks"][0]["block"].as_str().unwrap().to_owned();
    let cursor = answer["cursor"].as_str().unwrap().to_owned();

    let compacted = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&json!({
        "type": "system",
        "subtype": "status",
        "status": "compacting",
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635"
    }));
    keeper.heard(&stream_message_start("msg_during_c", Value::Null));
    keeper.heard(&stream_block_start("msg_during_c", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta(
        "msg_during_c",
        0,
        "Summary",
        Value::Null,
    ));
    keeper.heard(&json!({
        "type": "system",
        "subtype": "compact_boundary",
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635"
    }));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(compacted);
    assert_eq!(answer["blocks"].as_array().unwrap().len(), 1, "{answer}");
    assert_eq!(answer["blocks"][0]["block"], pre_c);
    assert_eq!(answer["blocks"][0]["gone"], true);
    let cursor = answer["cursor"].as_str().unwrap().to_owned();

    // 4. New conversation: waiting reader is refused with `stale_identity`.
    let waiting = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&json!({
        "type": "system",
        "subtype": "init",
        "session_id": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
    }));
    let refused = told_live(waiting);
    assert_eq!(refused["error"], "stale_identity");
    assert_eq!(refused["rejected"], true);
}

#[test]
fn live_reply_ignores_subagent_thinking_and_tool_input() {
    let (mut keeper, _folder) = keeper();
    let read = reads_live(&mut keeper, None, 0);
    let sub = json!("toolu_10d6f20b62b14db4987c");
    // Sub-agent text.
    keeper.heard(&stream_message_start("msg_sub", sub.clone()));
    keeper.heard(&stream_block_start("msg_sub", 0, "text", sub.clone()));
    keeper.heard(&stream_text_delta("msg_sub", 0, "CHILD", sub.clone()));
    keeper.heard(&assistant_row("msg_sub", "uuid-sub", "CHILD", sub));
    // Main conversation thinking + tool_use.
    keeper.heard(&stream_message_start("msg_main", Value::Null));
    keeper.heard(&stream_block_start("msg_main", 0, "thinking", Value::Null));
    keeper.heard(&json!({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "thinking_delta", "thinking": "secret thoughts"}
        },
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "parent_tool_use_id": null,
        "api_message_id": "msg_main"
    }));
    keeper.heard(&stream_block_start("msg_main", 1, "tool_use", Value::Null));
    keeper.heard(&json!({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "index": 1,
            "delta": {"type": "input_json_delta", "partial_json": "{\"command\":\"ls\"}"}
        },
        "session_id": "f1bc30ff-acfd-4994-8c05-43957680a635",
        "parent_tool_use_id": null,
        "api_message_id": "msg_main"
    }));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(read);
    assert_eq!(answer["supported"], true);
    assert_eq!(answer["blocks"], json!([]));
}

#[test]
fn a_new_keeper_in_mid_block_skips_it_and_goes_on_with_the_next() {
    let (mut was, _folder) = keeper();
    let _reader = reads_live(&mut was, None, 10_000);
    was.heard(&stream_message_start("msg_mid", Value::Null));
    was.heard(&stream_block_start("msg_mid", 0, "text", Value::Null));
    was.heard(&stream_text_delta("msg_mid", 0, "first half", Value::Null));
    // Nothing of the text is ever in `noted()`.
    let noted = was.noted();
    assert!(noted["live"].is_null(), "{noted}");
    assert!(!noted.to_string().contains("first half"), "{noted}");

    // New keeper takes over in mid-block 0.
    let (mut keeper, _folder) = next(&was, Default::default(), "running", json!([]));
    let read = reads_live(&mut keeper, None, 10_000);
    // Rest of block 0 arrives -> ignored (no beginning).
    keeper.heard(&stream_text_delta(
        "msg_mid",
        0,
        " second half",
        Value::Null,
    ));
    keeper.heard(&assistant_row(
        "msg_mid",
        "uuid-mid-0",
        "first half second half",
        Value::Null,
    ));
    keeper.heard(&stream_block_stop("msg_mid", 0, Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    // Block 1 starts -> streamed normally.
    keeper.heard(&stream_block_start("msg_mid", 1, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_mid", 1, "Next block", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(read);
    let blocks = answer["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "{answer}");
    assert_eq!(blocks[0]["text"], "Next block");
    assert!(blocks[0]["source"].is_null());

    let cursor = answer["cursor"].as_str().unwrap().to_owned();
    let end_read = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&assistant_row(
        "msg_mid",
        "uuid-mid-1",
        "Next block",
        Value::Null,
    ));
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(end_read);
    assert_eq!(answer["blocks"][0]["source"], "uuid-mid-1/0");
}

#[test]
fn two_text_blocks_in_one_message_become_their_own_rows() {
    let (mut keeper, _folder) = keeper();
    let read0 = reads_live(&mut keeper, None, 10_000);
    keeper.heard(&stream_message_start("msg_two", Value::Null));
    keeper.heard(&stream_block_start("msg_two", 0, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_two", 0, "First ", Value::Null));
    keeper.heard(&stream_text_delta("msg_two", 0, "block", Value::Null));
    keeper.desk.host.serve_reads(Instant::now());
    let answer0 = told_live(read0);
    let block0 = answer0["blocks"][0]["block"].as_str().unwrap().to_owned();
    assert_eq!(answer0["blocks"][0]["text"], "First block");

    let cursor = answer0["cursor"].as_str().unwrap().to_owned();
    let read1 = reads_live(&mut keeper, Some(&cursor), 10_000);
    keeper.heard(&assistant_row(
        "msg_two",
        "uuid-block-0",
        "First block",
        Value::Null,
    ));
    keeper.heard(&stream_block_stop("msg_two", 0, Value::Null));
    keeper.heard(&stream_block_start("msg_two", 1, "text", Value::Null));
    keeper.heard(&stream_text_delta("msg_two", 1, "Second ", Value::Null));
    keeper.heard(&stream_text_delta("msg_two", 1, "block", Value::Null));
    keeper.heard(&assistant_row(
        "msg_two",
        "uuid-block-1",
        "Second block",
        Value::Null,
    ));
    keeper.heard(&stream_block_stop("msg_two", 1, Value::Null));
    keeper.desk.host.serve_reads(Instant::now());

    let answer1 = told_live(read1);
    let blocks = answer1["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 2, "{answer1}");
    assert_eq!(blocks[0]["block"], block0);
    assert_eq!(blocks[0]["source"], "uuid-block-0/0");
    assert_ne!(blocks[1]["block"], block0);
    assert_eq!(blocks[1]["text"], "Second block");
    assert_eq!(blocks[1]["source"], "uuid-block-1/0");
}

#[test]
fn a_hundred_pieces_with_no_reader_keep_nothing_and_write_no_file() {
    use std::os::unix::fs::MetadataExt;

    let (mut keeper, _folder) = keeper();
    keeper.desk.host.persist().unwrap();
    let inode = |path: &std::path::Path| {
        let meta = std::fs::metadata(path).unwrap();
        (meta.dev(), meta.ino())
    };
    let record_before = inode(&keeper.desk.host.hook);
    let noted_before = keeper.noted();

    assert!(!keeper.heard(&stream_message_start("msg_unread", Value::Null)));
    assert!(!keeper.heard(&stream_block_start("msg_unread", 0, "text", Value::Null)));
    for i in 0..100 {
        assert!(
            !keeper.heard(&stream_text_delta(
                "msg_unread",
                0,
                &format!("piece-{i} "),
                Value::Null,
            )),
            "stream_event must not mark keeper dirty"
        );
    }
    assert!(!keeper.heard(&stream_block_stop("msg_unread", 0, Value::Null)));
    // Even if persist were called, it writes no new file, and nothing else is noted.
    keeper.desk.host.persist().unwrap();
    assert_eq!(inode(&keeper.desk.host.hook), record_before);
    assert_eq!(keeper.noted(), noted_before);

    // A reader arriving afterwards sees nothing of the unread reply.
    let read = reads_live(&mut keeper, None, 0);
    keeper.desk.host.serve_reads(Instant::now());
    let answer = told_live(read);
    assert_eq!(answer["supported"], true);
    assert_eq!(answer["blocks"], json!([]));
}

/// The keeper before this one ended before it heard that Claude has the message.
#[test]
fn a_message_claude_took_from_an_earlier_keeper_is_not_given_again() {
    let replay = json!({"type": "user", "uuid": UUID, "isReplay": true,
        "message": {"role": "user", "content": "hello"}});
    let lost = || {
        let (mut was, folder) = keeper();
        runs(&mut was, "running");
        let _worker = submit(&mut was, "hello");
        let (keeper, _folder) = next(&was, Default::default(), "running", json!([]));
        drop(folder);
        keeper
    };
    let started = json!({"type": "command_lifecycle", "command_uuid": UUID, "state": "started"});
    for lines in [vec![&started, &replay], vec![&started], vec![&replay]] {
        let mut keeper = lost();
        for line in &lines {
            keeper.heard(line);
        }
        let again = submit(&mut keeper, "hello");
        assert!(answered(again).unwrap().contains("\"read\""));
        assert!(keeper.desk.out.is_empty(), "{lines:?}");
    }
    let mut keeper = lost();
    lifecycle(&mut keeper, "queued");
    let again = submit(&mut keeper, "hello");
    assert!(answered(again).unwrap().contains("waiting") && keeper.desk.out.is_empty());
    // One keeper more, and Claude still said nothing: it is not forgotten.
    let (mut keeper, _folder) = next(&lost(), Default::default(), "running", json!([]));
    keeper.heard(&started);
    let again = submit(&mut keeper, "hello");
    assert!(answered(again).unwrap().contains("\"read\"") && keeper.desk.out.is_empty());
    // One nobody knows.
    let (mut keeper, _folder) = self::keeper();
    keeper.heard(&replay);
    let again = submit(&mut keeper, "hello");
    assert!(answered(again).unwrap().contains("\"read\"") && keeper.desk.out.is_empty());
}

/// A turn began, whose tool still runs.
fn in_a_turn(keeper: &mut Keeper) {
    runs(keeper, "running");
    keeper.heard(&json!({"type": "system", "subtype": "init", "model": "claude-sonnet-5-6"}));
}

/// Claude's answer to the last thing it was asked.
fn answers(keeper: &mut Keeper, subtype: &str, response: Value) {
    let asked = keeper.desk.out.pop().unwrap();
    assert_eq!(asked["request"]["subtype"], subtype);
    keeper.heard(&json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": asked["request_id"], "response": response}}));
}

fn fate(keeper: &Keeper) -> Delivery {
    keeper.desk.host.deliveries.back().unwrap().1
}

#[test]
fn a_message_waits_in_a_turn_and_is_taken_back_only_until_it_is_read() {
    let withdraw = || json!({"op": "withdraw", "prompt": MESSAGE});
    let waits = || {
        let (mut keeper, folder) = keeper();
        in_a_turn(&mut keeper);
        let worker = submit(&mut keeper, "wait");
        lifecycle(&mut keeper, "queued");
        assert!(answered(worker).unwrap().contains("waiting"));
        (keeper, folder)
    };
    let (mut keeper, _folder) = waits();
    let worker = ask(&mut keeper, withdraw());
    assert_eq!(
        keeper.desk.out.last().unwrap()["request"]["message_uuid"],
        UUID
    );
    answers(
        &mut keeper,
        "cancel_async_message",
        json!({"cancelled": true}),
    );
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
    assert_eq!(fate(&keeper), Delivery::Cancelled);
    // Claude took it meanwhile.
    let (mut keeper, _folder) = waits();
    let worker = ask(&mut keeper, withdraw());
    lifecycle(&mut keeper, "started");
    answers(
        &mut keeper,
        "cancel_async_message",
        json!({"cancelled": false}),
    );
    assert!(answered(worker).unwrap().contains("\"rejected\":true"));
    assert_eq!(fate(&keeper), Delivery::Read);
    // Read, it is not asked for.
    keeper.desk.out.clear();
    let worker = ask(&mut keeper, withdraw());
    assert!(answered(worker).unwrap().contains("\"rejected\":true"));
    assert!(keeper.desk.out.is_empty());
    // The keeper went before the answer: the next one asks again.
    let (mut was, _folder) = waits();
    let _worker = ask(&mut was, withdraw());
    for state in ["running", "idle"] {
        let (mut keeper, _folder) = next(&was, Default::default(), state, json!([]));
        assert_eq!(keeper.turns.noted()["messages"][0]["back"], true, "{state}");
        answers(
            &mut keeper,
            "cancel_async_message",
            json!({"cancelled": false}),
        );
        assert_eq!(fate(&keeper), Delivery::Cancelled, "{state}");
    }
}

#[test]
fn send_now_ends_a_turn_only_for_a_message_that_waits_whatever_it_took_before() {
    let now = || json!({"op": "interrupt", "held": true, "prompt": MESSAGE});
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let worker = submit(&mut keeper, "wait");
    lifecycle(&mut keeper, "queued");
    assert!(answered(worker).is_some());
    let worker = ask(&mut keeper, now());
    answers(&mut keeper, "interrupt", json!({"still_queued": [UUID]}));
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
    // The turn took it before it ended: it is over, and does not go on with it.
    let worker = ask(&mut keeper, now());
    answers(&mut keeper, "interrupt", json!({"still_queued": []}));
    assert!(answered(worker).unwrap().contains("read_and_stopped"));
    keeper.desk.out.clear();
    lifecycle(&mut keeper, "started");
    let worker = ask(&mut keeper, now());
    assert!(answered(worker).unwrap().contains("taken"));
    // One that comes after it ends the turn that took it.
    let other = "3".repeat(32);
    let _worker = ask(
        &mut keeper,
        json!({"op": "submit", "id": other, "text": "later"}),
    );
    keeper.desk.out.clear();
    let worker = ask(
        &mut keeper,
        json!({"op": "interrupt", "held": true, "prompt": other}),
    );
    assert_eq!(keeper.desk.out[0]["request"]["subtype"], "interrupt");
    let queued = "33333333-3333-3333-3333-333333333333";
    answers(&mut keeper, "interrupt", json!({"still_queued": [queued]}));
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
}

#[test]
fn a_stop_that_names_its_turn_ends_no_other() {
    let ends = |keeper: &mut Keeper, turn: &str| {
        keeper.desk.out.clear();
        let worker = ask(keeper, json!({"op": "interrupt", "turn": turn}));
        let asked = keeper.desk.out.pop();
        let is_asked = asked.is_some_and(|asked| asked["request"]["subtype"] == "interrupt");
        assert_ne!(
            is_asked,
            answered(worker).is_some_and(|said| said.contains("other_turn"))
        );
        is_asked
    };
    let begins = |keeper: &mut Keeper, id: &str| {
        let _worker = ask(keeper, json!({"op": "submit", "id": id, "text": "words"}));
        let uuid = turns::dashed(id);
        keeper
            .heard(&json!({"type": "command_lifecycle", "command_uuid": uuid, "state": "started"}));
    };
    let other = "3".repeat(32);
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    begins(&mut keeper, MESSAGE);
    // Another runs, and the next keeper knows that too.
    assert!(!ends(&mut keeper, &other) && ends(&mut keeper, MESSAGE));
    let (mut keeper, _folder) = next(&keeper, HashSet::new(), "running", Value::Null);
    assert!(!ends(&mut keeper, &other) && ends(&mut keeper, MESSAGE));
    // It took a second message: it is neither's alone.
    begins(&mut keeper, &other);
    assert!(!ends(&mut keeper, &other) && !ends(&mut keeper, MESSAGE));
    // It is over, and what Claude has waiting may begin at any moment.
    keeper.heard(&json!({"type": "result", "num_turns": 1, "result": ""}));
    let third = "4".repeat(32);
    begins(&mut keeper, &third);
    assert!(!ends(&mut keeper, &other) && ends(&mut keeper, &third));
    keeper.heard(&json!({"type": "result", "num_turns": 1, "result": ""}));
    let _worker = ask(
        &mut keeper,
        json!({"op": "submit", "id": "5".repeat(32), "text": "words"}),
    );
    assert!(!ends(&mut keeper, &third));
}

/// A command that Claude carries out by itself, given at rest, and what it answers.
fn command(keeper: &mut Keeper, text: &str, said: &str) -> String {
    let worker = submit(keeper, text);
    runs(keeper, "running");
    lifecycle(keeper, "queued");
    lifecycle(keeper, "started");
    keeper.heard(&json!({"type": "system", "subtype": "init", "model": "claude-sonnet-5-6"}));
    assert!(keeper.desk.host.pending.is_some(), "its answer is awaited");
    keeper.heard(&json!({"type": "result", "num_turns": 0, "result": said}));
    lifecycle(keeper, "completed");
    runs(keeper, "idle");
    answered(worker).unwrap()
}

#[test]
fn a_command_tells_its_answer_and_a_switch_the_model_and_effort() {
    let list = json!({"type": "system", "subtype": "commands_changed", "commands": [
        {"name": "model", "builtin": true}, {"name": "effort", "builtin": true},
        {"name": "compact", "builtin": true}, {"name": "login", "builtin": true},
        {"name": "bad name"},
        {"name": "fresh", "description": "fresh one (user)", "descriptionEnding": " (user)", "source": "user"}]});
    let runs_on = |keeper: &Keeper| {
        let now = keeper.desk.host.own.effort.as_ref().unwrap().running(None);
        (now.model, now.effort)
    };
    for (text, said, shows) in [
        (
            "/model opus",
            "Set model to `Opus 5.6` for this session only",
            ("Opus 5.6", None),
        ),
        (
            "/effort high",
            "Set effort level to high (this session only): much",
            ("Sonnet 5.6", Some("high")),
        ),
        ("/compact", "", ("Sonnet 5.6", None)),
    ] {
        let (mut keeper, _folder) = keeper();
        keeper.heard(&list);
        let told = command(&mut keeper, text, said);
        assert!(
            told.contains("\"ok\":true") && told.contains(said),
            "{told}"
        );
        let shows = (shows.0.to_owned(), shows.1.map(str::to_owned));
        assert_eq!(runs_on(&keeper), shows, "{text}");
        // The next turn runs on it: nothing is new.
        if shows.0 == "Sonnet 5.6" {
            in_a_turn(&mut keeper);
            assert_eq!(runs_on(&keeper), shows, "{text}");
        }
    }
    let (mut keeper, _folder) = keeper();
    keeper.heard(&list);
    let listed = keeper.desk.host.commands.as_ref().unwrap();
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[4].description, "fresh one");
    // What changes nothing is refused, in Claude's words, and leaves the model that took.
    for (text, said, ok) in [
        (
            "/model opus",
            "Set model to `Opus 5.6` for this session only",
            true,
        ),
        ("/model nonsuch", "Model 'nonsuch' not found", false),
        ("/effort silly", "Unknown option: silly", false),
        (
            "/effort ultracode",
            "Ultracode on (this session only)",
            true,
        ),
        ("/effort", "Usage: /effort <low|high>", true),
    ] {
        let told = command(&mut keeper, text, said);
        assert_eq!(told.contains("\"rejected\":true"), !ok, "{told}");
        assert!(told.contains(said), "{told}");
        let switch = keeper.desk.host.snapshot.as_ref().unwrap().switch.clone();
        let switch = switch.unwrap();
        assert!(!switch.running && switch.took.as_deref() == Some("opus"));
        keeper.turns = turns::Turns::default();
        keeper.heard(&list);
    }
    let said = command(
        &mut keeper,
        "/login",
        "/login isn't available in this environment.",
    );
    assert!(
        said.contains("\"rejected\":true") && said.contains("isn't available"),
        "{said}"
    );
}

#[test]
fn a_command_waits_for_its_turn_and_compacting_is_shown() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let worker = submit(&mut keeper, "/compact");
    lifecycle(&mut keeper, "queued");
    assert!(answered(worker).unwrap().contains("waiting"));
    let compacts = |keeper: &Keeper| keeper.desk.host.snapshot.as_ref().unwrap().compacting;
    let status = |keeper: &mut Keeper, now: Value| {
        keeper.heard(&json!({"type": "system", "subtype": "status", "status": now}))
    };
    lifecycle(&mut keeper, "started");
    assert_eq!(fate(&keeper), Delivery::Read);
    status(&mut keeper, json!("compacting"));
    assert!(compacts(&keeper));
    status(&mut keeper, Value::Null);
    assert!(!compacts(&keeper));
}

#[test]
fn a_message_claude_has_is_never_told_as_uncertain() {
    let (mut keeper, _folder) = keeper();
    let worker = submit(&mut keeper, "hello");
    assert!(!keeper.turns.overdue(&mut keeper.desk), "Claude never said");
    lifecycle(&mut keeper, "queued");
    assert!(keeper.turns.overdue(&mut keeper.desk));
    assert!(answered(worker).unwrap().contains("waiting"));
}

#[test]
fn a_conversation_is_named_once_from_what_its_owner_asked() {
    let give = |keeper: &mut Keeper, id: &str, naming: Value| {
        let _worker = ask(
            keeper,
            json!({"op": "submit", "id": id.repeat(32), "text": "Fix it. Now!", "naming": naming}),
        );
        let asks = |line: &Value| line["request"]["subtype"] == "generate_session_title";
        let at = keeper.desk.out.iter().position(asks);
        at.map(|at| keeper.desk.out.remove(at))
    };
    let (mut keeper, _folder) = self::keeper();
    keeper.turns = Default::default();
    // A brief names nobody, and what comes after the first only when it is the owner's request.
    assert!(give(&mut keeper, "1", json!("none")).is_none());
    assert!(give(&mut keeper, "2", Value::Null).is_none());
    let asked = give(&mut keeper, "3", json!({"from": "Mend the shop. Soon."})).unwrap();
    assert_eq!(asked["request"]["description"], "Mend the shop. Soon.");
    assert!(asked["request"]["persist"].is_null());
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": asked["request_id"], "response": {"title": null}}}),
    );
    let named = keeper.desk.out.last().unwrap();
    assert_eq!(
        named["request"],
        json!({"subtype": "rename_session", "title": "Mend the shop."})
    );
    assert!(give(&mut keeper, "4", json!({"from": "Other"})).is_none());

    // When generate_session_title returns a title, rename_session applies it.
    let (mut keeper, _folder) = self::keeper();
    keeper.turns = Default::default();
    let asked = give(&mut keeper, "5", Value::Null).unwrap();
    assert!(asked["request"]["persist"].is_null());
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": asked["request_id"], "response": {"title": "Generated Title"}}}),
    );
    let named = keeper.desk.out.last().unwrap();
    assert_eq!(
        named["request"],
        json!({"subtype": "rename_session", "title": "Generated Title"})
    );
    assert_eq!(
        snapshot(&keeper).title,
        Some(Some("Generated Title".into()))
    );

    // If session_title_changed arrives before the answer, the interim name stays.
    let (mut keeper, _folder) = self::keeper();
    keeper.turns = Default::default();
    let asked = give(&mut keeper, "6", Value::Null).unwrap();
    keeper.desk.out.clear();
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"session_title_changed","title":"Chosen Meanwhile"}"#,
    );
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": asked["request_id"], "response": {"title": "Late Generated"}}}),
    );
    assert!(keeper.desk.out.is_empty());
    assert_eq!(
        snapshot(&keeper).title,
        Some(Some("Chosen Meanwhile".into()))
    );

    // One that has a name keeps it.
    let (mut keeper, _folder) = self::keeper();
    assert!(give(&mut keeper, "1", Value::Null).is_none());
}

#[test]
fn transient_api_errors_auto_continue_up_to_three_times_and_cancel_on_input() {
    let (mut keeper, _folder) = keeper();
    // 1. Overloaded assistant error + error result schedules continuation after 5s.
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "error": "overloaded",
        "message": {"content": []}
    }));
    keeper.heard(&json!({"type": "result", "is_error": true}));
    let due1 = keeper
        .work
        .continue_due()
        .expect("first continuation scheduled");
    assert!(snapshot(&keeper).goes_on);
    assert!(!keeper.work.rests());

    // Before due, nothing is sent.
    assert!(!keeper.tick(due1 - Duration::from_secs(1)));
    assert!(keeper.desk.out.iter().all(|m| m["type"] != "user"));

    // At due, CONTINUE is sent over Claude's stdin pipe.
    assert!(keeper.tick(due1));
    let sent = keeper
        .desk
        .out
        .iter()
        .find(|m| m["type"] == "user")
        .expect("continuation user prompt sent");
    assert_eq!(sent["message"]["content"], vendetta_keeper::again::CONTINUE);
    assert!(keeper.work.continue_due().is_none());

    // 2. 503 status on result without assistant error also schedules (2nd & 3rd attempts).
    keeper.desk.out.clear();
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 503}));
    let due2 = keeper
        .work
        .continue_due()
        .expect("second continuation scheduled");
    assert!(keeper.tick(due2));
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 500}));
    let due3 = keeper
        .work
        .continue_due()
        .expect("third continuation scheduled");
    assert!(keeper.tick(due3));

    // 4th consecutive transient error stops trying.
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 529}));
    assert!(keeper.work.continue_due().is_none());

    // 3. A successful turn resets attempts, and owner submit cancels a pending continuation.
    keeper.heard(&json!({"type": "result", "is_error": false}));
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 502}));
    assert!(keeper.work.continue_due().is_some());
    keeper.asked(&json!({"op": "submit", "id": "a".repeat(32), "text": "hello"}));
    assert!(keeper.work.continue_due().is_none());

    // 4. 401 and 429 never auto-continue.
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 401}));
    assert!(keeper.work.continue_due().is_none());
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 429}));
    assert!(keeper.work.continue_due().is_none());
}

#[test]
fn continuation_backoff_reads_running_stop_cancels_and_exhaustion_writes_agent_error() {
    let (mut keeper, folder) = keeper();
    let record = |keeper: &mut Keeper| -> vendetta_harness::status::HookRecord {
        keeper.desk.host.healthy = Some(Instant::now());
        keeper.desk.host.persist().unwrap();
        let bytes = std::fs::read(folder.path().join("record.json")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };

    // During backoff, Claude is idle underneath, but the keeper reports Running so
    // the chat stays Working, Stop is shown, and no "finished" alert fires.
    runs(&mut keeper, "running");
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "error": "overloaded",
        "message": {"content": []}
    }));
    keeper.heard(&json!({"type": "result", "is_error": true}));
    runs(&mut keeper, "idle");
    assert!(!keeper.desk.running);
    assert!(keeper.work.continue_due().is_some());
    assert_eq!(state(&keeper), State::Running);
    assert!(snapshot(&keeper).goes_on);
    let during_backoff = record(&mut keeper);
    assert_eq!(during_backoff.state, State::Running);
    assert_eq!(during_backoff.detail, "claude-native-running");

    // Clicking Stop while waiting cancels the retry and settles Accepted directly,
    // without sending `interrupt` to an already-idle Claude.
    keeper.desk.out.clear();
    let worker = ask(&mut keeper, json!({"op": "interrupt"}));
    let reply = answered(worker).expect("interrupt settled immediately");
    assert!(reply.contains("\"ok\":true"), "unexpected reply: {reply}");
    assert!(
        keeper
            .desk
            .out
            .iter()
            .all(|m| m["request"]["subtype"] != "interrupt"),
        "must not send interrupt to idle Claude"
    );
    assert!(keeper.work.continue_due().is_none());
    assert!(!snapshot(&keeper).goes_on);
    assert_eq!(state(&keeper), State::Idle);

    // Exhausting all 3 retries emits Idle with "Agent error" so alerts report error, not finished.
    for _ in 0..3 {
        runs(&mut keeper, "running");
        keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 503}));
        runs(&mut keeper, "idle");
        let due = keeper.work.continue_due().expect("retry scheduled");
        assert_eq!(state(&keeper), State::Running);
        assert!(keeper.tick(due));
    }
    runs(&mut keeper, "running");
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 529}));
    runs(&mut keeper, "idle");
    assert!(keeper.work.continue_due().is_none());
    assert!(!snapshot(&keeper).goes_on);
    assert_eq!(state(&keeper), State::Idle);
    let exhausted = record(&mut keeper);
    assert_eq!(exhausted.state, State::Idle);
    assert_eq!(exhausted.detail, "Agent error");

    // The next running turn clears the error detail.
    runs(&mut keeper, "running");
    let resumed = record(&mut keeper);
    assert_eq!(resumed.state, State::Running);
    assert_eq!(resumed.detail, "claude-native-running");

    // An owner-stopped turn ends with subtype `error_during_execution` and `is_error: true`
    // (no failed API request): it must NOT emit "Agent error".
    keeper.heard(&json!({
        "type": "result",
        "subtype": "error_during_execution",
        "is_error": true
    }));
    runs(&mut keeper, "idle");
    let stopped = record(&mut keeper);
    assert_eq!(stopped.state, State::Idle);
    assert_eq!(stopped.detail, "claude-native-idle");

    // A non-transient failed API request (`isApiErrorMessage: true`) DOES emit "Agent error".
    runs(&mut keeper, "running");
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "isApiErrorMessage": true,
        "error": "billing_error",
        "message": {"content": []}
    }));
    keeper.heard(&json!({
        "type": "result",
        "subtype": "error_during_execution",
        "is_error": true
    }));
    runs(&mut keeper, "idle");
    let api_failed = record(&mut keeper);
    assert_eq!(api_failed.state, State::Idle);
    assert_eq!(api_failed.detail, "Agent error");
}

#[test]
fn continuation_skips_auth_limit_compaction_and_unacknowledged_prompts_and_settles_goes_on() {
    let (mut keeper, _folder) = keeper();

    // 1. A turn that saw a transient error before an auth failure or rate limit must not continue
    // even when `result` carries no 401/429 api_error_status.
    runs(&mut keeper, "running");
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "error": "overloaded",
        "message": {"content": []}
    }));
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "error": "authentication_failed",
        "message": {"content": []}
    }));
    keeper.heard(&json!({"type": "result", "is_error": true}));
    runs(&mut keeper, "idle");
    assert!(keeper.work.continue_due().is_none());
    assert!(!snapshot(&keeper).goes_on);

    // Same for rate_limit_event rejected after an earlier transient error.
    runs(&mut keeper, "running");
    keeper.heard(&json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "error": "server_error",
        "message": {"content": []}
    }));
    keeper.heard(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {"status": "rejected", "rateLimitType": "five_hour"}
    }));
    keeper.heard(&json!({"type": "result", "is_error": true}));
    runs(&mut keeper, "idle");
    assert!(keeper.work.continue_due().is_none());
    assert!(!snapshot(&keeper).goes_on);

    // 2. Expiring during compaction sends no CONTINUE and settles goes_on back to false.
    runs(&mut keeper, "running");
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 503}));
    runs(&mut keeper, "idle");
    let due = keeper.work.continue_due().expect("retry scheduled");
    keeper.desk.snapshot().compacting = true;
    keeper.desk.out.clear();
    assert!(keeper.tick(due));
    assert!(keeper.desk.out.iter().all(|m| m["type"] != "user"));
    assert!(!snapshot(&keeper).goes_on);
    assert_eq!(state(&keeper), State::Idle);
    keeper.desk.snapshot().compacting = false;

    // 3. Expiring beside an unacknowledged owner prompt (still in `unsure`) sends no CONTINUE
    // and settles goes_on back to false.
    runs(&mut keeper, "running");
    let _worker = submit(&mut keeper, "owner follow-up");
    keeper.heard(&json!({"type": "result", "is_error": true, "api_error_status": 503}));
    runs(&mut keeper, "idle");
    let due = keeper.work.continue_due().expect("retry scheduled");
    keeper.desk.out.clear();
    assert!(keeper.tick(due));
    assert!(keeper.desk.out.iter().all(|m| m["type"] != "user"));
    assert!(!snapshot(&keeper).goes_on);
    assert_eq!(state(&keeper), State::Idle);
}

#[test]
fn context_usage_falls_back_to_raw_max_tokens_when_max_tokens_is_zero() {
    let (mut keeper, _folder) = keeper();
    keeper.heard(&json!({"type": "result", "is_error": false}));
    let req = keeper
        .desk
        .out
        .iter()
        .find(|m| m["request"]["subtype"] == "get_context_usage")
        .expect("get_context_usage asked")["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": req,
            "response": {"totalTokens": 1234, "maxTokens": 0, "rawMaxTokens": 200_000}
        }
    }));
    let ctx = snapshot(&keeper)
        .usage
        .as_ref()
        .and_then(|u| u.context.as_ref())
        .expect("context usage set");
    assert_eq!(ctx.used, 1234);
    assert_eq!(ctx.window, Some(200_000));
}

#[test]
fn naming_still_runs_after_a_leading_slash_command_and_parses_short_name_flags() {
    let (mut keeper, _folder) = keeper();
    keeper.turns.named = false;
    // Send /model before the first regular prompt, and complete it.
    let slash_id = "1".repeat(32);
    keeper.asked(&json!({"op": "submit", "id": slash_id, "text": "/model sonnet"}));
    keeper.heard(&json!({"type": "command_lifecycle", "state": "started", "uuid": slash_id}));
    keeper.heard(&json!({"type": "result", "num_turns": 0, "result": "Set model to sonnet"}));
    // Now send the first regular prompt: it should still request generate_session_title.
    keeper.desk.out.clear();
    let msg_id = "2".repeat(32);
    keeper.asked(&json!({"op": "submit", "id": msg_id, "text": "Fix the build"}));
    assert!(
        keeper
            .desk
            .out
            .iter()
            .any(|m| m["request"]["subtype"] == "generate_session_title"),
        "leading slash command must not suppress automatic naming"
    );

    // `-n` and `--name=` are recognized at launch.
    let short = read_launch::<Keeper>(&["claude".into(), "-n".into(), "Short".into()]).unwrap();
    assert_eq!(short.name.as_deref(), Some("Short"));
    let eq = read_launch::<Keeper>(&["claude".into(), "--name=Equals".into()]).unwrap();
    assert_eq!(eq.name.as_deref(), Some("Equals"));
}

#[test]
fn mcp_form_multiple_of_is_relative_to_zero_not_minimum() {
    let request = json!({
        "mode": "form",
        "mcp_server_name": "srv",
        "message": "Pick an even count",
        "requested_schema": {
            "type": "object",
            "properties": {
                "n": {"type": "integer", "minimum": 1, "multipleOf": 2}
            },
            "required": ["n"]
        }
    });
    let card = forms::form(&"a".repeat(32), &request);
    let item_id = card.question().questions[0].id.clone();
    let answer = |value: &str| vendetta_protocol::Answer {
        id: item_id.clone(),
        selected_options: Vec::new(),
        custom_input: Some(value.into()),
        note: None,
    };
    assert!(card.answered(&[answer("2")]).is_some());
    assert!(card.answered(&[answer("3")]).is_none());
}

#[test]
fn unknown_effort_name_marks_effort_unknown_instead_of_default() {
    let effort =
        super::super::wire::HeaderEffort::named("Sonnet 5.6".into(), Some(Some("turbo".into())))
            .expect("valid header effort");
    assert_eq!(effort.running(None).effort, None);
}

#[test]
fn a_turn_claude_ended_after_its_result_is_over_and_any_other_is_not() {
    let result = r#"{"type":"result","subtype":"success","num_turns":1,"result":"Done"}"#;
    let ends = |lines: &dyn Fn(&mut Keeper)| {
        let (mut keeper, _folder) = keeper();
        submit(&mut keeper, "hello");
        runs(&mut keeper, "running");
        lifecycle(&mut keeper, "started");
        in_a_turn(&mut keeper);
        lines(&mut keeper);
        keeper.gone();
        keeper.desk.running
    };
    assert!(ends(&|_| {}), "in the middle of it");
    assert!(!ends(&|keeper| hears(keeper, result)));
    // Claude may say this of a turn it can't go on with, and exit.
    let failed = r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#;
    assert!(ends(&|keeper| hears(keeper, failed)));
    // The next one began at once, with no rest between.
    assert!(ends(&|keeper| {
        hears(keeper, result);
        in_a_turn(keeper);
    }));
    let next = "00000000-0000-0000-0000-000000000002";
    assert!(ends(&|keeper| {
        ask(
            keeper,
            json!({"op": "submit", "id": next.replace('-', ""), "text": "next"}),
        );
        hears(keeper, result);
        keeper
            .heard(&json!({"type": "command_lifecycle", "command_uuid": next, "state": "started"}));
    }));
}
