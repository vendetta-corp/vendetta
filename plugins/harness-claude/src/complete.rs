//! `vendetta-harness-claude complete [--model M] [--effort E]`: one prompt on
//! standard input answered by Claude's print mode, without the user's
//! hooks, plugins, MCP servers, or sessions, which keeps it quick and
//! private. Claude streams events; this prints only the answer's text, as
//! it is written.

use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
};

/// The longest event line read; past it, the answer is refused.
const MAX_LINE: u64 = 256 * 1024;

pub(crate) fn run(arguments: &[String]) -> Result<()> {
    let program = program(std::env::var(vendetta_harness::install::PROGRAM_ENV).ok())?;
    let mut child = Command::new(&program[0])
        .args(&program[1..])
        .args(claude_arguments(arguments)?)
        .env_remove(vendetta_harness::install::PROGRAM_ENV)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Claude Code could not start")?;
    let stdout = child.stdout.take().context("Claude's output")?;
    let printed = print_text(stdout, &mut std::io::stdout().lock());
    let status = child.wait()?;
    printed?;
    ensure!(status.success(), "Claude Code failed");
    Ok(())
}

/// The program the worker runs Claude through, a JSON argv, else claude.
pub(crate) fn program(configured: Option<String>) -> Result<Vec<String>> {
    let Some(configured) = configured else {
        return Ok(vec!["claude".to_owned()]);
    };
    let program: Vec<String> =
        serde_json::from_str(&configured).context("Claude's configured program")?;
    ensure!(
        program.first().is_some_and(|program| !program.is_empty()),
        "Claude's configured program is empty"
    );
    Ok(program)
}

/// Claude's print mode, streamed, with none of the user's settings, tools,
/// MCP servers, or slash commands, then `complete`'s `--model` and `--effort`.
fn claude_arguments(arguments: &[String]) -> Result<Vec<String>> {
    let mut claude = print_mode();
    let mut arguments = arguments.iter();
    while let Some(flag) = arguments.next() {
        let value = arguments
            .next()
            .with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--model" | "--effort" => claude.extend([flag.clone(), value.clone()]),
            _ => bail!("Unknown option {flag}: complete takes --model and --effort"),
        }
    }
    Ok(claude)
}

/// Claude's print mode, streamed as it is written, with none of the user's
/// settings, tools, MCP servers, slash commands, or sessions.
pub(crate) fn print_mode() -> Vec<String> {
    [
        "-p",
        "--no-session-persistence",
        "--tools",
        "",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        // Streamed, so reading starts with the first sentence.
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ]
    .map(str::to_owned)
    .into()
}

/// Each text delta of Claude's stream-json `events`, written to `out` as it comes.
fn print_text(events: impl Read, out: &mut impl Write) -> Result<()> {
    let mut reader = BufReader::new(events);
    loop {
        let mut line = Vec::new();
        let read = (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        ensure!(
            read < MAX_LINE as usize || line.ends_with(b"\n"),
            "Claude wrote an event past {MAX_LINE} bytes"
        );
        if let Some(text) = delta(&String::from_utf8_lossy(&line)) {
            out.write_all(text.as_bytes())?;
            out.flush()?;
        }
    }
}

/// The answer text a stream-json event adds, if any.
pub(crate) fn delta(line: &str) -> Option<String> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    let delta = &event["event"]["delta"];
    (event["type"] == "stream_event" && delta["type"] == "text_delta")
        .then(|| delta["text"].as_str().map(str::to_owned))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_answers_text_deltas_are_printed() {
        let events = [
            serde_json::json!({"type":"system","subtype":"init"}),
            serde_json::json!({"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Hello "}}}),
            serde_json::json!({"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"PRIVATE"}}}),
            serde_json::json!({"type":"stream_event","event":{"delta":{"type":"text_delta","text":"there."}}}),
            serde_json::json!({"type":"result","result":"Hello there."}),
        ]
        .iter()
        .map(|event| format!("{event}\n"))
        .collect::<String>()
            + "not json\n";
        let mut out = Vec::new();
        print_text(events.as_bytes(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "Hello there.");
    }

    #[test]
    fn claude_runs_print_mode_streamed_with_nothing_of_the_users() {
        let arguments = |given: &[&str]| {
            claude_arguments(
                &given
                    .iter()
                    .map(|part| (*part).to_owned())
                    .collect::<Vec<_>>(),
            )
        };
        let claude = arguments(&["--model", "haiku", "--effort", "low"]).unwrap();
        assert_eq!(claude[0], "-p");
        for pair in [
            ["--output-format", "stream-json"],
            ["--setting-sources", ""],
            ["--tools", ""],
        ] {
            assert!(claude.windows(2).any(|window| window == pair), "{pair:?}");
        }
        for flag in [
            "--include-partial-messages",
            "--strict-mcp-config",
            "--no-session-persistence",
        ] {
            assert!(claude.contains(&flag.to_owned()), "{flag}");
        }
        assert!(claude.ends_with(&[
            "--model".into(),
            "haiku".into(),
            "--effort".into(),
            "low".into()
        ]));
        assert!(arguments(&["--model"]).is_err());
        assert!(arguments(&["--tools", "Bash"]).is_err());
    }

    #[test]
    fn the_configured_program_runs_in_place_of_claude() {
        assert_eq!(program(None).unwrap(), ["claude"]);
        assert_eq!(
            program(Some(r#"["/opt/b/claude1","--lead"]"#.into())).unwrap(),
            ["/opt/b/claude1", "--lead"]
        );
        for bad in ["[]", r#"[""]"#, "claude1"] {
            assert!(program(Some(bad.into())).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_unbounded_event_is_refused() {
        let long = "x".repeat(MAX_LINE as usize + 1);
        assert!(print_text(long.as_bytes(), &mut Vec::new()).is_err());
    }
}
