//! Codex: its built-ins, vendored from the release's
//! `codex-rs/tui/src/slash_command.rs`, with hints from its usage messages.
//! Codex has no live list, and its skills are `$name` mentions, not commands.
//! Commands are typed into its terminal.
//!
//! The tables are read from Codex 0.153.4 (tag `rust-v0.153.4`); its newer
//! built-ins are missing until they are updated.

use vendetta_provider::Command;

/// A built-in of the vendored table.
struct Builtin {
    name: &'static str,
    description: &'static str,
    hint: Option<&'static str>,
}

/// Built-ins that run from a message. Where the bare command opens a dialog,
/// its hint marks the argument that avoids it as required.
const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "cd",
        description: "change the current working directory",
        hint: Some("<path>"),
    },
    Builtin {
        name: "clear",
        description: "clear the terminal and start a new chat",
        hint: Some("[prompt]"),
    },
    Builtin {
        name: "compact",
        description: "summarize conversation to prevent hitting the context limit",
        hint: None,
    },
    Builtin {
        name: "diff",
        description: "show git diff (including untracked files)",
        hint: None,
    },
    Builtin {
        name: "export",
        description: "export the conversation as markdown",
        hint: None,
    },
    Builtin {
        name: "fork",
        description: "fork the current chat",
        hint: Some("[prompt]"),
    },
    Builtin {
        name: "goal",
        description: "set or view the goal for a long-running task",
        hint: Some("[<objective>|clear|edit|pause|resume]"),
    },
    Builtin {
        name: "ide",
        description: "include current selection, open files, and other context from your IDE",
        hint: Some("[on|off|status]"),
    },
    Builtin {
        name: "init",
        description: "create an AGENTS.md file with instructions for Codex",
        hint: None,
    },
    Builtin {
        name: "mcp",
        description: "list configured MCP tools; use /mcp verbose for details",
        hint: Some("[verbose]"),
    },
    Builtin {
        name: "new",
        description: "start a new chat during a conversation",
        hint: Some("[prompt]"),
    },
    Builtin {
        name: "plan",
        description: "switch to Plan mode",
        hint: Some("[prompt]"),
    },
    Builtin {
        name: "ps",
        description: "list background terminals",
        hint: None,
    },
    Builtin {
        name: "pwd",
        description: "show the current working directory",
        hint: None,
    },
    Builtin {
        name: "recap",
        description: "summarize the current conversation now",
        hint: None,
    },
    Builtin {
        name: "rename",
        description: "rename the current thread",
        hint: Some("<name>"),
    },
    Builtin {
        name: "review",
        description: "review my current changes and find issues",
        hint: Some("<instructions>"),
    },
    Builtin {
        name: "status",
        description: "show current session configuration and token usage",
        hint: None,
    },
    Builtin {
        name: "stop",
        description: "stop all background terminals",
        hint: None,
    },
    Builtin {
        name: "usage",
        description: "view account usage or use a usage limit reset",
        hint: Some("[daily|weekly|cumulative]"),
    },
];

/// The release's other commands, left out: they open a picker, dialog, or
/// side conversation, are terminal-only, quit, log out, delete or archive the
/// session, decide approvals or sandboxing, or exist only for debugging or on
/// other platforms.
#[cfg(test)]
const HIDDEN: &[&str] = &[
    "agents",
    "app",
    "approve",
    "apps",
    "archive",
    "btw",
    "copy",
    "debug-config",
    "debug-m-drop",
    "debug-m-update",
    "delete",
    "exit",
    "experimental",
    "feedback",
    "hooks",
    "import",
    "keymap",
    "logout",
    "memories",
    "mention",
    "model",
    "permissions",
    "personality",
    "pets",
    "plugins",
    "quit",
    "raw",
    "resume",
    "rollout",
    "sandbox-add-read-dir",
    "setup-default-sandbox",
    "side",
    "skills",
    "statusline",
    "subagents",
    "test-approval",
    "theme",
    "title",
    "vim",
];

pub(crate) fn list() -> Vec<Command> {
    BUILTINS
        .iter()
        .map(|entry| Command {
            name: entry.name.into(),
            description: entry.description.into(),
            hint: entry.hint.map(str::to_owned),
            source: "builtin".into(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Codex;
    use vendetta_provider::ProviderPlugin;

    #[test]
    fn a_terminal_agent_gets_the_runnable_builtins() {
        let (live, commands) = Codex.commands(None, true, "/");
        assert!(!live);
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.len(), BUILTINS.len());
        for name in ["compact", "review", "new", "goal"] {
            assert!(names.contains(&name), "{name}");
        }
        for name in HIDDEN {
            assert!(!names.contains(name), "{name}");
        }
        let review = commands.iter().find(|c| c.name == "review").unwrap();
        assert_eq!(review.hint.as_deref(), Some("<instructions>"));
    }

    #[test]
    fn a_terminal_less_agent_gets_none() {
        let reported = vendetta_provider::Reported {
            name: "extension-command".into(),
            description: String::new(),
            source: "extension".into(),
        };
        assert_eq!(
            Codex.commands(Some(vec![reported]), false, "/"),
            (false, Vec::new())
        );
    }

    #[test]
    fn the_tables_cover_the_release_once() {
        // Every visible-or-not command of the release's `SlashCommand`.
        assert_eq!(BUILTINS.len() + HIDDEN.len(), 59);
        assert!(BUILTINS.windows(2).all(|pair| pair[0].name < pair[1].name));
        assert!(HIDDEN.windows(2).all(|pair| pair[0] < pair[1]));
        for builtin in BUILTINS {
            assert!(!HIDDEN.contains(&builtin.name), "{}", builtin.name);
        }
    }
}
