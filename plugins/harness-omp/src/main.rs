//! `vendetta-harness-omp`: omp as a Vendetta harness. `talk` is a voice
//! call's model process; the rest is the harness SDK's `run`.

mod talk;

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("talk") => match talk::run(&std::env::args().skip(2).collect::<Vec<_>>()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                ExitCode::FAILURE
            }
        },
        _ => vendetta_harness::run(&vendetta_harness_omp::Omp),
    }
}
