//! Which flags an installed OpenCode's terminal takes. `--auto`, which approves
//! what it would ask for: OpenCode 2 and the later OpenCode 1. `--model`:
//! OpenCode 1 alone, so 2's plugin is told the model in a variable instead. It
//! says so in its `--help`, read at each launch that needs to know: a wrapper
//! stays the same file when the OpenCode behind it changes.

use anyhow::{Result, ensure};
use std::{
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use vendetta_harness::wire::Arguments;

/// How long `--help` may take, within a launch call's own limit: OpenCode 1
/// takes two seconds, most of it its start, and 2 a fraction of one.
const RUN: Duration = Duration::from_secs(4);

/// What tells OpenCode 2's plugin (`vendetta/tui.ts`) the model its terminal's
/// first session runs, after the launch's time in nanoseconds: whatever the
/// terminal runs has the variable too, so one terminal takes each launch's.
const MODEL: &str = "VENDETTA_OPENCODE_MODEL";

/// Whether `program` (resolved, then its leading arguments) lists `--auto`;
/// false for one that cannot be asked.
pub fn offers_auto(program: &[String]) -> bool {
    if program.is_empty() {
        return false;
    }
    let Some(help) = help(program) else {
        eprintln!("vendetta: `opencode --help` failed, so its agents may ask for permission");
        return false;
    };
    lists(&help, "--auto")
}

/// A launch's `given` arguments as `program` takes them: OpenCode 2's plugin
/// is told the model, which a session keeps, so a launch that `repeats` names
/// none. One that cannot be asked is taken for OpenCode 1, the slower.
pub fn given(program: &[String], given: &[String], repeats: bool) -> Result<Arguments> {
    let (model, others) = model(given);
    let unchanged = |given: &[String]| Arguments {
        arguments: given.to_vec(),
        environment: Vec::new(),
    };
    let Some(model) = model.filter(|_| !program.is_empty()) else {
        return Ok(unchanged(given));
    };
    match help(program) {
        Some(help) if !lists(&help, "--model") => {}
        Some(_) => return Ok(unchanged(given)),
        None => {
            eprintln!("vendetta: `opencode --help` failed, so it is given `--model`");
            return Ok(unchanged(given));
        }
    }
    if repeats {
        return Ok(unchanged(&others));
    }
    let (name, variant) = model.split_once('#').unwrap_or((&model, "default"));
    ensure!(
        name.split_once('/')
            .is_some_and(|(provider, id)| !provider.is_empty() && !id.is_empty())
            && !variant.is_empty(),
        "OpenCode's model is written provider/model or provider/model#variant, not {model}"
    );
    let launch = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(Arguments {
        arguments: others,
        environment: vec![format!("{MODEL}={launch}:{model}")],
    })
}

/// The model `given` names last, in any form its flag has, and the others.
fn model(given: &[String]) -> (Option<String>, Vec<String>) {
    let (mut model, mut others) = (None, Vec::new());
    let mut given = given.iter();
    while let Some(argument) = given.next() {
        let short = || argument.strip_prefix("-m");
        if argument == "--model" || argument == "-m" {
            model = given.next().cloned();
        } else if let Some(value) = argument.strip_prefix("--model=") {
            model = Some(value.to_owned());
        } else if let Some(value) = short() {
            model = Some(value.strip_prefix('=').unwrap_or(value).to_owned());
        } else {
            others.push(argument.clone());
        }
    }
    (model, others)
}

/// Whether `help` lists `flag`, alone or before its short name.
fn lists(help: &str, flag: &str) -> bool {
    help.split_whitespace()
        .any(|word| word.trim_end_matches(',') == flag)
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
