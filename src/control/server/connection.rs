//! Control socket listener, accept loop, parking (`park::Connection`),
//! framing, `hello` handshake, and coordinator secret relay.

use super::auth::Peer;
use super::hub::Hub;
use super::reading;
use super::session::Session;

use anyhow::{Context, Result, bail};
use std::{
    collections::HashMap,
    io::{BufReader, ErrorKind},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use vendetta_base::conduit::{Conduit, Outgoing, Reply, respond};
use vendetta_base::park::{self, Frames};
use vendetta_base::peer::while_connected;
use vendetta_plugins::Supervision;
use vendetta_protocol::{Frame, Hello, PROTOCOL, Welcome};
pub(super) fn current_uid() -> u32 {
    vendetta_protocol_rt::process::uid()
}

/// The connected peer's pid and uid, as recorded by the kernel.
pub(super) fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    vendetta_protocol_rt::process::peer(stream)
        .context("Control socket peer credentials are unavailable")
}

pub(super) type Connections = Arc<Mutex<HashMap<u64, UnixStream>>>;

/// How long a connection's thread waits for the rest of a frame its client
/// began, before it ends the connection.
pub(super) const STALLED: Duration = Duration::from_secs(30);

/// Threads kept for connections however idle.
pub(super) const POOL_WARM: usize = 2;
/// Threads started at once for connections ready together; past them, one
/// more starts each [`POOL_GROW_AFTER`] while a connection waits. A burst of quick answers, such as 100 clients hanging up
/// together, started 77 threads (kept in glibc's stack cache) without it.
pub(super) const POOL_QUICK: usize = 8;
pub(super) const POOL_GROW_AFTER: Duration = Duration::from_millis(2);
/// How long a connection's thread no connection needs waits before it ends.
pub(super) const POOL_KEEP: Duration = Duration::from_secs(10);

/// Accepts this account's connections and parks each until its first
/// request; at the stop, ends them with the poller and the pool.
pub(super) fn accept_loop(
    listener: &UnixListener,
    context: &Arc<Shared>,
    park: &Arc<park::Park<Connection>>,
    poller: JoinHandle<()>,
    pool: &park::Pool,
) {
    for (key, stream) in (0u64..).zip(listener.incoming()) {
        if context.stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(stream) = stream else { continue };
        let Some((pid, _)) = peer(&stream).ok().filter(|(_, uid)| *uid == current_uid()) else {
            continue;
        };
        let Ok(handle) = stream.try_clone() else {
            continue;
        };
        let peer = Peer {
            pid,
            start: vendetta_protocol_rt::process::process_start(pid),
            relayed: None,
            supervision: context.supervision.clone(),
            #[cfg(test)]
            reporter: false,
        };
        context.connections.lock().unwrap().insert(key, handle);
        match Connection::new(stream, context, peer, false, Some(key), Label::Client(pid)) {
            Ok(connection) => park.add(connection),
            Err(_) => {
                if let Some(stream) = context.connections.lock().unwrap().remove(&key) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
        }
    }
    for (_, stream) in context.connections.lock().unwrap().drain() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    park.close();
    let _ = poller.join();
    end_connections(pool);
    context.outgoing.stop();
}

/// Waits for each connection's thread to end, but for one answering a read:
/// that is left to end on its own (a stop once waited 10 s on an overview).
pub(super) fn end_connections(pool: &park::Pool) {
    pool.end(reading);
}

pub(super) type Writer = Arc<Conduit>;

/// What every connection's answers reach: the worker's hub and tmux
/// server, its supervision, and its stop.
pub(super) struct Shared {
    pub(super) tmux_socket: PathBuf,
    pub(super) hub: Arc<Mutex<Hub>>,
    pub(super) supervision: Supervision,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) outgoing: Arc<Outgoing>,
    /// Accepted connections' streams, by key, which a stop shuts.
    pub(super) connections: Connections,
}

/// Whose connection it is, for its log line when the worker ends it.
pub(super) enum Label {
    Client(u32),
    Coordinator,
    #[cfg(test)]
    Reporter,
}

/// One connection, parked between its requests ([`park`]).
pub(super) struct Connection {
    reader: BufReader<Frames>,
    writer: Writer,
    context: Arc<Shared>,
    stage: Stage,
    /// Its key in [`Shared::connections`]: an accepted connection's.
    key: Option<u64>,
    label: Label,
    /// Why it ended, once it did.
    ended: Result<()>,
}

enum Stage {
    /// Waiting for its hello. `forget`: a relayed plugin's name, whose
    /// health goes with the connection.
    Hello {
        peer: Box<Peer>,
        coordinator: bool,
        forget: Option<String>,
    },
    /// A coordinator's plugin relayed for its `secret_config`, `secret_confirmed`
    /// and `secret_approvals_confirmed` calls alone.
    Secrets {
        name: String,
    },
    Serving(Box<Session>),
    Over,
}

impl Connection {
    pub(super) fn new(
        stream: UnixStream,
        context: &Arc<Shared>,
        peer: Peer,
        coordinator: bool,
        key: Option<u64>,
        label: Label,
    ) -> Result<Self> {
        // Read only once readable, a connection waits here only inside a
        // frame its client stopped sending; an answer, only on a client that
        // stopped reading ([`conduit::Conduit::answer`]). Either ends the
        // connection by its deadline, freeing its thread. Events never wait:
        // they are sent without blocking.
        let stalled = vendetta_protocol::deadline("CONTROL_STALLED", STALLED);
        Ok(Self {
            writer: Conduit::new(&stream, &context.outgoing)?,
            reader: BufReader::new(Frames {
                stream,
                stalled,
                deadline: Instant::now() + stalled,
            }),
            context: context.clone(),
            stage: Stage::Hello {
                peer: Box::new(peer),
                coordinator,
                forget: None,
            },
            key,
            label,
            ended: Ok(()),
        })
    }

    /// Reads and answers one frame; false once the connection is over.
    fn step(&mut self) -> Result<bool> {
        let frames = self.reader.get_mut();
        frames.deadline = Instant::now() + frames.stalled;
        let Some(frame) = vendetta_protocol::read_frame(&mut self.reader)? else {
            return Ok(false);
        };
        match &mut self.stage {
            Stage::Hello { .. } => self.hello(frame),
            Stage::Secrets { name } => {
                serve_coordinator_secrets(&self.writer, frame, name, &self.context.stop)?;
                Ok(true)
            }
            Stage::Serving(session) => {
                session.handle(frame, &self.writer, &self.context)?;
                Ok(true)
            }
            Stage::Over => Ok(false),
        }
    }

    fn hello(&mut self, frame: Frame) -> Result<bool> {
        let Stage::Hello {
            peer,
            coordinator,
            forget,
        } = std::mem::replace(&mut self.stage, Stage::Over)
        else {
            unreachable!("only a connection waiting for its hello says it");
        };
        let peer = *peer;
        let context = self.context.clone();
        let writer = &self.writer;
        let mut reply_buf = Reply::default();
        let Frame::Request { id, method, params } = frame else {
            bail!("Control connection must start with a request");
        };
        if method != "hello" {
            respond(
                writer,
                &mut reply_buf,
                id,
                Err(anyhow::anyhow!("hello must come first")),
            )?;
            return Ok(false);
        }
        // A coordinator's relay hello also carries the references its
        // `coordinator.toml` names (docs/protocol.md, "Coordinator").
        let mut params = params;
        let references = params
            .as_object_mut()
            .filter(|_| coordinator)
            .and_then(|fields| fields.remove("references"))
            .map(serde_json::from_value::<Vec<vendetta_protocol::secrets::ConfigReference>>)
            .transpose()
            .context("references is a list of config references")?;
        let linked_owner = params
            .as_object_mut()
            .filter(|_| coordinator)
            .and_then(|fields| fields.remove("owner_caller"))
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        // A coordinator's channel for its plugin's secret calls alone, beside
        // that plugin's live relayed connection, which it leaves alone.
        let secrets_only = params
            .as_object_mut()
            .filter(|_| coordinator)
            .and_then(|fields| fields.remove("secrets"))
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        // Its app's channel for whole calls, with that plugin's rights.
        let whole = params
            .as_object_mut()
            .filter(|_| coordinator)
            .and_then(|fields| fields.remove("whole"))
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let hello: Hello = serde_json::from_value(params)?;
        if hello.protocol != PROTOCOL {
            respond(
                writer,
                &mut reply_buf,
                id,
                Err(anyhow::anyhow!(
                    "Unsupported control protocol {}; this core speaks {PROTOCOL}",
                    hello.protocol
                )),
            )?;
            return Ok(false);
        }
        respond(
            writer,
            &mut reply_buf,
            id,
            Ok(serde_json::to_value(Welcome {
                protocol: PROTOCOL,
                tmux_socket: context.tmux_socket.clone(),
                build: vendetta_people::people::sharing::build_info(),
            })?),
        )?;
        // The coordinator's own plugin, relayed: its connection follows on this
        // channel, hello first, served here as `coordinator-NAME` with its rights.
        if coordinator && let Some(plugin) = hello.plugin.strip_prefix("relay:") {
            if let Some(references) = references {
                vendetta_people::secrets::worker().set_coordinator_references(references);
            }
            let name = crate::worker::relay::name(plugin);
            // Any other plugin of the coordinator's reads its `{ secret }` values here alone.
            let relayed = vendetta_base::link::wire::relayed(plugin).filter(|_| !secrets_only);
            let Some(manifest) = relayed else {
                self.stage = Stage::Secrets { name };
                return Ok(true);
            };
            let peer = Peer {
                pid: std::process::id(),
                start: String::new(),
                relayed: Some((name.clone(), manifest)),
                supervision: context.supervision.clone(),
                #[cfg(test)]
                reporter: false,
            };
            if whole {
                self.stage = Stage::Serving(Box::new(Session::new(
                    peer, false, false, false, true, None, &context,
                )?));
                return Ok(true);
            }
            self.stage = Stage::Hello {
                peer: Box::new(peer),
                coordinator: false,
                forget: Some(name),
            };
            return Ok(true);
        }
        let people = coordinator && hello.plugin == crate::worker::fleet_agents::WITH_PEOPLE;
        self.stage = Stage::Serving(Box::new(Session::new(
            peer,
            coordinator,
            linked_owner,
            people,
            false,
            forget,
            &context,
        )?));
        Ok(true)
    }

    /// Serves it on this thread until it ends, as a test does.
    #[cfg(test)]
    fn run_here(mut self) -> Result<()> {
        use park::Connection as _;
        while self.serve() {}
        let ended = std::mem::replace(&mut self.ended, Ok(()));
        self.end();
        ended
    }
}

/// How long a connection's thread waits for the next request before it
/// parks the connection.
const LINGER: Duration = Duration::from_millis(2);

/// Whether `fd` has something to read, or has closed, within `wait`.
fn readable_within(fd: std::os::fd::BorrowedFd<'_>, wait: Duration) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let Ok(timeout) = Timespec::try_from(wait) else {
        return false;
    };
    poll(&mut [PollFd::new(&fd, PollFlags::IN)], Some(&timeout)).is_ok_and(|ready| ready > 0)
}

impl park::Connection for Connection {
    fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.reader.get_ref().stream.as_fd()
    }

    fn serve(&mut self) -> bool {
        loop {
            match self.step() {
                // A client asking again at once is answered on this thread,
                // never parked between: back to back calls pay no hand-off.
                Ok(true)
                    if self.reader.buffer().is_empty() && !readable_within(self.fd(), LINGER) =>
                {
                    return true;
                }
                Ok(true) => {}
                Ok(false) => return false,
                Err(error) => {
                    self.ended = Err(error);
                    return false;
                }
            }
        }
    }

    fn idle(&mut self) {
        if let Stage::Serving(session) = &mut self.stage {
            session.control.release_idle();
        }
    }

    fn end(self) {
        let Self {
            writer,
            context,
            stage,
            key,
            label,
            ended,
            reader,
        } = self;
        writer.close();
        if let Stage::Serving(session) = stage {
            let forget = session.forget.clone();
            session.finish(&context.hub);
            if let Some(name) = forget {
                context.supervision.forget_health(&name);
            }
        }
        // A connection the worker ends on purpose says why in its log; a
        // client that hung up is no news.
        if let Err(error) = ended {
            match label {
                Label::Client(pid)
                    if !error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                        matches!(
                            error.kind(),
                            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
                        )
                    }) =>
                {
                    eprintln!("Control: closed the connection of pid {pid}: {error:#}");
                }
                Label::Coordinator => eprintln!("Coordinator: a channel it opened: {error:#}"),
                _ => {}
            }
        }
        // Close every clone so the peer sees the end of the stream.
        if let Some(key) = key {
            context.connections.lock().unwrap().remove(&key);
        }
        let _ = reader.get_ref().stream.shutdown(std::net::Shutdown::Both);
    }
}

/// A coordinator's plugin other than its app and ntfy, relayed for its
/// `secret_config`, `secret_confirmed` and `secret_approvals_confirmed` calls
/// alone, as `coordinator-NAME` with no role.
fn serve_coordinator_secrets(
    writer: &Writer,
    frame: Frame,
    name: &str,
    stop: &AtomicBool,
) -> Result<()> {
    let Frame::Request { id, method, params } = frame else {
        return Ok(());
    };
    let result = match method.as_str() {
        "hello" => Ok(serde_json::to_value(Welcome {
            protocol: PROTOCOL,
            tmux_socket: Default::default(),
            build: vendetta_people::people::sharing::build_info(),
        })?),
        // Its config's references, and whether the owner confirmed one it
        // reads on the coordinator (`local://`), or its plugins' cards.
        vendetta_protocol::secrets::SECRET_CONFIG
        | vendetta_protocol::secrets::SECRET_CONFIRMED
        | vendetta_protocol::secrets::SECRET_APPROVALS_CONFIRMED => {
            let peer = writer.peer()?;
            let who = vendetta_secrets::Who::Plugin {
                name: name.to_owned(),
                approves: false,
                apps: false,
            };
            while_connected(&peer, stop, |stop| {
                vendetta_secrets::methods::serve(
                    vendetta_people::secrets::worker(),
                    &method,
                    params,
                    Ok(who),
                    stop,
                )
            })
        }
        _ => Err(anyhow::anyhow!(
            "{method} is not served to the coordinator's {name}"
        )),
    };
    respond(writer, &mut Reply::default(), id, result)
}

/// Serves `stream` on this thread until it ends, as a test does: as the
/// coordinator's link when `coordinator`.
#[cfg(test)]
pub(super) fn serve_as(
    stream: UnixStream,
    tmux_socket: &std::path::Path,
    hub: &Arc<Mutex<Hub>>,
    peer_pid: u32,
    supervision: &Supervision,
    stop: &Arc<AtomicBool>,
    coordinator: bool,
) -> Result<()> {
    let outgoing = Arc::new(Outgoing::default());
    let _writer = outgoing.start("control-subscriber")?;
    let context = Arc::new(Shared {
        tmux_socket: tmux_socket.to_path_buf(),
        hub: hub.clone(),
        supervision: supervision.clone(),
        stop: stop.clone(),
        outgoing: outgoing.clone(),
        connections: Connections::default(),
    });
    let peer = Peer {
        pid: peer_pid,
        start: vendetta_protocol_rt::process::process_start(peer_pid),
        relayed: None,
        supervision: supervision.clone(),
        reporter: false,
    };
    let served = Connection::new(
        stream,
        &context,
        peer,
        coordinator,
        None,
        Label::Coordinator,
    )?
    .run_here();
    outgoing.stop();
    served
}
