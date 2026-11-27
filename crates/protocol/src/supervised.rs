//! What a process the worker supervises hears from it: its control socket,
//! and the signals that end it.
use crate::SOCKET_ENV;
use anyhow::{Context, Result};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_: i32) {
    TERMINATE.store(true, Ordering::Release);
}

/// Whether the worker asked this plugin to end: SIGTERM, or its stdin closed.
pub fn terminating() -> bool {
    TERMINATE.load(Ordering::Acquire)
}

/// Watch for the worker's SIGTERM and for its stdin pipe reaching end of file.
pub fn watch_termination() -> Result<()> {
    // SAFETY: the handler only stores to an atomic flag.
    unsafe {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        }
        signal(15, on_terminate);
    }
    thread::Builder::new()
        .name("supervisor-pipe".into())
        .spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            TERMINATE.store(true, Ordering::Release);
        })?;
    Ok(())
}

/// The control socket the worker passed to this plugin.
pub fn control_socket() -> Result<PathBuf> {
    std::env::var_os(SOCKET_ENV)
        .map(PathBuf::from)
        .with_context(|| format!("{SOCKET_ENV} is not set; this plugin is started by the worker"))
}
