//! The private socket a shortcut's `muxscope-dictation toggle` reaches the
//! running plugin through: one request line, one reply line. A control
//! carries the caller's environment, so the frontend opens on the desktop
//! the shortcut came from.
use anyhow::{Context, Result, anyhow, bail};
use muxscope_dictation::{Status, frontend::Control};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

const IO_TIME: Duration = Duration::from_secs(3);
/// Room for a desktop session's environment.
const MAX_ENVIRONMENT: usize = 128 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Control {
        control: Control,
        environment: BTreeMap<String, String>,
        /// A recording this starts goes to Master.
        master: bool,
    },
    /// Send a kept recording again: `id`, or the newest.
    Retry {
        id: Option<String>,
        environment: BTreeMap<String, String>,
    },
    Status,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// Whether the worker offers transcription; with `status`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcription: Option<bool>,
}

/// Beside the worker's control socket, so each worker has its own.
pub fn socket(control: PathBuf) -> PathBuf {
    control.with_extension("dictation.sock")
}

/// This process's environment, for a frontend started on its behalf.
pub fn environment() -> BTreeMap<String, String> {
    let mut size = 0;
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(key, value)| {
            size += key.len() + value.len();
            size <= MAX_ENVIRONMENT
        })
        .collect()
}

/// Send one request to the running plugin.
pub fn call(request: &Request) -> Result<Reply> {
    let path = socket(muxscope_protocol::socket_path()?);
    let mut stream = UnixStream::connect(&path).map_err(|_| {
        anyhow!(
            "The dictation plugin is not running; enable [plugins.dictation] and start the worker with `muxscope notify start`"
        )
    })?;
    stream.set_read_timeout(Some(IO_TIME))?;
    stream.set_write_timeout(Some(IO_TIME))?;
    muxscope_dictation::frontend::send(&mut stream, request)?;
    let reply: Reply = muxscope_dictation::frontend::receive(&mut BufReader::new(&stream))?
        .context("The dictation plugin closed without answering")?;
    if !reply.ok {
        bail!(
            "{}",
            reply
                .error
                .as_deref()
                .unwrap_or("The dictation plugin refused the request")
        );
    }
    Ok(reply)
}

/// Answer one request on `stream` with `handle`.
pub fn serve(stream: UnixStream, handle: impl FnOnce(Request) -> Reply) -> Result<()> {
    stream.set_read_timeout(Some(IO_TIME))?;
    stream.set_write_timeout(Some(IO_TIME))?;
    let request = muxscope_dictation::frontend::receive(&mut BufReader::new(&stream))?
        .context("Empty dictation request")?;
    let mut stream = stream;
    muxscope_dictation::frontend::send(&mut stream, &handle(request))?;
    stream.flush()?;
    Ok(())
}
