//! `vendetta NAME ...` for the commands plugins register: each enabled
//! plugin's manifest names them, resolved from the config on disk, so they
//! work while the worker is stopped. Built-in commands always win; a name two
//! plugins claim, or a built-in's, registers nothing and is reported.
use crate::Plugins;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;

/// A command as a plugin's table declares it (docs/plugins.md).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Declared {
    /// The command, `vendetta NAME`.
    pub(crate) name: String,
    /// Its one-line description in `vendetta --help`.
    pub(crate) description: String,
    /// Fixed arguments after the plugin's own argv.
    #[serde(default)]
    pub(crate) args: Vec<String>,
}

/// A command Vendetta's own plugins register, in its manifest: the name, its
/// one-line description, and the fixed arguments after the plugin's argv.
pub(crate) type Shipped = (&'static str, &'static str, &'static [&'static str]);

/// A command `vendetta` runs for a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registered {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) plugin: String,
    /// What runs, before the global options and the rest of the arguments.
    pub(crate) argv: Vec<String>,
}

impl Registered {
    /// What runs, before the global options and the rest of the arguments.
    pub fn argv(&self) -> &[String] {
        &self.argv
    }
}

/// The commands the config's enabled plugins register, and why any were not.
#[derive(Debug, Default)]
pub struct Commands {
    pub(crate) registered: Vec<Registered>,
    pub(crate) refused: Vec<String>,
}

impl Commands {
    pub fn find(&self, name: &str) -> Option<&Registered> {
        self.registered.iter().find(|command| command.name == name)
    }

    /// The help's list of them, under its own heading.
    pub fn help(&self) -> Option<String> {
        if self.registered.is_empty() {
            return None;
        }
        let width = self
            .registered
            .iter()
            .map(|command| command.name.len())
            .max()
            .unwrap_or(0);
        let lines: Vec<String> = self
            .registered
            .iter()
            .map(|command| {
                format!(
                    "  {:width$}  {}",
                    command.name,
                    command.description,
                    width = width
                )
            })
            .collect();
        Some(format!("Plugin commands:\n{}", lines.join("\n")))
    }
}

/// Every command enabled plugins declare, before clashes are settled: the
/// plugin, its argv, and the command.
fn declared(plugins: &Plugins) -> Result<Vec<(String, Vec<String>, Declared)>> {
    let mut found = Vec::new();
    for plugin in crate::with_commands(plugins)? {
        for command in plugin.commands {
            found.push((plugin.name.clone(), plugin.argv.clone(), command));
        }
    }
    Ok(found)
}

/// The commands plugins register, given the built-in commands' names.
pub fn resolve(plugins: &Plugins, builtins: &[String]) -> Result<Commands> {
    let mut commands = Commands::default();
    let mut by_name: BTreeMap<String, Vec<(String, Vec<String>, Declared)>> = BTreeMap::new();
    for (plugin, argv, command) in declared(plugins)? {
        by_name
            .entry(command.name.clone())
            .or_default()
            .push((plugin, argv, command));
    }
    for (name, claims) in by_name {
        let plugins: Vec<&str> = claims.iter().map(|(plugin, ..)| plugin.as_str()).collect();
        if builtins.contains(&name) {
            commands.refused.push(format!(
                "plugins.{}: command {name} is built into vendetta; it is not registered",
                plugins.join(", plugins.")
            ));
            continue;
        }
        if claims.len() > 1 {
            commands.refused.push(format!(
                "plugins.{}: each registers command {name}; none is registered",
                plugins.join(" and plugins.")
            ));
            continue;
        }
        let (plugin, mut argv, command) = claims.into_iter().next().expect("one claim");
        argv.extend(command.args);
        commands.registered.push(Registered {
            name,
            description: command.description,
            plugin,
            argv,
        });
    }
    Ok(commands)
}

/// Each plugin command that clashes and is not registered, as a warning on
/// stderr: from `vendetta config check`, and the worker as it loads plugins.
pub fn report(plugins: &Plugins, builtins: &[String]) {
    match resolve(plugins, builtins) {
        Ok(commands) => {
            for refused in commands.refused {
                eprintln!("Plugin commands: {refused}");
            }
        }
        Err(error) => eprintln!("Plugin commands: {error:#}"),
    }
}

/// A command's name: lowercase letters, digits, and hyphens, starting with a
/// letter, up to 64 characters.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Runs `command` in place of this process: its argv, then the global
/// options `vendetta` was given, then the rest of the arguments. The same
/// terminal, stdin, stdout, and stderr; its exit code is the command's.
pub fn exec(command: &Registered, globals: &[String], rest: &[String]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let (program, leading) = command
        .argv
        .split_first()
        .context("The plugin's command is empty")?;
    let error = vendetta_instance::command(program)
        .args(leading)
        .args(globals)
        .args(rest)
        .exec();
    if error.kind() == std::io::ErrorKind::NotFound
        && crate::shipped_manifest(&command.plugin).is_some()
    {
        anyhow::bail!(
            "vendetta {} needs the {} plugin, which is not installed: vendetta plugin install {}",
            command.name,
            command.plugin,
            command.plugin
        );
    }
    Err(error).with_context(|| format!("Run {} for vendetta {}", program, command.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Plugins {
        crate::parse_plugins(text).unwrap()
    }

    fn builtins() -> Vec<String> {
        ["agent", "config", "schedule"].map(String::from).to_vec()
    }

    fn names(commands: &Commands) -> Vec<&str> {
        commands
            .registered
            .iter()
            .map(|command| command.name.as_str())
            .collect()
    }

    #[test]
    fn each_proxy_registers_its_status_only_while_on() {
        assert!(
            resolve(&config(""), &builtins())
                .unwrap()
                .find("claude-proxy")
                .is_none()
        );
        let both = resolve(
            &config("[plugins.claude-proxy]\n[plugins.git-proxy]\n"),
            &builtins(),
        )
        .unwrap();
        assert!(both.find("claude-proxy").unwrap().argv[0].ends_with("/vendetta-claude-proxy"));
        assert!(both.find("git-proxy").unwrap().argv[0].ends_with("/vendetta-git-proxy"));
        let off = resolve(
            &config("[plugins.git-proxy]\nenabled = false\n"),
            &builtins(),
        )
        .unwrap();
        assert!(off.find("git-proxy").is_none());
    }

    #[test]
    fn the_tui_is_on_until_turned_off_and_app_with_its_plugin() {
        let none = resolve(&config(""), &builtins()).unwrap();
        assert_eq!(names(&none), ["tui"]);
        let tui = none.find("tui").unwrap();
        assert_eq!(tui.plugin, "tui");
        assert!(tui.argv[0].ends_with("/vendetta-tui"), "{:?}", tui.argv);
        let both = resolve(&config("[plugins.app]\n"), &builtins()).unwrap();
        assert_eq!(names(&both), ["app", "tui"]);
        assert!(both.find("app").unwrap().argv[0].ends_with("/vendetta-app"));
        let diff = resolve(&config("[plugins.diff]\n"), &builtins()).unwrap();
        let command = diff.find("diff").unwrap();
        assert!(
            command.argv[0].ends_with("/vendetta-diff"),
            "{:?}",
            command.argv
        );
        assert_eq!(command.argv[1..], ["cli"]);
        let off = resolve(
            &config("[plugins.tui]\nenabled = false\n[plugins.app]\nenabled = false\n"),
            &builtins(),
        )
        .unwrap();
        assert!(off.registered.is_empty() && off.refused.is_empty());
    }

    #[test]
    fn a_plugin_command_runs_its_argv_then_fixed_arguments() {
        let commands = resolve(
            &config(
                "[plugins.notes]\ncommand = ['/opt/notes', '--quiet']\n\
                 [[plugins.notes.commands]]\nname = 'notes'\ndescription = 'Your notes'\nargs = ['cli']\n",
            ),
            &builtins(),
        )
        .unwrap();
        let notes = commands.find("notes").unwrap();
        assert_eq!(notes.argv, ["/opt/notes", "--quiet", "cli"]);
        assert_eq!(notes.description, "Your notes");
        let help = commands.help().unwrap();
        assert!(help.starts_with("Plugin commands:\n"), "{help}");
        assert!(help.contains("notes  Your notes"), "{help}");
    }

    #[test]
    fn built_ins_win_and_a_name_two_plugins_claim_registers_nothing() {
        let commands = resolve(
            &config(
                "[plugins.a]\ncommand = ['a']\n[[plugins.a.commands]]\nname = 'agent'\ndescription = 'x'\n\
                 [[plugins.a.commands]]\nname = 'same'\ndescription = 'x'\n\
                 [plugins.b]\ncommand = ['b']\n[[plugins.b.commands]]\nname = 'same'\ndescription = 'y'\n\
                 [[plugins.b.commands]]\nname = 'own'\ndescription = 'y'\n",
            ),
            &builtins(),
        )
        .unwrap();
        assert_eq!(names(&commands), ["own", "tui"]);
        assert_eq!(commands.refused.len(), 2, "{:?}", commands.refused);
        assert!(commands.refused[0].contains("agent is built into vendetta"));
        assert!(commands.refused[1].contains("plugins.a and plugins.b"));
    }

    #[test]
    fn a_disabled_plugin_registers_nothing() {
        let commands = resolve(
            &config(
                "[plugins.notes]\ncommand = ['notes']\nenabled = false\n\
                 [[plugins.notes.commands]]\nname = 'notes'\ndescription = 'x'\n",
            ),
            &builtins(),
        )
        .unwrap();
        assert!(commands.find("notes").is_none());
    }

    #[test]
    fn commands_are_checked_as_the_config_loads() {
        let parse = crate::parse_plugins;
        // Vendetta's own plugins declare theirs; a config cannot.
        assert!(
            parse("[plugins.app]\n[[plugins.app.commands]]\nname = 'm'\ndescription = 'x'\n")
                .is_err()
        );
        assert!(
            parse("[plugins.n]\ncommand = ['n']\n[[plugins.n.commands]]\nname = 'Bad'\ndescription = 'x'\n")
                .is_err()
        );
        assert!(
            parse("[plugins.n]\ncommand = ['n']\n[[plugins.n.commands]]\nname = 'n'\n").is_err()
        );
        // The chooser runs no service: its table holds only enabled.
        assert!(parse("[plugins.tui]\ncommand = ['x']\n").is_err());
        parse("[plugins.tui]\nenabled = false\n").unwrap();
    }
}
