//! The fleet's library (docs/skills-and-tools.md): a worker's pipes to the
//! `library` plugin, on the computer that holds its grant. The coordinator
//! joins each to one it opens to that computer, after one line it writes
//! itself, `{"from": WORKER}`, the worker as the registry names it. Only bytes
//! pass: what the two say to each other is theirs. `provide` is any process of
//! a worker's account, so it serves the manifest and files only; `library` is
//! opened by a worker's own control method after the owner decided there.
use super::{link::Link, serve::Coordinator, who_runs::LIBRARY};
use anyhow::{Context, Result};
use serde_json::json;
use std::{io::Write, os::unix::net::UnixStream, sync::Arc};

/// What a worker's pipe names: `tools:coordinator`, with `provide` or
/// `library`.
pub const COORDINATOR: &str = "coordinator";

fn served(socket: &str) -> bool {
    matches!(socket, "provide" | "library")
}

/// Worker `id`'s pipe `s` on `link`, asking for `provider`'s `socket`.
pub fn pipe(
    coordinator: &Coordinator,
    id: &str,
    link: &Arc<Link>,
    s: u32,
    provider: &str,
    socket: &str,
) {
    let Some((_, from, _)) = coordinator
        .router
        .all()
        .into_iter()
        .find(|(worker, _, _)| worker == id)
    else {
        return link.refuse_pipe(s, "Not linked");
    };
    if provider != COORDINATOR {
        return link.refuse_pipe(s, "Only the fleet has a library");
    }
    if !served(socket) {
        return link.refuse_pipe(s, "No such socket");
    }
    let Some((_, holder)) = super::proxies::holder(coordinator, LIBRARY) else {
        return link.refuse_pipe(s, "No computer serves the library now");
    };
    match open(&holder, socket, &from) {
        Ok(near) => link.join_stream(s, near),
        Err(error) => link.refuse_pipe(s, &format!("{error:#}")),
    }
}

/// A stream whose other end is a pipe to the holder's `socket`, the line
/// naming `from` already in it, before anything the asker sends.
fn open(holder: &Link, socket: &str, from: &str) -> Result<UnixStream> {
    let (mut near, far) = UnixStream::pair()?;
    let mut line = json!({ "from": from }).to_string().into_bytes();
    line.push(b'\n');
    near.write_all(&line).context("Naming the asker")?;
    holder
        .try_open_pipe(LIBRARY, socket, far)
        .map_err(|(_, error)| error)?;
    Ok(near)
}
