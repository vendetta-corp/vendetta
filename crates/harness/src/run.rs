//! A harness plugin's whole program: `fn main() -> ExitCode { run(&Its) }`.
//!
//! - With no argument it serves the harness to the worker that started it,
//!   declares it, and runs until its standard input closes.
//! - `hook` records one observer hook event read on standard input; it
//!   never fails the harness that ran it.
//! - `install` installs the harness's integration.
//! - `declare` prints its declaration as JSON.
//! - `tools-home` prints the folder it registers tools under.

use crate::{Plugin, served::Served};
use anyhow::{Context, Result, bail};
use std::{
    io::Read,
    os::unix::net::UnixStream,
    process::ExitCode,
    sync::{Arc, mpsc},
    time::Duration,
};

/// How often the main thread shows it is alive.
const BEAT: Duration = Duration::from_secs(30);
/// Quiet longer than this, the plugin is hung and exits.
const HUNG: Duration = Duration::from_secs(120);

pub fn run(plugin: &'static dyn Plugin) -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.first().map(String::as_str) {
        None => serve(plugin),
        Some("hook") => {
            if let Err(error) = hook(plugin) {
                eprintln!("{error:#}");
            }
            Ok(())
        }
        Some("install") => std::env::current_exe()
            .map_err(Into::into)
            .and_then(|executable| plugin.install(&executable)),
        Some("uninstall") => plugin.uninstall(),
        Some("tools-home") => plugin
            .tools_home()
            .map(|home| println!("{}", home.display())),
        Some("declare") => declare(plugin).map(|json| println!("{json}")),
        Some(other) => Err(anyhow::anyhow!(
            "Unknown command {other}: run with no argument as a plugin, or hook, install, uninstall, declare, tools-home"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // The person who typed `vendetta install ID` reads these two.
            if matches!(
                arguments.first().map(String::as_str),
                Some("install" | "uninstall")
            ) {
                vendetta_protocol_rt::print_error(&error);
            } else {
                eprintln!("{error:#}");
                vendetta_protocol_rt::leave_error(&error);
            }
            ExitCode::FAILURE
        }
    }
}

/// The plugin's declaration as JSON.
pub fn declare(plugin: &dyn Plugin) -> Result<String> {
    Ok(serde_json::to_string_pretty(&plugin.declaration())?)
}

fn hook(plugin: &dyn Plugin) -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin()
        .take(crate::hooks::MAX_HOOK_INPUT as u64 + 1)
        .read_to_end(&mut raw)?;
    if let Some(record) = crate::hooks::observe(plugin, &raw)? {
        record.write(&vendetta_protocol_rt::state_directory())?;
    }
    Ok(())
}

/// Serves `plugin` to the worker whose control socket started it, declares
/// it, and waits for the worker to close standard input.
fn serve(plugin: &'static dyn Plugin) -> Result<()> {
    vendetta_protocol_rt::exit_on_panic();
    let declaration = plugin.declaration();
    let control = vendetta_instance::var_os(vendetta_protocol::SOCKET_ENV)
        .context("A harness plugin runs under a worker, which sets its control socket")?;
    let stream = UnixStream::connect(&control).context("Connect to the worker")?;
    // The worker serves the control socket: the one client the harness answers.
    let (worker, _) = vendetta_protocol_rt::process::peer(&stream)?;
    let client =
        vendetta_protocol_rt::Client::over(stream, &format!("harness-{}", declaration.id))?;
    crate::rpc::serve(Arc::new(Served::new(plugin)), worker)?;
    client
        .call(
            "set_harness",
            serde_json::json!({ "declaration": declaration }),
        )
        .context("The worker refused the harness")?;
    let (closed, wait) = mpsc::channel();
    vendetta_instance::Builder::new()
        .name("harness-stdin".into())
        .spawn(move || {
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
            let _ = closed.send(());
        })?;
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("harness main", HUNG);
    loop {
        heartbeat.beat();
        match wait.recv_timeout(BEAT) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
        if client.closed() {
            bail!("The worker closed the control connection");
        }
    }
}
