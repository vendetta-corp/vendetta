use anyhow::Result;
use std::{
    fs,
    hash::{Hash, Hasher},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

/// A private file under the runtime directory for the user's terminals at the
/// tmux `socket`, shared by the chooser, the HUD, and the tab labels.
pub fn runtime_file(socket: &Path, extension: &str) -> Result<PathBuf> {
    let base = vendetta_protocol::runtime_directory().unwrap_or_else(|| {
        vendetta_protocol::dirs::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(vendetta_protocol::dirs::var_os("HOME").unwrap_or_default())
                    .join(".local/state")
            })
    });
    let dir = base.join("vendetta/hud");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    // The socket, not the server's lifetime: these files serve a user's terminals
    // whether or not a tmux server runs.
    // Every reader must name it alike, so links are resolved: /tmp is one on macOS.
    let socket = vendetta_terminal::canonical_socket(socket)?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    socket.hash(&mut hash);
    Ok(dir.join(format!("{:016x}.{extension}", hash.finish())))
}
