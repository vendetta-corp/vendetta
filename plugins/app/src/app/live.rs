//! What the app's Live Activities show: the status activity, counted from
//! the Overview's lanes, and the agents' own, as
//! the router last listed them. `crate::live_activity` pushes both.

use super::{App, State, wire};
use crate::Destination;
use vendetta_kit::live::{Ask, AskKind, AskOption, Content, Summary};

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
    pub limited: bool,
}

/// The Overview's live lanes as the router last read them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lanes {
    pub needs: Vec<LaneAgent>,
    pub working: Vec<LaneAgent>,
    pub usage: Vec<vendetta_kit::live::Usage>,
}

/// At most `limit` characters on one line, cut after a whole word unless that
/// would leave less than half.
fn line(text: &str, limit: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    vendetta_kit::command::clip(&flat, limit - 1)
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
    /// Whether a chat's agent hears an answer given here, as the apps judge it
    /// (`Topic::in_reach`): its host, its sandbox and the share are all there.
    fn in_reach(&self, topic: &str) -> bool {
        let host = self.topic_worker(topic);
        let gone = |host: &wire::TopicWorker| {
            let mut known = self.workers.iter();
            known.any(|at| at.id == host.id && at.state == wire::WorkerState::Unreachable)
        };
        let sandbox = self.sandboxes.get(topic);
        let from = self.shared.get(topic);
        !host.as_ref().is_some_and(gone)
            && sandbox.is_none_or(|sandbox| sandbox.state == wire::SandboxState::Running)
            && from.is_none_or(|from| from.state == wire::PeerState::Linked)
    }

    /// What a chat asks, the request its row and its card name
    /// (`Chat::asking`): its newest open question, or the approval open longest,
    /// whose buttons still stand, else any, as the lock screen answers it. A question
    /// carries its options only when one press answers it and they fit; an
    /// approval Allow once and Deny, only under all it allows; neither where
    /// this person can't answer it from here. Without `preview` the text is
    /// left out and every answer with it. One out of usage asks nothing.
    fn ask(&self, agent: &LaneAgent, preview: bool) -> Option<Ask> {
        if agent.limited {
            return None;
        }
        let topic = agent.topic.as_deref()?;
        let wanted = if agent.approval {
            AskKind::Approval
        } else {
            AskKind::Question
        };
        let open = |message: &&wire::Message| match wanted {
            AskKind::Question => message.question.as_ref().is_some_and(|q| !q.resolved),
            AskKind::Approval => message
                .approval
                .as_ref()
                .is_some_and(|approval| approval.decision.is_none()),
        };
        let held = self.messages.get(&Some(topic.to_owned()))?;
        let stands = |message: &&wire::Message| open(message) && !message.buttons.is_empty();
        let message = if agent.approval {
            held.iter().find(stands).or_else(|| held.iter().find(open))
        } else {
            let newest = held.iter().rev().find(stands);
            newest.or_else(|| held.iter().rev().find(open))
        }?;
        let from = self.shared.get(topic);
        let shared = from.map(|from| from.state == wire::PeerState::Linked);
        let here = |how: Option<&wire::Answerable>| {
            vendetta_kit::question::shows_buttons(
                !message.buttons.is_empty(),
                how,
                shared,
                wanted == AskKind::Approval,
            ) && self.in_reach(topic)
        };
        let (kind, text, options) = if wanted == AskKind::Approval {
            let approval = message.approval.as_ref()?;
            // As the apps' cards and rows say it.
            let waits = |message: &&wire::Message| {
                let told = |approval: &wire::Approval| approval.terminal;
                open(message)
                    && (!message.buttons.is_empty() || message.approval.as_ref().is_some_and(told))
            };
            let waiting = held.iter().filter(waits).count();
            let text = vendetta_kit::chat_row::asks(approval)
                .map(|asks| vendetta_kit::chat_row::among(waiting, asks))
                .unwrap_or_default();
            let whole = !text.is_empty()
                && vendetta_kit::chat_row::says_all(approval)
                && line(&text, vendetta_kit::live::MAX_ASK_TEXT) == line(&text, usize::MAX);
            let denies = |button: &wire::Button| button.text.to_lowercase().starts_with("deny");
            let allows = |button: &wire::Button| {
                !matches!(
                    button.role,
                    Some(wire::ButtonRole::Destructive | wire::ButtonRole::Cancel)
                ) && !denies(button)
                    && button.text.to_lowercase().contains("allow")
            };
            let button = |takes: &dyn Fn(&wire::Button) -> bool, label: &str| {
                let mut buttons = message.buttons.iter().flatten();
                buttons
                    .find(|button| takes(button))
                    .map(|button| AskOption {
                        label: label.into(),
                        data: button.data.clone(),
                    })
            };
            let options = match button(&allows, "Allow") {
                Some(allow) if preview && whole && here(approval.answerable.as_ref()) => {
                    [Some(allow), button(&denies, "Deny")]
                        .into_iter()
                        .flatten()
                        .collect()
                }
                _ => Vec::new(),
            };
            (AskKind::Approval, text, options)
        } else {
            let question = message.question.as_ref()?;
            let options =
                if question.submits_on_pick && preview && here(question.answerable.as_ref()) {
                    // The recommended answers first, then in the order asked.
                    let mut options: Vec<&wire::QuestionOption> = question.options.iter().collect();
                    options.sort_by_key(|option| !option.recommended);
                    options
                        .into_iter()
                        .filter(|option| {
                            option.label.chars().count() <= vendetta_kit::live::MAX_OPTION_LABEL
                                && option.data.len() <= vendetta_kit::live::MAX_OPTION_DATA
                        })
                        .take(vendetta_kit::live::MAX_ASK_OPTIONS)
                        .map(|option| AskOption {
                            label: option.label.clone(),
                            data: option.data.clone(),
                        })
                        .collect()
                } else {
                    Vec::new()
                };
            (AskKind::Question, question.prompt.clone(), options)
        };
        let options: Vec<AskOption> = options
            .into_iter()
            .map(|option| AskOption {
                label: line(&option.label, vendetta_kit::live::MAX_OPTION_LABEL),
                data: option.data,
            })
            .filter(|option| {
                !option.label.is_empty()
                    && !option.data.trim().is_empty()
                    && option.data.len() <= vendetta_kit::live::MAX_OPTION_DATA
                    && !option.data.chars().any(char::is_control)
            })
            .collect();
        let agent_title = line(&agent.title, vendetta_kit::live::MAX_AGENT);
        Some(Ask {
            kind,
            topic: topic.to_owned(),
            message: message.id.clone(),
            agent: if agent_title.is_empty() {
                "Agent".to_owned()
            } else {
                agent_title
            },
            host: self
                .topic_worker(topic)
                .map(|worker| line(&worker.name, vendetta_kit::live::MAX_HOST))
                .filter(|host| !host.is_empty()),
            text: Some(line(&text, vendetta_kit::live::MAX_ASK_TEXT))
                .filter(|text| preview && !text.is_empty()),
            since: Some(message.ts).filter(|ts: &i64| *ts > 0),
            options,
        })
    }

    /// The status activity, counted as the Overview's lanes count, but for the
    /// chats the owner put away: the fleet's counts, and the longest waits, an
    /// approval always among them, each with the answers a press sends (its
    /// text only with `preview`). A tap opens the chat that waits longest, else
    /// the most recently active working agent's. Each plan's usage follows.
    /// `None` until the router has read the overview.
    pub(crate) fn live_status(&self, preview: bool) -> Option<StatusLive> {
        let lanes = self.lanes.as_ref()?;
        let now_ms = crate::app_devices::now_ms();
        let kept = |lane: &'_ [LaneAgent]| -> Vec<LaneAgent> {
            lane.iter()
                .filter(|agent| {
                    let topic = agent.topic.as_deref();
                    topic.is_none_or(|topic| self.put_away(topic, now_ms).is_none())
                })
                .cloned()
                .collect()
        };
        let (needs, working) = (kept(&lanes.needs), kept(&lanes.working));
        let summary = Summary {
            needs: needs.len() as u32,
            working: working.len() as u32,
            approvals: needs.iter().filter(|agent| agent.approval).count() as u32,
            limited: needs.iter().filter(|agent| agent.limited).count() as u32,
        };
        let mut asks: Vec<Ask> = needs
            .iter()
            .filter_map(|agent| self.ask(agent, preview))
            .collect();
        // The longest wait first; an approval that would not fit takes the last place.
        asks.sort_by_key(|ask| ask.since.unwrap_or(i64::MAX));
        let most = vendetta_kit::live::MAX_ASKS;
        if let Some(at) = asks.iter().position(|ask| ask.kind == AskKind::Approval)
            && at >= most
        {
            asks.swap(most - 1, at);
        }
        asks.truncate(most);
        let first = asks.first().map(|ask| ask.topic.clone());
        let title = if summary.needs > 0 {
            format!(
                "{} need{} you",
                summary.needs,
                if summary.needs == 1 { "s" } else { "" }
            )
        } else if summary.working > 0 {
            format!("{} working", summary.working)
        } else {
            "Nothing running".to_owned()
        };
        let content = Content {
            title,
            summary: Some(summary),
            asks,
            usage: lanes.usage.clone(),
            topic: first.or_else(|| {
                needs
                    .first()
                    .or(working.first())
                    .and_then(|agent| agent.topic.clone())
            }),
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
            limited: agent.limited,
        };
        let lanes = Lanes {
            needs: source.needs.iter().map(|a| agent(a, &state)).collect(),
            working: source.working.iter().map(|a| agent(a, &state)).collect(),
            usage: source.usage.clone(),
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
            limited: false,
        }
    }

    #[test]
    fn an_approval_never_offers_a_button_that_is_not_allow_and_titles_stay_valid() {
        let (_directory, hub, mut app) = app();
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let chat = app.create("? vendetta / push", Some(&group)).unwrap();
        let topic = chat.thread.clone().unwrap();
        let button = |text: &str, data: &str, role| wire::Button {
            text: text.into(),
            data: data.into(),
            role,
        };
        {
            let mut message = wire::Message::new(
                "m1".into(),
                Some(topic.clone()),
                wire::Sender::Agent,
                1_000,
                wire::Kind::Text,
                "git push".into(),
            );
            message.approval = Some(wire::Approval {
                tool: "Bash".into(),
                title: None,
                code: Some("git push".into()),
                path: None,
                old: None,
                new: None,
                args: None,
                partial: false,
                plan: false,
                reason: None,
                agent: None,
                terminal: false,
                decision: None,
                answerable: None,
            });
            message.buttons = vec![vec![
                button("Deny", "a:m1:deny", Some(wire::ButtonRole::Destructive)),
                button("Cancel", "a:m1:cancel", Some(wire::ButtonRole::Cancel)),
            ]];
            hub.lock().push_message(message);
        }
        let source = StatusSource {
            needs: vec![agent("  ", Some(chat.clone()), true)],
            working: Vec::new(),
            usage: Vec::new(),
        };
        app.live_status(&source);
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(content.asks.len(), 1);
        assert!(
            content.asks[0].options.is_empty(),
            "no Allow without an allow button: Open is left"
        );
        assert_eq!(content.asks[0].agent, "Agent", "a blank title falls back");
        let text = |content: &Content| content.asks[0].text.clone().unwrap();
        assert_eq!(text(&content), "Wants to run git push");
        vendetta_kit::live::validate(&content, 0).unwrap();

        // A subagent's beside it: the one open longest stands, with how many wait.
        let mut beside = {
            let hub = hub.lock();
            hub.messages[&Some(topic.clone())][0].clone()
        };
        beside.id = "m2".into();
        beside.approval.as_mut().unwrap().agent = Some("Link check".into());
        hub.lock().push_message(beside);
        app.live_status(&source);
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(text(&content), "2 approvals \u{b7} Wants to run git push");
        // A question in a chat the overview counts as an approval is no ask of
        // that kind.
        app.live_status(&StatusSource {
            needs: Vec::new(),
            ..source
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert!(content.asks.is_empty());
        assert_eq!(content.title, "Nothing running");
    }

    #[test]
    fn the_status_counts_the_fleet_and_carries_the_longest_waits_with_their_answers() {
        let (_directory, hub, mut app) = app();
        assert_eq!(
            hub.lock().live_status(true),
            None,
            "nothing before the overview is read"
        );
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let asks = app.create("? vendetta / migration", Some(&group)).unwrap();
        let pushes = app.create("? vendetta / checkout", Some(&group)).unwrap();
        // A chat's name says nothing to the status: the overview does.
        let stale = app
            .create("▶ dot / Setting Up World of Warcraft", Some(&group))
            .unwrap();
        let topic = asks.thread.clone().unwrap();
        let approval_topic = pushes.thread.clone().unwrap();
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
            let mut open = question("Run the   migration\nnow?");
            open.submits_on_pick = true;
            let option = |number, label: &str, recommended| wire::QuestionOption {
                number,
                label: label.into(),
                detail: None,
                recommended,
                selected: false,
                data: format!("q:{number}"),
            };
            open.options = vec![
                option(1, "Later", false),
                option(2, "A label far too long to fit a button", false),
                option(3, "Now", true),
                option(4, "Never", false),
            ];
            message.buttons = vec![
                open.options
                    .iter()
                    .map(|option| wire::Button {
                        text: option.number.to_string(),
                        data: option.data.clone(),
                        role: None,
                    })
                    .collect(),
            ];
            message.question = Some(open);
            state.push_message(message);
            let mut message = wire::Message::new(
                "m2".into(),
                Some(approval_topic.clone()),
                wire::Sender::Agent,
                2_000,
                wire::Kind::Text,
                "git push".into(),
            );
            message.approval = Some(wire::Approval {
                tool: "Bash".into(),
                title: Some("Tidy up".into()),
                code: Some("git push origin checkout".into()),
                path: None,
                old: None,
                new: None,
                args: None,
                partial: false,
                plan: false,
                reason: None,
                agent: None,
                terminal: false,
                decision: None,
                answerable: None,
            });
            let button = |text: &str, data: &str, role| wire::Button {
                text: text.into(),
                data: data.into(),
                role,
            };
            message.buttons = vec![vec![
                button("Allow once", "a:m2:allow", None),
                button("Deny", "a:m2:deny", Some(wire::ButtonRole::Destructive)),
            ]];
            state.push_message(message);
        }
        app.live_status(&StatusSource {
            needs: vec![
                agent("migration", Some(asks.clone()), false),
                agent("checkout", Some(pushes.clone()), true),
            ],
            working: vec![
                agent("member a", None, false),
                agent("member b", None, false),
            ],
            usage: Vec::new(),
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 2,
                working: 2,
                approvals: 1,
                limited: 0,
            })
        );
        assert_eq!(content.title, "2 need you");
        assert_eq!(content.asks.len(), 2);
        let question = &content.asks[0];
        assert_eq!(
            (
                question.kind,
                question.topic.as_str(),
                question.message.as_str()
            ),
            (AskKind::Question, topic.as_str(), "m1")
        );
        assert_eq!(question.text.as_deref(), Some("Run the migration now?"));
        let labels: Vec<_> = question
            .options
            .iter()
            .map(|o| (&*o.label, &*o.data))
            .collect();
        assert_eq!(
            labels,
            [("Now", "q:3"), ("Later", "q:1")],
            "the recommended answer first; one too long for a button is left to Open"
        );
        let approval = &content.asks[1];
        assert_eq!(approval.kind, AskKind::Approval);
        assert_eq!(
            approval.text.as_deref(),
            Some("Wants to run git push origin checkout"),
            "the call itself, whatever title its agent gave it"
        );
        assert_eq!(
            approval.options,
            [("Allow", "a:m2:allow"), ("Deny", "a:m2:deny")].map(|(label, data)| AskOption {
                label: label.into(),
                data: data.into()
            })
        );
        assert_eq!(content.topic.as_deref(), Some(topic.as_str()));
        vendetta_kit::live::validate(&content, 0).unwrap();
        assert!(serde_json::to_vec(&content).unwrap().len() < 1400);
        // Without a preview nothing says what is asked, and nothing answers
        // what isn't said.
        let private = hub.lock().live_status(false).unwrap().content;
        assert_eq!(private.asks[0].text, None);
        assert!(private.asks[0].options.is_empty());
        assert!(private.asks[1].options.is_empty());

        // Where an answer from here would not be heard, or is not this person's to give, a press
        // only opens the chat.
        let answers = |change: &dyn Fn(&mut State)| -> Vec<usize> {
            let mut state = hub.lock();
            change(&mut state);
            let asks = state.live_status(true).unwrap().content.asks;
            asks.iter().map(|ask| ask.options.len()).collect()
        };
        assert_eq!(answers(&|_| ()), [2, 2]);
        for (state, left) in [
            (wire::SandboxState::Stopped, [0, 2]),
            (wire::SandboxState::Running, [2, 2]),
        ] {
            let sandbox = wire::AgentSandbox {
                name: "home".into(),
                state,
            };
            let set = |held: &mut State| {
                held.sandboxes.insert(topic.clone(), sandbox.clone());
            };
            assert_eq!(answers(&set), left, "{state:?}");
        }
        for (state, left) in [
            (wire::PeerState::Linked, [2, 0]),
            (wire::PeerState::Unreachable, [0, 0]),
        ] {
            let from = wire::SharedFrom {
                by: "Ana".into(),
                state,
            };
            let set = |held: &mut State| {
                for chat in [&topic, &approval_topic] {
                    held.shared.insert(chat.clone(), from.clone());
                }
            };
            assert_eq!(answers(&set), left, "{state:?}");
        }
        assert_eq!(answers(&|held| held.shared.clear()), [2, 2]);
        // A newer dialog whose buttons are gone never stands above an older one's Allow.
        let newer = |held: &mut State| {
            let mut gone = held.messages[&Some(approval_topic.clone())]
                .iter()
                .find(|message| message.id == "m2")
                .unwrap()
                .clone();
            gone.id = "m3".into();
            gone.ts = 3_000;
            gone.approval.as_mut().unwrap().code = Some("rm -r dist".into());
            gone.buttons.clear();
            held.push_message(gone);
        };
        assert_eq!(answers(&newer), [2, 2]);
        let approval = hub.lock().live_status(true).unwrap().content.asks[1].clone();
        assert_eq!(approval.message, "m2");
        assert_eq!(
            approval.text.as_deref(),
            Some("Wants to run git push origin checkout")
        );
        // Nor does either stand under a call the lock screen's line can't say all of.
        let call = wire::Approval {
            tool: "Bash".into(),
            title: None,
            code: Some("git push".into()),
            path: None,
            old: None,
            new: None,
            args: None,
            partial: false,
            plan: false,
            reason: None,
            agent: None,
            terminal: false,
            decision: None,
            answerable: None,
        };
        let text = |text: &str| Some(text.to_owned());
        for (of, approval, left) in [
            ("all of it", call.clone(), 2),
            (
                "an argument beside the command",
                wire::Approval {
                    args: text("cwd: /etc"),
                    ..call.clone()
                },
                2,
            ),
            (
                "a long command",
                wire::Approval {
                    code: Some(format!("git push {}", "origin ".repeat(20))),
                    ..call.clone()
                },
                0,
            ),
            (
                "an edit",
                wire::Approval {
                    tool: "Edit".into(),
                    code: None,
                    path: text("/a.rs"),
                    old: text("a"),
                    new: text("b"),
                    ..call.clone()
                },
                0,
            ),
            (
                "a call not all known",
                wire::Approval {
                    partial: true,
                    ..call.clone()
                },
                0,
            ),
            (
                "a plan",
                wire::Approval {
                    code: text("Ship"),
                    plan: true,
                    ..call.clone()
                },
                0,
            ),
        ] {
            let set = |held: &mut State| {
                let chat = held.messages.get_mut(&Some(approval_topic.clone()));
                let dialog = chat.unwrap().iter_mut().find(|message| message.id == "m2");
                dialog.unwrap().approval = Some(approval.clone());
            };
            assert_eq!(answers(&set), [2, left], "{of}");
        }

        // Nothing needs the owner: counts only, and a tap opens the most
        // recently active working agent, never an idle one whose chat still
        // reads running.
        app.live_status(&StatusSource {
            needs: Vec::new(),
            working: vec![
                agent("Deploy the docs", None, false),
                agent("member b", None, false),
            ],
            usage: Vec::new(),
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 0,
                working: 2,
                approvals: 0,
                limited: 0,
            })
        );
        assert_eq!(
            (content.title.as_str(), content.asks.len()),
            ("2 working", 0)
        );
        assert_ne!(content.topic, stale.thread);

        app.live_status(&StatusSource::default());
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(content.title, "Nothing running");
    }

    #[test]
    fn one_out_of_usage_needs_the_owner_with_nothing_to_answer() {
        let (_directory, hub, mut app) = app();
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let chat = app.create("vendetta / import", Some(&group)).unwrap();
        // A question it left open before it ran out is not what it waits for.
        let mut message = wire::Message::new(
            "m1".into(),
            chat.thread.clone(),
            wire::Sender::Agent,
            1_000,
            wire::Kind::Text,
            "Which one?".into(),
        );
        message.question = Some(question("Which one?"));
        hub.lock().push_message(message);
        app.live_status(&StatusSource {
            needs: vec![StatusAgent {
                limited: true,
                ..agent("import", Some(chat.clone()), false)
            }],
            ..StatusSource::default()
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(
            content.summary,
            Some(Summary {
                needs: 1,
                working: 0,
                approvals: 0,
                limited: 1,
            })
        );
        assert_eq!(
            (content.title.as_str(), content.asks.len()),
            ("1 needs you", 0)
        );
        assert_eq!(content.topic, chat.thread, "a tap opens its chat");
        // Put away until later, or settled, it is not said to need the owner; its time over, it is.
        let topic = chat.thread.clone().unwrap();
        let away = |until: Option<i64>, settled: bool| {
            let mut state = hub.lock();
            let meta = state.persisted.topics.get_mut(&topic).unwrap();
            meta.snoozed_until_ms = until;
            meta.settled = settled.then_some(wire::Settled {
                at_ms: 1,
                why: wire::SettledWhy::Manual,
            });
            state.live_status(true).unwrap().content.title
        };
        assert_eq!(away(Some(i64::MAX), false), "Nothing running");
        assert_eq!(away(None, true), "Nothing running");
        assert_eq!(away(Some(1), false), "1 needs you");
        // At work it counts the same way, and a tap doesn't open it while it is put away.
        app.live_status(&StatusSource {
            working: vec![agent("import", Some(chat), false)],
            ..StatusSource::default()
        });
        assert_eq!(away(None, false), "1 working");
        assert_eq!(away(Some(i64::MAX), false), "Nothing running");
        assert_eq!(hub.lock().live_status(true).unwrap().content.topic, None);
    }

    #[test]
    fn the_two_longest_waits_show_an_approval_among_them_and_where_each_runs() {
        let (_directory, hub, mut app) = app();
        let group = app.create_group("vendetta", "vendetta").unwrap();
        let mut needs = Vec::new();
        for (index, title) in ["first", "second", "third", "push"].into_iter().enumerate() {
            let chat = app
                .create(&format!("? vendetta / {title}"), Some(&group))
                .unwrap();
            let mut message = wire::Message::new(
                format!("m{index}"),
                chat.thread.clone(),
                wire::Sender::Agent,
                1_000 + index as i64,
                wire::Kind::Text,
                title.into(),
            );
            let approval = title == "push";
            if approval {
                message.approval = Some(wire::Approval {
                    tool: "Bash".into(),
                    title: None,
                    code: Some("git push".into()),
                    path: None,
                    old: None,
                    new: None,
                    args: None,
                    partial: false,
                    plan: false,
                    reason: None,
                    agent: None,
                    terminal: false,
                    decision: None,
                    answerable: None,
                });
            } else {
                message.question = Some(question(title));
            }
            hub.lock().push_message(message);
            needs.push(agent(title, Some(chat), approval));
        }
        let topic = needs[0]
            .destination
            .as_ref()
            .unwrap()
            .thread
            .clone()
            .unwrap();
        hub.lock().set_worker_id(Some("57d7de7dc0f986f4".into()));
        hub.lock().persisted.topics.get_mut(&topic).unwrap().worker = Some(wire::TopicWorker {
            id: "57d7de7dc0f986f4".into(),
            name: "atlas".into(),
        });
        let shown = |hub: &super::super::Hub| {
            let content = hub.lock().live_status(true).unwrap().content;
            content
                .asks
                .into_iter()
                .map(|ask| (ask.agent, ask.host))
                .collect::<Vec<_>>()
        };
        app.live_status(&StatusSource {
            needs: needs.clone(),
            ..StatusSource::default()
        });
        let first = ("first".to_owned(), Some("atlas".to_owned()));
        assert_eq!(shown(&hub), [first.clone(), ("push".to_owned(), None)]);
        needs.pop();
        let newest_first: Vec<StatusAgent> = needs.iter().rev().cloned().collect();
        app.live_status(&StatusSource {
            needs,
            ..StatusSource::default()
        });
        assert_eq!(shown(&hub), [first, ("second".to_owned(), None)]);
        // The worker lists the newest first; a tap opens the longest wait.
        app.live_status(&StatusSource {
            needs: newest_first,
            ..StatusSource::default()
        });
        let content = hub.lock().live_status(true).unwrap().content;
        assert_eq!(content.topic, Some(topic));
    }

    #[test]
    fn long_lines_end_after_a_whole_word() {
        assert_eq!(
            line("Which  limiter\nbackend?", 40),
            "Which limiter backend?"
        );
        assert_eq!(
            line("Migrate the adapter, now or later", 24),
            "Migrate the adapter…"
        );
        assert_eq!(line(&"x".repeat(9), 5), "xxxx…");
        // A short first word before a long one is no line on its own.
        let fetch = format!("Wants to run curl https://example.com/{}", "a".repeat(90));
        assert_eq!(line(&fetch, 60).chars().count(), 60);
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
