//! Live Activities agents and plugins publish: one per caller (an agent's
//! conversation, a plugin, or the root chat for anything else), content from
//! `vendetta_kit::live`, kept in the worker's memory only. Each change
//! publishes a `live` event and `live` lists them; messaging shows them on
//! the owner's iPhone. An activity ends when its caller ends it, when its
//! agent is no longer listed, or after Apple's 8 hours.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use vendetta_kit::live::{self as kit, Content, Counter, Progress, Status, Timer, Tone, Update};
use vendetta_protocol::rpc::alerts::{Origin, OriginKind};

/// Activities showing at once, across every caller.
pub(super) const MAX_ACTIVE: usize = 4;
/// Ended activities `live` still lists, so a reader sees each end.
const MAX_ENDED: usize = 16;
/// Apple ends an activity after 8 hours; this one ends first.
pub(super) const MAX_AGE_MS: i64 = 8 * 60 * 60 * 1000 - 5 * 60 * 1000;
/// The longest an ended activity stays on the lock screen: Apple's 4 hours.
const MAX_DISMISS_MS: i64 = 4 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    Active,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Activity {
    /// `agent:KEY`, `plugin:NAME`, or `root`: who may update and end it.
    pub(super) id: String,
    /// The agent's conversation, whose chat a tap opens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) conversation_key: Option<String>,
    /// What set it last; an agent's conversation is `conversation_key`.
    pub(super) origin: Origin,
    pub(super) content: Content,
    pub(super) started_ms: i64,
    pub(super) updated_ms: i64,
    pub(super) state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ended_ms: Option<i64>,
    /// When an ended one leaves the lock screen; absent: at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) dismiss_ms: Option<i64>,
}

/// Who calls: what `live_set` and `live_end` act on. Every process no agent
/// or plugin claims shares the root's one activity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Caller(pub(crate) Origin);

impl Caller {
    fn id(&self) -> String {
        match (&self.0.kind, &self.0.conversation_key) {
            (OriginKind::Agent, Some(key)) => format!("agent:{key}"),
            (OriginKind::Plugin, _) => format!("plugin:{}", self.0.name),
            _ => "root".into(),
        }
    }

    fn conversation_key(&self) -> Option<String> {
        match self.0.kind {
            OriginKind::Agent => self.0.conversation_key.clone(),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Live {
    active: Vec<Activity>,
    ended: VecDeque<Activity>,
}

/// `live_set`: whole content starts or replaces the caller's activity; an
/// update changes the one showing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Set {
    #[serde(default)]
    pub(super) content: Option<Content>,
    #[serde(default)]
    pub(super) update: Option<Update>,
    /// The agent it belongs to when no agent calls: a live agent's key.
    #[serde(default)]
    pub(crate) agent: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct End {
    /// How long the ended activity stays on the lock screen.
    #[serde(default)]
    pub(super) dismiss_after_ms: Option<i64>,
    /// As [`Set::agent`].
    #[serde(default)]
    pub(crate) agent: Option<String>,
}

impl Live {
    pub(crate) fn set(&mut self, caller: &Caller, set: Set, now_ms: i64) -> Result<&Activity> {
        let id = caller.id();
        let at = self.active.iter().position(|activity| activity.id == id);
        let content = match (set.content, set.update, at) {
            (Some(content), None, _) => content,
            (None, Some(update), Some(at)) => {
                if let Some(name) = update
                    .clear
                    .iter()
                    .find(|n| !kit::CLEARABLE.contains(&n.as_str()))
                {
                    bail!("A live activity has no field {name} to clear");
                }
                kit::merge(&self.active[at].content, &update)
            }
            (None, Some(_), None) => bail!("No live activity is showing; start one first"),
            _ => bail!("live_set takes either content or an update"),
        };
        kit::validate(&content, now_ms).map_err(anyhow::Error::msg)?;
        let conversation_key = caller.conversation_key();
        let at = match at {
            Some(at) => {
                let activity = &mut self.active[at];
                activity.origin = caller.0.clone();
                activity.content = content;
                activity.updated_ms = now_ms;
                at
            }
            None => {
                ensure!(
                    self.active.len() < MAX_ACTIVE,
                    "{MAX_ACTIVE} live activities are already showing; end one first"
                );
                self.active.push(Activity {
                    id,
                    conversation_key,
                    origin: caller.0.clone(),
                    content,
                    started_ms: now_ms,
                    updated_ms: now_ms,
                    state: State::Active,
                    ended_ms: None,
                    dismiss_ms: None,
                });
                self.active.len() - 1
            }
        };
        Ok(&self.active[at])
    }

    pub(crate) fn end(&mut self, caller: &Caller, end: End, now_ms: i64) -> Result<Activity> {
        let id = caller.id();
        let at = self
            .active
            .iter()
            .position(|activity| activity.id == id)
            .context("No live activity is showing")?;
        let after = end.dismiss_after_ms.unwrap_or(0);
        ensure!(
            (0..=MAX_DISMISS_MS).contains(&after),
            "An ended live activity stays at most 4 hours"
        );
        Ok(self.finish(at, now_ms, (after > 0).then_some(now_ms + after)))
    }

    fn finish(&mut self, at: usize, now_ms: i64, dismiss_ms: Option<i64>) -> Activity {
        let mut activity = self.active.remove(at);
        activity.state = State::Ended;
        activity.ended_ms = Some(now_ms);
        activity.updated_ms = now_ms;
        activity.dismiss_ms = dismiss_ms;
        self.ended.push_front(activity.clone());
        self.ended.truncate(MAX_ENDED);
        activity
    }

    /// Ends activities past their age and agents' whose conversation
    /// `listed` no longer has live; true when any ended.
    pub(crate) fn sweep(&mut self, now_ms: i64, listed: Option<&[Value]>) -> bool {
        let mut changed = false;
        let mut at = 0;
        while at < self.active.len() {
            let activity = &self.active[at];
            let gone = listed.is_some_and(|agents| {
                activity.conversation_key.as_ref().is_some_and(|key| {
                    !agents.iter().any(|agent| {
                        agent["conversation_key"].as_str() == Some(key)
                            && agent["state"].as_str() != Some("exited")
                    })
                })
            });
            if gone || now_ms - activity.started_ms >= MAX_AGE_MS {
                self.finish(at, now_ms, None);
                changed = true;
            } else {
                at += 1;
            }
        }
        changed
    }

    /// Active ones first, then the recently ended, newest first.
    pub(crate) fn list(&self) -> Vec<&Activity> {
        self.active.iter().chain(&self.ended).collect()
    }
}

// The command line: `vendetta live start|update|end`.

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Show a Live Activity on the owner's iPhone, replacing this agent's.
    Start {
        /// The title: at most 40 characters.
        title: String,
        #[command(flatten)]
        fields: Fields,
    },
    /// Change this agent's Live Activity: each option given replaces what it shows.
    Update {
        /// A new title.
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        fields: Fields,
        /// Remove fields: subtitle, status, progress, timer, counters, icon, tone.
        #[arg(long, value_name = "FIELD", value_delimiter = ',')]
        clear: Vec<String>,
    },
    /// End this agent's Live Activity.
    End {
        /// Keep the final content on the lock screen this long, such as 5m (at most 4h).
        #[arg(long, value_name = "DURATION")]
        after: Option<String>,
    },
}

#[derive(clap::Args, Default)]
pub(crate) struct Fields {
    /// A second line: at most 60 characters.
    #[arg(long)]
    subtitle: Option<String>,
    /// A short badge, such as Rest: at most 20 characters.
    #[arg(long)]
    status: Option<String>,
    /// The badge's tone.
    #[arg(long, value_enum)]
    status_tone: Option<ToneArg>,
    /// Progress as VALUE/TOTAL, such as 3/5.
    #[arg(long, value_name = "VALUE/TOTAL")]
    progress: Option<String>,
    /// Count down from now for this long, such as 90s.
    #[arg(long, value_name = "DURATION", conflicts_with = "count_up")]
    countdown: Option<String>,
    /// Count up from now.
    #[arg(long)]
    count_up: bool,
    /// A counter as LABEL=VALUE, up to three; replaces all counters.
    #[arg(long, value_name = "LABEL=VALUE")]
    counter: Vec<String>,
    /// An SF Symbol name, such as figure.run.
    #[arg(long)]
    icon: Option<String>,
    /// The activity's accent.
    #[arg(long, value_enum)]
    tone: Option<ToneArg>,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum ToneArg {
    Ask,
    Alarm,
    Ok,
    Accent,
    Muted,
}

impl From<ToneArg> for Tone {
    fn from(tone: ToneArg) -> Self {
        match tone {
            ToneArg::Ask => Tone::Ask,
            ToneArg::Alarm => Tone::Alarm,
            ToneArg::Ok => Tone::Ok,
            ToneArg::Accent => Tone::Accent,
            ToneArg::Muted => Tone::Muted,
        }
    }
}

fn progress(text: &str) -> Result<Progress> {
    let (value, total) = text
        .split_once('/')
        .context("Progress is VALUE/TOTAL, such as 3/5")?;
    Ok(Progress {
        value: value
            .trim()
            .parse()
            .context("Progress is VALUE/TOTAL, such as 3/5")?,
        total: total
            .trim()
            .parse()
            .context("Progress is VALUE/TOTAL, such as 3/5")?,
    })
}

fn counter(text: &str) -> Result<Counter> {
    let (label, value) = text
        .split_once('=')
        .context("A counter is LABEL=VALUE, such as Reps=8")?;
    Ok(Counter {
        label: label.trim().into(),
        value: value.trim().into(),
    })
}

fn span_ms(text: &str) -> Result<i64> {
    Ok(crate::worker::alerts::duration(text)?.num_milliseconds())
}

/// The fields as an update, times from `now_ms`.
fn update(fields: Fields, now_ms: i64) -> Result<Update> {
    let timer = match (&fields.countdown, fields.count_up) {
        (Some(duration), _) => Some(Timer {
            ends: Some(now_ms + span_ms(duration)?),
            starts: None,
        }),
        (None, true) => Some(Timer {
            ends: None,
            starts: Some(now_ms),
        }),
        (None, false) => None,
    };
    let status = fields.status.map(|text| Status {
        text,
        tone: fields.status_tone.map(Into::into),
    });
    Ok(Update {
        title: None,
        subtitle: fields.subtitle,
        status,
        progress: fields.progress.as_deref().map(progress).transpose()?,
        timer,
        counters: if fields.counter.is_empty() {
            None
        } else {
            Some(
                fields
                    .counter
                    .iter()
                    .map(|c| counter(c))
                    .collect::<Result<_>>()?,
            )
        },
        icon: fields.icon,
        tone: fields.tone.map(Into::into),
        clear: Vec::new(),
    })
}

/// The worker request a command makes.
pub(super) fn request(command: Command, now_ms: i64) -> Result<(&'static str, Value)> {
    Ok(match command {
        Command::Start { title, fields } => {
            let content = kit::merge(
                &Content {
                    title,
                    ..Content::default()
                },
                &update(fields, now_ms)?,
            );
            kit::validate(&content, now_ms).map_err(anyhow::Error::msg)?;
            ("live_set", json!({"content": content}))
        }
        Command::Update {
            title,
            fields,
            clear,
        } => {
            let mut update = update(fields, now_ms)?;
            update.title = title;
            update.clear = clear;
            ("live_set", json!({"update": update}))
        }
        Command::End { after } => {
            let after = after.as_deref().map(span_ms).transpose()?;
            ("live_end", json!({"dismiss_after_ms": after}))
        }
    })
}

pub(crate) fn command(command: Command) -> Result<()> {
    let ending = matches!(command, Command::End { .. });
    let (method, mut params) = request(command, chrono::Utc::now().timestamp_millis())?;
    if let Some(agent) = crate::worker::alerts::agent() {
        params["agent"] = json!(agent);
    }
    let socket = vendetta_protocol::socket_path()?;
    let reply = vendetta_protocol::Client::connect(&socket, "live")
        .context("The Vendetta worker is not running; start it with `vendetta notify start`")?
        .call(method, params)?;
    let chat = match reply["conversation_key"].as_str() {
        Some(_) if crate::worker::alerts::agent().is_none() => "this agent's".to_owned(),
        Some(key) => format!("{}'s", reply["origin"]["name"].as_str().unwrap_or(key)),
        None => "the root chat's".to_owned(),
    };
    if ending {
        println!("Ended {chat} Live Activity.");
    } else {
        println!(
            "{chat} Live Activity shows \"{}\"; the iPhone app shows it on the lock screen.",
            reply["content"]["title"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(key: &str) -> Caller {
        Caller(Origin {
            kind: OriginKind::Agent,
            name: format!("{key} title"),
            conversation_key: Some(key.into()),
        })
    }

    fn plugin(name: &str) -> Caller {
        Caller(Origin {
            kind: OriginKind::Plugin,
            name: name.into(),
            conversation_key: None,
        })
    }

    fn root() -> Caller {
        Caller(Origin {
            kind: OriginKind::Process,
            name: "watch.py".into(),
            conversation_key: None,
        })
    }

    const NOW: i64 = 1_800_000_000_000;

    fn start(title: &str) -> Set {
        Set {
            content: Some(Content {
                title: title.into(),
                ..Content::default()
            }),
            update: None,
            agent: None,
        }
    }

    #[test]
    fn each_caller_has_one_and_at_most_four_show() {
        let mut live = Live::default();
        let coach = agent("coach");
        live.set(&coach, start("Squats"), NOW).unwrap();
        live.set(&coach, start("Lunges"), NOW + 1).unwrap();
        assert_eq!(live.list().len(), 1);
        assert_eq!(live.list()[0].content.title, "Lunges");
        assert_eq!(live.list()[0].started_ms, NOW);
        assert_eq!(
            serde_json::to_value(live.list()[0]).unwrap()["origin"],
            json!({"kind": "agent", "name": "coach title", "conversation_key": "coach"})
        );
        for name in ["a", "b", "c"] {
            live.set(&plugin(name), start(name), NOW).unwrap();
        }
        let refused = live.set(&root(), start("fifth"), NOW).unwrap_err();
        assert!(refused.to_string().contains("4 live activities"));
        live.end(
            &coach,
            End {
                dismiss_after_ms: Some(300_000),
                agent: None,
            },
            NOW + 2,
        )
        .unwrap();
        live.set(&root(), start("fifth"), NOW + 3).unwrap();
        let ended = live
            .list()
            .into_iter()
            .find(|a| a.id == "agent:coach")
            .unwrap();
        assert_eq!(ended.state, State::Ended);
        assert_eq!(ended.dismiss_ms, Some(NOW + 2 + 300_000));
    }

    #[test]
    fn updates_need_a_showing_activity_and_valid_fields() {
        let mut live = Live::default();
        let coach = agent("coach");
        let update = |clear: &[&str]| Set {
            content: None,
            update: Some(Update {
                subtitle: Some("Set 4 of 5".into()),
                clear: clear.iter().map(|s| s.to_string()).collect(),
                ..Update::default()
            }),
            agent: None,
        };
        assert!(live.set(&coach, update(&[]), NOW).is_err());
        live.set(&coach, start("Squats"), NOW).unwrap();
        assert_eq!(
            live.set(&coach, update(&["timer"]), NOW)
                .unwrap()
                .content
                .subtitle
                .as_deref(),
            Some("Set 4 of 5")
        );
        assert!(live.set(&coach, update(&["html"]), NOW).is_err());
        assert!(live.set(&coach, start(""), NOW).is_err());
        assert!(
            live.end(
                &root(),
                End {
                    dismiss_after_ms: None,
                    agent: None,
                },
                NOW
            )
            .is_err()
        );
        assert!(
            live.end(
                &coach,
                End {
                    dismiss_after_ms: Some(5 * 60 * 60 * 1000),
                    agent: None,
                },
                NOW
            )
            .is_err()
        );
    }

    #[test]
    fn agents_that_exit_and_old_activities_end() {
        let mut live = Live::default();
        live.set(&agent("coach"), start("Squats"), NOW).unwrap();
        live.set(&agent("other"), start("Build"), NOW).unwrap();
        live.set(&root(), start("Root"), NOW).unwrap();
        let listed = vec![
            json!({"conversation_key": "coach", "state": "idle"}),
            json!({"conversation_key": "other", "state": "exited"}),
        ];
        assert!(live.sweep(NOW + 1, Some(&listed)));
        let active: Vec<_> = live
            .list()
            .into_iter()
            .filter(|a| a.state == State::Active)
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(active, ["agent:coach", "root"]);
        assert!(!live.sweep(NOW + 2, None));
        assert!(live.sweep(NOW + MAX_AGE_MS, None));
        assert!(live.list().iter().all(|a| a.state == State::Ended));
    }

    #[test]
    fn commands_make_requests() {
        let (method, params) = request(
            Command::Start {
                title: "Squats".into(),
                fields: Fields {
                    subtitle: Some("Set 3 of 5".into()),
                    status: Some("Rest".into()),
                    status_tone: Some(ToneArg::Accent),
                    progress: Some("3/5".into()),
                    countdown: Some("90s".into()),
                    counter: vec!["Reps=8".into(), "Weight = 100 kg".into()],
                    icon: Some("figure.run".into()),
                    ..Fields::default()
                },
            },
            NOW,
        )
        .unwrap();
        assert_eq!(method, "live_set");
        assert_eq!(
            params["content"],
            json!({"title":"Squats","subtitle":"Set 3 of 5","status":{"text":"Rest","tone":"accent"},
                "progress":{"value":3,"total":5},"timer":{"ends":NOW + 90_000},
                "counters":[{"label":"Reps","value":"8"},{"label":"Weight","value":"100 kg"}],
                "icon":"figure.run"})
        );
        let (_, params) = request(
            Command::Update {
                title: None,
                fields: Fields {
                    count_up: true,
                    ..Fields::default()
                },
                clear: vec!["progress".into()],
            },
            NOW,
        )
        .unwrap();
        assert_eq!(
            params["update"],
            json!({"timer":{"starts":NOW},"clear":["progress"]})
        );
        let (method, params) = request(
            Command::End {
                after: Some("5m".into()),
            },
            NOW,
        )
        .unwrap();
        assert_eq!(
            (method, params),
            ("live_end", json!({"dismiss_after_ms": 300_000}))
        );
        assert!(
            request(
                Command::Start {
                    title: "x".into(),
                    fields: Fields {
                        progress: Some("3 of 5".into()),
                        ..Fields::default()
                    }
                },
                NOW
            )
            .is_err()
        );
    }
}
