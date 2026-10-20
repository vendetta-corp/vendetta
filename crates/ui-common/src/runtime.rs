use crate::{process::server_identity, tmux::Tmux};
use anyhow::Result;
use std::{
    fs,
    hash::{Hash, Hasher},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

/// A private per-server-lifetime file under the runtime directory, shared by
/// the chooser, the HUD, and the tab labels.
pub fn runtime_file(tmux: &Tmux, extension: &str) -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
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
    let server = server_identity(
        tmux.call(&["display-message", "-p", "#{socket_path},#{pid}"])?
            .trim(),
    );
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    server.hash(&mut hash);
    Ok(dir.join(format!("{:016x}.{extension}", hash.finish())))
}
