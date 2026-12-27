//! The background server Codex's terminals share: which conversation each
//! terminal shows, giving it a prompt, and ending a turn. Such a terminal runs no
//! conversation itself, and the server does not say which terminal shows one.
//! The terminal does: it titles itself with the name of the conversation that
//! has its keyboard, which the server lists. One with no name yet is known by
//! the terminal it was opened from: that terminal hosts an MCP server for it,
//! on a loopback port of its own.

use crate::shown::{self, Kind, Loaded, Setting, Shows};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io,
    os::unix::{ffi::OsStringExt, net::UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig};
use vendetta_harness::{
    serving,
    wire::{Client, Clients, ClientsQuery, SharedPrompt, SharedTurn, Took, Viewer},
};
use vendetta_protocol_rt::{
    Uncertain,
    bounded::{self, Within},
    process,
};

/// The server's control socket, under its `CODEX_HOME`.
const SOCKET: &str = "app-server-control/app-server-control.sock";
/// Holds a lock file for each saved conversation a Codex has loaded.
const LOCKS: &str = "thread-writer-locks";
/// The MCP server a terminal hosts for its conversations.
const TERMINAL_MCP: &str = "codex_tui";
/// How long one [`clients`] answer may take, below the call's deadline.
const ANSWER_BY: Duration = Duration::from_secs(2);
/// How long a turn may take to end, below the call's deadline;
/// `VENDETTA_TEST_TURN_ENDS_MS` in a test.
const ENDS_BY: Duration = Duration::from_secs(4);
/// How long a prompt may take to be taken, below the call's deadline.
const TAKEN_BY: Duration = Duration::from_secs(4);
/// The commands that may leave their terminal on another conversation, or end it.
const SWITCHES: &[&str] = &[
    "agents",
    "archive",
    "btw",
    "cd",
    "clear",
    "daemon",
    "delete",
    "dot",
    "exit",
    "fork",
    "import",
    "logout",
    "new",
    "quit",
    "resume",
    "side",
    "subagents",
    "worktree",
];
/// What the server says of a message for a turn that takes none, one that
/// compacts or reviews: it has no code of its own.
const TAKES_NONE: &str = "ActiveTurnNotSteerable";
/// How often a turn told to end is looked at.
const ENDING: Duration = Duration::from_millis(50);
/// The most loaded conversations asked about.
const MAX_LOADED: usize = 512;
/// The largest answer read.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

/// What each terminal in `query` that is a client of its server shows. A
/// server that does not answer leaves them all unknown.
pub(crate) fn clients(query: &ClientsQuery) -> Result<Clients> {
    let deadline = Instant::now() + ANSWER_BY;
    let server = &query.server;
    let Some(home) = server.alive().then(|| home(server.pid)).flatten() else {
        return Ok(Clients::default());
    };
    let theirs = |viewer: &&Viewer| {
        let pid = viewer.process.pid;
        viewer.process.alive() && self::home(pid).as_ref() == Some(&home) && !runs_its_own(pid)
    };
    let viewers: Vec<&Viewer> = query.clients.iter().filter(theirs).collect();
    let pids: Vec<u32> = viewers.iter().map(|viewer| viewer.process.pid).collect();
    let ports = serving::ports(&pids);
    // One that hosts nothing is an older Codex before its first prompt, or one
    // that has yet to start its own.
    let (hosting, starting) = viewers
        .into_iter()
        .partition(|viewer| !ports[&viewer.process.pid].is_empty());
    let (viewers, starting): (Vec<&Viewer>, Vec<&Viewer>) = (hosting, starting);
    let starting = starting
        .into_iter()
        .map(|one| one.process.clone())
        .collect();
    if viewers.is_empty() {
        return Ok(Clients {
            starting,
            ..Clients::default()
        });
    }
    let answer = connect(server.pid, &home, deadline).and_then(|stream| {
        let Some(stream) = stream else {
            return Ok(None);
        };
        let mut asked = Asked::new(&stream, deadline, false)?;
        Ok(Some((asked.loaded()?, asked.setting()?)))
    });
    let (loaded, setting, silent) = match answer {
        Ok(Some((loaded, setting))) => (loaded, setting, false),
        // No shared server, such as an editor's own.
        Ok(None) => return Ok(Clients::default()),
        Err(_) => (Vec::new(), Setting::Silent, true),
    };
    let client = |viewer: &Viewer| {
        let shows = shown::shown(viewer, &ports[&viewer.process.pid], &loaded, setting);
        Client {
            process: viewer.process.clone(),
            look: shows == Shows::Look,
            shows: match shows {
                Shows::Certain(shown) => Some(shown),
                Shows::Look | Shows::Unknown => None,
            },
        }
    };
    Ok(Clients {
        clients: viewers.into_iter().map(client).collect(),
        starting,
        silent,
        watch: Some(home.join(LOCKS)),
    })
}

/// Ends the turn `turn` names, and returns once it has ended.
pub(crate) fn end_turn(turn: &SharedTurn) -> Result<()> {
    let deadline = Instant::now() + vendetta_protocol::deadline("TURN_ENDS", ENDS_BY);
    let pid = turn.server.pid;
    let gone = "The Codex server is gone";
    ensure!(turn.server.alive(), gone);
    let home = home(pid).context(gone)?;
    let stream = connect(pid, &home, deadline)?.context(gone)?;
    // Ending background commands is not in its stable API.
    let mut asked = Asked::new(&stream, deadline, turn.all)?;
    let mut ends = vec![turn.session_id.clone()];
    if turn.all {
        ends.extend(asked.descendants(&turn.session_id)?);
        for id in &ends {
            asked.call("thread/backgroundTerminals/clean", json!({"threadId": id}))?;
        }
    }
    for id in &ends {
        // No turn named: whichever runs.
        asked.call("turn/interrupt", json!({"threadId": id, "turnId": ""}))?;
    }
    for id in &ends {
        let goes_on = "The turn did not end";
        while asked.runs(id).context(goes_on)? {
            ensure!(Instant::now() + ENDING < deadline, goes_on);
            std::thread::sleep(ENDING);
        }
    }
    Ok(())
}

/// Gives `prompt` to its conversation as a terminal's Enter does: it starts a
/// turn, or joins the running one. A command or `!` line is the call its
/// terminal makes for it, where that is all it does there.
pub(crate) fn prompt(prompt: &SharedPrompt) -> Result<Took> {
    let its = its_call(&prompt.text);
    if its.is_none()
        && let Some(switches) = terminals_own(&prompt.text)
    {
        return Ok(Took::Typed { switches });
    }
    let deadline = Instant::now() + TAKEN_BY;
    let gone = "The Codex server is gone";
    let stream = (prompt.server.alive().then(|| home(prompt.server.pid)))
        .flatten()
        .context(gone)
        .and_then(|home| connect(prompt.server.pid, &home, deadline)?.context(gone));
    // Ending background commands is not in its stable API.
    let asked = stream
        .as_ref()
        .map(|stream| Asked::new(stream, deadline, true));
    let mut asked = match asked {
        Ok(Ok(asked)) => asked,
        Ok(Err(error)) => return Ok(Took::Refused(format!("{error:#}"))),
        Err(error) => return Ok(Took::Refused(format!("{error:#}"))),
    };
    // Nothing else named: its model, permissions, and folder stay as they are.
    let its = its.unwrap_or_else(|| Call {
        method: "turn/start",
        params: json!({"input": [{"type": "text", "text": prompt.text}]}),
        between_turns: false,
    });
    let is_message = its.method == "turn/start";
    // It would end the one that runs, which its terminal never does.
    if its.between_turns {
        match asked.runs(&prompt.session_id) {
            Ok(false) => {}
            Ok(true) => {
                let why = "Codex takes that command only between turns";
                return Ok(Took::Refused(why.into()));
            }
            Err(error) => return Ok(Took::Refused(format!("{error:#}"))),
        }
    }
    let mut params = its.params;
    params["threadId"] = json!(prompt.session_id);
    if let Some(name) = prompt.name.as_ref().filter(|_| is_message) {
        params["clientUserMessageId"] = json!(name);
    }
    // Lost once it is written, the server may have taken it.
    let answer = asked
        .answer(its.method, params)
        .context(Uncertain("Codex may have taken it".into()))?;
    Ok(match answer {
        Ok(_) => Took::Taken,
        Err(error) => match refused(&error) {
            // Its terminal holds a message back until such a turn has ended.
            why if why.contains(TAKES_NONE) => Took::Typed { switches: false },
            why => Took::Refused(why),
        },
    })
}

/// A request that does what a command does in a terminal.
struct Call {
    method: &'static str,
    params: Value,
    /// Its terminal takes it only while no turn runs.
    between_turns: bool,
}

/// The request for the command or `!` line `text`; none where its terminal
/// does more than make one, or `text` is neither.
fn its_call(text: &str) -> Option<Call> {
    let text = text.trim();
    let call = |method, params, between_turns| Call {
        method,
        params,
        between_turns,
    };
    if let Some(command) = text.strip_prefix('!') {
        let shell = || {
            let params = json!({"command": command.trim()});
            call("thread/shellCommand", params, false)
        };
        return (!command.trim().is_empty()).then(shell);
    }
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    Some(match (name, rest.trim()) {
        ("/compact", "") => call("thread/compact/start", json!({}), true),
        ("/stop", "") => call("thread/backgroundTerminals/clean", json!({}), false),
        ("/rename", name) if !name.is_empty() => {
            call("thread/name/set", json!({"name": name}), false)
        }
        ("/review", asked) if !asked.is_empty() => {
            let target = json!({"type": "custom", "instructions": asked});
            let params = json!({"target": target, "delivery": "inline"});
            call("review/start", params, true)
        }
        _ => return None,
    })
}

/// What the owner is told of the server's `error`.
fn refused(error: &Value) -> String {
    let why = error["message"].as_str().unwrap_or("no reason given");
    let why: String = why.chars().take(300).collect();
    format!("Codex refused it: {why}")
}

/// Whether `text` is one of the terminal's own, a command or a shell line,
/// and then whether it may leave the terminal on another conversation.
fn terminals_own(text: &str) -> Option<bool> {
    let text = text.trim_start();
    if text.starts_with('!') {
        return Some(false);
    }
    let command = text.strip_prefix('/')?;
    let name = command.split_whitespace().next().unwrap_or_default();
    // A path is no command.
    (!name.contains('/')).then(|| SWITCHES.contains(&name))
}

/// Whether process `pid` runs a conversation itself: it holds a rollout or
/// a conversation's writer lock open.
fn runs_its_own(pid: u32) -> bool {
    process::open_files(pid).iter().any(|path| {
        let named = |path: Option<&Path>, matches: fn(&str) -> bool| {
            path.and_then(Path::file_name)
                .is_some_and(|name| matches(&name.to_string_lossy()))
        };
        named(Some(path), |name| name.starts_with("rollout-"))
            || named(path.parent(), |folder| folder == LOCKS)
    })
}

/// A connection to the control socket under `home` that process `server`
/// listens on; none when it is no shared server, such as an editor's own.
fn connect(server: u32, home: &Path, deadline: Instant) -> Result<Option<UnixStream>> {
    // A link: the folder it names keeps the path short enough for a socket.
    let Ok(socket) = home.join(SOCKET).canonicalize() else {
        return Ok(None);
    };
    let stream = match bounded::connect(&socket, deadline) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error).context("The Codex server took no connection"),
    };
    let (pid, uid) = process::peer(&stream)?;
    Ok((pid == server && uid == process::uid()).then_some(stream))
}

/// Process `pid`'s `CODEX_HOME`, or `~/.codex`, its links followed.
fn home(pid: u32) -> Option<PathBuf> {
    let environment = process::environment(pid)?;
    let variable = |name: &str| {
        environment
            .split(|byte| *byte == 0)
            .find_map(|entry| entry.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
            .filter(|value| !value.is_empty())
            .map(|value| PathBuf::from(OsString::from_vec(value.to_vec())))
    };
    let home = variable("CODEX_HOME").or_else(|| Some(variable("HOME")?.join(".codex")))?;
    Some(home.canonicalize().unwrap_or(home))
}

/// One connection's requests to a server, all answered by one deadline.
struct Asked<'a> {
    socket: WebSocket<Within<'a>>,
    last: u64,
}

impl<'a> Asked<'a> {
    fn new(stream: &'a UnixStream, deadline: Instant, experimental: bool) -> Result<Self> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_ANSWER))
            .max_frame_size(Some(MAX_ANSWER));
        let (socket, _) = tungstenite::client::client_with_config(
            "ws://localhost/",
            Within::new(stream, deadline),
            Some(config),
        )
        .map_err(|error| anyhow::anyhow!("The Codex server refused the connection: {error}"))?;
        let mut asked = Self { socket, last: 0 };
        asked
            .call(
                "initialize",
                json!({
                    "clientInfo": {"name": "vendetta", "version": env!("CARGO_PKG_VERSION")},
                    "capabilities": {"experimentalApi": experimental},
                }),
            )?
            .context("The Codex server refused to initialize")?;
        asked.send(&json!({"method": "initialized"}))?;
        Ok(asked)
    }

    fn send(&mut self, message: &Value) -> Result<()> {
        Ok(self.socket.send(Message::text(message.to_string()))?)
    }

    /// The result of `method`, or none when the server answers an error.
    fn call(&mut self, method: &str, params: Value) -> Result<Option<Value>> {
        Ok(self.answer(method, params)?.ok())
    }

    /// The result of `method`, or the server's error. What it sends unasked is
    /// passed over.
    fn answer(&mut self, method: &str, params: Value) -> Result<Result<Value, Value>> {
        self.last += 1;
        self.send(&json!({"id": self.last, "method": method, "params": params}))?;
        loop {
            let text = match self.socket.read()? {
                Message::Text(text) => text,
                Message::Close(_) => bail!("The Codex server closed the connection"),
                _ => continue,
            };
            let mut answer: Value = serde_json::from_str(&text)?;
            if answer["id"] == self.last && answer.get("method").is_none() {
                let result = answer.get_mut("result").map(Value::take);
                return Ok(result.ok_or_else(|| answer["error"].take()));
            }
        }
    }

    /// The conversations it has loaded.
    fn loaded(&mut self) -> Result<Vec<Loaded>> {
        let mut loaded = Vec::new();
        let mut refused = Vec::new();
        for id in self.ids()? {
            match self.read(&id)? {
                Some(one) => loaded.push(one),
                None => refused.push(id),
            }
        }
        // One let go while asked is gone; one still there is not known, and
        // may be any terminal's.
        if !refused.is_empty() {
            let still = self.ids()?;
            ensure!(
                !refused.iter().any(|id| still.contains(id)),
                "The Codex server does not say what a conversation it runs is"
            );
        }
        Ok(loaded)
    }

    /// The conversations it has loaded that `id` started, at any depth.
    fn descendants(&mut self, id: &str) -> Result<Vec<String>> {
        let mut parents = Vec::new();
        for child in self.ids()? {
            if let Some(thread) = self.thread(&child)?
                && let Some(parent) = thread["parentThreadId"].as_str()
            {
                parents.push((child, parent.to_owned()));
            }
        }
        let mut found = vec![id.to_owned()];
        let mut next = 0;
        while let Some(of) = found.get(next).cloned() {
            next += 1;
            let children = parents.iter().filter(|(_, parent)| *parent == of);
            for (child, _) in children {
                if !found.contains(child) {
                    found.push(child.clone());
                }
            }
        }
        Ok(found.split_off(1))
    }

    /// Whether conversation `id` has a turn running; one let go has none.
    fn runs(&mut self, id: &str) -> Result<bool> {
        let thread = self.thread(id)?;
        Ok(thread.is_some_and(|thread| thread["status"]["type"] == "active"))
    }

    /// What the terminals' titles name.
    fn setting(&mut self) -> Result<Setting> {
        let answer = self
            .call("config/read", json!({"includeLayers": false}))?
            .context("The Codex server does not say its settings")?;
        Ok(Setting::of(&answer["config"]["tui"]["terminal_title"]))
    }

    fn ids(&mut self) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let page = self
                .call("thread/loaded/list", json!({"cursor": cursor}))?
                .context("The Codex server lists no conversations")?;
            let listed = page["data"]
                .as_array()
                .context("The Codex server's list is not one")?;
            ids.extend(listed.iter().filter_map(Value::as_str).map(str::to_owned));
            ensure!(ids.len() <= MAX_LOADED, "Too many conversations are loaded");
            cursor = page["nextCursor"].clone();
            if cursor.is_null() || listed.is_empty() {
                return Ok(ids);
            }
        }
    }

    /// What it says of conversation `id`, none when it refuses.
    fn thread(&mut self, id: &str) -> Result<Option<Value>> {
        let answer = self.call("thread/read", json!({"threadId": id}))?;
        Ok(answer.map(|mut answer| answer["thread"].take()))
    }

    /// The conversation `id` it has loaded, none when it refuses to say.
    fn read(&mut self, id: &str) -> Result<Option<Loaded>> {
        let Some(thread) = self.thread(id)? else {
            return Ok(None);
        };
        let status = self.call(
            "mcpServerStatus/list",
            json!({"threadId": id, "serverName": TERMINAL_MCP, "detail": "toolsAndAuthOnly"}),
        )?;
        let Some(status) = status else {
            return Ok(None);
        };
        let port = status["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|server| server["name"] == TERMINAL_MCP)
            .and_then(|server| loopback_port(server["httpUrl"].as_str()?));
        let text = |value: &Value| {
            let text = value.as_str().unwrap_or_default().trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let kind = if thread["threadSource"] == "tui_side_chat" {
            Kind::Side {
                of: text(&thread["forkedFromId"]),
            }
        } else if thread["ephemeral"] == true || !thread["parentThreadId"].is_null() {
            Kind::Inner
        } else {
            Kind::Terminal
        };
        Ok(Some(Loaded {
            id: id.to_owned(),
            name: text(&thread["name"]),
            first_prompt: text(&thread["preview"]),
            port,
            folder: thread["cwd"].as_str().unwrap_or_default().into(),
            transcript: thread["path"]
                .as_str()
                .map(PathBuf::from)
                .filter(|path| path.is_file()),
            kind,
        }))
    }
}

/// The port of `http://127.0.0.1:PORT/…`.
fn loopback_port(url: &str) -> Option<u16> {
    let (host, _) = url.strip_prefix("http://")?.split_once('/')?;
    host.strip_prefix("127.0.0.1:")?.parse().ok()
}

#[cfg(test)]
mod tests;
