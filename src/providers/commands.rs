//! The slash commands a chat message can run in an agent: what the running
//! agent reports, its provider's built-ins vendored per release, and command
//! and skill files. Built in memory on each request; nothing is written.
//!
//! A command is listed only when sending `/name args` as a message runs it:
//! built-ins that open a terminal picker or dialog, are terminal-only, quit,
//! or sign in or out are left out, as are aliases. Claude takes commands
//! through its native bridge; the others take them typed into their terminal,
//! so an agent no terminal shows gets none.

use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

mod claude;
mod codex;
mod omp;

/// The most commands one list carries.
pub(crate) const MAX_COMMANDS: usize = 512;
const MAX_NAME_BYTES: usize = 128;
const MAX_DESCRIPTION_CHARS: usize = 240;
const MAX_HINT_CHARS: usize = 120;

/// One command as a client offers it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Command {
    /// Exactly what follows the `/`.
    pub name: String,
    pub description: String,
    /// The argument hint, when the provider has one.
    pub hint: Option<String>,
    /// `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`,
    /// or `prompt`.
    pub source: &'static str,
}

/// An agent's commands, sorted by name.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct Commands {
    pub provider: String,
    /// The list came from the running agent.
    pub live: bool,
    pub commands: Vec<Command>,
}

/// One command as the running agent reports it, over its private bridge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reported {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source: String,
}

impl Reported {
    /// A bounded name the bridge can run.
    pub(crate) fn validate(list: &[Self]) -> anyhow::Result<()> {
        anyhow::ensure!(list.len() <= MAX_COMMANDS, "Too many native commands");
        for command in list {
            anyhow::ensure!(
                valid_name(&command.name)
                    && command.description.chars().count() <= MAX_DESCRIPTION_CHARS + 1
                    && command.source.len() <= 32,
                "Invalid native command"
            );
        }
        Ok(())
    }
}

/// A built-in of a vendored table.
struct Builtin {
    name: &'static str,
    description: &'static str,
    hint: Option<&'static str>,
}

/// What a command list is built for.
pub(crate) struct Agent<'a> {
    pub provider: Provider,
    /// What the running agent reported, when it could be asked.
    pub reported: Option<Vec<Reported>>,
    /// Typed commands reach it: a terminal shows it, or it is a recorded
    /// conversation that resumes into one.
    pub terminal: bool,
    /// Its working directory, for project command files.
    pub cwd: &'a str,
}

pub(crate) fn list(agent: Agent<'_>) -> Commands {
    let (live, commands) = match agent.provider {
        Provider::Claude => claude::list(agent.reported, || {
            claude::discover(&claude::config_root(), agent.cwd)
        }),
        Provider::Omp if agent.terminal => omp::list(agent.reported),
        Provider::Codex if agent.terminal => (false, codex::list()),
        _ => (false, Vec::new()),
    };
    Commands {
        provider: agent.provider.to_string(),
        live,
        commands: finish(commands),
    }
}

/// Valid, bounded, first of each name, sorted by name.
fn finish(commands: Vec<Command>) -> Vec<Command> {
    let mut seen = HashSet::new();
    let mut kept: Vec<Command> = commands
        .into_iter()
        .filter(|command| valid_name(&command.name) && seen.insert(command.name.clone()))
        .map(|mut command| {
            command.description = clip(&command.description, MAX_DESCRIPTION_CHARS);
            command.hint = command
                .hint
                .map(|hint| clip(&hint, MAX_HINT_CHARS))
                .filter(|hint| !hint.is_empty());
            command
        })
        .take(MAX_COMMANDS)
        .collect();
    kept.sort_by(|a, b| a.name.cmp(&b.name));
    kept
}

/// A name typed after `/` as one word.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('/')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// One line of at most `limit` characters, ending in `…` when cut.
fn clip(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= limit {
        return line;
    }
    let mut cut: String = line.chars().take(limit - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

fn builtin(entry: &Builtin) -> Command {
    Command {
        name: entry.name.into(),
        description: entry.description.into(),
        hint: entry.hint.map(str::to_owned),
        source: "builtin",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn reported(name: &str, source: &str) -> Reported {
        Reported {
            name: name.into(),
            description: format!("{name} described"),
            source: source.into(),
        }
    }

    pub(super) fn names(commands: &Commands) -> Vec<&str> {
        commands
            .commands
            .iter()
            .map(|command| command.name.as_str())
            .collect()
    }

    #[test]
    fn lists_are_valid_unique_bounded_and_sorted() {
        let command = |name: &str, description: &str| Command {
            name: name.into(),
            description: description.into(),
            hint: Some("  ".into()),
            source: "builtin",
        };
        let long = "word ".repeat(100);
        let mut commands = vec![
            command("zeta", "first"),
            command("alpha", &long),
            command("zeta", "second"),
            command("two words", ""),
            command("/slash", ""),
            command("", ""),
            command(&"n".repeat(MAX_NAME_BYTES + 1), ""),
        ];
        commands.extend((0..MAX_COMMANDS).map(|index| command(&format!("x{index:04}"), "")));
        let kept = finish(commands);
        assert_eq!(kept.len(), MAX_COMMANDS);
        assert_eq!(kept[0].name, "alpha");
        assert!(kept[0].description.ends_with('…'));
        assert_eq!(kept[0].description.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(kept.iter().all(|command| command.hint.is_none()));
        let zeta = kept.iter().find(|command| command.name == "zeta").unwrap();
        assert_eq!(zeta.description, "first");
        assert!(kept.windows(2).all(|pair| pair[0].name < pair[1].name));
        assert!(kept.iter().all(|command| valid_name(&command.name)));
    }

    #[test]
    fn descriptions_are_one_line() {
        assert_eq!(clip("Line one\n  line\ttwo ", 240), "Line one line two");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("ab  cdef", 4), "ab…");
    }

    #[test]
    fn other_providers_and_terminal_less_agents_get_no_provider_commands() {
        for provider in [Provider::OpenCode, Provider::Gemini, Provider::Aider] {
            let commands = list(Agent {
                provider,
                reported: None,
                terminal: true,
                cwd: "/",
            });
            assert!(!commands.live && commands.commands.is_empty());
            assert_eq!(commands.provider, provider.as_str());
        }
        for provider in [Provider::Omp, Provider::Codex] {
            let commands = list(Agent {
                provider,
                reported: Some(vec![reported("extension-command", "extension")]),
                terminal: false,
                cwd: "/",
            });
            assert!(!commands.live && commands.commands.is_empty());
        }
    }

    #[test]
    fn reported_lists_are_bounded() {
        assert!(Reported::validate(&[reported("compact", "builtin")]).is_ok());
        for bad in [
            reported("two words", "user"),
            reported("", "user"),
            Reported {
                description: "d".repeat(MAX_DESCRIPTION_CHARS + 2),
                ..reported("long", "user")
            },
        ] {
            assert!(Reported::validate(&[bad]).is_err());
        }
        let many: Vec<_> = (0..=MAX_COMMANDS)
            .map(|index| reported(&format!("c{index}"), "user"))
            .collect();
        assert!(Reported::validate(&many).is_err());
    }
}
