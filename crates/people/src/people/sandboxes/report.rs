//! `vendetta sandbox-report`: inside a sandbox, the link's far end. The host
//! worker runs it with `RUNTIME exec -i`; it carries several connections to
//! the sandbox's control socket over stdio as JSON lines, and runs a few tmux
//! operations of its own. It reads stdin and exits on EOF, so a host link that
//! dies ends it, and on [`SILENCE`], as one cut without an EOF says nothing more.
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
    collections::{BTreeMap, HashMap},
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use vendetta_link::{Channels, Line, Pipes, Side, read_line};

/// The link's own protocol version; the host refuses a reporter that speaks
/// another. 3: pipes numbered in each end's own range (`vendetta_link::Side`).
/// 4: the hello names its `sandbox`. 5: the hello says what was `copied` in,
/// `host_take` carries a `request_id`, and a host pings (`SILENCE`).
pub const LINK_PROTOCOL: u32 = 5;

/// A reporter that heard nothing from its host for this long ends: the host
/// pings every two seconds, so its link was cut without a word.
const SILENCE: Duration = Duration::from_secs(90);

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
    /// The tags of the host's shells still open in here (`shells.rs`).
    Shells,
    /// Hang up the shells with these tags: their hosts' ends are gone.
    HangUp { tags: Vec<String> },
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
    /// The folders a host copied in, each with the digest of what it holds
    /// (`copies::sync`): none in a container just made.
    pub copied: BTreeMap<String, String>,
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
            && from_outside(parent)
    })
}

/// Whether a process whose parent is `parent` entered this sandbox from its
/// host: from outside its PID namespace, or in a VM through root's guest agent.
pub(super) fn from_outside(parent: u32) -> bool {
    parent == 0 || is_guest_agent(parent)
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
        || std::process::exit(0),
    )?;
    // The host is gone: end every connection with this process.
    std::process::exit(0);
}

/// A test's reporter in this process, on `input` and `output`, reaching
/// its worker through `connect`; `end` ends `input`.
#[cfg(feature = "test-hooks")]
pub fn serve_with(
    input: impl std::io::Read,
    output: Box<dyn Write + Send>,
    connect: Connect,
    end: impl FnOnce() + Send + 'static,
) -> Result<()> {
    serve(input, output, connect, end)
}

/// When the reporter last heard its host.
struct Heard(Mutex<Instant>);

impl Heard {
    /// Whether the host was quiet for too long until now; heard from now on.
    fn again(&self) -> bool {
        let mut last = self.0.lock().unwrap();
        let quiet = last.elapsed() >= silence();
        *last = Instant::now();
        quiet
    }
}

/// The host's bytes, heard as they come: a long line takes a slow link a
/// while. What a thawed process reads is the end, as a whole line's is below.
struct Hearing<R>(R, Arc<Heard>);

impl<R: std::io::Read> std::io::Read for Hearing<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.0.read(buffer)?;
        Ok(if self.1.again() { 0 } else { read })
    }
}

fn silence() -> Duration {
    vendetta_protocol::deadline("LINK_REPORTER_SILENCE", SILENCE)
}

/// Calls `end` once the host was quiet for [`SILENCE`], from a thread of its
/// own: the reporter's blocks on a read that nothing will end.
fn watch(heard: Weak<Heard>, end: impl FnOnce() + Send + 'static) -> Result<()> {
    vendetta_instance::Builder::new()
        .name("host silence".into())
        .spawn(move || {
            // Gone with the reporter it watches.
            while let Some(heard) = heard.upgrade() {
                let left = silence().saturating_sub(heard.0.lock().unwrap().elapsed());
                if left.is_zero() {
                    return end();
                }
                drop(heard);
                std::thread::sleep(left);
            }
        })
        .context("Start the silence's thread")?;
    Ok(())
}

/// The reporter on `input` and `output`, until the host ends `input`, or
/// went quiet: `end` then ends it.
fn serve(
    input: impl std::io::Read,
    output: Box<dyn Write + Send>,
    connect: Connect,
    end: impl FnOnce() + Send + 'static,
) -> Result<()> {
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
            copied: super::copies::marks(),
        })),
    );
    let heard = Arc::new(Heard(Mutex::new(Instant::now())));
    watch(Arc::downgrade(&heard), end)?;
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
    let mut input = BufReader::new(Hearing(input, heard.clone()));
    loop {
        // A line left on a link its host gave up, read once this process was
        // thawed, is as good as its end.
        let Some(line) = read_line(&mut input)?.filter(|_| !heard.again()) else {
            for (_, stream) in channels.streams.lock().unwrap().drain() {
                let _ = stream.shutdown(std::net::Shutdown::Both);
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
                        streams.insert(c, stream);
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
                    .and_then(|stream| stream.try_clone().ok());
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
                    && let Some(stream) = channels.streams.lock().unwrap().remove(&c)
                {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    channels.numbers.ended(c);
                    send_up(
                        &out,
                        &Up::Closed {
                            c,
                            error: Some(format!("{error:#}")),
                        },
                    );
                }
            }
            Down::Close { c } => {
                if let Some(stream) = channels.streams.lock().unwrap().remove(&c) {
                    // Its reader sees the end and reports it closed.
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            // The reporter opens no channels.
            Down::Closed { .. } => {}
            Down::Pipe(pipe) => pipes.receive(pipe),
            Down::Other(ToSandbox::Serve { sockets }) => served.serve(&sockets),
            Down::Other(ToSandbox::Op { id, op }) => {
                if matches!(op, Op::Ping) {
                    served.keep();
                }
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
    streams: Mutex<HashMap<u32, UnixStream>>,
    numbers: Channels,
}

/// Copies one connection's frames to stdout, verbatim inside their envelope.
fn forward(c: u32, stream: UnixStream, out: &Out, channels: &Open) {
    let mut reader = BufReader::new(stream);
    let error = loop {
        match read_line(&mut reader) {
            Ok(Some(frame)) => {
                let line = vendetta_link::frame_line(c, &frame);
                // Its newline fits too, or the host ends the link.
                if line.len() >= vendetta_link::MAX_LINE {
                    break Some("An answer longer than the link carries".into());
                }
                send(out, &line);
            }
            Ok(None) => break None,
            Err(error) => break Some(format!("{error:#}")),
        }
    };
    {
        let mut streams = channels.streams.lock().unwrap();
        streams.remove(&c);
        channels.numbers.ended(c);
    }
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
        Op::Shells => Ok(json!({"tags": super::shells::open()})),
        Op::HangUp { tags } => {
            super::shells::hang_up(&tags);
            Ok(json!({}))
        }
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
        let hello = json!({"hello":{"protocol":LINK_PROTOCOL,"version":"1","sandbox":"m",
            "providers":[],"copied":{"/etc/claude-code":"d1"}}});
        assert!(matches!(
            Up::parse(&serde_json::to_vec(&hello).unwrap()).unwrap(),
            Up::Other(FromSandbox::Hello(Hello {
                protocol: LINK_PROTOCOL,
                ..
            }))
        ));
    }

    /// A reporter whose worker is a socket nobody answers on, `input` its
    /// host: the connections it made, and what it wrote.
    fn reporter(
        silence_ms: &str,
        input: impl std::io::Read + Send + 'static,
        output: UnixStream,
        end: impl FnOnce() + Send + 'static,
    ) -> (
        std::thread::JoinHandle<Result<()>>,
        std::sync::mpsc::Receiver<UnixStream>,
    ) {
        vendetta_layers_testing::serve();
        let instance = vendetta_instance::Instance::new("reporter");
        instance.set_var(INSIDE_ENV, "m");
        instance.set_var("VENDETTA_TEST_LINK_REPORTER_SILENCE_MS", silence_ms);
        let (made, connections) = std::sync::mpsc::channel();
        let connect = move || {
            let (near, far) = UnixStream::pair()?;
            let _ = made.send(far);
            Ok(near)
        };
        let serving = instance.run(|| {
            vendetta_instance::spawn(move || serve(input, Box::new(output), Box::new(connect), end))
        });
        (serving, connections)
    }

    /// A link cut without an end: nothing more is ever read from it.
    #[test]
    fn a_reporter_whose_host_went_quiet_ends_with_its_connections() {
        use std::io::Read;
        let (mut host, input) = UnixStream::pair().unwrap();
        let (output, ending) = (input.try_clone().unwrap(), input.try_clone().unwrap());
        let (serving, connections) = reporter("400", input, output, move || {
            let _ = ending.shutdown(std::net::Shutdown::Both);
        });
        host.write_all(b"{\"open\":{\"c\":1}}\n").unwrap();
        // The first only asks whether the worker is up.
        let _asked = connections.recv().unwrap();
        let mut opened = connections.recv().unwrap();
        serving.join().unwrap().unwrap();
        assert_eq!(opened.read(&mut [0; 1]).unwrap(), 0, "its connection ended");
    }

    /// One stopped for longer than that finds lines of a link its host gave
    /// up long ago, whose commands went over the next one since.
    #[test]
    fn a_reporter_does_nothing_it_was_told_before_a_long_stop() {
        struct Stopped(Option<Vec<u8>>);
        impl std::io::Read for Stopped {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let Some(line) = self.0.take() else {
                    return Ok(0);
                };
                // sleep-ok: the process was stopped for longer than the silence.
                std::thread::sleep(Duration::from_millis(300));
                buffer[..line.len()].copy_from_slice(&line);
                Ok(line.len())
            }
        }
        let line = b"{\"open\":{\"c\":1}}\n".to_vec();
        let (_host, output) = UnixStream::pair().unwrap();
        // Its watchdog slept as long as its reader did.
        let (serving, connections) = reporter("200", Stopped(Some(line)), output, || {});
        serving.join().unwrap().unwrap();
        assert_eq!(connections.iter().count(), 1, "the stale open was served");
    }

    #[test]
    fn a_host_is_quiet_only_after_a_whole_silence_without_a_line() {
        let heard = Heard(Mutex::new(Instant::now()));
        assert!(!heard.again());
        *heard.0.lock().unwrap() -= SILENCE;
        assert!(heard.again());
        assert!(!heard.again(), "heard since");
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
}
