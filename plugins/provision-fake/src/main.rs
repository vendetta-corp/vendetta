//! `vendetta-provision-fake`: sandboxes as local process trees, for tests of
//! what the core does with a sandbox (docs/dev/sandboxes.md). No image and no
//! container runtime: a sandbox is the image's entrypoint run by bubblewrap in
//! its own user, PID, UTS, IPC, and mount namespaces over this host's read-only
//! root, its writable folders (`/home`, `/tmp`, an overlay on `/etc`) and
//! volumes in a scratch folder, `[sandboxes] runtime = "fake"`. An "image" is
//! the build context's programs and the environment its Dockerfile's sandbox
//! stage sets; `exec` joins its namespaces. Limits, networks,
//! users, and ownership are not modelled: those stay with the real runtimes'
//! tests. It can stand for a runtime with no root as well (`NO_ROOT_ENV`),
//! which holds the core to the contract such a one needs: what it is not told
//! it refuses. Every `VENDETTA_TEST_*` variable the core runs it with reaches the
//! sandbox, so a test's timers apply inside too.

mod disks;
mod image;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use vendetta_provision::{
    Argv, Bind, Call, Container, Description, Endpoint, ImageUser, Provisioner, Request, Spec,
    Stats, Status, VolumeInfo, bounded, ended::Ended, host::NOT_SUPPORTED,
};

/// The variable naming the scratch folder; else `XDG_STATE_HOME`'s
/// `vendetta-provision-fake`.
const ROOT_ENV: &str = "VENDETTA_PROVISION_FAKE_ROOT";
const BWRAP: &str = "bwrap";
/// The repository its images come from, for a host's runtime that pulls them;
/// it is then asked about no image.
const PULLS_ENV: &str = "VENDETTA_PROVISION_FAKE_PULLS";
/// The folder that stands for every registry: `push` puts images in it. While
/// it holds a file `refuses`, a push fails saying what that says.
const REGISTRY_ENV: &str = "VENDETTA_PROVISION_FAKE_REGISTRY";
/// Set, nothing in it is root's: the copied folders are read-only in the
/// sandbox, and `exec` as `root` runs in a container of the files' own, which
/// alone may write them; a sandbox's volumes share a disk with a size
/// (`disks.rs`), whose files nobody can give to another user.
const NO_ROOT_ENV: &str = "VENDETTA_PROVISION_FAKE_NO_ROOT";
/// The user, as `UID:GID`, that the images made here say they have.
const USER_ENV: &str = "VENDETTA_PROVISION_FAKE_USER";
/// Set, there is no room for one more container, as on a full disk.
const FULL_ENV: &str = "VENDETTA_PROVISION_FAKE_FULL";

struct FakeRunOnce<'a> {
    image: &'a str,
    entrypoint: &'a str,
    args: &'a [String],
    binds: &'a [Bind],
    volumes: &'a [vendetta_provision::Volume],
    network: bool,
    deadline: Duration,
}
const HOME: &str = "/home/agent";

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        ["enter", root, rest @ ..] => enter(Path::new(root), rest),
        ["build", root, tag, context, args] => {
            image::build(&Fake::at(root), tag, Path::new(context), args)
        }
        ["save", root, reference] => image::save(&Fake::at(root), reference),
        ["load", root] => image::load(&Fake::at(root)),
        ["push", root, reference] => image::push(&Fake::at(root), reference),
        ["pause", root, name] => Fake::at(root).pause(name, true),
        ["unpause", root, name] => Fake::at(root).pause(name, false),
        ["pull", reference] => Err(anyhow::anyhow!(
            "{reference}: the fake runtime has no registry; build the image here"
        )),
        _ => match Fake::new() {
            Ok(fake) => vendetta_provision::run(&fake),
            Err(error) => Err(error),
        },
    };
    if let Err(error) = result {
        eprintln!("vendetta-provision-fake: {error:#}");
        std::process::exit(1);
    }
}

pub struct Fake {
    pub root: PathBuf,
}

/// A container as created: its spec, the image it runs (its id, or the reference it was
/// pulled by), and the environment every process in it starts with.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Made {
    spec: Spec,
    image: String,
    env: Vec<(String, String)>,
}

/// A running container's first process (PID 1 inside), and its start time.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Running {
    pid: i32,
    started: u64,
}

impl Fake {
    fn new() -> Result<Self> {
        let root = match std::env::var_os(ROOT_ENV) {
            Some(root) => PathBuf::from(root),
            None => std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
                })
                .context("No XDG_STATE_HOME or HOME")?
                .join("vendetta-provision-fake"),
        };
        Ok(Self::at(root))
    }

    fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn container(&self, name: &str) -> PathBuf {
        self.root.join("containers").join(safe(name))
    }

    fn volume(&self, name: &str) -> PathBuf {
        self.root.join("volumes").join(safe(name))
    }

    fn made(&self, name: &str) -> Result<Option<Made>> {
        read_json(&self.container(name).join("made.json"))
    }

    fn running(&self, name: &str) -> Option<Running> {
        self.runs(name, "running.json")
    }

    /// The process `file` in the container's folder names, while it runs.
    fn runs(&self, name: &str, file: &str) -> Option<Running> {
        let running: Running = read_json(&self.container(name).join(file)).ok().flatten()?;
        (start_time(running.pid) == Some(running.started)).then_some(running)
    }

    fn status(&self, name: &str) -> Result<Option<Container>> {
        let Some(made) = self.made(name)? else {
            return Ok(None);
        };
        Ok(Some(Container {
            status: if self.container(name).join("paused").exists() {
                Status::Busy
            } else if self.running(name).is_some() {
                Status::Running
            } else {
                Status::Stopped
            },
            image: made.image,
            labels: made.spec.labels.into_iter().collect(),
            lost: false,
        }))
    }

    /// The image `reference`, pulled first by a runtime that pulls.
    fn image(&self, reference: &str) -> Result<image::Image> {
        if let Some(repository) = pulls() {
            image::pull(self, &repository, reference)?;
        }
        image::find(self, reference)?.with_context(|| format!("{reference}: image not known"))
    }

    /// Fails where the disk is full, so nothing can be made.
    fn has_room(&self) -> Result<()> {
        ensure!(
            std::env::var_os(FULL_ENV).is_none(),
            "creating container storage: no space left on device"
        );
        Ok(())
    }

    fn create(&self, spec: Spec) -> Result<()> {
        self.has_room()?;
        let folder = self.container(&spec.name);
        ensure!(
            !folder.join("made.json").exists(),
            "the container name {} is already in use",
            spec.name
        );
        let image = self.image(&spec.image)?;
        if no_root() {
            ensure!(
                spec.binds.is_empty(),
                "nothing of the caller's is here to mount"
            );
            ensure!(spec.user.uid != 0, "whom the image runs as was not said");
            ensure!(
                spec.arch == vendetta_provision::arch_name(std::env::consts::ARCH),
                "no machine here runs an image for {:?}",
                spec.arch
            );
            self.disk_check(spec.volumes.iter().map(|volume| &*volume.volume), spec.user)?;
        }
        let mut env = image.env.clone();
        env.extend(std::env::vars().filter(|(name, _)| name.starts_with("VENDETTA_TEST_")));
        env.push(("HOSTNAME".into(), spec.name.clone()));
        env.extend(spec.env.iter().cloned());
        for volume in spec.volumes.iter().filter(|_| !no_root()) {
            self.ensure_volume(&volume.volume, &[])?;
        }
        for part in ["layer/home", "layer/tmp", "layer/etc", "layer/etc-work"] {
            fs::create_dir_all(folder.join(part))?;
        }
        let made = Made {
            // Pulled, it is known by its reference alone.
            image: match pulls() {
                Some(_) => spec.image.clone(),
                None => image.id.clone(),
            },
            spec,
            env: dedup(env),
        };
        write_json(&folder.join("made.json"), &made)?;
        self.start(&made.spec.name)
    }

    fn ensure_volume(&self, name: &str, labels: &[(String, String)]) -> Result<()> {
        let folder = self.volume(name);
        if folder.join("labels.json").exists() {
            return Ok(());
        }
        fs::create_dir_all(folder.join("data"))?;
        let labels: BTreeMap<_, _> = labels.iter().cloned().collect();
        write_json(&folder.join("labels.json"), &labels)
    }

    /// Where volume `name`'s files are.
    fn volume_folder(&self, name: &str) -> Result<PathBuf> {
        if no_root() {
            self.disk_folder(name)
        } else {
            Ok(self.volume(name).join("data"))
        }
    }

    /// The copied folders, by where each is in the sandbox: empty at each start.
    fn copied(&self, made: &Made) -> Vec<(PathBuf, String)> {
        let folder = self.container(&made.spec.name).join("copied");
        let copied = made.spec.copied.iter().filter(|_| no_root()).enumerate();
        copied
            .map(|(at, path)| (folder.join(at.to_string()), path.clone()))
            .collect()
    }

    /// The container of the files' own: the image, and the copied folders to
    /// write; none of the sandbox's processes or volumes.
    fn start_files(&self, made: &Made, image: &Path) -> Result<()> {
        let folder = self.container(&made.spec.name);
        self.stop_files(&made.spec.name);
        let _ = remove_tree(&folder.join("copied"));
        let layer = folder.join("files");
        for part in ["home", "tmp", "etc", "etc-work"] {
            fs::create_dir_all(layer.join(part))?;
        }
        let mut command = Command::new(BWRAP);
        command.args(namespaces(Some(&made.spec.name)));
        command.args(self.root_args(&layer, image)?);
        for (from, to) in self.copied(made) {
            fs::create_dir_all(&from)?;
            command.arg("--bind").arg(from).arg(to);
        }
        environment(&mut command, &made.env);
        let log = fs::File::create(folder.join("files.log"))?;
        command
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        let entry = format!("echo '{STARTED} the files'; exec sleep infinity");
        let running = spawn(command, &["/bin/sh", "-c", &entry])?;
        in_its_root(&folder.join("files.log"), 0, running.pid)?;
        write_json(&folder.join("files.json"), &running)
    }

    fn stop_files(&self, name: &str) {
        if let Some(files) = self.runs(name, "files.json") {
            // SAFETY: PID 1 of the files' container, checked by its start time.
            unsafe { libc::kill(files.pid, libc::SIGKILL) };
        }
        let _ = fs::remove_file(self.container(name).join("files.json"));
    }

    fn start(&self, name: &str) -> Result<()> {
        if self.running(name).is_some() {
            return Ok(());
        }
        let made = self
            .made(name)?
            .with_context(|| format!("no such container: {name}"))?;
        let image = self.image(&made.image)?;
        let folder = self.container(name);
        if no_root() {
            if let Some(volume) = made.spec.volumes.first() {
                self.disk_clean(&volume.volume)?;
            }
            self.start_files(&made, &image.dir)?;
        }
        let mut command = Command::new(BWRAP);
        command.args(namespaces(Some(name)));
        command.args(self.root_args(&folder.join("layer"), &image.dir)?);
        for volume in &made.spec.volumes {
            command
                .arg("--bind")
                .arg(self.volume_folder(&volume.volume)?)
                .arg(&volume.path);
        }
        for (from, to) in self.copied(&made) {
            command.arg("--ro-bind").arg(from).arg(to);
        }
        binds(&mut command, &made.spec.binds);
        command.arg("--chdir").arg(&made.spec.workdir);
        environment(&mut command, &made.env);
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("log"))?;
        let before = log.metadata()?.len();
        command
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        let running = spawn(command, &["/bin/sh", "-c", ENTRY])?;
        in_its_root(&folder.join("log"), before, running.pid)?;
        write_json(&folder.join("running.json"), &running)
    }

    /// The writable folders over this host's read-only root, the image's
    /// programs, and its user `agent`, this user's ids here.
    fn root_args(&self, layer: &Path, image: &Path) -> Result<Vec<String>> {
        let path = |path: &Path| path.display().to_string();
        let mut args: Vec<String> = ["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]
            .map(str::to_owned)
            .to_vec();
        args.extend(["--bind".into(), path(&layer.join("tmp")), "/tmp".into()]);
        // The image's home is the layer's; this host's other homes stay visible,
        // read-only, so agents' CLIs installed there run.
        args.extend(["--tmpfs".into(), "/home".into()]);
        if let Ok(entries) = fs::read_dir("/home") {
            for entry in entries.flatten() {
                let host = entry.path();
                if host != Path::new(HOME) && host.is_dir() {
                    args.extend(["--ro-bind".into(), path(&host), path(&host)]);
                }
            }
        }
        args.extend(["--bind".into(), path(&layer.join("home")), HOME.into()]);
        // What an image's root makes under /run (proxies' folders copied in), anyone may here.
        args.extend([
            "--perms".into(),
            "1777".into(),
            "--tmpfs".into(),
            "/run".into(),
        ]);
        args.extend(
            [
                "--ro-bind-try",
                "/run/systemd/resolve",
                "/run/systemd/resolve",
            ]
            .map(str::to_owned),
        );
        args.extend([
            "--perms".into(),
            "0700".into(),
            "--dir".into(),
            "/run/vendetta-link".into(),
        ]);
        // The image's /etc/gitconfig, its own: a host's (a CI runner has one) is
        // root's, which no one here may write over.
        let gitconfig = layer.join("etc/gitconfig");
        if !gitconfig.exists() {
            fs::create_dir_all(layer.join("etc"))?;
            fs::write(&gitconfig, "")?;
        }
        args.extend([
            "--overlay-src".into(),
            "/etc".into(),
            "--overlay".into(),
            path(&layer.join("etc")),
            path(&layer.join("etc-work")),
            "/etc".into(),
        ]);
        // SAFETY: getuid and getgid read no memory.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        for (file, line) in [
            ("passwd", format!("agent:x:{uid}:{gid}::{HOME}:/bin/bash\n")),
            ("group", format!("agent:x:{gid}:\n")),
        ] {
            let host = fs::read_to_string(Path::new("/etc").join(file)).unwrap_or_default();
            let kept: String = host
                .lines()
                .filter(|entry| !entry.starts_with("agent:"))
                .map(|entry| format!("{entry}\n"))
                .collect();
            fs::write(layer.join(file), kept + &line)?;
            args.extend([
                "--ro-bind".into(),
                path(&layer.join(file)),
                format!("/etc/{file}"),
            ]);
        }
        args.extend([
            "--ro-bind".into(),
            path(&image.join("bin")),
            "/usr/local/bin".into(),
        ]);
        Ok(args)
    }

    /// `pause ROOT NAME` and `unpause ROOT NAME`: every process of a running
    /// container stopped or continued, as a runtime's freezer does.
    fn pause(&self, name: &str, paused: bool) -> Result<()> {
        let running = self
            .running(name)
            .with_context(|| format!("container {name} is not running"))?;
        let marker = self.container(name).join("paused");
        if paused {
            fs::write(&marker, "")?;
        }
        for pid in namespace_pids(running.pid) {
            // SAFETY: a plain signal to a process of this sandbox.
            unsafe { libc::kill(pid, if paused { libc::SIGSTOP } else { libc::SIGCONT }) };
        }
        if !paused {
            let _ = fs::remove_file(&marker);
        }
        Ok(())
    }

    fn stop(&self, name: &str, deadline: Duration) -> Result<()> {
        let started = Instant::now();
        ensure!(self.made(name)?.is_some(), "no such container: {name}");
        self.stop_files(name);
        let Some(running) = self.running(name) else {
            return Ok(());
        };
        // Its processes get SIGTERM, as a runtime's stop sends; past the
        // grace period, PID 1 inside goes and the kernel takes the rest.
        let _ = fs::remove_file(self.container(name).join("paused"));
        let inside = namespace_pids(running.pid);
        for pid in &inside {
            // SAFETY: a plain signal to a process of this sandbox.
            unsafe { libc::kill(*pid, libc::SIGCONT) };
            if *pid != running.pid {
                // SAFETY: a plain signal to a process of this sandbox.
                unsafe { libc::kill(*pid, libc::SIGTERM) };
            }
        }
        let gone = |grace: Duration| {
            let end = Instant::now() + grace;
            while Instant::now() < end {
                if start_time(running.pid) != Some(running.started) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end
            && namespace_pids(running.pid)
                .iter()
                .any(|pid| *pid != running.pid)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        // SAFETY: PID 1 of this sandbox, checked by its start time above.
        unsafe { libc::kill(running.pid, libc::SIGKILL) };
        let stopped = gone(
            deadline
                .saturating_sub(started.elapsed())
                .max(Duration::from_secs(10)),
        );
        let _ = fs::OpenOptions::new()
            .append(true)
            .open(self.container(name).join("log"))
            .and_then(|mut log| {
                use std::io::Write;
                writeln!(log, "provision-fake: stop took {:?}", started.elapsed())
            });
        ensure!(stopped, "{name} did not stop");
        let _ = fs::remove_file(self.container(name).join("running.json"));
        Ok(())
    }

    fn remove(&self, name: &str, force: bool, deadline: Duration) -> Result<()> {
        ensure!(self.made(name)?.is_some(), "no such container: {name}");
        if self.running(name).is_some() {
            ensure!(force, "{name} is running: stop it first or force");
            self.stop(name, deadline)?;
        }
        self.stop_files(name);
        // Its output stays beside, for a failed test to show.
        let folder = self.container(name);
        let _ = fs::create_dir_all(self.root.join("logs"));
        let _ = fs::rename(folder.join("log"), self.root.join("logs").join(safe(name)));
        remove_tree(&folder)
    }

    /// `command` inside a running container, as `enter` runs it.
    fn enter_command(
        &self,
        name: &str,
        root: bool,
        workdir: Option<&Path>,
        terminal: Option<&[(String, String)]>,
        command: &[String],
    ) -> Vec<String> {
        let mut argv = vec![
            self_path(),
            "enter".into(),
            self.root.display().to_string(),
            name.into(),
        ];
        if let Some(workdir) = workdir {
            argv.extend(["--workdir".into(), workdir.display().to_string()]);
        }
        if root {
            argv.push("--root".into());
        }
        if let Some(env) = terminal {
            argv.push("--terminal".into());
            for (key, value) in env {
                argv.extend(["--env".into(), format!("{key}={value}")]);
            }
        }
        argv.push("--".into());
        argv.extend(command.iter().cloned());
        argv
    }

    fn run_once(&self, run: FakeRunOnce<'_>) -> Result<vendetta_provision::Ran> {
        let FakeRunOnce {
            image,
            entrypoint,
            args,
            binds: bind_list,
            volumes,
            network,
            deadline,
        } = run;
        self.has_room()?;
        let found = self.image(image)?;
        let scratch = self.root.join("runs").join(std::process::id().to_string());
        for part in ["home", "tmp", "etc", "etc-work"] {
            fs::create_dir_all(scratch.join(part))?;
        }
        let mut command = Command::new(BWRAP);
        command.args(namespaces(None));
        if !network {
            command.arg("--unshare-net");
        }
        command.args(self.root_args(&scratch, &found.dir)?);
        for volume in volumes {
            if !no_root() {
                self.ensure_volume(&volume.volume, &[])?;
            }
            command
                .arg("--bind")
                .arg(self.volume_folder(&volume.volume)?)
                .arg(&volume.path);
        }
        binds(&mut command, bind_list);
        command.arg("--chdir").arg(HOME);
        let mut env = found.env.clone();
        env.extend(std::env::vars().filter(|(name, _)| name.starts_with("VENDETTA_TEST_")));
        environment(&mut command, &dedup(env));
        let ended = Ended::new();
        let mut run = vec![entrypoint.to_owned()];
        run.extend_from_slice(args);
        command
            .args(["--", "/bin/sh", "-c", ONCE, "sh"])
            .args(ended.wrap(&run));
        let ran = bounded(command, deadline);
        let _ = remove_tree(&scratch);
        ended.read(ran?)
    }

    fn stats(&self, running: &[String], sized: &[String]) -> HashMap<String, Stats> {
        let mut found: HashMap<String, Stats> = HashMap::new();
        let ticks = clock_ticks();
        let sample = |pid: i32| -> (u64, u64) {
            namespace_pids(pid)
                .into_iter()
                .map(|pid| (cpu_ticks(pid).unwrap_or(0), rss(pid).unwrap_or(0)))
                .fold((0, 0), |(a, b), (c, d)| (a + c, b + d))
        };
        let pids: Vec<(String, i32, u64)> = running
            .iter()
            .filter_map(|name| {
                let pid = self.running(name)?.pid;
                Some((name.clone(), pid, sample(pid).0))
            })
            .collect();
        let window = Duration::from_millis(250);
        if !pids.is_empty() {
            std::thread::sleep(window);
        }
        let total = memory_total();
        for (name, pid, before) in pids {
            let (after, memory) = sample(pid);
            let limit = self
                .made(&name)
                .ok()
                .flatten()
                .and_then(|made| vendetta_provision::size(&format!("{}B", made.spec.memory)))
                .unwrap_or(total);
            found.insert(
                name,
                Stats {
                    cpu: Some(after.saturating_sub(before) as f64 / ticks / window.as_secs_f64()),
                    memory: Some(memory),
                    memory_limit: Some(limit),
                    disk: None,
                },
            );
        }
        for name in sized {
            let layer = self.container(name).join("layer");
            if layer.exists() {
                found.entry(name.clone()).or_default().disk = Some(tree_size(&layer));
            }
        }
        found
    }
}

/// Waits until the sandbox of `pid` said in its log, past what was there `before`, that it is up:
/// until then bwrap is still changing its root, and a command run in it finds no programs.
fn in_its_root(log: &Path, before: u64, pid: i32) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let alive = start_time(pid).is_some();
        let said = fs::read(log)?;
        let said = String::from_utf8_lossy(said.get(before as usize..).unwrap_or_default());
        if said.contains(STARTED) {
            return Ok(());
        }
        ensure!(alive, "The sandbox exited at once: {}", said.trim());
        ensure!(
            Instant::now() < deadline,
            "The sandbox did not come up: {}",
            said.trim()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What [`ENTRY`] says first.
const STARTED: &str = "provision-fake: started as";
/// What PID 1 inside runs: the image's own setup, then its entrypoint.
const ENTRY: &str = r#"set -e
echo "provision-fake: started as $(id -u) in $PWD"
mkdir -p "$HOME/.claude" "$HOME/.local/state" "$HOME/.local/share"
ln -sfn .local/state/gemini "$HOME/.gemini"
ln -sfn .local/share/gitconfig "$HOME/.gitconfig"
ln -sfn .local/share/projects "$HOME/projects"
printf '[include]\n\tpath = /run/vendetta-git/gitconfig\n\tpath = /run/vendetta-providers/gitconfig\n' > /etc/gitconfig
/usr/local/bin/vendetta-entrypoint && code=0 || code=$?
echo "provision-fake: the entrypoint exited $code"
kill -KILL -1 2>/dev/null
exit $code
"#;

/// What PID 1 inside a throwaway run runs: the entrypoint, then the end of
/// whatever it left running, as a container's end is.
const ONCE: &str = r#""$@" && code=0 || code=$?
kill -KILL -1 2>/dev/null
exit $code
"#;

fn pulls() -> Option<String> {
    std::env::var(PULLS_ENV).ok()
}

fn no_root() -> bool {
    std::env::var_os(NO_ROOT_ENV).is_some()
}

/// The images' user: this one, unless a test names another.
fn image_user() -> Result<ImageUser> {
    let Ok(named) = std::env::var(USER_ENV) else {
        // SAFETY: getuid and getgid read no memory.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        return Ok(ImageUser { uid, gid });
    };
    let (uid, gid) = named.split_once(':').context("UID:GID")?;
    Ok(ImageUser {
        uid: uid.parse()?,
        gid: gid.parse()?,
    })
}

/// Whether `user` of an `exec` is `root`, the one there may be.
fn as_root(user: Option<&str>) -> Result<bool> {
    match user {
        None => Ok(false),
        Some("root") => Ok(true),
        Some(other) => bail!("{other}: only the image's user and root run commands"),
    }
}

/// Starts `command`, bwrap's, with `words` as the container's PID 1.
fn spawn(mut command: Command, words: &[&str]) -> Result<Running> {
    let (reader, writer) = pipe()?;
    command.args(["--info-fd", "3", "--"]).args(words);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(writer, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::setsid();
            Ok(())
        });
    }
    let _bwrap = command.spawn().context("Run bwrap")?;
    // SAFETY: the writer is ours; the child holds its own copy.
    unsafe { libc::close(writer) };
    let pid = info_pid(reader).context("bwrap gave no child pid")?;
    let started = start_time(pid).context("The container exited at once")?;
    Ok(Running { pid, started })
}

/// Whether `request` is about images the runtime holds, which only the one
/// that builds or loads them is asked.
fn about_images(request: &Request) -> bool {
    matches!(
        request,
        Request::Image { .. }
            | Request::ImageLabel { .. }
            | Request::ImageTag { .. }
            | Request::ImageRemove { .. }
            | Request::Images
            | Request::BuildCommand { .. }
            | Request::PullCommand { .. }
            | Request::SaveCommand { .. }
            | Request::LoadCommand
            | Request::PushCommand { .. }
    )
}

impl Provisioner for Fake {
    fn call(&self, call: Call) -> Result<Value> {
        let deadline = call.deadline();
        let null = || Value::Null;
        ensure!(
            pulls().is_none() || !about_images(&call.request),
            "{}: a runtime that pulls its images is asked about none",
            call.request.method()
        );
        Ok(match call.request {
            Request::Setup { .. } => null(),
            Request::ImageUser => json!(image_user()?),
            Request::Describe => json!(Description {
                os: "linux".into(),
                // One that only finds a machine for each image cannot say.
                arch: if no_root() {
                    String::new()
                } else {
                    vendetta_provision::arch_name(std::env::consts::ARCH)
                },
                pulls: pulls(),
                sizes: no_root(),
                ..Default::default()
            }),
            Request::Containers { names } => {
                let mut found = HashMap::new();
                for name in names {
                    if let Some(container) = self.status(&name)? {
                        found.insert(name, container);
                    }
                }
                json!(found)
            }
            Request::Prepare { image, .. } => {
                self.run_once(FakeRunOnce {
                    image: &image,
                    entrypoint: "/bin/sh",
                    args: &["-c".into(), "exit 0".into()],
                    binds: &[],
                    volumes: &[],
                    network: false,
                    deadline,
                })?
                .checked("Trying the image")?;
                null()
            }
            Request::Create { spec } => {
                self.create(spec)?;
                null()
            }
            Request::Start { name } => {
                self.start(&name)?;
                null()
            }
            Request::Stop { name } => {
                self.stop(&name, deadline)?;
                null()
            }
            Request::Remove { name, force } => {
                self.remove(&name, force, deadline)?;
                null()
            }
            Request::VolumeCreate {
                name,
                labels,
                group,
                size,
                user,
            } if no_root() => {
                self.disk_volume_create(&name, labels, &group, size, user)?;
                null()
            }
            Request::VolumeGrow { name, size } if no_root() => {
                self.disk_volume_grow(&name, size)?;
                null()
            }
            Request::Volume { name } if no_root() => json!(self.disk_volume(&name)?),
            Request::VolumeRemove { name } if no_root() => {
                self.disk_volume_remove(&name)?;
                null()
            }
            Request::VolumeCreate { size: Some(_), .. } | Request::VolumeGrow { .. } => {
                bail!("{NOT_SUPPORTED}: its volumes have no size")
            }
            Request::VolumeCreate { name, labels, .. } => {
                self.ensure_volume(&name, &labels)?;
                null()
            }
            Request::Volume { name } => {
                let labels: Option<BTreeMap<String, String>> =
                    read_json(&self.volume(&name).join("labels.json"))?;
                json!(labels.map(|labels| VolumeInfo { labels, user: None }))
            }
            Request::VolumeRemove { name } => {
                let folder = self.volume(&name);
                ensure!(folder.exists(), "no such volume: {name}");
                remove_tree(&folder)?;
                null()
            }
            Request::Image { reference } => json!(
                image::find(self, &reference)?
                    .map(|found| vendetta_provision::ImageInfo { id: found.id })
            ),
            Request::ImageLabel { reference, label } => {
                let found = image::find(self, &reference)?
                    .with_context(|| format!("{reference}: no such image"))?;
                json!(found.labels.get(&label).cloned().unwrap_or_default())
            }
            Request::ImageTag { source, target } => {
                image::tag(self, &source, &target)?;
                null()
            }
            Request::ImageRemove { reference } => {
                image::remove(self, &reference)?;
                null()
            }
            Request::Images => json!(image::list(self)?),
            Request::RunOnce {
                image,
                entrypoint,
                args,
                binds,
                volumes,
                network,
                user,
                arch,
            } => {
                if no_root() {
                    ensure!(!arch.is_empty(), "the image's architecture was not said");
                    self.disk_check(volumes.iter().map(|volume| &*volume.volume), user)?;
                }
                json!(self.run_once(FakeRunOnce {
                    image: &image,
                    entrypoint: &entrypoint,
                    args: &args,
                    binds: &binds,
                    volumes: &volumes,
                    network,
                    deadline,
                })?)
            }
            Request::Exec {
                name,
                user,
                workdir,
                command,
            } => {
                let root = as_root(user.as_deref())?;
                let ended = Ended::new();
                let command = ended.wrap(&command);
                let argv = self.enter_command(&name, root, workdir.as_deref(), None, &command);
                let mut process = Command::new(&argv[0]);
                process.args(&argv[1..]);
                json!(ended.read(bounded(process, deadline)?)?)
            }
            Request::ExecCommand {
                name,
                user,
                workdir,
                command,
                terminal,
                long_lived: _,
            } => json!(Argv {
                argv: self.enter_command(
                    &name,
                    as_root(user.as_deref())?,
                    workdir.as_deref(),
                    terminal.as_ref().map(|terminal| terminal.env.as_slice()),
                    &command
                ),
            }),
            Request::BuildCommand { tag, context, args } => json!(Argv {
                argv: vec![
                    self_path(),
                    "build".into(),
                    self.root.display().to_string(),
                    tag,
                    context.display().to_string(),
                    serde_json::to_string(&args)?,
                ],
            }),
            Request::PullCommand { reference } => json!(Argv {
                argv: vec![self_path(), "pull".into(), reference],
            }),
            Request::SaveCommand { reference } => json!(Argv {
                argv: vec![
                    self_path(),
                    "save".into(),
                    self.root.display().to_string(),
                    reference
                ],
            }),
            Request::LoadCommand => json!(Argv {
                argv: vec![self_path(), "load".into(), self.root.display().to_string()],
            }),
            Request::PushCommand { reference } => json!(Argv {
                argv: vec![
                    self_path(),
                    "push".into(),
                    self.root.display().to_string(),
                    reference
                ],
            }),
            Request::Endpoint => json!(Endpoint { socket: None }),
            Request::Stats { running, sized } => json!(self.stats(&running, &sized)),
        })
    }
}

/// `enter ROOT NAME [--workdir DIR] [--env K=V] [--terminal] [--root]... -- COMMAND...`:
/// runs COMMAND in a running container with its environment, and ends with
/// its code. Without `--terminal`, COMMAND ends when this process does, as a
/// runtime's exec ends when its client goes; a terminal's stays, as theirs do.
fn enter(root: &Path, words: &[&str]) -> Result<()> {
    let fake = Fake::at(root);
    let [name, rest @ ..] = words else {
        bail!("enter: no container named");
    };
    let made = fake
        .made(name)?
        .with_context(|| format!("no such container: {name}"))?;
    let mut running = fake
        .running(name)
        .with_context(|| format!("container {name} is not running"))?;
    let mut workdir = made.spec.workdir.clone();
    let mut env = made.env.clone();
    let mut terminal = false;
    let mut rest = rest;
    loop {
        match rest {
            ["--workdir", dir, tail @ ..] => {
                workdir = PathBuf::from(dir);
                rest = tail;
            }
            ["--env", pair, tail @ ..] => {
                let (key, value) = pair.split_once('=').context("--env takes K=V")?;
                env.push((key.into(), value.into()));
                rest = tail;
            }
            ["--terminal", tail @ ..] => {
                terminal = true;
                rest = tail;
            }
            ["--root", tail @ ..] => {
                // Whoever may write the copied folders, which is in their container.
                if let Some(files) = fake.runs(name, "files.json") {
                    running = files;
                    workdir = "/".into();
                }
                rest = tail;
            }
            ["--", tail @ ..] => {
                rest = tail;
                break;
            }
            _ => bail!("enter: expected -- before the command"),
        }
    }
    let [program, arguments @ ..] = rest else {
        bail!("enter: no command");
    };
    // bwrap nests the container's user namespace in one owning the rest: a
    // PID file descriptor joins them all at once, in the order the kernel needs.
    // SAFETY: pidfd_open takes a PID and flags and returns a descriptor of ours.
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, running.pid, 0) } as i32;
    ensure!(
        pidfd >= 0,
        "Open {name}'s PID 1: {}",
        std::io::Error::last_os_error()
    );
    ensure!(
        start_time(running.pid) == Some(running.started),
        "container {name} is not running"
    );
    let kinds = libc::CLONE_NEWUSER
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWUTS
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWNS;
    // SAFETY: a descriptor of ours; this process has one thread.
    ensure!(
        unsafe { libc::setns(pidfd, kinds) } == 0,
        "Join {name}'s namespaces: {}",
        std::io::Error::last_os_error()
    );
    let mut command = Command::new(program);
    command
        .args(arguments.iter())
        .env_clear()
        .envs(dedup(env))
        .current_dir(&workdir);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if !terminal {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            }
            Ok(())
        });
    }
    // Joining a PID namespace places only children in it.
    let status = command
        .spawn()
        .with_context(|| format!("Run {program} in {name}"))?
        .wait()?;
    use std::os::unix::process::ExitStatusExt;
    std::process::exit(
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
    );
}

fn namespaces(hostname: Option<&str>) -> Vec<String> {
    // SAFETY: getuid and getgid read no memory.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut args: Vec<String> = [
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--uid",
        &uid.to_string(),
        "--gid",
        &gid.to_string(),
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(name) = hostname {
        args.extend(["--hostname".into(), name.into()]);
    }
    args
}

fn binds(command: &mut Command, binds: &[Bind]) {
    for bind in binds {
        command
            .arg(if bind.read_only {
                "--ro-bind"
            } else {
                "--bind"
            })
            .arg(&bind.source)
            .arg(&bind.path);
    }
}

fn environment(command: &mut Command, env: &[(String, String)]) {
    command.arg("--clearenv");
    for (key, value) in env {
        command.arg("--setenv").arg(key).arg(value);
    }
}

/// The last value of each variable, in first-seen order.
fn dedup(env: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut order: Vec<String> = Vec::new();
    let mut values: HashMap<String, String> = HashMap::new();
    for (key, value) in env {
        if !values.contains_key(&key) {
            order.push(key.clone());
        }
        values.insert(key, value);
    }
    order
        .into_iter()
        .map(|key| {
            let value = values.remove(&key).unwrap_or_default();
            (key, value)
        })
        .collect()
}

fn safe(name: &str) -> String {
    name.replace(['/', ':'], "_")
}

fn self_path() -> String {
    std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| vendetta_provision::program_name("fake"))
}

fn pipe() -> Result<(i32, i32)> {
    let mut fds = [0; 2];
    // SAFETY: fds has room for both ends.
    ensure!(
        unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == 0,
        "pipe: {}",
        std::io::Error::last_os_error()
    );
    Ok((fds[0], fds[1]))
}

/// bwrap's `--info-fd` JSON: the PID of the sandbox's first process.
fn info_pid(reader: i32) -> Result<i32> {
    use std::os::fd::FromRawFd;
    // SAFETY: the reader is ours alone.
    let mut file = unsafe { fs::File::from_raw_fd(reader) };
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let info: Value = serde_json::from_str(&text).context("bwrap's info")?;
    info["child-pid"]
        .as_i64()
        .map(|pid| pid as i32)
        .context("no child-pid")
}

fn stat_fields(pid: i32) -> Option<Vec<String>> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = text.rsplit_once(')')?.1;
    Some(after.split_whitespace().map(str::to_owned).collect())
}

/// A live process's start time in clock ticks since boot (`/proc/PID/stat`
/// field 22); none for a zombie, whose container is down.
fn start_time(pid: i32) -> Option<u64> {
    let fields = stat_fields(pid)?;
    if fields.first().is_some_and(|state| state == "Z") {
        return None;
    }
    fields.get(19)?.parse().ok()
}

fn cpu_ticks(pid: i32) -> Option<u64> {
    let fields = stat_fields(pid)?;
    Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
}

fn rss(pid: i32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

fn clock_ticks() -> f64 {
    // SAFETY: sysconf reads no memory of ours.
    (unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).max(1) as f64
}

fn memory_total() -> u64 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
            line.split_whitespace().nth(1)?.parse::<u64>().ok()
        })
        .map(|kb| kb * 1024)
        .unwrap_or(0)
}

/// Every process in the PID namespace whose first process is `pid`.
fn namespace_pids(pid: i32) -> Vec<i32> {
    let Ok(target) = fs::read_link(format!("/proc/{pid}/ns/pid")) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .filter(|other| fs::read_link(format!("/proc/{other}/ns/pid")).is_ok_and(|ns| ns == target))
        .collect()
}

fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| tree_size(&entry.path()))
                .sum()
        })
        .unwrap_or(0)
}

/// Removes a folder a sandbox wrote, making each of its folders writable first:
/// tools inside leave read-only ones behind (Go's module cache does).
fn remove_tree(path: &Path) -> Result<()> {
    fn writable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    writable(&entry.path());
                }
            }
        }
    }
    if !path.exists() {
        return Ok(());
    }
    writable(path);
    fs::remove_dir_all(path).with_context(|| format!("Remove {}", path.display()))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).with_context(|| format!("Read {}", path.display()))?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        use std::io::Write;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}
