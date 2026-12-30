//! Which harness a process is, from its name and command line, by the rules
//! each harness declares. Core knows only the runtime families.

use super::registry::{self, Harness};
use vendetta_harness::detect;
use vendetta_protocol::Runtime;

/// A harness's own executable is named `name`.
pub fn named(name: &str) -> Option<&'static Harness> {
    named_in(&registry::known(), name)
}

fn named_in(harnesses: &[&'static Harness], name: &str) -> Option<&'static Harness> {
    harnesses
        .iter()
        .find(|harness| harness.declaration.detect.names.iter().any(|n| n == name))
        .copied()
}

/// The harness that process `pid`, named `name`, is an agent of without a terminal, whatever its
/// command line says: one its keeper holds.
pub fn kept(name: &str, pid: u32) -> Option<&'static Harness> {
    named(name)
        .filter(|harness| harness.capabilities.headless && vendetta_harness::native::is_kept(pid))
}

/// The harness that process `pid`, named `name`, running `command_line`, is an agent of.
pub fn agent(name: &str, command_line: &[u8], pid: u32) -> Option<&'static Harness> {
    harness(name, command_line).or_else(|| kept(name, pid))
}

/// A process named `name` is identified by its command line: a runtime
/// running a harness's script, a harness whose services or another program
/// share its name, or
/// an executable named by its version, which goes by the name it was started as.
pub fn needs_command_line(name: &str) -> bool {
    Runtime::of(name).is_some()
        || detect::versioned(name)
        || named(name).is_some_and(|harness| {
            let detect = &harness.declaration.detect;
            detect.services.is_some() || detect.folders.contains_key(name)
        })
}

/// Match executable identities, never agent names buried in prompts or shell arguments.
pub fn harness(name: &str, command_line: &[u8]) -> Option<&'static Harness> {
    harness_in(&registry::known(), name, command_line)
}

pub(super) fn harness_in(
    harnesses: &[&'static Harness],
    name: &str,
    command_line: &[u8],
) -> Option<&'static Harness> {
    let name = detect::started_as(name, command_line);
    if let Some(harness) = named_in(harnesses, name) {
        return detect::identifies(&harness.declaration.detect, name, command_line)
            .then_some(harness);
    }
    let runtime = Runtime::of(name)?;
    let entry = detect::entry(runtime, command_line)?;
    harnesses
        .iter()
        .find(|harness| detect::runs(&harness.declaration.detect, runtime, entry))
        .copied()
}

/// The command line starts one of the harness's declared services.
pub fn is_service(harness: &Harness, command_line: &[u8]) -> bool {
    detect::is_service(&harness.declaration.detect, command_line)
}

/// The harness whose agents share the background server that process `name`
/// running `command_line` is: their conversations' tools run under it.
pub fn shared_server(name: &str, command_line: &[u8]) -> Option<&'static Harness> {
    registry::known()
        .iter()
        .copied()
        .find(|harness| detect::is_shared_server(&harness.declaration.detect, name, command_line))
}

/// Harness `id` declares such a server.
pub fn has_shared_server(id: &str) -> bool {
    registry::get(id).is_some_and(|harness| harness.declaration.detect.shared_server.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str, command_line: &[u8]) -> Option<&'static str> {
        harness(name, command_line).map(|harness| harness.id().as_str())
    }

    #[test]
    fn service_entrypoints_are_not_conversational_agents() {
        for args in [
            b"/home/me/.local/bin/fixture\0browser-relay\0--port\09224\0".as_slice(),
            b"fixture\0auth-broker\0serve\0",
            b"fixture\0auth-gateway\0serve\0",
            b"fixture\0__fixture_worker_mnemopi_embed\0",
            b"fixture\0--profile\0master\0browser-relay\0--port\09224\0",
            b"fixture\0--cwd=/tmp\0--no-session\0auth-broker\0serve\0",
        ] {
            assert_eq!(id("fixture", args), None, "{args:?}");
        }
    }

    #[test]
    fn service_words_in_prompts_and_flag_values_remain_agents() {
        vendetta_layers_testing::serve();
        for args in [
            b"fixture\0".as_slice(),
            b"fixture\0--continue\0",
            b"fixture\0--model\0openai-codex/gpt-6-astra\0",
            b"fixture\0launch\0browser-relay\0",
            b"fixture\0--\0browser-relay\0",
            b"fixture\0Explain browser-relay\0",
            b"fixture\0Explain\0auth-broker\0",
            b"fixture\0--prompt\0auth-gateway\0",
            b"fixture\0--model\0browser-relay\0",
            b"fixture\0--system-prompt\0--no-session\0Explain\0auth-gateway\0",
            b"fixture\0--resume\0auth-broker\0",
            b"fixture\0--prompt\0Explain __fixture_worker_embed\0",
            b"/tmp/__fixture_worker_test/fixture\0",
        ] {
            assert_eq!(id("fixture", args), Some("fixture"), "{args:?}");
        }
    }

    /// Detection as it was before harnesses declared it, kept to prove the
    /// declared rules match exactly as narrowly.
    fn before_declarations(name: &str, command_line: &[u8]) -> Option<&'static str> {
        if name == "fixture" && fixture_service(command_line) {
            return None;
        }
        (name == "fixture").then_some("fixture")
    }

    /// The service check as it was, over the option lists the fixture declares.
    fn fixture_service(command_line: &[u8]) -> bool {
        let fixture = registry::get("fixture").unwrap();
        let services = fixture.declaration.detect.services.as_ref().unwrap();
        let value_options: Vec<_> = services.value_options.iter().map(String::as_str).collect();
        let switches: Vec<_> = services.switches.iter().map(String::as_str).collect();
        let mut args = command_line.split(|byte| *byte == 0).skip(1).peekable();
        if args
            .peek()
            .is_some_and(|arg| arg.starts_with(b"__fixture_worker_"))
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
        vendetta_layers_testing::serve();
        let names = [
            "codex",
            "fixture",
            "claude",
            "opencode",
            "agy",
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
            "fixture2",
            "",
        ];
        let entries = [
            "",
            "claude",
            "agy",
            "codex",
            "fixture",
            "opencode",
            "/usr/bin/claude",
            "/opt/agy",
            "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            "/tmp/claude-code/cli.js",
            "cli.js",
            "/usr/lib/node_modules/@example/tool-cli/dist/index.js",
            "/tmp/tool-cli/index.js",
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
            "__fixture_worker_embed",
            "Explain browser-relay",
            "master",
        ];
        let mut checked = 0;
        for name in names {
            for first in entries {
                for second in entries {
                    for third in ["", "serve", "browser-relay", "claude"] {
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
    fn only_runtimes_versions_and_harnesses_with_services_need_a_command_line() {
        vendetta_layers_testing::serve();
        for name in [
            "node",
            "nodejs",
            "bun",
            "MainThread",
            "python",
            "python3.13",
            "fixture",
            "2.1.335",
        ] {
            assert!(needs_command_line(name), "{name}");
        }
        for name in ["claude", "codex", "bash", "pythonw", ""] {
            assert!(!needs_command_line(name), "{name}");
        }
    }

    #[test]
    fn a_versioned_executable_is_its_harness_by_the_name_it_was_started_as() {
        vendetta_layers_testing::serve();
        // As Claude's native install: `~/.local/bin/claude` -> `versions/2.1.335`.
        assert_eq!(
            id("2.1.335", b"/home/me/.local/bin/fixture\0--continue\0"),
            Some("fixture")
        );
        assert_eq!(
            id("2.1.335", b"/home/me/.local/bin/fixture\0browser-relay\0"),
            None
        );
        assert_eq!(id("2.1.335", b"/home/me/.local/bin/other\0"), None);
        assert_eq!(id("2.1.335", b""), None);
    }
}
