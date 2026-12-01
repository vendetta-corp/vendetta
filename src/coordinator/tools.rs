//! Gateways chained across the fleet (plugins/tools/AGENTS.md): a worker's
//! tools plugin reaches another worker's gateway, or the coordinator's own
//! (`coordinator.toml`'s `[plugins.tools]`), through a pipe it opens on its
//! link naming `tools:PROVIDER`. The coordinator joins it to a pipe it
//! opens on the provider's link (`tools`, `provide`), or to its own tools
//! plugin's socket, after one line it writes itself, `{"from": CONSUMER}`,
//! the consumer as the registry names it. Only bytes pass: what the tools
//! plugins say to each other is theirs. Any enrolled worker may reach any
//! other's; what reaches a target is decided on the consumer's side.
use super::{link::Link, serve::Coordinator};
use serde_json::json;
use std::{io::Write, os::unix::net::UnixStream, path::PathBuf, sync::Arc};

/// The coordinator's own gateway, as workers name it.
pub const COORDINATOR: &str = "coordinator";
/// What a worker's pipe names on the provider's side.
pub const TARGET: &str = "tools";
pub const SOCKET: &str = "provide";

/// The coordinator's tools plugin's socket for the fleet.
fn own_socket() -> PathBuf {
    super::plugins::state_home().join("vendetta/tools/provide.sock")
}

fn header(from: &str) -> Vec<u8> {
    let mut line = json!({ "from": from }).to_string().into_bytes();
    line.push(b'\n');
    line
}

/// Worker `id`'s pipe `s` on `link`, asking for `provider`'s gateway.
pub fn pipe(
    coordinator: &Coordinator,
    id: &str,
    link: &Arc<Link>,
    s: u32,
    provider: &str,
    socket: &str,
) {
    let linked = coordinator.router.all();
    let Some(from) = linked
        .iter()
        .find(|(worker, _, _)| worker == id)
        .map(|(_, name, _)| name.clone())
    else {
        return link.refuse_pipe(s, "Not linked");
    };
    if socket != SOCKET {
        return link.refuse_pipe(s, "No such socket");
    }
    if provider == COORDINATOR {
        return link.join_pipe_with(s, own_socket(), header(&from));
    }
    let Some((_, _, theirs)) = linked.iter().find(|(_, name, _)| name == provider) else {
        return link.refuse_pipe(s, &format!("{provider} is not linked"));
    };
    let Ok((mut near, far)) = UnixStream::pair() else {
        return link.refuse_pipe(s, "Could not connect");
    };
    // Written into the near end, it is the first line the provider reads.
    if near.write_all(&header(&from)).is_err() {
        return link.refuse_pipe(s, "Could not connect");
    }
    if let Err(error) = theirs.open_pipe(TARGET, SOCKET, far) {
        return link.refuse_pipe(s, &format!("{provider}: {error:#}"));
    }
    link.join_stream(s, near);
}
