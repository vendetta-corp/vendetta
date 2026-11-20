//! Which harness a process is, from its name and command line, by the rules
//! each harness declares. Core knows only the runtime families.

use super::registry::{self, Harness};
use std::path::Path;
use vendetta_protocol::{Runtime, Services};

/// What a runtime runs: a script's path, or a Python module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry<'a> {
    Script(&'a str),
    Module(&'a str),
}

/// The script or module a `runtime` process runs: for Node, its first
/// argument; for Python, the first after the interpreter's switches.
pub(crate) fn entry(runtime: Runtime, command_line: &[u8]) -> Option<Entry<'_>> {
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

/// A harness's own executable is named `name`.
pub(crate) fn named(name: &str) -> Option<&'static Harness> {
    registry::all()
        .iter()
        .find(|harness| harness.declaration.detect.names.iter().any(|n| n == name))
}

/// A process named `name` is identified by its command line: a runtime
/// running a harness's script, or a harness whose services share its name.
pub(crate) fn needs_command_line(name: &str) -> bool {
    Runtime::of(name).is_some()
        || named(name).is_some_and(|harness| harness.declaration.detect.services.is_some())
}

/// Match executable identities, never agent names buried in prompts or shell arguments.
pub(crate) fn harness(name: &str, command_line: &[u8]) -> Option<&'static Harness> {
    if let Some(harness) = named(name) {
        return (!is_service(harness, command_line)).then_some(harness);
    }
    let runtime = Runtime::of(name)?;
    let entry = entry(runtime, command_line)?;
    registry::all().iter().find(|harness| {
        let detect = &harness.declaration.detect;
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
    })
}

/// The command line starts one of the harness's declared services: its
/// first positional argument names one, skipping options and their values.
pub(crate) fn is_service(harness: &Harness, command_line: &[u8]) -> bool {
    harness
        .declaration
        .detect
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

    fn id(name: &str, command_line: &[u8]) -> Option<&'static str> {
        harness(name, command_line).map(|harness| harness.id().as_str())
    }

    #[test]
    fn omp_service_entrypoints_are_not_conversational_agents() {
        for args in [
            b"/home/me/.local/bin/omp\0browser-relay\0--port\09224\0".as_slice(),
            b"omp\0auth-broker\0serve\0",
            b"omp\0auth-gateway\0serve\0",
            b"omp\0__omp_worker_mnemopi_embed\0",
            b"omp\0--profile\0master\0browser-relay\0--port\09224\0",
            b"omp\0--cwd=/tmp\0--no-session\0auth-broker\0serve\0",
        ] {
            assert_eq!(id("omp", args), None, "{args:?}");
        }
    }

    #[test]
    fn omp_service_words_in_prompts_and_flag_values_remain_agents() {
        for args in [
            b"omp\0".as_slice(),
            b"omp\0--continue\0",
            b"omp\0--model\0openai-codex/gpt-6-astra\0",
            b"omp\0launch\0browser-relay\0",
            b"omp\0--\0browser-relay\0",
            b"omp\0Explain browser-relay\0",
            b"omp\0Explain\0auth-broker\0",
            b"omp\0--prompt\0auth-gateway\0",
            b"omp\0--model\0browser-relay\0",
            b"omp\0--system-prompt\0--no-session\0Explain\0auth-gateway\0",
            b"omp\0--resume\0auth-broker\0",
            b"omp\0--prompt\0Explain __omp_worker_embed\0",
            b"/tmp/__omp_worker_test/omp\0",
        ] {
            assert_eq!(id("omp", args), Some("omp"), "{args:?}");
        }
        for name in ["codex", "claude", "opencode", "gemini", "aider"] {
            assert_eq!(id(name, b"agent\0browser-relay\0"), Some(name));
        }
    }

    #[test]
    fn runtime_detection_uses_entry_points_not_prompt_contents() {
        for (name, args, expected) in [
            (
                "node",
                b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0".as_slice(),
                "claude",
            ),
            (
                "node",
                b"node\0/usr/lib/node_modules/@google/gemini-cli/dist/index.js\0",
                "gemini",
            ),
            ("python3.13", b"python3\0-m\0aider\0", "aider"),
            ("python3", b"python3\0/home/me/.local/bin/aider\0", "aider"),
            (
                "python3",
                b"python3\0/home/me/.local/bin/vendetta-aider\0",
                "aider",
            ),
            (
                "python3",
                b"python3\0-I\0-B\0/home/me/.local/bin/vendetta-aider\0",
                "aider",
            ),
        ] {
            assert_eq!(id(name, args), Some(expected), "{args:?}");
        }
        for (name, args) in [
            ("node", b"node\0/tmp/tool.js\0claude\0".as_slice()),
            ("node", b"node\0-e\0require('gemini')\0".as_slice()),
            ("bash", b"bash\0-c\0claude\0".as_slice()),
            ("python3", b"python3\0-c\0aider\0".as_slice()),
            ("python3", b"python3\0-c\0vendetta-aider\0".as_slice()),
            (
                "python3",
                b"python3\0/tmp/tool.py\0vendetta-aider\0".as_slice(),
            ),
            ("python3", b"python3\0/tmp/vendetta-aider.py\0".as_slice()),
            ("python3", b"python3\0-I\0-c\0vendetta-aider\0".as_slice()),
            ("python3", b"python3\0-B\0-m\0vendetta-aider\0".as_slice()),
            ("node", b"node\0/tmp/claude-code/cli.js\0".as_slice()),
            ("node", b"node\0/opt/aider\0".as_slice()),
            ("python3", b"python3\0/opt/claude\0".as_slice()),
        ] {
            assert_eq!(id(name, args), None, "{args:?}");
        }
    }

    /// Detection as it was before harnesses declared it, kept to prove the
    /// declared rules match exactly as narrowly.
    fn before_declarations(name: &str, command_line: &[u8]) -> Option<&'static str> {
        fn is_runtime(name: &str) -> bool {
            matches!(name, "node" | "nodejs" | "bun" | "MainThread")
                || name == "python"
                || name.strip_prefix("python").is_some_and(|version| {
                    !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')
                })
        }
        fn python_entrypoint(command_line: &[u8]) -> Option<&str> {
            let mut args = command_line.split(|byte| *byte == 0).skip(1);
            let entry = loop {
                let arg = std::str::from_utf8(args.next()?).ok()?;
                if !matches!(arg, "-B" | "-E" | "-I" | "-O" | "-OO" | "-s" | "-S" | "-u") {
                    break arg;
                }
            };
            if entry == "-m" {
                return (args.next()? == b"aider").then_some("aider");
            }
            (!entry.starts_with('-') && !entry.is_empty()).then_some(entry)
        }
        if name == "omp" && omp_service(command_line) {
            return None;
        }
        if let Some(id) = ["codex", "omp", "claude", "opencode", "gemini", "aider"]
            .into_iter()
            .find(|id| *id == name)
        {
            return Some(id);
        }
        if !is_runtime(name) {
            return None;
        }
        if name.starts_with("python") {
            return Path::new(python_entrypoint(command_line)?)
                .file_name()
                .is_some_and(|s| s == "aider" || s == "vendetta-aider")
                .then_some("aider");
        }
        let mut args = command_line.split(|byte| *byte == 0);
        args.next()?;
        let script = std::str::from_utf8(args.next()?).ok()?;
        let path = Path::new(script);
        match path.file_name()?.to_str()? {
            "claude" => Some("claude"),
            "gemini" => Some("gemini"),
            "cli.js" if script.ends_with("/@anthropic-ai/claude-code/cli.js") => Some("claude"),
            "index.js" if script.ends_with("/@google/gemini-cli/dist/index.js") => Some("gemini"),
            _ => None,
        }
    }

    /// omp's service check as it was, over the option lists omp declares.
    fn omp_service(command_line: &[u8]) -> bool {
        let omp = registry::get("omp").unwrap();
        let services = omp.declaration.detect.services.as_ref().unwrap();
        let value_options: Vec<_> = services.value_options.iter().map(String::as_str).collect();
        let switches: Vec<_> = services.switches.iter().map(String::as_str).collect();
        let mut args = command_line.split(|byte| *byte == 0).skip(1).peekable();
        if args
            .peek()
            .is_some_and(|arg| arg.starts_with(b"__omp_worker_"))
        {
            return true;
        }
        while let Some(argument) = args.next() {
            let Ok(argument) = std::str::from_utf8(argument) else {
                return false;
            };
            if ["--", "--help", "-h", "--version", "-v"].contains(&argument) {
                return false;
            }
            if !argument.starts_with('-') {
                return ["browser-relay", "auth-broker", "auth-gateway"].contains(&argument);
            }
            if argument.starts_with("--") && argument.contains('=') {
                continue;
            }
            if value_options.contains(&argument)
                || (!switches.contains(&argument)
                    && (argument.starts_with("--") || argument == "-r")
                    && args.peek().is_some_and(|value| !value.starts_with(b"-")))
            {
                args.next();
            }
        }
        false
    }

    #[test]
    fn declared_rules_detect_exactly_what_detection_did_before() {
        let names = [
            "codex",
            "omp",
            "claude",
            "opencode",
            "gemini",
            "aider",
            "node",
            "nodejs",
            "bun",
            "MainThread",
            "python",
            "python3",
            "python3.13",
            "python3a",
            "pythonw",
            "py",
            "bash",
            "sh",
            "deno",
            "Claude",
            "omp2",
            "",
        ];
        let entries = [
            "",
            "claude",
            "gemini",
            "aider",
            "vendetta-aider",
            "codex",
            "omp",
            "opencode",
            "/usr/bin/claude",
            "/opt/gemini",
            "/home/me/.local/bin/aider",
            "/home/me/.local/bin/vendetta-aider",
            "/tmp/vendetta-aider.py",
            "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            "/tmp/claude-code/cli.js",
            "cli.js",
            "/usr/lib/node_modules/@google/gemini-cli/dist/index.js",
            "/tmp/gemini-cli/index.js",
            "index.js",
            "/tmp/tool.js",
            "-e",
            "-c",
            "-m",
            "-I",
            "-B",
            "-OO",
            "-u",
            "--",
            "--model",
            "--profile",
            "--cwd=/tmp",
            "--no-session",
            "--continue",
            "-r",
            "launch",
            "browser-relay",
            "auth-broker",
            "auth-gateway",
            "__omp_worker_embed",
            "Explain browser-relay",
            "master",
            "aider.main",
        ];
        let mut checked = 0;
        for name in names {
            for first in entries {
                for second in entries {
                    for third in ["", "serve", "aider", "browser-relay", "claude"] {
                        let mut line = format!("{name}\0{first}\0{second}\0");
                        if !third.is_empty() {
                            line.push_str(third);
                            line.push('\0');
                        }
                        let line = line.as_bytes();
                        assert_eq!(
                            id(name, line),
                            before_declarations(name, line),
                            "{name} {:?}",
                            String::from_utf8_lossy(line)
                        );
                        checked += 1;
                    }
                }
            }
        }
        for line in [b"node".as_slice(), b"", b"python3\0\xff\0", b"node\0\xff\0"] {
            for name in names {
                assert_eq!(id(name, line), before_declarations(name, line));
            }
        }
        assert!(checked > 100_000);
    }

    #[test]
    fn only_runtimes_and_harnesses_with_services_need_a_command_line() {
        for name in [
            "node",
            "nodejs",
            "bun",
            "MainThread",
            "python",
            "python3.13",
            "omp",
        ] {
            assert!(needs_command_line(name), "{name}");
        }
        for name in ["claude", "codex", "bash", "pythonw", ""] {
            assert!(!needs_command_line(name), "{name}");
        }
    }
}
