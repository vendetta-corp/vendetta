//! Tests for interactive agent socket communication and approvals.

use super::*;
use crate::agents::discovery::State;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
    thread::{self, JoinHandle},
};
use vendetta_protocol::MAX_ANSWER_TEXT;

const NONCE: &str = "0123456789abcdef0123456789abcdef";
const OTHER_NONCE: &str = "fedcba9876543210fedcba9876543210";

fn agent() -> Agent {
    Agent {
        provider: "fixture".parse().unwrap(),
        title: String::new(),
        pid: std::process::id(),
        session_id: "native-test-session".into(),
        state: State::Input,
        question_pending: true,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: String::new(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    }
}

fn question() -> Question {
    serde_json::from_value(json!({
            "id": NONCE,
            "questions": [{"id": "choice", "question": "Pick one", "options": [{"label": "A"}, {"label": "B"}]}]
        })).unwrap()
}

fn selection() -> Answer {
    Answer {
        id: "choice".into(),
        selected_options: vec!["A".into()],
        custom_input: None,
        note: None,
    }
}

pub(in crate::agents) struct Fixture {
    _directory: tempfile::TempDir,
    client: Client,
    listener: UnixListener,
}

impl Fixture {
    fn new() -> Self {
        // No process-wide environment mutation: concurrent tests retain their HOME.
        let directory = vendetta_layers_testing::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let root = directory.path().join("interactive");
        Self::at(directory, root, &agent())
    }

    /// The bridge of `agent`, in `root` of `directory`.
    pub(in crate::agents) fn at(
        directory: tempfile::TempDir,
        root: PathBuf,
        agent: &Agent,
    ) -> Self {
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let start = crate::agents::discovery::process_start(agent.pid);
        let client = Client::new(agent, &start, root).unwrap();
        let listener = UnixListener::bind(client.socket_path()).unwrap();
        fs::set_permissions(client.socket_path(), fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self {
            _directory: directory,
            client,
            listener,
        }
    }

    pub(in crate::agents) fn response(
        &self,
        question: Option<Question>,
        submitted: Option<bool>,
    ) -> Value {
        json!({
            "v": 1, "identity": self.client.identity, "ok": true,
            "question": question, "images_supported": true, "submitted": submitted,
        })
    }

    pub(in crate::agents) fn serve(&self, responses: Vec<Value>) -> JoinHandle<Vec<Value>> {
        self.serve_bytes(
            responses
                .into_iter()
                .map(|response| {
                    let mut bytes = serde_json::to_vec(&response).unwrap();
                    bytes.push(b'\n');
                    bytes
                })
                .collect(),
        )
    }

    fn serve_bytes(&self, responses: Vec<Vec<u8>>) -> JoinHandle<Vec<Value>> {
        let listener = self.listener.try_clone().unwrap();
        vendetta_instance::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let deadline = Instant::now() + TIMEOUT;
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            assert!(
                                Instant::now() < deadline,
                                "Expected native request did not arrive"
                            );
                            thread::sleep(Duration::from_millis(1));
                        }
                        Err(_) => panic!("Cannot accept native test request"),
                    }
                };
                // macOS hands on the listener's nonblocking mode.
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(TIMEOUT)).unwrap();
                let mut body = Vec::new();
                BufReader::new(&mut stream)
                    .read_until(b'\n', &mut body)
                    .unwrap();
                requests.push(serde_json::from_slice(&body).unwrap());
                // Oversize/malformed fixtures can be rejected before the write finishes.
                let _ = stream.write_all(&response);
            }
            requests
        })
    }

    fn no_dispatch(&self) {
        assert!(
            matches!(self.listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock),
            "Unexpected native operation was dispatched"
        );
    }
}

#[test]
fn enforces_single_multi_custom_and_note_authorization() {
    let mut question = question();
    let mut answer = selection();
    assert!(question.validate_answers(&[answer.clone()]).is_ok());
    answer.selected_options.push("B".into());
    assert!(question.validate_answers(&[answer.clone()]).is_err());
    question.questions[0].multi = true;
    assert!(question.validate_answers(&[answer.clone()]).is_ok());
    answer.selected_options.clear();
    assert!(question.validate_answers(&[answer.clone()]).is_ok());
    answer.note = Some("orphan".into());
    assert!(question.validate_answers(&[answer.clone()]).is_err());
    answer.custom_input = Some("Other".into());
    assert!(question.validate_answers(&[answer.clone()]).is_ok());
    question.questions[0].custom = false;
    assert!(question.validate_answers(&[answer.clone()]).is_err());
    question.questions[0].custom = true;
    answer.custom_input = Some(" \n".into());
    assert!(question.validate_answers(&[answer.clone()]).is_err());
    answer.custom_input = Some("x".repeat(MAX_ANSWER_TEXT));
    assert!(question.validate_answers(&[answer.clone()]).is_ok());
    answer.custom_input.as_mut().unwrap().push('x');
    assert!(question.validate_answers(&[answer]).is_err());
}

#[test]
fn rejects_missing_duplicate_unknown_and_oversized_answers() {
    let mut question = question();
    assert!(question.validate_answers(&[]).is_err());
    let mut second = question.questions[0].clone();
    second.id = "second".into();
    question.questions.push(second);
    assert!(
        question
            .validate_answers(&[selection(), selection()])
            .is_err()
    );
    let mut second = selection();
    second.id = "second".into();
    assert!(
        question
            .validate_answers(&[selection(), second.clone()])
            .is_ok()
    );
    second.selected_options = vec!["unknown".into()];
    assert!(
        question
            .validate_answers(&[selection(), second.clone()])
            .is_err()
    );
    second.selected_options = vec!["A".into(), "A".into()];
    question.questions[1].multi = true;
    assert!(
        question
            .validate_answers(&[selection(), second.clone()])
            .is_err()
    );
    second.selected_options = vec!["A".into()];
    second.note = Some("n".repeat(MAX_ANSWER_TEXT + 1));
    assert!(question.validate_answers(&[selection(), second]).is_err());
}

#[test]
fn rejects_malicious_and_oversized_questions() {
    let original = question();
    let mut bad = original.clone();
    bad.id = "00000000-0000-4000-8000-000000000000".into();
    assert!(bad.validate().is_err());
    let mut bad = original.clone();
    bad.questions.push(bad.questions[0].clone());
    assert!(bad.validate().is_err());
    let mut bad = original.clone();
    bad.questions[0].options[1].label = "A".into();
    assert!(bad.validate().is_err());
    let mut bad = original.clone();
    bad.questions[0].options[0].label = "é".repeat(129);
    assert!(bad.validate().is_err());
    let mut bad = original.clone();
    bad.questions[0].recommended = Some(2);
    assert!(bad.validate().is_err());
    let mut bad = original.clone();
    bad.questions[0].question = "q".repeat(MAX_QUESTION_BYTES / 2);
    bad.questions[0].header = Some("h".repeat(MAX_QUESTION_BYTES / 2));
    assert!(bad.validate().is_err());
    let mut bad = original.clone();
    bad.questions[0]
        .options
        .resize(17, original.questions[0].options[0].clone());
    assert!(bad.validate().is_err());
    let mut bad = original;
    bad.questions.resize(17, bad.questions[0].clone());
    assert!(bad.validate().is_err());
}

#[test]
fn inspects_owned_socket_without_emitting_mutations() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let server = fixture.serve(vec![fixture.response(Some(question()), None)]);
    let inspection = fixture.client.inspect().unwrap().unwrap();
    assert_eq!(inspection.question.unwrap().id, NONCE);
    assert!(inspection.images_supported);
    let requests = server.join().unwrap();
    assert_eq!(requests[0]["op"], "inspect");
    fixture.no_dispatch();
}

/// Without a bridge the harness is asked for the reply being written, in the conversation it has.
#[test]
fn a_reply_no_bridge_tells_is_read_by_the_harness() {
    vendetta_layers_testing::serve();
    let mut agent = agent();
    let read =
        |agent: &Agent| read_live(agent, "s", None, std::time::Duration::from_millis(3)).unwrap();
    agent.provider = vendetta_layers_testing::RECORDED.parse().unwrap();
    agent.session_id = "one".into();
    let live = read(&agent);
    assert!(live.supported && live.cursor.unwrap().starts_with("3."));
    assert_eq!(live.blocks[0].text, "one");
    // It has none yet.
    agent.session_id.clear();
    assert!(!read(&agent).supported);
}

#[test]
fn a_helper_of_another_release_is_read_past_the_fields_this_one_does_not_know() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let mut reply = fixture.response(None, None);
    reply["can_submit"] = json!(false);
    reply["dialog"] = json!({"id": NONCE, "header": "/model", "later": true});
    reply["deliveries"] = json!([{"id": NONCE, "state": "read", "later": 1}]);
    reply["identity"]["later"] = json!("x");
    reply["terminal_prompt"] = json!(true);
    // What it does know is checked all the same.
    let mut another = reply.clone();
    another["identity"]["session_id"] = json!("another");
    let mut contradictory = reply.clone();
    contradictory["submitted"] = json!(true);
    let mut missing = reply.clone();
    missing.as_object_mut().unwrap().remove("images_supported");
    let server = fixture.serve(vec![reply, another, contradictory, missing]);
    let inspection = fixture.client.inspect().unwrap().unwrap();
    assert_eq!(inspection.can_submit, Some(false));
    assert_eq!(inspection.dialog.unwrap().header.as_deref(), Some("/model"));
    for _ in 0..3 {
        assert!(fixture.client.inspect().is_err());
    }
    server.join().unwrap();
}

#[test]
fn reads_a_whole_reply_whose_peer_already_closed() {
    let (reader, mut writer) = UnixStream::pair().unwrap();
    // Written whole and closed before the reader starts; it fits the
    // socket's buffer on macOS too.
    let mut reply = vec![b'x'; 4096];
    reply.push(b'\n');
    writer.write_all(&reply).unwrap();
    drop(writer);
    let body = read_response(Within::new(&reader, Instant::now() + TIMEOUT), 64 * 1024).unwrap();
    assert_eq!(body.len(), 4096);
}

#[test]
fn reads_bounded_native_commands_without_emitting_mutations() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let mut listed = fixture.response(None, None);
    listed["supported"] = json!(true);
    // Longer than any other reply, within the command list's own bound.
    listed["commands"] = json!((0..500)
            .map(|index| json!({"name": format!("skill:c{index}"), "description": "d".repeat(240), "source": "skill"}))
            .collect::<Vec<_>>());
    let mut unsupported = fixture.response(None, None);
    unsupported["supported"] = json!(false);
    unsupported["commands"] = Value::Null;
    let mut contradictory = unsupported.clone();
    contradictory["commands"] = json!([]);
    let mut invalid = listed.clone();
    invalid["commands"] = json!([{"name":"two words","source":"skill"}]);
    let mut missing = listed.clone();
    missing["commands"] = Value::Null;
    let server = fixture.serve(vec![listed, unsupported, contradictory, invalid, missing]);
    let commands = fixture.client.commands().unwrap().unwrap();
    assert_eq!(commands.len(), 500);
    assert_eq!(commands[0].name, "skill:c0");
    assert!(fixture.client.commands().unwrap().is_none());
    for _ in 0..3 {
        assert!(fixture.client.commands().is_err());
    }
    let requests = server.join().unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request["op"] == "commands" && request.as_object().unwrap().len() == 3)
    );
    fixture.no_dispatch();
}

#[test]
fn rejects_stale_nonce_and_unauthorized_answer_without_dispatch() {
    vendetta_layers_testing::serve();
    // A stale question is closed; an answer it does not offer, refused.
    for (nonce, answer, why) in [
        (OTHER_NONCE, selection(), Refusal::Closed),
        (
            NONCE,
            Answer {
                selected_options: vec!["not offered".into()],
                ..selection()
            },
            Refusal::Invalid,
        ),
    ] {
        let fixture = Fixture::new();
        let server = fixture.serve(vec![fixture.response(Some(question()), None)]);
        let error = fixture
            .client
            .answer(nonce, &[answer], false)
            .err()
            .unwrap();
        assert!(rejected(&error));
        assert_eq!(refusal_of(&error), Some(why));
        let requests = server.join().unwrap();
        assert_eq!(requests[0]["op"], "inspect");
        fixture.no_dispatch();
    }
}

#[test]
fn rejects_foreign_and_rejected_responses_without_leaking_payloads() {
    vendetta_layers_testing::serve();
    for field in ["provider", "pid", "process_start", "session_id", "error"] {
        let fixture = Fixture::new();
        let mut response = fixture.response(Some(question()), None);
        if field == "error" {
            response["ok"] = json!(false);
            response["error"] = json!("private-payload-marker");
        } else {
            response["identity"][field] = if field == "pid" {
                json!(1)
            } else {
                json!("private-payload-marker")
            };
        }
        let server = fixture.serve(vec![response]);
        let error = fixture
            .client
            .answer(NONCE, &[selection()], false)
            .err()
            .unwrap();
        assert!(!format!("{error:#}").contains("private-payload-marker"));
        server.join().unwrap();
        fixture.no_dispatch();
    }
}

#[test]
fn requires_acknowledgement_for_answer_and_cancellation() {
    vendetta_layers_testing::serve();
    for cancel in [false, true] {
        for acknowledged in [None, Some(false), Some(true)] {
            let fixture = Fixture::new();
            let server = fixture.serve(vec![
                fixture.response(Some(question()), None),
                fixture.response(None, acknowledged),
            ]);
            let answers = if cancel {
                Vec::new()
            } else {
                vec![selection()]
            };
            let result = fixture.client.answer(NONCE, &answers, cancel);
            assert_eq!(result.is_ok(), acknowledged == Some(true));
            if let Err(error) = result {
                assert!(!rejected(&error));
            }
            let requests = server.join().unwrap();
            assert_eq!(requests[1]["op"], "answer");
            assert_eq!(requests[1]["question_id"], NONCE);
            assert_eq!(requests[1]["cancel"], cancel);
            assert_eq!(requests[1].get("answers").is_none(), cancel);
        }
    }
}

#[test]
fn distinguishes_native_rejection_from_uncertain_mutation_receipts() {
    vendetta_layers_testing::serve();
    for receipt in [
        "rejected",
        "unmarked",
        "not_rejected",
        "internal",
        "unknown_code",
        "no_error",
        "contradictory",
        "question",
        "success",
        "foreign",
        "malformed",
        "missing",
        "terminal",
        "unsent",
        "stopped",
    ] {
        let fixture = Fixture::new();
        let inspection = fixture.response(Some(question()), None);
        let mut response = fixture.response(None, None);
        response["ok"] = json!(false);
        response["error"] = json!("stale_question");
        if receipt != "unmarked" {
            response["rejected"] = json!(receipt != "not_rejected");
        }
        if receipt == "internal" {
            response["error"] = json!("internal");
        }
        if receipt == "unknown_code" {
            response["error"] = json!("private-payload-marker");
        }
        if receipt == "no_error" {
            response.as_object_mut().unwrap().remove("error");
        }
        if receipt == "question" {
            response["question"] = serde_json::to_value(question()).unwrap();
        }
        if receipt == "success" {
            response["ok"] = json!(true);
            response.as_object_mut().unwrap().remove("error");
        }
        if receipt == "contradictory" {
            response["submitted"] = json!(true);
        }
        if receipt == "foreign" {
            response["identity"]["session_id"] = json!("another-session");
        }
        if receipt == "unsent" {
            response["error"] = json!("terminal_draft");
        }
        if receipt == "terminal" {
            response["error"] = json!("terminal_prompt");
            response["rejected"] = json!(false);
        }
        if receipt == "stopped" {
            response["error"] = json!("stopped");
            response["rejected"] = json!(true);
        }
        let mut first = serde_json::to_vec(&inspection).unwrap();
        first.push(b'\n');
        let mut second = match receipt {
            "malformed" => b"{bad-json}".to_vec(),
            "missing" => Vec::new(),
            _ => serde_json::to_vec(&response).unwrap(),
        };
        if receipt != "missing" {
            second.push(b'\n');
        }
        let mut responses = vec![first, second];
        if receipt == "missing" {
            // Its next helper asks nothing any more.
            responses.push(serde_json::to_vec(&fixture.response(None, None)).unwrap());
            responses[2].push(b'\n');
        }
        let server = fixture.serve_bytes(responses);
        let error = fixture
            .client
            .answer(NONCE, &[selection()], false)
            .err()
            .unwrap();
        assert_eq!(rejected(&error), receipt == "rejected");
        assert_eq!(
            error.downcast_ref::<InputBlockReason>() == Some(&InputBlockReason::TerminalDraft),
            receipt == "unsent"
        );
        // Dispatched, and waiting on a dialog in the terminal: told as such.
        assert_eq!(
            error.downcast_ref::<InputBlockReason>() == Some(&InputBlockReason::TerminalPrompt),
            receipt == "terminal"
        );
        assert_eq!(
            error.downcast_ref::<InputBlockReason>() == Some(&InputBlockReason::Stopped),
            receipt == "stopped"
        );
        let requests = server.join().unwrap();
        assert_eq!(requests[1]["op"], "answer");
    }
}

#[test]
fn classifies_missing_question_and_invalid_cancel_as_preflight_rejections() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let server = fixture.serve(vec![fixture.response(None, None)]);
    let error = fixture
        .client
        .answer(NONCE, &[selection()], false)
        .err()
        .unwrap();
    assert!(rejected(&error));
    // No question open: it closed.
    assert_eq!(refusal_of(&error), Some(Refusal::Closed));
    server.join().unwrap();
    fixture.no_dispatch();
    let error = fixture
        .client
        .answer(NONCE, &[selection()], true)
        .err()
        .unwrap();
    assert!(rejected(&error));
    assert_eq!(refusal_of(&error), Some(Refusal::Invalid));
    fixture.no_dispatch();
}

#[test]
fn rejects_malformed_and_unbounded_inspection_before_any_answer() {
    vendetta_layers_testing::serve();
    for bytes in [b"{not-json}\n".to_vec(), vec![b'x'; MAX_RESPONSE_BYTES + 1]] {
        let fixture = Fixture::new();
        let server = fixture.serve_bytes(vec![bytes]);
        assert!(fixture.client.answer(NONCE, &[selection()], false).is_err());
        server.join().unwrap();
        fixture.no_dispatch();
    }
    let fixture = Fixture::new();
    let mut question = question();
    question.questions[0].question = "q".repeat(MAX_QUESTION_BYTES);
    let server = fixture.serve(vec![fixture.response(Some(question), None)]);
    assert!(fixture.client.answer(NONCE, &[selection()], false).is_err());
    server.join().unwrap();
    fixture.no_dispatch();
}

#[test]
fn rejects_insecure_paths_and_stale_processes_before_connecting() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    fs::set_permissions(
        fixture.client.socket_path(),
        fs::Permissions::from_mode(0o660),
    )
    .unwrap();
    assert!(fixture.client.inspect().is_err());
    fixture.no_dispatch();
    fs::set_permissions(
        fixture.client.socket_path(),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::set_permissions(&fixture.client.directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(fixture.client.inspect().is_err());
    fixture.no_dispatch();
    fs::set_permissions(&fixture.client.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let mut stale = Client::new(&agent(), "0", fixture.client.directory.clone()).unwrap();
    assert!(stale.inspect().is_err());
    stale.identity.process_start = fixture.client.identity.process_start.clone();
    stale.identity.pid = 0;
    assert!(stale.inspect().is_err());
    fixture.no_dispatch();
    assert!(Client::new(&agent(), "../escape", fixture.client.directory.clone()).is_err());
}

#[test]
fn distinguishes_absent_socket_from_symlink_or_regular_file() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let path = fixture.client.socket_path();
    fs::remove_file(&path).unwrap();
    assert!(fixture.client.inspect().unwrap().is_none());
    fs::write(&path, b"not a socket").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(fixture.client.inspect().is_err());
    fs::remove_file(&path).unwrap();
    symlink(fixture.client.directory.join("missing"), &path).unwrap();
    assert!(fixture.client.inspect().is_err());
    fs::remove_file(&path).unwrap();
    let real_directory = fixture.client.directory.with_extension("real");
    fs::rename(&fixture.client.directory, &real_directory).unwrap();
    symlink(&real_directory, &fixture.client.directory).unwrap();
    assert!(fixture.client.inspect().is_err());
    let mut unsupported = agent();
    unsupported.provider = "agy".parse().unwrap();
    assert!(inspect(&unsupported, "invalid").unwrap().is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn verifies_kernel_peer_pid_and_owner() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let (stream, _other) = UnixStream::pair().unwrap();
    let owner = vendetta_protocol_rt::process::uid();
    assert!(verify_peer(&stream, &fixture.client.identity, owner).is_ok());
    assert!(verify_peer(&stream, &fixture.client.identity, owner.wrapping_add(1)).is_err());
    let mut identity = fixture.client.identity;
    identity.pid = identity.pid.wrapping_add(1);
    assert!(verify_peer(&stream, &identity, owner).is_err());
}

#[test]
fn read_deadline_bounds_slow_partial_response() {
    let (reader, mut writer) = UnixStream::pair().unwrap();
    let deadline = Instant::now() + Duration::from_millis(30);
    let sender = vendetta_instance::spawn(move || {
        for _ in 0..20 {
            if writer.write_all(b" ").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let error = read_response(Within::new(&reader, deadline), MAX_RESPONSE_BYTES)
        .err()
        .unwrap();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    drop(reader);
    sender.join().unwrap();
}

fn image() -> Image {
    Image::from_bytes(base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap()).unwrap()
}

#[test]
fn delivers_image_batches_and_caption_with_one_native_acknowledgement() {
    vendetta_layers_testing::serve();
    for count in [1, 2, 10] {
        let fixture = Fixture::new();
        let server = fixture.serve(vec![
            fixture.response(None, None),
            fixture.response(None, Some(true)),
        ]);
        let images: Vec<_> = (0..count)
            .map(|index| {
                let mut bytes = image().bytes().to_vec();
                bytes.push(index);
                Image::from_bytes(bytes).unwrap()
            })
            .collect();
        fixture
            .client
            .send_image(&images, "Caption with \"quotes\"\nand Unicode é", |_| {
                Ok(None)
            })
            .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["op"], "image");
        assert!(requests[1].get("image").is_none());
        let submitted = requests[1]["images"].as_array().unwrap();
        assert_eq!(submitted.len(), images.len());
        for (payload, image) in submitted.iter().zip(&images) {
            assert_eq!(payload["mime_type"], image.mime());
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(payload["data"].as_str().unwrap())
                .unwrap();
            assert_eq!(bytes, image.bytes());
        }
        assert_eq!(
            requests[1]["text"],
            "Caption with \"quotes\"\nand Unicode é"
        );
    }
}

#[test]
fn interrupts_with_one_acknowledgement_and_never_over_a_question() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let server = fixture.serve(vec![
        fixture.response(None, None),
        fixture.response(None, Some(true)),
    ]);
    fixture.client.interrupt(Ends::Any, false).unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["op"], "interrupt");
    assert_eq!(requests[1].as_object().unwrap().len(), 3);

    let fixture = Fixture::new();
    let server = fixture.serve(vec![fixture.response(Some(question()), None)]);
    let error = fixture.client.interrupt(Ends::Any, false).unwrap_err();
    assert!(rejected(&error));
    assert_eq!(
        server.join().unwrap().len(),
        1,
        "nothing sent over a question"
    );

    let fixture = Fixture::new();
    let mut idle = fixture.response(None, None);
    idle["ok"] = json!(false);
    idle["rejected"] = json!(true);
    idle["error"] = json!("idle");
    let server = fixture.serve(vec![fixture.response(None, None), idle]);
    assert!(rejected(
        &fixture.client.interrupt(Ends::Any, false).unwrap_err()
    ));
    server.join().unwrap();

    let fixture = Fixture::new();
    let server = fixture.serve(vec![
        fixture.response(None, None),
        fixture.response(None, None),
    ]);
    let error = fixture.client.interrupt(Ends::Any, false).unwrap_err();
    assert!(
        !rejected(&error),
        "an unacknowledged interrupt is uncertain"
    );
    server.join().unwrap();

    // Send now: the bridge checks its held prompts; the turn took them, so
    // nothing was interrupted.
    let fixture = Fixture::new();
    let mut taken = fixture.response(None, None);
    taken["ok"] = json!(false);
    taken["rejected"] = json!(true);
    taken["error"] = json!("taken");
    let server = fixture.serve(vec![fixture.response(None, None), taken]);
    let error = fixture.client.interrupt(Ends::ForHeld, false).unwrap_err();
    assert!(error.is::<Taken>());
    let requests = server.join().unwrap();
    assert_eq!(requests[1]["op"], "interrupt");
    assert_eq!(requests[1]["held"], true);

    // One that names its turn: another runs, and goes on.
    let fixture = Fixture::new();
    let mut other = fixture.response(None, None);
    other["ok"] = json!(false);
    other["rejected"] = json!(true);
    other["error"] = json!("other_turn");
    let server = fixture.serve(vec![fixture.response(None, None), other]);
    let turn = "a".repeat(32);
    let error = fixture.client.interrupt(Ends::Turn(&turn), true);
    assert!(error.unwrap_err().is::<OtherTurn>());
    let requests = server.join().unwrap();
    assert_eq!(requests[1]["turn"], turn);
    assert_eq!(requests[1]["held"], Value::Null);
}

#[test]
fn rejects_invalid_image_batches_and_captions_before_dispatch() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let mut maximum = image().bytes().to_vec();
    maximum.resize(8 * 1024 * 1024, 0);
    for images in [
        vec![],
        (0..11).map(|_| image()).collect(),
        vec![
            Image::from_bytes(maximum.clone()).unwrap(),
            Image::from_bytes(maximum).unwrap(),
            image(),
        ],
    ] {
        assert!(rejected(
            &fixture
                .client
                .send_image(&images, "", |_| Ok(None))
                .unwrap_err()
        ));
    }
    assert!(rejected(
        &fixture
            .client
            .send_image(&[image()], &"x".repeat(64 * 1024 + 1), |_| Ok(None))
            .unwrap_err()
    ));
    fixture.no_dispatch();
}

#[test]
fn refuses_images_while_question_pending_or_capability_unavailable() {
    vendetta_layers_testing::serve();
    for pending in [true, false] {
        let fixture = Fixture::new();
        let mut response = fixture.response(if pending { Some(question()) } else { None }, None);
        response["images_supported"] = json!(pending);
        let server = fixture.serve(vec![response]);
        assert!(
            fixture
                .client
                .send_image(&[image()], "", |_| Ok(None))
                .is_err()
        );
        server.join().unwrap();
        fixture.no_dispatch();
    }
    let fixture = Fixture::new();
    let server = fixture.serve(vec![
        fixture.response(None, None),
        fixture.response(None, None),
    ]);
    assert!(
        fixture
            .client
            .send_image(&[image(), image()], "", |_| Ok(None))
            .is_err()
    );
    server.join().unwrap();
}

/// A native bridge's socket where the worker looks for the agent's: this
/// test process's own state folder.
fn at_the_agents_socket() -> Fixture {
    let root = directory().unwrap();
    fs::create_dir_all(&root).unwrap();
    for folder in [root.parent().unwrap(), root.as_path()] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let agent = agent();
    let client = Client::new(
        &agent,
        &crate::agents::discovery::process_start(agent.pid),
        root,
    )
    .unwrap();
    let _ = fs::remove_file(client.socket_path());
    let listener = UnixListener::bind(client.socket_path()).unwrap();
    fs::set_permissions(client.socket_path(), fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    Fixture {
        _directory: vendetta_layers_testing::tempdir().unwrap(),
        client,
        listener,
    }
}

#[test]
fn the_owner_answers_each_open_permission_dialog_once() {
    vendetta_layers_testing::serve();
    let fixture = at_the_agents_socket();
    let agent = agent();
    let start = crate::agents::discovery::process_start(agent.pid);
    let open = json!({
        "id": NONCE, "tool": "bash", "input": {"command": "touch marker"},
        "full": {"command": "touch marker\necho owned"}, "reason": null,
    });
    let subagents = json!({"id": OTHER_NONCE, "tool": "bash", "input": {}, "agent": "Review"});
    let with = |approvals: Value, submitted: Option<bool>| {
        let mut response = fixture.response(None, submitted);
        response["approvals"] = approvals;
        response
    };

    let host = crate::agents::any_terminal_tests::Stub::new(None);
    // Read for the apps: the call and its command whole.
    let server = fixture.serve(vec![with(json!([open, subagents]), None)]);
    let approvals = read_approvals(&agent, &start).unwrap();
    server.join().unwrap();
    assert_eq!(approvals.len(), 2);
    assert_eq!(approvals[1].agent.as_deref(), Some("Review"));
    let approval = &approvals[0];
    assert_eq!(approval.tool, "bash");
    assert_eq!(approval.input["command"], "touch marker");
    assert_eq!(approval.full["command"], "touch marker\necho owned");

    // Allowed, and denied: each sent once the dialog still is the one shown.
    for (id, allow) in [(NONCE, true), (OTHER_NONCE, false)] {
        let server = fixture.serve(vec![
            with(json!([open, subagents]), None),
            with(json!([]), Some(true)),
        ]);
        approve(&agent, &start, (None, &host), id, allow, None, false).unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests[1]["op"], "approve");
        assert_eq!(requests[1]["approval_id"], id);
        assert_eq!(requests[1]["allow"], allow);
    }

    // A plan its bridge can only show is approved in the agent's terminal: refused, nothing
    // typed, where it has none.
    let mut plan = open.clone();
    plan["plan"] = json!("# Plan");
    plan["typed"] = json!("default");
    let mut shown = with(json!([]), None);
    shown["ok"] = json!(false);
    shown["rejected"] = json!(false);
    shown["error"] = json!("terminal_prompt");
    let server = fixture.serve(vec![with(json!([plan]), None), shown]);
    let error = approve(&agent, &start, (None, &host), NONCE, true, None, false).unwrap_err();
    assert_eq!(refusal_of(&error), Some(Refusal::Unreachable), "{error:#}");
    server.join().unwrap();

    // Closed, or only another dialog open: refused, nothing sent.
    for current in [json!([]), json!([subagents])] {
        let server = fixture.serve(vec![with(current, None)]);
        let error = approve(&agent, &start, (None, &host), NONCE, true, None, false).unwrap_err();
        assert_eq!(refusal_of(&error), Some(Refusal::Closed));
        assert_eq!(server.join().unwrap().len(), 1);
        fixture.no_dispatch();
    }

    // Unacknowledged: uncertain, never a refusal.
    let server = fixture.serve(vec![with(json!([open]), None), with(json!([open]), None)]);
    let error = approve(&agent, &start, (None, &host), NONCE, true, None, false).unwrap_err();
    assert!(!rejected(&error));
    server.join().unwrap();

    // A dialog the bridge describes badly is never offered.
    let mut bad = open.clone();
    bad["input"]["command"] = json!("touch\u{7}marker");
    let server = fixture.serve(vec![with(json!([bad]), None)]);
    assert!(read_approvals(&agent, &start).is_err());
    server.join().unwrap();
}

#[test]
fn the_sub_agents_a_bridge_lists_are_read_for_the_apps_while_they_work() {
    vendetta_layers_testing::serve();
    let fixture = at_the_agents_socket();
    let agent = agent();
    let start = crate::agents::discovery::process_start(agent.pid);
    let listing = |subagents: Value| {
        let mut response = fixture.response(None, None);
        response["tools"] = json!([]);
        response["subagents"] = subagents;
        response
    };
    let task = json!({
        "id": "Fixture", "description": "Count the files", "status": "running",
        "kind": "task", "model": "openai/fixture", "started_ms": 1_700_000_000_000_i64,
    });
    let server = fixture.serve(vec![listing(json!([task.clone()]))]);
    let (tools, subagents) = read_tools(&agent, &start).unwrap();
    assert_eq!(server.join().unwrap()[0]["op"], "tools");
    assert!(tools.is_empty());
    assert_eq!(subagents.len(), 1);
    let row = &subagents[0];
    assert_eq!(
        (row.id.as_str(), row.description.as_str()),
        ("Fixture", "Count the files")
    );
    assert_eq!(row.kind.as_deref(), Some("task"));
    assert_eq!(row.model.as_deref(), Some("openai/fixture"));
    assert_eq!(row.started_ms, Some(1_700_000_000_000));
    // Once it answered, the bridge lists it no more.
    let server = fixture.serve(vec![listing(json!([]))]);
    assert!(read_tools(&agent, &start).unwrap().1.is_empty());
    server.join().unwrap();
    // One out of bounds is never shown.
    let mut bad = task;
    bad["description"] = json!("");
    let server = fixture.serve(vec![listing(json!([bad]))]);
    assert!(read_tools(&agent, &start).is_err());
    server.join().unwrap();
}

#[test]
fn a_message_its_harness_blocked_or_rejected_never_went() {
    for reason in [InputBlockReason::Stopped, InputBlockReason::TerminalPrompt] {
        assert!(never_went(&reason.into()), "{reason:?}");
    }
    assert!(never_went(&rejection("refused")));
    assert!(never_went(&TerminalOnly("panel".into()).into()));
    assert!(!never_went(&anyhow::anyhow!("outcome is unknown")));
}

#[test]
fn whatever_fails_before_a_byte_is_written_is_refused_and_read_as_no_answer() {
    vendetta_layers_testing::serve();
    let choice = || Operation::Choice {
        model: Some("opus"),
        effort: None,
    };
    let mut fixture = Fixture::new();
    fixture.client.identity.process_start = "0".into();
    assert!(rejected(&fixture.client.send(choice()).err().unwrap()));
    let fixture = Fixture::new();
    let Fixture {
        client,
        listener,
        _directory,
    } = fixture;
    // A bridge that stopped leaves its socket, and one that reloads has none.
    drop(listener);
    assert!(rejected(&client.send(choice()).err().unwrap()));
    // Asking what stands there learns nothing from that.
    assert!(!rejected(&client.exchange(choice()).err().unwrap()));
    fs::remove_file(client.socket_path()).unwrap();
    assert!(rejected(&client.send(choice()).err().unwrap()));
    assert!(client.exchange(choice()).unwrap().is_none());
}

#[test]
fn a_bridge_that_goes_without_an_answer_leaves_the_outcome_unknown() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let server = fixture.serve_bytes(vec![Vec::new()]);
    let error = fixture
        .client
        .send(Operation::Choice {
            model: Some("opus"),
            effort: None,
        })
        .err()
        .unwrap();
    assert!(!rejected(&error), "{error:#}");
    server.join().unwrap();
}

#[test]
fn what_a_replaced_helper_left_unanswered_is_asked_again() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let line = |response: Value| {
        let mut bytes = serde_json::to_vec(&response).unwrap();
        bytes.push(b'\n');
        bytes
    };
    let asked = || line(fixture.response(Some(question()), None));
    // A reading, cut off in the middle of its answer.
    let mut half = asked();
    half.truncate(20);
    let server = fixture.serve_bytes(vec![half, asked()]);
    assert!(
        fixture
            .client
            .inspect()
            .unwrap()
            .unwrap()
            .question
            .is_some()
    );
    assert_eq!(server.join().unwrap().len(), 2);
    // An answer whose question the next helper still asks goes once more...
    let id = question().id;
    let answer = || fixture.client.answer(&id, &[selection()], false);
    let taken = line(fixture.response(None, Some(true)));
    let server = fixture.serve_bytes(vec![asked(), Vec::new(), asked(), taken]);
    answer().unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests[1], requests[3]);
    // ...and one whose question it does not ask is not repeated, its outcome not known.
    let none = line(fixture.response(None, None));
    let server = fixture.serve_bytes(vec![asked(), Vec::new(), none]);
    let error = answer().unwrap_err();
    assert!(error.is::<CutOff>() && !rejected(&error), "{error:#}");
    server.join().unwrap();
    fixture.no_dispatch();
}

/// Its helper went before it answered, or an earlier worker asked: the Mod says what it took back.
#[test]
fn a_prompt_was_withdrawn_when_its_mod_says_so_whatever_the_answer() {
    vendetta_layers_testing::serve();
    for (state, id, withdrawn) in [
        ("cancelled", NONCE, true),
        ("read", NONCE, false),
        ("cancelled", OTHER_NONCE, false),
    ] {
        let fixture = Fixture::new();
        let mut refused = fixture.response(None, None);
        refused["ok"] = json!(false);
        refused["error"] = json!("unavailable");
        refused["rejected"] = json!(true);
        let mut told = fixture.response(None, None);
        told["deliveries"] = json!([{"id": id, "state": state}]);
        let server = fixture.serve(vec![refused, told]);
        let done = fixture.client.withdraw(NONCE);
        assert_eq!(done.is_ok(), withdrawn, "{state} {id}");
        assert!(done.err().is_none_or(|error| rejected(&error)));
        // Asked to once.
        let ops: Vec<Value> = server.join().unwrap();
        assert_eq!(ops[0]["op"], "withdraw");
        assert_eq!(ops[1]["op"], "inspect");
    }
}

/// An agent whose own integration says it shows no conversation takes the
/// message that starts one; one only its process names has said nothing.
#[test]
fn an_agent_that_shows_no_conversation_is_asked_only_when_it_says_so() {
    vendetta_layers_testing::serve();
    let start = crate::agents::discovery::process_start(std::process::id());
    let client = |source: &str| {
        let mut agent = agent();
        agent.session_id.clear();
        agent.source = source.into();
        Client::new(&agent, &start, "/run/interactive".into())
    };
    assert_eq!(client("plugin").unwrap().identity.session_id, "");
    assert!(client("process").is_err());
}

/// What an agent runs has ended only once its bridge says so, or that it has
/// none: one that shows another conversation by now, cannot be asked, or fails
/// has ended nothing.
#[test]
fn work_has_ended_only_once_the_bridge_says_so() {
    vendetta_layers_testing::serve();
    let answered = |submitted: Option<bool>, error: Option<&str>| {
        let fixture = Fixture::new();
        let mut response = fixture.response(None, submitted);
        if let Some(error) = error {
            response["ok"] = json!(false);
            response["error"] = json!(error);
            response["rejected"] = json!(error != "internal");
        }
        let server = fixture.serve(vec![response]);
        let ended = fixture.client.end().is_ok();
        assert_eq!(server.join().unwrap()[0]["op"], "end");
        ended
    };
    assert!(answered(Some(true), None));
    assert!(answered(None, Some("unsupported")));
    assert!(!answered(None, None));
    for error in ["stale_identity", "unavailable", "busy", "internal"] {
        assert!(!answered(None, Some(error)), "{error}");
    }
    let fixture = Fixture::new();
    fs::remove_file(fixture.client.socket_path()).unwrap();
    assert!(fixture.client.end().is_err(), "no bridge");
}

#[test]
fn a_live_read_says_what_is_new_and_a_bridge_without_one_is_not_asked_twice() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let line = |more: Value| {
        let mut response = fixture.response(None, None);
        response
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let mut bytes = serde_json::to_vec(&response).unwrap();
        bytes.push(b'\n');
        bytes
    };
    let read = |answers| {
        let server = fixture.serve_bytes(answers);
        let live = (fixture.client).live(Some("k.0.1.1.3".into()), Duration::from_millis(20));
        (live.unwrap(), server.join().unwrap())
    };
    let new = json!({"block":"k.1","at":3,"text":"lo","source":"row"});
    let (live, asked) = read(vec![line(
        json!({"supported":true,"cursor":"k.0.2.1.5","reset":false,"blocks":[new]}),
    )]);
    assert_eq!(
        (&asked[0]["op"], &asked[0]["after"], &asked[0]["wait_ms"]),
        (&json!("live"), &json!("k.0.1.1.3"), &json!(20))
    );
    assert!(live.supported && live.cursor.as_deref() == Some("k.0.2.1.5"));
    assert_eq!(serde_json::to_value(&live.blocks).unwrap(), json!([new]));
    // A helper of the release before hangs up on it, and doesn't say `live` when inspected.
    let (live, asked) = read(vec![Vec::new(), line(json!({}))]);
    assert!(!live.supported);
    assert_eq!((asked.len(), &asked[1]["op"]), (2, &json!("inspect")));
    // A bridge that names it unsupported.
    let refused = json!({"ok":false,"error":"unsupported","rejected":true});
    assert!(!read(vec![line(refused)]).0.supported);
    // The process is in another conversation.
    let gone = json!({"ok":false,"error":"stale_identity","rejected":true});
    let server = fixture.serve_bytes(vec![line(gone)]);
    let error = (fixture.client).live(None, Duration::ZERO).unwrap_err();
    assert!(error.is::<Stale>(), "{error:#}");
    server.join().unwrap();
    // One replaced meanwhile goes on from the same cursor.
    let (live, _) = read(vec![Vec::new(), line(json!({"live":true}))]);
    assert!(live.supported && live.blocks.is_empty());
    assert_eq!(live.cursor.as_deref(), Some("k.0.1.1.3"));
}

#[test]
fn a_bridge_away_as_it_is_replaced_reads_as_not_now() {
    vendetta_layers_testing::serve();
    let fixture = Fixture::new();
    let path = fixture.client.socket_path();
    let away = path.with_extension("away");
    fs::rename(&path, &away).unwrap();
    // Who read along goes on, however long it is away.
    let read = |after: Option<&str>, wait| {
        (fixture.client).live(after.map(str::to_owned), Duration::from_millis(wait))
    };
    let live = read(Some("k.0.1.1.3"), 60).unwrap();
    assert!(live.supported && live.blocks.is_empty() && !live.reset);
    assert_eq!(live.cursor.as_deref(), Some("k.0.1.1.3"));
    // Who only comes then waits for the next one a moment.
    let mut next = fixture.response(None, None);
    next["live"] = json!(true);
    next["supported"] = json!(true);
    let server = fixture.serve(vec![next]);
    let live = std::thread::scope(|scope| {
        let live = scope.spawn(|| read(None, 0));
        fs::rename(&away, &path).unwrap();
        live.join().unwrap().unwrap()
    });
    // It came before the first look, or after.
    assert!(live.supported);
    assert_eq!(server.join().unwrap().len(), 1);
}
