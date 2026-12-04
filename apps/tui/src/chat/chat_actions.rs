//! The open chat's actions, Alt+. (the kit's `chatActions`), as the apps'
//! chat menu lists them (`vendetta_kit::chat_menu`), then the plugins'
//! `chat_menu` items. What a terminal can't do (voice, pictures, pins, the
//! managers picker) is left out. Picked by digit, or ↑↓ and Enter.
use serde_json::Value;
use vendetta_kit::chat_menu::{self, RULE};
use vendetta_kit::models::Topic;

/// What an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Interrupt,
    Mute(bool),
    Keep(bool),
    Ephemeral(bool),
    Read,
    Find,
    Terminal,
    Rename,
    TeamChoices,
    /// Leave the manager's team.
    Release,
    StopManaging,
    Start,
    Restart,
    Stop,
    Delete,
    /// A plugin's item: its plugin and node.
    Plugin(String, String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub label: String,
    pub act: Act,
}

/// The open menu: its chat, its entries, `at` highlighted.
#[derive(Clone, Debug)]
pub(crate) struct Menu {
    pub topic: String,
    pub entries: Vec<Entry>,
    pub at: usize,
}

/// What the chat is beyond its topic, for its menu.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct About {
    pub unread: bool,
    /// Its worker is out of reach.
    pub unreachable: bool,
    /// It is in a manager's team.
    pub member: bool,
}

/// The chat's entries, in the apps' order.
pub(crate) fn entries(topic: &Topic, about: About, contributions: &[Value]) -> Vec<Entry> {
    let working = topic.state.working();
    let options = chat_menu::Options {
        interrupt: !topic.start.is_some(),
        unread: about.unread,
        master: topic.master,
        live: topic.state != vendetta_kit::models::AgentState::Exited,
        member: about.member,
        manager: topic.manager,
        voice: false,
        declared: topic.declared.is_some(),
        startable: topic
            .declared
            .as_ref()
            .is_some_and(|d| d.paused || d.idle_stopped || d.failed.is_some()),
        shared: topic
            .shared
            .as_ref()
            .map(|shared| shared.state == vendetta_app_wire::PeerState::Linked),
        working,
        starting: topic.start.is_some(),
        unreachable: about.unreachable,
        ..chat_menu::Options::default()
    };
    let mut out = vec![Entry {
        label: "Search in chat".into(),
        act: Act::Find,
    }];
    for action in chat_menu::actions(&options) {
        let (label, act) = match action {
            // Interrupt ends a turn only while there is one.
            "interrupt" if working => ("Interrupt", Act::Interrupt),
            "mute" if topic.muted => ("Unmute", Act::Mute(false)),
            "mute" => ("Mute", Act::Mute(true)),
            "keep" if topic.kept => ("Don't keep", Act::Keep(false)),
            "keep" => ("Keep", Act::Keep(true)),
            "ephemeral" if topic.ephemeral => ("Not Ephemeral", Act::Ephemeral(false)),
            "ephemeral" => ("Make Ephemeral", Act::Ephemeral(true)),
            "read" => ("Mark as read", Act::Read),
            "terminal" => ("View terminal", Act::Terminal),
            "rename" => ("Rename", Act::Rename),
            "teamChoices" => ("Team model & effort…", Act::TeamChoices),
            "removeFromManager" => ("Leave the team", Act::Release),
            "stopManaging" => ("Stop Managing", Act::StopManaging),
            "start" => ("Start agent", Act::Start),
            "restart" => ("Restart", Act::Restart),
            "stop" if topic.declared.is_some() => ("Pause agent", Act::Stop),
            "stop" => ("Stop agent", Act::Stop),
            "delete" => ("Delete agent and chat", Act::Delete),
            // Rules group the apps' menu; this one lists by number.
            RULE => continue,
            _ => continue,
        };
        out.push(Entry {
            label: label.into(),
            act,
        });
    }
    // The plugins' items, for a live agent, an ended one, or both.
    let live = topic.state != vendetta_kit::models::AgentState::Exited;
    let plugins = contributions
        .iter()
        .filter(|entry| entry["slot"] == "chat_menu")
        .filter(|entry| {
            entry["modes"]
                .as_array()
                .is_none_or(|modes| modes.iter().any(|mode| mode == "advanced"))
        })
        .filter(|entry| {
            entry["when"]["live"]
                .as_bool()
                .is_none_or(|wanted| wanted == live)
        })
        .filter(|_| topic.shared.is_none())
        .filter_map(|entry| {
            Some(Entry {
                label: entry["label"].as_str()?.to_owned(),
                act: Act::Plugin(
                    entry["plugin"].as_str()?.to_owned(),
                    entry["id"].as_str()?.to_owned(),
                ),
            })
        });
    // Before stop and delete, as the apps put them.
    let at = out
        .iter()
        .position(|entry| {
            matches!(
                entry.act,
                Act::Start | Act::Restart | Act::Stop | Act::Delete
            )
        })
        .unwrap_or(out.len());
    let plugins: Vec<Entry> = plugins.collect();
    out.splice(at..at, plugins);
    out
}

use super::{ChatView, Dialog, Focus, Outcome};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::json;

impl ChatView {
    /// Alt+.: the open chat's actions.
    pub(super) fn open_chat_menu(&mut self) {
        let Some(topic) = self.open().cloned() else {
            self.model.toast = Some(("Open a chat for its actions.".into(), false));
            return;
        };
        let about = About {
            unread: self.model.unread(&topic.id) > 0,
            unreachable: self.model.unreachable(&topic).is_some(),
            member: !topic.managers.is_empty(),
        };
        self.chat_menu = Some(Menu {
            entries: entries(&topic, about, &self.model.contributions),
            topic: topic.id,
            at: 0,
        });
    }

    pub(super) fn chat_menu_key(&mut self, key: KeyEvent) -> Outcome {
        let Some(menu) = self.chat_menu.as_mut() else {
            return Outcome::Stay;
        };
        let last = menu.entries.len().saturating_sub(1);
        let picked = match key.code {
            KeyCode::Esc => {
                self.chat_menu = None;
                return Outcome::Stay;
            }
            // Alt+. again closes it, as `.` closes a message's.
            KeyCode::Char('.') if key.modifiers.contains(crossterm::event::KeyModifiers::ALT) => {
                self.chat_menu = None;
                return Outcome::Stay;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                menu.at = (menu.at + 1).min(last);
                None
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                menu.at = menu.at.saturating_sub(1);
                None
            }
            KeyCode::Home => {
                menu.at = 0;
                None
            }
            KeyCode::End => {
                menu.at = last;
                None
            }
            KeyCode::Enter => Some(menu.at),
            KeyCode::Char(c) => c
                .to_digit(10)
                .map(|d| d as usize)
                .filter(|d| (1..=menu.entries.len().min(9)).contains(d))
                .map(|d| d - 1),
            _ => None,
        };
        let Some(index) = picked else {
            return Outcome::Stay;
        };
        let menu = self.chat_menu.take().expect("open");
        let Some(entry) = menu.entries.into_iter().nth(index) else {
            return Outcome::Stay;
        };
        let outcome = self.run_chat_act(&menu.topic, entry.act);
        self.flush();
        outcome
    }

    fn run_chat_act(&mut self, topic: &str, act: Act) -> Outcome {
        let Some(chat) = self.model.topic(topic).cloned() else {
            return Outcome::Stay;
        };
        let name = if chat.master {
            "Master".to_owned()
        } else {
            chat.title.clone()
        };
        let mut agent = |action: &str, args: serde_json::Value, done: String| {
            self.model.agent_action(topic, action, args, &done);
        };
        match act {
            Act::Interrupt => {
                if !self.model.interrupting(topic) {
                    self.model.interrupt(topic);
                }
            }
            Act::Mute(muted) => agent(
                "mute",
                json!({"topic": topic, "muted": muted}),
                format!("{} {name}", if muted { "Muted" } else { "Unmuted" }),
            ),
            Act::Keep(kept) => agent(
                "keep",
                json!({"topic": topic, "kept": kept}),
                if kept {
                    format!("Keeping {name}")
                } else {
                    format!("No longer keeping {name}")
                },
            ),
            Act::Ephemeral(ephemeral) => agent(
                "ephemeral",
                json!({"topic": topic, "ephemeral": ephemeral}),
                if ephemeral {
                    format!("{name} goes once idle")
                } else {
                    format!("{name} stays")
                },
            ),
            Act::Restart => agent("restart", json!({"topic": topic}), "Restarted".into()),
            Act::Start => {
                if let Some(declared) = &chat.declared {
                    agent(
                        "start_declared",
                        json!({"folder": declared.folder, "id": declared.id}),
                        format!("Starting {name}"),
                    );
                }
            }
            Act::Release => agent(
                "release",
                json!({"topics": [topic]}),
                format!("{name} left the team"),
            ),
            Act::StopManaging => {
                let size = self
                    .model
                    .chat
                    .state
                    .topics
                    .values()
                    .filter(|t| t.managers.iter().any(|m| m == topic))
                    .count();
                let team = match size {
                    0 => "Its team is empty.".to_owned(),
                    1 => "1 agent leaves the team and keeps running on its own.".to_owned(),
                    n => format!("{n} agents leave the team and keep running on their own."),
                };
                self.dialog = Some(Dialog::Confirm {
                    topic: topic.to_owned(),
                    title: format!("Stop managing {name}'s team?"),
                    body: format!("{team} {name} is told."),
                    action: "release",
                    args: json!({"topics": [topic]}),
                    done: format!("{name} stopped managing"),
                });
            }
            Act::Read => self.mark_read(),
            Act::Find => self.start_find(),
            Act::Terminal => return self.terminal(),
            Act::Rename => {
                self.focus = Focus::Chat;
                return self.rename();
            }
            Act::Stop => {
                self.dialog = Some(Dialog::Stop {
                    topic: topic.to_owned(),
                })
            }
            Act::Delete => {
                self.dialog = Some(Dialog::Delete {
                    topics: vec![topic.to_owned()],
                })
            }
            Act::TeamChoices => {
                return Outcome::TeamChoices {
                    conversation: chat.conversation.clone(),
                    fleet_key: chat.fleet_key.clone(),
                };
            }
            Act::Plugin(plugin, node) => self.model.plugin_action(topic, &plugin, &node),
        }
        Outcome::Stay
    }
}
