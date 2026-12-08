//! `vendetta-harness-omp talk --system-prompt TEXT [--model M] [--effort E]`:
//! a voice call's model process, one omp in RPC mode for the call, without
//! the user's session files, tools, extensions, skills, or rules.
//! It reads `{"type":"turn","id":N,"text":"…"}` lines and answers each with
//! `{"type":"text","id":N,"text":"…"}` lines, then `{"type":"end","id":N}`. A
//! turn that comes while another is answered aborts it, so its `end` comes
//! early, and starts once omp has settled it. History is omp's, in memory.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
};

/// The longest line read, from the caller or from omp.
const MAX_LINE: u64 = 4 * 1024 * 1024;

pub(crate) fn run(arguments: &[String]) -> Result<()> {
    let program = program(std::env::var(vendetta_harness::install::PROGRAM_ENV).ok())?;
    let mut child = Command::new(&program[0])
        .args(&program[1..])
        .args(omp_arguments(arguments)?)
        .env_remove(vendetta_harness::install::PROGRAM_ENV)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("omp could not start")?;
    let mut omp = child.stdin.take().context("omp's input")?;
    let events = child.stdout.take().context("omp's output")?;
    let (send, received) = mpsc::channel();
    let from_caller = send.clone();
    std::thread::spawn(move || {
        let _ = lines(std::io::stdin().lock(), |line| {
            from_caller.send(Input::Caller(line)).is_ok()
        });
        let _ = from_caller.send(Input::CallerClosed);
    });
    std::thread::spawn(move || {
        let read = lines(events, |line| send.send(Input::Omp(line)).is_ok());
        let _ = send.send(Input::OmpClosed(read.err().map(|e| format!("{e:#}"))));
    });
    let mut talk = Talk::default();
    let mut out = std::io::stdout().lock();
    let ended = loop {
        let sends = match received.recv() {
            Ok(Input::Caller(line)) => talk.caller(&line)?,
            Ok(Input::Omp(line)) => talk.omp(&line),
            Ok(Input::CallerClosed) => break Ok(()),
            Ok(Input::OmpClosed(why)) => {
                break Err(anyhow::anyhow!(
                    "omp ended{}",
                    why.map(|why| format!(": {why}")).unwrap_or_default()
                ));
            }
            Err(_) => break Err(anyhow::anyhow!("omp ended")),
        };
        for send in sends {
            match send {
                Send::Omp(line) => writeln!(omp, "{line}")
                    .and_then(|()| omp.flush())
                    .context("omp stopped reading")?,
                Send::Caller(line) => {
                    writeln!(out, "{line}")?;
                    out.flush()?;
                }
            }
        }
    };
    drop(omp);
    let _ = child.kill();
    let _ = child.wait();
    ended
}

/// The program the worker's config runs omp through, else omp.
fn program(configured: Option<String>) -> Result<Vec<String>> {
    let Some(configured) = configured else {
        return Ok(vec!["omp".to_owned()]);
    };
    let program: Vec<String> =
        serde_json::from_str(&configured).context("omp's configured program")?;
    ensure!(
        program.first().is_some_and(|program| !program.is_empty()),
        "omp's configured program is empty"
    );
    Ok(program)
}

/// omp's RPC mode with nothing of the user's but its logins and models, with
/// the instructions, model and effort `talk` was given.
fn omp_arguments(arguments: &[String]) -> Result<Vec<String>> {
    let mut omp: Vec<String> = [
        "--mode",
        "rpc",
        "--no-session",
        "--no-tools",
        "--no-extensions",
        "--no-skills",
        "--no-rules",
        "--no-lsp",
        "--no-title",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut instructed = false;
    let mut arguments = arguments.iter();
    while let Some(flag) = arguments.next() {
        let value = arguments
            .next()
            .with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--model" => omp.extend(["--model".into(), value.clone()]),
            "--effort" => omp.push(format!("--thinking={value}")),
            "--system-prompt" => {
                instructed = true;
                // omp reads a one-line value naming a file as that file: a
                // newline keeps the instructions text.
                let text = if value.contains('\n') {
                    value.clone()
                } else {
                    format!("{value}\n")
                };
                omp.extend(["--system-prompt".into(), text]);
            }
            _ => bail!("Unknown option {flag}: talk takes --system-prompt, --model and --effort"),
        }
    }
    ensure!(instructed, "talk needs --system-prompt");
    Ok(omp)
}

/// Each line of `from`, bounded, until it ends or `each` says stop.
fn lines(from: impl Read, mut each: impl FnMut(String) -> bool) -> Result<()> {
    let mut reader = BufReader::new(from);
    loop {
        let mut line = Vec::new();
        let read = (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        ensure!(
            read < MAX_LINE as usize || line.ends_with(b"\n"),
            "a line past {MAX_LINE} bytes"
        );
        if !each(String::from_utf8_lossy(&line).trim_end().to_owned()) {
            return Ok(());
        }
    }
}

enum Input {
    Caller(String),
    CallerClosed,
    Omp(String),
    OmpClosed(Option<String>),
}

/// A line to write: to omp's input, or to the caller.
#[derive(Debug, PartialEq)]
enum Send {
    Omp(String),
    Caller(String),
}

/// Which turn omp answers, and the one that waits for it to settle.
#[derive(Default)]
struct Talk {
    answering: Option<u64>,
    aborted: bool,
    next: Option<(u64, String)>,
    aborts: u64,
}

impl Talk {
    /// A line from the caller: a turn starts now, or once the one omp
    /// answers settles, which it is asked to at once.
    fn caller(&mut self, line: &str) -> Result<Vec<Send>> {
        let turn: Value = serde_json::from_str(line).context("a turn is a JSON line")?;
        let (Some("turn"), Some(id), Some(text)) = (
            turn["type"].as_str(),
            turn["id"].as_u64(),
            turn["text"].as_str(),
        ) else {
            bail!("a turn is {{\"type\":\"turn\",\"id\":N,\"text\":\"…\"}}");
        };
        let mut sends = Vec::new();
        // A turn that never started ends unanswered.
        if let Some((waiting, _)) = self.next.take() {
            sends.push(end(waiting));
        }
        if self.answering.is_none() {
            sends.push(self.start(id, text));
            return Ok(sends);
        }
        self.next = Some((id, text.to_owned()));
        if !self.aborted {
            self.aborted = true;
            self.aborts += 1;
            sends.push(Send::Omp(
                json!({"type": "abort", "id": format!("talk-abort-{}", self.aborts)}).to_string(),
            ));
        }
        Ok(sends)
    }

    fn start(&mut self, id: u64, text: &str) -> Send {
        self.answering = Some(id);
        self.aborted = false;
        Send::Omp(json!({"type": "prompt", "id": id.to_string(), "message": text}).to_string())
    }

    /// A line of omp's events: the answer's text, or its prompt's end.
    fn omp(&mut self, line: &str) -> Vec<Send> {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let Some(id) = self.answering else {
            return Vec::new();
        };
        let mine = event["id"].as_str() == Some(id.to_string().as_str());
        match event["type"].as_str() {
            Some("message_update") if !self.aborted => {
                let delta = &event["assistantMessageEvent"];
                match (delta["type"].as_str(), delta["delta"].as_str()) {
                    (Some("text_delta"), Some(text)) if !text.is_empty() => vec![Send::Caller(
                        json!({"type": "text", "id": id, "text": text}).to_string(),
                    )],
                    _ => Vec::new(),
                }
            }
            // Settled: answered, aborted, or failed.
            Some("prompt_result") if mine => self.settled(id),
            Some("response") if mine && event["success"] == false => self.settled(id),
            _ => Vec::new(),
        }
    }

    fn settled(&mut self, id: u64) -> Vec<Send> {
        self.answering = None;
        self.aborted = false;
        let mut sends = vec![end(id)];
        if let Some((next, text)) = self.next.take() {
            sends.push(self.start(next, &text));
        }
        sends
    }
}

fn end(id: u64) -> Send {
    Send::Caller(json!({"type": "end", "id": id}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(text: &str) -> String {
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": text}})
            .to_string()
    }

    fn caller(sends: &[Send]) -> Vec<Value> {
        sends
            .iter()
            .filter_map(|send| match send {
                Send::Caller(line) => serde_json::from_str(line).ok(),
                Send::Omp(_) => None,
            })
            .collect()
    }

    fn omp(sends: &[Send]) -> Vec<Value> {
        sends
            .iter()
            .filter_map(|send| match send {
                Send::Omp(line) => serde_json::from_str(line).ok(),
                Send::Caller(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_turn_is_answered_then_ends() {
        let mut talk = Talk::default();
        let sent = talk
            .caller(r#"{"type":"turn","id":1,"text":"Hello"}"#)
            .unwrap();
        assert_eq!(
            omp(&sent),
            [json!({"type": "prompt", "id": "1", "message": "Hello"})]
        );
        assert_eq!(
            caller(&talk.omp(&delta("Hi "))),
            [json!({"type": "text", "id": 1, "text": "Hi "})]
        );
        let thinking = json!({"type": "message_update",
            "assistantMessageEvent": {"type": "thinking_delta", "delta": "hmm"}});
        assert!(talk.omp(&thinking.to_string()).is_empty());
        assert!(talk.omp(r#"{"type":"agent_end","messages":[]}"#).is_empty());
        assert_eq!(
            caller(&talk.omp(r#"{"type":"prompt_result","id":"1","status":"completed"}"#)),
            [json!({"type": "end", "id": 1})]
        );
        assert!(talk.omp(&delta("late")).is_empty());
    }

    #[test]
    fn a_new_turn_aborts_the_answer_and_starts_once_settled() {
        let mut talk = Talk::default();
        talk.caller(r#"{"type":"turn","id":1,"text":"one"}"#)
            .unwrap();
        let sent = talk
            .caller(r#"{"type":"turn","id":2,"text":"two"}"#)
            .unwrap();
        assert_eq!(omp(&sent)[0]["type"], "abort");
        // A third replaces the second, which ends unanswered; one abort only.
        let sent = talk
            .caller(r#"{"type":"turn","id":3,"text":"three"}"#)
            .unwrap();
        assert_eq!(caller(&sent), [json!({"type": "end", "id": 2})]);
        assert!(omp(&sent).is_empty());
        // What the aborted answer still streams is dropped.
        assert!(talk.omp(&delta("stale")).is_empty());
        let sent = talk.omp(r#"{"type":"prompt_result","id":"1","status":"aborted"}"#);
        assert_eq!(caller(&sent), [json!({"type": "end", "id": 1})]);
        assert_eq!(
            omp(&sent),
            [json!({"type": "prompt", "id": "3", "message": "three"})]
        );
        assert_eq!(
            caller(&talk.omp(&delta("fresh"))),
            [json!({"type": "text", "id": 3, "text": "fresh"})]
        );
    }

    #[test]
    fn a_refused_prompt_ends_its_turn() {
        let mut talk = Talk::default();
        talk.caller(r#"{"type":"turn","id":7,"text":"x"}"#).unwrap();
        assert!(
            talk.omp(r#"{"type":"response","id":"other","success":false}"#)
                .is_empty()
        );
        assert_eq!(
            caller(&talk.omp(r#"{"type":"response","id":"7","command":"prompt","success":false}"#)),
            [json!({"type": "end", "id": 7})]
        );
    }

    #[test]
    fn arguments_keep_instructions_text_and_map_effort() {
        let argv = omp_arguments(&[
            "--system-prompt".into(),
            "Be brief.".into(),
            "--model".into(),
            "openai/fixture".into(),
            "--effort".into(),
            "low".into(),
        ])
        .unwrap();
        assert!(argv.starts_with(&["--mode".into(), "rpc".into()]));
        let at = argv.iter().position(|a| a == "--system-prompt").unwrap();
        assert_eq!(argv[at + 1], "Be brief.\n");
        assert!(argv.contains(&"--thinking=low".to_owned()));
        assert!(omp_arguments(&["--model".into(), "m".into()]).is_err());
        assert!(omp_arguments(&["--tools".into(), "bash".into()]).is_err());
        assert!(talk_needs_value());
    }

    fn talk_needs_value() -> bool {
        omp_arguments(&["--system-prompt".into()]).is_err()
    }
}
