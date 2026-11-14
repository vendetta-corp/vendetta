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

/// The status activity's content, and whether it should show: something
/// works or needs the owner.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StatusLive {
    pub content: Content,
    pub active: bool,
}

/// One chat that needs the owner, with what it asks and since when.
struct Asking<'a> {
    topic: &'a str,
    title: String,
    approval: bool,
    text: String,
    since: i64,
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
    /// The status activity: counts of chats that need the owner (muted ones
    /// too), work, and are ready (not muted), and the chat waiting longest
    /// for the owner, with its question or approval when `preview` allows.
    pub(crate) fn live_status(&self, preview: bool) -> StatusLive {
        let mut summary = Summary::default();
        let mut asking: Vec<Asking> = Vec::new();
        let mut newest_working: Option<(i64, String, String)> = None;
        for topic in self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted)
        {
            let (state, _) = wire::parse_name(&topic.name);
            let muted = self.muted.contains(&topic.id);
            match state {
                wire::TopicState::Question | wire::TopicState::Approval => {
                    summary.needs += 1;
                    let open = self
                        .messages
                        .get(&Some(topic.id.clone()))
                        .and_then(|messages| {
                            messages.iter().rev().find_map(|message| {
                                if let Some(question) = message
                                    .question
                                    .as_ref()
                                    .filter(|question| !question.resolved)
                                {
                                    Some((false, question.prompt.clone(), message.ts))
                                } else {
                                    message
                                        .approval
                                        .as_ref()
                                        .filter(|approval| approval.decision.is_none())
                                        .map(|approval| (true, approval_text(approval), message.ts))
                                }
                            })
                        });
                    let approval = state == wire::TopicState::Approval;
                    let (approval, text, since) =
                        open.unwrap_or((approval, String::new(), topic.created_ms));
                    asking.push(Asking {
                        topic: &topic.id,
                        title: self.wire_topic(topic).title,
                        approval,
                        text,
                        since,
                    });
                }
                wire::TopicState::Running | wire::TopicState::Starting if !muted => {
                    summary.working += 1;
                    let at = self
                        .messages
                        .get(&Some(topic.id.clone()))
                        .and_then(|messages| messages.back())
                        .map_or(topic.created_ms, |message| message.ts);
                    if newest_working
                        .as_ref()
                        .is_none_or(|(newest, ..)| at > *newest)
                    {
                        newest_working = Some((at, topic.id.clone(), self.wire_topic(topic).title));
                    }
                }
                wire::TopicState::Idle if !muted => summary.ready += 1,
                _ => {}
            }
        }
        asking.sort_by(|a, b| a.since.cmp(&b.since).then(a.topic.cmp(b.topic)));
        let active = summary.needs + summary.working > 0;
        let content = match asking.first() {
            Some(first) => {
                let badge = if first.approval {
                    "Approval"
                } else {
                    "Question"
                };
                let subtitle = if !preview || first.text.trim().is_empty() {
                    format!("{badge} waiting")
                } else {
                    line(&first.text, muxscope_kit::live::MAX_SUBTITLE)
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
                    topic: Some(first.topic.to_owned()),
                    ..Content::default()
                }
            }
            None => match newest_working {
                Some((_, topic, title)) => Content {
                    title: line(&title, muxscope_kit::live::MAX_TITLE),
                    subtitle: Some(if summary.working == 1 {
                        "Working".into()
                    } else {
                        format!("{} agents working", summary.working)
                    }),
                    icon: Some("gearshape.2".into()),
                    tone: Some(Tone::Accent),
                    summary: Some(summary),
                    topic: Some(topic),
                    ..Content::default()
                },
                None => Content {
                    title: "All quiet".into(),
                    subtitle: Some(match summary.ready {
                        1 => "1 agent ready".into(),
                        ready => format!("{ready} agents ready"),
                    }),
                    icon: Some("checkmark.circle".into()),
                    tone: Some(Tone::Ok),
                    summary: Some(summary),
                    ..Content::default()
                },
            },
        };
        StatusLive { content, active }
    }
}

impl App {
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

    #[test]
    fn the_status_counts_chats_and_shows_the_longest_waiting_question() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            directory.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let hub = Arc::new(super::super::Hub::open(directory.path().to_path_buf()).unwrap());
        let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
        let group = app.create_group("muxscope").unwrap();
        let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
        let asks_later = chat("? muxscope / later");
        let asks_first = chat("? muxscope / migration");
        chat("▶ muxscope / build");
        chat("◌ muxscope / starting");
        chat("✓ muxscope / ready");
        let muted_ready = chat("✓ muxscope / quiet");
        chat("■ muxscope / gone");
        {
            let mut state = hub.lock();
            state.muted.insert(muted_ready);
            for (topic, ts, prompt) in [
                (&asks_later, 2_000, "Later question"),
                (&asks_first, 1_000, "Run the   migration\nnow?"),
            ] {
                let mut message = wire::Message::new(
                    format!("m-{topic}"),
                    Some(topic.clone()),
                    wire::Sender::Agent,
                    ts,
                    wire::Kind::Text,
                    prompt.into(),
                );
                message.question = Some(question(prompt));
                state.push_message(message);
            }
        }
        let status = hub.lock().live_status(true);
        assert!(status.active);
        let content = status.content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 2,
                working: 2,
                ready: 1
            })
        );
        assert_eq!(content.title, "migration");
        assert_eq!(content.subtitle.as_deref(), Some("Run the migration now?"));
        assert_eq!(content.status.unwrap().text, "Question");
        assert_eq!(content.topic.as_deref(), Some(asks_first.as_str()));
        muxscope_kit::live::validate(&hub.lock().live_status(true).content, 0).unwrap();
        // Without previews the lock screen never shows what it asks.
        let private = hub.lock().live_status(false).content;
        assert_eq!(private.subtitle.as_deref(), Some("Question waiting"));
        // The agents' own, with their chats.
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
        let destination = hub.lock().destination(Some(&asks_first));
        app.live_activities(&[(listed, destination)]);
        let live = hub.lock().live.clone();
        assert_eq!(live[0].content.topic.as_deref(), Some(asks_first.as_str()));
        assert!(live[0].active);
    }

    #[test]
    fn with_nothing_to_do_the_status_is_all_quiet_and_inactive() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            directory.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let hub = Arc::new(super::super::Hub::open(directory.path().to_path_buf()).unwrap());
        let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
        let group = app.create_group("muxscope").unwrap();
        app.create("✓ muxscope / ready", Some(&group)).unwrap();
        let status = hub.lock().live_status(true);
        assert!(!status.active);
        assert_eq!(status.content.title, "All quiet");
        assert_eq!(status.content.subtitle.as_deref(), Some("1 agent ready"));
    }
}
