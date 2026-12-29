//! `vendetta-harness-claude`: Claude Code as a Vendetta harness. `bridge` is
//! the helper the Claude Mod starts in each session (`bridge`); `install`
//! installs the Mod (`install`); `keep` starts and holds a Claude
//! without a terminal (`bridge::keep`); `check-links` checks a final reply's
//! links for the Mod; `workflows` reads the owner's workflows for it;
//! `complete` answers one prompt headless as
//! plain text; `talk` is a voice call's model process; the rest is the
//! harness SDK's `run`.

mod bridge;
mod complete;
mod install;
mod talk;

use std::process::ExitCode;

fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        // Its errors reach no one else: the Mod reads none of its output.
        Some("bridge") => bridge::run().inspect_err(|error| {
            vendetta_harness::native::record_failure(
                &vendetta_protocol_rt::state_directory(),
                "claude",
                &format!("{error:#}"),
            )
        }),
        // A Claude without a terminal, started and kept by this process.
        Some("keep") => bridge::keep(&std::env::args().skip(2).collect::<Vec<_>>()),
        // The Mod's note that Claude's organization policy holds its posts.
        Some("bridge-note") => bridge::note(),
        Some("install") => install::install(),
        Some("uninstall") => install::uninstall(),
        // The Mod's link check on a final reply (hooks/register.js).
        Some("check-links") => vendetta_harness::native::check_links(),
        // The Mod's check of a vendetta.toml its agent wrote.
        Some("check-project") => match std::env::args().nth(2) {
            Some(path) => vendetta_harness::native::check_project(&path),
            None => Err(anyhow::anyhow!("check-project takes a path")),
        },
        // The Mod's read of the owner's workflows for its session.
        Some("workflows") => vendetta_harness::native::workflows(),
        Some("complete") => complete::run(&std::env::args().skip(2).collect::<Vec<_>>()),
        Some("talk") => talk::run(&std::env::args().skip(2).collect::<Vec<_>>()),
        // Served to the worker: the harness, and beside it the reloads.
        None => {
            vendetta_harness_claude::reload::start();
            return vendetta_harness::run(&vendetta_harness_claude::Claude);
        }
        _ => return vendetta_harness::run(&vendetta_harness_claude::Claude),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // The person who typed `vendetta install claude` reads these two.
            if matches!(
                std::env::args().nth(1).as_deref(),
                Some("install" | "uninstall")
            ) {
                vendetta_protocol_rt::print_error(&error);
            } else {
                eprintln!("{error:#}");
            }
            ExitCode::FAILURE
        }
    }
}
