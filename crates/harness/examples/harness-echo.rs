//! A harness plugin for tests: it serves the harness socket, declares
//! harness `ID` whose agents are the executables `NAMES` (comma-separated),
//! appends what `set_harness` answered, or why it could not serve, to
//! `REPORT`, and serves until its stdin closes, as the supervisor ends plugins.
//!
//! harness-echo ID NAMES REPORT

use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::Arc,
};
use vendetta_harness::{CONTRACT, Harness, wire::*};
use vendetta_protocol::{FinalReference, Profile, ProviderId};

struct Echo(ProviderId);

fn unsupported<T>(call: &str) -> Result<T> {
    bail!("unsupported: the echo harness answers only hello, not {call}")
}

impl Harness for Echo {
    fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            id: self.0.clone(),
            contract: CONTRACT,
            pid: std::process::id(),
        })
    }
    fn locate(&self, _: &SessionRef) -> Result<Option<Located>> {
        unsupported("locate")
    }
    fn messages(&self, _: &MessagesRead) -> Result<Messages> {
        unsupported("messages")
    }
    fn prepare_input(&self, _: &MessagesRead) -> Result<Cursor> {
        unsupported("prepare_input")
    }
    fn progress(&self, _: &ProgressRead) -> Result<Progress> {
        unsupported("progress")
    }
    fn history(&self, _: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
        unsupported("history")
    }
    fn peek(&self, _: &SessionRef) -> Result<Option<Peek>> {
        unsupported("peek")
    }
    fn final_text(&self, _: &FinalReference) -> Result<String> {
        unsupported("final_text")
    }
    fn user_input_since(&self, _: &InputWatch) -> Result<InputSeen> {
        unsupported("user_input_since")
    }
    fn usage(&self, _: &SessionRef) -> Result<Usage> {
        unsupported("usage")
    }
    fn titles(&self, _: &[TitleQuery]) -> Result<Titles> {
        unsupported("titles")
    }
    fn watch(&self, _: &[Watched]) -> Result<()> {
        unsupported("watch")
    }
    fn launch(&self, _: &LaunchRequest) -> Result<Arguments> {
        unsupported("launch")
    }
    fn verify_resume(&self, _: &ResumeTarget) -> Result<()> {
        unsupported("verify_resume")
    }
    fn resume(&self, _: &ResumeTarget) -> Result<Vec<String>> {
        unsupported("resume")
    }
    fn live_commands(&self, _: &Choice) -> Result<Vec<String>> {
        unsupported("live_commands")
    }
    fn models(&self, _: &[String]) -> Result<Vec<String>> {
        unsupported("models")
    }
    fn check_profile(&self, _: &Profile) -> Result<()> {
        unsupported("check_profile")
    }
    fn prepare(&self, _: &Path) -> Result<()> {
        unsupported("prepare")
    }
    fn commands(&self, _: &CommandsRequest) -> Result<CommandList> {
        unsupported("commands")
    }
}

fn main() -> Result<()> {
    vendetta_protocol::exit_on_panic();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [id, names, report] = arguments.as_slice() else {
        bail!("usage: harness-echo ID NAMES REPORT");
    };
    let id = ProviderId::new(id)?;
    let control = std::env::var_os(vendetta_protocol::SOCKET_ENV)
        .context("Run me as a plugin of a worker")?;
    let stream = UnixStream::connect(&control)?;
    // The worker is the control socket's server: the one client the harness answers.
    let (worker, _) = vendetta_protocol::process::peer(&stream)?;
    let client = vendetta_protocol::Client::over(stream, "harness-echo")?;
    let declaration = serde_json::json!({
        "id": id,
        "name": format!("Echo {id}"),
        "icon": {"glyph": "E", "fallback": "Echo", "color": "#336699"},
        "capabilities": [],
        "detect": {"names": names.split(',').collect::<Vec<_>>()},
    });
    // Another plugin serving this id holds its socket: this one never declares.
    let served = vendetta_harness::rpc::serve(Arc::new(Echo(id.clone())), worker);
    let declared = served.and_then(|_| {
        client.call(
            "set_harness",
            serde_json::json!({ "declaration": declaration }),
        )
    });
    let answer = match declared {
        Ok(_) => "accepted".to_owned(),
        Err(error) => format!("refused: {error:#}"),
    };
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(report)?
        .write_all(format!("{id} {answer}\n").as_bytes())?;
    // The supervisor ends a plugin by closing its stdin.
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    Ok(())
}
