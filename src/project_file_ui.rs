//! The chooser's view of project files: what the worker's `project_files`
//! lists, the declared agents not running yet, and the owner's decisions
//! (trust, approve, stop trusting, start), each confirmed with what it will
//! run and sent with the file's hash as the worker showed it.
use crate::icons::{Icon, IconSet};
use muxscope_protocol::Provider;
use ratatui::prelude::*;
use serde_json::{Value, json};

const FG: Color = Color::Rgb(205, 214, 244);
const MUTED: Color = Color::Rgb(127, 132, 156);

/// A project's `muxscope.toml`, as `project_files` lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct File {
    pub folder: String,
    pub project: String,
    pub hash: String,
    /// `untrusted`, `invalid`, `missing`, or `trusted`.
    pub state: String,
    pub error: Option<String>,
    pub agents: Vec<Agent>,
    pub schedules: Vec<String>,
    /// `(kind, id)` of what a trusted file added that waits for approval.
    pub pending: Vec<(String, String)>,
    /// The file as the chooser read it, only while its hash is the one the
    /// worker showed: what a decision lists.
    pub read: Option<Read>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Agent {
    pub id: String,
    pub name: Option<String>,
    pub state: String,
    pub reason: Option<String>,
    pub conversation_key: Option<String>,
    /// Its declared manager's id in the same file.
    pub manager: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Read {
    pub agents: Vec<ReadAgent>,
    pub schedules: Vec<ReadSchedule>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadAgent {
    pub id: String,
    pub name: Option<String>,
    pub provider: Provider,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub manager: bool,
    pub managed_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadSchedule {
    pub id: String,
    pub timing: String,
    pub target: String,
}

/// A listed agent's or conversation's `declared`: its file, id, and state
/// (`running`, `paused`, `failed`, or `superseded`) with the failure's reason.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Mark {
    pub folder: String,
    pub id: String,
    pub state: String,
    pub reason: Option<String>,
}

/// A `list_agents` or `list_history` entry's `declared`.
pub(crate) fn mark(value: &Value) -> Option<Mark> {
    let declared = value
        .get("declared")
        .filter(|declared| declared.is_object())?;
    let failed = declared["failed"].as_str().map(str::to_owned);
    Some(Mark {
        folder: declared["folder"].as_str()?.to_owned(),
        id: declared["id"].as_str()?.to_owned(),
        state: if failed.is_some() {
            "failed"
        } else if declared["paused"] == true {
            "paused"
        } else {
            "running"
        }
        .into(),
        reason: failed,
    })
}

/// The tree row key of a declared agent not running yet.
pub(crate) fn row_key(folder: &str, id: &str) -> String {
    format!("{ROW_PREFIX}{folder}\x1f{id}")
}

pub(crate) const ROW_PREFIX: &str = "declared:";

impl Agent {
    pub(crate) fn shown_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

impl File {
    pub(crate) fn read_agent(&self, id: &str) -> Option<&ReadAgent> {
        self.read
            .as_ref()?
            .agents
            .iter()
            .find(|agent| agent.id == id)
    }

    /// An agent's declared manager: the worker's, else the file's as read here.
    pub(crate) fn manager_of(&self, agent: &Agent) -> Option<String> {
        agent
            .manager
            .clone()
            .or_else(|| self.read_agent(&agent.id)?.managed_by.clone())
    }

    /// The agent's name as the file declares it, else its id.
    pub(crate) fn name_of(&self, id: &str) -> String {
        self.agents
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| agent.shown_name().to_owned())
            .unwrap_or_else(|| id.to_owned())
    }

    /// The file's mark beside its project, when it needs the owner.
    pub(crate) fn icon(&self) -> Option<Icon> {
        match self.state.as_str() {
            "untrusted" => Some(Icon::Untrusted),
            "invalid" => Some(Icon::Invalid),
            "missing" => Some(Icon::Missing),
            _ if !self.pending.is_empty() => Some(Icon::Awaiting),
            _ => None,
        }
    }
}

/// The mark of a declared agent's state; none while it runs.
pub(crate) fn agent_icon(state: &str, reason: Option<&str>) -> Option<Icon> {
    Some(match state {
        "paused" => Icon::Paused,
        "failed" if reason.is_some_and(|reason| reason.starts_with("start_uncertain")) => {
            Icon::Uncertain
        }
        "failed" => Icon::Failed,
        "superseded" => Icon::Superseded,
        "awaiting_approval" => Icon::Awaiting,
        "untrusted" => Icon::Untrusted,
        "waiting" | "starting" => Icon::Clock,
        _ => return None,
    })
}

/// Whether the owner's start applies: a paused or failed declared agent.
pub(crate) fn startable(state: &str) -> bool {
    matches!(state, "paused" | "failed")
}

/// The files in a `project_files` listing, keeping what `previous` read of a
/// file whose hash is unchanged.
pub(crate) fn parse(listing: &Value, previous: &[File], master: Option<&str>) -> Vec<File> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let mut files = Vec::new();
    for value in listing["files"].as_array().into_iter().flatten() {
        let mut file = File {
            folder: text(&value["folder"]).unwrap_or_default(),
            project: text(&value["project"]).unwrap_or_default(),
            hash: text(&value["hash"]).unwrap_or_default(),
            state: text(&value["state"]).unwrap_or_default(),
            error: text(&value["error"]),
            agents: value["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|agent| Agent {
                    id: text(&agent["id"]).unwrap_or_default(),
                    name: text(&agent["name"]),
                    state: text(&agent["state"]).unwrap_or_default(),
                    reason: text(&agent["reason"]),
                    conversation_key: text(&agent["conversation_key"]),
                    manager: text(&agent["manager"]),
                })
                .collect(),
            schedules: value["schedules"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|schedule| text(&schedule["id"]))
                .collect(),
            pending: value["pending"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| Some((text(&item["kind"])?, text(&item["id"])?)))
                .collect(),
            read: None,
        };
        if file.folder.is_empty() {
            continue;
        }
        file.read = match previous
            .iter()
            .find(|old| old.folder == file.folder && old.hash == file.hash)
        {
            Some(old) => old.read.clone(),
            None => read(&file.folder, &file.hash, master),
        };
        files.push(file);
    }
    files
}

/// The file in `folder` as the chooser reads and checks it, only when its
/// content is the one the worker showed as `hash`.
fn read(folder: &str, hash: &str, master: Option<&str>) -> Option<Read> {
    let path = std::path::Path::new(folder);
    let text = crate::project_file::read(path).ok()??;
    if hash.is_empty() || crate::project_file::content_hash(Some(&text)) != hash {
        return None;
    }
    let checked = crate::project_file::check(path, &text, master).ok()?;
    Some(Read {
        agents: checked
            .agents
            .iter()
            .map(|agent| ReadAgent {
                id: agent.id.clone(),
                name: agent.name.clone(),
                provider: agent.provider,
                model: agent.model.clone(),
                effort: agent.effort.clone(),
                manager: agent.manager,
                managed_by: agent.managed_by.clone(),
            })
            .collect(),
        schedules: checked
            .schedules
            .iter()
            .filter_map(|schedule| {
                let source = schedule.source.as_ref()?;
                let timing = match (&schedule.cron, &schedule.at) {
                    (Some(cron), _) => format!(
                        "cron {cron} {}",
                        schedule.timezone.as_deref().unwrap_or("UTC")
                    ),
                    (None, Some(at)) => format!("once at {at}"),
                    (None, None) => "run now only".into(),
                };
                let target = match &source.agent {
                    Some(agent) => format!("prompts {agent}"),
                    None => format!(
                        "{} {} agent",
                        if schedule.reuse { "the same" } else { "a new" },
                        Provider::parse(&schedule.provider).map_or_else(
                            || schedule.provider.clone(),
                            |provider| crate::dialog::provider_name(provider).to_owned()
                        )
                    ),
                };
                Some(ReadSchedule {
                    id: source.id.clone(),
                    timing,
                    target,
                })
            })
            .collect(),
    })
}

/// What the owner decides about a file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Decision {
    Trust,
    Untrust,
    /// Approve these `(kind, id)` items it added.
    Approve(Vec<(String, String)>),
}

/// A decision waiting for the owner's confirmation, with what it lists.
#[derive(Clone, Debug)]
pub(crate) struct Confirm {
    pub folder: String,
    pub hash: String,
    pub decision: Decision,
    pub title: String,
    pub lines: Vec<Line<'static>>,
    pub note: String,
}

/// The decision the trust key makes on `file`: trusting it, approving what
/// it added (or only `only`), or stopping trusting it. Refused, with why,
/// when the chooser cannot list exactly what the file as shown would run.
pub(crate) fn decide(
    file: &File,
    only: Option<(&str, &str)>,
    icons: &IconSet,
) -> Result<Confirm, String> {
    let file_name = format!("{}/muxscope.toml", file.folder.trim_end_matches('/'));
    let pending: Vec<(String, String)> = match only {
        Some((kind, id)) => vec![(kind.to_owned(), id.to_owned())],
        None => file.pending.clone(),
    };
    let decision = match file.state.as_str() {
        "untrusted" => Decision::Trust,
        "invalid" if !pending.is_empty() || file.error.is_some() => {
            return Err(format!(
                "{file_name} does not check, so nothing in it can be trusted or approved: {}",
                file.error.as_deref().unwrap_or("fix it first")
            ));
        }
        _ if !pending.is_empty() => Decision::Approve(pending),
        _ => Decision::Untrust,
    };
    if decision == Decision::Untrust {
        return Ok(Confirm {
            folder: file.folder.clone(),
            hash: file.hash.clone(),
            decision,
            title: format!("Stop trusting {}'s muxscope.toml?", file.project),
            lines: vec![Line::styled(file_name, Style::default().fg(MUTED))],
            note: "Its agents keep running as ordinary agents, and its schedules are removed. Trusting it again picks up the same conversations.".into(),
        });
    }
    let read = file.read.as_ref().ok_or_else(|| {
        format!(
            "{file_name} changed since the worker read it, or cannot be read here; try again in a moment."
        )
    })?;
    let wanted = |kind: &str, id: &str| match &decision {
        Decision::Approve(items) => items.iter().any(|(k, i)| k == kind && i == id),
        _ => true,
    };
    let muted = Style::default().fg(MUTED);
    let mut lines = vec![Line::styled(file_name.clone(), muted)];
    let agents: Vec<&ReadAgent> = read
        .agents
        .iter()
        .filter(|agent| wanted("agent", &agent.id))
        .collect();
    let schedules: Vec<&ReadSchedule> = read
        .schedules
        .iter()
        .filter(|schedule| wanted("schedule", &schedule.id))
        .collect();
    if agents.is_empty() && schedules.is_empty() {
        return Err(format!(
            "{file_name} changed since the worker read it; try again in a moment."
        ));
    }
    if !agents.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Starts and keeps running:",
            Style::default().fg(FG),
        ));
        for agent in &agents {
            let (glyph, color) = icons.provider(agent.provider);
            let mut spans = vec![
                Span::styled(format!("  {glyph} "), Style::default().fg(color)),
                Span::styled(
                    agent.name.clone().unwrap_or_else(|| agent.id.clone()),
                    Style::default().fg(FG).bold(),
                ),
                Span::styled(format!(" ({})", agent.id), muted),
            ];
            let mut about = vec![crate::dialog::provider_name(agent.provider).to_owned()];
            about.extend(agent.model.clone());
            about.extend(agent.effort.clone());
            if agent.manager {
                about.push(format!("{} manages a team", icons.get(Icon::Manager)));
            }
            if let Some(manager) = &agent.managed_by {
                about.push(format!("in {}'s team, muted", file.name_of(manager)));
            }
            spans.push(Span::styled(format!(" · {}", about.join(" · ")), muted));
            lines.push(Line::from(spans));
        }
    }
    if !schedules.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled("Schedules:", Style::default().fg(FG)));
        for schedule in &schedules {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {} ", schedule.id),
                    Style::default().fg(FG).bold(),
                ),
                Span::styled(
                    format!("· {} · {}", schedule.timing, schedule.target),
                    muted,
                ),
            ]));
        }
    }
    let (title, note) = match &decision {
        Decision::Trust => (
            format!("Trust {}'s muxscope.toml?", file.project),
            "Later edits to these apply without asking; anything the file adds later waits for your approval.",
        ),
        _ => (
            format!("Approve what {}'s muxscope.toml added?", file.project),
            "Started or scheduled on the worker's next pass; later edits to them apply without asking.",
        ),
    };
    Ok(Confirm {
        folder: file.folder.clone(),
        hash: file.hash.clone(),
        decision,
        title,
        lines,
        note: note.into(),
    })
}

/// Sends a confirmed decision, one call per item; an unknown outcome is never
/// retried. The notice for the footer, or why it was refused.
pub(crate) fn send(server: &crate::server::Server, confirm: &Confirm) -> Result<String, String> {
    let refused = |error: anyhow::Error| format!("{error:#}");
    match &confirm.decision {
        Decision::Trust | Decision::Untrust => {
            let trusted = confirm.decision == Decision::Trust;
            let mut params = json!({"folder": confirm.folder, "trusted": trusted});
            if trusted {
                params["hash"] = json!(confirm.hash);
            }
            server.call("trust_project", params).map_err(refused)?;
            Ok(if trusted {
                "Trusted; its agents start a few at a time.".into()
            } else {
                "No longer trusted; its agents run on unmanaged.".into()
            })
        }
        Decision::Approve(items) => {
            for (done, (kind, id)) in items.iter().enumerate() {
                server
                    .call(
                        "approve_project_item",
                        json!({"folder": confirm.folder, "kind": kind, "id": id,
                            "hash": confirm.hash}),
                    )
                    .map_err(|error| {
                        format!("{} approved; {kind} {id} was not: {error:#}", done)
                    })?;
            }
            Ok(format!(
                "Approved {} item{}.",
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            ))
        }
    }
}

/// Starts a paused or failed declared agent again.
pub(crate) fn start(
    server: &crate::server::Server,
    folder: &str,
    id: &str,
) -> Result<String, String> {
    server
        .call("start_declared", json!({"folder": folder, "id": id}))
        .map(|_| "Starting it on the worker's next pass.".into())
        .map_err(|error| format!("{error:#}"))
}

/// What the preview shows of a file: where it is, its state and why, and
/// what it declares.
pub(crate) fn detail(file: &File, icons: &IconSet, trust_key: &str) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let mut lines = vec![Line::styled(
        format!(
            "{} {}/muxscope.toml",
            icons.get(Icon::Declared),
            file.folder.trim_end_matches('/')
        ),
        Style::default().fg(FG).bold(),
    )];
    let state = match file.state.as_str() {
        "untrusted" => format!(
            "{} Waiting for your trust: nothing in it runs. {trust_key} lists what it starts and trusts it.",
            icons.get(Icon::Untrusted)
        ),
        "invalid" => format!(
            "{} Invalid: {}. Nothing changes until it checks.",
            icons.get(Icon::Invalid),
            file.error.as_deref().unwrap_or("it does not check")
        ),
        "missing" => format!(
            "{} Gone or empty: what it declared runs on. {trust_key} stops trusting it.",
            icons.get(Icon::Missing)
        ),
        _ if !file.pending.is_empty() => format!(
            "{} {} item{} added since you trusted it wait{} for approval; {trust_key} lists and approves them.",
            icons.get(Icon::Awaiting),
            file.pending.len(),
            if file.pending.len() == 1 { "" } else { "s" },
            if file.pending.len() == 1 { "s" } else { "" },
        ),
        _ => format!("Trusted. {trust_key} stops trusting it."),
    };
    lines.push(Line::raw(state));
    if !file.agents.is_empty() {
        lines.push(Line::raw(""));
        for agent in &file.agents {
            lines.push(agent_line(file, agent, icons));
        }
    }
    if !file.schedules.is_empty() {
        lines.push(Line::raw(""));
        for id in &file.schedules {
            let timing = file
                .read
                .as_ref()
                .and_then(|read| read.schedules.iter().find(|s| &s.id == id))
                .map(|s| format!(" · {}", s.timing))
                .unwrap_or_default();
            let waiting = if file
                .pending
                .iter()
                .any(|(kind, pending)| kind == "schedule" && pending == id)
            {
                format!(" {}", icons.get(Icon::Awaiting))
            } else {
                String::new()
            };
            lines.push(Line::styled(format!("{id}{timing}{waiting}"), muted));
        }
    }
    lines
}

/// One declared agent: its provider, state mark, name, and reason.
pub(crate) fn agent_line(file: &File, agent: &Agent, icons: &IconSet) -> Line<'static> {
    let provider = file.read_agent(&agent.id).map(|read| read.provider);
    let (glyph, color) = icons.provider(provider);
    let mut spans = vec![Span::styled(
        format!("{glyph} "),
        Style::default().fg(color),
    )];
    if let Some(icon) = agent_icon(&agent.state, agent.reason.as_deref()) {
        spans.push(Span::styled(
            format!("{} ", icons.get(icon)),
            Style::default().fg(MUTED),
        ));
    }
    spans.push(Span::styled(
        agent.shown_name().to_owned(),
        Style::default().fg(FG),
    ));
    if let Some(reason) = &agent.reason {
        spans.push(Span::styled(
            format!(" · {reason}"),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::Icons;

    fn listing(folder: &str, hash: &str, state: &str) -> Value {
        json!({"files": [{"folder": folder, "project": "shop", "hash": hash, "state": state,
            "agents": [
                {"id": "lead", "name": "Lead", "state": "untrusted"},
                {"id": "backend", "state": "paused", "manager": "lead"},
                {"id": "web", "state": "failed", "reason": "start_uncertain: never showed"}],
            "schedules": [{"id": "nightly", "provider": "omp", "reuse": false}], "pending": []}]})
    }

    const TEXT: &str = r#"
[agents.lead]
name = "Lead"
provider = "claude"
model = "opus"
manager = true
brief = "Lead."

[agents.backend]
provider = "codex"
manager = "lead"

[agents.web]
provider = "omp"

[schedules.nightly]
cron = "0 3 * * *"
timezone = "Europe/Athens"
agent = "lead"
prompt = "Review."
"#;

    #[test]
    fn a_listing_reads_states_marks_and_the_file_only_as_shown() {
        let dir = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(dir.path()).unwrap();
        let folder = folder.to_str().unwrap();
        std::fs::write(format!("{folder}/muxscope.toml"), TEXT).unwrap();
        let hash = crate::project_file::content_hash(Some(TEXT));
        let files = parse(&listing(folder, &hash, "untrusted"), &[], None);
        let file = &files[0];
        assert_eq!(
            file.icon().map(|icon| icon as usize),
            Some(Icon::Untrusted as usize)
        );
        assert_eq!(file.manager_of(&file.agents[1]).as_deref(), Some("lead"));
        assert_eq!(
            agent_icon(&file.agents[2].state, file.agents[2].reason.as_deref()).map(|i| i as usize),
            Some(Icon::Uncertain as usize)
        );
        assert!(startable("paused") && startable("failed") && !startable("running"));
        let read = file.read.as_ref().expect("read as shown");
        assert_eq!(read.agents.len(), 3);
        assert_eq!(read.schedules[0].timing, "cron 0 3 * * * Europe/Athens");
        assert_eq!(read.schedules[0].target, "prompts lead");
        // The trust dialog lists every agent with provider and team, and the schedule.
        let icons = IconSet::detect(Icons::Text);
        let confirm = decide(file, None, &icons).unwrap();
        assert_eq!(confirm.decision, Decision::Trust);
        assert_eq!(confirm.hash, hash);
        let text: Vec<String> = confirm
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        let text = text.join("\n");
        assert!(
            text.contains("Lead (lead) · Claude Code · opus · ⚑ manages a team"),
            "{text}"
        );
        assert!(
            text.contains("backend (backend) · Codex · in Lead's team, muted"),
            "{text}"
        );
        assert!(
            text.contains("nightly · cron 0 3 * * * Europe/Athens · prompts lead"),
            "{text}"
        );
        // A file other than the one shown lists nothing and is refused.
        let files = parse(&listing(folder, "0000", "untrusted"), &[], None);
        assert!(files[0].read.is_none());
        assert!(
            decide(&files[0], None, &icons)
                .unwrap_err()
                .contains("changed")
        );
        // Pending items are approved alone; a trusted file with none is untrusted.
        let mut trusted = file.clone();
        trusted.state = "trusted".into();
        trusted.pending = vec![("schedule".into(), "nightly".into())];
        let confirm = decide(&trusted, None, &icons).unwrap();
        assert_eq!(
            confirm.decision,
            Decision::Approve(vec![("schedule".into(), "nightly".into())])
        );
        assert_eq!(confirm.lines.len(), 4, "{:?}", confirm.lines);
        trusted.pending.clear();
        assert_eq!(
            decide(&trusted, None, &icons).unwrap().decision,
            Decision::Untrust
        );
        let mut invalid = file.clone();
        invalid.state = "invalid".into();
        invalid.error = Some("unknown key".into());
        assert!(
            decide(&invalid, None, &icons)
                .unwrap_err()
                .contains("unknown key")
        );
    }
}
