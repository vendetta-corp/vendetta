//! The machine an instance lives on: what can be observed without changing it,
//! and the one runner every command goes through.
//!
//! Tests replace both: `MUXSCOPE_INSTANCE_ROOT` roots every system path read
//! here under an owned directory, and `MUXSCOPE_INSTANCE_BIN` names a directory
//! whose `sudo` and `tailscale` stand in for the real ones.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The instance's workers: the scheduler, and the notify worker that runs
/// its plugins, the app endpoint's messaging among them.
pub(crate) const SERVICES: &[&str] = &["muxscope-schedule.service", "muxscope-notify.service"];

pub(crate) struct System {
    root: PathBuf,
    bin: Option<PathBuf>,
    /// The owner's `~/.local`, where their installed artifacts are.
    pub(crate) source: PathBuf,
}

impl System {
    pub(crate) fn from_environment() -> Result<System> {
        let root = std::env::var_os("MUXSCOPE_INSTANCE_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let bin = std::env::var_os("MUXSCOPE_INSTANCE_BIN").map(PathBuf::from);
        let source = match std::env::var_os("MUXSCOPE_INSTANCE_SOURCE") {
            Some(path) => PathBuf::from(path),
            None => {
                PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".local")
            }
        };
        ensure!(
            root.is_absolute() && source.is_absolute(),
            "Instance paths must be absolute"
        );
        Ok(System { root, bin, source })
    }

    /// A system path as this process reads it.
    pub(crate) fn path(&self, logical: &str) -> PathBuf {
        self.root.join(logical.trim_start_matches('/'))
    }

    fn program(&self, name: &str) -> PathBuf {
        match &self.bin {
            Some(bin) => bin.join(name),
            None => PathBuf::from(name),
        }
    }

    pub(crate) fn run(&self, command: &Cmd) -> Result<()> {
        println!("$ {command}");
        match command {
            Cmd::Sudo { args, tolerate } => {
                // As another user, the admin's folder is no place to start: it may not
                // be theirs to read, and a step like a podman build needs one it can.
                let status = Command::new(self.program("sudo"))
                    .args(args)
                    .current_dir("/")
                    .status()?;
                ensure!(status.success() || *tolerate, "sudo exited with {status}");
            }
            Cmd::Tailscale(args) => {
                let status = Command::new(self.program("sudo"))
                    .arg("tailscale")
                    .args(args)
                    .status()?;
                ensure!(status.success(), "tailscale exited with {status}");
            }
            Cmd::Pipe { tar, sudo } => {
                let mut source = Command::new("tar")
                    .args(tar)
                    .stdout(Stdio::piped())
                    .spawn()?;
                let stdout = source.stdout.take().context("tar has no stdout")?;
                let sink = Command::new(self.program("sudo"))
                    .args(sudo)
                    .current_dir("/")
                    .stdin(stdout)
                    .status();
                let made = source.wait()?;
                let sink = sink?;
                ensure!(made.success(), "tar -c exited with {made}");
                ensure!(sink.success(), "tar -x exited with {sink}");
            }
            Cmd::Wait(wait) => self.wait(wait)?,
        }
        Ok(())
    }

    /// A privileged read: its output, never printed as a step.
    pub(crate) fn sudo_read(&self, args: &[String]) -> Result<Option<String>> {
        let output = Command::new(self.program("sudo"))
            .args(args)
            .current_dir("/")
            .stderr(Stdio::null())
            .output()?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
    }

    /// Whether sudo runs without a password: what the worker, which has no
    /// terminal to ask on, needs.
    pub(crate) fn sudo_without_password(&self) -> Result<bool> {
        Ok(Command::new(self.program("sudo"))
            .args(["-n", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success())
    }

    /// Ask for the sudo password once, up front, unless sudo needs none:
    /// `sudo -v` asks even then where some sudoers entries need one.
    pub(crate) fn validate_sudo(&self) -> Result<()> {
        let quiet = Command::new(self.program("sudo"))
            .args(["-n", "true"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if quiet.success() {
            return Ok(());
        }
        let status = Command::new(self.program("sudo")).arg("-v").status()?;
        ensure!(status.success(), "sudo is needed to manage instances");
        Ok(())
    }

    fn wait(&self, wait: &Wait) -> Result<()> {
        let (limit, ready): (u64, Box<dyn Fn() -> bool>) = match wait {
            Wait::Bus { uid } => {
                let uid = uid.context("The user's uid is not known yet")?;
                (15, Box::new(move || self.bus(uid).unwrap_or(false)))
            }
            Wait::Endpoint(port) => {
                let port = *port;
                (30, Box::new(move || endpoint_up(port)))
            }
            Wait::Exit { uid } => {
                let uid = *uid;
                let ok = || self.processes(uid, None).is_empty();
                if poll(15, ok) {
                    return Ok(());
                }
                self.run(&Cmd::sudo(["pkill", "-KILL", "-U", &uid.to_string()]).tolerant())?;
                ensure!(poll(5, ok), "Processes of uid {uid} are still running");
                return Ok(());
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
        };
        ensure!(poll(limit, ready), "Gave up after {limit} s: {wait}");
        Ok(())
    }

    pub(crate) fn passwd(&self) -> Result<Vec<Passwd>> {
        Ok(read_lines(&self.path("/etc/passwd"))?
            .iter()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split(':').collect();
                (fields.len() >= 7).then(|| Passwd {
                    name: fields[0].into(),
                    uid: fields[2].parse().unwrap_or(u32::MAX),
                    gid: fields[3].parse().unwrap_or(u32::MAX),
                    home: fields[5].into(),
                })
            })
            .collect())
    }

    pub(crate) fn groups(&self) -> Result<Vec<Group>> {
        Ok(read_lines(&self.path("/etc/group"))?
            .iter()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split(':').collect();
                (fields.len() >= 4).then(|| Group {
                    name: fields[0].into(),
                    gid: fields[2].parse().unwrap_or(u32::MAX),
                    members: fields[3]
                        .split(',')
                        .filter(|member| !member.is_empty())
                        .map(str::to_owned)
                        .collect(),
                })
            })
            .collect())
    }

    pub(crate) fn subids(&self, file: &str) -> Result<Vec<Range>> {
        Ok(read_lines(&self.path(file))?
            .iter()
            .filter_map(|line| {
                let mut fields = line.split(':');
                Some(Range {
                    owner: fields.next()?.into(),
                    start: fields.next()?.parse().ok()?,
                    count: fields.next()?.parse().ok()?,
                })
            })
            .collect())
    }

    pub(crate) fn linger(&self, name: &str) -> bool {
        self.path(&format!("/var/lib/systemd/linger/{name}"))
            .exists()
    }

    /// Whether the user's manager has its bus. `/run/user/UID` is the
    /// user's alone (0700), so only a privileged read can tell.
    pub(crate) fn bus(&self, uid: u32) -> Result<bool> {
        Ok(self
            .sudo_read(&["test".into(), "-S".into(), format!("/run/user/{uid}/bus")])?
            .is_some())
    }

    /// The owner and mode of a path, without following a link.
    pub(crate) fn stat(&self, logical: &str) -> Option<(u32, u32)> {
        let meta = fs::symlink_metadata(self.path(logical)).ok()?;
        Some((self.file_uid(meta.uid()), meta.mode() & 0o7777))
    }

    /// A file's owner. Under a test root the stand-in cannot chown, so the
    /// test user's files read as the uid its last `useradd` recorded.
    fn file_uid(&self, uid: u32) -> u32 {
        if self.root == Path::new("/") || uid != muxscope_protocol::process::uid() {
            return uid;
        }
        fs::read_to_string(self.path("/.stand-in-file-owner"))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(uid)
    }

    /// What no step may act on: root, the owner, system users.
    pub(crate) fn safety(&self) -> Result<Safety> {
        let owner_uid = muxscope_protocol::process::uid();
        let owner_name = self
            .passwd()?
            .into_iter()
            .find(|user| user.uid == owner_uid)
            .map(|user| user.name)
            .or_else(|| std::env::var("USER").ok().filter(|name| !name.is_empty()));
        let uid_min = read_lines(&self.path("/etc/login.defs"))?
            .iter()
            .find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next() == Some("UID_MIN")).then(|| words.next()?.parse().ok())?
            })
            .unwrap_or(1000);
        Ok(Safety {
            owner_uid,
            owner_name,
            uid_min,
        })
    }

    pub(crate) fn exists(&self, logical: &str) -> bool {
        fs::symlink_metadata(self.path(logical)).is_ok()
    }

    /// Processes whose real uid is `uid`; with `argv`, only those whose
    /// command line ends with it.
    pub(crate) fn processes(&self, uid: u32, argv: Option<&[&str]>) -> Vec<u32> {
        let Ok(entries) = fs::read_dir(self.path("/proc")) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| {
                let status = fs::read_to_string(self.path(&format!("/proc/{pid}/status")))
                    .unwrap_or_default();
                let real = status
                    .lines()
                    .find_map(|line| line.strip_prefix("Uid:"))
                    .and_then(|ids| ids.split_whitespace().next()?.parse::<u32>().ok());
                if real != Some(uid) {
                    return false;
                }
                let Some(argv) = argv else { return true };
                let cmdline =
                    fs::read(self.path(&format!("/proc/{pid}/cmdline"))).unwrap_or_default();
                let words: Vec<&[u8]> = cmdline
                    .split(|byte| *byte == 0)
                    .filter(|word| !word.is_empty())
                    .collect();
                words.len() >= argv.len()
                    && words[words.len() - argv.len()..]
                        .iter()
                        .zip(argv)
                        .all(|(word, want)| *word == want.as_bytes())
            })
            .collect()
    }

    /// Mount points at or under `logical`.
    pub(crate) fn mounts_under(&self, logical: &str) -> Vec<String> {
        let info = fs::read_to_string(self.path("/proc/self/mountinfo")).unwrap_or_default();
        info.lines()
            .filter_map(|line| line.split(' ').nth(4))
            .filter(|point| *point == logical || point.starts_with(&format!("{logical}/")))
            .map(str::to_owned)
            .collect()
    }

    /// Top-level entries of `/tmp` and `/var/tmp` owned by `uid`.
    pub(crate) fn temporary_files(&self, uid: u32) -> Vec<String> {
        let mut found = Vec::new();
        for directory in ["/tmp", "/var/tmp"] {
            let Ok(entries) = fs::read_dir(self.path(directory)) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry
                    .metadata()
                    .is_ok_and(|meta| self.file_uid(meta.uid()) == uid)
                {
                    found.push(format!(
                        "{directory}/{}",
                        entry.file_name().to_string_lossy()
                    ));
                }
            }
        }
        found.sort();
        found
    }

    pub(crate) fn listening_ports(&self) -> HashSet<u16> {
        let mut ports = HashSet::new();
        for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
            ports.extend(listening(
                &fs::read_to_string(self.path(file)).unwrap_or_default(),
            ));
        }
        ports
    }

    pub(crate) fn serve_status(&self) -> Result<Serve> {
        let output = Command::new(self.program("tailscale"))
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

fn read_lines(path: &Path) -> Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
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

/// The users and uids no instance step may name.
#[derive(Debug, Clone)]
pub(crate) struct Safety {
    pub(crate) owner_uid: u32,
    pub(crate) owner_name: Option<String>,
    /// `UID_MIN` from login.defs: below it are system users.
    pub(crate) uid_min: u32,
}

impl Safety {
    pub(crate) fn check_name(&self, name: &str) -> Result<(), String> {
        if self.owner_name.as_deref() == Some(name) {
            return Err(format!(
                "{name} is you; an instance is another person's user"
            ));
        }
        Ok(())
    }

    pub(crate) fn check_uid(&self, uid: u32) -> Result<(), String> {
        if uid == 0 {
            return Err("uid 0 is root; refusing".into());
        }
        if uid == self.owner_uid {
            return Err(format!("uid {uid} is yours; refusing"));
        }
        if uid < self.uid_min {
            return Err(format!(
                "uid {uid} is a system user's (below UID_MIN {}); refusing",
                self.uid_min
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Passwd {
    pub(crate) name: String,
    pub(crate) uid: u32,
    pub(crate) gid: u32,
    pub(crate) home: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub(crate) name: String,
    pub(crate) gid: u32,
    pub(crate) members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Range {
    pub(crate) owner: String,
    pub(crate) start: u64,
    pub(crate) count: u64,
}

impl Range {
    pub(crate) fn end(&self) -> u64 {
        self.start + self.count
    }

    pub(crate) fn overlaps(&self, other: &Range) -> bool {
        self.start < other.end() && other.start < self.end()
    }

    /// As `usermod --add-subuids` writes it: first-last.
    pub(crate) fn span(&self) -> String {
        format!("{}-{}", self.start, self.end() - 1)
    }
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

/// One step's command, shown exactly as it runs.
#[derive(Debug, Clone)]
pub(crate) enum Cmd {
    Sudo {
        args: Vec<String>,
        tolerate: bool,
    },
    /// `sudo tailscale …`: changing what tailscale serves needs root unless
    /// the owner is its operator, which Muxscope never sets.
    Tailscale(Vec<String>),
    /// The owner's `tar -c` into a `sudo … tar -x`.
    Pipe {
        tar: Vec<String>,
        sudo: Vec<String>,
    },
    Wait(Wait),
}

impl Cmd {
    pub(crate) fn sudo<I: IntoIterator<Item = S>, S: Into<String>>(args: I) -> Cmd {
        Cmd::Sudo {
            args: args.into_iter().map(Into::into).collect(),
            tolerate: false,
        }
    }

    /// A best-effort command: its failure is shown, and the step's check decides.
    pub(crate) fn tolerant(self) -> Cmd {
        match self {
            Cmd::Sudo { args, .. } => Cmd::Sudo {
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
            Cmd::Sudo { args, .. } => write!(f, "sudo {}", join(args)),
            Cmd::Tailscale(args) => write!(f, "sudo tailscale {}", join(args)),
            Cmd::Pipe { tar, sudo } => write!(f, "tar {} | sudo {}", join(tar), join(sudo)),
            Cmd::Wait(wait) => write!(f, "{wait}"),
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
    Bus {
        uid: Option<u32>,
    },
    Endpoint(u16),
    /// No process of the uid, killing what is left after 15 s.
    Exit {
        uid: u32,
    },
    /// The Tailscale plugin serving target `id`'s port, or no longer
    /// serving it, after the worker tells it the targets changed.
    Tailnet {
        id: String,
        served: bool,
    },
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Wait::Bus { uid } => match uid {
                Some(uid) => write!(f, "(wait ≤15 s for /run/user/{uid}/bus)"),
                None => write!(f, "(wait ≤15 s for /run/user/UID/bus)"),
            },
            Wait::Endpoint(port) => write!(f, "(wait ≤30 s for http://127.0.0.1:{port}/)"),
            Wait::Exit { uid } => write!(
                f,
                "(wait ≤15 s for uid {uid}'s processes to end, then sudo pkill -KILL -U {uid})"
            ),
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

/// `sudo` arguments that run `argv` as `name`, in a fixed environment.
pub(crate) fn as_user(name: &str, uid: Option<u32>, argv: &[String]) -> Vec<String> {
    let home = format!("/home/{name}");
    let uid = uid.map_or("UID".to_owned(), |uid| uid.to_string());
    let lang = std::env::var("LANG")
        .ok()
        .filter(|lang| !lang.is_empty() && shown(lang) == *lang)
        .unwrap_or_else(|| "C.UTF-8".into());
    let mut args: Vec<String> = vec![
        "-u".into(),
        name.into(),
        "--".into(),
        "env".into(),
        "-i".into(),
        format!("HOME={home}"),
        format!("USER={name}"),
        format!("LOGNAME={name}"),
        format!("PATH={home}/.local/bin:/usr/local/bin:/usr/bin:/bin"),
        format!("LANG={lang}"),
        format!("XDG_RUNTIME_DIR=/run/user/{uid}"),
        format!("DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus"),
    ];
    args.extend(argv.iter().cloned());
    args
}

/// `sudo` arguments for the person's user manager.
pub(crate) fn user_systemctl(name: &str, verb: &[&str]) -> Vec<String> {
    let mut args = vec![
        "systemctl".to_owned(),
        "--user".into(),
        "-M".into(),
        format!("{name}@"),
    ];
    args.extend(verb.iter().map(|word| (*word).to_owned()));
    args
}

/// The owner's installed artifacts an instance gets, and their hashes.
#[derive(Debug, Clone)]
pub(crate) struct Artifacts {
    /// `muxscope`, `muxscope-messaging`, `muxscope-host-tmux`, `web`.
    pub(crate) hashes: BTreeMap<String, String>,
    /// The Claude Code version `~/.local/bin/claude` points at.
    pub(crate) claude: String,
    /// `muxscope --version` of the owner's binary.
    pub(crate) version: String,
}

pub(crate) const BINARIES: &[&str] = &[
    "muxscope",
    "muxscope-messaging",
    "muxscope-host-tmux",
    "muxscope-github",
];

impl Artifacts {
    pub(crate) fn find(source: &Path) -> Result<Artifacts> {
        let mut hashes = BTreeMap::new();
        for binary in BINARIES {
            let path = source.join("bin").join(binary);
            let bytes = fs::read(&path).with_context(|| {
                format!("{} is not installed; run install.sh first", path.display())
            })?;
            hashes.insert((*binary).to_owned(), digest(&bytes));
        }
        let web = source.join("share/muxscope/web");
        ensure!(
            web.join("index.html").is_file(),
            "The web client is not installed in {}",
            web.display()
        );
        hashes.insert("web".into(), tree_digest(&web)?);
        let link = source.join("bin/claude");
        let target = fs::read_link(&link)
            .with_context(|| format!("{} is not Claude Code's link", link.display()))?;
        let versions = source.join("share/claude/versions");
        let claude = target
            .strip_prefix(&versions)
            .ok()
            .and_then(|version| version.to_str())
            .filter(|version| !version.is_empty() && !version.contains('/'))
            .with_context(|| {
                format!(
                    "{} does not point into {}",
                    link.display(),
                    versions.display()
                )
            })?
            .to_owned();
        ensure!(
            versions.join(&claude).is_file(),
            "Claude Code {claude} is missing"
        );
        let output = Command::new(source.join("bin/muxscope"))
            .arg("--version")
            .output()?;
        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok(Artifacts {
            hashes,
            claude,
            version,
        })
    }

    /// The muxscope binary's short hash, which tells builds of one version apart.
    pub(crate) fn build(&self) -> String {
        short(&self.hashes["muxscope"])
    }
}

pub(crate) fn short(hash: &str) -> String {
    hash.trim_start_matches("sha256:")
        .chars()
        .take(12)
        .collect()
}

fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// A digest over a folder's relative paths and file contents, in order.
fn tree_digest(root: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    fn walk(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if fs::symlink_metadata(&path)?.is_dir() {
                walk(root, &path, files)?;
            } else {
                files.push(path.strip_prefix(root)?.to_owned());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    files.sort();
    let mut hasher = Sha256::new();
    for file in files {
        hasher.update(file.as_os_str().as_encoded_bytes());
        hasher.update([0]);
        hasher.update(Sha256::digest(fs::read(root.join(&file))?));
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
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
        let command = Cmd::sudo(["useradd", "--shell", "/bin/bash", "a b"]);
        assert_eq!(command.to_string(), "sudo useradd --shell /bin/bash 'a b'");
        let args = as_user("ana", Some(1001), &["true".into()]);
        assert!(args.contains(&"XDG_RUNTIME_DIR=/run/user/1001".to_owned()));
        assert_eq!(&args[..5], ["-u", "ana", "--", "env", "-i"]);
    }

    #[test]
    fn ranges_overlap_and_span() {
        let a = Range {
            owner: "a".into(),
            start: 100000,
            count: 65536,
        };
        let b = Range {
            owner: "b".into(),
            start: 165536,
            count: 65536,
        };
        assert!(!a.overlaps(&b));
        assert!(a.overlaps(&Range {
            start: 165535,
            ..b.clone()
        }));
        assert_eq!(b.span(), "165536-231071");
    }
}
