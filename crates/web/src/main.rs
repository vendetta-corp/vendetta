//! `vendetta-web`: the web app at an address of its own. The built files are packed into the
//! program (`build.rs`) and answered to plain GET and HEAD requests on a loopback port; what
//! publishes it (the Tailscale plugin, a proxy) adds TLS. It holds no state, login or host's
//! name. When an update replaces its file it ends, and its service starts the new one.

mod serve;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use std::{
    net::{SocketAddr, TcpListener},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Duration,
};

static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/files.rs"));

/// How often it looks whether its file was replaced.
const LOOK: Duration = Duration::from_secs(5);
/// How long requests under way may take to end before it does.
const ENDING: Duration = Duration::from_secs(10);
/// The most requests answered at once.
const OPEN_MAX: usize = 128;

/// Serves the Vendetta web app at an address of its own.
#[derive(Parser)]
#[command(name = "vendetta-web", version)]
struct Arguments {
    /// The loopback address it listens on; the Tailscale plugin publishes the default's port.
    #[arg(long, value_name = "ADDRESS", default_value = "127.0.0.1:8742")]
    listen: SocketAddr,
}

fn main() -> Result<()> {
    let arguments = Arguments::parse();
    ensure!(
        arguments.listen.ip().is_loopback(),
        "--listen is a loopback address: publish it with the Tailscale plugin or a proxy"
    );
    ensure!(
        !FILES.is_empty(),
        "This vendetta-web was built without the web app: build it with VENDETTA_WEB_DIST naming web/dist"
    );
    let site: &'static serve::Site = Box::leak(Box::new(serve::Site::new(FILES)));
    let listener = TcpListener::bind(arguments.listen)
        .with_context(|| format!("Listen on {}", arguments.listen))?;
    println!("vendetta-web: http://{}/", listener.local_addr()?);
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    let own = Program::running()?;
    thread::spawn(move || {
        while !own.replaced() {
            thread::sleep(LOOK);
        }
        println!("vendetta-web: replaced by an update; ending for the new one");
        let step = Duration::from_millis(100);
        let mut left = ENDING;
        while OPEN.load(Ordering::Relaxed) > 0 && !left.is_zero() {
            thread::sleep(step);
            left -= step;
        }
        std::process::exit(0);
    });
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // Out of file descriptors, most likely: some close meanwhile.
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if OPEN.fetch_add(1, Ordering::Relaxed) >= OPEN_MAX {
            OPEN.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let answered = thread::Builder::new().spawn(move || {
            // A client that went away or sent nonsense is no one's concern.
            let _ = site.answer(stream);
            OPEN.fetch_sub(1, Ordering::Relaxed);
        });
        if answered.is_err() {
            OPEN.fetch_sub(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// A program's file as it was when it started: installs rename a new one over it.
struct Program {
    path: PathBuf,
    file: (u64, u64),
}

impl Program {
    fn running() -> Result<Program> {
        Program::at(std::env::current_exe().context("Find this program's file")?)
    }

    fn at(path: PathBuf) -> Result<Program> {
        let file = Program::file(&path).with_context(|| format!("Read {}", path.display()))?;
        Ok(Program { path, file })
    }

    fn file(path: &PathBuf) -> std::io::Result<(u64, u64)> {
        std::fs::metadata(path).map(|file| (file.dev(), file.ino()))
    }

    /// Whether another file stands in its place; not when none does, as there is nothing to start.
    fn replaced(&self) -> bool {
        Program::file(&self.path).is_ok_and(|file| file != self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_replaced_once_another_file_has_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("vendetta-web");
        std::fs::write(&path, "old").unwrap();
        let program = Program::at(path.clone()).unwrap();
        assert!(!program.replaced());
        let new = folder.path().join(".vendetta-web.new");
        std::fs::write(&new, "new").unwrap();
        assert!(!program.replaced());
        std::fs::rename(&new, &path).unwrap();
        assert!(program.replaced());
        std::fs::remove_file(&path).unwrap();
        assert!(!program.replaced(), "nothing there to start");
    }
}
