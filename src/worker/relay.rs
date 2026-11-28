//! The coordinator's plugins on this worker (docs/dev/coordinator-apps.md,
//! "Relay"): the coordinator's `app` and `ntfy` reach a worker through a
//! channel of the link whose hello names `relay:NAME`. The worker runs a
//! small helper (`vendetta coordinator relay`) for it, trusts that process
//! as the supervised plugin `coordinator-NAME` with the shipped plugin's
//! manifest, tells it to go, and pipes the channel to it. The helper connects to this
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
    let mut child = Command::new(&program)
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
        // Trusted before it can call: it connects only once it reads this line.
        supervision.trust(&name, manifest, pid, start.clone());
        stdin.write_all(b"go\n")?;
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
            let _ = pump(&mut stdout, &mut back);
            let _ = back.shutdown(std::net::Shutdown::Both);
        })?;
    // What the read of the hello took past it goes first.
    let buffered = reader.buffer().to_vec();
    reader.consume(buffered.len());
    let _ = stdin
        .write_all(&buffered)
        .and_then(|()| pump(reader.get_mut(), &mut stdin));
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
    // Its worker trusts this process first, then says go.
    let stdin = std::io::stdin();
    let mut go = String::new();
    stdin.lock().read_line(&mut go)?;
    ensure!(go == "go\n", "The relay was not released");
    let socket = UnixStream::connect(&path)
        .with_context(|| format!("Connect to {}", std::path::Path::new(&path).display()))?;
    let mut to_socket = socket.try_clone()?;
    thread::Builder::new()
        .name("relay in".into())
        .spawn(move || {
            // The same stdin, whose buffer may hold frames read past the line.
            let _ = pump(&mut std::io::stdin().lock(), &mut to_socket);
            // The channel ended: so does the relay.
            std::process::exit(0);
        })?;
    let mut from_socket = socket;
    Ok(pump(&mut from_socket, &mut std::io::stdout().lock())?)
}

/// Copies `from` to `to` until `from` ends, each read written and flushed
/// at once. Never `io::copy`: between a pipe and a socket it splices, which
/// can hold a frame back until more follow, and a relayed call waits on
/// every frame.
fn pump(from: &mut impl Read, to: &mut impl Write) -> std::io::Result<()> {
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        to.write_all(&buffer[..read])?;
        to.flush()?;
    }
}
