//! Whether a process is a harness's agent, by the rules its declaration
//! gives (`Detect`): the worker on every scan, and a harness plugin's `hook`
//! finding the agent it reports for. Only runtime families are known here.
//! A worker that runs a harness through a program of its own
//! (`[harnesses.ID] command`) accepts that program's processes too: it
//! writes each program to its state folder ([`write_programs`]), where the
//! harness's hooks and helpers, running inside the agent, read it
//! ([`own`]).

use crate::Plugin;
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use vendetta_protocol::{Detect, Runtime, Script, Services};

/// The name the kernel keeps for a process from its executable's file name,
/// cut as it cuts it.
#[cfg(target_os = "linux")]
const NAME_LIMIT: usize = 15;
#[cfg(not(target_os = "linux"))]
const NAME_LIMIT: usize = 32;

/// The name a process started from `program` has: its file name, cut as the
/// kernel cuts it.
pub fn process_name(program: &str) -> Option<String> {
    let name = Path::new(program).file_name()?.to_str()?;
    let mut end = name.len().min(NAME_LIMIT);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| name[..end].to_owned())
}

/// `detect`, also accepting the processes `command` starts (its program,
/// then its leading arguments): named as its program is, or, for a runtime
/// such as `node`, running the script its first argument names; and a
/// runtime running the program itself as a script, as a `#!` line does.
pub fn accepting(detect: &Detect, command: &[String]) -> Detect {
    let mut detect = detect.clone();
    let Some(program) = command.first() else {
        return detect;
    };
    let Some(name) = process_name(program) else {
        return detect;
    };
    let script = |basename: &str, detect: &mut Detect| {
        for runtime in [Runtime::Node, Runtime::Python] {
            let rule = Script {
                runtime,
                basename: basename.to_owned(),
                suffix: None,
            };
            if !detect.scripts.contains(&rule) {
                detect.scripts.push(rule);
            }
        }
    };
    if Runtime::of(&name).is_some() {
        if let Some(basename) = command
            .get(1)
            .and_then(|script| Path::new(script).file_name()?.to_str())
        {
            script(basename, &mut detect);
        }
        return detect;
    }
    // The program is named outright: its own path need not pass the folder.
    if !in_folder(&detect, &name, program.as_bytes()) {
        detect.folders.remove(&name);
    }
    if !detect.names.contains(&name) {
        detect.names.push(name);
    }
    if let Some(basename) = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
    {
        script(basename, &mut detect);
    }
    detect
}

/// Where a worker keeps the commands its config runs harnesses through,
/// under its state folder.
fn programs_path(state: &Path) -> PathBuf {
    state.join("harness-programs").join("programs.json")
}

/// Keeps `commands`, by harness id, in the state folder `state`; none
/// removes the file.
pub fn write_programs(state: &Path, commands: &BTreeMap<String, Vec<String>>) -> Result<()> {
    let path = programs_path(state);
    if commands.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    let folder = path.parent().expect("a folder");
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(folder)?;
    vendetta_protocol_rt::write_atomic(
        &folder.join(".programs.tmp"),
        &path,
        &serde_json::to_vec(commands)?,
        vendetta_protocol_rt::Atomic::UNSYNCED,
    )
}

/// The command the worker of state folder `state` runs harness `id` through.
pub fn configured_command(state: &Path, id: &str) -> Option<Vec<String>> {
    let raw = std::fs::read(programs_path(state)).ok()?;
    let mut commands: BTreeMap<String, Vec<String>> = serde_json::from_slice(&raw).ok()?;
    commands.remove(id).filter(|command| !command.is_empty())
}

/// `plugin`'s rules with the program its worker runs it through, when that
/// worker, the one of this process's state folder, configured one.
pub fn own(plugin: &dyn Plugin) -> Option<Detect> {
    let command = configured_command(&vendetta_protocol_rt::state_directory(), plugin.id())?;
    Some(accepting(&plugin.declaration().detect, &command))
}

/// What a runtime runs: a script's path, or a Python module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry<'a> {
    Script(&'a str),
    Module(&'a str),
}

/// The script or module a `runtime` process runs: for Node, its first
/// argument; for Python, the first after the interpreter's switches.
pub fn entry(runtime: Runtime, command_line: &[u8]) -> Option<Entry<'_>> {
    let mut args = command_line.split(|byte| *byte == 0).skip(1);
    let mut next = || std::str::from_utf8(args.next()?).ok();
    match runtime {
        Runtime::Node => next().map(Entry::Script),
        Runtime::Python => {
            let entry = loop {
                let arg = next()?;
                if !matches!(arg, "-B" | "-E" | "-I" | "-O" | "-OO" | "-s" | "-S" | "-u") {
                    break arg;
                }
            };
            if entry == "-m" {
                return next().map(Entry::Module);
            }
            (!entry.starts_with('-') && !entry.is_empty()).then_some(Entry::Script(entry))
        }
    }
}

/// `runtime` running `entry` is one of `detect`'s agents.
pub fn runs(detect: &Detect, runtime: Runtime, entry: Entry<'_>) -> bool {
    match entry {
        Entry::Module(module) => {
            runtime == Runtime::Python && detect.python_modules.iter().any(|m| m == module)
        }
        Entry::Script(script) => {
            let basename = Path::new(script).file_name().and_then(|name| name.to_str());
            detect.scripts.iter().any(|declared| {
                declared.runtime == runtime
                    && basename == Some(declared.basename.as_str())
                    && declared
                        .suffix
                        .as_ref()
                        .is_none_or(|suffix| script.ends_with(suffix.as_str()))
            })
        }
    }
}

/// Whether `name` is an executable named by its version, as a native installer
/// keeps each release (Claude's: `~/.local/bin/claude` links to
/// `versions/2.1.335`): the kernel names the process after that file, so it
/// goes by the name it was started as, its first argument's file name.
pub fn versioned(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_digit())
        && name.contains('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The name a process named `name` with NUL-separated `command_line` goes by:
/// `name`, or for a [`versioned`] executable, the file name it was started as.
pub fn started_as<'a>(name: &'a str, command_line: &'a [u8]) -> &'a str {
    if !versioned(name) {
        return name;
    }
    command_line
        .split(|byte| *byte == 0)
        .next()
        .and_then(|program| std::str::from_utf8(program).ok())
        .and_then(|program| Path::new(program).file_name()?.to_str())
        .unwrap_or(name)
}

/// The process `name` with `command_line` is `detect`'s own executable: it has
/// one of its names and, where another program has that name too, was started
/// by a path through the folder declared for it.
pub fn is_own(detect: &Detect, name: &str, command_line: &[u8]) -> bool {
    detect.names.iter().any(|own| own == name) && in_folder(detect, name, command_line)
}

fn in_folder(detect: &Detect, name: &str, command_line: &[u8]) -> bool {
    let Some(folder) = detect.folders.get(name) else {
        return true;
    };
    command_line
        .split(|byte| *byte == 0)
        .next()
        .and_then(|program| std::str::from_utf8(program).ok())
        .and_then(|program| Path::new(program).parent())
        .is_some_and(|parent| parent.iter().any(|part| part == folder.as_str()))
}

/// A process named `name` with NUL-separated `command_line` is one of
/// `detect`'s agents: its own executable, not starting a service, or a
/// runtime running its script or module.
pub fn identifies(detect: &Detect, name: &str, command_line: &[u8]) -> bool {
    let name = started_as(name, command_line);
    if is_own(detect, name, command_line) {
        return !is_service(detect, command_line);
    }
    Runtime::of(name)
        .and_then(|runtime| Some((runtime, entry(runtime, command_line)?)))
        .is_some_and(|(runtime, entry)| runs(detect, runtime, entry))
}

/// The command line starts one of `detect`'s declared services: its first
/// positional argument names one, skipping options and their values.
pub fn is_service(detect: &Detect, command_line: &[u8]) -> bool {
    detect
        .services
        .as_ref()
        .is_some_and(|services| starts_service(services, command_line))
}

/// A process named `name` with `command_line` is the background server
/// `detect`'s agents share, which runs their conversations.
pub fn is_shared_server(detect: &Detect, name: &str, command_line: &[u8]) -> bool {
    let name = started_as(name, command_line);
    detect.shared_server.is_some()
        && is_own(detect, name, command_line)
        && is_service(detect, command_line)
}

fn starts_service(services: &Services, command_line: &[u8]) -> bool {
    let has = |list: &[String], argument: &str| list.iter().any(|item| item == argument);
    let mut args = command_line.split(|byte| *byte == 0).skip(1).peekable();
    if args.peek().is_some_and(|arg| {
        services
            .prefixes
            .iter()
            .any(|prefix| arg.starts_with(prefix.as_bytes()))
    }) {
        return true;
    }
    while let Some(argument) = args.next() {
        let Ok(argument) = std::str::from_utf8(argument) else {
            return false;
        };
        if has(&services.ends, argument) {
            return false;
        }
        if !argument.starts_with('-') {
            return has(&services.commands, argument);
        }
        if argument.starts_with("--") && argument.contains('=') {
            continue;
        }
        // A value option takes the next argument; an optional value or an
        // unknown long option takes it unless it is an option itself.
        if has(&services.value_options, argument)
            || (!has(&services.switches, argument)
                && (argument.starts_with("--") || has(&services.optional_values, argument))
                && args.peek().is_some_and(|value| !value.starts_with(b"-")))
        {
            args.next();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect() -> Detect {
        serde_json::from_value(serde_json::json!({
            "names": ["echo"],
            "scripts": [{"runtime": "node", "basename": "cli.js", "suffix": "/echo/cli.js"}],
            "python_modules": ["echo_agent"],
            "services": {"commands": ["serve"], "value_options": ["--port"]},
        }))
        .unwrap()
    }

    #[test]
    fn its_executable_script_and_module_are_its_agents_and_services_are_not() {
        let detect = detect();
        assert!(identifies(&detect, "echo", b"echo\0fix the serve bug\0"));
        assert!(identifies(&detect, "echo", b"echo\0--port\0serve\0"));
        assert!(!identifies(&detect, "echo", b"echo\0serve\0"));
        assert!(identifies(&detect, "node", b"node\0/lib/echo/cli.js\0"));
        assert!(!identifies(&detect, "node", b"node\0/lib/other/cli.js\0"));
        assert!(!identifies(
            &detect,
            "python3",
            b"python3\0/lib/echo/cli.js\0"
        ));
        assert!(identifies(
            &detect,
            "python3",
            b"python3\0-u\0-m\0echo_agent\0"
        ));
        assert!(!identifies(
            &detect,
            "python3",
            b"python3\0-c\0echo_agent\0"
        ));
        assert!(!identifies(&detect, "bash", b"bash\0echo\0"));
    }

    #[test]
    fn a_versioned_executable_goes_by_the_name_it_was_started_as() {
        let detect = detect();
        // Claude's native install: `~/.local/bin/claude` -> `versions/2.1.335`.
        assert!(identifies(
            &detect,
            "2.1.335",
            b"/home/a/.local/bin/echo\0fix\0"
        ));
        assert!(identifies(&detect, "1.0.0-beta.2", b"echo\0"));
        assert!(!identifies(
            &detect,
            "2.1.335",
            b"/home/a/.local/bin/other\0"
        ));
        assert!(!identifies(&detect, "2.1.335", b"echo\0serve\0"));
        // Only a version: any other name is the process's own.
        assert!(!identifies(&detect, "other", b"echo\0"));
        assert!(!identifies(&detect, "3d", b"echo\0"));
        assert!(!versioned("python3") && !versioned("2") && versioned("2.1.335"));
    }

    #[test]
    fn a_name_another_program_has_too_is_its_own_only_from_its_folder() {
        let mut detect = detect();
        detect.folders = [("echo".to_owned(), "echo-cli".to_owned())].into();
        let is = |detect: &Detect, line: &[u8]| identifies(detect, "echo", line);
        assert!(is(&detect, b"/opt/echo-cli/1.0,2/echo\0fix\0"));
        assert!(!is(&detect, b"/opt/echo-cli/1.0,2/echo\0serve\0"));
        for other in [
            b"/usr/share/echo/echo\0".as_slice(),
            b"/usr/share/echo/echo\0/src/echo-cli/echo\0",
            b"/opt/my-echo-cli/echo\0",
            b"/opt/echo-cli\0",
            b"echo\0",
            b"",
        ] {
            assert!(!is(&detect, other), "{other:?}");
        }
        // The program a worker is told to run is its agent wherever it is.
        let kept = accepting(&detect, &command(&["/opt/echo-cli/2/echo"]));
        assert!(!is(&kept, b"/usr/share/echo/echo\0"));
        assert!(is(
            &accepting(&detect, &command(&["/b/echo"])),
            b"/b/echo\0"
        ));
    }

    fn command(argv: &[&str]) -> Vec<String> {
        argv.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn a_configured_program_is_its_agent_by_name_or_as_a_script() {
        let detect = accepting(&detect(), &command(&["/opt/b/bin/echo-b", "--lead"]));
        assert!(identifies(&detect, "echo", b"echo\0"));
        assert!(identifies(
            &detect,
            "echo-b",
            b"/opt/b/bin/echo-b\0--lead\0"
        ));
        assert!(!identifies(&detect, "echo-b", b"echo-b\0serve\0"));
        assert!(identifies(&detect, "node", b"node\0/opt/b/bin/echo-b\0"));
        assert!(identifies(
            &detect,
            "python3",
            b"python3\0/opt/b/bin/echo-b\0"
        ));
        assert!(!identifies(&detect, "echo-c", b"echo-c\0"));
        // Its own name is kept as the kernel cuts a long one.
        let long = accepting(&detect, &command(&["a-very-long-program-name"]));
        let cut = process_name("a-very-long-program-name").unwrap();
        assert!(cut.len() <= NAME_LIMIT && identifies(&long, &cut, b"x\0"));
        // A runtime is no name of its: the script it runs is.
        let script = accepting(&detect, &command(&["node", "/opt/b/agent-b.js"]));
        assert!(!identifies(&script, "node", b"node\0/tmp/other.js\0"));
        assert!(identifies(&script, "node", b"node\0/opt/b/agent-b.js\0"));
        assert_eq!(accepting(&detect, &[]), detect);
    }

    #[test]
    fn a_workers_programs_are_read_from_its_state_folder() {
        let state = tempfile::tempdir().unwrap();
        assert_eq!(configured_command(state.path(), "echo"), None);
        let commands = BTreeMap::from([("echo".to_owned(), command(&["echo-b", "-x"]))]);
        write_programs(state.path(), &commands).unwrap();
        assert_eq!(
            configured_command(state.path(), "echo"),
            Some(command(&["echo-b", "-x"]))
        );
        assert_eq!(configured_command(state.path(), "other"), None);
        write_programs(state.path(), &BTreeMap::new()).unwrap();
        assert_eq!(configured_command(state.path(), "echo"), None);
        write_programs(state.path(), &BTreeMap::new()).unwrap();
    }
}
