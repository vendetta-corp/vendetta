//! What the app's Live Activities show: the status activity, counted from
//! the Overview's lanes with a row per busy project, and the agents' own, as
//! the router last listed them. `crate::live_activity` pushes both.

use super::{App, State, wire};
use crate::Destination;
use vendetta_kit::live::{Content, ProjectRow, Summary, Tone};

/// An agent's or plugin's activity as the app shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AgentLive {
    /// The worker's id: `agent:KEY`, `plugin:NAME`, or `root`.
    pub id: String,
    pub content: Content,
    pub active: bool,
    pub started_ms: i64,
    pub dismiss_ms: Option<i64>,
}

/// The status activity's content.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StatusLive {
    pub content: Content,
}

/// One agent of the Overview's lanes, with its chat here.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LaneAgent {
    pub title: String,
    pub topic: Option<String>,
    pub approval: bool,
}

/// The Overview's live lanes as the router last read them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lanes {
    pub needs: Vec<LaneAgent>,
    pub working: Vec<LaneAgent>,
    pub projects: Vec<crate::router::ProjectCount>,
    pub usage: Vec<vendetta_kit::live::Usage>,
}

fn approval_text(approval: &wire::Approval) -> String {
    approval
        .title
        .clone()
        .or_else(|| approval.code.clone())
        .or_else(|| approval.path.clone())
        .unwrap_or_else(|| approval.tool.clone())
}

/// At most `limit` characters on one line.
fn line(text: &str, limit: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let mut out: String = flat.chars().take(limit - 1).collect();
    out.push('…');
    out
}

/// What started an agent's or a plugin's activity, as its small line names
/// it: an agent as its chat is titled (else its title), a plugin or process
/// by its name.
fn source(
    state: &State,
    origin: Option<&crate::router::Origin>,
    topic: Option<&str>,
) -> Option<String> {
    use crate::router::OriginKind;
    let origin = origin?;
    let name = match origin.kind {
        OriginKind::Agent if topic.is_some() => super::topics::titled(state, topic).0,
        OriginKind::Agent => {
            vendetta_app_wire::clean_title(&crate::router::origin_name(origin)?, None)
        }
        OriginKind::Plugin | OriginKind::Process => crate::router::origin_name(origin)?,
    };
    let name = line(&name, vendetta_kit::live::MAX_SOURCE);
    (!name.is_empty()).then_some(name)
}

impl State {
    /// `lanes {asking, approvals, working}`: the Overview's Needs you lane
    /// split into questions and approvals, and its Working lane, counted as
    /// the status activity counts them; `None` until the router has read the
    /// overview.
    pub(crate) fn lanes_frame(&self) -> Option<serde_json::Value> {
        let lanes = self.lanes.as_ref()?;
        let approvals = lanes.needs.iter().filter(|agent| agent.approval).count();
        Some(serde_json::json!({
            "type": "lanes",
            "asking": lanes.needs.len() - approvals,
            "approvals": approvals,
            "working": lanes.working.len(),
        }))
    }

    /// What a chat asks: its open question's prompt or approval, newest first.
    fn asks(&self, topic: &str) -> Option<String> {
        self.messages
            .get(&Some(topic.to_owned()))?
            .iter()
            .rev()
            .find_map(|message| {
                if let Some(question) = message.question.as_ref().filter(|q| !q.resolved) {
                    Some(question.prompt.clone())
                } else {
                    message
                        .approval
                        .as_ref()
                        .filter(|approval| approval.decision.is_none())
                        .map(approval_text)
                }
            })
    }

    /// The status activity, counted as the Overview's lanes count, muted
    /// agents and all: the count that needs the owner, else the working one,
    /// and a row per project with agents in either, those needing the owner
    /// first; with something waiting, what the longest wait asks (its text
    /// only with `preview`). A tap opens that chat, else the most recently
    /// active working agent's. Each provider's usage left follows. `None`
    /// until the router has read the overview.
    pub(crate) fn live_status(&self, preview: bool) -> Option<StatusLive> {
        let lanes = self.lanes.as_ref()?;
        let summary = Summary {
            needs: lanes.needs.len() as u32,
            working: lanes.working.len() as u32,
        };
        let projects: Vec<ProjectRow> = lanes
            .projects
            .iter()
            .take(vendetta_kit::live::MAX_PROJECTS)
            .map(|row| ProjectRow {
                name: line(&row.name, vendetta_kit::live::MAX_PROJECT_NAME),
                color: row.color,
                needs: row.needs,
                working: row.working,
            })
            .collect();
        let more = (lanes.projects.len() > projects.len())
            .then(|| (lanes.projects.len() - projects.len()) as u32);
        let first = lanes.needs.first();
        let subtitle = first.map(|first| {
            let asked = first.topic.as_deref().and_then(|topic| self.asks(topic));
            match asked {
                Some(text) if preview && !text.trim().is_empty() => {
                    line(&text, vendetta_kit::live::MAX_SUBTITLE)
                }
                _ if first.approval => "Approval waiting".into(),
                _ => "Question waiting".into(),
            }
        });
        let (icon, tone) = if first.is_some_and(|first| first.approval) {
            ("hand.raised", Tone::Ask)
        } else if first.is_some() {
            ("questionmark.bubble", Tone::Ask)
        } else if summary.working > 0 {
            ("gearshape.2", Tone::Accent)
        } else {
            ("checkmark.circle", Tone::Ok)
        };
        let title = projects
            .first()
            .map_or_else(|| "All quiet".to_owned(), |row| row.name.clone());
        let content = Content {
            title: line(&title, vendetta_kit::live::MAX_TITLE),
            subtitle,
            icon: Some(icon.into()),
            tone: Some(tone),
            summary: Some(summary),
            projects,
            more,
            usage: lanes.usage.clone(),
            topic: first
                .or(lanes.working.first())
                .and_then(|agent| agent.topic.clone()),
            ..Content::default()
        };
        Some(StatusLive { content })
    }
}

impl App {
    /// Keeps the Overview's lanes for the status activity, each agent with
    /// its chat here.
    pub(super) fn set_lanes(&mut self, source: &crate::router::StatusSource) {
        let mut state = self.hub.lock();
        let agent = |agent: &crate::router::StatusAgent, state: &State| LaneAgent {
            title: agent.title.clone(),
            topic: agent
                .destination
                .as_ref()
                .and_then(|destination| Self::check(state, destination).ok())
                .flatten(),
            approval: agent.approval,
        };
        let lanes = Lanes {
            needs: source.needs.iter().map(|a| agent(a, &state)).collect(),
            working: source.working.iter().map(|a| agent(a, &state)).collect(),
            projects: source.projects.clone(),
            usage: source.usage.clone(),
        };
        let before = state.lanes_frame();
        state.lanes = Some(lanes);
        // The home screen's counts follow the Overview's lanes, as the status
        // activity does: every open device hears of a change at once.
        let after = state.lanes_frame();
        if before != after
            && let Some(frame) = after
        {
            let open: Vec<u64> = state.open.iter().copied().collect();
            for connection in open {
                state.reply(connection, frame.clone());
            }
            drop(state);
            self.hub.changed.notify_all();
        }
    }

    /// Keeps the worker's list for the push thread, each with its chat.
    pub(super) fn set_live(
        &mut self,
        activities: &[(crate::router::LiveListed, Option<Destination>)],
    ) {
        let mut state = self.hub.lock();
        state.live = activities
            .iter()
            .map(|(activity, destination)| {
                let mut content = activity.content.clone();
                content.topic = destination
                    .as_ref()
                    .and_then(|destination| Self::check(&state, destination).ok())
                    .flatten();
                content.source = source(&state, activity.origin.as_ref(), content.topic.as_deref());
                AgentLive {
                    id: activity.id.clone(),
                    content,
                    active: activity.state == "active",
                    started_ms: activity.started_ms,
                    dismiss_ms: activity.dismiss_ms,
                }
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Transport;
    use crate::router::{StatusAgent, StatusSource};
    use std::sync::{Arc, atomic::AtomicBool};

    fn question(prompt: &str) -> wire::Question {
        wire::Question {
            step: None,
            steps: None,
            review: false,
            prompt: prompt.into(),
            multi: false,
            freeform: true,
            options: Vec::new(),
            actions: Vec::new(),
            extras: Vec::new(),
            submits_on_pick: false,
            resolved: false,
            answerable: None,
        }
    }

    fn app() -> (tempfile::TempDir, Arc<super::super::Hub>, App) {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            directory.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let hub = Arc::new(super::super::Hub::open(directory.path().to_path_buf()).unwrap());
        let app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
        (directory, hub, app)
    }

    fn agent(title: &str, destination: Option<Destination>, approval: bool) -> StatusAgent {
        StatusAgent {
            title: title.into(),
            destination,
            approval,
        }
    }

    #[test]
    fn the_status_counts_the_overviews_lanes_and_shows_who_waits_longest() {
        let (_directory, hub, mut app) = app();
        assert_eq!(
            hub.lock().live_status(true),
            None,
            "nothing before the overview is read"
        );
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let asks = app.create("? vendetta / migration", Some(&group)).unwrap();
        // A chat's name says nothing to the status: the overview does.
        let stale = app
            .create("▶ dot / Setting Up World of Warcraft", Some(&group))
            .unwrap();
        let topic = asks.thread.clone().unwrap();
        {
            let mut state = hub.lock();
            let mut message = wire::Message::new(
                "m1".into(),
                Some(topic.clone()),
                wire::Sender::Agent,
                1_000,
                wire::Kind::Text,
                "Run the   migration\nnow?".into(),
            );
            message.question = Some(question("Run the   migration\nnow?"));
            state.push_message(message);
        }
        let row = |name: &str, color, needs, working| crate::router::ProjectCount {
            name: name.into(),
            color,
            needs,
            working,
        };
        let busy: Vec<_> = vec![
            row("vendetta", Some(6), 1, 0),
            row("team", Some(2), 0, 2),
            row("dot", Some(0), 0, 1),
            row("fit", None, 0, 1),
            row("web", Some(9), 0, 1),
            row("ios", Some(4), 0, 1),
        ];
        app.live_status(&StatusSource {
            needs: vec![agent("migration", Some(asks.clone()), false)],
            working: vec![
                agent("member a", None, false),
                agent("member b", None, false),
            ],
            projects: busy.clone(),
            usage: Vec::new(),
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 1,
                working: 2
            })
        );
        let names: Vec<_> = content.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["vendetta", "team", "dot", "fit"]);
        assert_eq!(
            (content.projects[0].color, content.projects[0].needs),
            (Some(6), 1)
        );
        assert_eq!(content.more, Some(2));
        assert_eq!(content.subtitle.as_deref(), Some("Run the migration now?"));
        assert_eq!(content.topic.as_deref(), Some(topic.as_str()));
        vendetta_kit::live::validate(&content, 0).unwrap();
        assert!(serde_json::to_vec(&content).unwrap().len() < 1024);
        let private = hub.lock().live_status(false).unwrap().content;
        assert_eq!(private.subtitle.as_deref(), Some("Question waiting"));

        // Nothing needs the owner: rows only, and a tap opens the most
        // recently active working agent, never an idle one whose chat still
        // reads running.
        app.live_status(&StatusSource {
            needs: Vec::new(),
            working: vec![
                agent("Deploy the docs", None, false),
                agent("member b", None, false),
            ],
            projects: vec![row("team", Some(2), 0, 2)],
            usage: Vec::new(),
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 0,
                working: 2
            })
        );
        assert_eq!((content.subtitle, content.more), (None, None));
        assert_ne!(content.topic, stale.thread);

        app.live_status(&StatusSource::default());
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            (content.title.as_str(), content.projects.len()),
            ("All quiet", 0)
        );
    }

    #[test]
    fn open_devices_hear_the_overviews_counts_once_per_change() {
        let (_directory, hub, mut app) = app();
        hub.lock().open.insert(7);
        let source = StatusSource {
            needs: vec![agent("a", None, false), agent("b", None, true)],
            working: vec![agent("muted member", None, false)],
            projects: Vec::new(),
            usage: Vec::new(),
        };
        app.live_status(&source);
        app.live_status(&source);
        let frames: Vec<_> = std::mem::take(&mut hub.lock().direct)
            .into_iter()
            .map(|direct| (direct.connection, direct.payload))
            .collect();
        assert_eq!(
            frames,
            [(
                7,
                serde_json::json!({"type": "lanes", "asking": 1, "approvals": 1, "working": 1})
            )]
        );
        app.live_status(&StatusSource::default());
        assert_eq!(
            hub.lock().direct[0].payload,
            serde_json::json!({"type": "lanes", "asking": 0, "approvals": 0, "working": 0})
        );
    }

    #[test]
    fn agents_own_activities_carry_their_chat() {
        let (_directory, hub, mut app) = app();
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let coach = app.create("✓ fit / coach", Some(&group)).unwrap();
        let listed = crate::router::LiveListed {
            id: "agent:coach".into(),
            conversation_key: Some("coach".into()),
            content: Content {
                title: "Squats".into(),
                ..Content::default()
            },
            started_ms: 1,
            updated_ms: 1,
            state: "active".into(),
            dismiss_ms: None,
            origin: None,
        };
        app.live_activities(&[(listed, Some(coach.clone()))]);
        let live = hub.lock().live.clone();
        assert_eq!(live[0].content.topic, coach.thread);
        assert!(live[0].active);
    }

    #[test]
    fn activities_name_their_source_an_agent_as_its_chat() {
        let (_directory, hub, mut app) = app();
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let coach = app.create("✓ fit / coach", Some(&group)).unwrap();
        let listed = |id: &str, origin: serde_json::Value| crate::router::LiveListed {
            id: id.into(),
            conversation_key: None,
            content: Content {
                title: "Squats".into(),
                ..Content::default()
            },
            started_ms: 1,
            updated_ms: 1,
            state: "active".into(),
            dismiss_ms: None,
            origin: serde_json::from_value(origin).unwrap(),
        };
        let long = "x".repeat(60);
        app.live_activities(&[
            (
                listed("a", serde_json::json!({"kind": "agent", "name": "ignored", "conversation_key": "c"})),
                Some(coach.clone()),
            ),
            (listed("b", serde_json::json!({"kind": "agent", "name": "✳ Coach"})), None),
            (listed("p", serde_json::json!({"kind": "process", "name": long})), None),
            (listed("g", serde_json::json!({"kind": "plugin", "name": "github"})), None),
            (listed("n", serde_json::Value::Null), None),
        ]);
        let live = hub.lock().live.clone();
        let sources: Vec<Option<String>> = live
            .iter()
            .map(|activity| activity.content.source.clone())
            .collect();
        let chat = super::super::topics::titled(&hub.lock(), coach.thread.as_deref()).0;
        assert_eq!(
            sources,
            [
                Some(chat),
                Some("Coach".to_owned()),
                Some(format!("{}…", "x".repeat(39))),
                Some("github".to_owned()),
                None,
            ]
        );
        for activity in &live {
            vendetta_kit::live::validate(&activity.content, 0).unwrap();
        }
    }
}
