//! Entrypoint for the `vendetta-harness-agy` plugin, its `hook`, and its `keep`, which holds an
//! agent without a terminal.

use std::process::ExitCode;

fn main() -> ExitCode {
    // agy's hooks speak camelCase and read what a hook prints: its own `hook`.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.split_first() {
        Some((command, _)) if command == "hook" => {
            vendetta_harness_agy::hook::run();
            ExitCode::SUCCESS
        }
        Some((command, rest)) if command == "keep" => match vendetta_harness_agy::keep::run(rest) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                ExitCode::FAILURE
            }
        },
        _ => vendetta_harness::run(&vendetta_harness_agy::Agy),
    }
}
