//! Launches into a new terminal window, for agents outside any multiplexer.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::LazyLock,
};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// The terminal argv; the agent command is appended and `{cwd}` is replaced.
    pub(super) terminal: Vec<String>,
    /// The host a launch goes to when nothing says where: `tmux`, `kitty`, ...
    pub(super) host: String,
    /// Each agent's own systemd scope and its limits.
    pub(crate) scope: crate::agents::scopes::Settings,
}

static CONFIGURATION: crate::config::Live<Settings> = crate::config::Live::new();
static DEFAULTS: LazyLock<Settings> = LazyLock::new(Settings::default);

/// Set at startup, and again when the worker reloads its config.
pub(crate) fn configure(settings: &Settings) {
    crate::agents::scopes::configure(&settings.scope);
    CONFIGURATION.set(settings.clone());
}

fn settings() -> &'static Settings {
    CONFIGURATION.get().unwrap_or(&DEFAULTS)
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        settings.terminal.is_empty()
            || (!settings.terminal[0].is_empty()
                && settings.terminal.iter().all(|arg| !arg.contains('\0'))),
        "launch.terminal must be a nonempty argv without NUL bytes"
    );
    crate::agents::scopes::validate(&settings.scope)
}

/// The host launches go to when nothing says where.
pub(crate) fn default_host() -> &'static str {
    match settings().host.as_str() {
        "" => vendetta_host::TMUX,
        host => host,
    }
}

/// Whether agents can start outside tmux.
pub(crate) fn configured() -> bool {
    !settings().terminal.is_empty()
}

/// Start `provider` in `cwd` in a new terminal window, with an optional
/// immutable session profile and extra arguments. Returns the profile's launch token.
pub(crate) fn launch(
    provider: &str,
    cwd: &str,
    profile: Option<&crate::agents::session_profiles::Profile>,
    choice: &crate::agents::harnesses::Choice,
    extra: &[&str],
) -> Result<Option<String>> {
    crate::people::person::refuse_host("a launch")?;
    crate::people::machines::refuse_clone(cwd)?;
    let terminal = &settings().terminal;
    ensure!(
        !terminal.is_empty(),
        "Set [launch] terminal to start agents outside tmux"
    );
    let policy = crate::agents::harnesses::policy(provider)?;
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
    // Persist before any launch side effect, as tmux launches do.
    let token = profile
        .map(crate::agents::session_profiles::prepare)
        .transpose()?;
    let marker = token
        .as_ref()
        .map(|token| format!("{}={token}", crate::agents::session_profiles::MARKER));
    let environment = crate::worker::proxies::launch_environment(provider);
    let mut command = crate::worker::proxies::launch_command(&environment, &[]);
    policy.append_command(&mut command, &program, marker.as_deref());
    command.extend(chosen.iter().map(String::as_str));
    command.extend(arguments.iter().map(String::as_str));
    command.extend_from_slice(extra);
    crate::agents::harnesses::prepare(provider, cwd)?;
    let command = crate::agents::scopes::wrap(&command);
    let mut process = Command::new(&terminal[0]);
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
    std::thread::spawn(move || child.wait());
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_argv_must_be_usable() {
        validate(&Settings::default()).unwrap();
        validate(&Settings {
            terminal: vec!["kitty".into(), "--detach".into()],
            ..Settings::default()
        })
        .unwrap();
        for terminal in [vec![String::new()], vec!["kitty".into(), "a\0b".into()]] {
            assert!(
                validate(&Settings {
                    terminal,
                    ..Settings::default()
                })
                .is_err()
            );
        }
    }
}
