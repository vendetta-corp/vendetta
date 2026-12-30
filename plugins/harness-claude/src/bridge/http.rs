//! HTTP on the control socket, for a Mod of the release before.

use super::BODY_LIMIT;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::{Duration, Instant},
};
use vendetta_keeper::IO_TIME;
use vendetta_keeper::transport::{DeadlineReader, DeadlineWriter};

pub(super) fn http(stream: &mut UnixStream) -> Result<(String, Vec<u8>)> {
    let deadline = Instant::now() + IO_TIME;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        ensure!(
            header.len() < 8192 && Instant::now() < deadline,
            "HTTP header exceeds limit"
        );
        stream.set_read_timeout(Some(
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        ))?;
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    let header = std::str::from_utf8(&header)?;
    let mut lines = header.split("\r\n");
    let request = lines.next().context("Missing HTTP request")?;
    let fields: Vec<_> = request.split(' ').collect();
    ensure!(
        fields.len() == 3
            && fields[0] == "POST"
            && fields[2] == "HTTP/1.1"
            && matches!(
                fields[1],
                "/state" | "/poll" | "/settle" | "/commands" | "/delivery" | "/row" | "/decision"
            ),
        "Invalid HTTP request"
    );
    let mut length = None;
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').context("Invalid HTTP header")?;
        ensure!(
            !name.eq_ignore_ascii_case("transfer-encoding"),
            "Chunked framing prohibited"
        );
        if name.eq_ignore_ascii_case("content-length") {
            ensure!(
                length.is_none()
                    && !value.trim().is_empty()
                    && value.trim().bytes().all(|b| b.is_ascii_digit()),
                "Invalid content length"
            );
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("Content length required")?;
    ensure!(length <= BODY_LIMIT, "HTTP body exceeds limit");
    let mut body = vec![0; length];
    stream.set_read_timeout(Some(
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1)),
    ))?;
    DeadlineReader {
        reader: stream,
        deadline,
    }
    .read_exact(&mut body)?;
    Ok((fields[1].to_owned(), body))
}

/// Whether something waits to be read on `stream`: from a peer that has sent all
/// it had to, that it closed.
pub(super) fn readable(stream: &UnixStream) -> bool {
    let mut byte = [0];
    // SAFETY: the kernel writes at most one byte into `byte`.
    let read = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            byte.as_mut_ptr().cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    read >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock
}

pub(super) fn respond_http(stream: &mut UnixStream, result: Result<Value>) {
    let (status, value) = match result {
        Ok(value) => ("200 OK", value),
        Err(_) => ("400 Bad Request", json!({"v":1,"ok":false})),
    };
    if let Ok(body) = serde_json::to_vec(&value) {
        let mut writer = DeadlineWriter {
            stream,
            deadline: Instant::now() + IO_TIME,
        };
        let _ = write!(writer, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).and_then(|_| writer.write_all(&body));
    }
}
