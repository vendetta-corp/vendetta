//! `vendetta-harness-omp talk` as a process, over a stand-in omp in RPC
//! mode: the worker's configured program runs with omp's RPC arguments, turns
//! stream and end, a new turn ends the one answered, and closing input ends
//! it. Real omp's events: `tests/omp_talk.py` (tier real).

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

/// Answers each prompt with its text, or, for one saying "slow", one delta
/// and nothing more until it is aborted.
const STAND_IN: &str = r#"
import json, sys
open(sys.argv[1], "w").write(json.dumps(sys.argv[2:]))
answering = None
def say(event):
    print(json.dumps(event), flush=True)
def delta(text):
    say({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": text}})
for line in sys.stdin:
    message = json.loads(line)
    if message["type"] == "prompt":
        answering = message["id"]
        delta("Heard: ")
        if "slow" in message["message"]:
            continue
        delta(message["message"] + ".")
        say({"type": "prompt_result", "id": answering, "status": "completed"})
    elif message["type"] == "abort" and answering:
        delta("dropped")
        say({"type": "prompt_result", "id": answering, "status": "aborted"})
"#;

#[test]
fn talk_streams_turns_over_omps_rpc_and_ends_with_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("omp.py");
    std::fs::write(&script, STAND_IN).unwrap();
    let log = dir.path().join("argv.json");
    let program = json!(["python3", script, log]).to_string();
    let mut talk = Command::new(env!("CARGO_BIN_EXE_vendetta-harness-omp"))
        .args(["talk", "--system-prompt", "OWNED TALK INSTRUCTIONS"])
        .args(["--model", "openai/fixture", "--effort", "off"])
        .env("VENDETTA_HARNESS_PROGRAM", program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = talk.stdin.take().unwrap();
    let output = talk.stdout.take().unwrap();
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if sender
                .send(serde_json::from_str::<Value>(&line).unwrap())
                .is_err()
            {
                break;
            }
        }
    });
    let mut send = move |id: u64, text: &str| {
        writeln!(input, "{}", json!({"type": "turn", "id": id, "text": text})).unwrap();
        input.flush().unwrap();
    };
    let next = || lines.recv_timeout(Duration::from_secs(10)).unwrap();
    let until_end = |id: u64| {
        let mut text = String::new();
        loop {
            let line = next();
            if line["type"] == "end" && line["id"] == id {
                return text;
            }
            assert_eq!(line["type"], "text", "{line}");
            if line["id"] == id {
                text.push_str(line["text"].as_str().unwrap());
            }
        }
    };

    send(1, "hello");
    assert_eq!(until_end(1), "Heard: hello.");
    let argv: Vec<String> = serde_json::from_slice(&std::fs::read(&log).unwrap()).unwrap();
    for flag in [
        "--no-session",
        "--no-tools",
        "--no-extensions",
        "--thinking=off",
    ] {
        assert!(argv.contains(&flag.to_owned()), "{flag} in {argv:?}");
    }
    assert!(argv.starts_with(&["--mode".into(), "rpc".into()]));
    assert!(argv.contains(&"OWNED TALK INSTRUCTIONS\n".to_owned()));

    send(2, "slow please");
    assert_eq!(next(), json!({"type": "text", "id": 2, "text": "Heard: "}));
    send(3, "again");
    // Turn 2 ends early, what omp streams after the abort dropped; turn 3
    // is answered after it.
    assert_eq!(until_end(2), "");
    assert_eq!(until_end(3), "Heard: again.");

    drop(send);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = talk.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            talk.kill().unwrap();
            panic!("closing its input did not end talk");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "{status}");
}
