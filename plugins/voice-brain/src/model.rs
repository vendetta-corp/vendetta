//! The call's model process: a harness's `talk_command`, run in an empty
//! private folder, turns written to it as JSON lines by a thread of their
//! own, so a large context never holds the brain up, and its lines read back.

use anyhow::{Context, Result, anyhow};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::Stdio,
    sync::mpsc::{self, Sender},
};
use vendetta_protocol_rt::child::OwnedChild;

/// The longest line the process writes.
const MAX_LINE: u64 = 256 * 1024;

/// What the process wrote.
#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    Text(u64, String),
    End(u64),
    /// It ended, or stopped reading.
    Gone,
}

/// Where turns go: the process, or a stand-in in tests.
pub(crate) trait Turns: Send {
    fn turn(&self, id: u64, text: &str);
}

/// The running process. Dropping it ends it, and the harness it runs.
pub(crate) struct Process {
    _child: OwnedChild,
    input: Sender<String>,
}

impl Process {
    /// Starts `argv` with `env`, each of its lines given to `each`.
    pub(crate) fn start(
        argv: &[String],
        env: &[(String, String)],
        folder: &Path,
        each: impl Fn(Line) + Send + Sync + 'static,
    ) -> Result<Self> {
        std::fs::create_dir_all(folder)?;
        let mut command = std::process::Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(folder)
            // Never an agent: discovery skips processes carrying this marker.
            .env(vendetta_protocol::INTERNAL_ENV, "1")
            .envs(env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = OwnedChild::spawn(&mut command)
            .map_err(|_| anyhow!("the model process could not start"))?;
        let mut stdin = child.stdin.take().context("the model's input")?;
        let stdout = child.stdout.take().context("the model's output")?;
        let each = std::sync::Arc::new(each);
        let (input, lines) = mpsc::channel::<String>();
        let writer = each.clone();
        std::thread::spawn(move || {
            for line in lines {
                if writeln!(stdin, "{line}")
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    writer(Line::Gone);
                    return;
                }
            }
        });
        std::thread::spawn(move || {
            read(stdout, &*each);
            each(Line::Gone);
        });
        Ok(Self {
            _child: child,
            input,
        })
    }
}

impl Turns for Process {
    fn turn(&self, id: u64, text: &str) {
        let _ = self
            .input
            .send(json!({"type": "turn", "id": id, "text": text}).to_string());
    }
}

fn read(output: impl Read, each: &dyn Fn(Line)) {
    let mut reader = BufReader::new(output);
    loop {
        let mut line = Vec::new();
        match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(count) if count > 0 && (count < MAX_LINE as usize || line.ends_with(b"\n")) => {
                if let Some(line) = parse(&String::from_utf8_lossy(&line)) {
                    each(line);
                }
            }
            _ => return,
        }
    }
}

fn parse(line: &str) -> Option<Line> {
    let line: serde_json::Value = serde_json::from_str(line).ok()?;
    let id = line["id"].as_u64()?;
    match line["type"].as_str()? {
        "text" => Some(Line::Text(id, line["text"].as_str()?.to_owned())),
        "end" => Some(Line::End(id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_lines_are_read_as_text_and_ends() {
        assert_eq!(
            parse(r#"{"type":"text","id":3,"text":"Hi"}"#),
            Some(Line::Text(3, "Hi".into()))
        );
        assert_eq!(parse(r#"{"type":"end","id":3}"#), Some(Line::End(3)));
        assert_eq!(parse(r#"{"type":"end"}"#), None);
        assert_eq!(parse("noise"), None);
    }
}
