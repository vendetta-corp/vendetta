//! Where each section's content comes from: the worker's agents and
//! alerts, the hub's tasks, or a program's own lines.
use crate::{agents, command, config, notifications, section::Section, todo};
use anyhow::{Result, bail};
use chrono::Utc;
use muxscope_protocol::AgentInfo;
use muxscope_ui_common::icons::IconSet;
use std::{
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

/// Dates read "today" and snoozes end without a change in the hub.
const RECOUNT: Duration = Duration::from_secs(30);
/// Alerts age and time out without a new one.
const AGE: Duration = Duration::from_secs(1);

/// Where a section's content comes from.
pub enum Source {
    Agents {
        max: usize,
        feed: Receiver<agents::Agents>,
        agents: Option<Vec<AgentInfo>>,
    },
    Todo {
        max: usize,
        feed: Receiver<Result<todo::Snapshot, String>>,
        snapshot: Option<todo::Snapshot>,
        built: Option<Instant>,
    },
    Command {
        name: String,
        runner: command::Runner,
        last: Section,
    },
    Notifications {
        settings: config::Notifications,
        feed: Receiver<Result<Vec<notifications::Notice>, String>>,
        notices: Option<Vec<notifications::Notice>>,
        built: Option<Instant>,
    },
}

/// Everything waiting on `feed`: the newest value, if any arrived.
fn newest<T>(feed: &Receiver<Result<T, String>>, name: &str) -> Result<Option<T>> {
    let mut newest = None;
    loop {
        match feed.try_recv() {
            Ok(Ok(value)) => newest = Some(value),
            Ok(Err(error)) => bail!(error),
            Err(TryRecvError::Empty) => return Ok(newest),
            Err(TryRecvError::Disconnected) => bail!("The {name} feed stopped"),
        }
    }
}

impl Source {
    pub fn new(section: &config::Section) -> Result<Self> {
        Ok(match section {
            config::Section::Agents(agents) => Self::Agents {
                max: agents.max,
                feed: agents::feed()?,
                agents: None,
            },
            config::Section::Todo(todo) => Self::Todo {
                max: todo.max,
                feed: todo::feed()?,
                snapshot: None,
                built: None,
            },
            config::Section::Notifications(settings) => Self::Notifications {
                settings: settings.clone(),
                feed: notifications::feed()?,
                notices: None,
                built: None,
            },
            config::Section::Dictation(_) => {
                anyhow::bail!("The dictation's place in the HUD is not a section")
            }
            config::Section::Command(configured) => Self::Command {
                name: configured.name.clone(),
                runner: command::Runner::start(
                    &configured.name,
                    &configured.command,
                    Duration::from_secs(configured.interval_seconds),
                )?,
                last: Section::default(),
            },
        })
    }

    /// What the card shows before the first content.
    pub fn waiting(&self, icons: &IconSet) -> Section {
        let (title, icon) = match self {
            Self::Agents { .. } => (agents::TITLE, icons.get(agents::ICON)),
            Self::Todo { .. } => (todo::TITLE, icons.get(todo::ICON)),
            Self::Command { name, .. } => (name.as_str(), ""),
            Self::Notifications { .. } => (notifications::TITLE, icons.get(notifications::ICON)),
        };
        Section {
            title: title.into(),
            icon: icon.into(),
            empty: "Loading…".into(),
            ..Section::default()
        }
    }

    /// A new section when there is news; an error ends the plugin.
    pub fn poll(&mut self, icons: &IconSet) -> Result<Option<Section>> {
        match self {
            Self::Agents { max, feed, agents } => {
                let Some(next) = newest(feed, "agent")? else {
                    return Ok(None);
                };
                let section = agents::section(&next, *max, icons);
                *agents = Some(next);
                Ok(Some(section))
            }
            Self::Todo {
                max,
                feed,
                snapshot,
                built,
            } => {
                let next = newest(feed, "to-do")?;
                let changed = next.is_some();
                if let Some(next) = next {
                    *snapshot = Some(next);
                }
                let Some(current) = snapshot else {
                    return Ok(None);
                };
                if !changed && built.is_some_and(|at| at.elapsed() < RECOUNT) {
                    return Ok(None);
                }
                *built = Some(Instant::now());
                Ok(Some(todo::section(current, *max, Utc::now(), icons)))
            }
            Self::Notifications {
                settings,
                feed,
                notices,
                built,
            } => {
                let next = newest(feed, "notifications")?;
                let changed = next.is_some();
                if let Some(next) = next {
                    *notices = Some(next);
                }
                let Some(current) = notices else {
                    return Ok(None);
                };
                if !changed && built.is_some_and(|at| at.elapsed() < AGE) {
                    return Ok(None);
                }
                *built = Some(Instant::now());
                Ok(Some(notifications::section(
                    current,
                    settings.seconds,
                    settings.max,
                    settings.visible,
                    Utc::now().timestamp_millis(),
                    icons,
                )))
            }
            Self::Command { name, runner, last } => Ok(runner.poll().map(|printed| {
                match printed {
                    Ok(section) => {
                        // A program may leave the title to the configured name.
                        let section = Section {
                            title: if section.title.is_empty() {
                                name.clone()
                            } else {
                                section.title
                            },
                            ..section
                        };
                        *last = section.clone();
                        section
                    }
                    // Keep the header the program last printed.
                    Err(error) => Section {
                        title: if last.title.is_empty() {
                            name.clone()
                        } else {
                            last.title.clone()
                        },
                        icon: last.icon.clone(),
                        error,
                        ..Section::default()
                    },
                }
            })),
        }
    }
}
