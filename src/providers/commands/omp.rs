//! oh-my-pi: its built-ins, vendored from the release's
//! `packages/coding-agent/src/slash-commands/builtin-registry.ts`, and the
//! extension, prompt, and skill commands the Muxscope extension reads from
//! `pi.getCommands()`. Commands are typed into its terminal.
//!
//! The table is read from oh-my-pi 18.12.6. Built-ins a newer release adds are
//! missing until it is updated.

use super::{Command, Reported};

/// A built-in with its aliases; its hint is the TUI's inline hint, else the
/// ACP input hint.
struct Entry {
    name: &'static str,
    aliases: &'static [&'static str],
    description: &'static str,
    hint: Option<&'static str>,
}

/// Every built-in, hidden ones included, so commands they shadow are known.
const ENTRIES: &[Entry] = &[
    Entry {
        name: "add-dir",
        aliases: &[],
        description: "Add a workspace directory to this session (multi-root)",
        hint: Some("<path>"),
    },
    Entry {
        name: "advisor",
        aliases: &[],
        description: "Toggle the advisor (a second model that reviews each turn and injects notes)",
        hint: Some("[on|off|status|dump [raw]|configure]"),
    },
    Entry {
        name: "agents",
        aliases: &[],
        description: "Open the agents hub (per-agent model, prewalk, and advisor)",
        hint: None,
    },
    Entry {
        name: "branch",
        aliases: &["rewind"],
        description: "Rewind to a previous message, keeping the old path as a branch",
        hint: None,
    },
    Entry {
        name: "browser",
        aliases: &[],
        description: "Toggle browser eval-prelude headless vs visible mode",
        hint: Some("[headless|visible]"),
    },
    Entry {
        name: "btw",
        aliases: &[],
        description: "Ask a side question, or browse this session's BTW history",
        // Bare, it opens the history browser.
        hint: Some("<question>"),
    },
    Entry {
        name: "changelog",
        aliases: &[],
        description: "Show changelog entries",
        hint: Some("[full|last [N]]"),
    },
    Entry {
        name: "cleanse",
        aliases: &[],
        description: "Detect and fix project diagnostics with weighted parallel subagents",
        hint: Some("[request] [--all]"),
    },
    Entry {
        name: "clear",
        aliases: &[],
        description: "Clear the conversation context in place, keeping the session",
        hint: None,
    },
    Entry {
        name: "collab",
        aliases: &[],
        description: "Share this session live via a relay",
        hint: Some("[start|view|list|stop|status] [relayUrl]"),
    },
    Entry {
        name: "compact",
        aliases: &[],
        description: "Manually compact the session context",
        hint: Some("[soft|remote|snapcompact] [focus]"),
    },
    Entry {
        name: "computer",
        aliases: &[],
        description: "Toggle the native computer-use eval prelude for this session",
        hint: Some("[on|off|status]"),
    },
    Entry {
        name: "context",
        aliases: &[],
        description: "Show estimated context usage breakdown",
        hint: None,
    },
    Entry {
        name: "copy",
        aliases: &[],
        description: "Pick text or code from the conversation to copy",
        hint: None,
    },
    Entry {
        name: "debug",
        aliases: &[],
        description: "Open debug tools selector",
        hint: None,
    },
    Entry {
        name: "delete",
        aliases: &[],
        description: "Delete the current session and start a new one",
        hint: None,
    },
    Entry {
        name: "dirs",
        aliases: &[],
        description: "List this session's workspace directories",
        hint: None,
    },
    Entry {
        name: "dump",
        aliases: &[],
        description: "Copy session transcript to clipboard (and write LLM request JSON to tmp)",
        hint: Some("[all|anon]"),
    },
    Entry {
        name: "effort",
        aliases: &[],
        description: "Set reasoning effort (thinking level, intelligence) for this session; shift+tab cycles levels",
        // Bare, it opens a picker.
        hint: Some("<level>"),
    },
    Entry {
        name: "exit",
        aliases: &[],
        description: "Exit the application",
        hint: None,
    },
    Entry {
        name: "export",
        aliases: &[],
        description: "Export session to HTML file",
        hint: Some("[--themes] [path]"),
    },
    Entry {
        name: "extended-context",
        aliases: &[],
        description: "Toggle extended context windows",
        hint: Some("[on|off|status]"),
    },
    Entry {
        name: "extensions",
        aliases: &["status"],
        description: "Open Extension Control Center dashboard",
        hint: None,
    },
    Entry {
        name: "fast",
        aliases: &[],
        description: "Toggle fast service (OpenAI service_tier=priority or ultrafast, Anthropic speed=fast, Google priority)",
        hint: Some("[on|ultra|off|status]"),
    },
    Entry {
        name: "force",
        aliases: &["force:"],
        description: "Force next turn to use a specific tool",
        hint: Some("<tool-name> [prompt]"),
    },
    Entry {
        name: "forget-approvals",
        aliases: &[],
        description: "Forget every file and folder approval Ask and remember has recorded",
        hint: None,
    },
    Entry {
        name: "fork",
        aliases: &[],
        description: "Fork this session, or open it in a multiplexer pane or window",
        hint: Some("[pane|window|tab]"),
    },
    Entry {
        name: "fresh",
        aliases: &[],
        description: "Reset provider stream state without changing the local transcript",
        hint: None,
    },
    Entry {
        name: "git",
        aliases: &[],
        description: "Open the git UI (split diff viewer, staging, commit composer)",
        hint: Some("[revision]"),
    },
    Entry {
        name: "goal",
        aliases: &[],
        description: "Toggle goal mode (persistent autonomous objective for this session)",
        hint: Some("[objective]"),
    },
    Entry {
        name: "guided-goal",
        aliases: &[],
        description: "Have the agent interview you in chat, then set up goal mode",
        hint: Some("[rough objective]"),
    },
    Entry {
        name: "handoff",
        aliases: &[],
        description: "Summarize the session into a handoff document and compact in place",
        hint: Some("[focus instructions]"),
    },
    Entry {
        name: "hotkeys",
        aliases: &[],
        description: "Show all keyboard shortcuts",
        hint: None,
    },
    Entry {
        name: "hub",
        aliases: &[],
        description: "Open the live Agent Hub",
        hint: None,
    },
    Entry {
        name: "jobs",
        aliases: &[],
        description: "Show async background jobs status",
        hint: Some("[full|kill <id>|kill all]"),
    },
    Entry {
        name: "join",
        aliases: &[],
        description: "Join a shared collab session",
        hint: Some("<link>"),
    },
    Entry {
        name: "leave",
        aliases: &[],
        description: "Leave the collab session",
        hint: None,
    },
    Entry {
        name: "live",
        aliases: &[],
        description: "Start Codex-backed realtime voice mode",
        hint: None,
    },
    Entry {
        name: "login",
        aliases: &[],
        description: "Login with OAuth provider",
        hint: Some("[provider|redirect URL]"),
    },
    Entry {
        name: "logout",
        aliases: &[],
        description: "Logout from OAuth provider",
        hint: Some("[provider]"),
    },
    Entry {
        name: "loop",
        aliases: &[],
        description: "Toggle loop mode: the next prompt re-submits after every yield, bounded by a count or duration or gated by a command's exit status",
        hint: Some("[count|duration] [--while|--until '<cmd>'] [prompt]"),
    },
    Entry {
        name: "marketplace",
        aliases: &[],
        description: "Manage marketplace plugin sources and installed plugins",
        hint: Some("<subcommand>"),
    },
    Entry {
        name: "mcp",
        aliases: &[],
        description: "Manage MCP servers (add, list, remove, test)",
        hint: Some("<subcommand>"),
    },
    Entry {
        name: "memory",
        aliases: &[],
        description: "Inspect and operate memory maintenance",
        hint: Some("<subcommand>"),
    },
    Entry {
        name: "model",
        aliases: &["models"],
        description: "Switch model for this session",
        hint: None,
    },
    Entry {
        name: "modelpreset",
        aliases: &[],
        description: "Save and switch model presets (role models + thinking level)",
        hint: Some("[save|switch|delete|list] [name]"),
    },
    Entry {
        name: "move",
        aliases: &[],
        description: "Move the current session to a different directory",
        hint: Some("[<path>]"),
    },
    Entry {
        name: "new",
        aliases: &[],
        description: "Start a new session",
        hint: None,
    },
    Entry {
        name: "omfg",
        aliases: &[],
        description: "Forge a TTSR rule from a complaint to stop a recurring behavior",
        hint: Some("<complaint>"),
    },
    Entry {
        name: "open",
        aliases: &[],
        description: "Open the last link from the conversation in your browser (or pick one with /copy)",
        hint: None,
    },
    Entry {
        name: "pause",
        aliases: &[],
        description: "Freeze all agents (main, subagents, advisor) until resumed",
        hint: None,
    },
    Entry {
        name: "pin",
        aliases: &[],
        description: "Pin or unpin a session at the top of the resume list",
        hint: Some("[session id]"),
    },
    Entry {
        name: "plan",
        aliases: &[],
        description: "Toggle plan mode (agent plans before executing)",
        hint: Some("[prompt]"),
    },
    Entry {
        name: "plan-review",
        aliases: &[],
        description: "Re-open the plan review for the latest plan (plan mode only)",
        hint: None,
    },
    Entry {
        name: "plugins",
        aliases: &["plugin"],
        description: "View and manage installed plugins",
        hint: Some("[list|enable|disable]"),
    },
    Entry {
        name: "prewalk",
        aliases: &[],
        description: "Arm, restart, or cancel a one-shot model handoff",
        hint: Some("[restart|off]"),
    },
    Entry {
        name: "queue",
        aliases: &[],
        description: "Queue a message for after the agent yields",
        hint: Some("<message>"),
    },
    Entry {
        name: "quit",
        aliases: &["q"],
        description: "Quit the application",
        hint: None,
    },
    Entry {
        name: "ratchet",
        aliases: &[],
        description: "Build (or reuse) an eval for an LLM flow, then hillclimb it unattended",
        hint: Some("[flow and goal]"),
    },
    Entry {
        name: "record",
        aliases: &[],
        description: "Start or stop recording this screen to a replayable file (omp play)",
        hint: None,
    },
    Entry {
        name: "reload-plugins",
        aliases: &[],
        description: "Reload all plugins (skills, commands, hooks, tools, agents, MCP)",
        hint: None,
    },
    Entry {
        name: "remove-dir",
        aliases: &[],
        description: "Remove a workspace directory from this session",
        hint: Some("<path>"),
    },
    Entry {
        name: "rename",
        aliases: &[],
        description: "Rename the current session (omit title to generate)",
        hint: Some("[title]"),
    },
    Entry {
        name: "restart",
        aliases: &[],
        description: "Restart omp with the same launch flags, resuming this session",
        hint: None,
    },
    Entry {
        name: "resume",
        aliases: &[],
        description: "Resume a different session",
        hint: Some("[session id|@claude|@codex]"),
    },
    Entry {
        name: "retry",
        aliases: &[],
        description: "Retry the last failed agent turn",
        hint: None,
    },
    Entry {
        name: "security",
        aliases: &[],
        description: "Plan, run, inspect, import, and compare OMP-native security scans",
        hint: Some(
            "<plan|scan|status|cancel|scans|show|import|export|validate|compare|disposition>",
        ),
    },
    Entry {
        name: "session",
        aliases: &[],
        description: "Session management commands",
        hint: Some("[info|delete|pin [account]]"),
    },
    Entry {
        name: "settings",
        aliases: &[],
        description: "Open settings menu",
        hint: None,
    },
    Entry {
        name: "setup",
        aliases: &["providers"],
        description: "Open provider setup",
        hint: None,
    },
    Entry {
        name: "shake",
        aliases: &[],
        description: "Drop heavy content from context (tool results, large blocks)",
        hint: Some("[elide|images|thinking]"),
    },
    Entry {
        name: "share",
        aliases: &[],
        description: "Share session via an encrypted link (share server or secret gist)",
        hint: None,
    },
    Entry {
        name: "skillful",
        aliases: &[],
        description: "Toggle listing available skills in the system prompt (session only)",
        hint: Some("[on|off|status]"),
    },
    Entry {
        name: "skills",
        aliases: &[],
        description: "Search, install, and update skills from the skills.omp.sh registry",
        hint: None,
    },
    Entry {
        name: "slow",
        aliases: &[],
        description: "Toggle slow mode: flex tier on OpenAI/Google; on Anthropic, continue at low priority after the Claude session limit",
        hint: Some("[on|off|status]"),
    },
    Entry {
        name: "ssh",
        aliases: &[],
        description: "Manage SSH hosts (add, list, remove)",
        hint: Some("<subcommand>"),
    },
    Entry {
        name: "stats",
        aliases: &[],
        description: "Launch the local stats dashboard",
        hint: Some("[--port <port>] [--host <host>]"),
    },
    Entry {
        name: "switch",
        aliases: &[],
        description: "Switch model for this session (same as alt+p); accepts fuzzy ids, provider/id, @role, :level",
        hint: Some("[model]"),
    },
    Entry {
        name: "tan",
        aliases: &[],
        description: "Run a full background agent on tangential work",
        hint: Some("<work>"),
    },
    Entry {
        name: "todo",
        aliases: &[],
        description: "View or modify the agent's todo list",
        hint: Some("<subcommand>"),
    },
    Entry {
        name: "tools",
        aliases: &[],
        description: "Show tools currently visible to the agent",
        hint: None,
    },
    Entry {
        name: "trace",
        aliases: &[],
        description: "Open this session's trace in the stats dashboard",
        hint: None,
    },
    Entry {
        name: "tree",
        aliases: &[],
        description: "Navigate session tree (switch branches)",
        hint: None,
    },
    Entry {
        name: "usage",
        aliases: &[],
        description: "Show provider usage and limits",
        hint: Some("[show|reset [provider/credential-id|provider/active]]"),
    },
    Entry {
        name: "vibe",
        aliases: &[],
        description: "Toggle vibe mode (direct persistent fast/good worker sessions; read-only toolset)",
        hint: Some("[prompt]"),
    },
    Entry {
        name: "wt",
        aliases: &["worktree"],
        description: "Move this session into a new worktree, changes included",
        hint: Some("[<branch>]"),
    },
];

/// Built-ins left out: they open a selector, dashboard, or dialog, are
/// terminal-only, quit or restart, sign in or out, delete the session, or
/// change approvals.
const HIDDEN: &[&str] = &[
    "agents",
    "branch",
    "collab",
    "copy",
    "debug",
    "delete",
    "exit",
    "extensions",
    "forget-approvals",
    "git",
    "hotkeys",
    "hub",
    "join",
    "leave",
    "live",
    "login",
    "logout",
    "marketplace",
    "model",
    "move",
    "open",
    "pause",
    "plan-review",
    "plugins",
    "quit",
    "record",
    "restart",
    "resume",
    "settings",
    "setup",
    "share",
    "skills",
    "stats",
    "switch",
    "trace",
    "tree",
];

pub(super) fn list(reported: Option<Vec<Reported>>) -> (bool, Vec<Command>) {
    let live = reported.is_some();
    let builtins = ENTRIES
        .iter()
        .filter(|entry| !HIDDEN.contains(&entry.name))
        .map(|entry| Command {
            name: entry.name.into(),
            description: entry.description.into(),
            hint: entry.hint.map(str::to_owned),
            source: "builtin",
        });
    let reported = reported.into_iter().flatten().filter_map(|entry| {
        let source = match entry.source.as_str() {
            "extension" => "extension",
            "prompt" => "prompt",
            "skill" => "skill",
            _ => return None,
        };
        // A typed built-in name or alias runs the built-in.
        let name = entry.name.as_str();
        if ENTRIES
            .iter()
            .any(|builtin| builtin.name == name || builtin.aliases.contains(&name))
        {
            return None;
        }
        Some(Command {
            name: entry.name,
            description: entry.description,
            hint: None,
            source,
        })
    });
    (live, builtins.chain(reported).collect())
}

#[cfg(test)]
mod tests {
    use super::super::{Agent, Provider, list as build, tests::names, tests::reported};
    use super::*;

    #[test]
    fn builtins_merge_with_the_extension_list_and_hide_what_cannot_run() {
        let commands = build(Agent {
            provider: Provider::Omp,
            reported: Some(vec![
                reported("deploy", "extension"),
                reported("review", "prompt"),
                reported("skill:writer", "skill"),
                reported("settings", "prompt"),
                reported("q", "extension"),
                reported("odd", "builtin"),
            ]),
            terminal: true,
            cwd: "/",
        });
        assert!(commands.live);
        let names = names(&commands);
        for name in [
            "compact",
            "handoff",
            "rename",
            "deploy",
            "review",
            "skill:writer",
        ] {
            assert!(names.contains(&name), "{name} missing");
        }
        for name in [
            "settings", "model", "resume", "exit", "quit", "q", "odd", "worktree",
        ] {
            assert!(!names.contains(&name), "{name} listed");
        }
        let get = |name: &str| commands.commands.iter().find(|c| c.name == name).unwrap();
        assert_eq!(get("handoff").hint.as_deref(), Some("[focus instructions]"));
        assert_eq!(get("btw").hint.as_deref(), Some("<question>"));
        assert_eq!(get("skill:writer").source, "skill");
        assert_eq!(get("review").source, "prompt");
        assert_eq!(get("deploy").hint, None);
    }

    #[test]
    fn without_the_extension_lists_the_vendored_builtins() {
        let commands = build(Agent {
            provider: Provider::Omp,
            reported: None,
            terminal: true,
            cwd: "/",
        });
        assert!(!commands.live);
        assert_eq!(commands.commands.len(), ENTRIES.len() - HIDDEN.len());
        assert!(commands.commands.iter().all(|c| c.source == "builtin"));
    }

    #[test]
    fn the_table_is_the_release_registry() {
        assert_eq!(ENTRIES.len(), 86);
        assert!(ENTRIES.windows(2).all(|pair| pair[0].name < pair[1].name));
        assert!(HIDDEN.windows(2).all(|pair| pair[0] < pair[1]));
        for name in HIDDEN {
            assert!(ENTRIES.iter().any(|entry| entry.name == *name), "{name}");
        }
    }
}
