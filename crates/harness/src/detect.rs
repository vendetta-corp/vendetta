//! Whether a process is a harness's agent, by the rules its declaration
//! gives (`Detect`): the worker on every scan, and a harness plugin's `hook`
//! finding the agent it reports for. Only runtime families are known here.

use std::path::Path;
use vendetta_protocol::{Detect, Runtime, Services};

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

/// A process named `name` with NUL-separated `command_line` is one of
/// `detect`'s agents: its own executable, not starting a service, or a
/// runtime running its script or module.
pub fn identifies(detect: &Detect, name: &str, command_line: &[u8]) -> bool {
    if detect.names.iter().any(|own| own == name) {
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
}
