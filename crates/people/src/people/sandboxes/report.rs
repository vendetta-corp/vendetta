//! `vendetta sandbox-report`: inside a sandbox, the link's far end. The host
//! worker runs it with `RUNTIME exec -i`; it carries several connections to
//! the sandbox's control socket over stdio as JSON lines, and runs a few tmux
//! operations of its own. It reads stdin and exits on EOF, so a host link that
//! dies ends it.
//!
//! The lines are `vendetta_link`'s, the host its dialer: the host opens
//! channels (`open`, `frame`, `close`), the reporter answers on them (`frame`,
//! `closed`), and either sends `{"pipe":PIPE}`, one connection's bytes. FRAME
//! is the control protocol's, unchanged. The sandbox link's own lines, host
//! to reporter: `{"op":{"id":1,"op":{"focus":{"pane":"%3"}}}}`,
//! `{"serve":{"sockets":["claude/claude.sock","git/git.sock"]}}`. Reporter to
//! host: `{"hello":{…}}` first, `{"result":{"id":1,"ok":…}}` or
//! `{"result":{"id":1,"error":"…"}}`, `{"connect":{"s":S,"socket":"git/git.sock"}}`.

use super::{ATTACH_ENV, INSIDE_ENV, TMUX_NAME, sockets::Served};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_link::{Channels, Line, Pipes, Side, read_line};

/// The link's own protocol version; the host refuses a reporter that speaks
/// another. 3: pipes numbered in each end's own range (`vendetta_link::Side`).
/// 4: the hello names its `sandbox`.
pub const LINK_PROTOCOL: u32 = 4;

/// A line host to reporter.
pub type Down = Line<ToSandbox>;
/// A line reporter to host.
pub type Up = Line<FromSandbox>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ToSandbox {
    Op {
        id: u64,
        op: Op,
    },
    /// The proxy sockets to serve inside the sandbox, all of them (`sockets.rs`).
    Serve {
        sockets: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Select the pane's window and the pane, zoomed when it shares its window.
    Focus { pane: String },
    /// Detach tagged tmux clients whose tag is not kept.
    Reap { keep: Vec<String> },
    /// Make sure the project's session exists, for an attach pane to show.
    Attach { session: String },
    /// A sign of life; the host closes a link that stops answering.
    Ping,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
    pub sandbox: String,
    pub providers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum FromSandbox {
    Hello(Hello),
    Result {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A process inside connected to served socket `socket`: pipe `s`.
    Connect {
        s: u32,
        socket: String,
    },
}

type Out = Arc<Mutex<Box<dyn Write + Send>>>;

/// How a reporter reaches its worker: its control socket's path, or, for
/// a test's reporter in the worker's process, a connection that worker
/// serves as its reporter's.
pub type Connect = Box<dyn Fn() -> std::io::Result<UnixStream> + Send + Sync>;

fn send(out: &Out, line: &[u8]) {
    let mut out = out.lock().unwrap();
    // A host that went away ends this process through stdin's EOF.
    let _ = out.write_all(line);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn send_up(out: &Out, up: &Up) {
    if let Ok(line) = up.to_vec() {
        send(out, &line);
    }
}

/// Whether `pid`, a peer of this sandbox's control socket, is a reporter the
/// host exec'd: this worker runs in a sandbox, and the peer runs
/// `/usr/local/bin/vendetta sandbox-report` with a parent from outside: 0,
/// which only a process entering the container has (PID 1 aside), or in a VM
/// root's guest agent, which runs only what the host sends with its token. It
/// is no boundary: whatever runs in a sandbox can act as its worker (see
/// docs/sandboxes.md); the host trusts nothing a sandbox says.
pub fn is_reporter(pid: u32) -> bool {
    if vendetta_instance::var_os(INSIDE_ENV).is_none() || pid <= 1 {
        return false;
    }
    let info = vendetta_protocol_rt::process::info(pid);
    info.is_some_and(|(parent, name)| {
        name == "vendetta"
            && runs(pid, super::provisioner::VENDETTA, "sandbox-report")
            && (parent == 0 || is_guest_agent(parent))
    })
}

/// A VM's guest agent, as `vendetta-guest.service` runs it.
const GUEST_AGENT: &str = "/usr/local/sbin/vendetta-guest";

fn is_guest_agent(pid: u32) -> bool {
    use vendetta_protocol_rt::process;
    process::owner(pid) == Some(0)
        && process::info(pid).is_some_and(|(_, name)| name == "vendetta-guest")
        && runs(pid, GUEST_AGENT, "serve")
}

/// Whether `pid` runs `program` with first argument `argument`.
fn runs(pid: u32, program: &str, argument: &str) -> bool {
    let command_line = vendetta_protocol_rt::process::command_line(pid).unwrap_or_default();
    let mut arguments = command_line.split(|byte| *byte == 0);
    arguments.next() == Some(program.as_bytes()) && arguments.next() == Some(argument.as_bytes())
}

/// The launchable harnesses whose executable this sandbox's image has.
/// Those built in, and this sandbox's harness plugins (`harness-ID`), which
/// its worker, just started, may not have declared yet: of these, one known
/// not to launch is left out.
fn providers() -> Vec<String> {
    use vendetta_base::harnesses as registry;
    let mut ids: Vec<String> = registry::launchable()
        .map(|harness| harness.id().to_string())
        .collect();
    let config = vendetta_base::config::Config::load(None).ok();
    if let Some(config) = &config {
        vendetta_agents::agents::harness_plugins::identify_kept_harnesses(config);
        for id in vendetta_plugins::installed_harness_ids(&config.plugins) {
            let launches = registry::get(&id).is_none_or(|harness| harness.capabilities.launchable);
            if launches && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    // Each runs its configured program, else its id, found as a launch finds it.
    ids.retain(|id| {
        let configured = config
            .as_ref()
            .and_then(|config| config.harnesses.configured_program(id));
        configured.map_or_else(
            || vendetta_harness::find_executable(id, std::path::Path::new("/")).is_ok(),
            |program| {
                vendetta_agents::agents::harnesses::program_resolves(
                    program,
                    std::path::Path::new("/"),
                )
            },
        )
    });
    ids
}

pub fn run() -> Result<()> {
    vendetta_protocol_rt::exit_on_panic();
    // Non-dumpable: an agent of the same user cannot open this process's
    // /proc files, its stdin among them, to write lines of its own. Sandboxes
    // are Linux containers; elsewhere there is no /proc to close.
    // SAFETY: PR_SET_DUMPABLE takes integer arguments and reads no memory.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)
    };
    let socket = vendetta_protocol_rt::socket_path()?;
    serve(
        std::io::stdin().lock(),
        Box::new(std::io::stdout()),
        Box::new(move || UnixStream::connect(&socket)),
    )?;
    // The host is gone: end every connection with this process.
    std::process::exit(0);
}

/// A test's reporter in this process, on `input` and `output`, reaching
/// its worker through `connect`.
#[cfg(feature = "test-hooks")]
pub fn serve_with(
    input: impl std::io::Read,
    output: Box<dyn Write + Send>,
    connect: Connect,
) -> Result<()> {
    serve(input, output, connect)
}

/// The reporter on `input` and `output`, until the host ends `input`.
fn serve(input: impl std::io::Read, output: Box<dyn Write + Send>, connect: Connect) -> Result<()> {
    let sandbox =
        vendetta_instance::var(INSIDE_ENV).context("sandbox-report runs only in a sandbox")?;
    let connect: Arc<Connect> = Arc::new(connect);
    // The worker may still be starting.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while connect().is_err() {
        ensure!(
            std::time::Instant::now() < deadline,
            "The sandbox's worker is not up"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let out: Out = Arc::new(Mutex::new(output));
    send_up(
        &out,
        &Up::Other(FromSandbox::Hello(Hello {
            protocol: LINK_PROTOCOL,
            version: env!("CARGO_PKG_VERSION").into(),
            sandbox,
            providers: providers(),
        })),
    );
    let up: Arc<dyn Fn(&Up) + Send + Sync> = {
        let out = out.clone();
        Arc::new(move |up: &Up| send_up(&out, up))
    };
    let pipes = {
        let up = up.clone();
        Pipes::new(
            Side::Listener,
            Box::new(move |pipe| {
                up(&Up::Pipe(pipe));
                true
            }),
        )
    };
    let mut served = Served::new(super::sockets::ROOT.into(), pipes.clone(), up);
    let channels = Arc::new(Open {
        streams: Mutex::default(),
        numbers: Channels::new(Side::Listener),
    });
    let mut input = BufReader::new(input);
    loop {
        let Some(line) = read_line(&mut input)? else {
            for (_, serving) in channels.streams.lock().unwrap().drain() {
                let _ = serving.stream.shutdown(std::net::Shutdown::Both);
            }
            return Ok(());
        };
        match Down::parse(&line).context(
            "Invalid link line: the host runs another Vendetta; run vendetta sandbox update-all there",
        )? {
            Down::Open { c } => {
                let mut streams = channels.streams.lock().unwrap();
                if let Err(error) = channels.numbers.accept(c) {
                    send_up(
                        &out,
                        &Up::Closed {
                            c,
                            error: Some(error.to_string()),
                        },
                    );
                    continue;
                }
                match connect() {
                    Ok(stream) => {
                        let reader = stream.try_clone()?;
                        let failed = None;
                        streams.insert(c, Serving { stream, failed });
                        let (out, channels) = (out.clone(), channels.clone());
                        vendetta_instance::spawn(move || forward(c, reader, &out, &channels));
                    }
                    Err(error) => {
                        channels.numbers.ended(c);
                        send_up(
                            &out,
                            &Up::Closed {
                                c,
                                error: Some(error.to_string()),
                            },
                        );
                    }
                }
            }
            Down::Frame { c, frame } => {
                let stream = channels
                    .streams
                    .lock()
                    .unwrap()
                    .get(&c)
                    .and_then(|serving| serving.stream.try_clone().ok());
                // The host's frame, verbatim: the sandbox's worker reads it.
                let written = stream.context("No such channel").and_then(|mut stream| {
                    let frame = frame.get().as_bytes();
                    ensure!(
                        frame.len() < vendetta_protocol::MAX_FRAME,
                        "Control frame is too large"
                    );
                    stream.write_all(frame)?;
                    stream.write_all(b"\n")?;
                    stream.flush()?;
                    Ok(())
                });
                if let Err(error) = written
                    && let Some(serving) = channels.streams.lock().unwrap().get_mut(&c)
                {
                    // Its reader sees the end and reports it closed, with this.
                    serving.failed.get_or_insert(format!("{error:#}"));
                    let _ = serving.stream.shutdown(std::net::Shutdown::Both);
                }
            }
            Down::Close { c } => {
                if let Some(serving) = channels.streams.lock().unwrap().remove(&c) {
                    // Its reader sees the end and reports it closed.
                    let _ = serving.stream.shutdown(std::net::Shutdown::Both);
                }
            }
            // The reporter opens no channels.
            Down::Closed { .. } => {}
            Down::Pipe(pipe) => pipes.receive(pipe),
            Down::Other(ToSandbox::Serve { sockets }) => served.serve(&sockets),
            Down::Other(ToSandbox::Op { id, op }) => {
                let out = out.clone();
                vendetta_instance::spawn(move || {
                    let up = match operate(op) {
                        Ok(ok) => FromSandbox::Result {
                            id,
                            ok: Some(ok),
                            error: None,
                        },
                        Err(error) => FromSandbox::Result {
                            id,
                            ok: None,
                            error: Some(format!("{error:#}")),
                        },
                    };
                    send_up(&out, &Up::Other(up));
                });
            }
        }
    }
}

/// The host's channels, each a connection to this sandbox's control socket.
struct Open {
    streams: Mutex<HashMap<u32, Serving>>,
    numbers: Channels,
}

struct Serving {
    stream: UnixStream,
    /// Why a frame of the host's could not be passed on, which ends it.
    failed: Option<String>,
}

/// Copies one connection's frames to stdout, verbatim inside their envelope, then reports
/// it closed: here alone, so once, as its number may be open again right after.
fn forward(c: u32, stream: UnixStream, out: &Out, channels: &Open) {
    let mut reader = BufReader::new(stream);
    let error = loop {
        match read_line(&mut reader) {
            Ok(Some(frame)) => send(out, &vendetta_link::frame_line(c, &frame)),
            Ok(None) => break None,
            Err(error) => break Some(format!("{error:#}")),
        }
    };
    let failed = {
        let mut streams = channels.streams.lock().unwrap();
        channels.numbers.ended(c);
        streams.remove(&c).and_then(|serving| serving.failed)
    };
    let error = failed.or(error);
    send_up(out, &Up::Closed { c, error });
}

fn tmux(arguments: &[&str]) -> Result<String> {
    let mut command = vendetta_instance::command(super::provisioner::TMUX);
    command.arg("-L").arg(TMUX_NAME).args(arguments);
    let output = super::provisioner::bounded(command, Duration::from_secs(10))?;
    ensure!(
        output.success(),
        "tmux {}: {}",
        arguments.first().copied().unwrap_or_default(),
        output.stderr.trim()
    );
    Ok(output.stdout)
}

fn valid_pane(pane: &str) -> bool {
    pane.strip_prefix('%').is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn operate(op: Op) -> Result<Value> {
    match op {
        Op::Focus { pane } => {
            ensure!(valid_pane(&pane), "Not a tmux pane: {pane}");
            let shape = tmux(&[
                "display-message",
                "-p",
                "-t",
                &pane,
                "#{session_id}\t#{window_id}\t#{window_zoomed_flag}\t#{window_panes}",
            ])?;
            let fields: Vec<&str> = shape.trim_end().split('\t').collect();
            let [session, window, zoomed, panes] = fields[..] else {
                bail!("Unexpected tmux output");
            };
            tmux(&["select-window", "-t", window])?;
            tmux(&["select-pane", "-t", &pane])?;
            if zoomed != "1" && panes != "1" {
                tmux(&["resize-pane", "-Z", "-t", &pane])?;
            }
            Ok(json!({"session": session, "window": window, "pane": pane}))
        }
        Op::Reap { keep } => {
            let clients = tmux(&["list-clients", "-F", "#{client_pid}\t#{client_tty}"])?;
            let mut reaped = Vec::new();
            for line in clients.lines() {
                let Some((pid, tty)) = line.split_once('\t') else {
                    continue;
                };
                let Ok(pid) = pid.parse::<u32>() else {
                    continue;
                };
                let environment =
                    vendetta_protocol_rt::process::environment(pid).unwrap_or_default();
                let marker = format!("{ATTACH_ENV}=");
                let Some(tag) = environment
                    .split(|byte| *byte == 0)
                    .find_map(|entry| entry.strip_prefix(marker.as_bytes()))
                else {
                    // Not an attach pane's client, such as a person's shell.
                    continue;
                };
                let tag = String::from_utf8_lossy(tag);
                if !keep.iter().any(|kept| *kept == tag) {
                    tmux(&["detach-client", "-t", tty])?;
                    reaped.push(tag.into_owned());
                }
            }
            Ok(json!({"reaped": reaped}))
        }
        Op::Ping => Ok(json!({})),
        Op::Attach { session } => {
            ensure!(
                vendetta_protocol::valid_sandbox_name(&session),
                "Not a sandbox's session: {session}"
            );
            let target = format!("={session}");
            if tmux(&["has-session", "-t", &target]).is_err() {
                let directory = vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap_or_default();
                tmux(&["new-session", "-d", "-s", &session, "-c", &directory])?;
            }
            Ok(json!({"session": session}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(value: Value) -> Result<Down> {
        Down::parse(&serde_json::to_vec(&value).unwrap())
    }

    fn json_of<X: Serialize + serde::de::DeserializeOwned>(line: &Line<X>) -> Value {
        serde_json::from_slice(&line.to_vec().unwrap()).unwrap()
    }

    #[test]
    fn the_sandbox_links_own_lines_have_their_documented_shape() {
        assert!(matches!(
            down(json!({"open":{"c":1}})).unwrap(),
            Down::Open { c: 1 }
        ));
        assert!(matches!(
            down(json!({"op":{"id":2,"op":{"focus":{"pane":"%3"}}}})).unwrap(),
            Down::Other(ToSandbox::Op {
                id: 2,
                op: Op::Focus { pane }
            }) if pane == "%3"
        ));
        assert!(matches!(
            down(json!({"frame":{"c":1,"frame":
                {"type":"request","id":7,"method":"list_agents","params":{}}}}))
            .unwrap(),
            Down::Frame { c: 1, .. }
        ));
        assert!(down(json!({"open":{"c":1,"x":2}})).is_err());
        assert!(down(json!({"exec":{"c":1}})).is_err());
        assert!(down(json!({"hello":{"protocol":2}})).is_err());
        assert!(matches!(
            down(json!({"serve":{"sockets":["git/git.sock"]}})).unwrap(),
            Down::Other(ToSandbox::Serve { sockets }) if sockets == ["git/git.sock"]
        ));
        assert_eq!(
            json_of(&Down::Pipe(vendetta_link::Pipe::Eof { s: 4 })),
            json!({"pipe":{"eof":{"s":4}}})
        );
        assert_eq!(
            json_of(&Up::Other(FromSandbox::Connect {
                s: 1,
                socket: "claude/claude.sock".into()
            })),
            json!({"connect":{"s":1,"socket":"claude/claude.sock"}})
        );
        // The reporter writes frames verbatim; the host reads them as Up.
        let raw = br#"{"frame":{"c":3,"frame":{"type":"response","id":7,"result":{"agents":[]}}}}"#;
        assert!(matches!(Up::parse(raw).unwrap(), Up::Frame { c: 3, .. }));
        assert_eq!(
            json_of(&Up::Closed { c: 1, error: None }),
            json!({"closed":{"c":1}})
        );
        let hello =
            json!({"hello":{"protocol":LINK_PROTOCOL,"version":"1","sandbox":"m","providers":[]}});
        assert!(matches!(
            Up::parse(&serde_json::to_vec(&hello).unwrap()).unwrap(),
            Up::Other(FromSandbox::Hello(Hello {
                protocol: LINK_PROTOCOL,
                ..
            }))
        ));
    }

    #[test]
    fn panes_are_tmux_ids() {
        assert!(valid_pane("%0"));
        assert!(valid_pane("%12"));
        for bad in ["", "%", "12", "%1;", "%a", "-t"] {
            assert!(!valid_pane(bad), "{bad}");
        }
    }

    #[test]
    fn only_a_reporter_entering_from_outside_is_one() {
        // This test process is no reporter: wrong parent, wrong arguments,
        // and no sandbox in its environment.
        assert!(!is_reporter(std::process::id()));
        assert!(!is_reporter(1));
        assert!(!is_reporter(0));
        // A VM's guest agent: root's, running vendetta-guest serve.
        assert!(!is_guest_agent(std::process::id()));
        assert!(!is_guest_agent(1));
        // Its own arguments as it started, not from /proc: macOS has none.
        let mut own = std::env::args();
        let (program, argument) = (own.next().unwrap(), own.next().unwrap_or_default());
        assert!(runs(std::process::id(), &program, &argument));
        assert!(!runs(std::process::id(), GUEST_AGENT, &argument));
    }

    /// A frame that cannot be passed on ends its channel, told once: what comes after that on
    /// its number is the next channel's.
    #[test]
    fn a_channel_that_failed_is_closed_once_and_its_number_serves_the_next() {
        let (input, mut host) = UnixStream::pair().unwrap();
        let (output, up) = UnixStream::pair().unwrap();
        up.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let (connected, workers) = std::sync::mpsc::channel();
        let made = std::sync::atomic::AtomicUsize::new(0);
        let connect = move || {
            let (near, far) = UnixStream::pair()?;
            // The first only shows that the worker is up; the second takes no frames.
            if made.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 1 {
                near.shutdown(std::net::Shutdown::Write)?;
            }
            let _ = connected.send(far);
            Ok(near)
        };
        let instance = vendetta_instance::Instance::new("reporter");
        instance.set_var(INSIDE_ENV, "m");
        let reporter = std::thread::spawn(move || {
            instance.run(|| serve(input, Box::new(output), Box::new(connect)))
        });
        let mut up = BufReader::new(up);
        let mut told = || Up::parse(&read_line(&mut up).unwrap().unwrap()).unwrap();
        assert!(matches!(told(), Up::Other(FromSandbox::Hello(_))));
        let _up = workers.recv().unwrap();

        let ask = b"{\"open\":{\"c\":1}}\n{\"frame\":{\"c\":1,\"frame\":{}}}\n";
        host.write_all(ask).unwrap();
        let _deaf = workers.recv().unwrap();
        assert!(matches!(
            told(),
            Up::Closed {
                c: 1,
                error: Some(_)
            }
        ));
        host.write_all(ask).unwrap();
        let mut worker = BufReader::new(workers.recv().unwrap());
        assert_eq!(read_line(&mut worker).unwrap().unwrap(), b"{}");
        worker.get_mut().write_all(b"{\"answer\":1}\n").unwrap();
        assert!(matches!(told(), Up::Frame { c: 1, .. }));
        drop(worker);
        assert!(matches!(told(), Up::Closed { c: 1, error: None }));
        drop(host);
        reporter.join().unwrap().unwrap();
    }
}
