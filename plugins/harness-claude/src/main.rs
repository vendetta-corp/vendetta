//! `vendetta-harness-claude`: Claude Code as a Vendetta harness. `bridge` is
//! the helper the Claude Mod starts in each session (`bridge`); `install`
//! installs the Mod (`install`); `complete` answers one prompt headless as
//! plain text; the rest is the harness SDK's `run`.

mod bridge;
mod complete;
mod install;
mod shared;

use std::process::ExitCode;

fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        // Its errors reach no one else: the Mod reads none of its output.
        Some("bridge") => bridge::run().inspect_err(|error| {
            vendetta_harness::native::record_failure(
                &vendetta_protocol::state_directory(),
                "claude",
                &format!("{error:#}"),
            )
        }),
        Some("install") => install::install(),
        Some("complete") => complete::run(&std::env::args().skip(2).collect::<Vec<_>>()),
        // Served to the worker: the harness, and beside it the shared tools.
        None => {
            shared::start();
            return vendetta_harness::run(&vendetta_harness_claude::Claude);
        }
        _ => return vendetta_harness::run(&vendetta_harness_claude::Claude),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
