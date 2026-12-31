//! The keeper against agy's own lines, with their words replaced.

use super::*;
use serde_json::json;
use std::path::PathBuf;
use tempfile::TempDir;
use vendetta_harness::native::Delivery;
use vendetta_harness::status::BackgroundKind;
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
        "content": format!("Created At: 2026-12-28T09:00:00Z\nTool is running as a background task with task id: {ID}/task-3\nTask Description: serve it")}));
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
fn a_calls_line_behind_the_reply_after_it_leaves_the_agent_at_rest() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "serve");
    talk.said(0, "serve");
    let args = json!({"CommandLine": "serve it", "WaitMsBeforeAsync": 500});
    talk.row(json!({"step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T09:00:00Z", "tool_calls": [{"name": "run_command", "args": args}]}));
    talk.row(json!({"step_index": 3, "source": "MODEL", "type": "GENERIC", "status": "RUNNING",
        "content": format!("Created At: 2026-12-28T09:00:00Z\nTool is running as a background task with task id: {ID}/task-3\nTask Description: serve it")}));
    talk.reply(4, "It runs");
    let call = |id: &str| {
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "name": "run_command",
            "args": args, "status": "in_progress", "kind": "execute"})
    };
    talk.update(call("call_1"));
    talk.chunk(4, "\n\nIt runs");
    assert_eq!(talk.state(), State::Idle);
    // One whose row is not there yet is new work.
    talk.update(call("call_2"));
    assert_eq!(talk.state(), State::Running);
}

#[test]
fn a_used_up_quota_ends_the_turn_in_our_words_with_its_reset() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    let now = chrono::Utc::now().timestamp_millis();
    talk.chunk(
        2,
        "\n⚠ Individual quota reached. secret Resets in 2h30m0s.\n",
    );
    talk.answers(FIRST, "end_turn", false);
    let resets = |talk: &Talk| talk.keeper.desk.host.limit_resets.clone().unwrap();
    let (hit, at) = resets(&talk);
    assert!(!hit.message.contains("secret"), "{hit:?}");
    assert!((now + 9_000_000..now + 9_060_000).contains(&at.unwrap()));
    // The next keeper tells the same time.
    let mut talk = talk.taken_over();
    assert_eq!(resets(&talk), (hit.clone(), at));
    assert_eq!(talk.keeper.desk.snapshot().limit, Some(hit));
    talk.submit(NEXT, "two");
    assert!(talk.keeper.desk.snapshot().limit.is_none());
}

const BUSY: &str = "\n⚠ agent executor error: Error 503, Message: secret\n";

/// A turn that ends on a passing fault.
fn cut_off(talk: &mut Talk, id: &str) {
    talk.chunk(2, BUSY);
    talk.answers(id, "end_turn", false);
}

/// Until the agent goes on by itself.
fn goes_on(talk: &mut Talk) -> Value {
    talk.sent();
    let at = talk.keeper.again.due().unwrap();
    assert!(!talk.keeper.rests());
    assert_eq!(
        (talk.state(), talk.keeper.tick(at).unwrap()),
        (State::Running, true)
    );
    let sent = talk.sent();
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], CONTINUE);
    sent[0]["id"].clone()
}

#[test]
fn a_turn_a_passing_fault_cut_off_goes_on_by_itself_and_fails_in_the_end() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.said(1, "one");
    talk.keeper.follow();
    cut_off(&mut talk, FIRST);
    let own = goes_on(&mut talk);
    // Its row is nobody's message and begins no turn of the owner's.
    talk.said(3, CONTINUE);
    talk.chunk(4, "On");
    assert_eq!(talk.keeper.desk.snapshot().turn.as_deref(), Some("step-1"));
    assert_eq!(talk.keeper.desk.host.rows.len(), 1);
    talk.reply(4, "On");
    let id = own.as_str().unwrap().strip_prefix("p-").unwrap().to_owned();
    talk.answers(&id, "end_turn", true);
    assert_eq!((talk.state(), talk.keeper.again.due()), (State::Idle, None));

    talk.submit(NEXT, "two");
    cut_off(&mut talk, NEXT);
    for _ in 0..3 {
        assert_eq!(talk.keeper.desk.snapshot().turn_error, None);
        let own = goes_on(&mut talk);
        cut_off(&mut talk, own.as_str().unwrap().strip_prefix("p-").unwrap());
    }
    assert_eq!(talk.state(), State::Idle);
    let why = talk.keeper.desk.snapshot().turn_error.clone().unwrap();
    assert_eq!(why, "the provider answered with error 503");
}

#[test]
fn the_owner_takes_over_from_an_agent_that_waits_to_go_on() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    cut_off(&mut talk, FIRST);
    talk.sent();
    talk.keeper
        .asked(&json!({"op": "interrupt", "id": NEXT, "session_id": ID}));
    assert_eq!((talk.state(), talk.sent()), (State::Idle, vec![]));
    assert_eq!(talk.keeper.again.due(), None);
    talk.submit(NEXT, "two");
    cut_off(&mut talk, NEXT);
    talk.submit("00000000000000000000000000000003", "three");
    assert_eq!(talk.keeper.again.due(), None);
}

/// Its answer crosses the owner's Stop: agy says that the turn ended, not that it was stopped.
#[test]
fn a_stopped_turn_is_not_gone_on_with_whatever_agy_answers() {
    let ends = json!({"result": {"stopReason": "end_turn"}});
    let fails = json!({"error": {"code": -32603, "message": BUSY}});
    for (answer, taken_over) in [
        (&ends, false),
        (&fails, false),
        (&ends, true),
        (&fails, true),
    ] {
        let mut talk = Talk::new();
        talk.submit(FIRST, "one");
        talk.said(0, "one");
        talk.chunk(2, BUSY);
        talk.sent();
        talk.keeper.asked(&json!({"op": "interrupt"}));
        assert_eq!(talk.methods(), ["session/cancel"]);
        if taken_over {
            talk = talk.taken_over();
            talk.chunk(2, BUSY);
        }
        let mut answer = answer.clone();
        answer["id"] = json!(format!("p-{FIRST}"));
        talk.heard(answer);
        assert_eq!((talk.state(), talk.keeper.again.due()), (State::Idle, None));
        let later = Instant::now() + Duration::from_secs(600);
        talk.keeper.tick(later).unwrap();
        assert_eq!((talk.state(), talk.sent()), (State::Idle, vec![]));
        // The next turn is not a stopped one.
        talk.submit(NEXT, "two");
        cut_off(&mut talk, NEXT);
        assert!(talk.keeper.again.due().is_some());
    }
}

#[test]
fn a_turn_that_cannot_go_on_says_that_it_failed() {
    let why = Some("the provider answered with error 503");
    let error = |talk: &mut Talk| talk.keeper.desk.snapshot().turn_error.clone();
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    let mut child = permission("8");
    child["params"]["toolCall"]["toolCallId"] = json!("call_1:call_2");
    talk.heard(child);
    cut_off(&mut talk, FIRST);
    talk.sent();
    assert_eq!(error(&mut talk), None);
    let at = talk.keeper.again.due().unwrap();
    talk.keeper.tick(at).unwrap();
    assert_eq!((error(&mut talk).as_deref(), talk.sent()), (why, vec![]));
    assert_eq!(talk.keeper.again.due(), None);

    // Nor does the next keeper go on with it.
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    cut_off(&mut talk, FIRST);
    let mut talk = talk.taken_over();
    assert_eq!(error(&mut talk).as_deref(), why);
}

#[test]
fn a_compaction_shows_while_it_runs_and_what_it_took_is_no_context() {
    let used = |talk: &mut Talk| {
        let usage = talk.keeper.desk.snapshot().usage.clone();
        usage.map(|usage| usage.context.unwrap().used)
    };
    let compacting = |talk: &mut Talk| {
        talk.keeper.settle();
        talk.keeper.desk.snapshot().compacting
    };
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "One");
    talk.step_ends();
    talk.reply(2, "One");
    talk.answers(FIRST, "end_turn", true);
    assert_eq!(
        (used(&mut talk), compacting(&mut talk)),
        (Some(9000), false)
    );
    talk.submit(NEXT, "/compact");
    assert!(compacting(&mut talk));
    let mut talk = talk.taken_over();
    assert!(compacting(&mut talk));
    talk.update(json!({"sessionUpdate": "usage_update", "used": 19_000, "size": 1_048_576}));
    assert_ne!(used(&mut talk), Some(19_000));
    talk.answers(NEXT, "end_turn", true);
    assert_eq!((used(&mut talk), compacting(&mut talk)), (None, false));
    // With a message, the reply to it comes after.
    talk.submit("00000000000000000000000000000003", "/compact and go on");
    assert!(compacting(&mut talk));
    talk.chunk(9, "On");
    assert!(!compacting(&mut talk));
    talk.step_ends();
    assert_eq!(used(&mut talk), Some(9000));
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
    assert_eq!(running.model, "gemini-4-neon");
    assert_eq!(running.effort.as_deref(), Some("high"));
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

#[test]
fn a_fault_is_over_once_the_message_that_waited_begins_its_turn() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.submit(NEXT, "two");
    talk.chunk(3, "\n⚠ Individual quota reached. Resets in 2h30m0s.\n");
    talk.sent();
    talk.answers(FIRST, "end_turn", false);
    assert_eq!(talk.sent()[0]["id"], format!("p-{NEXT}"));
    let told = |talk: &mut Talk| {
        let snapshot = talk.keeper.desk.snapshot();
        snapshot.limit.is_some() || snapshot.turn_error.is_some()
    };
    assert!(!told(&mut talk));
    talk.said(4, "two");
    talk.chunk(5, "Two");
    talk.reply(5, "Two");
    talk.answers(NEXT, "end_turn", true);
    assert_eq!(talk.state(), State::Idle);
    assert!(!told(&mut talk));
}

/// One who reads along: what each block shown to them says, until they leave.
impl Talk {
    fn read_along(&mut self) {
        let (stream, _) = std::os::unix::net::UnixStream::pair().unwrap();
        self.keeper.desk.host.reads.wait(stream, json!({}), None, 0);
    }

    fn leave(&mut self) {
        let later = Instant::now() + Duration::from_secs(600);
        assert!(!self.keeper.desk.host.reads.answer(later));
    }

    /// What one who asks now is shown.
    fn shown(&mut self) -> Vec<String> {
        use std::io::Read;
        let (stream, mut end) = std::os::unix::net::UnixStream::pair().unwrap();
        let reads = &mut self.keeper.desk.host.reads;
        reads.wait(stream, json!({}), None, 0);
        reads.answer(Instant::now());
        let mut said = String::new();
        end.read_to_string(&mut said).unwrap();
        let said: Value = serde_json::from_str(&said).unwrap();
        let blocks = said["blocks"].as_array().unwrap().iter();
        blocks
            .filter_map(|block| block["text"].as_str().map(str::to_owned))
            .filter(|text| !text.is_empty())
            .collect()
    }
}

#[test]
fn a_reply_that_began_while_nobody_read_is_not_shown_from_its_middle() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "A beginning");
    talk.read_along();
    talk.chunk(2, " and its middle");
    assert!(talk.shown().is_empty());
    talk.chunk(4, "Next");
    assert_eq!(talk.shown(), ["Next"]);
    // Away for a while of the same step, whether words came meanwhile or not.
    talk.leave();
    talk.read_along();
    talk.chunk(4, " goes on");
    assert!(talk.shown().is_empty());
    talk.chunk(6, "Third");
    assert_eq!(talk.shown(), ["Third"]);
    talk.leave();
    talk.chunk(6, " unheard");
    talk.read_along();
    talk.chunk(6, " heard");
    assert!(talk.shown().is_empty());
}

#[test]
fn a_step_whose_row_was_read_shows_no_block_again() {
    let mut talk = Talk::new();
    talk.read_along();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Well");
    talk.reply(2, "Well");
    assert_eq!(talk.shown(), ["Well"]);
    talk.keeper.follow();
    assert!(talk.shown().is_empty(), "the row has it");
    talk.chunk(2, " late");
    assert!(talk.shown().is_empty());
}

#[test]
fn a_successor_shows_the_step_under_way_to_nobody() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.said(0, "one");
    let mut talk = talk.taken_over();
    talk.read_along();
    talk.chunk(2, "middle");
    assert!(talk.shown().is_empty());
    talk.chunk(4, "Next");
    assert_eq!(talk.shown(), ["Next"]);
}

#[test]
fn a_sub_agents_request_outlives_the_turn_and_the_agents_own_is_answered() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    let mut child = permission("8");
    child["params"]["toolCall"]["toolCallId"] = json!("call_1:call_2");
    talk.heard(permission("7"));
    talk.heard(child);
    talk.sent();
    talk.answers(FIRST, "end_turn", true);
    let sent = talk.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["id"], "7");
    assert_eq!(sent[0]["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(talk.state(), State::Approval);
    // Another turn leaves it alone too.
    talk.submit(NEXT, "two");
    talk.chunk(4, "Two");
    talk.sent();
    talk.answers(NEXT, "end_turn", true);
    assert!(talk.sent().is_empty());
    let card = talk.keeper.desk.snapshot().approvals[0].id.clone();
    talk.keeper
        .asked(&json!({"op": "approve", "approval_id": card, "allow": true}));
    let sent = talk.sent();
    assert_eq!(sent[0]["id"], "8");
    assert_eq!(sent[0]["result"]["outcome"]["optionId"], "allow");
    assert_eq!(talk.state(), State::Idle);
}

#[test]
fn what_the_keeper_before_had_open_is_answered_when_its_turn_ends_first() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.heard(permission("7"));
    let noted = talk.keeper.noted();
    let mut keeper = Keeper::taken_over(host(&talk.root), 0, &noted).unwrap();
    keeper.tail = Tail::file(talk.path());
    talk.keeper = keeper;
    talk.sent();
    talk.answers(FIRST, "end_turn", true);
    let sent = talk.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["id"], "7");
}

#[test]
fn a_call_that_goes_on_unasked_leaves_no_request_unanswered() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.chunk(2, "Look");
    talk.heard(permission("7"));
    talk.sent();
    talk.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "call_1"}));
    assert_eq!(talk.state(), State::Approval);
    talk.update(
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "call_1", "status": "failed"}),
    );
    assert_eq!(talk.sent()[0]["id"], "7");
    assert_eq!(talk.state(), State::Running);
}

#[test]
fn a_refused_effort_says_what_was_changed_before_it() {
    let mut talk = Talk::new();
    let change = |talk: &mut Talk, what: &str, to: &str| {
        let Keeper { desk, choices, .. } = &mut talk.keeper;
        choices.change(desk, FIRST, what, to);
    };
    let refused = |talk: &mut Talk| {
        let id = talk.sent()[0]["id"].clone();
        let line = json!({"id": id, "error": {"code": -32602, "message": "Unknown"}});
        let Keeper { desk, choices, .. } = &mut talk.keeper;
        match choices.answered(desk, id.as_str().unwrap(), &line) {
            Settled::Command(_, Err(why)) => why,
            _ => panic!("It was not refused"),
        }
    };
    change(&mut talk, "model", "gemini-4-neon-high");
    let id = talk.sent()[0]["id"].clone();
    let now = options("gemini-4-neon", "low");
    talk.heard(json!({"id": id, "result": {"configOptions": now}}));
    assert_eq!(
        refused(&mut talk),
        "Now on gemini-4-neon-low. This model has no effort `high`."
    );
    let switch = talk.keeper.desk.snapshot().switch.clone().unwrap();
    assert!(!switch.running);
    assert_eq!(switch.took.as_deref(), Some("gemini-4-neon-low"));
    change(&mut talk, "effort", "xhigh");
    assert_eq!(
        refused(&mut talk),
        "This model has no effort `xhigh`. Nothing was changed."
    );
}

#[test]
fn a_message_that_crossed_the_end_of_a_turn_begins_its_own() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.said(0, "one");
    talk.chunk(2, "Look");
    talk.submit(NEXT, "two");
    talk.step_ends();
    // With usage: it ended by itself, not for the one on its way.
    talk.answers(FIRST, "end_turn", true);
    assert_eq!(talk.state(), State::Running);
    talk.said(4, "two");
    talk.chunk(5, "Two");
    let third = "00000000000000000000000000000003";
    talk.submit(third, "three");
    talk.sent();
    talk.keeper
        .asked(&json!({"op": "interrupt", "held": true, "prompt": third}));
    assert_eq!(talk.methods(), ["session/cancel"]);
}

#[test]
fn send_now_ends_a_turn_that_took_an_earlier_message_for_the_one_that_waits() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.said(0, "one");
    talk.chunk(2, "Look");
    talk.submit(NEXT, "two");
    talk.step_ends();
    let third = "00000000000000000000000000000003";
    talk.submit(third, "three");
    talk.sent();
    let now = |prompt: &str| json!({"op": "interrupt", "held": true, "prompt": prompt});
    talk.keeper.asked(&now(NEXT));
    assert!(talk.sent().is_empty(), "the turn has it, and goes on");
    talk.keeper.asked(&now(third));
    assert_eq!(talk.methods(), ["session/cancel"]);
    talk.answers(FIRST, "end_turn", false);
    talk.answers(NEXT, "cancelled", false);
    let sent = talk.sent();
    let ids: Vec<_> = sent.iter().map(|line| &line["id"]).collect();
    assert_eq!(ids, [&json!(format!("p-{third}"))]);
}

#[test]
fn only_pictures_vendetta_got_are_read_and_not_too_many() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let media = state.join("notifications/messaging-owner.media");
    std::fs::create_dir_all(&media).unwrap();
    let picture = |path: PathBuf, size: usize| {
        let mut bytes = b"\x89PNG".to_vec();
        bytes.resize(size, 0);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let given = |paths: &[&PathBuf]| {
        let text = paths.iter().fold(String::new(), |text, path| {
            vendetta_protocol::with_photo_file(&text, path)
        });
        turns::blocks(&text, &state).map(|blocks| blocks.len() - 1)
    };
    let got = picture(media.join("a.png"), 100);
    assert_eq!(given(&[&got]), Ok(1));
    // Another path is words alone, however it leads there.
    let other = picture(root.path().join("b.png"), 100);
    let link = media.join("link.png");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let around = media.join("../../../b.png");
    let gone_elsewhere = root.path().join("none.png");
    let plain = picture(state.join("notifications/c.png"), 100);
    assert_eq!(
        given(&[&other, &link, &around, &gone_elsewhere, &plain]),
        Ok(0)
    );
    assert!(
        given(&[&media.join("gone.png")])
            .unwrap_err()
            .contains("any more")
    );
    let large = picture(media.join("large.png"), 9 * 1024 * 1024);
    assert_eq!(given(&[&large, &large]), Ok(2));
    assert!(
        given(&[&large, &large, &large])
            .unwrap_err()
            .contains("together")
    );
}

#[test]
fn a_command_whose_process_is_gone_runs_no_longer_though_agy_says_nothing() {
    let mut talk = Talk::new();
    let mut child = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    let start = vendetta_protocol_rt::process::process_start(child.id());
    let task = json!({"id": format!("{ID}/task-3"), "kind": "shell", "serving": false});
    talk.keeper
        .work
        .restore(&json!({"step": 4, "finished": true,
        "tasks": [[task, child.id(), start]], "calls": []}));
    let now = Instant::now();
    let later = |seconds| now + Duration::from_secs(seconds);
    talk.keeper.tick(later(1)).unwrap();
    assert!(talk.keeper.work.goes_on());
    child.kill().unwrap();
    child.wait().unwrap();
    talk.keeper.tick(later(3)).unwrap();
    assert!(talk.keeper.work.goes_on(), "agy has its time to say so");
    talk.keeper.tick(later(60)).unwrap();
    assert!(!talk.keeper.work.goes_on());
    assert!(talk.keeper.desk.snapshot().background.is_empty());
}

const CHILD: &str = "5550c25d-669c-4a04-9749-d85544c1b90a";

impl Talk {
    /// A turn that calls `name` at `step`, is answered `told`, and replies.
    fn left(&mut self, step: u64, name: &str, args: Value, told: &str) {
        self.calls(step, name, args);
        self.answered(step + 1, "DONE", told);
        self.reply(step + 2, "Waiting");
        self.keeper.follow();
        self.keeper.settle();
    }

    fn calls(&mut self, step: u64, name: &str, args: Value) {
        self.row(json!({"step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-12-28T09:00:00Z", "tool_calls": [{"name": name, "args": args}]}));
        self.keeper.follow();
        self.keeper.settle();
    }

    fn answered(&mut self, step: u64, status: &str, told: &str) {
        self.row(
            json!({"step_index": step, "source": "MODEL", "type": "GENERIC", "status": status,
            "created_at": "2026-12-28T09:00:01Z",
            "content": format!("Created At: 2026-12-28T09:00:01Z\n{told}")}),
        );
        self.keeper.follow();
        self.keeper.settle();
    }

    fn message(&mut self, step: u64, sender: &str, words: &str) {
        self.row(json!({"step_index": step, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
            "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-28T09:01:00Z sender={sender} priority=MESSAGE_PRIORITY_HIGH content={words}\n</SYSTEM_MESSAGE>")}));
        self.keeper.follow();
        self.keeper.settle();
    }

    fn beside(&mut self) -> Vec<(String, BackgroundKind)> {
        let snapshot = self.keeper.desk.snapshot();
        let beside = snapshot.background.iter();
        beside.map(|one| (one.id.clone(), one.kind)).collect()
    }
}

#[test]
fn a_timer_and_a_sub_agent_run_beside_the_agent_until_agy_says_so_over_a_take_over() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "wait");
    talk.said(1, "wait");
    let args = json!({"DurationSeconds": 900, "Prompt": "secret", "TimerCondition": "any"});
    let timer = format!("{ID}/task-3");
    let told = format!("Tool is running as a background task with task id: {timer}\n");
    talk.left(2, "schedule", args, &told);
    let args = json!({"Prompt": "secret", "Role": "secret", "TypeName": "self"});
    let told = format!(
        "Completed At: 2026-12-28T09:00:01Z\nCreated the following subagent:\n{{\n  \"conversationId\": \"{CHILD}\"\n}}"
    );
    talk.left(5, "invoke_subagent", args, &told);
    let both = [
        (timer, BackgroundKind::Task),
        (CHILD.to_owned(), BackgroundKind::Subagent),
    ];
    assert_eq!(talk.beside(), both);
    assert!(talk.keeper.work.goes_on());
    let mut talk = talk.taken_over();
    talk.keeper.settle();
    assert_eq!(talk.beside(), both);
    // The sub-agent's report ends it, and the timer that waited for any message.
    talk.message(8, CHILD, "secret");
    assert!(talk.beside().is_empty());
    assert!(!talk.keeper.work.finished(), "it wakes the agent");
    // More work for it, which the keeper that took over knows of too: once the message went out, not
    // where it failed or the owner stopped it.
    for (step, status) in [(9, "ERROR"), (11, "CANCELED"), (13, "DONE")] {
        talk.calls(
            step,
            "send_message",
            json!({"Recipient": CHILD, "Message": "secret"}),
        );
        assert!(talk.beside().is_empty(), "{status}");
        talk = talk.taken_over();
        let words = format!("Completed At: 2026-12-28T09:02:01Z\nMessage sent to \"{CHILD}\".");
        talk.answered(step + 1, status, &words);
        let listed = if status == "DONE" { &both[1..] } else { &[] };
        assert_eq!(talk.beside(), listed, "{status}");
    }
}

#[test]
fn a_timer_begun_as_the_keeper_is_replaced_keeps_what_it_waits_for() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "wait");
    talk.said(1, "wait");
    let args = json!({"DurationSeconds": 900, "Prompt": "secret", "TimerCondition": "any"});
    talk.calls(2, "schedule", args);
    let mut talk = talk.taken_over();
    let told = format!("Tool is running as a background task with task id: {ID}/task-3\n");
    talk.answered(3, "RUNNING", &told);
    assert_eq!(talk.beside().len(), 1);
    talk.message(4, CHILD, "secret");
    assert!(talk.beside().is_empty());
}

#[test]
fn a_sub_agent_left_by_the_owners_stop_is_over_for_the_next_keeper_too() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "wait");
    talk.said(1, "wait");
    let told = format!(
        "Completed At: 2026-12-28T09:00:01Z\nCreated the following subagent:\n{{\n  \"conversationId\": \"{CHILD}\"\n}}"
    );
    talk.left(2, "invoke_subagent", json!({"Role": "Look"}), &told);
    let own = crate::transcript(talk.root.path(), CHILD);
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    let call = json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T09:00:01Z", "tool_calls": [{"name": "view_file", "args": {}}]});
    std::fs::write(&own, format!("{call}\n")).unwrap();
    talk.answered(5, "CANCELED", "");
    let mut talk = talk.taken_over();
    let now = Instant::now();
    talk.keeper.tick(now + Duration::from_secs(2)).unwrap();
    assert_eq!(talk.beside().len(), 1);
    talk.keeper.tick(now + Duration::from_secs(60)).unwrap();
    assert!(talk.beside().is_empty());
}

#[test]
fn a_sub_agent_that_rests_without_a_report_runs_no_longer() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "wait");
    talk.said(1, "wait");
    let told = format!(
        "Completed At: 2026-12-28T09:00:01Z\nCreated the following subagent:\n{{\n  \"conversationId\": \"{CHILD}\"\n}}"
    );
    talk.left(2, "invoke_subagent", json!({"Role": "Look"}), &told);
    let own = crate::transcript(talk.root.path(), CHILD);
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    let reply = json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T09:00:20Z", "content": "Done"});
    let mut call = reply.clone();
    call["tool_calls"] = json!([{"name": "view_file", "args": {}}]);
    std::fs::write(&own, format!("{call}\n")).unwrap();
    let now = Instant::now();
    let later = |seconds| now + Duration::from_secs(seconds);
    talk.keeper.tick(later(2)).unwrap();
    talk.keeper.tick(later(60)).unwrap();
    assert_eq!(talk.beside().len(), 1);
    std::fs::write(&own, format!("{call}\n{reply}\n")).unwrap();
    talk.keeper.tick(later(62)).unwrap();
    assert_eq!(talk.beside().len(), 1, "its report may be on its way");
    talk.keeper.tick(later(120)).unwrap();
    assert!(talk.beside().is_empty());
}

#[test]
fn a_message_written_down_as_agy_ended_is_read_and_its_row_known() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    assert_eq!(talk.keeper.unread(), [FIRST]);
    talk.keeper.gone();
    assert!(talk.keeper.unread().is_empty());
    let rows = &talk.keeper.desk.host.rows;
    assert_eq!((rows.len(), rows[0].id.as_str()), (1, FIRST));
}

#[test]
fn a_turn_whose_last_row_is_written_is_over_though_agy_ended_before_its_answer() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    talk.chunk(2, "Well");
    talk.reply(2, "Well");
    talk.keeper.gone();
    assert!(!talk.keeper.desk.running);

    // Read before agy ended, the row says the same.
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    talk.reply(2, "Well");
    talk.keeper.tick(Instant::now()).unwrap();
    assert!(talk.keeper.desk.running, "its answer may be on its way");
    talk.keeper.gone();
    assert!(!talk.keeper.desk.running);
}

#[test]
fn a_turn_agy_ended_in_the_middle_of_stays_one() {
    // Words without their row.
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    talk.chunk(2, "We");
    talk.keeper.gone();
    assert!(talk.keeper.desk.running);

    // A message it was given and wrote nowhere, after a whole reply.
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    talk.reply(2, "Well");
    talk.answers(FIRST, "end_turn", true);
    talk.submit(NEXT, "another secret");
    talk.keeper.gone();
    assert!(talk.keeper.desk.running);
    assert_eq!(talk.keeper.unread(), [NEXT]);

    // A step after a whole reply.
    let mut talk = Talk::new();
    talk.submit(FIRST, "a secret");
    talk.said(0, "a secret");
    talk.reply(2, "Well");
    talk.keeper.tick(Instant::now()).unwrap();
    talk.chunk(4, "And");
    talk.keeper.gone();
    assert!(talk.keeper.desk.running);
}

#[test]
fn a_stop_that_names_its_turn_ends_no_other() {
    let ends = |talk: &mut Talk, turn: &str| {
        talk.sent();
        talk.keeper.asked(&json!({"op": "interrupt", "turn": turn}));
        talk.methods() == ["session/cancel"]
    };
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    talk.answers(FIRST, "end_turn", true);
    assert!(!ends(&mut talk, FIRST), "it is over");
    // Another runs, and the next keeper knows that too.
    talk.submit(NEXT, "two");
    talk.said(0, "two");
    talk.chunk(2, "Two");
    assert!(!ends(&mut talk, FIRST));
    assert_eq!(talk.state(), State::Running);
    let mut talk = talk.taken_over();
    assert!(!ends(&mut talk, FIRST));
    // One that took a second message is neither's alone, until it ended for that by itself.
    let third = "00000000000000000000000000000003";
    talk.submit(third, "three");
    talk.step_ends();
    assert!(!ends(&mut talk, third) && !ends(&mut talk, NEXT));
    talk.answers(NEXT, "end_turn", true);
    assert!(ends(&mut talk, third));
}

#[test]
fn a_stop_that_names_another_turn_leaves_one_that_waits_to_go_on() {
    let mut talk = Talk::new();
    talk.submit(FIRST, "one");
    cut_off(&mut talk, FIRST);
    talk.keeper.asked(&json!({"op": "interrupt", "turn": NEXT}));
    assert!(talk.keeper.again.due().is_some());
    // It goes on by words of our own, and is the same turn.
    goes_on(&mut talk);
    talk.keeper
        .asked(&json!({"op": "interrupt", "turn": FIRST}));
    assert_eq!(talk.methods(), ["session/cancel"]);
}
