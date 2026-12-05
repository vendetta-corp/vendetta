//! `vendetta-harness-claude talk --system-prompt TEXT [--model M] [--effort E]`:
//! a voice call's model process, one warm Claude print mode for the call,
//! without the user's settings, tools, MCP servers, or sessions.
//! It reads `{"type":"turn","id":N,"text":"…"}` lines and answers each with
//! `{"type":"text","id":N,"text":"…"}` lines, then `{"type":"end","id":N}`. A
//! turn that comes while another is answered interrupts it, so its `end` comes
//! early, and starts once Claude has settled. History is Claude's, in memory.
//! Claude starts its session only with its first message, which takes seconds,
//! so a warm-up message goes at once; its answer is dropped, and a turn that
//! comes meanwhile starts after it.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
};

/// The longest line read, from the caller or from Claude.
const MAX_LINE: u64 = 256 * 1024;

pub(crate) fn run(arguments: &[String]) -> Result<()> {
    let program =
        crate::complete::program(std::env::var(vendetta_harness::install::PROGRAM_ENV).ok())?;
    let mut child = Command::new(&program[0])
        .args(&program[1..])
        .args(claude_arguments(arguments)?)
        .env_remove(vendetta_harness::install::PROGRAM_ENV)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Claude Code could not start")?;
    let mut claude = child.stdin.take().context("Claude's input")?;
    let events = child.stdout.take().context("Claude's output")?;
    let (send, received) = mpsc::channel();
    let from_caller = send.clone();
    std::thread::spawn(move || {
        let _ = lines(std::io::stdin().lock(), |line| {
            from_caller.send(Input::Caller(line)).is_ok()
        });
        let _ = from_caller.send(Input::CallerClosed);
    });
    std::thread::spawn(move || {
        let read = lines(events, |line| send.send(Input::Claude(line)).is_ok());
        let _ = send.send(Input::ClaudeClosed(read.err().map(|e| format!("{e:#}"))));
    });
    let mut talk = Talk::default();
    let mut out = std::io::stdout().lock();
    let warm = talk.warm();
    writeln!(claude, "{warm}")
        .and_then(|()| claude.flush())
        .context("Claude stopped reading")?;
    let ended = loop {
        let sends = match received.recv() {
            Ok(Input::Caller(line)) => talk.caller(&line)?,
            Ok(Input::Claude(line)) => talk.claude(&line),
            Ok(Input::CallerClosed) => break Ok(()),
            Ok(Input::ClaudeClosed(why)) => {
                break Err(anyhow::anyhow!(
                    "Claude Code ended{}",
                    why.map(|why| format!(": {why}")).unwrap_or_default()
                ));
            }
            Err(_) => break Err(anyhow::anyhow!("Claude Code ended")),
        };
        for send in sends {
            match send {
                Send::Claude(line) => writeln!(claude, "{line}")
                    .and_then(|()| claude.flush())
                    .context("Claude stopped reading")?,
                Send::Caller(line) => {
                    writeln!(out, "{line}")?;
                    out.flush()?;
                }
            }
        }
    };
    drop(claude);
    let _ = child.kill();
    let _ = child.wait();
    ended
}

/// Claude's print mode reading prompts as stream-json, with the instructions,
/// model and effort `talk` was given.
fn claude_arguments(arguments: &[String]) -> Result<Vec<String>> {
    let mut claude = crate::complete::print_mode();
    claude.extend(["--input-format".into(), "stream-json".into()]);
    let mut instructed = false;
    let mut arguments = arguments.iter();
    while let Some(flag) = arguments.next() {
        let value = arguments
            .next()
            .with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--model" | "--effort" => {}
            "--system-prompt" => instructed = true,
            _ => bail!("Unknown option {flag}: talk takes --system-prompt, --model and --effort"),
        }
        claude.extend([flag.clone(), value.clone()]);
    }
    ensure!(instructed, "talk needs --system-prompt");
    Ok(claude)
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
    Claude(String),
    ClaudeClosed(Option<String>),
}

/// A line to write: to Claude's input, or to the caller.
#[derive(Debug, PartialEq)]
enum Send {
    Claude(String),
    Caller(String),
}

/// What the warm-up asks; its answer is never passed on.
const WARM_UP: &str = "(Connection check before the call starts: answer only <skip/>.)";

/// Which turn Claude answers, and the one that waits for it to settle.
#[derive(Default)]
struct Talk {
    warming: bool,
    answering: Option<u64>,
    interrupted: bool,
    next: Option<(u64, String)>,
    requests: u64,
}

impl Talk {
    /// A line from the caller: a turn starts now, or once the one Claude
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
        if self.warming {
            self.next = Some((id, text.to_owned()));
            return Ok(sends);
        }
        if self.answering.is_none() {
            sends.push(self.start(id, text));
            return Ok(sends);
        }
        self.next = Some((id, text.to_owned()));
        if !self.interrupted {
            self.interrupted = true;
            self.requests += 1;
            sends.push(Send::Claude(
                json!({"type": "control_request", "request_id": format!("talk-{}", self.requests),
                    "request": {"subtype": "interrupt"}})
                .to_string(),
            ));
        }
        Ok(sends)
    }

    /// The warm-up message, sent once at start.
    fn warm(&mut self) -> String {
        self.warming = true;
        json!({"type": "user", "message": {"role": "user", "content": WARM_UP}}).to_string()
    }

    /// A line of Claude's stream: the answer's text, or its turn's end.
    fn claude(&mut self, line: &str) -> Vec<Send> {
        if self.warming {
            if !serde_json::from_str::<Value>(line).is_ok_and(|event| event["type"] == "result") {
                return Vec::new();
            }
            self.warming = false;
            return self
                .next
                .take()
                .map(|(id, text)| vec![self.start(id, &text)])
                .unwrap_or_default();
        }
        let Some(id) = self.answering else {
            return Vec::new();
        };
        if let Some(text) = crate::complete::delta(line) {
            if self.interrupted {
                return Vec::new();
            }
            return vec![Send::Caller(
                json!({"type": "text", "id": id, "text": text}).to_string(),
            )];
        }
        let settled =
            serde_json::from_str::<Value>(line).is_ok_and(|event| event["type"] == "result");
        if !settled {
            return Vec::new();
        }
        self.answering = None;
        self.interrupted = false;
        let mut sends = vec![end(id)];
        if let Some((id, text)) = self.next.take() {
            sends.push(self.start(id, &text));
        }
        sends
    }

    fn start(&mut self, id: u64, text: &str) -> Send {
        self.answering = Some(id);
        Send::Claude(
            json!({"type": "user", "message": {"role": "user", "content": text}}).to_string(),
        )
    }
}

fn end(id: u64) -> Send {
    Send::Caller(json!({"type": "end", "id": id}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: u64, text: &str) -> String {
        json!({"type": "turn", "id": id, "text": text}).to_string()
    }

    fn delta(text: &str) -> String {
        json!({"type":"stream_event","event":{"delta":{"type":"text_delta","text":text}}})
            .to_string()
    }

    fn caller(line: &Value) -> Send {
        Send::Caller(line.to_string())
    }

    const RESULT: &str = r#"{"type":"result","subtype":"success"}"#;

    #[test]
    fn a_turn_is_answered_as_claude_writes_and_ends_with_its_result() {
        let mut talk = Talk::default();
        let sends = talk.caller(&turn(1, "Hi")).unwrap();
        assert_eq!(
            sends,
            vec![Send::Claude(
                json!({"type":"user","message":{"role":"user","content":"Hi"}}).to_string()
            )]
        );
        assert!(
            talk.claude(r#"{"type":"system","subtype":"init"}"#)
                .is_empty()
        );
        assert_eq!(
            talk.claude(&delta("Hello")),
            vec![caller(&json!({"type":"text","id":1,"text":"Hello"}))]
        );
        let thinking = json!({"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"x"}}});
        assert!(talk.claude(&thinking.to_string()).is_empty());
        assert_eq!(
            talk.claude(RESULT),
            vec![caller(&json!({"type":"end","id":1}))]
        );
        // Nothing answers between turns.
        assert!(talk.claude(&delta("stray")).is_empty());
    }

    #[test]
    fn a_new_turn_interrupts_the_answer_and_starts_once_claude_settles() {
        let mut talk = Talk::default();
        talk.caller(&turn(1, "Long")).unwrap();
        talk.claude(&delta("One"));
        let sends = talk.caller(&turn(2, "Stop")).unwrap();
        assert_eq!(sends.len(), 1);
        let Send::Claude(interrupt) = &sends[0] else {
            panic!("{sends:?}")
        };
        assert!(
            interrupt.contains(r#""subtype":"interrupt""#),
            "{interrupt}"
        );
        // The interrupted answer's remaining text is dropped.
        assert!(talk.claude(&delta("Two")).is_empty());
        // A third turn before Claude settles replaces the second, which ends unanswered,
        // and asks for no second interrupt.
        assert_eq!(
            talk.caller(&turn(3, "Wait")).unwrap(),
            vec![caller(&json!({"type":"end","id":2}))]
        );
        assert_eq!(
            talk.claude(r#"{"type":"result","subtype":"error_during_execution"}"#),
            vec![
                caller(&json!({"type":"end","id":1})),
                Send::Claude(
                    json!({"type":"user","message":{"role":"user","content":"Wait"}}).to_string()
                ),
            ]
        );
        assert_eq!(
            talk.claude(&delta("OK")),
            vec![caller(&json!({"type":"text","id":3,"text":"OK"}))]
        );
    }

    #[test]
    fn the_warm_up_is_never_answered_and_a_turn_meanwhile_starts_after_it() {
        let mut talk = Talk::default();
        assert!(talk.warm().contains("<skip/>"));
        assert!(talk.caller(&turn(1, "Early")).unwrap().is_empty());
        assert!(talk.claude(&delta("<skip/>")).is_empty());
        assert_eq!(
            talk.claude(RESULT),
            vec![Send::Claude(
                json!({"type":"user","message":{"role":"user","content":"Early"}}).to_string()
            )]
        );
        assert_eq!(
            talk.claude(&delta("Hi")),
            vec![caller(&json!({"type":"text","id":1,"text":"Hi"}))]
        );
    }

    #[test]
    fn a_line_that_is_no_turn_is_refused() {
        let mut talk = Talk::default();
        assert!(talk.caller("hello").is_err());
        assert!(talk.caller(r#"{"type":"turn","text":"x"}"#).is_err());
    }

    #[test]
    fn claude_reads_stream_json_with_nothing_of_the_users() {
        let arguments = |given: &[&str]| {
            claude_arguments(&given.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>())
        };
        let claude = arguments(&["--system-prompt", "Be brief.", "--model", "haiku"]).unwrap();
        for pair in [
            ["--input-format", "stream-json"],
            ["--output-format", "stream-json"],
            ["--setting-sources", ""],
            ["--tools", ""],
            ["--system-prompt", "Be brief."],
            ["--model", "haiku"],
        ] {
            assert!(claude.windows(2).any(|window| window == pair), "{pair:?}");
        }
        assert!(claude.contains(&"--no-session-persistence".to_owned()));
        assert!(arguments(&["--model", "haiku"]).is_err());
        assert!(arguments(&["--tools", "Bash", "--system-prompt", "x"]).is_err());
    }
}
