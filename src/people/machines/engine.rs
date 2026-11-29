//! A command in a container run through its runtime's Engine API socket, as
//! the link's reporter is (docs/plugins.md, "Writing a provisioner"): the
//! worker holds the exec's stream itself, with no runtime CLI process
//! between it and the machine. Docker serves the API and Podman serves it
//! too; with no socket, or when it refuses, the link runs the provisioner's
//! `exec_command` argv instead.

use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

/// How long each step of opening an exec may take.
const HANDSHAKE: Duration = Duration::from_secs(10);
/// The most an answer's head or body may be.
const MAX_ANSWER: usize = 64 * 1024;

/// Runs `command` in `container`, stdin and stdout attached, no terminal:
/// what is written to the stream is its stdin, shutting the stream's write
/// half its end of input, and [`Output`] reads its stdout.
pub(crate) fn exec(socket: &Path, container: &str, command: &[&str]) -> Result<UnixStream> {
    ensure!(
        !container.is_empty()
            && container
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)),
        "Not a container name: {container}"
    );
    let create = serde_json::json!({"AttachStdin": true, "AttachStdout": true,
        "AttachStderr": false, "Tty": false, "Cmd": command});
    let mut connection = connect(socket)?;
    let (status, body) = request(
        &mut connection,
        &format!("/containers/{container}/exec"),
        &create.to_string(),
        &[],
    )?;
    ensure!(
        status == 201,
        "The runtime refused the exec ({status}): {}",
        String::from_utf8_lossy(&body).trim()
    );
    let id = serde_json::from_slice::<serde_json::Value>(&body)?["Id"]
        .as_str()
        .filter(|id| id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .context("The runtime's exec has no id")?
        .to_owned();
    let mut stream = connect(socket)?;
    let start = r#"{"Detach":false,"Tty":false}"#;
    write_request(
        &mut stream,
        &format!("/exec/{id}/start"),
        start,
        &["Connection: Upgrade", "Upgrade: tcp"],
    )?;
    let (status, _) = head(&mut stream)?;
    // Docker upgrades; Podman answers 200 and streams the same.
    ensure!(
        status == 101 || status == 200,
        "The runtime did not start the exec ({status})"
    );
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(stream)
}

fn connect(socket: &Path) -> Result<UnixStream> {
    let stream =
        UnixStream::connect(socket).with_context(|| format!("Connect to {}", socket.display()))?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(HANDSHAKE))?;
    Ok(stream)
}

fn write_request(stream: &mut UnixStream, path: &str, body: &str, extra: &[&str]) -> Result<()> {
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: engine\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for header in extra {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes())?;
    Ok(())
}

/// One request on a connection of its own and its answer: status and body.
fn request(
    stream: &mut UnixStream,
    path: &str,
    body: &str,
    extra: &[&str],
) -> Result<(u16, Vec<u8>)> {
    write_request(
        stream,
        path,
        body,
        &[extra, &["Connection: close"]].concat(),
    )?;
    let (status, headers) = head(stream)?;
    let header = |name: &str| {
        headers.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    };
    let mut body = Vec::new();
    if let Some(length) = header("content-length") {
        let length: usize = length.parse().context("A bad Content-Length")?;
        ensure!(length <= MAX_ANSWER, "The runtime's answer is too long");
        body.resize(length, 0);
        stream.read_exact(&mut body)?;
    } else if header("transfer-encoding").is_some_and(|value| value.contains("chunked")) {
        loop {
            let size = line(stream)?;
            let size = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16)
                .context("A bad chunk size")?;
            ensure!(
                body.len() + size <= MAX_ANSWER,
                "The runtime's answer is too long"
            );
            if size == 0 {
                break;
            }
            let at = body.len();
            body.resize(at + size, 0);
            stream.read_exact(&mut body[at..])?;
            line(stream)?;
        }
    } else {
        stream.take(MAX_ANSWER as u64).read_to_end(&mut body)?;
    }
    Ok((status, body))
}

/// The answer's status and headers, read a byte at a time so nothing of
/// the stream after them is taken.
fn head(stream: &mut UnixStream) -> Result<(u16, String)> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        ensure!(
            head.len() < MAX_ANSWER,
            "The runtime's answer head is too long"
        );
        if stream.read(&mut byte)? == 0 {
            bail!("The runtime closed the connection");
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).context("The runtime's answer is not text")?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .context("The runtime's answer has no status")?;
    Ok((status, head))
}

fn line(stream: &mut UnixStream) -> Result<String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while !line.ends_with(b"\r\n") {
        ensure!(line.len() < 1024, "A chunk line is too long");
        if stream.read(&mut byte)? == 0 {
            bail!("The runtime closed the connection");
        }
        line.push(byte[0]);
    }
    line.truncate(line.len() - 2);
    Ok(String::from_utf8_lossy(&line).into_owned())
}

/// An exec's stdout from its stream: each frame is a byte naming its stream,
/// three zeros, and its length, big-endian; stderr, not attached, is skipped.
pub(crate) struct Output<R> {
    inner: R,
    /// What is left of the current frame, and whether it is stdout.
    left: usize,
    stdout: bool,
}

impl<R: Read> Output<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            left: 0,
            stdout: true,
        }
    }
}

impl<R: Read> Read for Output<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.left == 0 {
                let mut header = [0u8; 8];
                match self.inner.read(&mut header[..1])? {
                    0 => return Ok(0),
                    _ => self.inner.read_exact(&mut header[1..])?,
                }
                self.stdout = header[0] == 1;
                self.left =
                    u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
                continue;
            }
            if self.stdout {
                let wanted = buffer.len().min(self.left);
                let read = self.inner.read(&mut buffer[..wanted])?;
                if read == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.left -= read;
                return Ok(read);
            }
            let mut skipped = [0u8; 4096];
            let wanted = skipped.len().min(self.left);
            let read = self.inner.read(&mut skipped[..wanted])?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.left -= read;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_reads_stdout_frames_whole_and_split_and_skips_stderr() {
        let mut framed = Vec::new();
        for (stream, text) in [(1u8, "hello "), (2, "noise"), (1, "world\n")] {
            framed.extend([stream, 0, 0, 0]);
            framed.extend((text.len() as u32).to_be_bytes());
            framed.extend(text.as_bytes());
        }
        // Reads of a few bytes at a time cross frame bounds as a pipe's do.
        struct Trickle(Vec<u8>, usize);
        impl Read for Trickle {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let end = (self.1 + 3).min(self.0.len()).min(self.1 + buffer.len());
                let read = end - self.1;
                buffer[..read].copy_from_slice(&self.0[self.1..end]);
                self.1 = end;
                Ok(read)
            }
        }
        let mut text = String::new();
        Output::new(Trickle(framed, 0))
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello world\n");
    }
}
