//! Kitty's remote control over its socket.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};
use vendetta_protocol::{acting, certain};

const START: &[u8] = b"\x1bP@kitty-cmd";
const END: &[u8] = b"\x1b\\";
/// The oldest protocol version; Kitty refuses only clients newer than itself.
const VERSION: [u32; 3] = [0, 14, 2];
const TIMEOUT: Duration = Duration::from_secs(5);

/// Send `command`, which only reads, returning its `data`.
pub fn call(socket: &str, command: &str, payload: Value) -> Result<Value> {
    act(socket, command, payload).map_err(certain)
}

/// Send `command`, which acts, returning its `data`. A socket that stops
/// answering after the write leaves the outcome [`vendetta_protocol::Uncertain`].
pub fn act(socket: &str, command: &str, payload: Value) -> Result<Value> {
    let mut stream = UnixStream::connect(socket).with_context(|| format!("Kitty at {socket}"))?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let message = json!({"cmd": command, "version": VERSION, "payload": payload});
    let mut frame = START.to_vec();
    frame.extend_from_slice(&serde_json::to_vec(&message)?);
    frame.extend_from_slice(END);
    let mut answer: Value = acting(|| {
        stream.write_all(&frame)?;
        let mut answer = Vec::new();
        let mut buffer = [0; 65536];
        while !answer.ends_with(END) {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                bail!("Kitty closed the connection");
            }
            answer.extend_from_slice(&buffer[..read]);
        }
        let body = answer
            .strip_prefix(START)
            .and_then(|rest| rest.strip_suffix(END))
            .context("Invalid answer from Kitty")?;
        Ok(serde_json::from_slice(body)?)
    })?;
    if answer["ok"] != true {
        bail!(
            "{}",
            answer["error"]
                .as_str()
                .unwrap_or("Kitty refused the command")
        );
    }
    Ok(answer["data"].take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use vendetta_protocol::uncertain;

    fn fake(answer: &'static str) -> (tempfile::TempDir, String, std::thread::JoinHandle<Value>) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("kitty.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.ends_with(END) {
                let read = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(&[START, answer.as_bytes(), END].concat())
                .unwrap();
            let body = request
                .strip_prefix(START)
                .and_then(|rest| rest.strip_suffix(END))
                .unwrap();
            serde_json::from_slice(body).unwrap()
        });
        (directory, path.to_str().unwrap().to_owned(), served)
    }

    #[test]
    fn a_command_is_framed_and_its_data_returned() {
        let (_directory, path, served) = fake(r#"{"ok": true, "data": "7"}"#);
        let data = call(&path, "launch", json!({"type": "tab"})).unwrap();
        assert_eq!(data, "7");
        let request = served.join().unwrap();
        assert_eq!(request["cmd"], "launch");
        assert_eq!(request["payload"]["type"], "tab");
    }

    #[test]
    fn only_a_command_that_acts_is_uncertain_once_kitty_had_it() {
        let ends = || {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("kitty.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let served = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 4096];
                while !request.ends_with(END) {
                    let read = stream.read(&mut buffer).unwrap();
                    request.extend_from_slice(&buffer[..read]);
                }
            });
            (path.to_str().unwrap().to_owned(), served, directory)
        };
        let (path, served, _directory) = ends();
        let error = act(&path, "launch", json!({})).unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        served.join().unwrap();
        // Its socket is there, and nothing listens: it was never sent.
        assert!(!uncertain(&act(&path, "launch", json!({})).unwrap_err()));
        let (path, served, _directory) = ends();
        assert!(!uncertain(&call(&path, "ls", json!({})).unwrap_err()));
        served.join().unwrap();
        let (_directory, path, served) = fake(r#"{"ok": false, "error": "No matching windows"}"#);
        assert!(!uncertain(
            &act(&path, "close-window", json!({})).unwrap_err()
        ));
        served.join().unwrap();
    }

    #[test]
    fn a_refusal_names_its_reason() {
        let (_directory, path, served) = fake(r#"{"ok": false, "error": "No matching windows"}"#);
        let error = call(&path, "focus-window", json!({})).unwrap_err();
        assert_eq!(error.to_string(), "No matching windows");
        served.join().unwrap();
    }
}
