//! `muxscope keys`: the bindings a terminal or multiplexer needs for the global
//! keys, from one table. Each host's program writes its own terminal's syntax;
//! Muxscope never edits a terminal's config, and the owner includes what it prints.
use anyhow::{Context, Result, ensure};
use std::{os::unix::process::CommandExt, path::Path, process::Command};

pub(crate) fn command(host: &str, path: Option<&Path>) -> Result<()> {
    ensure!(
        !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'-'),
        "Name a host, such as tmux or kitty"
    );
    let program = std::env::current_exe()?.with_file_name(format!("muxscope-host-{host}"));
    let mut plugin = Command::new(&program);
    if let Some(path) = path {
        plugin.arg("--config").arg(path);
    }
    Err(plugin.arg("keys").exec()).with_context(|| format!("Run {}", program.display()))
}
