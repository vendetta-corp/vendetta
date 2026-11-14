//! What the app's Live Activities show: the status activity, read from the
//! chats as devices see them, and the agents' own, as the router last listed
//! them. `crate::live_activity` pushes both.

use super::{App, State, wire};
use crate::Destination;
use muxscope_kit::live::{Content, Status, Summary, Tone};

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
    pub ready: u32,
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

impl State {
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
    /// agents and all: the agent waiting longest with what it asks (its text
    /// only with `preview`), else the most recently active working agent,
    /// else "All quiet". `None` until the router has read the overview.
    pub(crate) fn live_status(&self, preview: bool) -> Option<StatusLive> {
        let lanes = self.lanes.as_ref()?;
        let summary = Summary {
            needs: lanes.needs.len() as u32,
            working: lanes.working.len() as u32,
            ready: lanes.ready,
        };
        let content = if let Some(first) = lanes.needs.first() {
            let badge = if first.approval {
                "Approval"
            } else {
                "Question"
            };
            let asked = first.topic.as_deref().and_then(|topic| self.asks(topic));
            let subtitle = match asked {
                Some(text) if preview && !text.trim().is_empty() => {
                    line(&text, muxscope_kit::live::MAX_SUBTITLE)
                }
                _ => format!("{badge} waiting"),
            };
            Content {
                title: line(&first.title, muxscope_kit::live::MAX_TITLE),
                subtitle: Some(subtitle),
                status: Some(Status {
                    text: badge.into(),
                    tone: Some(Tone::Ask),
                }),
                icon: Some(
                    if first.approval {
                        "hand.raised"
                    } else {
                        "questionmark.bubble"
                    }
                    .into(),
                ),
                tone: Some(Tone::Ask),
                summary: Some(summary),
                topic: first.topic.clone(),
                ..Content::default()
            }
        } else if let Some(first) = lanes.working.first() {
            Content {
                title: line(&first.title, muxscope_kit::live::MAX_TITLE),
                subtitle: Some(match summary.working {
                    1 => "Working".into(),
                    working => format!("{working} agents working"),
                }),
                icon: Some("gearshape.2".into()),
                tone: Some(Tone::Accent),
                summary: Some(summary),
                topic: first.topic.clone(),
                ..Content::default()
            }
        } else {
            Content {
                title: "All quiet".into(),
                subtitle: Some(match summary.ready {
                    1 => "1 agent ready".into(),
                    ready => format!("{ready} agents ready"),
                }),
                icon: Some("checkmark.circle".into()),
                tone: Some(Tone::Ok),
                summary: Some(summary),
                ..Content::default()
            }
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
            ready: source.ready,
        };
        state.lanes = Some(lanes);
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
        let group = app.create_group("muxscope").unwrap();
        let asks = app.create("? muxscope / migration", Some(&group)).unwrap();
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
        app.live_status(&StatusSource {
            needs: vec![agent("migration", Some(asks.clone()), false)],
            working: vec![
                agent("member a", None, false),
                agent("member b", None, false),
            ],
            ready: 30,
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 1,
                working: 2,
                ready: 30
            })
        );
        assert_eq!(content.title, "migration");
        assert_eq!(content.subtitle.as_deref(), Some("Run the migration now?"));
        assert_eq!(content.topic.as_deref(), Some(topic.as_str()));
        muxscope_kit::live::validate(&content, 0).unwrap();
        let private = hub.lock().live_status(false).unwrap().content;
        assert_eq!(private.subtitle.as_deref(), Some("Question waiting"));

        // Nothing needs the owner: the most recently active working agent,
        // muted or not, never an idle one whose chat still reads running.
        app.live_status(&StatusSource {
            needs: Vec::new(),
            working: vec![
                agent("Deploy the docs", None, false),
                agent("member b", None, false),
                agent("member c", None, false),
                agent("member d", None, false),
            ],
            ready: 30,
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 0,
                working: 4,
                ready: 30
            })
        );
        assert_eq!(content.title, "Deploy the docs");
        assert_eq!(content.subtitle.as_deref(), Some("4 agents working"));
        assert_ne!(content.topic, stale.thread);

        app.live_status(&StatusSource {
            ready: 1,
            ..StatusSource::default()
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            (content.title.as_str(), content.subtitle.as_deref()),
            ("All quiet", Some("1 agent ready"))
        );
    }

    #[test]
    fn agents_own_activities_carry_their_chat() {
        let (_directory, hub, mut app) = app();
        let group = app.create_group("muxscope").unwrap();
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
        };
        app.live_activities(&[(listed, Some(coach.clone()))]);
        let live = hub.lock().live.clone();
        assert_eq!(live[0].content.topic, coach.thread);
        assert!(live[0].active);
    }
}
