//! The coordinator's plugins on this worker (docs/dev/coordinator.md,
//! "Relay"): the coordinator's `app` and `ntfy` reach a worker through a
//! channel of the link whose hello names `relay:NAME`. The worker runs a
//! small helper (`vendetta coordinator relay`) for it, trusts that process
//! as the supervised plugin `coordinator-NAME` with the shipped plugin's
//! manifest, and pipes the channel to it. The helper connects to this
//! worker's control socket like any plugin: its calls carry the plugin's
//! rights, never the owner's, and it sees the fleet as the worker's own
//! plugins do. When either end closes, the helper ends and is no longer trusted.

use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::{Command, Stdio},
    thread,
};
use vendetta_plugins::Supervision;

/// The plugins a coordinator relays to a worker.
pub(crate) fn relayed(plugin: &str) -> Option<vendetta_plugins::Manifest> {
    vendetta_plugins::shipped_manifest(plugin)
        .filter(|manifest| manifest.serves_apps || manifest.delivers_alerts)
}

/// What a relayed plugin is named on this worker, apart from its own of that name.
pub(crate) fn name(plugin: &str) -> String {
    format!("coordinator-{plugin}")
}

/// Serves channel `stream` for the coordinator's plugin `plugin`, its hello
/// already answered; `reader` may hold frames read past it.
pub(crate) fn serve(
    stream: UnixStream,
    mut reader: BufReader<UnixStream>,
    plugin: &str,
    supervision: &Supervision,
) -> Result<()> {
    let Some(manifest) = relayed(plugin) else {
        bail!("The coordinator relays the app and ntfy plugins only, not {plugin}");
    };
    let socket = vendetta_protocol::socket_path()?;
    let program = vendetta_plugins::sibling("vendetta")?;
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read -r _ && exec \"$0\" \"$@\""])
        .arg(&program)
        .args(["coordinator", "relay"])
        .env(vendetta_protocol::SOCKET_ENV, &socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("Start the coordinator's plugin relay")?;
    let pid = child.id();
    let start = vendetta_protocol::process::process_start(pid);
    let name = name(plugin);
    let (mut stdin, mut stdout) = (
        child.stdin.take().context("No relay stdin")?,
        child.stdout.take().context("No relay stdout")?,
    );
    let released = (|| -> Result<()> {
        ensure!(!start.is_empty(), "The relay exited before it was trusted");
        // Trusted before it can call: the same barrier the supervisor uses.
        supervision.trust(&name, manifest, pid, start.clone());
        stdin.write_all(b"\n")?;
        Ok(())
    })();
    if let Err(error) = released {
        supervision.revoke(pid, &start);
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let mut back = stream.try_clone()?;
    let out = thread::Builder::new()
        .name("coordinator relay out".into())
        .spawn(move || {
            let _ = std::io::copy(&mut stdout, &mut back);
            let _ = back.shutdown(std::net::Shutdown::Both);
        })?;
    // What the read of the hello took past it goes first.
    let buffered = reader.buffer().to_vec();
    reader.consume(buffered.len());
    let _ = stdin
        .write_all(&buffered)
        .and_then(|()| std::io::copy(reader.get_mut(), &mut stdin).map(drop));
    drop(stdin);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = child.kill();
    let _ = child.wait();
    let _ = out.join();
    supervision.revoke(pid, &start);
    supervision.forget_health(&name);
    Ok(())
}

/// `vendetta coordinator relay`: this worker's end of a relayed plugin,
/// stdin to the control socket and the socket's answers to stdout.
pub(crate) fn helper() -> Result<()> {
    let path = std::env::var_os(vendetta_protocol::SOCKET_ENV)
        .context("The relay runs only under its worker")?;
    let socket = UnixStream::connect(&path)
        .with_context(|| format!("Connect to {}", std::path::Path::new(&path).display()))?;
    let mut to_socket = socket.try_clone()?;
    thread::Builder::new()
        .name("relay in".into())
        .spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to_socket);
            // The channel ended: so does the relay.
            std::process::exit(0);
        })?;
    let mut from_socket = socket;
    let mut stdout = std::io::stdout().lock();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = from_socket.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        stdout.write_all(&buffer[..read])?;
        stdout.flush()?;
    }
}
