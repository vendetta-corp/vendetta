//! Claude Code: the session's own list from the Mod's `$.command.list()`,
//! which has no argument hints, with hints from the vendored built-ins and
//! the command and skill files. Without a Mod to ask, the vendored built-ins
//! and the files.
//!
//! The tables are read from Claude Code 2.1.314. A newer release's unknown
//! built-ins are listed as its Mod reports them, without a hint.

use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
use vendetta_harness::{Command, Reported};

/// A built-in of the vendored table.
struct Builtin {
    name: &'static str,
    description: &'static str,
    hint: Option<&'static str>,
}

fn builtin(entry: &Builtin) -> Command {
    Command {
        name: entry.name.into(),
        description: entry.description.into(),
        hint: entry.hint.map(str::to_owned),
        source: "builtin".into(),
    }
}

/// Built-ins that run from a message, listed when the Mod cannot be asked.
const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "add-dir",
        description: "Add a new working directory",
        hint: Some("<path>"),
    },
    Builtin {
        name: "batch",
        description: "Research and plan a large-scale change, then execute it in parallel across 5–30 isolated worktree agents that each open a PR.",
        hint: Some("<instruction>"),
    },
    Builtin {
        name: "branch",
        description: "Create a branch of the current conversation at this point",
        hint: Some("[name]"),
    },
    Builtin {
        name: "code-review",
        description: "Review the current diff, or a PR number/branch/path target, for correctness bugs",
        hint: None,
    },
    Builtin {
        name: "compact",
        description: "Free up context by summarizing the conversation so far",
        hint: Some("<optional custom summarization instructions>"),
    },
    Builtin {
        name: "context",
        description: "Visualize current context usage as a colored grid",
        hint: Some("[all]"),
    },
    Builtin {
        name: "debug",
        description: "Enable debug logging for this session and help diagnose issues",
        hint: Some("[issue description]"),
    },
    Builtin {
        name: "fewer-permission-prompts",
        description: "Scan your transcripts for common read-only Bash and MCP tool calls, then add a prioritized allowlist to project .claude/settings.json to reduce permission prompts.",
        hint: None,
    },
    Builtin {
        name: "fork",
        description: "Copy this conversation into a new background session and keep working here",
        hint: Some("[prompt]"),
    },
    Builtin {
        name: "goal",
        description: "Set a goal Claude checks before stopping",
        hint: Some("[<condition> | clear]"),
    },
    Builtin {
        name: "init",
        description: "Initialize a new CLAUDE.md file with codebase documentation",
        hint: None,
    },
    Builtin {
        name: "insights",
        description: "Generate a report analyzing your Claude Code sessions",
        hint: None,
    },
    Builtin {
        name: "list-agents",
        description: "List subagents, teammates, and other Claude sessions you can message",
        hint: None,
    },
    Builtin {
        name: "loop",
        description: "Run a prompt or slash command on a recurring interval (e.g. /loop 5m /foo). Omit the interval to let the model self-pace.",
        hint: Some("[interval] <prompt>"),
    },
    Builtin {
        name: "plan",
        description: "Enable plan mode or view the current session plan",
        hint: Some("[open|<description>]"),
    },
    Builtin {
        name: "recap",
        description: "Generate a one-line session recap now",
        hint: None,
    },
    Builtin {
        name: "reload-skills",
        description: "Pick up skills added or changed on disk during this session",
        hint: None,
    },
    Builtin {
        name: "rename",
        description: "Rename the current conversation",
        hint: Some("[name]"),
    },
    Builtin {
        name: "security-review",
        description: "Complete a security review of the pending changes on the current branch",
        hint: None,
    },
    Builtin {
        name: "simplify",
        description: "Review the changed code for reuse, simplification, efficiency, and altitude cleanups, then apply the fixes.",
        hint: None,
    },
    Builtin {
        name: "team-onboarding",
        description: "Help teammates ramp on Claude Code with a guide from your usage",
        hint: None,
    },
];

/// Built-ins and Claude's own mods' commands left out, as are names starting
/// with `_`: they open a terminal picker, dialog, or panel, are terminal-only,
/// quit, sign in or out, set up accounts or the terminal, only manage
/// background and cloud sessions, or are hidden from Claude's own menu.
const HIDDEN: &[&str] = &[
    "advisor",
    "agents",
    "artifacts",
    "auto-mode-setup",
    "autocompact",
    "autofix-pr",
    "background",
    "btw",
    "bug",
    "cd",
    "chrome",
    "cloud-plugins",
    "color",
    "config",
    "copy",
    "daemon",
    "design-consent",
    "design-login",
    "design-revoke",
    "desktop",
    "diff",
    "doctor",
    "effort",
    "exit",
    "export",
    "extra-usage",
    "fast",
    "feedback",
    "focus",
    "heapdump",
    "help",
    "hooks",
    "ide",
    "import",
    "install",
    "install-github-app",
    "install-slack-app",
    "keybindings",
    "keybindings-help",
    "login",
    "logout",
    "loops",
    "mcp",
    "memory",
    "mobile",
    "model",
    "output-style",
    "passes",
    "pause-memory",
    "permissions",
    "plugin",
    "powerup",
    "privacy-settings",
    "pro-trial-expired",
    "radio",
    "rate-limit-options",
    "release-notes",
    "reload-plugins",
    "remote-control",
    "remote-env",
    "resume",
    "rewind",
    "sandbox",
    "scroll-speed",
    "session",
    "setup-bedrock",
    "setup-vertex",
    "skill-doctor",
    "skills",
    "status",
    "statusline",
    "stickers",
    "stop",
    "subtask",
    "tasks",
    "teleport",
    "terminal-setup",
    "theme",
    "tui",
    "ultraplan",
    "ultrareview",
    "upgrade",
    "usage",
    "usage-credits",
    "version",
    "vim",
    "voice",
    "web-setup",
    "wellbeing",
    "workflow-launch-exec",
    "workflows",
];

/// Conversation resets the bridge refuses from a message, whatever defines them.
const REFUSED: &[&str] = &["new", "clear"];

/// The most command and skill files one list reads.
const MAX_FILES: usize = 1024;
/// How much of each file is read for its front matter.
const MAX_HEAD_BYTES: u64 = 8 * 1024;
const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn list(
    reported: Option<Vec<Reported>>,
    files: impl FnOnce() -> Vec<Found>,
) -> (bool, Vec<Command>) {
    let files = files();
    let Some(reported) = reported else {
        let commands = BUILTINS
            .iter()
            .map(builtin)
            .chain(files.into_iter().map(Found::command))
            .filter(|command| !hidden(&command.name))
            .collect();
        return (false, commands);
    };
    let commands = reported
        .into_iter()
        .filter_map(|entry| {
            let source = match entry.source.as_str() {
                "builtin" => "builtin",
                "plugin" => "plugin",
                "user" => "user",
                "mcp" => "mcp",
                _ => return None,
            };
            let name = entry.name.as_str();
            if hidden(name) {
                return None;
            }
            let found = files.iter().find(|found| found.name == entry.name);
            let hint = match source {
                "builtin" => BUILTINS
                    .iter()
                    .find(|builtin| builtin.name == name)
                    .and_then(|builtin| builtin.hint)
                    .map(str::to_owned),
                _ => found.and_then(|found| found.hint.clone()),
            };
            // Claude reports project files as the user's.
            let source = match (source, found) {
                ("user", Some(found)) => found.source,
                _ => source,
            };
            Some(Command {
                name: entry.name,
                description: entry.description,
                hint,
                source: source.into(),
            })
        })
        .collect();
    (true, commands)
}

/// Whether Claude has a command of this name that it may take only in its terminal.
pub fn only_in_terminal(name: &str) -> bool {
    HIDDEN.contains(&name)
}

/// Left out whatever defines it: a file by a hidden built-in's name runs the
/// built-in, and the bridge refuses a reset.
fn hidden(name: &str) -> bool {
    name.starts_with('_') || HIDDEN.contains(&name) || REFUSED.contains(&name)
}

/// Claude Code's configuration directory.
pub(crate) fn config_root() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))
        .unwrap_or_default()
}

/// A command or skill file.
#[derive(Debug, PartialEq)]
pub(crate) struct Found {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
    /// `project`, `user`, or `plugin`.
    pub source: &'static str,
}

impl Found {
    fn command(self) -> Command {
        Command {
            name: self.name,
            description: self.description,
            hint: self.hint,
            source: self.source.into(),
        }
    }
}

/// The project's, the user's, and enabled plugins' commands and skills, in
/// that order. Project files are looked for from `cwd` up to its git root.
pub(crate) fn discover(root: &Path, cwd: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let mut budget = MAX_FILES;
    let cwd = Path::new(cwd);
    let mut projects = Vec::new();
    if cwd.is_absolute() {
        for directory in cwd.ancestors().take(32) {
            let claude = directory.join(".claude");
            if !same_directory(&claude, root) {
                projects.push(claude);
            }
            if directory.join(".git").exists() {
                break;
            }
        }
    }
    for claude in &projects {
        commands(
            &claude.join("commands"),
            "",
            "project",
            &mut found,
            &mut budget,
        );
        skills(
            &claude.join("skills"),
            "",
            "project",
            &mut found,
            &mut budget,
        );
    }
    commands(&root.join("commands"), "", "user", &mut found, &mut budget);
    skills(&root.join("skills"), "", "user", &mut found, &mut budget);
    // The nearest project's settings override farther ones and the user's.
    let mut settings = vec![root.join("settings.json")];
    for claude in projects.iter().rev() {
        settings.push(claude.join("settings.json"));
        settings.push(claude.join("settings.local.json"));
    }
    for (plugin, path) in enabled_plugins(&settings, &root.join("plugins/installed_plugins.json")) {
        let manifest = read_json(&path.join(".claude-plugin/plugin.json"));
        let name = manifest["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or(&plugin)
            .to_owned();
        let prefix = format!("{name}:");
        let directories = |key: &str| {
            let mut paths = vec![path.join(key)];
            let extra = match &manifest[key] {
                Value::String(path) => vec![path.as_str()],
                Value::Array(paths) => paths.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            paths.extend(
                extra
                    .into_iter()
                    .filter(|extra| {
                        Path::new(extra)
                            .components()
                            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
                    })
                    .map(|extra| path.join(extra)),
            );
            paths.dedup();
            paths
        };
        for directory in directories("commands") {
            commands(&directory, &prefix, "plugin", &mut found, &mut budget);
        }
        for directory in directories("skills") {
            skills(&directory, &prefix, "plugin", &mut found, &mut budget);
        }
    }
    found
}

fn same_directory(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Markdown commands under `directory`, a subdirectory adding `dir:` to the name.
fn commands(
    directory: &Path,
    prefix: &str,
    source: &'static str,
    found: &mut Vec<Found>,
    budget: &mut usize,
) {
    fn walk(
        directory: &Path,
        prefix: &str,
        depth: usize,
        source: &'static str,
        found: &mut Vec<Found>,
        budget: &mut usize,
    ) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        entries.sort();
        for path in entries {
            if *budget == 0 {
                return;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if stem.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if depth < 3 {
                    walk(
                        &path,
                        &format!("{prefix}{stem}:"),
                        depth + 1,
                        source,
                        found,
                        budget,
                    );
                }
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            *budget -= 1;
            let Some(text) = head(&path) else { continue };
            let (matter, body) = front_matter(&text);
            let description = matter.description.unwrap_or_else(|| {
                body.lines()
                    .map(|line| line.trim().trim_start_matches('#').trim())
                    .find(|line| !line.is_empty())
                    .unwrap_or_default()
                    .to_owned()
            });
            found.push(Found {
                name: format!("{prefix}{stem}"),
                description,
                hint: matter.hint,
                source,
            });
        }
    }
    walk(directory, prefix, 0, source, found, budget);
}

/// Skills a user can invoke: each `<name>/SKILL.md` under `directory`.
fn skills(
    directory: &Path,
    prefix: &str,
    source: &'static str,
    found: &mut Vec<Found>,
    budget: &mut usize,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if *budget == 0 {
            return;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') || !path.is_dir() {
            continue;
        }
        *budget -= 1;
        let Some(text) = head(&path.join("SKILL.md")) else {
            continue;
        };
        let (matter, _) = front_matter(&text);
        if matter.user_invocable == Some(false) {
            continue;
        }
        found.push(Found {
            name: format!("{prefix}{name}"),
            description: matter.description.unwrap_or_default(),
            hint: matter.hint,
            source,
        });
    }
}

/// Enabled plugins and where they are installed: `enabledPlugins` across the
/// settings files, a later file overriding an earlier one.
fn enabled_plugins(settings: &[PathBuf], installed: &Path) -> Vec<(String, PathBuf)> {
    let mut enabled = std::collections::BTreeMap::new();
    for path in settings {
        if let Value::Object(plugins) = &read_json(path)["enabledPlugins"] {
            for (key, value) in plugins {
                enabled.insert(key.clone(), value == &Value::Bool(true));
            }
        }
    }
    let installed = read_json(installed);
    enabled
        .into_iter()
        .filter(|(_, on)| *on)
        .filter_map(|(key, _)| {
            let path = installed["plugins"][&key]
                .as_array()?
                .iter()
                .find_map(|entry| entry["installPath"].as_str())
                .filter(|path| path.starts_with('/'))?;
            let plugin = key.split('@').next().unwrap_or(&key).to_owned();
            Some((plugin, PathBuf::from(path)))
        })
        .collect()
}

fn read_json(path: &Path) -> Value {
    let Ok(file) = fs::File::open(path) else {
        return Value::Null;
    };
    let mut bytes = Vec::new();
    if file.take(MAX_JSON_BYTES).read_to_end(&mut bytes).is_err() {
        return Value::Null;
    }
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn head(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_HEAD_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Debug, Default, PartialEq)]
struct FrontMatter {
    description: Option<String>,
    hint: Option<String>,
    user_invocable: Option<bool>,
}

/// The fields a command or skill file's YAML front matter sets, and the body
/// after it. Values are read as text: a hint stays as written.
fn front_matter(text: &str) -> (FrontMatter, &str) {
    let mut matter = FrontMatter::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (matter, text);
    };
    let mut lines = rest.split_inclusive('\n').peekable();
    let mut consumed = 0;
    let mut closed = false;
    while let Some(line) = lines.next() {
        consumed += line.len();
        let trimmed = line.trim_end();
        if trimmed == "---" || trimmed == "..." {
            closed = true;
            break;
        }
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let mut value = value.trim().to_owned();
        if matches!(value.as_str(), "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            let mut parts = Vec::new();
            while let Some(next) = lines.peek() {
                if !(next.starts_with([' ', '\t']) || next.trim().is_empty()) {
                    break;
                }
                consumed += next.len();
                parts.push(next.trim().to_owned());
                lines.next();
            }
            value = parts.join(" ");
        } else {
            value = unquote(&value);
        }
        let value = value.trim().to_owned();
        match key.trim() {
            "description" if !value.is_empty() => matter.description = Some(value),
            "argument-hint" if !value.is_empty() => matter.hint = Some(value),
            "user-invocable" => matter.user_invocable = value.parse().ok(),
            _ => (),
        }
    }
    if !closed {
        return (FrontMatter::default(), text);
    }
    (matter, &rest[consumed..])
}

fn unquote(value: &str) -> String {
    if value.len() >= 2 {
        if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            return inner.replace("\\\"", "\"").replace("\\\\", "\\");
        }
        if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
            return inner.replace("''", "'");
        }
    }
    value.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(name: &str, source: &str) -> Reported {
        Reported {
            name: name.into(),
            description: format!("{name} described"),
            source: source.into(),
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// An owned Claude configuration and project with each kind of file.
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("claude");
        let project = dir.path().join("project");
        fs::create_dir_all(project.join(".git")).unwrap();
        write(
            &root.join("commands/deploy.md"),
            "---\ndescription: Deploy the site\nargument-hint: \"[environment]\"\n---\nBody\n",
        );
        write(
            &root.join("commands/git/sync.md"),
            "# Sync the branch\n\nBody\n",
        );
        write(
            &root.join("commands/model.md"),
            "Shadowed by the built-in\n",
        );
        write(
            &root.join("skills/writer/SKILL.md"),
            "---\nname: writer\ndescription: >-\n  Write things\n  well\nargument-hint: <topic>\n---\n",
        );
        write(
            &root.join("skills/hidden/SKILL.md"),
            "---\ndescription: Model only\nuser-invocable: false\n---\n",
        );
        write(
            &project.join(".claude/commands/release.md"),
            "---\ndescription: 'Cut a release'\nargument-hint: <version>\n---\n",
        );
        write(
            &project.join(".claude/skills/review-pr/SKILL.md"),
            "---\ndescription: Review a pull request\n---\n",
        );
        let plugin = dir.path().join("cache/market/tools/1.0.0");
        write(
            &plugin.join(".claude-plugin/plugin.json"),
            r#"{"name":"tools","skills":"./extra"}"#,
        );
        write(
            &plugin.join("commands/lint.md"),
            "---\ndescription: Lint\nargument-hint: '[path]'\n---\n",
        );
        write(
            &plugin.join("extra/format/SKILL.md"),
            "---\ndescription: Format code\n---\n",
        );
        let disabled = dir.path().join("cache/market/off/1.0.0");
        write(
            &disabled.join("commands/never.md"),
            "---\ndescription: Off\n---\n",
        );
        write(
            &root.join("settings.json"),
            r#"{"enabledPlugins":{"tools@market":true,"off@market":true}}"#,
        );
        write(
            &project.join(".claude/settings.local.json"),
            r#"{"enabledPlugins":{"off@market":false}}"#,
        );
        write(
            &root.join("plugins/installed_plugins.json"),
            &serde_json::json!({"version":2,"plugins":{
                "tools@market":[{"scope":"user","installPath":plugin}],
                "off@market":[{"scope":"user","installPath":disabled}],
            }})
            .to_string(),
        );
        (dir, root, project)
    }

    #[test]
    fn files_give_commands_skills_and_hints_by_scope() {
        let (_dir, root, project) = fixture();
        let found = discover(&root, project.join("src").to_str().unwrap());
        let summary: Vec<_> = found
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    f.description.as_str(),
                    f.hint.as_deref(),
                    f.source,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("release", "Cut a release", Some("<version>"), "project"),
                ("review-pr", "Review a pull request", None, "project"),
                ("deploy", "Deploy the site", Some("[environment]"), "user"),
                ("git:sync", "Sync the branch", None, "user"),
                ("model", "Shadowed by the built-in", None, "user"),
                ("writer", "Write things well", Some("<topic>"), "user"),
                ("tools:lint", "Lint", Some("[path]"), "plugin"),
                ("tools:format", "Format code", None, "plugin"),
            ]
        );
    }

    #[test]
    fn without_a_mod_lists_vendored_builtins_and_files() {
        let (_dir, root, project) = fixture();
        let (live, commands) = list(None, || discover(&root, project.to_str().unwrap()));
        assert!(!live);
        let names: Vec<_> = commands.iter().map(|c| c.name.as_str()).collect();
        for name in [
            "compact",
            "rename",
            "deploy",
            "writer",
            "tools:lint",
            "release",
        ] {
            assert!(names.contains(&name), "{name} missing from {names:?}");
        }
        assert!(
            !names.contains(&"model"),
            "a hidden built-in's name stays hidden"
        );
        let compact = commands.iter().find(|c| c.name == "compact").unwrap();
        assert_eq!(
            compact.hint.as_deref(),
            Some("<optional custom summarization instructions>")
        );
        assert_eq!(compact.source, "builtin");
    }

    #[test]
    fn the_live_list_keeps_its_commands_with_hints_and_scopes_and_hides_the_rest() {
        let (_dir, root, project) = fixture();
        let reported = vec![
            reported("compact", "builtin"),
            reported("branch", "builtin"),
            reported("model", "builtin"),
            reported("__remote-workflow", "builtin"),
            reported("diff", "plugin"),
            reported("resume", "builtin"),
            reported("clear", "builtin"),
            reported("new", "user"),
            reported("future-builtin", "builtin"),
            reported("deploy", "user"),
            reported("release", "user"),
            reported("tools:lint", "plugin"),
            reported("github:pr", "mcp"),
            reported("odd", "unknown"),
        ];
        let (live, commands) = list(Some(reported), || {
            discover(&root, project.to_str().unwrap())
        });
        assert!(live);
        let summary: Vec<_> = commands
            .iter()
            .map(|c| (c.name.as_str(), c.hint.as_deref(), c.source.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "compact",
                    Some("<optional custom summarization instructions>"),
                    "builtin"
                ),
                ("branch", Some("[name]"), "builtin"),
                ("future-builtin", None, "builtin"),
                ("deploy", Some("[environment]"), "user"),
                ("release", Some("<version>"), "project"),
                ("tools:lint", Some("[path]"), "plugin"),
                ("github:pr", None, "mcp"),
            ]
        );
        assert_eq!(commands[0].description, "compact described");
        // Files the live list does not report are not added.
        assert!(!summary.iter().any(|(name, ..)| *name == "writer"));
    }

    #[test]
    fn vendored_tables_are_disjoint_and_sorted() {
        for builtin in BUILTINS {
            assert!(!HIDDEN.contains(&builtin.name), "{}", builtin.name);
            assert!(!REFUSED.contains(&builtin.name), "{}", builtin.name);
        }
        assert!(BUILTINS.windows(2).all(|pair| pair[0].name < pair[1].name));
        assert!(HIDDEN.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn front_matter_is_read_as_text() {
        let (matter, body) = front_matter(
            "---\r\ndescription: \"Say \\\"hi\\\"\"\r\nargument-hint: [a] [b]\r\nother:\r\n  - nested\r\n---\r\nBody\r\n",
        );
        assert_eq!(matter.description.as_deref(), Some("Say \"hi\""));
        assert_eq!(matter.hint.as_deref(), Some("[a] [b]"));
        assert_eq!(body, "Body\r\n");
        let (matter, body) = front_matter("---\ndescription: unterminated\n");
        assert_eq!(matter, FrontMatter::default());
        assert!(body.starts_with("---"));
        assert_eq!(front_matter("No front matter").1, "No front matter");
    }
}
