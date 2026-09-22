use crate::{
    codex::{self, Agent, Monitor, State},
    history,
    input::Target,
    mcp_messages,
    tmux::{Pane, Tmux},
};
use anyhow::{Context, Result, bail, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fmt::Write as _,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    server: String,
    pane: String,
    pane_pid: u32,
    pane_start: String,
    pid: u32,
    start: String,
    provider: String,
    session_id: String,
    executable: std::path::PathBuf,
}

fn serialized_key(kind: &str, values: &[&str]) -> String {
    let mut key = format!("muxscope:{kind}:v1");
    for value in values {
        let _ = write!(&mut key, "/{}:{}", value.len(), value);
    }
    key
}

fn process_key(server: &str, provider: &str, pid: u32, start: &str) -> String {
    let pid = pid.to_string();
    serialized_key("process", &[server, provider, &pid, start])
}

fn conversation_key(
    server: &str,
    provider: &str,
    pid: u32,
    start: &str,
    session_id: &str,
) -> String {
    if session_id.is_empty() {
        process_key(server, provider, pid, start)
    } else {
        serialized_key(
            "conversation",
            &[history::server_namespace(server), provider, session_id],
        )
    }
}

pub struct Control {
    tmux: Tmux,
    monitor: Monitor,
    agents: HashMap<String, Identity>,
    archives: HashMap<String, history::Entry>,
    transcript_paths: HashMap<String, PathBuf>,
    resumed: std::collections::HashSet<String>,
    next: u64,
    namespace: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    id: String,
    lines: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMessages {
    id: String,
    cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadProgress {
    id: String,
    cursor: Option<String>,
    #[serde(default)]
    from_turn_start: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    id: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerQuestion {
    id: String,
    question_id: String,
    #[serde(default)]
    answers: Vec<crate::interactive::Answer>,
    #[serde(default)]
    cancel: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    provider: String,
    cwd: String,
    project: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wait {
    id: String,
    state: Option<State>,
    timeout_seconds: Option<u64>,
}

impl Control {
    pub fn new(tmux: Tmux) -> Self {
        let namespace = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        Self {
            tmux,
            monitor: Monitor::default(),
            agents: HashMap::new(),
            archives: HashMap::new(),
            transcript_paths: HashMap::new(),
            resumed: std::collections::HashSet::new(),
            next: 0,
            namespace,
        }
    }

    fn snapshot(&mut self) -> Result<(String, Vec<Pane>)> {
        let server = self
            .tmux
            .call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let server = history::server_identity(server.trim());
        ensure!(!server.is_empty(), "Cannot establish tmux server identity");
        let mut panes = self.tmux.panes()?;
        self.monitor.refresh(&mut panes);
        Ok((server, panes))
    }

    fn identity(server: &str, pane: &Pane, agent: &Agent) -> Identity {
        Identity {
            server: server.into(),
            pane: pane.id.clone(),
            pane_pid: pane.pid,
            pane_start: codex::process_start(pane.pid),
            pid: agent.pid,
            start: codex::process_start(agent.pid),
            provider: agent.provider.clone(),
            session_id: agent.session_id.clone(),
            executable: fs::read_link(format!("/proc/{}/exe", agent.pid)).unwrap_or_default(),
        }
    }

    fn handle(&mut self, identity: Identity) -> String {
        if let Some((id, _)) = self
            .agents
            .iter()
            .find(|(_, existing)| **existing == identity)
        {
            return id.clone();
        }
        self.next += 1;
        let id = format!("agent-{}-{}", self.namespace, self.next);
        self.agents.insert(id.clone(), identity);
        id
    }

    fn describe(id: &str, pane: &Pane, agent: &Agent, identity: &Identity) -> Value {
        let process_key = process_key(
            &identity.server,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        let conversation_key = conversation_key(
            &identity.server,
            &identity.provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        json!({"id":id,"provider":agent.provider,"title":agent.title,"state":agent.state,
            "pid":agent.pid,"session_id":agent.session_id,"conversation_key":conversation_key,
            "process_key":process_key,"project":pane.session_name,"cwd":pane.cwd,"pane":pane.id,
            "window":pane.window,"updated_ms":agent.updated_ms,"detail":agent.detail,
            "source":agent.source,"question_pending":agent.question_pending})
    }

    fn message_target(&self, id: &str) -> Result<(String, String, String, Option<PathBuf>)> {
        if let Some(identity) = self.agents.get(id) {
            let conversation = conversation_key(
                &identity.server,
                &identity.provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            );
            return Ok((
                identity.provider.clone(),
                identity.session_id.clone(),
                conversation,
                self.transcript_paths.get(id).cloned().or_else(|| {
                    history::session_file(
                        &identity.server,
                        &identity.provider,
                        identity.pid,
                        &identity.start,
                        &identity.session_id,
                    )
                }),
            ));
        }
        if let Some(entry) = self.archives.get(id) {
            let conversation = conversation_key(
                &entry.server,
                &entry.provider,
                entry.pid,
                &entry.process_start,
                &entry.session_id,
            );
            let hint = self.transcript_paths.get(id).cloned().or_else(|| {
                (!entry.session_file.is_empty()).then(|| entry.session_file.clone().into())
            });
            return Ok((
                entry.provider.clone(),
                entry.session_id.clone(),
                conversation,
                hint,
            ));
        }
        bail!("Unknown agent handle; call list_agents or list_history first")
    }

    fn resolve(&mut self, id: &str) -> Result<(Pane, Agent)> {
        let expected = self
            .agents
            .get(id)
            .context("Unknown agent handle; call list_agents first")?
            .clone();
        let (server, panes) = self.snapshot()?;
        for pane in panes {
            if pane.dead {
                continue;
            }
            if let Some(agent) = pane
                .agents
                .iter()
                .find(|agent| Self::identity(&server, &pane, agent) == expected)
                .cloned()
            {
                ensure!(
                    !expected.start.is_empty() && !expected.pane_start.is_empty(),
                    "Agent process identity unavailable"
                );
                return Ok((pane, agent));
            }
        }
        bail!("Agent closed or restarted; refresh list_agents")
    }

    fn writable(&mut self, id: &str, interrupt: bool) -> Result<(Pane, Agent)> {
        let (pane, agent) = self.resolve(id)?;
        ensure!(
            pane.agents.len() == 1,
            "Multiple agents share this pane; input is ambiguous"
        );
        let processes = codex::processes();
        ensure!(
            processes
                .get(&agent.pid)
                .is_some_and(|(_, name)| !crate::tmux::is_shell(name)),
            "Agent has exited into a shell"
        );
        let mut parent = std::process::id();
        for _ in 0..128 {
            ensure!(
                parent != agent.pid && parent != pane.pid,
                "Cannot control the master agent's own terminal"
            );
            let Some((next, _)) = processes.get(&parent) else {
                break;
            };
            if *next == parent {
                break;
            }
            parent = *next;
        }
        ensure!(
            matches!(agent.state, State::Idle | State::Input)
                || (interrupt && agent.state == State::Running),
            "Agent is {:?}; approval or unknown states require human interaction, running agents must be interrupted first",
            agent.state
        );
        let stat = fs::read_to_string(format!("/proc/{}/stat", agent.pid))?;
        let fields: Vec<_> = stat
            .rsplit_once(')')
            .context("Invalid process stat")?
            .1
            .split_whitespace()
            .collect();
        ensure!(
            fields.len() > 5 && fields[2] == fields[5] && fields[4] != "0",
            "Agent does not own the foreground terminal"
        );
        Ok((pane, agent))
    }

    pub(crate) fn send_image(
        &mut self,
        id: &str,
        image: &crate::media::Image,
        text: &str,
    ) -> Result<Value> {
        let (_, agent) = match self.writable(id, false) {
            Ok(target) => target,
            Err(_) => return Ok(json!({"id":id,"submitted":false,"rejected":true})),
        };
        if agent.question_pending || text.len() > 64 * 1024 {
            return Ok(json!({"id":id,"submitted":false,"rejected":true}));
        }
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        match crate::interactive::send_image(&agent, start, image, text) {
            Ok(()) => Ok(json!({"id":id,"submitted":true,"completed":false})),
            Err(error) if crate::interactive::rejected(&error) => {
                Ok(json!({"id":id,"submitted":false,"rejected":true}))
            }
            Err(error) => Err(error),
        }
    }

    pub fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        match name {
            "list_agents" => {
                empty(&arguments)?;
                let (server, panes) = self.snapshot()?;
                let mut agents = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for pane in &panes {
                    if pane.dead {
                        continue;
                    }
                    for agent in &pane.agents {
                        if !seen.insert((pane.id.clone(), agent.pid)) {
                            continue;
                        }
                        let identity = Self::identity(&server, pane, agent);
                        if identity.start.is_empty() || identity.pane_start.is_empty() {
                            continue;
                        }
                        let id = self.handle(identity.clone());
                        agents.push(Self::describe(&id, pane, agent, &identity));
                    }
                }
                Ok(json!({"agents":agents}))
            }
            "read_agent" => {
                let args: Read = serde_json::from_value(arguments)?;
                let lines = args.lines.unwrap_or(200);
                ensure!(
                    (1..=2000).contains(&lines),
                    "lines must be between 1 and 2000"
                );
                let (pane, _) = self.resolve(&args.id)?;
                let text = self.tmux.call(&[
                    "capture-pane",
                    "-p",
                    "-J",
                    "-t",
                    &pane.id,
                    "-S",
                    &format!("-{lines}"),
                ])?;
                self.resolve(&args.id)?;
                // Limit both history lines and unusually wide terminal output.
                let mut text = text.lines().rev().take(lines as usize).collect::<Vec<_>>();
                text.reverse();
                let text = text.join("\n");
                let mut start = text.len().saturating_sub(256 * 1024);
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                Ok(
                    json!({"id":args.id,"text":&text[start..],"truncated":start > 0,"untrusted":true}),
                )
            }
            "read_agent_messages" => {
                let args: ReadMessages = serde_json::from_value(arguments)?;
                let (provider, session_id, conversation, hint) = self.message_target(&args.id)?;
                let result = mcp_messages::read(
                    &provider,
                    &session_id,
                    &conversation,
                    hint.as_deref(),
                    args.cursor.as_deref(),
                )?;
                if let Some(path) = &result.path {
                    self.transcript_paths.insert(args.id.clone(), path.clone());
                }
                let messages: Vec<_> = result
                    .messages
                    .iter()
                    .map(|message| {
                        let mut value = json!({"id":message.id,"text":message.text});
                        if !message.images.is_empty() {
                            value["images"] = json!(message.images);
                        }
                        if !message.image_refs.is_empty() {
                            value["image_refs"] = json!(message.image_refs);
                        }
                        value
                    })
                    .collect();
                let local_root = (provider == "omp")
                    .then(|| {
                        result
                            .path
                            .as_ref()
                            .filter(|path| {
                                path.extension()
                                    .is_some_and(|extension| extension == "jsonl")
                            })
                            .map(|path| path.with_extension("").join("local"))
                    })
                    .flatten();
                Ok(json!({
                    "id": args.id,
                    "cursor": result.cursor,
                    "messages": messages,
                    "supported": result.supported,
                    "has_more": result.has_more,
                    "reset": result.reset,
                    "untrusted": true,
                    "local_root": local_root,
                }))
            }
            "read_agent_progress" => {
                let args: ReadProgress = serde_json::from_value(arguments)?;
                let (provider, session_id, conversation, hint) = self.message_target(&args.id)?;
                let result = mcp_messages::read_progress(
                    &provider,
                    &session_id,
                    &conversation,
                    hint.as_deref(),
                    args.cursor.as_deref(),
                    args.from_turn_start,
                )?;
                if let Some(path) = result.path {
                    self.transcript_paths.insert(args.id.clone(), path);
                }
                Ok(json!({
                    "id": args.id,
                    "supported": result.supported,
                    "cursor": result.cursor,
                    "text": result.text,
                    "turn_id": result.turn_id,
                    "reset": result.reset,
                }))
            }
            "read_agent_question" => {
                let args: Id = serde_json::from_value(arguments)?;
                let (_, agent) = self.resolve(&args.id)?;
                let start = &self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start;
                let inspection = crate::interactive::inspect(&agent, start)?;
                self.resolve(&args.id)?;
                Ok(json!({
                    "id":args.id,
                    "question_pending":agent.question_pending,
                    "question":inspection.as_ref().and_then(|inspection| inspection.question.as_ref()),
                    "images_supported":inspection.as_ref().is_some_and(|inspection| inspection.images_supported),
                }))
            }
            "answer_agent_question" => {
                let args: AnswerQuestion = serde_json::from_value(arguments)?;
                let (_, agent) = match self.writable(&args.id, false) {
                    Ok(target) => target,
                    Err(_) => return Ok(json!({"id":args.id,"submitted":false,"rejected":true})),
                };
                let start = &self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start;
                match crate::interactive::answer(
                    &agent,
                    start,
                    &args.question_id,
                    &args.answers,
                    args.cancel,
                ) {
                    Ok(()) => Ok(json!({"id":args.id,"submitted":true})),
                    Err(error) if crate::interactive::rejected(&error) => {
                        Ok(json!({"id":args.id,"submitted":false,"rejected":true}))
                    }
                    Err(error) => Err(error),
                }
            }
            "send_message" => {
                let args: Send = serde_json::from_value(arguments)?;
                ensure!(
                    !args.text.trim().is_empty() && args.text.len() <= 64 * 1024,
                    "text must contain 1..65536 bytes"
                );
                ensure!(
                    !args
                        .text
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t'),
                    "Control characters are not allowed in prompts"
                );
                let (pane, agent) = self.writable(&args.id, false)?;
                ensure!(
                    !agent.question_pending,
                    "Structured questions must be answered through their native dialog"
                );
                let start = &self
                    .agents
                    .get(&args.id)
                    .context("Agent identity unavailable")?
                    .start;
                ensure!(
                    crate::interactive::inspect(&agent, start)?
                        .is_none_or(|inspection| inspection.question.is_none()),
                    "Structured questions must be answered through their native dialog"
                );
                let target = Target::new(&pane)?;
                target.paste(&self.tmux, &args.text)?;
                let (_, agent) = self.writable(&args.id, false)?;
                ensure!(
                    !agent.question_pending,
                    "A structured question opened before prompt submission"
                );
                target.key(
                    &self.tmux,
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                )?;
                Ok(json!({"id":args.id,"submitted":true,"completed":false}))
            }
            "interrupt_agent" => {
                let args: Id = serde_json::from_value(arguments)?;
                let (pane, _) = self.writable(&args.id, true)?;
                Target::new(&pane)?.key(
                    &self.tmux,
                    KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                )?;
                Ok(json!({"id":args.id,"interrupt_sent":true}))
            }
            "create_agent" => {
                let args: Create = serde_json::from_value(arguments)?;
                ensure!(
                    matches!(
                        args.provider.as_str(),
                        "codex" | "omp" | "claude" | "opencode"
                    ),
                    "Unsupported provider"
                );
                ensure!(
                    !args.project.is_empty()
                        && !args.project.starts_with('-')
                        && !args.project.contains([':', '.'])
                        && !args.project.chars().any(char::is_control),
                    "Invalid project session name"
                );
                let cwd = Path::new(&args.cwd);
                ensure!(
                    cwd.is_absolute() && cwd.is_dir() && !args.cwd.chars().any(char::is_control),
                    "cwd must be an existing absolute directory"
                );
                let executable =
                    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                        .map(|directory| cwd.join(directory).join(&args.provider))
                        .find(|path| {
                            path.metadata()
                                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                        })
                        .context("Provider executable is not available in PATH")?;
                // Two argv entries force tmux direct exec, even without provider options.
                let target = self.tmux.call(&[
                    "new-session",
                    "-d",
                    "-P",
                    "-F",
                    "#{session_id}:#{window_id}.#{pane_id}",
                    "-s",
                    &args.project,
                    "-c",
                    &args.cwd.replace('#', "##"),
                    "--",
                    "/usr/bin/env",
                    executable.to_str().context("Non-UTF8 provider path")?,
                ])?;
                Ok(
                    json!({"target":target.trim(),"provider":args.provider,"next":"Call list_agents after startup; human trust/setup prompts may require intervention"}),
                )
            }
            "list_history" => {
                empty(&arguments)?;
                let (server, panes) = self.snapshot()?;
                let mut entries = Vec::new();
                for entry in history::refresh(&server, &panes, 256) {
                    let id = if let Some((id, _)) = self.archives.iter().find(|(_, old)| {
                        old.agent_key() == entry.agent_key() && old.session_id == entry.session_id
                    }) {
                        id.clone()
                    } else {
                        self.next += 1;
                        format!("history-{}-{}", self.namespace, self.next)
                    };
                    let mut value = serde_json::to_value(&entry)?;
                    value["id"] = json!(id);
                    value["exited"] = json!(entry.exited);
                    value["resumed"] = json!(self.resumed.contains(&id));
                    self.archives.insert(id, entry);
                    entries.push(value);
                }
                Ok(json!({"entries":entries}))
            }
            "resume_agent" => {
                let args: Id = serde_json::from_value(arguments)?;
                ensure!(
                    !self.resumed.contains(&args.id),
                    "This history entry has already been resumed by this connection"
                );
                let entry = self
                    .archives
                    .get(&args.id)
                    .context("Unknown history handle; call list_history first")?
                    .clone();
                let (server, panes) = self.snapshot()?;
                let current = history::refresh(&server, &panes, 256)
                    .into_iter()
                    .find(|current| {
                        current.agent_key() == entry.agent_key()
                            && current.session_id == entry.session_id
                    })
                    .context("History entry no longer exists")?;
                ensure!(current.exited, "Conversation is already running");
                ensure!(
                    !panes
                        .iter()
                        .flat_map(|p| &p.agents)
                        .any(|agent| agent.provider == current.provider
                            && !current.session_id.is_empty()
                            && agent.session_id == current.session_id),
                    "Conversation is already running"
                );
                let target = self.tmux.restore(&current)?;
                self.resumed.insert(args.id);
                Ok(json!({"target":target,"next":"Call list_agents after startup"}))
            }
            "wait_for_agent" => {
                let args: Wait = serde_json::from_value(arguments)?;
                let seconds = args.timeout_seconds.unwrap_or(10);
                ensure!(seconds <= 30, "timeout_seconds must be between 0 and 30");
                let expected = self
                    .agents
                    .get(&args.id)
                    .context("Unknown agent handle; call list_agents first")?
                    .clone();
                let (_, initial) = self.resolve(&args.id)?;
                let deadline = Instant::now() + Duration::from_secs(seconds);
                loop {
                    let (pane, agent) = match self.resolve(&args.id) {
                        Ok(value) => value,
                        Err(error) => {
                            return Ok(
                                json!({"id":args.id,"unavailable":true,"changed":true,"timed_out":false,"detail":error.to_string()}),
                            );
                        }
                    };
                    let changed = agent.state != initial.state
                        || agent.updated_ms != initial.updated_ms
                        || agent.session_id != initial.session_id;
                    let reached = args.state.map_or(changed, |state| agent.state == state);
                    if reached || Instant::now() >= deadline {
                        return Ok(
                            json!({"agent":Self::describe(&args.id, &pane, &agent, &expected),"changed":changed,"timed_out":!reached}),
                        );
                    }
                    thread::sleep(
                        Duration::from_millis(200)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
            }
            _ => bail!("Unknown tool: {name}"),
        }
    }
}

fn empty(value: &Value) -> Result<()> {
    ensure!(
        value.as_object().is_some_and(|object| object.is_empty()),
        "Expected an empty arguments object"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_keys_follow_socket_and_session_not_process_lifetime() {
        let before = conversation_key("/tmp/socket,1,10,boot-a", "omp", 20, "30", "thread");
        let resumed = conversation_key("/tmp/socket,2,40,boot-b", "omp", 50, "60", "thread");
        assert_eq!(before, resumed);
        assert_ne!(
            before,
            conversation_key("/tmp/other,2,40,boot-b", "omp", 50, "60", "thread")
        );
        assert_ne!(
            before,
            conversation_key("/tmp/socket,2,40,boot-b", "codex", 50, "60", "thread")
        );
        assert_ne!(
            before,
            conversation_key("/tmp/socket,2,40,boot-b", "omp", 50, "60", "other")
        );
    }

    #[test]
    fn process_keys_distinguish_restarts_and_supply_the_missing_session_fallback() {
        let server = "/tmp/socket,1,10,boot-a";
        let process = process_key(server, "omp", 20, "30");
        assert_eq!(process, conversation_key(server, "omp", 20, "30", ""));
        assert_ne!(process, process_key(server, "omp", 20, "31"));
        assert_ne!(
            process,
            process_key("/tmp/socket,1,10,boot-b", "omp", 20, "30")
        );
        assert_ne!(process, conversation_key(server, "omp", 20, "30", "thread"));
    }
}
