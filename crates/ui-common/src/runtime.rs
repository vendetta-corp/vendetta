use crate::tmux::Tmux;
use anyhow::Result;
use std::{
    fs,
    hash::{Hash, Hasher},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

/// A private file under the runtime directory, shared by
/// the chooser, the HUD, and the tab labels.
pub fn runtime_file(tmux: &Tmux, extension: &str) -> Result<PathBuf> {
    let base = muxscope_protocol::runtime_directory().unwrap_or_else(|| {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
            })
    });
    let dir = base.join("muxscope/hud");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    // The socket, not the server's lifetime: these files serve a user's hosts
    // whether or not a tmux server runs.
    // Every reader must name it alike, so links are resolved: /tmp is one on macOS.
    let socket = muxscope_host::canonical_socket(&tmux.socket)?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    socket.hash(&mut hash);
    Ok(dir.join(format!("{:016x}.{extension}", hash.finish())))
}
