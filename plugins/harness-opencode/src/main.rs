use std::process::ExitCode;

fn main() -> ExitCode {
    vendetta_harness::run(&vendetta_harness_opencode::OpenCode)
}
