//! `vendetta machine-report`: inside a machine, the link's far end. The host
//! worker runs it with `RUNTIME exec -i`; it carries several connections to
//! the machine's control socket over stdio as JSON lines, and runs a few tmux
//! operations of its own. It reads stdin and exits on EOF, so a host link that
//! dies ends it.
//!
//! Host to reporter: `{"open":{"c":1}}`, `{"frame":{"c":1,"frame":FRAME}}`,
//! `{"close":{"c":1}}`, `{"op":{"id":1,"op":{"focus":{"pane":"%3"}}}}`,
//! `{"serve":{"sockets":["claude/claude.sock","git/git.sock"]}}`.
//! Reporter to host: `{"hello":{…}}` first, `{"frame":{"c":1,"frame":FRAME}}`,
//! `{"closed":{"c":1,"error":…}}`, `{"result":{"id":1,"ok":…}}` or
//! `{"result":{"id":1,"error":"…"}}`, `{"connect":{"s":1,"socket":"git/git.sock"}}`.
//! Both ways: `{"pipe":PIPE}`, one connection's bytes (`pipes.rs`). FRAME is
//! the control protocol's, unchanged.

use super::{
    ATTACH_ENV, INSIDE_ENV, TMUX_NAME,
    pipes::{Pipe, Pipes},
    sockets::Served,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_protocol::Frame;

/// The link's own protocol version; the host refuses a reporter that speaks another.
pub const LINK_PROTOCOL: u32 = 2;
/// At most this many connections at once.
pub const MAX_CHANNELS: u32 = 16;
/// The longest line either side writes: a frame and its envelope. Far below
/// the control socket's own bound: a reply's images, 16 MiB, fit base64.
pub const MAX_LINE: usize = 48 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Down {
    Open {
        c: u32,
    },
    Frame {
        c: u32,
        frame: Frame,
    },
    Close {
        c: u32,
    },
    Op {
        id: u64,
        op: Op,
    },
    /// The proxy sockets to serve inside the machine, all of them (`sockets.rs`).
    Serve {
        sockets: Vec<String>,
    },
    Pipe(Pipe),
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
    pub machine: String,
    pub providers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Up {
    Hello(Hello),
    Frame {
        c: u32,
        frame: Frame,
    },
    Closed {
        c: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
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
    Pipe(Pipe),
}

/// Reads one line of at most [`MAX_LINE`] bytes; `None` at a clean end.
pub fn read_line<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    ensure!(line.len() <= MAX_LINE, "Link line is too large");
    ensure!(line.ends_with(b"\n"), "Link ended inside a line");
    line.pop();
    Ok(Some(line))
}

type Out = Arc<Mutex<std::io::Stdout>>;

fn send(out: &Out, line: &[u8]) {
    let mut out = out.lock().unwrap();
    // A host that went away ends this process through stdin's EOF.
    let _ = out.write_all(line);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn send_up(out: &Out, up: &Up) {
    if let Ok(line) = serde_json::to_vec(up) {
        send(out, &line);
    }
}

/// Whether `pid`, a peer of this machine's control socket, is a reporter the
/// host exec'd: this worker runs in a machine, and the peer runs
/// `/usr/local/bin/vendetta machine-report` with parent 0, which only a
/// process entering the container from outside has (PID 1 aside). It is no
/// boundary: whatever runs in a machine can act as its worker (see
/// docs/machines.md); the host trusts nothing a machine says.
pub fn is_reporter(pid: u32) -> bool {
    if std::env::var_os(INSIDE_ENV).is_none() || pid <= 1 {
        return false;
    }
    let info = vendetta_protocol::process::info(pid);
    let command_line = vendetta_protocol::process::command_line(pid).unwrap_or_default();
    let arguments: Vec<&[u8]> = command_line.split(|byte| *byte == 0).collect();
    info.is_some_and(|(parent, name)| parent == 0 && name == "vendetta")
        && arguments.first() == Some(&super::provisioner::VENDETTA.as_bytes())
        && arguments.get(1) == Some(&b"machine-report".as_slice())
}

/// The launchable harnesses whose executable this machine's image has.
/// Those built in, and this machine's harness plugins (`harness-ID`), which
/// its worker, just started, may not have declared yet: of these, one known
/// not to launch is left out.
fn providers() -> Vec<String> {
    use crate::agents::harness::registry;
    let mut ids: Vec<String> = registry::launchable()
        .map(|harness| harness.id().to_string())
        .collect();
    if let Ok(config) = crate::config::Config::load(None) {
        crate::plugins::identify_kept_harnesses(&config);
        for id in vendetta_plugins::installed_harness_ids(&config.plugins) {
            let launches = registry::get(&id).is_none_or(|harness| harness.capabilities.launchable);
            if launches && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids.retain(|program| {
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
        })
    });
    ids
}

pub fn run() -> Result<()> {
    vendetta_protocol::exit_on_panic();
    // Non-dumpable: an agent of the same user cannot open this process's
    // /proc files, its stdin among them, to write lines of its own. Machines
    // are Linux containers; elsewhere there is no /proc to close.
    // SAFETY: PR_SET_DUMPABLE takes integer arguments and reads no memory.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)
    };
    let machine = std::env::var(INSIDE_ENV).context("machine-report runs only in a machine")?;
    let socket = vendetta_protocol::socket_path()?;
    // The worker may still be starting.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(&socket).is_err() {
        ensure!(
            std::time::Instant::now() < deadline,
            "The machine's worker is not up"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    send_up(
        &out,
        &Up::Hello(Hello {
            protocol: LINK_PROTOCOL,
            version: env!("CARGO_PKG_VERSION").into(),
            machine,
            providers: providers(),
        }),
    );
    let up: Arc<dyn Fn(&Up) + Send + Sync> = {
        let out = out.clone();
        Arc::new(move |up: &Up| send_up(&out, up))
    };
    let pipes = {
        let up = up.clone();
        Pipes::new(Box::new(move |pipe| {
            up(&Up::Pipe(pipe));
            true
        }))
    };
    let mut served = Served::new(super::sockets::ROOT.into(), pipes.clone(), up);
    let channels: Arc<Mutex<HashMap<u32, UnixStream>>> = Arc::default();
    let mut input = BufReader::new(std::io::stdin().lock());
    loop {
        let Some(line) = read_line(&mut input)? else {
            // The host is gone: end every connection with this process.
            std::process::exit(0);
        };
        match serde_json::from_slice::<Down>(&line).context("Invalid link line")? {
            Down::Open { c } => {
                let mut open = channels.lock().unwrap();
                if open.contains_key(&c) || open.len() >= MAX_CHANNELS as usize {
                    send_up(
                        &out,
                        &Up::Closed {
                            c,
                            error: Some("Channel in use or too many channels".into()),
                        },
                    );
                    continue;
                }
                match UnixStream::connect(&socket) {
                    Ok(stream) => {
                        let reader = stream.try_clone()?;
                        open.insert(c, stream);
                        let (out, channels) = (out.clone(), channels.clone());
                        std::thread::spawn(move || forward(c, reader, &out, &channels));
                    }
                    Err(error) => send_up(
                        &out,
                        &Up::Closed {
                            c,
                            error: Some(error.to_string()),
                        },
                    ),
                }
            }
            Down::Frame { c, frame } => {
                let stream = channels
                    .lock()
                    .unwrap()
                    .get(&c)
                    .and_then(|stream| stream.try_clone().ok());
                let written = stream
                    .context("No such channel")
                    .and_then(|mut stream| vendetta_protocol::write_frame(&mut stream, &frame));
                if let Err(error) = written
                    && let Some(stream) = channels.lock().unwrap().remove(&c)
                {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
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
                if let Some(stream) = channels.lock().unwrap().remove(&c) {
                    // Its reader sees the end and reports it closed.
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            Down::Serve { sockets } => served.serve(&sockets),
            Down::Pipe(pipe) => pipes.receive(pipe),
            Down::Op { id, op } => {
                let out = out.clone();
                std::thread::spawn(move || {
                    let up = match operate(op) {
                        Ok(ok) => Up::Result {
                            id,
                            ok: Some(ok),
                            error: None,
                        },
                        Err(error) => Up::Result {
                            id,
                            ok: None,
                            error: Some(format!("{error:#}")),
                        },
                    };
                    send_up(&out, &up);
                });
            }
        }
    }
}

/// Copies one connection's frames to stdout, verbatim inside their envelope.
fn forward(c: u32, stream: UnixStream, out: &Out, channels: &Mutex<HashMap<u32, UnixStream>>) {
    let mut reader = BufReader::new(stream);
    let error = loop {
        match read_line(&mut reader) {
            Ok(Some(frame)) => {
                let mut line = format!("{{\"frame\":{{\"c\":{c},\"frame\":").into_bytes();
                line.extend_from_slice(&frame);
                line.extend_from_slice(b"}}");
                send(out, &line);
            }
            Ok(None) => break None,
            Err(error) => break Some(format!("{error:#}")),
        }
    };
    channels.lock().unwrap().remove(&c);
    send_up(out, &Up::Closed { c, error });
}

fn tmux(arguments: &[&str]) -> Result<String> {
    let mut command = Command::new(super::provisioner::TMUX);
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
                let environment = vendetta_protocol::process::environment(pid).unwrap_or_default();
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
                vendetta_protocol::valid_machine_name(&session),
                "Not a machine's session: {session}"
            );
            let target = format!("={session}");
            if tmux(&["has-session", "-t", &target]).is_err() {
                let directory = std::env::var("VENDETTA_PROJECT_DIR").unwrap_or_default();
                tmux(&["new-session", "-d", "-s", &session, "-c", &directory])?;
            }
            Ok(json!({"session": session}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelopes_have_their_documented_shape() {
        let open: Down = serde_json::from_value(json!({"open":{"c":1}})).unwrap();
        assert_eq!(open, Down::Open { c: 1 });
        let op: Down =
            serde_json::from_value(json!({"op":{"id":2,"op":{"focus":{"pane":"%3"}}}})).unwrap();
        assert_eq!(
            op,
            Down::Op {
                id: 2,
                op: Op::Focus { pane: "%3".into() }
            }
        );
        let frame: Down = serde_json::from_value(json!({"frame":{"c":1,"frame":
            {"type":"request","id":7,"method":"list_agents","params":{}}}}))
        .unwrap();
        assert!(matches!(frame, Down::Frame { c: 1, .. }));
        assert!(serde_json::from_value::<Down>(json!({"open":{"c":1,"x":2}})).is_err());
        assert!(serde_json::from_value::<Down>(json!({"exec":{"c":1}})).is_err());
        let serve: Down =
            serde_json::from_value(json!({"serve":{"sockets":["git/git.sock"]}})).unwrap();
        assert_eq!(
            serve,
            Down::Serve {
                sockets: vec!["git/git.sock".into()]
            }
        );
        assert_eq!(
            serde_json::to_value(Down::Pipe(Pipe::Eof { s: 4 })).unwrap(),
            json!({"pipe":{"eof":{"s":4}}})
        );
        assert_eq!(
            serde_json::to_value(Up::Connect {
                s: 1,
                socket: "claude/claude.sock".into()
            })
            .unwrap(),
            json!({"connect":{"s":1,"socket":"claude/claude.sock"}})
        );
        // The reporter writes frames verbatim; the host reads them as Up.
        let raw = br#"{"frame":{"c":3,"frame":{"type":"response","id":7,"result":{"agents":[]}}}}"#;
        assert!(matches!(
            serde_json::from_slice::<Up>(raw).unwrap(),
            Up::Frame { c: 3, .. }
        ));
        assert_eq!(
            serde_json::to_value(Up::Closed { c: 1, error: None }).unwrap(),
            json!({"closed":{"c":1}})
        );
    }

    #[test]
    fn lines_are_bounded() {
        let mut ok = std::io::Cursor::new(b"{}\n{\"a\":1}\n".to_vec());
        assert_eq!(read_line(&mut ok).unwrap().unwrap(), b"{}");
        assert_eq!(read_line(&mut ok).unwrap().unwrap(), b"{\"a\":1}");
        assert!(read_line(&mut ok).unwrap().is_none());
        let mut partial = std::io::Cursor::new(b"{}".to_vec());
        assert!(read_line(&mut partial).is_err());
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
        // and no machine in its environment.
        assert!(!is_reporter(std::process::id()));
        assert!(!is_reporter(1));
        assert!(!is_reporter(0));
    }
}
