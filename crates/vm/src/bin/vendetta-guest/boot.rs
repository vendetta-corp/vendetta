//! The guest's boot: the seed read into `/run/vendetta-guest`, the volumes
//! mounted, a sandbox's start, and a host's one enrollment.

use anyhow::{Context, Result, bail};
use std::{
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_vm::seed::{FILE, SERIAL, Seed};

const RUN: &str = "/run/vendetta-guest";
/// What `install` wrote: the image's environment and the image's kind.
pub const IMAGE_ENV: &str = "/etc/vendetta-guest/image.json";
pub const KIND: &str = "/etc/vendetta-guest/kind";
const ENROLLED: &str = "/var/lib/vendetta/enrolled";
/// The image's user: the sandbox's, and a host's worker's.
const USER: &str = "agent";
/// How long a disk may take to show up.
const DEVICE_WAIT: Duration = Duration::from_secs(30);

fn seed_copy() -> PathBuf {
    Path::new(RUN).join("seed.json")
}

fn sandbox_file() -> PathBuf {
    Path::new(RUN).join("sandbox.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SandboxStart {
    env: Vec<(String, String)>,
    workdir: Option<String>,
}

fn read_seed() -> Result<Seed> {
    let bytes = std::fs::read(seed_copy()).context("No seed read")?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn write_private(path: &Path, bytes: &[u8], owner: Option<(u32, u32)>) -> Result<()> {
    let partial = path.with_extension("partial");
    std::fs::write(&partial, bytes)?;
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))?;
    if let Some((uid, gid)) = owner {
        std::os::unix::fs::chown(&partial, Some(uid), Some(gid))?;
    }
    std::fs::rename(&partial, path)?;
    Ok(())
}

/// The agent's token, from the seed.
pub fn token() -> Result<String> {
    Ok(read_seed()?.token)
}

/// What every command the agent runs starts from: the image's environment,
/// then a sandbox's seed's.
pub fn command_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = std::fs::read(IMAGE_ENV)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if let Ok(seed) = read_seed() {
        env.extend(seed.env);
    }
    env
}

fn is_host() -> bool {
    std::fs::read_to_string(KIND).is_ok_and(|kind| kind.trim() == "host")
}

fn wait_device(serial: &str) -> Result<PathBuf> {
    let path = PathBuf::from(format!("/dev/disk/by-id/virtio-{serial}"));
    let deadline = Instant::now() + DEVICE_WAIT;
    while !path.exists() {
        if Instant::now() >= deadline {
            bail!("No disk with serial {serial} ({})", path.display());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(path)
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = vendetta_instance::command(program)
        .args(args)
        .status()
        .with_context(|| format!("Running {program}"))?;
    if !status.success() {
        bail!("{program} {} failed: {status}", args.join(" "));
    }
    Ok(())
}

/// `vendetta-seed.service`: everything the seed says, before the agent and
/// the sandbox or the host's worker start.
pub fn seed() -> Result<()> {
    std::fs::create_dir_all(RUN)?;
    std::fs::set_permissions(RUN, std::fs::Permissions::from_mode(0o755))?;
    let device = wait_device(SERIAL)?;
    let mount = Path::new(RUN).join("seed-disk");
    std::fs::create_dir_all(&mount)?;
    std::fs::set_permissions(&mount, std::fs::Permissions::from_mode(0o700))?;
    run(
        "mount",
        &[
            "-o",
            "ro,nodev,nosuid,noexec",
            &device.to_string_lossy(),
            &mount.to_string_lossy(),
        ],
    )?;
    let read = std::fs::read(mount.join(FILE));
    run("umount", &[&mount.to_string_lossy()])?;
    std::fs::remove_dir(&mount)?;
    let mut seed: Seed = serde_json::from_slice(&read.context("The seed disk has no seed")?)
        .context("A malformed seed")?;
    if Path::new(ENROLLED).exists() {
        seed.enroll = None;
    }
    write_private(&seed_copy(), &serde_json::to_vec(&seed)?, None)?;

    set_hostname(&seed.hostname)?;
    if let Err(error) = run("resize2fs", &["/dev/vda"]) {
        eprintln!("vendetta-guest: growing the root filesystem: {error:#}");
    }
    for volume in &seed.volumes {
        mount_volume(&volume.serial, Path::new(&volume.path))
            .with_context(|| format!("Mounting {} at {}", volume.serial, volume.path))?;
    }
    let (uid, gid, home) = vendetta_vm::agent::user_ids(USER)?;
    if is_host() {
        std::fs::create_dir_all("/home/.vendetta")?;
        if let Some(config) = &seed.config {
            let folder = Path::new(&home).join(".config/vendetta");
            let path = folder.join("config.toml");
            if !path.exists() {
                for dir in [Path::new(&home).join(".config"), folder.clone()] {
                    if !dir.exists() {
                        std::fs::create_dir(&dir)?;
                        std::os::unix::fs::chown(&dir, Some(uid), Some(gid))?;
                    }
                }
                write_private(&path, config.as_bytes(), Some((uid, gid)))?;
            }
        }
    } else {
        let start = SandboxStart {
            env: seed.env.clone(),
            workdir: seed.workdir.clone(),
        };
        write_private(
            &sandbox_file(),
            &serde_json::to_vec(&start)?,
            Some((uid, gid)),
        )?;
        if let Some(pids) = seed.pids {
            let tasks = format!("TasksMax={pids}");
            if let Err(error) = run(
                "systemctl",
                &[
                    "set-property",
                    "--runtime",
                    "vendetta-sandbox.service",
                    &tasks,
                ],
            ) {
                eprintln!("vendetta-guest: {error:#}");
            }
        }
    }
    Ok(())
}

fn set_hostname(name: &str) -> Result<()> {
    if name.is_empty() {
        return Ok(());
    }
    if unsafe { libc::sethostname(name.as_ptr().cast(), name.len()) } != 0 {
        return Err(std::io::Error::last_os_error()).context("sethostname");
    }
    std::fs::write("/etc/hostname", format!("{name}\n"))?;
    let hosts = std::fs::read_to_string("/etc/hosts").unwrap_or_default();
    let line = format!("127.0.1.1\t{name}");
    if !hosts.lines().any(|existing| existing == line) {
        let kept: Vec<&str> = hosts
            .lines()
            .filter(|existing| !existing.starts_with("127.0.1.1"))
            .collect();
        std::fs::write("/etc/hosts", format!("{}\n{line}\n", kept.join("\n")))?;
    }
    Ok(())
}

/// Mounts a volume at `path`; one still empty first gets what the image has
/// there, as a container runtime fills a new named volume.
fn mount_volume(serial: &str, path: &Path) -> Result<()> {
    let device = wait_device(serial)?;
    let device = device.to_string_lossy();
    let staging = Path::new(RUN).join("volume");
    std::fs::create_dir_all(&staging)?;
    run(
        "mount",
        &["-o", "nodev,nosuid", &device, &staging.to_string_lossy()],
    )?;
    let filled = (|| -> Result<()> {
        let empty = std::fs::read_dir(&staging)?
            .filter_map(Result::ok)
            .all(|entry| entry.file_name() == "lost+found");
        let has_files = path.is_dir() && std::fs::read_dir(path)?.next().is_some();
        if empty && has_files {
            run(
                "cp",
                &[
                    "-a",
                    &format!("{}/.", path.display()),
                    &format!("{}/", staging.display()),
                ],
            )?;
        }
        Ok(())
    })();
    run("umount", &[&staging.to_string_lossy()])?;
    std::fs::remove_dir(&staging)?;
    filled?;
    std::fs::create_dir_all(path)?;
    run(
        "mount",
        &["-o", "nodev,nosuid", &device, &path.to_string_lossy()],
    )
}

/// `vendetta-sandbox.service`, as the image's user: the entrypoint with the
/// image's environment, the seed's, in the seed's workdir.
pub fn sandbox() -> Result<()> {
    let start: SandboxStart = serde_json::from_slice(&std::fs::read(sandbox_file())?)?;
    let image: Vec<(String, String)> = std::fs::read(IMAGE_ENV)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut command = vendetta_instance::command("/usr/local/bin/vendetta-entrypoint");
    command.env_clear();
    for key in ["HOME", "USER", "LOGNAME", "SHELL", "INVOCATION_ID"] {
        if let Some(value) = vendetta_instance::var_os(key) {
            command.env(key, value);
        }
    }
    command.envs(image).envs(start.env);
    let home = vendetta_instance::var("HOME").unwrap_or_else(|_| "/".into());
    let workdir = start
        .workdir
        .filter(|dir| Path::new(dir).is_dir())
        .unwrap_or(home);
    command.current_dir(workdir);
    Err(command.exec()).context("Starting the entrypoint")
}

/// `vendetta-enroll.service`: the host's `vendetta coordinator join`, retried
/// while the network comes up, the code on its stdin (never an argv); once
/// joined, the code is gone from the copy.
pub fn enroll() -> Result<()> {
    let mut seed = read_seed()?;
    let Some(enroll) = seed.enroll.take() else {
        return Ok(());
    };
    let (uid, gid, home) = vendetta_vm::agent::user_ids(USER)?;
    let mut args = vec![
        "coordinator".to_owned(),
        "join".to_owned(),
        enroll.url.clone(),
        "-".to_owned(),
        "--name".to_owned(),
        enroll.worker_name.clone(),
    ];
    for tag in &enroll.tags {
        args.push("--tag".to_owned());
        args.push(tag.clone());
    }
    let runtime = format!("/run/user/{uid}");
    let mut tries = 0;
    loop {
        tries += 1;
        let mut command = vendetta_instance::command("/usr/local/bin/vendetta");
        command
            .args(&args)
            .env_clear()
            .env("HOME", &home)
            .env("USER", USER)
            .env("LOGNAME", USER)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .current_dir(&home)
            .uid(uid)
            .gid(gid);
        if Path::new(&runtime).is_dir() {
            command.env("XDG_RUNTIME_DIR", &runtime);
        }
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .spawn()
            .context("Running vendetta coordinator join")?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = writeln!(stdin, "{}", enroll.code);
        }
        let status = child.wait()?;
        if status.success() {
            break;
        }
        if tries >= 12 {
            bail!("vendetta coordinator join failed {tries} times");
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    std::fs::create_dir_all(Path::new(ENROLLED).parent().context("ENROLLED")?)?;
    std::fs::write(ENROLLED, b"")?;
    write_private(&seed_copy(), &serde_json::to_vec(&seed)?, None)?;
    Ok(())
}
