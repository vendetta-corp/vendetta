//! Launches into a new terminal window, for agents outside any multiplexer.
use anyhow::{Context, Result, ensure};

use std::{os::unix::process::CommandExt, path::Path, process::Stdio, sync::LazyLock};
use vendetta_base::settings::launch::Settings;

vendetta_instance::instance_local! {
    static CONFIGURATION: vendetta_base::config::Live<Settings> = vendetta_base::config::Live::new();
}
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Set at startup, and again when the worker reloads its config.
pub fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
}

vendetta_instance::instance_local! {
    /// The kinds of terminal whose plugin the config runs: `terminal-KIND`.
    static PLUGINS: vendetta_base::config::Live<Vec<String>> = vendetta_base::config::Live::new();
}

/// Set at startup, and again when the worker reloads its config: the
/// terminal plugins whose tables it has, but not one set `enabled = false`.
pub fn configure_plugins(plugins: &vendetta_plugins::Plugins) {
    PLUGINS.set(
        plugins
            .iter()
            .filter(|(_, plugin)| plugin.enabled)
            .filter_map(|(name, _)| name.strip_prefix("terminal-"))
            .map(str::to_owned)
            .collect(),
    );
}

/// The kinds of terminal whose plugin the config runs.
pub fn plugin_kinds() -> Vec<String> {
    PLUGINS
        .get()
        .map(|kinds| kinds.to_vec())
        .unwrap_or_default()
}

/// Whether the config runs a terminal of `kind`, so a launch waits while it starts.
pub fn expected(kind: &str) -> bool {
    PLUGINS
        .get()
        .is_some_and(|kinds| kinds.iter().any(|known| known == kind))
}

fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

/// The terminal launches go to when nothing says where.
pub fn default_terminal() -> &'static str {
    match settings().terminal.as_str() {
        "" => vendetta_terminal::TMUX,
        terminal => terminal,
    }
}

/// Whether agents can start outside tmux.
pub fn configured() -> bool {
    !settings().window.is_empty()
}

/// Start `provider` in `cwd` in a new terminal window, with an optional
/// immutable session profile and extra arguments. Returns the profile's launch token.
pub fn launch(
    provider: &str,
    cwd: &str,
    profile: Option<&crate::agents::session_profiles::Profile>,
    choice: &crate::agents::harnesses::Choice,
    extra: &[&str],
) -> Result<Option<String>> {
    vendetta_base::settings::person::refuse_host("a launch")?;
    vendetta_base::settings::sandboxes::refuse_clone(cwd)?;
    let terminal = &settings().window;
    ensure!(
        !terminal.is_empty(),
        "Set [launch] window to start agents outside tmux"
    );
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    ensure!(
        profile.is_none_or(|profile| profile.model.is_none()) || choice.model.is_none(),
        "The session profile names the model already"
    );
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let arguments = profile
        .map(crate::agents::session_profiles::arguments)
        .transpose()?
        .unwrap_or_default();
    let own = [&chosen[..], &arguments[..]].concat();
    let policy = crate::agents::harnesses::policy(provider)?.beside(provider, &own)?;
    // Persist before any launch side effect, as tmux launches do.
    let token = profile
        .map(crate::agents::session_profiles::prepare)
        .transpose()?;
    let marker = token
        .as_ref()
        .map(|token| format!("{}={token}", crate::agents::session_profiles::MARKER));
    let taken = crate::agents::logins::current(provider);
    let logins = &taken.logins;
    let mut environment = crate::agents::above::above().launch_environment(provider, logins);
    environment.extend(crate::agents::logins::pick_marker(&taken));
    environment.extend(crate::agents::session_profiles::chat_marker());
    let mut command = crate::agents::launch::launch_command(&environment, &[]);
    policy.append_command(&mut command, &program, marker.as_deref());
    command.extend(own.iter().map(String::as_str));
    command.extend_from_slice(extra);
    let shared = crate::agents::above::above().launch_arguments(provider, logins);
    command.extend(shared.iter().map(String::as_str));
    crate::agents::harnesses::prepare(provider, cwd)?;
    let mut process = vendetta_instance::command(&terminal[0]);
    process
        .args(terminal[1..].iter().map(|arg| arg.replace("{cwd}", cwd)))
        .args(&command)
        .current_dir(cwd)
        // The agent is not in tmux, whatever started Vendetta.
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = process
        .spawn()
        .with_context(|| format!("Start {}", terminal[0]))?;
    vendetta_instance::spawn(move || child.wait());
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_plugin_whose_table_is_disabled_is_not_expected() {
        let instance = vendetta_instance::Instance::new("terminal plugins");
        let _entered = instance.enter();
        let table = |enabled: bool| -> vendetta_plugins::Plugin {
            serde_json::from_value(serde_json::json!({"enabled": enabled})).unwrap()
        };
        configure_plugins(&vendetta_plugins::Plugins::from([(
            "terminal-tmux".to_owned(),
            table(false),
        )]));
        assert!(!expected("tmux"));
        configure_plugins(&vendetta_plugins::Plugins::from([(
            "terminal-tmux".to_owned(),
            table(true),
        )]));
        assert!(expected("tmux"));
    }
    use vendetta_base::settings::launch::validate;

    #[test]
    fn window_argv_must_be_usable() {
        validate(&Settings::default()).unwrap();
        validate(&Settings {
            window: vec!["kitty".into(), "--detach".into()],
            ..Settings::default()
        })
        .unwrap();
        for window in [vec![String::new()], vec!["kitty".into(), "a\0b".into()]] {
            assert!(
                validate(&Settings {
                    window,
                    ..Settings::default()
                })
                .is_err()
            );
        }
    }
}
