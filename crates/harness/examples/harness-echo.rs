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
    sync::Arc,
};
use vendetta_harness::{CONTRACT, Harness, wire::Hello};
use vendetta_protocol::ProviderId;

struct Echo(ProviderId);

impl Harness for Echo {
    fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            id: self.0.clone(),
            contract: CONTRACT,
            pid: std::process::id(),
        })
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
