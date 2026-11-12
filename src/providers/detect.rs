//! Which provider a process is, from its name and command line.

use muxscope_protocol::Provider;
use std::path::Path;

pub(crate) fn is_omp_service(command_line: &[u8]) -> bool {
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
        if matches!(argument, "--" | "--help" | "-h" | "--version" | "-v") {
            return false;
        }
        if !argument.starts_with('-') {
            return matches!(argument, "browser-relay" | "auth-broker" | "auth-gateway");
        }
        // OMP routes the first positional argument, skipping flag values. Never
        // search later prompts, explicit `launch` arguments, or values for modes.
        if argument.starts_with("--") && argument.contains('=') {
            continue;
        }
        if matches!(
            argument,
            "--cwd"
                | "--config"
                | "--add-dir"
                | "--mode"
                | "--fork"
                | "--provider"
                | "--model"
                | "--smol"
                | "--slow"
                | "--plan"
                | "--prewalk-into"
                | "--plan-yolo-into"
                | "--max-time"
                | "--service-tier"
                | "--api-key"
                | "--system-prompt"
                | "--system-prompt-template"
                | "--append-system-prompt"
                | "--provider-session-id"
                | "--prompt-cache-key"
                | "--session-dir"
                | "--models"
                | "--tools"
                | "--thinking"
                | "--export"
                | "--hook"
                | "--extension"
                | "-e"
                | "--trusted-extension"
                | "--plugin-dir"
                | "--skills"
                | "--approval-mode"
                | "--profile"
                | "--alias"
        ) {
            args.next();
        } else if !matches!(
            argument,
            "--allow-home"
                | "--continue"
                | "--from-claude"
                | "--from-codex"
                | "--no-session"
                | "--no-tools"
                | "--no-lsp"
                | "--no-pty"
                | "--hide-thinking"
                | "--advisor"
                | "--external-thinking"
                | "--prewalk"
                | "--no-prewalk"
                | "--plan-yolo"
                | "--print"
                | "--print-thoughts"
                | "--no-extensions"
                | "--no-skills"
                | "--no-rules"
                | "--no-title"
                | "--auto-approve"
                | "--yolo"
        ) && (argument.starts_with("--") || argument == "-r")
            && args.peek().is_some_and(|value| !value.starts_with(b"-"))
        {
            // Optional values and unknown long options consume a non-flag
            // value in OMP's CLI dispatcher too.
            args.next();
        }
    }
    false
}

pub(crate) fn is_runtime(name: &str) -> bool {
    matches!(name, "node" | "nodejs" | "bun" | "MainThread")
        || name == "python"
        || name.strip_prefix("python").is_some_and(|version| {
            !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
}

pub(crate) fn python_entrypoint(command_line: &[u8]) -> Option<&str> {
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

/// Match executable identities, never agent names buried in prompts or shell arguments.
pub fn process_provider(name: &str, command_line: &[u8]) -> Option<Provider> {
    if name == "omp" && is_omp_service(command_line) {
        return None;
    }
    if let Some(provider) = Provider::parse(name) {
        return Some(provider);
    }
    if !is_runtime(name) {
        return None;
    }
    if name.starts_with("python") {
        return if Path::new(python_entrypoint(command_line)?)
            .file_name()
            .is_some_and(|s| s == "aider" || s == "muxscope-aider")
        {
            Some(Provider::Aider)
        } else {
            None
        };
    }
    let mut args = command_line.split(|byte| *byte == 0);
    args.next()?;
    let script = std::str::from_utf8(args.next()?).ok()?;
    let path = Path::new(script);
    match path.file_name()?.to_str()? {
        "claude" => Some(Provider::Claude),
        "gemini" => Some(Provider::Gemini),
        "cli.js" if script.ends_with("/@anthropic-ai/claude-code/cli.js") => Some(Provider::Claude),
        "index.js" if script.ends_with("/@google/gemini-cli/dist/index.js") => {
            Some(Provider::Gemini)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            assert_eq!(process_provider("omp", args), None, "{args:?}");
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
            assert_eq!(
                process_provider("omp", args),
                Some(Provider::Omp),
                "{args:?}"
            );
        }
        for provider in [
            Provider::Codex,
            Provider::Claude,
            Provider::OpenCode,
            Provider::Gemini,
            Provider::Aider,
        ] {
            assert_eq!(
                process_provider(provider.as_str(), b"agent\0browser-relay\0"),
                Some(provider)
            );
        }
    }
    #[test]
    fn runtime_detection_uses_entry_points_not_prompt_contents() {
        assert_eq!(
            process_provider(
                "node",
                b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0"
            ),
            Some(Provider::Claude)
        );
        assert_eq!(
            process_provider(
                "node",
                b"node\0/usr/lib/node_modules/@google/gemini-cli/dist/index.js\0"
            ),
            Some(Provider::Gemini)
        );
        assert_eq!(
            process_provider("python3.13", b"python3\0-m\0aider\0"),
            Some(Provider::Aider)
        );
        assert_eq!(
            process_provider("python3", b"python3\0/home/me/.local/bin/aider\0"),
            Some(Provider::Aider)
        );
        assert_eq!(
            process_provider("python3", b"python3\0/home/me/.local/bin/muxscope-aider\0"),
            Some(Provider::Aider)
        );
        assert_eq!(
            process_provider(
                "python3",
                b"python3\0-I\0-B\0/home/me/.local/bin/muxscope-aider\0"
            ),
            Some(Provider::Aider)
        );
        for (name, args) in [
            ("node", b"node\0/tmp/tool.js\0claude\0".as_slice()),
            ("node", b"node\0-e\0require('gemini')\0".as_slice()),
            ("bash", b"bash\0-c\0claude\0".as_slice()),
            ("python3", b"python3\0-c\0aider\0".as_slice()),
            ("python3", b"python3\0-c\0muxscope-aider\0".as_slice()),
            (
                "python3",
                b"python3\0/tmp/tool.py\0muxscope-aider\0".as_slice(),
            ),
            ("python3", b"python3\0/tmp/muxscope-aider.py\0".as_slice()),
            ("python3", b"python3\0-I\0-c\0muxscope-aider\0".as_slice()),
            ("python3", b"python3\0-B\0-m\0muxscope-aider\0".as_slice()),
            ("node", b"node\0/tmp/claude-code/cli.js\0".as_slice()),
        ] {
            assert_eq!(process_provider(name, args), None);
        }
    }
}
