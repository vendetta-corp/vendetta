//! The guest agent's wire: how the host runs a command inside a VM over
//! vsock. `vendetta-guest` (root inside, vsock port [`PORT`] only) serves it;
//! [`exec`] is the host's side, behind `vendetta-provision-{vm,microvm} exec`,
//! the argv of every `exec_command` (the link, attach panes, shells, copies).
//!
//! A connection is one command: the host sends one JSON line, [`Hello`], then
//! both sides send [`Frame`]s until the agent sends `Exit` or `Error` and
//! closes. The token is the seed's; a wrong one is closed with `Error` before
//! anything runs. Kernel vsock is reachable from every local user, hence it.

use crate::NOT_BUILT;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::PathBuf,
};

/// The agent's vsock port.
pub const PORT: u32 = 1024;
/// The most one frame carries.
pub const MAX_FRAME: usize = 64 << 10;

/// How the host reaches a VM's vsock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dial {
    /// Kernel vhost-vsock (QEMU): `AF_VSOCK` to the guest's CID.
    Kernel { cid: u32 },
    /// Hybrid vsock (Cloud Hypervisor, Firecracker): the VMM's Unix socket,
    /// then `CONNECT PORT\n`, answered `OK HOSTPORT\n`.
    Hybrid { socket: PathBuf },
}

/// A terminal for the command: its variables and first size.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tty {
    pub env: Vec<(String, String)>,
    pub rows: u16,
    pub cols: u16,
}

/// The connection's first line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub token: String,
    /// `root` unless named: the image user is `agent`.
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub workdir: Option<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    pub command: Vec<String>,
    #[serde(default)]
    pub tty: Option<Tty>,
}

impl std::fmt::Debug for Hello {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hello")
            .field("token", &"<redacted>")
            .field("user", &self.user)
            .field("workdir", &self.workdir)
            .field("command", &self.command)
            .field("tty", &self.tty)
            .finish()
    }
}

/// After the hello: a kind byte, a big-endian u32 length, the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// Host → guest: the command's input.
    Stdin(Vec<u8>),
    /// Host → guest: input ended.
    StdinEnd,
    /// Host → guest: the terminal's new rows and columns.
    Resize {
        rows: u16,
        cols: u16,
    },
    /// Guest → host. On a terminal, everything is `Stdout`.
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    /// Guest → host, last: its exit code (128 + the signal when killed).
    Exit(i32),
    /// Guest → host, last: why it did not run (`token`, `no such user`, …).
    Error(String),
}

const STDIN: u8 = 0;
const STDIN_END: u8 = 1;
const RESIZE: u8 = 2;
const STDOUT: u8 = 3;
const STDERR: u8 = 4;
const EXIT: u8 = 5;
const ERROR: u8 = 6;

impl Frame {
    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        let (kind, payload): (u8, std::borrow::Cow<[u8]>) = match self {
            Self::Stdin(bytes) => (STDIN, bytes.into()),
            Self::StdinEnd => (STDIN_END, (&[][..]).into()),
            Self::Resize { rows, cols } => {
                let mut bytes = rows.to_be_bytes().to_vec();
                bytes.extend(cols.to_be_bytes());
                (RESIZE, bytes.into())
            }
            Self::Stdout(bytes) => (STDOUT, bytes.into()),
            Self::Stderr(bytes) => (STDERR, bytes.into()),
            Self::Exit(code) => (EXIT, code.to_be_bytes().to_vec().into()),
            Self::Error(text) => (ERROR, text.as_bytes().into()),
        };
        ensure!(payload.len() <= MAX_FRAME, "A frame past {MAX_FRAME} bytes");
        out.write_all(&[kind])?;
        out.write_all(&(payload.len() as u32).to_be_bytes())?;
        out.write_all(&payload)?;
        Ok(())
    }

    /// The next frame; `None` at a clean end between frames.
    pub fn read(input: &mut impl Read) -> Result<Option<Self>> {
        let mut kind = [0u8; 1];
        if input.read(&mut kind)? == 0 {
            return Ok(None);
        }
        let mut length = [0u8; 4];
        input.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        ensure!(length <= MAX_FRAME, "A frame past {MAX_FRAME} bytes");
        let mut payload = vec![0u8; length];
        input.read_exact(&mut payload)?;
        let fixed = |n: usize| -> Result<()> {
            ensure!(payload.len() == n, "A malformed frame");
            Ok(())
        };
        Ok(Some(match kind[0] {
            STDIN => Self::Stdin(payload),
            STDIN_END => Self::StdinEnd,
            RESIZE => {
                fixed(4)?;
                Self::Resize {
                    rows: u16::from_be_bytes([payload[0], payload[1]]),
                    cols: u16::from_be_bytes([payload[2], payload[3]]),
                }
            }
            STDOUT => Self::Stdout(payload),
            STDERR => Self::Stderr(payload),
            EXIT => {
                fixed(4)?;
                Self::Exit(i32::from_be_bytes([
                    payload[0], payload[1], payload[2], payload[3],
                ]))
            }
            ERROR => Self::Error(String::from_utf8_lossy(&payload).into_owned()),
            other => bail!("An unknown frame kind {other}"),
        }))
    }
}

/// Runs `hello`'s command in the VM `dial` reaches, joined to this process's
/// stdio (and its terminal's size when `tty`); its exit code.
pub fn exec(_dial: &Dial, _hello: &Hello) -> Result<i32> {
    bail!(NOT_BUILT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_read_back_as_written_and_end_cleanly() {
        let frames = [
            Frame::Stdin(b"hi\0\xff".to_vec()),
            Frame::StdinEnd,
            Frame::Resize {
                rows: 50,
                cols: 200,
            },
            Frame::Stdout(vec![]),
            Frame::Stderr(b"oops".to_vec()),
            Frame::Exit(-1),
            Frame::Error("token".into()),
        ];
        let mut wire = Vec::new();
        for frame in &frames {
            frame.write(&mut wire).unwrap();
        }
        let mut input = wire.as_slice();
        for frame in &frames {
            assert_eq!(Frame::read(&mut input).unwrap().as_ref(), Some(frame));
        }
        assert_eq!(Frame::read(&mut input).unwrap(), None);
    }

    #[test]
    fn oversized_and_truncated_frames_are_refused() {
        let mut wire = vec![STDOUT];
        wire.extend(((MAX_FRAME + 1) as u32).to_be_bytes());
        assert!(Frame::read(&mut wire.as_slice()).is_err());
        let mut short = Vec::new();
        Frame::Stdout(b"abcdef".to_vec()).write(&mut short).unwrap();
        short.truncate(7);
        assert!(Frame::read(&mut short.as_slice()).is_err());
    }

    #[test]
    fn a_hello_never_prints_its_token() {
        let hello = Hello {
            token: "TOPSECRET".into(),
            user: None,
            workdir: None,
            env: vec![],
            command: vec!["true".into()],
            tty: None,
        };
        assert!(!format!("{hello:?}").contains("TOPSECRET"));
    }
}
