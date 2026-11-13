//! The keys on macOS, where the Muxscope app registers them as global hotkeys.
//! This plugin serves them on a private socket: one JSON line each time they
//! change, and again to an app that connects. The app answers with each key
//! pressed and the app in front; this plugin runs its action, so the app never
//! runs one itself. The app drops the keys once the connection ends.
use crate::Bind;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
};

/// What an action learns of the app that was in front as its key was pressed.
pub const FOCUSED_ENV: &str = "MUXSCOPE_FOCUSED_PID";
const MAX_LINE: usize = 64 * 1024;

/// The app's socket, private to the user: one worker serves each user.
pub fn socket() -> Result<PathBuf> {
    Ok(muxscope_protocol::runtime_directory()
        .context("No runtime directory for the shortcuts socket")?
        .join("muxscope/shortcuts/hotkeys.sock"))
}

/// What the app gets: each key, numbered for its answers.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Output<'a> {
    Keys {
        keys: Vec<Key<'a>>,
    },
    /// Bring forward the first of these processes that is an app.
    Activate {
        pids: &'a [u32],
    },
}

#[derive(Serialize)]
struct Key<'a> {
    id: usize,
    key: &'a str,
    description: &'a str,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    /// Key `id` was pressed with process `pid`'s app in front.
    Pressed { id: usize, pid: u32 },
}

/// The binds as this platform keeps them, in the state file.
pub fn encode(binds: &[Bind]) -> Result<String> {
    for bind in binds {
        ensure!(
            muxscope_protocol::valid_key(&bind.key),
            "macOS has no key {}",
            bind.key
        );
    }
    Ok(serde_json::to_string_pretty(binds)? + "\n")
}

struct App {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    line: Vec<u8>,
}

/// Apps connected to the socket, and the keys they hold.
pub struct Hotkeys {
    listener: UnixListener,
    path: PathBuf,
    apps: Vec<App>,
    binds: Vec<Bind>,
    running: Vec<Child>,
}

impl Hotkeys {
    pub fn bind(path: PathBuf) -> Result<Self> {
        let directory = path
            .parent()
            .context("The shortcuts socket has no directory")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        ensure!(
            UnixStream::connect(&path).is_err(),
            "Another shortcuts plugin already serves {}",
            path.display()
        );
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path,
            apps: Vec::new(),
            binds: Vec::new(),
            running: Vec::new(),
        })
    }

    /// The keys `text`, from [`encode`], for every app.
    pub fn load(&mut self, text: &str) -> Result<()> {
        self.binds = serde_json::from_str(text)?;
        let line = self.line();
        self.apps
            .retain_mut(|app| app.writer.write_all(&line).is_ok());
        Ok(())
    }

    fn line(&self) -> Vec<u8> {
        let keys = self
            .binds
            .iter()
            .enumerate()
            .map(|(id, bind)| Key {
                id,
                key: &bind.key,
                description: &bind.description,
            })
            .collect();
        let mut line = serde_json::to_vec(&Output::Keys { keys }).unwrap_or_default();
        line.push(b'\n');
        line
    }

    /// New apps get the keys; each key an app says was pressed runs its
    /// action. Actions that ended are let go.
    pub fn tick(&mut self) -> Result<()> {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // One that left as it came, which macOS then knows no
                    // peer of, or another user's, is no app.
                    if let Ok(app) = self.welcome(stream) {
                        self.apps.push(app);
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        let mut pressed = Vec::new();
        self.apps.retain_mut(|app| {
            loop {
                match app.reader.read_until(b'\n', &mut app.line) {
                    Ok(0) => return false,
                    Ok(_) if app.line.ends_with(b"\n") => {
                        match serde_json::from_slice::<Input>(&std::mem::take(&mut app.line)) {
                            Ok(Input::Pressed { id, pid }) => pressed.push((id, pid)),
                            Err(_) => return false,
                        }
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        return app.line.len() <= MAX_LINE;
                    }
                    Err(_) => return false,
                }
            }
        });
        for (id, pid) in pressed {
            if let Some(bind) = self.binds.get(id) {
                match run(bind, pid) {
                    Ok(child) => self.running.push(child),
                    Err(error) => eprintln!("muxscope-shortcuts: {}: {error:#}", bind.description),
                }
            }
        }
        self.running
            .retain_mut(|child| child.try_wait().is_ok_and(|status| status.is_none()));
        Ok(())
    }

    /// An app of this user, told the keys.
    fn welcome(&self, stream: UnixStream) -> Result<App> {
        let (_, uid) = muxscope_protocol::process::peer(&stream)?;
        ensure!(
            uid == muxscope_protocol::process::uid(),
            "Another user's app"
        );
        // Nonblocking is the stream's own, so its writes are too: an app that
        // stops reading is let go, never waited on.
        stream.set_nonblocking(true)?;
        let mut writer = stream.try_clone()?;
        writer.write_all(&self.line())?;
        Ok(App {
            reader: BufReader::new(stream),
            writer,
            line: Vec::new(),
        })
    }

    /// Bring forward the app that runs `pid`: the app activates the first of
    /// it and its ancestors that is one.
    pub fn activate(&mut self, pid: u32) -> Result<()> {
        let mut pids = vec![pid];
        while let Some((parent, _)) = muxscope_protocol::process::info(pids[pids.len() - 1])
            && parent > 1
            && pids.len() < 64
        {
            pids.push(parent);
        }
        let mut line = serde_json::to_vec(&Output::Activate { pids: &pids })?;
        line.push(b'\n');
        self.apps
            .retain_mut(|app| app.writer.write_all(&line).is_ok());
        ensure!(!self.apps.is_empty(), "The Muxscope app is not running");
        Ok(())
    }

    /// Apps drop every key.
    pub fn stop(&mut self) {
        self.binds.clear();
        let line = self.line();
        for app in &mut self.apps {
            let _ = app.writer.write_all(&line);
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The action of `bind`, told which app was in front.
fn run(bind: &Bind, pid: u32) -> Result<Child> {
    let (program, arguments) = bind
        .run
        .split_first()
        .context("An action with no program")?;
    Ok(Command::new(program)
        .args(arguments)
        .env(FOCUSED_ENV, pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn an_app_gets_the_keys_and_a_press_runs_the_action_told_the_app_in_front() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hotkeys.sock");
        let mut hotkeys = Hotkeys::bind(path.clone()).unwrap();
        let ran = directory.path().join("ran");
        let binds = vec![Bind {
            key: "alt+s".into(),
            run: vec![
                "/bin/sh".into(),
                "-c".into(),
                format!("echo $MUXSCOPE_FOCUSED_PID > {}", ran.display()),
            ],
            description: "Muxscope chooser".into(),
        }];
        hotkeys.load(&encode(&binds).unwrap()).unwrap();
        // An app that leaves before it is accepted is no app, and no error.
        drop(UnixStream::connect(&path).unwrap());
        hotkeys.tick().unwrap();
        assert!(hotkeys.apps.is_empty());
        let mut app = UnixStream::connect(&path).unwrap();
        // macOS refuses a socket option once the other end has closed.
        app.set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        hotkeys.tick().unwrap();
        let mut line = String::new();
        BufReader::new(app.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(
            line,
            "{\"type\":\"keys\",\"keys\":[{\"id\":0,\"key\":\"alt+s\",\"description\":\"Muxscope chooser\"}]}\n"
        );
        app.write_all(b"{\"type\":\"pressed\",\"id\":0,\"pid\":4242}\n")
            .unwrap();
        for _ in 0..200 {
            hotkeys.tick().unwrap();
            if fs::read_to_string(&ran).is_ok_and(|text| text == "4242\n") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(fs::read_to_string(&ran).unwrap(), "4242\n");
        hotkeys.activate(std::process::id()).unwrap();
        let mut line = String::new();
        BufReader::new(app.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let activate: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(activate["type"], "activate");
        assert_eq!(activate["pids"][0], std::process::id());
        // An app that says anything else is let go.
        app.write_all(b"{\"type\":\"run\",\"argv\":[\"x\"]}\n")
            .unwrap();
        hotkeys.tick().unwrap();
        let mut rest = Vec::new();
        assert_eq!(app.read_to_end(&mut rest).unwrap(), 0);
        assert!(
            encode(&[Bind {
                key: "Alt+S".into(),
                ..binds[0].clone()
            }])
            .is_err()
        );
    }
}
