//! A harness plugin for tests: it serves the harness socket, declares
//! harness `ID` whose agents are the executables `NAMES` (comma-separated),
//! appends what `set_harness` answered, or why it could not serve, to
//! `REPORT`, and serves until its stdin closes, as the supervisor ends plugins.
//!
//! Its agents' status is their transcripts' (`echo-*` files they hold open),
//! whose last line is `{"session": ID, "state": STATE}`: `watch` writes it at
//! once and follows it, and each call it takes is appended to `REPORT` too.
//!
//! With `HARNESS_ECHO_TALK`, a JSON argv, it also declares `talks` and
//! answers `talk_command` with that argv, the request's model and effort
//! in its environment (`ECHO_TALK_MODEL`, `ECHO_TALK_EFFORT`).
//!
//! harness-echo ID NAMES REPORT

use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_harness::{
    CONTRACT, Harness,
    status::HookRecord,
    wire::{Hello, TalkCommand, TalkRequest, Watched},
};
use vendetta_protocol::{ProviderId, State};

struct Echo {
    id: ProviderId,
    report: PathBuf,
    watched: Arc<Mutex<Vec<Watched>>>,
}

fn report(path: &PathBuf, line: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// Writes each watched agent's status as its transcript's last line says.
fn write_statuses(id: &ProviderId, agents: &[Watched]) {
    for agent in agents {
        let Ok(text) = std::fs::read_to_string(&agent.path) else {
            continue;
        };
        let Some(last) = text
            .lines()
            .last()
            .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        else {
            continue;
        };
        let (Some(session), Some(state)) = (last["session"].as_str(), last["state"].as_str())
        else {
            continue;
        };
        let Ok(state) = serde_json::from_value::<State>(serde_json::json!(state)) else {
            continue;
        };
        let _ = HookRecord {
            provider: id.to_string(),
            pid: agent.pid,
            process_start: agent.start.clone(),
            shared: agent.shared,
            session_id: session.into(),
            state,
            activity: None,
            question_pending: Some(false),
            detail: format!("Echo {state:?}"),
            updated_ms: chrono_ms(),
            heartbeat_ms: 0,
            cwd: String::new(),
            terminal: Vec::new(),
            stale: false,
            background: Vec::new(),
            limit_resets_ms: None,
            auth_failed: None,
            background_since_ms: None,
            policy_wait: false,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            title: None,
            turn: None,
            unseen: None,
            question_call: None,
            model_moved: None,
            approval_ms: None,
        }
        .write(&vendetta_protocol_rt::state_directory());
    }
}

fn chrono_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl Harness for Echo {
    fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            id: self.id.clone(),
            contract: CONTRACT,
            pid: std::process::id(),
        })
    }

    fn talk_command(&self, request: &TalkRequest) -> Result<TalkCommand> {
        let argv = vendetta_instance::var("HARNESS_ECHO_TALK").context("no talk command")?;
        report(&self.report, &format!("{} call talk_command", self.id));
        Ok(TalkCommand {
            argv: serde_json::from_str(&argv)?,
            env: vec![
                format!("ECHO_TALK_MODEL={}", request.model.as_deref().unwrap_or("")),
                format!(
                    "ECHO_TALK_EFFORT={}",
                    request.effort.as_deref().unwrap_or("")
                ),
            ],
        })
    }

    fn watch(&self, agents: &[Watched]) -> Result<()> {
        report(
            &self.report,
            &format!("{} call watch {}", self.id, agents.len()),
        );
        write_statuses(&self.id, agents);
        *self.watched.lock().unwrap() = agents.to_vec();
        Ok(())
    }
}

fn main() -> Result<()> {
    vendetta_protocol_rt::exit_on_panic();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [id, names, report] = arguments.as_slice() else {
        bail!("usage: harness-echo ID NAMES REPORT");
    };
    let id = ProviderId::new(id)?;
    let control = vendetta_instance::var_os(vendetta_protocol::SOCKET_ENV)
        .context("Run me as a plugin of a worker")?;
    let stream = UnixStream::connect(&control)?;
    // The worker is the control socket's server: the one client the harness answers.
    let (worker, _) = vendetta_protocol_rt::process::peer(&stream)?;
    let client = vendetta_protocol_rt::Client::over(stream, "harness-echo")?;
    let mut capabilities = vec!["transcript_status"];
    if vendetta_instance::var_os("HARNESS_ECHO_TALK").is_some() {
        capabilities.push("talks");
    }
    let declaration = serde_json::json!({
        "id": id,
        "name": format!("Echo {id}"),
        "icon": {"glyph": "E", "fallback": "Echo", "color": "#336699"},
        "capabilities": capabilities,
        "detect": {"names": names.split(',').collect::<Vec<_>>()},
        "open_transcript_prefix": "echo-",
    });
    // Another plugin serving this id holds its socket: this one never declares.
    let watched = Arc::new(Mutex::new(Vec::new()));
    let echo = Echo {
        id: id.clone(),
        report: PathBuf::from(report),
        watched: watched.clone(),
    };
    // Follows the watched transcripts as they grow.
    let following = id.clone();
    vendetta_instance::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let agents = watched.lock().unwrap().clone();
            write_statuses(&following, &agents);
        }
    });
    let served = vendetta_harness::rpc::serve(Arc::new(echo), worker);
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
