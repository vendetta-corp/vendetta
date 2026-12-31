//! `vendetta --help`: the commands in groups, by what an owner does, and what
//! an unknown command's error suggests.

use clap::Command;
use vendetta_plugins::commands::{Commands, shipped_plugin};

/// Every visible built-in command, in the order the help lists them. The
/// commands page's generator (website/docs/scripts/commands.ts) reads each
/// heading ending in `commands:`.
const GROUPS: [(&str, &[&str]); 5] = [
    (
        "Setup commands:",
        &[
            "status",
            "config",
            "plugin",
            "notify",
            "install",
            "uninstall",
            "providers",
            "secret",
            "owner",
            "update",
        ],
    ),
    (
        "Agent commands:",
        &[
            "agent",
            "group",
            "open",
            "project",
            "schedule",
            "workflow",
            "skill",
            "mcp",
            "tools",
            "master-start",
        ],
    ),
    (
        "People and sandbox commands:",
        &[
            "people",
            "share",
            "sandbox",
            "host",
            "vm",
            "coordinator",
            "web",
        ],
    ),
    (
        "Alert and page commands:",
        &["alert", "timer", "live", "page"],
    ),
    (
        "Developer commands:",
        &["service", "snapshot", "api", "release"],
    ),
];

/// `command` with its help listing the groups, then the plugins' commands.
pub(crate) fn grouped(command: Command, plugins: Option<&Commands>) -> Command {
    let width = command
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .map(|sub| sub.get_name().len())
        .max()
        .unwrap_or_default();
    let styles = command.get_styles();
    let (header, literal) = (*styles.get_header(), *styles.get_literal());
    let mut listed = String::new();
    for (heading, names) in GROUPS {
        listed.push_str(&format!("{header}{heading}{header:#}\n"));
        for name in names {
            let Some(sub) = command.find_subcommand(name) else {
                continue;
            };
            let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
            listed.push_str(&format!("  {literal}{name:width$}{literal:#}  {about}\n"));
        }
        listed.push('\n');
    }
    if let Some(help) = plugins.and_then(Commands::help) {
        listed.push_str(&help);
        listed.push_str("\n\n");
    }
    command.help_template(format!(
        "{{about}}\n\n{{usage-heading}} {{usage}}\n\n{listed}{header}Options:{header:#}\n{{options}}\n\n\
         `vendetta COMMAND --help` says more of each. Guides: https://docs.vendetta.sh"
    ))
}

/// What the error for the unknown command `name` says: the plugin that has
/// it, while that is off, else the nearest command there is.
pub(crate) fn unknown(name: &str, command: &Command, plugins: &Commands) -> String {
    if let Some(clash) = plugins.clash(name) {
        return format!("'{name}' is not available: {clash}");
    }
    if let Some(plugin) = shipped_plugin(name) {
        return format!(
            "'{name}' is the {plugin} plugin's command, and that plugin is off\n\n  \
             tip: turn it on with `vendetta plugin enable {plugin}`"
        );
    }
    let known = command
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .map(clap::Command::get_name)
        .chain(plugins.names());
    match nearest(name, known) {
        Some(near) => format!(
            "unrecognized subcommand '{name}'\n\n  tip: a similar subcommand exists: '{near}'"
        ),
        None => format!("unrecognized subcommand '{name}'"),
    }
}

/// The one of `known` most like `name`, where any is like enough: clap's own
/// measure for the subcommands it checks itself.
fn nearest<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    known
        .map(|candidate| (strsim::jaro(name, candidate), candidate))
        .filter(|(likeness, _)| *likeness > 0.7)
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, candidate)| candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn every_visible_command_is_in_one_group() {
        let command = crate::with_group(crate::Cli::command(), false);
        let mut grouped: Vec<&str> = GROUPS
            .iter()
            .flat_map(|(_, names)| *names)
            .copied()
            .collect();
        let mut visible: Vec<&str> = command
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set())
            .map(clap::Command::get_name)
            .collect();
        grouped.sort_unstable();
        visible.sort_unstable();
        assert_eq!(grouped, visible, "GROUPS lists each visible command once");
    }

    #[test]
    fn help_lists_groups_and_no_command_only_a_key_binding_runs() {
        let help = grouped(crate::Cli::command(), None)
            .render_help()
            .to_string();
        assert!(help.contains("Setup commands:\n  status "), "{help}");
        assert!(
            help.contains("Options:\n") && help.contains("--config"),
            "{help}"
        );
        for hidden in ["agents-focus", "last-agent", "claude-forward"] {
            assert!(!help.contains(hidden), "{hidden} in:\n{help}");
        }
    }

    #[test]
    fn group_chats_are_in_no_help_while_they_are_off() {
        let off = crate::Cli::command();
        let help = grouped(off.clone(), None).render_help().to_string();
        assert!(
            !help.contains("\n  group ") && !help.contains("Group chats"),
            "{help}"
        );
        let said = unknown("group", &off, &Commands::default());
        assert!(!said.contains("'group'\n\n  tip: a similar subcommand exists: 'group'"));
        let on = grouped(crate::with_group(off, false), None);
        let help = on.clone().render_help().to_string();
        assert!(help.contains("\n  group "), "{help}");
        let given = on.try_get_matches_from(["vendetta", "group", "list"]);
        assert_eq!(given.unwrap().subcommand_name(), Some("group"));
    }

    #[test]
    fn an_unknown_command_names_the_nearest_or_the_plugin_that_is_off() {
        let command = crate::Cli::command();
        let said = |name: &str| unknown(name, &command, &Commands::default());
        assert!(said("plgin").contains("'plugin'"), "{}", said("plgin"));
        assert!(
            said("agents").contains("exists: 'agent'"),
            "{}",
            said("agents")
        );
        assert_eq!(said("zzz"), "unrecognized subcommand 'zzz'");
        assert!(
            said("app").contains("vendetta plugin enable app"),
            "{}",
            said("app")
        );
    }
}
