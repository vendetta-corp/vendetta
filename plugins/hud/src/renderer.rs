//! The HUD for a desktop whose cards another program draws, as the Muxscope
//! app does on macOS. This process gathers the sections and each card's
//! state and serves them on a private socket: one JSON line per change, the
//! settings first. The renderer stacks the cards as one column in the
//! settings' order and answers with clicks, minimizing, and the place the
//! column is dragged to; it never runs a click itself.
use crate::{
    NAMESPACE, config,
    open::{self, Click, Clicks},
    section::{Color, Section, Span, Text},
    sources::Source,
};
use anyhow::{Context, Result, ensure};
use muxscope_protocol::Heartbeat;
use muxscope_ui_common::{
    cards::{self, Position},
    icons::IconSet,
    plugin::{terminating, watch_termination},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::mpsc::Receiver,
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(100);
const WATCHDOG: Duration = Duration::from_secs(120);
/// How long a failed click stays in its card's header.
const NOTICE: Duration = Duration::from_secs(5);
/// A renderer that does not take a line this fast is dropped.
const WRITE: Duration = Duration::from_secs(2);
const MAX_LINE: usize = 64 * 1024;

/// The renderer's socket, private to the user: one worker serves each user.
pub fn socket() -> Result<PathBuf> {
    Ok(muxscope_protocol::runtime_directory()
        .context("No runtime directory for the HUD's socket")?
        .join("muxscope/hud/renderer.sock"))
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Output<'a> {
    Settings {
        width_px: u32,
        font_size: f64,
        opacity: f64,
        layer: config::Layer,
        monitor: Option<&'a str>,
        /// Whether cards open only while hovered, unless kept open.
        collapse: config::Collapse,
        /// The cards' IDs top to bottom, the dictation's among them.
        order: Vec<&'a str>,
    },
    Cards {
        cards: Vec<Card>,
        /// Where the column was dragged to; the top-right corner otherwise.
        position: Option<Position>,
    },
    /// Bring forward the first of these processes that is an app: the
    /// terminal that now shows the agent clicked.
    Activate { pids: Vec<u32> },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub id: String,
    pub section: Section,
    pub minimized: bool,
    /// Whether it opens while hovered.
    pub hover: bool,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Click {
        card: String,
        row: usize,
    },
    Minimize {
        card: String,
        minimized: bool,
    },
    /// Where the column was dropped; `None` returns it to the corner.
    Place {
        position: Option<Position>,
    },
}

struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    line: Vec<u8>,
}

/// Renderers connected to the socket.
pub struct Server {
    listener: UnixListener,
    path: PathBuf,
    connections: Vec<Connection>,
}

impl Server {
    pub fn bind(path: PathBuf) -> Result<Self> {
        let directory = path.parent().context("The HUD socket has no directory")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        ensure!(
            UnixStream::connect(&path).is_err(),
            "Another HUD already serves {}",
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
            connections: Vec::new(),
        })
    }

    /// New renderers, from the same user only.
    pub fn accept(&mut self) -> Result<usize> {
        let mut accepted = 0;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let (_, uid) = muxscope_protocol::process::peer(&stream)?;
                    if uid != muxscope_protocol::process::uid() {
                        continue;
                    }
                    // Nonblocking is the stream's own, so its writes are too.
                    stream.set_nonblocking(true)?;
                    let writer = stream.try_clone()?;
                    self.connections.push(Connection {
                        reader: BufReader::new(stream),
                        writer,
                        line: Vec::new(),
                    });
                    accepted += 1;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(accepted),
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// To the newest `count` renderers only, or to all.
    pub fn send(&mut self, output: &Output, newest: Option<usize>) {
        let Ok(mut line) = serde_json::to_vec(output) else {
            return;
        };
        line.push(b'\n');
        let skip = newest.map_or(0, |count| self.connections.len().saturating_sub(count));
        let mut index = 0;
        self.connections.retain_mut(|connection| {
            index += 1;
            index <= skip || write(&mut connection.writer, &line).is_ok()
        });
    }

    /// Whole lines the renderers sent since the last call; a renderer that
    /// sends a bad or oversized line is dropped.
    pub fn inputs(&mut self) -> Vec<Input> {
        let mut inputs = Vec::new();
        self.connections.retain_mut(|connection| {
            loop {
                match connection.reader.read_until(b'\n', &mut connection.line) {
                    Ok(0) => return false,
                    Ok(_) if connection.line.ends_with(b"\n") => {
                        let line = std::mem::take(&mut connection.line);
                        match serde_json::from_slice(&line) {
                            Ok(input) => inputs.push(input),
                            Err(_) => return false,
                        }
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        return connection.line.len() <= MAX_LINE;
                    }
                    Err(_) => return false,
                }
            }
        });
        inputs
    }
}

/// All of `bytes`, waiting out a full socket for no longer than [`WRITE`].
fn write(stream: &mut UnixStream, mut bytes: &[u8]) -> std::io::Result<()> {
    let deadline = Instant::now() + WRITE;
    while !bytes.is_empty() {
        match stream.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Each section as a card with its own state; a failed click shows in its
/// card's header for a moment.
fn cards(
    hud: &config::Hud,
    ids: &[String],
    sections: &[Section],
    notices: &[Option<(String, Instant)>],
) -> Vec<Card> {
    ids.iter()
        .zip(sections)
        .zip(notices)
        .map(|((id, section), notice)| {
            let mut section = section.clone();
            if let Some((error, at)) = notice
                && at.elapsed() < NOTICE
            {
                section.summary = Text::Spans(vec![Span::new(error.clone(), Color::Error)]);
            }
            Card {
                id: id.clone(),
                section,
                minimized: cards::minimized(&cards::key(NAMESPACE, id), hud.hovers(id)),
                hover: hud.hovers(id),
            }
        })
        .collect()
}

/// Serve the HUD to renderers until the plugin is told to stop. An agent's
/// click opens it with `agent`, which names the processes to bring forward.
pub fn serve(
    loaded: config::Loaded,
    agent: impl Fn(&str) -> Result<Vec<u32>> + Send + 'static,
) -> Result<()> {
    watch_termination()?;
    let icons = IconSet::detect(loaded.icons);
    let mut sources = Vec::new();
    let mut sections = Vec::new();
    let mut ids = Vec::new();
    for configured in loaded.hud.shown() {
        let source = Source::new(configured)?;
        sections.push(source.waiting(&icons));
        sources.push(source);
        ids.push(configured.id().to_owned());
    }
    let mut server = Server::bind(socket()?)?;
    let (activate, activations) = std::sync::mpsc::channel();
    let (clicks, failed): (Clicks, Receiver<(usize, String)>) = open::clicks(move |pane| {
        let pids = agent(pane)?;
        if !pids.is_empty() {
            let _ = activate.send(pids);
        }
        Ok(())
    })?;
    let settings = Output::Settings {
        width_px: loaded.hud.width_px,
        font_size: loaded.hud.font_size,
        opacity: loaded.hud.opacity,
        layer: loaded.hud.layer,
        monitor: loaded.hud.monitor.as_deref(),
        collapse: loaded.hud.collapse,
        order: loaded.hud.order(),
    };
    let stack = cards::key(NAMESPACE, "stack");
    let heartbeat = Heartbeat::new("HUD", WATCHDOG);
    let mut notices: Vec<Option<(String, Instant)>> = vec![None; sections.len()];
    let mut sent: Option<(Vec<Card>, Option<Position>)> = None;
    while !terminating() {
        heartbeat.beat();
        let accepted = server.accept()?;
        for (source, section) in sources.iter_mut().zip(&mut sections) {
            if let Some(next) = source.poll(&icons)? {
                *section = next.clean();
            }
        }
        while let Ok((index, error)) = failed.try_recv() {
            if let Some(notice) = notices.get_mut(index) {
                *notice = Some((error, Instant::now()));
            }
        }
        for input in server.inputs() {
            let index = |card: &str| ids.iter().position(|id| id == card);
            match input {
                Input::Click { card, row } => {
                    let Some(index) = index(&card) else { continue };
                    let Some(row) = sections[index].rows.get(row) else {
                        continue;
                    };
                    let click = match (&row.agent, row.command.is_empty()) {
                        (Some(pane), _) => Click::Agent(pane.clone()),
                        (None, false) => Click::Command(row.command.clone()),
                        (None, true) => continue,
                    };
                    let _ = clicks.send((index, click));
                }
                Input::Minimize { card, minimized } if index(&card).is_some() => {
                    let hover = loaded.hud.hovers(&card);
                    cards::set_minimized(&cards::key(NAMESPACE, &card), hover, minimized)?;
                }
                Input::Place { position } => cards::set_position(&stack, position)?,
                _ => {}
            }
        }
        while let Ok(pids) = activations.try_recv() {
            server.send(&Output::Activate { pids }, None);
        }
        let current = (
            cards(&loaded.hud, &ids, &sections, &notices),
            cards::position(&stack),
        );
        let output = || Output::Cards {
            cards: current.0.clone(),
            position: current.1,
        };
        if accepted > 0 {
            server.send(&settings, Some(accepted));
            server.send(&output(), Some(accepted));
        }
        if sent.as_ref() != Some(&current) {
            server.send(&output(), None);
            sent = Some(current);
        }
        thread::sleep(TICK);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderers_get_lines_and_send_clicks_minimizing_and_places() {
        let directory = tempfile::tempdir().unwrap();
        let mut server = Server::bind(directory.path().join("hud/renderer.sock")).unwrap();
        let client = UnixStream::connect(directory.path().join("hud/renderer.sock")).unwrap();
        assert_eq!(server.accept().unwrap(), 1);
        let section = Section {
            title: "Agents".into(),
            summary: Text::Spans(vec![Span::new("1", Color::hex(0xa6e3a1))]),
            ..Section::default()
        };
        server.send(
            &Output::Cards {
                cards: vec![Card {
                    id: "agents".into(),
                    section,
                    minimized: false,
                    hover: false,
                }],
                position: Some(Position { right: 4, top: 8 }),
            },
            Some(1),
        );
        let mut reader = BufReader::new(client.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let sent: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(sent["type"], "cards");
        assert_eq!(
            sent["cards"][0]["section"]["summary"][0]["color"],
            "#a6e3a1"
        );
        assert_eq!(sent["position"]["right"], 4);
        let mut writer = client;
        writer
            .write_all(
                b"{\"type\":\"click\",\"card\":\"agents\",\"row\":2}\n\
                  {\"type\":\"minimize\",\"card\":\"todo\",\"minimized\":true}\n\
                  {\"type\":\"place\",\"position\":null}\n{\"type\":\"pla",
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut inputs = Vec::new();
        while inputs.len() < 3 && Instant::now() < deadline {
            inputs.extend(server.inputs());
        }
        assert_eq!(
            inputs,
            [
                Input::Click {
                    card: "agents".into(),
                    row: 2
                },
                Input::Minimize {
                    card: "todo".into(),
                    minimized: true
                },
                Input::Place { position: None },
            ]
        );
        // A bad line drops its renderer.
        writer.write_all(b"ce\",\"card\":1}\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !server.connections.is_empty() && Instant::now() < deadline {
            server.inputs();
        }
        assert!(server.connections.is_empty());
    }
}
