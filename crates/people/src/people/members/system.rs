//! The host people live on: what can be observed without changing it,
//! and the one runner every command goes through. Nothing here needs root:
//! a person's workers are the admin's own user units.
//!
//! Tests replace `systemctl` with a stand-in in the directory
//! `VENDETTA_INSTANCE_BIN` names.

use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A person's two workers, as instances of the admin's template units.
pub(crate) const UNITS: &[&str] = &["vendetta-person-schedule@", "vendetta-person-notify@"];

/// The units of `name`'s workers.
pub fn units(name: &str) -> Vec<String> {
    UNITS
        .iter()
        .map(|unit| format!("{unit}{name}.service"))
        .collect()
}

/// Why hosting people fails on a Mac, before any step runs.
pub(crate) const UNSUPPORTED: &str = "Hosting people is not supported on macOS: \
    their workers are systemd user units, and macOS has no systemd. Host them on a Linux machine.";

pub struct System {
    bin: Option<PathBuf>,
}

impl System {
    pub(crate) fn from_environment() -> Result<System> {
        let bin = vendetta_instance::var_os("VENDETTA_INSTANCE_BIN").map(PathBuf::from);
        ensure!(
            bin.as_ref().is_none_or(|bin| bin.is_absolute()),
            "VENDETTA_INSTANCE_BIN must be absolute"
        );
        // A test's stand-in systemctl runs anywhere.
        ensure!(bin.is_some() || !cfg!(target_os = "macos"), "{UNSUPPORTED}");
        Ok(System { bin })
    }

    fn program(&self, name: &str) -> PathBuf {
        match &self.bin {
            Some(bin) if bin.join(name).exists() => bin.join(name),
            _ => PathBuf::from(name),
        }
    }

    fn command(&self, program: Program) -> Command {
        match program {
            Program::Systemctl => {
                let mut command = vendetta_instance::command(self.program("systemctl"));
                command.arg("--user");
                command
            }
            Program::Vendetta => vendetta_instance::command(
                crate::people::sandboxes::cli::installed_exe()
                    .unwrap_or_else(|_| PathBuf::from("vendetta")),
            ),
            Program::Podman(ref path) => vendetta_instance::command(path),
        }
    }

    pub fn run(&self, command: &Cmd) -> Result<()> {
        println!("$ {command}");
        match command {
            Cmd::Run {
                program,
                args,
                tolerate,
            } => {
                let status = self
                    .command(program.clone())
                    .args(args)
                    .stdin(Stdio::null())
                    .status()
                    .with_context(|| format!("Run {}", program.name()))?;
                ensure!(
                    status.success() || *tolerate,
                    "{} exited with {status}",
                    program.name()
                );
            }
            Cmd::Wait(wait) => self.wait(wait)?,
            Cmd::Note(_) => {}
        }
        Ok(())
    }

    /// Whether every one of `units` is active.
    pub fn active(&self, units: &[String]) -> bool {
        self.command(Program::Systemctl)
            .arg("is-active")
            .args(units)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Whether `unit` is enabled.
    pub fn enabled(&self, unit: &str) -> bool {
        self.command(Program::Systemctl)
            .args(["is-enabled", unit])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Whether the admin's user manager outlives their logins.
    pub(crate) fn lingering(&self) -> bool {
        let user = crate::people::peers::identity::own_name();
        PathBuf::from("/var/lib/systemd/linger")
            .join(&user)
            .exists()
            || self.bin.is_some()
    }

    fn wait(&self, wait: &Wait) -> Result<()> {
        match wait {
            Wait::Master(name) => {
                ensure!(
                    poll(120, || super::master_live(name)),
                    "Gave up after 120 s: {wait}"
                );
            }
            Wait::Endpoint(port) => {
                let port = *port;
                ensure!(poll(30, || endpoint_up(port)), "Gave up after 30 s: {wait}");
            }
            Wait::Tailnet { id, served } => {
                let client = vendetta_protocol_rt::worker("instance")?;
                client.call("expose_sync", serde_json::json!({}))?;
                let deadline = Instant::now() + Duration::from_secs(60);
                loop {
                    if let Some(status) = crate::people::tailnet::read() {
                        match crate::people::tailnet::target(&status, id) {
                            Some(target) if *served => match target["port_state"].as_str() {
                                Some("served") => return Ok(()),
                                Some("taken" | "failed") => bail!(
                                    "The Tailscale plugin cannot serve {id}: {}",
                                    target["port_error"].as_str().unwrap_or("unknown error")
                                ),
                                _ => {}
                            },
                            None if !*served => return Ok(()),
                            _ => {}
                        }
                    }
                    ensure!(Instant::now() < deadline, "Gave up after 120 s: {wait}");
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn listening_ports(&self) -> HashSet<u16> {
        let mut ports = HashSet::new();
        for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
            ports.extend(listening(&fs::read_to_string(file).unwrap_or_default()));
        }
        ports
    }
}

fn poll(seconds: u64, ready: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if ready() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Local ports in the LISTEN state in a `/proc/net/tcp` table.
pub fn listening(table: &str) -> HashSet<u16> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.get(3) == Some(&"0A"))
                .then(|| u16::from_str_radix(fields.get(1)?.rsplit(':').next()?, 16).ok())?
        })
        .collect()
}

/// Whether an HTTP server answers on loopback `port`.
pub(crate) fn endpoint_up(port: u16) -> bool {
    endpoint_answers(port, Duration::from_secs(1), Duration::from_secs(2))
}

/// Whether HTTP servers answer on loopback `ports`, asked at once, each
/// given `within` to connect and as long to answer: a read that a stop
/// waits on is done well inside it, however many people there are.
pub(crate) fn endpoints_up(ports: &[u16], within: Duration) -> Vec<bool> {
    std::thread::scope(|scope| {
        let probes: Vec<_> = ports
            .iter()
            .map(|&port| scope.spawn(move || endpoint_answers(port, within, within)))
            .collect();
        probes
            .into_iter()
            .map(|probe| probe.join().unwrap_or(false))
            .collect()
    })
}

fn endpoint_answers(port: u16, connect: Duration, answer: Duration) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, connect) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(answer));
    let _ = stream.set_write_timeout(Some(answer));
    if stream
        .write_all(b"GET / HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut start = [0; 5];
    stream.read_exact(&mut start).is_ok() && &start == b"HTTP/"
}

/// What a step runs.
#[derive(Debug, Clone)]
pub enum Program {
    /// `systemctl --user`: the admin's own user manager.
    Systemctl,
    /// This `vendetta`.
    Vendetta,
    /// The admin's Podman.
    Podman(PathBuf),
}

impl Program {
    fn name(&self) -> &'static str {
        match self {
            Program::Systemctl => "systemctl",
            Program::Vendetta => "vendetta",
            Program::Podman(_) => "podman",
        }
    }
}

/// One step's command, shown exactly as it runs.
#[derive(Debug, Clone)]
pub enum Cmd {
    Run {
        program: Program,
        args: Vec<String>,
        tolerate: bool,
    },
    Wait(Wait),
    /// Done by this process itself; shown as written.
    Note(String),
}

fn strings<I: IntoIterator<Item = S>, S: Into<String>>(args: I) -> Vec<String> {
    args.into_iter().map(Into::into).collect()
}

impl Cmd {
    pub fn systemctl<I: IntoIterator<Item = S>, S: Into<String>>(args: I) -> Cmd {
        Cmd::Run {
            program: Program::Systemctl,
            args: strings(args),
            tolerate: false,
        }
    }

    /// `vendetta person NAME …`: a command as the person's Vendetta.
    pub fn person<I: IntoIterator<Item = S>, S: Into<String>>(name: &str, args: I) -> Cmd {
        let mut all = vec!["person".to_owned(), name.to_owned()];
        all.extend(strings(args));
        Cmd::Run {
            program: Program::Vendetta,
            args: all,
            tolerate: false,
        }
    }

    pub fn podman<I: IntoIterator<Item = S>, S: Into<String>>(
        path: &std::path::Path,
        args: I,
    ) -> Cmd {
        Cmd::Run {
            program: Program::Podman(path.to_path_buf()),
            args: strings(args),
            tolerate: false,
        }
    }

    /// A best-effort command: its failure is shown, and the step's check decides.
    pub(crate) fn tolerant(self) -> Cmd {
        match self {
            Cmd::Run { program, args, .. } => Cmd::Run {
                program,
                args,
                tolerate: true,
            },
            other => other,
        }
    }
}

impl fmt::Display for Cmd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let join = |words: &[String]| {
            words
                .iter()
                .map(|word| shown(word))
                .collect::<Vec<_>>()
                .join(" ")
        };
        match self {
            Cmd::Run {
                program: Program::Systemctl,
                args,
                ..
            } => write!(f, "systemctl --user {}", join(args)),
            Cmd::Run { program, args, .. } => write!(f, "{} {}", program.name(), join(args)),
            Cmd::Wait(wait) => write!(f, "{wait}"),
            Cmd::Note(note) => write!(f, "({note})"),
        }
    }
}

fn shown(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

#[derive(Debug, Clone)]
pub enum Wait {
    Endpoint(u16),
    /// The Tailscale plugin serving target `id`'s port, or no longer
    /// serving it, after the worker tells it the targets changed.
    Tailnet {
        id: String,
        served: bool,
    },
    /// Their worker listing their Master running.
    Master(String),
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Wait::Endpoint(port) => write!(f, "(wait ≤30 s for http://127.0.0.1:{port}/)"),
            Wait::Master(name) => {
                write!(
                    f,
                    "(wait ≤120 s for {name}'s worker to list their Master running)"
                )
            }
            Wait::Tailnet { id, served: true } => {
                write!(f, "(wait ≤60 s for the Tailscale plugin to serve {id})")
            }
            Wait::Tailnet { id, served: false } => {
                write!(
                    f,
                    "(wait ≤60 s for the Tailscale plugin to stop serving {id})"
                )
            }
        }
    }
}

/// The tailnet address an instance on `port` gets: on an explicit host (the
/// tailnet node's, while the Tailscale plugin reports it), or on the host of
/// the owner's own app address, with the same scheme.
pub fn public_url(owner: Option<&str>, host: Option<&str>, port: u16) -> Result<String> {
    if let Some(host) = host {
        ensure!(
            !host.is_empty() && !host.contains(['/', ':', ' ']),
            "--tailnet-host takes a bare host name"
        );
        return Ok(format!("wss://{host}:{port}/v1"));
    }
    let Some(owner) = owner else {
        bail!(
            "Your worker knows no app endpoint address to take the host from; pass \
             --tailnet-host HOST.ts.net"
        );
    };
    let (scheme, rest) = owner
        .split_once("://")
        .context("public_url has no scheme")?;
    let authority = rest.split('/').next().unwrap_or_default();
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    ensure!(!host.is_empty(), "public_url has no host");
    Ok(format!("{scheme}://{host}:{port}/v1"))
}

/// The web client's address for a `public_url`.
pub fn web_url(public_url: &str) -> String {
    vendetta_protocol::web_base(public_url).unwrap_or_else(|| public_url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailnet_url_keeps_the_owner_host_with_the_instance_port() {
        assert_eq!(
            public_url(Some("wss://arch.b.ts.net:8743/v1"), None, 8744).unwrap(),
            "wss://arch.b.ts.net:8744/v1"
        );
        assert_eq!(
            public_url(Some("wss://arch.b.ts.net/v1"), None, 8745).unwrap(),
            "wss://arch.b.ts.net:8745/v1"
        );
        assert_eq!(
            public_url(None, Some("h.ts.net"), 8744).unwrap(),
            "wss://h.ts.net:8744/v1"
        );
        assert!(public_url(None, None, 8744).is_err());
        assert!(public_url(None, Some("h:1"), 8744).is_err());
    }

    #[test]
    fn listening_reads_only_listen_sockets() {
        let table = "  sl  local_address rem_address   st\n\
            0: 0100007F:2227 00000000:0000 0A 0\n\
            1: 0100007F:2228 0100007F:1234 01 0\n";
        assert_eq!(listening(table), HashSet::from([0x2227]));
    }

    #[test]
    fn commands_show_quoted_words() {
        let command = Cmd::systemctl(["start", "a b"]);
        assert_eq!(command.to_string(), "systemctl --user start 'a b'");
        let command = Cmd::person("ana", ["pair"]);
        assert_eq!(command.to_string(), "vendetta person ana pair");
    }
}
