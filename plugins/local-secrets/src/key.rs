//! The key every vault is sealed under: 32 random bytes made once, kept
//! sealed by `systemd-creds` to this host and its TPM (`key.cred`) where there is
//! one, otherwise in a private file (`key.bin`, 0600). An existing key is
//! never replaced: one that cannot be opened is `secrets_locked`, never a
//! reason to make another and lose what the first sealed.

use crate::fault::{self, Fault};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

pub const LEN: usize = 32;
/// The credential's name, so a credential sealed for another purpose is refused.
const NAME: &str = "vendetta-local-secrets";
const SEALED: &str = "key.cred";
const PLAIN: &str = "key.bin";
/// How long `systemd-creds` may take: a TPM answers in well under a second.
/// A first key runs it three times, so three limits stay under the plugin's
/// 30 s deadline.
const TOOL_LIMIT: Duration = Duration::from_secs(8);

pub type Key = Zeroizing<[u8; LEN]>;

/// The `systemd-creds` program, by path or name on PATH; none uses a key file.
#[derive(Clone, Debug)]
pub struct Creds(pub Option<PathBuf>);

/// What every `systemd-creds` call starts with: the user's own scope, and never
/// a password prompt (an unprivileged `--with-key=tpm2` pops a desktop dialog).
pub(crate) const SCOPE: [&str; 2] = ["--user", "--no-ask-password"];

/// The arguments of sealing to this host and its TPM, for `name` into `path`.
pub fn seal_args(name: &str, path: &str) -> Vec<String> {
    let mut args: Vec<String> = SCOPE.iter().map(|arg| (*arg).to_owned()).collect();
    args.extend([
        "encrypt".into(),
        "--with-key=host+tpm2".into(),
        format!("--name={name}"),
        "-".into(),
        path.into(),
    ]);
    args
}

/// The arguments of opening `path` sealed for `name`.
pub fn open_args(name: &str, path: &str) -> Vec<String> {
    let mut args: Vec<String> = SCOPE.iter().map(|arg| (*arg).to_owned()).collect();
    args.extend([
        "decrypt".into(),
        format!("--name={name}"),
        path.into(),
        "-".into(),
    ]);
    args
}

impl Creds {
    /// Runs `args` with `input` on stdin; its stdout when it succeeds.
    fn run(&self, args: &[String], input: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let program = self.0.as_ref()?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        let mut stdout = child.stdout.take()?;
        let input = Zeroizing::new(input.to_vec());
        let writer = thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let (done, output) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut out = Zeroizing::new(Vec::new());
            let _ = stdout.by_ref().take(4096).read_to_end(&mut out);
            let _ = done.send(out);
        });
        let until = Instant::now() + TOOL_LIMIT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let _ = writer.join();
        // A grandchild that kept the pipe open must not hold this up: what
        // was read in a moment is what there is.
        let out = output
            .recv_timeout(Duration::from_millis(500))
            .unwrap_or_default();
        status.filter(|status| status.success()).map(|_| out)
    }

    fn has_tpm(&self) -> bool {
        let mut args: Vec<String> = SCOPE.iter().map(|arg| (*arg).to_owned()).collect();
        args.push("has-tpm2".into());
        self.run(&args, b"").is_some()
    }

    fn seal(&self, key: &[u8], path: &Path) -> bool {
        let Some(path) = path.to_str() else {
            return false;
        };
        self.run(&seal_args(NAME, path), key).is_some()
    }

    fn open(&self, path: &Path) -> Option<Zeroizing<Vec<u8>>> {
        self.run(&open_args(NAME, path.to_str()?), b"")
    }
}

fn fixed(bytes: &[u8]) -> Result<Key, Fault> {
    let mut key = Zeroizing::new([0u8; LEN]);
    if bytes.len() != LEN {
        return Err(fault::CORRUPT);
    }
    key.copy_from_slice(bytes);
    Ok(key)
}

fn random() -> Result<Key, Fault> {
    let mut key = Zeroizing::new([0u8; LEN]);
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut *key)
        .map_err(|_| fault::STORE)?;
    Ok(key)
}

/// The key in `dir`, made if there is none.
pub fn open(dir: &Path, creds: &Creds) -> Result<Key, Fault> {
    let (sealed, plain) = (dir.join(SEALED), dir.join(PLAIN));
    if sealed.exists() {
        let bytes = creds.open(&sealed).ok_or(fault::LOCKED)?;
        return fixed(&bytes);
    }
    if plain.exists() {
        let mut bytes = fs::read(&plain).map_err(|_| fault::LOCKED)?;
        let key = fixed(&bytes);
        bytes.zeroize();
        return key;
    }
    let key = random()?;
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let unique = || {
        format!(
            "{}.{}",
            std::process::id(),
            CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    };
    if creds.has_tpm() {
        // Sealed beside its place and opened there, then linked in: a credential that does not open,
        // or that a crash cut short, is never at `key.cred`, and one made meanwhile is the key.
        let temporary = dir.join(format!(".{SEALED}.{}.tmp", unique()));
        let _ = fs::remove_file(&temporary);
        let sealed_ok = creds.seal(&*key, &temporary) && {
            // Whatever mode `systemd-creds` wrote it with, it is the owner's alone.
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600));
            // The credential must open before it is trusted with the only copy.
            creds
                .open(&temporary)
                .is_some_and(|opened| opened.as_slice() == *key)
        };
        let linked = sealed_ok.then(|| fs::hard_link(&temporary, &sealed));
        let _ = fs::remove_file(&temporary);
        match linked {
            Some(Ok(())) => return Ok(key),
            // Another started first: its credential is the key.
            Some(Err(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let bytes = creds.open(&sealed).ok_or(fault::LOCKED)?;
                return fixed(&bytes);
            }
            // One that does not seal or open falls back to a file, unless another's credential
            // arrived meanwhile: that is the key, and no file beside it.
            _ => {
                if sealed.exists() {
                    let bytes = creds.open(&sealed).ok_or(fault::LOCKED)?;
                    return fixed(&bytes);
                }
            }
        }
    }
    // Written whole beside its place, then linked in: a crash leaves no
    // half key, and a key made meanwhile is kept.
    let partial = dir.join(format!(".key.{}.tmp", unique()));
    let _ = fs::remove_file(&partial);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .map_err(|_| fault::STORE)?;
    let written = file
        .write_all(&*key)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&partial, &plain));
    let _ = fs::remove_file(&partial);
    match written {
        Ok(()) => {}
        // Another started first: its key is the key.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut bytes = fs::read(&plain).map_err(|_| fault::LOCKED)?;
            let theirs = fixed(&bytes);
            bytes.zeroize();
            return theirs;
        }
        Err(_) => return Err(fault::STORE),
    }
    Ok(key)
}

/// Whether the store at `dir` has its key.
pub fn exists(dir: &Path) -> bool {
    dir.join(SEALED).exists() || dir.join(PLAIN).exists()
}

/// Which file holds the key, for the status line: `systemd-creds` or a file.
pub fn sealed_by(dir: &Path) -> &'static str {
    if dir.join(SEALED).exists() {
        "systemd-creds"
    } else {
        "key file"
    }
}
