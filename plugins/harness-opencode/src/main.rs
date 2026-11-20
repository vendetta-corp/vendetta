use std::process::ExitCode;

fn main() -> ExitCode {
    vendetta_provider::run(&vendetta_harness_opencode::OpenCode)
}
