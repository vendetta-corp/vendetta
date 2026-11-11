//! The machine people live on: what can be observed without changing it,
//! and the one runner every command goes through. Nothing here needs root:
//! a person's workers are the admin's own user units, and what Tailscale
//! serves changes as its operator.
//!
//! Tests replace `systemctl` and `tailscale` with stand-ins in the directory
//! `MUXSCOPE_INSTANCE_BIN` names.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A person's two workers, as instances of the admin's template units.
pub(crate) const UNITS: &[&str] = &["muxscope-person-schedule@", "muxscope-person-notify@"];

/// The units of `name`'s workers.
pub(crate) fn units(name: &str) -> Vec<String> {
    UNITS
        .iter()
        .map(|unit| format!("{unit}{name}.service"))
        .collect()
}

pub(crate) struct System {
    bin: Option<PathBuf>,
}

impl System {
    pub(crate) fn from_environment() -> Result<System> {
        let bin = std::env::var_os("MUXSCOPE_INSTANCE_BIN").map(PathBuf::from);
        ensure!(
            bin.as_ref().is_none_or(|bin| bin.is_absolute()),
            "MUXSCOPE_INSTANCE_BIN must be absolute"
        );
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
                let mut command = Command::new(self.program("systemctl"));
                command.arg("--user");
                command
            }
            Program::Tailscale => Command::new(self.program("tailscale")),
            Program::Muxscope => {
                Command::new(std::env::current_exe().unwrap_or_else(|_| PathBuf::from("muxscope")))
            }
            Program::Podman(ref path) => Command::new(path),
        }
    }

    pub(crate) fn run(&self, command: &Cmd) -> Result<()> {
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
    pub(crate) fn active(&self, units: &[String]) -> bool {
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
    pub(crate) fn enabled(&self, unit: &str) -> bool {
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
        let user = crate::peers::identity::own_name();
        PathBuf::from("/var/lib/systemd/linger")
            .join(&user)
            .exists()
            || self.bin.is_some()
    }

    fn wait(&self, wait: &Wait) -> Result<()> {
        match wait {
            Wait::Master(name) => {
                ensure!(
                    poll(60, || super::master_listed(name)),
                    "Gave up after 60 s: {wait}"
                );
            }
            Wait::Endpoint(port) => {
                let port = *port;
                ensure!(poll(30, || endpoint_up(port)), "Gave up after 30 s: {wait}");
            }
            Wait::Tailnet { id, served } => {
                let client = muxscope_protocol::Client::connect(
                    &muxscope_protocol::socket_path()?,
                    "instance",
                )
                .context("The worker is not running")?;
                client.call("tailscale_sync", serde_json::json!({}))?;
                let deadline = Instant::now() + Duration::from_secs(60);
                loop {
                    if let Some(status) = crate::tailnet::read() {
                        match crate::tailnet::target(&status, id) {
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
                    ensure!(Instant::now() < deadline, "Gave up after 60 s: {wait}");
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

    pub(crate) fn serve_status(&self) -> Result<Serve> {
        let output = self
            .command(Program::Tailscale)
            .args(["serve", "status", "--json"])
            .stderr(Stdio::null())
            .output()
            .context("Run tailscale serve status")?;
        ensure!(
            output.status.success(),
            "tailscale serve status failed; is tailscale running?"
        );
        Serve::parse(&String::from_utf8_lossy(&output.stdout))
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
pub(crate) fn listening(table: &str) -> HashSet<u16> {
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
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_secs(1)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(b"GET / HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut start = [0; 5];
    stream.read_exact(&mut start).is_ok() && &start == b"HTTP/"
}

/// What `tailscale serve` publishes.
#[derive(Debug, Default)]
pub(crate) struct Serve {
    pub(crate) ports: HashSet<u16>,
    /// The `/` proxy target of each HTTPS port.
    pub(crate) proxies: HashMap<u16, String>,
}

impl Serve {
    pub(crate) fn parse(json: &str) -> Result<Serve> {
        let value: Value = if json.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(json).context("Parse tailscale serve status")?
        };
        let mut serve = Serve::default();
        if let Some(tcp) = value["TCP"].as_object() {
            serve
                .ports
                .extend(tcp.keys().filter_map(|port| port.parse::<u16>().ok()));
        }
        if let Some(web) = value["Web"].as_object() {
            for (host, site) in web {
                let Some(port) = host.rsplit(':').next().and_then(|p| p.parse().ok()) else {
                    continue;
                };
                serve.ports.insert(port);
                if let Some(proxy) = site["Handlers"]["/"]["Proxy"].as_str() {
                    serve.proxies.insert(port, proxy.to_owned());
                }
            }
        }
        Ok(serve)
    }
}

/// What a step runs.
#[derive(Debug, Clone)]
pub(crate) enum Program {
    /// `systemctl --user`: the admin's own user manager.
    Systemctl,
    /// `tailscale`, as its operator.
    Tailscale,
    /// This `muxscope`.
    Muxscope,
    /// The admin's Podman.
    Podman(PathBuf),
}

impl Program {
    fn name(&self) -> &'static str {
        match self {
            Program::Systemctl => "systemctl",
            Program::Tailscale => "tailscale",
            Program::Muxscope => "muxscope",
            Program::Podman(_) => "podman",
        }
    }
}

/// One step's command, shown exactly as it runs.
#[derive(Debug, Clone)]
pub(crate) enum Cmd {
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
    pub(crate) fn systemctl<I: IntoIterator<Item = S>, S: Into<String>>(args: I) -> Cmd {
        Cmd::Run {
            program: Program::Systemctl,
            args: strings(args),
            tolerate: false,
        }
    }

    pub(crate) fn tailscale<I: IntoIterator<Item = S>, S: Into<String>>(args: I) -> Cmd {
        Cmd::Run {
            program: Program::Tailscale,
            args: strings(args),
            tolerate: false,
        }
    }

    /// `muxscope person NAME …`: a command as the person's Muxscope.
    pub(crate) fn person<I: IntoIterator<Item = S>, S: Into<String>>(name: &str, args: I) -> Cmd {
        let mut all = vec!["person".to_owned(), name.to_owned()];
        all.extend(strings(args));
        Cmd::Run {
            program: Program::Muxscope,
            args: all,
            tolerate: false,
        }
    }

    pub(crate) fn podman<I: IntoIterator<Item = S>, S: Into<String>>(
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
pub(crate) enum Wait {
    Endpoint(u16),
    /// The Tailscale plugin serving target `id`'s port, or no longer
    /// serving it, after the worker tells it the targets changed.
    Tailnet {
        id: String,
        served: bool,
    },
    /// Their worker listing their Master.
    Master(String),
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Wait::Endpoint(port) => write!(f, "(wait ≤30 s for http://127.0.0.1:{port}/)"),
            Wait::Master(name) => {
                write!(f, "(wait ≤60 s for {name}'s worker to list their Master)")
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

/// The tailnet address an instance on `port` gets, from the owner's own
/// `public_url` (same scheme and host) or an explicit host.
pub(crate) fn public_url(owner: Option<&str>, host: Option<&str>, port: u16) -> Result<String> {
    if let Some(host) = host {
        ensure!(
            !host.is_empty() && !host.contains(['/', ':', ' ']),
            "--tailnet-host takes a bare host name"
        );
        return Ok(format!("wss://{host}:{port}/v1"));
    }
    let Some(owner) = owner else {
        bail!(
            "Your config has no [plugins.messaging.app] public_url; pass --tailnet-host HOST.ts.net"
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
pub(crate) fn web_url(public_url: &str) -> String {
    muxscope_protocol::web_base(public_url).unwrap_or_else(|| public_url.to_owned())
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
    fn serve_status_names_ports_and_proxies() {
        let serve = Serve::parse(
            r#"{"TCP":{"8743":{"HTTPS":true},"9000":{"TCPForward":"127.0.0.1:9"}},
               "Web":{"arch.b.ts.net:8743":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8743"}}}}}"#,
        )
        .unwrap();
        assert!(serve.ports.contains(&8743) && serve.ports.contains(&9000));
        assert_eq!(serve.proxies[&8743], "http://127.0.0.1:8743");
        assert!(Serve::parse("{}").unwrap().ports.is_empty());
        assert!(Serve::parse("").unwrap().ports.is_empty());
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
        assert_eq!(command.to_string(), "muxscope person ana pair");
    }
}
