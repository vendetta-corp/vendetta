//! `vendetta-harness-claude`: Claude Code as a Vendetta harness. `bridge` is
//! the helper the Claude Mod starts in each session (`bridge`); `install`
//! installs the Mod (`install`); `complete` answers one prompt headless as
//! plain text; the rest is the harness SDK's `run`.

mod bridge;
mod complete;
mod install;

use std::process::ExitCode;

fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        Some("bridge") => bridge::run(),
        Some("install") => install::install(),
        Some("complete") => complete::run(&std::env::args().skip(2).collect::<Vec<_>>()),
        _ => return vendetta_harness::run(&vendetta_provider_claude::Claude),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
