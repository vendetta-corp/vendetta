//! The keeper against agy's own lines, with their words replaced.

use super::*;
use serde_json::json;
use std::path::PathBuf;
use tempfile::TempDir;
use vendetta_harness::native::Delivery;
use vendetta_keeper::wire::Identity;

const ID: &str = "8450c25d-669c-4a04-9749-d85544c1b90a";
const FIRST: &str = "00000000000000000000000000000001";
const NEXT: &str = "00000000000000000000000000000002";

/// A keeper with an agy that is only its lines, and the transcript it writes.
struct Talk {
    keeper: Keeper,
    root: TempDir,
}

fn host(root: &TempDir) -> Host<Own> {
    let identity = Identity {
        provider: "agy".into(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: ID.into(),
    };
    let mut host = Host::new(identity, root.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    host
}

fn options(model: &str, effort: &str) -> Value {
    json!([
        {"id": "model", "currentValue": model, "options": [
            {"value": "gemini-4-neon", "name": "Neon"}, {"value": "gemini-4-hydrogen", "name": "Hydrogen"}]},
        {"id": "thought_level", "currentValue": effort, "options": [
            {"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]},
        {"id": "mode", "currentValue": "default", "options": [
            {"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]},
    ])
}

impl Talk {
    /// An open conversation.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut talk = Self {
            keeper: Keeper::new(host(&root), 0),
            root,
        };
        talk.keeper.session = ID.into();
        talk.hello();
        let asked = talk.sent();
        assert_eq!(asked[0]["method"], "session/resume");
        talk.heard(json!({"id": SESSION, "result": {"sessionId": ID,
            "configOptions": options("gemini-4-hydrogen", "low")}}));
        assert!(talk.keeper.opened());
        std::fs::create_dir_all(talk.path().parent().unwrap()).unwrap();
        talk.keeper.tail = Tail::file(talk.path());
        talk
    }

    fn hello(&mut self) {
        assert_eq!(self.sent()[0]["method"], "initialize");
        self.heard(json!({"id": HELLO, "result": {"agentInfo": {"version": "1.6.3"}}}));
    }

    /// The next keeper, with the notes of this one.
    fn taken_over(self) -> Self {
        let noted = self.keeper.noted();
        let words = noted.to_string();
        assert!(!words.contains("secret"), "{words}");
        let mut keeper = Keeper::taken_over(host(&self.root), 0, &noted).unwrap();
        keeper.tail = Tail::file(self.path());
        keeper.tail.at = noted["tail"].as_u64().unwrap();
        let mut talk = Self {
            keeper,
            root: self.root,
        };
        talk.hello();
        talk
    }

    fn path(&self) -> PathBuf {
        crate::transcript(self.root.path(), ID)
    }

    fn row(&self, row: Value) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new();
        let mut file = file.create(true).append(true).open(self.path()).unwrap();
        writeln!(file, "{row}").unwrap();
    }

    fn said(&self, step: u64, text: &str) {
        self.row(json!({"step_index": step, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
            "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>")}));
    }

    fn reply(&self, step: u64, text: &str) {
        self.row(json!({"step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-12-28T09:00:00Z", "content": text}));
    }

    fn heard(&mut self, line: Value) {
        self.keeper.heard(&line);
    }

    fn update(&mut self, update: Value) {
        self.heard(json!({"jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": ID, "update": update}}));
    }

    fn chunk(&mut self, step: u64, text: &str) {
        self.update(json!({"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text}, "messageId": format!("step-{step}")}));
    }

    fn step_ends(&mut self) {
        self.update(json!({"sessionUpdate": "usage_update", "used": 9000, "size": 1_048_576}));
    }

    fn answers(&mut self, id: &str, reason: &str, whole: bool) {
        let mut result = json!({"stopReason": reason});
        if whole {
            result["usage"] = json!({"totalTokens": 1});
        }
        self.heard(json!({"jsonrpc": "2.0", "id": format!("p-{id}"), "result": result}));
    }

    fn submit(&mut self, id: &str, text: &str) {
        self.keeper
            .asked(&json!({"op": "submit", "id": id, "text": text, "session_id": ID}));
    }

    fn sent(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.keeper.desk.out)
    }

    fn state(&mut self) -> State {
        self.keeper.desk.snapshot().state
    }

    fn fate(&self, id: &str) -> Option<Delivery> {
        let noted = self.keeper.turns.noted();
        let fates: Vec<(String, Delivery)> =
            serde_json::from_value(noted["fates"].clone()).unwrap();
        fates
            .into_iter()
            .find(|(known, _)| known == id)
            .map(|(_, fate)| fate)
    }

    /// The methods of what was sent since the last look.
    fn methods(&mut self) -> Vec<String> {
        self.sent()
            .iter()
            .map(|line| line["method"].as_str().unwrap_or("answer").to_owned())
            .collect()
    }
}

#[test]
fn a_turn_begins_with_its_prompt_and_ends_with_its_answer() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    let sent = talk.sent();
    assert_eq!(sent[0]["id"], format!("p-{FIRST}"));
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], "a secret");
    assert_eq!(talk.state(), State::Running);
    assert_eq!(talk.fate(FIRST), Some(Delivery::Waiting));
    talk.said(0, "a secret");
    talk.chunk(2, "Well");
    assert_eq!(talk.fate(FIRST), Some(Delivery::Read));
    talk.reply(2, "Well");
    talk.answers(FIRST, "end_turn", true);
    assert_eq!(talk.state(), State::Idle);
    assert_eq!(talk.keeper.desk.host.rows.len(), 1);
    assert!(talk.keeper.desk.snapshot().turn_error.is_none());
}

#[test]
fn a_message_given_while_it_works_goes_at_the_next_step_and_its_turn_goes_on() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.said(0, "one");
    talk.chunk(2, "Look");
    talk.sent();
    talk.submit(NEXT, "two");
    assert!(talk.sent().is_empty(), "it is held");
    assert!(talk.keeper.turns.holds());
    talk.step_ends();
    assert_eq!(talk.sent()[0]["id"], format!("p-{NEXT}"));
    // agy ends the old prompt for the new one, and says no usage.
    talk.answers(FIRST, "end_turn", false);
    assert_eq!(talk.state(), State::Running);
    talk.said(4, "two");
    talk.chunk(5, "\n\nTwo");
    talk.answers(NEXT, "end_turn", true);
    assert_eq!(talk.state(), State::Idle);
    assert_eq!(talk.fate(NEXT), Some(Delivery::Read));
}

#[test]
fn a_held_message_can_be_taken_back_and_a_sent_one_cannot() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.sent();
    talk.submit(NEXT, "two");
    talk.keeper
        .asked(&json!({"op": "withdraw", "prompt": NEXT}));
    assert_eq!(talk.fate(NEXT), Some(Delivery::Cancelled));
    talk.keeper
        .asked(&json!({"op": "withdraw", "prompt": FIRST}));
    assert_eq!(talk.fate(FIRST), Some(Delivery::Read));
    talk.step_ends();
    assert!(talk.sent().is_empty());
}

#[test]
fn a_held_message_goes_as_the_next_turn_where_no_step_took_it() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.submit(NEXT, "two");
    talk.sent();
    talk.answers(FIRST, "end_turn", true);
    assert_eq!(talk.sent()[0]["id"], format!("p-{NEXT}"));
    assert_eq!(talk.state(), State::Running);
}

#[test]
fn a_stop_asks_agy_and_the_turn_ends_once_it_says_so() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.sent();
    talk.keeper.asked(&json!({"op": "interrupt"}));
    assert_eq!(talk.methods(), ["session/cancel"]);
    assert_eq!(talk.state(), State::Running);
    talk.answers(FIRST, "cancelled", false);
    assert_eq!(talk.state(), State::Idle);
}

#[test]
fn a_command_in_the_background_leaves_the_agent_at_rest_with_its_prompt_open() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "serve");
    talk.said(0, "serve");
    talk.chunk(2, "Starting");
    let args = json!({"CommandLine": "serve it", "WaitMsBeforeAsync": 500});
    talk.row(json!({"step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T09:00:00Z", "tool_calls": [{"name": "run_command", "args": args}]}));
    talk.update(
        json!({"sessionUpdate": "tool_call", "toolCallId": "call_1", "name": "run_command",
        "args": args, "status": "in_progress", "kind": "execute"}),
    );
    talk.row(json!({"step_index": 3, "source": "MODEL", "type": "GENERIC", "status": "RUNNING",
        "content": format!("Tool is running as a background task with task id: {ID}/task-3 for it")}));
    talk.chunk(4, "\n\nIt runs");
    assert_eq!(talk.state(), State::Running);
    talk.reply(4, "It runs");
    talk.step_ends();
    assert_eq!(talk.state(), State::Idle);
    // The next message is a prompt beside the open one, not a held one.
    talk.sent();
    talk.submit(NEXT, "and?");
    assert_eq!(talk.methods(), ["session/prompt"]);
}

#[test]
fn what_a_provider_says_of_a_fault_ends_the_turn_in_our_words() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(
        2,
        "\n⚠ Individual quota reached. secret Resets in 2h30m0s.\n",
    );
    talk.answers(FIRST, "end_turn", false);
    let snapshot = talk.keeper.desk.snapshot();
    let limit = snapshot.limit.clone().unwrap().message;
    assert!(!limit.contains("secret"), "{limit}");
    talk.submit(NEXT, "two");
    assert!(talk.keeper.desk.snapshot().limit.is_none());
}

#[test]
fn the_model_and_effort_change_while_it_runs() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "/model gemini-4-neon-high");
    // One at a time: agy would set the effort of the model before.
    for (option, to, now) in [
        ("model", "gemini-4-neon", options("gemini-4-neon", "medium")),
        ("thought_level", "high", options("gemini-4-neon", "high")),
    ] {
        let sent = talk.sent();
        let asked: Vec<_> = sent
            .iter()
            .map(|line| (&line["params"]["configId"], &line["params"]["value"]))
            .collect();
        assert_eq!(asked, [(&json!(option), &json!(to))]);
        talk.heard(json!({"id": sent[0]["id"], "result": {"configOptions": now}}));
    }
    assert_eq!(talk.fate(FIRST), Some(Delivery::Read));
    let running = talk.keeper.desk.host.own.running.clone().unwrap();
    assert_eq!(running.model, "gemini-4-neon-high");
    talk.submit(NEXT, "/clear");
    assert!(talk.sent().is_empty());
}

#[test]
fn a_successor_asks_agy_nothing_of_the_conversation_and_the_turn_goes_on() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    talk.chunk(2, "secret words");
    talk.submit(NEXT, "another secret");
    let mut talk = talk.taken_over();
    assert!(talk.sent().is_empty(), "it would end the turn");
    assert_eq!(talk.state(), State::Running);
    assert_eq!(talk.fate(FIRST), Some(Delivery::Read));
    // Its words were in the keeper that is gone.
    assert_eq!(talk.fate(NEXT), Some(Delivery::Dropped));
    talk.reply(2, "words");
    talk.answers(FIRST, "end_turn", true);
    assert_eq!(talk.state(), State::Idle);
}

#[test]
fn a_successor_finds_out_that_agy_answered_before_it() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.said(0, "one");
    talk.chunk(2, "Well");
    let mut talk = talk.taken_over();
    talk.reply(2, "Well");
    let now = Instant::now();
    talk.keeper.tick(now).unwrap();
    assert_eq!(talk.state(), State::Running);
    talk.keeper.tick(now + doubted()).unwrap();
    assert_eq!(talk.state(), State::Idle);
}

#[test]
fn a_prompt_agy_never_showed_is_told_as_dropped_after_a_takeover() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    let mut talk = talk.taken_over();
    let now = Instant::now();
    talk.keeper.tick(now).unwrap();
    assert_eq!(talk.fate(FIRST), Some(Delivery::Waiting));
    talk.keeper.tick(now + doubted()).unwrap();
    assert_eq!(talk.fate(FIRST), Some(Delivery::Dropped));
    assert_eq!(talk.state(), State::Idle);
}

fn doubted() -> Duration {
    Duration::from_secs(11)
}

fn permission(id: &str) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/request_permission", "params": {"sessionId": ID,
        "toolCall": {"sessionUpdate": "tool_call", "toolCallId": "call_1", "name": "run_command",
            "args": {"CommandLine": "touch secret"}, "status": "pending", "kind": "execute",
            "title": "touch secret", "rawInput": {"CommandLine": "touch secret"}},
        "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]}, "id": id})
}

#[test]
fn a_permission_waits_for_the_owner_and_holds_what_is_given_meanwhile() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.sent();
    talk.heard(permission("7"));
    assert_eq!(talk.state(), State::Approval);
    assert!(talk.sent().is_empty(), "only the owner decides");
    talk.submit(NEXT, "two");
    talk.step_ends();
    assert!(talk.sent().is_empty());
    let card = talk.keeper.desk.snapshot().approvals[0].id.clone();
    talk.keeper
        .asked(&json!({"op": "approve", "approval_id": card, "allow": true}));
    let answer = &talk.sent()[0];
    assert_eq!(answer["id"], "7");
    assert_eq!(
        answer["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "allow"})
    );
    assert_eq!(talk.state(), State::Running);
}

#[test]
fn a_stop_settles_the_permission_that_is_open() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.heard(permission("7"));
    talk.sent();
    talk.keeper.asked(&json!({"op": "interrupt"}));
    assert!(talk.keeper.desk.snapshot().approvals.is_empty());
    let sent = talk.sent();
    assert!(sent.iter().any(|line| line["method"] == "session/cancel"));
    assert!(
        sent.iter()
            .any(|line| line["result"]["outcome"]["outcome"] == "cancelled")
    );
}

#[test]
fn a_plan_is_shown_once_its_turn_ended_and_approving_it_is_the_reply() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "plan");
    talk.said(0, "plan");
    let folder = talk.keeper.tail.folder().unwrap();
    let plan = folder.join("implementation_plan.md");
    std::fs::write(&plan, "# The plan").unwrap();
    talk.update(json!({"sessionUpdate": "tool_call", "toolCallId": "call_1", "name": "write_file", "kind": "edit",
        "status": "in_progress", "args": {"ArtifactMetadata": {"RequestFeedback": true, "Summary": "s", "UserFacing": true},
            "Content": "# The plan", "Overwrite": true, "Path": plan}}));
    talk.update(
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "call_1", "status": "completed"}),
    );
    assert!(talk.keeper.desk.snapshot().approvals.is_empty());
    talk.answers(FIRST, "end_turn", true);
    assert_eq!(talk.state(), State::Approval);
    talk.sent();
    let card = talk.keeper.desk.snapshot().approvals[0].id.clone();
    talk.keeper
        .asked(&json!({"op": "approve", "approval_id": card, "allow": true}));
    assert_eq!(talk.methods(), ["session/prompt"]);
    assert_eq!(talk.state(), State::Running);
    assert!(talk.keeper.desk.snapshot().approvals.is_empty());
}

#[test]
fn a_request_nobody_answers_is_answered_with_an_error() {
    let mut talk = Talk::new();
    talk.sent();
    talk.heard(json!({"jsonrpc": "2.0", "method": "fs/read_text_file", "params": {}, "id": "9"}));
    assert_eq!(talk.sent()[0]["error"]["code"], -32601);
}

#[test]
fn a_conversation_that_is_gone_is_no_start() {
    let root = tempfile::tempdir().unwrap();
    let mut keeper = Keeper::new(host(&root), 0);
    keeper.session = ID.into();
    keeper.heard(&json!({"id": HELLO, "result": {"agentInfo": {"version": "1.6.3"}}}));
    keeper.heard(
        &json!({"id": SESSION, "error": {"code": -32603, "message": "Failed to read session ID"}}),
    );
    let why = keeper.unfit().unwrap();
    assert!(why.contains("can't open this conversation"), "{why}");
    assert!(!keeper.opened());
}
