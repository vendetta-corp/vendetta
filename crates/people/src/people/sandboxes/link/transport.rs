//! Spawning sandbox reporters, reading their wire stream, and refreshing snapshots.

use super::conn::{Carrier, Conn, OPS, Reading, Reply, ToolsPush};
use super::host_calls::{serve_host_call, take_held};
use super::{Dirty, Known, Link, Links, REFRESH, REFRESH_GAP, SHELLS, SOCKETS};
use crate::people::sandboxes::provisioner::{self, Runtime};
use crate::people::sandboxes::report::{Down, FromSandbox, LINK_PROTOCOL, Up};
use crate::people::sandboxes::{engine, shells, sockets};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::BufReader,
    process::Stdio,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_link::{EVENTS, Pipes, Side, Writer, read_line};
use vendetta_protocol::{Event, Frame, SandboxState, Topic};
use vendetta_protocol_rt::child::LastingChild;

/// The reporter, through the runtime's Engine API socket when it serves
/// one (no CLI process per sandbox), else its `exec_command`.
pub(super) fn spawn(runtime: &Runtime, container: &str) -> Result<(Arc<Conn>, Reading)> {
    #[cfg(feature = "test-hooks")]
    if let Some(stream) = runtime.reporter_stream(container) {
        let stream = stream?;
        let (reading, writing) = (stream.try_clone()?, stream.try_clone()?);
        return Ok(open(Carrier::Stream(stream), writing, Box::new(reading)));
    }
    if let Some(socket) = runtime.engine_socket() {
        match engine::exec(
            &socket,
            container,
            &[provisioner::VENDETTA, "sandbox-report"],
        ) {
            Ok(stream) => {
                let reading = engine::Output::new(stream.try_clone()?);
                let writing = stream.try_clone()?;
                return Ok(open(Carrier::Stream(stream), writing, Box::new(reading)));
            }
            Err(error) => eprintln!(
                "Sandbox {container}: the runtime's socket did not run the reporter, so its CLI does: {error:#}"
            ),
        }
    }
    spawn_command(runtime.reporter_command(container)?)
}

pub(super) fn spawn_command(mut command: std::process::Command) -> Result<(Arc<Conn>, Reading)> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // It ends as its input closes, which this process's end does: killed, the runtime's
    // client could not pass that on to the reporter inside.
    let mut child = LastingChild::spawn(&mut command).context("Starting the sandbox's reporter")?;
    let stdin = child.stdin.take().context("No reporter stdin")?;
    let stdout = child.stdout.take().context("No reporter stdout")?;
    Ok(open(Carrier::Process(child), stdin, Box::new(stdout)))
}

pub(super) fn open(
    carrier: Carrier,
    stdin: impl std::io::Write + Send + 'static,
    reading: Reading,
) -> (Arc<Conn>, Reading) {
    let conn = Arc::new_cyclic(|conn: &Weak<Conn>| {
        let writer = {
            let conn = conn.clone();
            Writer::spawn(stdin, move || {
                if let Some(conn) = conn.upgrade() {
                    conn.close();
                }
            })
        };
        let pipes = {
            let conn = conn.clone();
            Pipes::new(
                Side::Dialer,
                Box::new(move |pipe| {
                    conn.upgrade()
                        .is_some_and(|conn| conn.write(&Down::Pipe(pipe)).is_ok())
                }),
            )
        };
        Conn::new_fields(carrier, writer, pipes)
    });
    (conn, reading)
}

/// Reads one reporter until it ends.
pub(super) fn read(link: Arc<Link>, links: Arc<Links>, conn: Arc<Conn>, stdout: Reading) {
    let name = link.sandbox.name.clone();
    let mut reader = BufReader::new(stdout);
    let mismatched = AtomicBool::new(false);
    let result = (|| -> Result<()> {
        let first = read_line(&mut reader)?.context("The reporter ended before saying hello")?;
        conn.writer.heard();
        // Before the rest, which another protocol's hello may lack or add to.
        if let Some(protocol) = spoken(&first).filter(|spoken| *spoken != u64::from(LINK_PROTOCOL))
        {
            mismatched.store(true, Ordering::Release);
            bail!("{}", mismatch(&name, Some(protocol)));
        }
        let Up::Other(FromSandbox::Hello(hello)) =
            Up::parse(&first).context("Invalid reporter hello")?
        else {
            bail!("The reporter did not say hello first");
        };
        ensure!(hello.sandbox == name, "The reporter names another sandbox");
        *link.copied.lock().unwrap() = Some(hello.copied.clone());
        *conn.hello.lock().unwrap() = Some(hello);
        // Its proxy sockets, before anything it is asked can need them, then
        // as they come and go. An attached sandbox has its host's: none here.
        let folders = if link.sandbox.attached {
            sockets::Folders {
                claude: None,
                tools: None,
                git: None,
                providers: None,
            }
        } else {
            sockets::Folders {
                claude: link.sandbox.claude_dir.clone(),
                tools: link.sandbox.claude_dir.as_ref().map(|dir| dir.join("mcp")),
                git: link.sandbox.git_dir.clone(),
                providers: Some(link.sandbox.directory.join("providers")),
            }
        };
        conn.serve(&folders);
        {
            let (conn, link) = (conn.clone(), link.clone());
            vendetta_instance::Builder::new()
                .name("link sockets".into())
                .spawn(move || {
                    let mut tools = ToolsPush::default();
                    // A link that was cut may have left shells: asked at once.
                    let mut shells = Instant::now();
                    while !conn.closed.load(Ordering::Acquire) {
                        thread::sleep(vendetta_protocol::timer("LINK_SOCKETS", SOCKETS));
                        conn.serve(&folders);
                        tools.push(&link);
                        if Instant::now() >= shells {
                            shells::reap(&link);
                            shells =
                                Instant::now() + vendetta_protocol::timer("LINK_SHELLS", SHELLS);
                        }
                    }
                })
                .context("Start the link's socket thread")?;
        }
        // The event channel, then every topic a sandbox has.
        let events = {
            let conn = conn.clone();
            vendetta_instance::spawn(move || -> Result<()> {
                conn.open(EVENTS)?;
                conn.request(
                    EVENTS,
                    "subscribe",
                    json!({"topics": [Topic::Agents, Topic::Transcripts, Topic::History,
                        Topic::Prompts, Topic::Alerts, Topic::Teams, Topic::Canvas, Topic::HostCalls,
                        Topic::Activity, Topic::Notes]}),
                    Duration::from_secs(10),
                )?;
                Ok(())
            })
        };
        {
            let (link, links, conn) = (link.clone(), links.clone(), conn.clone());
            vendetta_instance::spawn(move || refresh_loop(&link, &links, &conn));
        }
        let mut events = Some(events);
        while let Some(line) = read_line(&mut reader)? {
            conn.writer.heard();
            match Up::parse(&line).context("Invalid link line")? {
                Up::Other(FromSandbox::Hello(_)) => bail!("The reporter said hello twice"),
                Up::Frame { c, frame } => {
                    match serde_json::from_str::<Frame>(frame.get()).context("Invalid link line")? {
                        Frame::Response { id, result, error } => {
                            if let Some(waiter) = conn.pending.lock().unwrap().remove(&(c, id)) {
                                let reply = match (result, error) {
                                    (_, Some(error)) => Reply::Refused(error),
                                    (Some(result), None) => Reply::Done(result),
                                    (None, None) => Reply::Done(Value::Null),
                                };
                                let _ = waiter.try_send(reply);
                            }
                        }
                        // A plugin command of one of its agents: the host's plugin answers.
                        Frame::Event {
                            event: Event::HostCall { call },
                            ..
                        } if c == EVENTS => {
                            let (link, links) = (link.clone(), links.clone());
                            let _ = vendetta_instance::Builder::new()
                                .name("host-call".into())
                                .spawn(move || serve_host_call(&link, &links, call));
                        }
                        // Events were dropped, perhaps a host call's: the held ones are taken.
                        Frame::Event {
                            event: Event::Resync,
                            ..
                        } if c == EVENTS => {
                            link.sandbox_event(Event::Resync);
                            take_held(&link, &links);
                        }
                        Frame::Event { event, .. } if c == EVENTS => link.sandbox_event(event),
                        _ => {}
                    }
                }
                Up::Closed { c, error } => {
                    conn.fail_channel(c, error.as_deref().unwrap_or("Channel closed"));
                    conn.closed_channel(c);
                    if c == EVENTS {
                        bail!("The sandbox's event channel closed");
                    }
                }
                // The host serves no channels of a sandbox's.
                Up::Open { c } => {
                    let _ = conn.write(&Down::Closed {
                        c,
                        error: Some("The host serves no channels".into()),
                    });
                }
                Up::Close { .. } => {}
                // A reporter numbering its pipes in the host's range speaks the
                // wire before crates/link, whatever protocol it said.
                Up::Other(FromSandbox::Connect { s, .. }) if Side::Dialer.owns(s) => {
                    mismatched.store(true, Ordering::Release);
                    bail!("{}", mismatch(&name, None));
                }
                Up::Other(FromSandbox::Connect { s, socket }) => conn.connect(s, &socket),
                Up::Pipe(pipe) => conn.pipes.receive(pipe),
                Up::Other(FromSandbox::Result { id, ok, error }) => {
                    if let Some(waiter) = conn.pending.lock().unwrap().remove(&(OPS, id)) {
                        let _ = waiter.try_send(match error {
                            Some(error) => Reply::Refused(error),
                            None => Reply::Done(ok.unwrap_or(Value::Null)),
                        });
                    }
                }
            }
            if let Some(handle) = events.take_if(|handle| handle.is_finished()) {
                if let Ok(Err(error)) = handle.join() {
                    bail!("Subscribing to the sandbox's events: {error:#}");
                }
                // Subscribed: the link works, so the next failure relinks soon again.
                link.retry.lock().unwrap().reset();
                // The calls held while no link heard them, as across a relink;
                // any later one is announced.
                take_held(&link, &links);
            }
        }
        Ok(())
    })();
    conn.close();
    conn.carrier.lock().unwrap().reap();
    if mismatched.load(Ordering::Acquire) {
        // Nothing changes until its image does: tried again only now and then.
        link.retry.lock().unwrap().hold();
    } else {
        link.backoff();
    }
    if let Err(error) = &result {
        eprintln!("Sandbox {name}: link ended: {error:#}");
    }
    // The supervisor decides whether the container still runs.
    link.set(
        &links,
        Known {
            state: Some(SandboxState::Unreachable),
            error: Some(
                result
                    .err()
                    .map(|error| format!("{error:#}"))
                    .unwrap_or_else(|| "The link ended".into()),
            ),
            image: link.known().image,
        },
    );
}

/// The link protocol a reporter's hello names, whatever else it holds.
fn spoken(hello: &[u8]) -> Option<u64> {
    serde_json::from_slice::<Value>(hello).ok()?["hello"]["protocol"].as_u64()
}

/// Why a reporter that `speaks` another link protocol, or none that has a
/// number, is refused, and what brings both ends onto one.
fn mismatch(name: &str, speaks: Option<u64>) -> String {
    if let Some(protocol) = speaks.filter(|speaks| *speaks > u64::from(LINK_PROTOCOL)) {
        return format!(
            "protocol mismatch: sandbox {name} runs a newer Vendetta image (link protocol \
             {protocol}, this worker {LINK_PROTOCOL}); restart the worker (vendetta notify stop, \
             then vendetta notify start), once Vendetta here is as new"
        );
    }
    let speaks = speaks.map_or("an older link".into(), |it| format!("link protocol {it}"));
    format!(
        "protocol mismatch: sandbox {name} runs an older Vendetta image ({speaks}, this Vendetta \
         link protocol {LINK_PROTOCOL}); run vendetta sandbox update-all, or refresh the image \
         (vendetta sandbox image refresh) and recreate it"
    )
}

/// Keeps a linked sandbox's snapshot current: what its events said changed,
/// and everything every few seconds, at most once per [`REFRESH_GAP`].
fn refresh_loop(link: &Link, links: &Links, conn: &Arc<Conn>) {
    let gap = vendetta_protocol::scaled(REFRESH_GAP);
    let mut last = Instant::now() - gap;
    let mut last_full = Instant::now();
    let mut tried = false;
    while !conn.closed.load(Ordering::Acquire) {
        let dirty = {
            let (lock, signal) = &link.dirty;
            let mut dirty = lock.lock().unwrap();
            let idle = !dirty.any();
            // A new link reads everything at once, whatever was said before;
            // a failed first read is tried again only every REFRESH.
            if idle && tried {
                dirty = signal
                    .wait_timeout(dirty, vendetta_protocol::timer("LINK_REFRESH", REFRESH))
                    .unwrap()
                    .0;
            }
            let mut taken = std::mem::take(&mut *dirty);
            let said = taken.any();
            // Nothing said it changed, or events never leave it quiet long
            // enough: reread all now and then anyway.
            let due = vendetta_protocol::timer("LINK_REFRESH", REFRESH);
            if !said || last_full.elapsed() >= due {
                let transcripts = std::mem::take(&mut taken.transcripts);
                taken = Dirty::all();
                taken.transcripts = transcripts;
                last_full = Instant::now();
            }
            taken
        };
        thread::sleep(gap.saturating_sub(last.elapsed()));
        last = Instant::now();
        if conn.closed.load(Ordering::Acquire) {
            break;
        }
        tried = true;
        let first = !conn.fresh.load(Ordering::Acquire);
        if first && !link.read_baselines() {
            // Read later, they would count what happens until then as old.
            continue;
        }
        let dirty = if first { Dirty::all() } else { dirty };
        let took = link.refresh(links, dirty);
        link.sync_team_updates();
        if took && first {
            // Its agents are this link's now: it runs.
            conn.fresh.store(true, Ordering::Release);
            link.set(
                links,
                Known {
                    state: Some(SandboxState::Running),
                    error: None,
                    image: link.known().image,
                },
            );
        }
    }
}
