use std::process::ExitCode;

fn main() -> ExitCode {
    // agy's hooks speak camelCase and read what a hook prints: its own `hook`.
    if std::env::args().nth(1).as_deref() == Some("hook") {
        vendetta_harness_agy::hook::run();
        return ExitCode::SUCCESS;
    }
    vendetta_harness::run(&vendetta_harness_agy::Agy)
}
