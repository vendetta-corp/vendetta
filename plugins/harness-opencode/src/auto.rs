//! Whether an installed OpenCode takes `--auto`, which approves what it would
//! ask for: OpenCode 2 and the later OpenCode 1 do. It says so in its `--help`,
//! read at each unattended launch: a wrapper stays the same file when the
//! OpenCode behind it changes.

use std::{process::Command, time::Duration};

/// How long `--help` may take, within a launch call's own limit: a second or
/// two, most of it the program's start.
const RUN: Duration = Duration::from_secs(4);

/// Whether `program` (resolved, then its leading arguments) lists `--auto`;
/// false for one that cannot be asked.
pub fn offered(program: &[String]) -> bool {
    if program.is_empty() {
        return false;
    }
    let Some(help) = help(program) else {
        eprintln!("vendetta: `opencode --help` failed, so its agents may ask for permission");
        return false;
    };
    help.split_whitespace().any(|word| word == "--auto")
}

/// What `program --help` prints, on either output: OpenCode 1 prints it as an
/// error. It runs in folders of its own, as any run writes to its log.
fn help(program: &[String]) -> Option<String> {
    let own = tempfile::tempdir().ok()?;
    let mut command = Command::new("sh");
    command
        .args(["-c", "exec \"$@\" --help 2>&1", "sh"])
        .args(program)
        .current_dir(own.path())
        .env("OPENCODE_DISABLE_AUTOUPDATE", "1");
    for name in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_TEST_HOME",
    ] {
        command.env(name, own.path().join(name));
    }
    vendetta_harness::probe::output(command, "opencode-help", RUN)
}
