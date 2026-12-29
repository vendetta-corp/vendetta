//! The keeper told the lines a real Claude wrote (2.1.358), and what it says back.

use super::super::wire::Pending;
use super::*;
use std::io::Read;
use std::os::unix::net::UnixStream;
use vendetta_harness::native::Delivery;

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
    let mut keeper = Keeper::new(host, Default::default(), Some("")).unwrap();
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
    let said = answered(worker).unwrap();
    assert!(said.contains("\"ok\":true"), "{said}");
    let fate = |keeper: &Keeper| keeper.desk.host.deliveries.back().cloned().unwrap().1;
    assert_eq!(fate(&keeper), Delivery::Waiting);
    assert!(keeper.desk.snapshot().goes_on, "it begins at any moment");
    lifecycle(&mut keeper, "started");
    assert!(!keeper.desk.snapshot().goes_on);
    assert_eq!(fate(&keeper), Delivery::Read);
    // Claude may say `queued` again of one it began.
    lifecycle(&mut keeper, "queued");
    assert_eq!(fate(&keeper), Delivery::Read);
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
    for (text, running, why) in [
        ("!ls", false, "`!`"),
        ("/clear", false, "/clear"),
        ("/new", false, "/new"),
        ("/model opus", false, "/model"),
        ("/memory", false, "no /memory"),
        ("/compact", true, "middle of a turn"),
    ] {
        let (mut keeper, _folder) = keeper();
        if running {
            runs(&mut keeper, "running");
        }
        let said = answered(submit(&mut keeper, text)).unwrap();
        assert!(
            said.contains("\"rejected\":true") && said.contains(why),
            "{said}"
        );
        assert!(keeper.desk.out.is_empty(), "{text}");
    }
    let (mut keeper, _folder) = keeper();
    for command in [
        json!({"op": "alone"}),
        json!({"op": "interrupt", "held": true}),
    ] {
        let said = answered(ask(&mut keeper, command)).unwrap();
        assert!(said.contains("without a terminal"), "{said}");
    }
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
        json!({"plan": "# the plan", "planFilePath": "/p/plans/hello.md"})
    );
    hears(&mut keeper, PLAN);
    let words = json!({"op": "approve", "approval_id": id, "allow": false, "words": "Smaller"});
    answered(ask(&mut keeper, words));
    let answer = replied(&mut keeper);
    assert_eq!(answer["behavior"], "deny");
    assert!(answer["message"].as_str().unwrap().ends_with("\n\nSmaller"));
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
    let worker = submit(&mut keeper, "/plan the shop");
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
    lifecycle(&mut keeper, "queued");
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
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
fn one_claude_has_a_conversation() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, said: &str| std::fs::write(folder.path().join(name), said).unwrap();
    write("7.json", r#"{"pid":7,"sessionId":"one"}"#);
    write("8.json", r#"{"pid":8,"sessionId":"two"}"#);
    write("9.json", "half");
    let holder = |session, runs: fn(u32, i64) -> bool| adopt::holder(folder.path(), session, runs);
    assert_eq!(holder("one", |_, _| true), Some(7));
    // A file its Claude left behind holds nothing.
    assert_eq!(holder("one", |_, _| false), None);
    assert_eq!(holder("three", |_, _| true), None);
}

#[test]
fn a_launch_names_its_conversation() {
    let launch = |words: &[&str]| {
        start::Launch::read(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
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
        lifecycle(&mut keeper, "queued");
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
        assert!(bytes <= super::super::MAX_APPROVALS_BYTES + 2, "{bytes}");
        let approve = json!({"op": "approve", "approval_id": first.id, "allow": true});
        ask(&mut keeper, approve);
        left -= 1;
    }
    assert_eq!(left, 0);
}

/// A process with pipes of its own, held as a started Claude is.
fn held(folder: &std::path::Path, seconds: &str) -> Held {
    use std::os::unix::process::CommandExt;
    let claude = std::process::Command::new("sleep")
        .arg(seconds)
        .process_group(0)
        .spawn()
        .unwrap();
    let pipes = Pipes::make(folder, &nonce().unwrap()).unwrap();
    Held::started(claude, pipes)
}

#[test]
fn a_claude_nobody_was_told_of_ends_and_a_known_one_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap().join("keep");
    let pipes = || std::fs::read_dir(&folder).unwrap().count();
    // SAFETY: signal 0 only asks.
    let runs = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    let untold = held(&folder, "60");
    let pid = untold.pid;
    assert_eq!(pipes(), 3);
    drop(untold);
    assert!(!runs(pid) && pipes() == 0);

    let mut known = held(&folder, "60");
    let pid = known.pid;
    known.told = true;
    drop(known);
    assert!(runs(pid) && pipes() == 3);
    // SAFETY: the process this test started, which nothing else reaps.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
        libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), 0);
    }

    let mut ended = held(&folder, "0");
    ended.told = true;
    ended.child.as_mut().unwrap().wait().unwrap();
    drop(ended);
    assert_eq!(
        pipes(),
        6,
        "the worker reads what is noted of both, and clears them away"
    );
}

#[test]
fn a_flood_is_read_in_parts_and_a_line_too_long_is_passed_over() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap().join("keep");
    let mut pipes = Pipes::make(&folder, "flood").unwrap();
    let (_input, mut output) = pipes.ends().unwrap();
    let writes = std::thread::spawn(move || {
        let line = format!("{}\n", json!({"text": "x".repeat(1000)}));
        for _ in 0..4000 {
            output.write_all(line.as_bytes()).unwrap();
        }
        let long = vec![b'x'; 1024 * 1024];
        for _ in 0..65 {
            output.write_all(&long).unwrap();
        }
        output.write_all(b"\n{\"last\":true}\n").unwrap();
        output
    });
    let (mut lines, mut last) = (0, false);
    while !last {
        let read = pipes.read().unwrap();
        assert!(read.len() <= 1100, "{} lines at once", read.len());
        last = read.last().is_some_and(|line| line["last"] == true);
        lines += read.len();
        std::thread::yield_now();
    }
    assert_eq!(lines, 4001);
    writes.join().unwrap();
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
    keeper.turns = turns::Turns::new(ids);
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
    keeper.desk.out.clear();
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
    let keeper = Keeper::new(host, Default::default(), Some("Custom workflow rule.")).unwrap();
    let [first] = &keeper.desk.out[..] else {
        panic!("one initialize request")
    };
    let req = &first["request"];
    assert_eq!(req["subtype"], "initialize");
    assert_eq!(req["hooks"]["Stop"][0]["hookCallbackIds"], json!(["stop"]));
    assert_eq!(req["hooks"]["Stop"][0]["timeout"], 10);
    assert_eq!(
        req["hooks"]["PostToolUse"][0]["matcher"],
        "Write|Edit|MultiEdit"
    );
    assert_eq!(req["hooks"]["PostToolUse"][0]["timeout"], 10);
    assert_eq!(
        req["hooks"]["PostToolUse"][0]["hookCallbackIds"],
        json!(["post"])
    );
    let prompt = req["appendSystemPrompt"].as_str().unwrap();
    assert!(prompt.starts_with(native::OWNER_NOTE), "{prompt}");
    assert!(prompt.ends_with("Custom workflow rule."), "{prompt}");

    // A rejoin registers hooks again and does not resend appendSystemPrompt.
    let mut host2 = Host::new(identity, folder.path().join("record2.json"), &[]).unwrap();
    host2.headless = true;
    let rejoined = Keeper::over(host2, Default::default(), &keeper.noted()).unwrap();
    let req2 = &rejoined.desk.out[0]["request"];
    assert_eq!(req2["hooks"]["Stop"][0]["hookCallbackIds"], json!(["stop"]));
    assert!(req2["appendSystemPrompt"].is_null());

    // One source of truth: the Mod's register.js carries the exact same OWNER_NOTE.
    let register_js = include_str!("../../../integrations/hooks/register.js");
    assert!(
        register_js.contains(native::OWNER_NOTE),
        "register.js OWNER_NOTE drifted from vendetta_harness::native::OWNER_NOTE"
    );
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

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(bad_links, no_project);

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
    assert!(
        keeper
            .hooks
            .callback(&mut keeper.desk, "r1", &first["request"])
    );
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["request_id"], "r1");
    assert_eq!(reply["response"]["response"]["decision"], "block");
    let reason = reply["response"]["response"]["reason"].as_str().unwrap();
    assert!(reason.starts_with(native::LINKS_NOTICE), "{reason}");
    assert!(reason.contains("vendetta://conversation/00: not found"));

    // Second Stop in the same turn (stop_hook_active: true) lets the reply through.
    let second = stop_line("r2", true, "p1", "Still vendetta://conversation/00.");
    assert!(
        !keeper
            .hooks
            .callback(&mut keeper.desk, "r2", &second["request"])
    );
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["response"], json!({}));

    // Even across a keeper restart, the same prompt_id is not blocked twice.
    let (mut next_keeper, _folder2) = next(&keeper, Default::default(), "running", json!([]));
    next_keeper.hooks = hooks::Hooks::with_checks(bad_links, no_project);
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
    keeper.hooks = hooks::Hooks::with_checks(no_links, no_project);
    keeper.heard(&stop_line(
        "r6",
        false,
        "p4",
        "See vendetta://conversation/00.",
    ));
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
    keeper.hooks = hooks::Hooks::with_checks(no_links, bad_project);

    // Write of vendetta.toml returns PostToolUse additionalContext with the error.
    keeper.heard(&post_line("p1", "Write", "/tmp/p/vendetta.toml"));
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
    keeper.hooks = hooks::Hooks::with_checks(no_links, ok_project);
    keeper.heard(&post_line("p3", "Edit", "/tmp/p/vendetta.toml"));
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
