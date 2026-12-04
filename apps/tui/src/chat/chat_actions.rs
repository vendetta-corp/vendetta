//! The open chat's actions, Alt+. (the kit's `chatActions`), as the apps'
//! chat menu lists them (`vendetta_kit::chat_menu`), then the plugins'
//! `chat_menu` items. Voice and voice mode, which need a microphone, are
//! left out. Picked by digit, or ↑↓ and Enter.
use serde_json::Value;
use vendetta_kit::chat_menu::{self, RULE};
use vendetta_kit::models::Topic;

/// What an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Interrupt,
    /// Pinned first in the list, or not.
    Pin(bool),
    Mute(bool),
    Keep(bool),
    Ephemeral(bool),
    Read,
    Find,
    Terminal,
    Rename,
    Picture,
    Managers,
    Usage,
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
    /// Pinned first in the list.
    pub pinned: bool,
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
            "pin" if about.pinned => ("Unpin", Act::Pin(false)),
            "pin" => ("Pin", Act::Pin(true)),
            "mute" if topic.muted => ("Unmute", Act::Mute(false)),
            "mute" => ("Mute", Act::Mute(true)),
            "keep" if topic.kept => ("Don't keep", Act::Keep(false)),
            "keep" => ("Keep", Act::Keep(true)),
            "ephemeral" if topic.ephemeral => ("Not Ephemeral", Act::Ephemeral(false)),
            "ephemeral" => ("Make Ephemeral", Act::Ephemeral(true)),
            "read" => ("Mark as read", Act::Read),
            "terminal" => ("View terminal", Act::Terminal),
            "usage" => ("Usage & context…", Act::Usage),
            "rename" => ("Rename", Act::Rename),
            "picture" => ("Change picture…", Act::Picture),
            "managers" => ("Managers…", Act::Managers),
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
            pinned: self.model.pins.contains(&topic.id),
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
            // Asked first, as Ctrl+r in the switcher; refused as busy, asked again.
            Act::Restart => {
                self.dialog = Some(Dialog::Confirm {
                    topic: topic.to_owned(),
                    title: format!("Restart {name}?"),
                    body: "Its process stops and its conversation resumes on the installed build of its harness, with its chats and team.".into(),
                    action: "restart",
                    args: json!({"topic": topic}),
                    done: "Restarted".into(),
                });
            }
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
                    name,
                };
            }
            Act::Plugin(plugin, node) => self.model.plugin_action(topic, &plugin, &node),
            Act::Pin(pinned) => {
                self.model.pins.retain(|t| t != topic);
                if pinned {
                    self.model.pins.push(topic.to_owned());
                }
                if self.is_live() {
                    crate::ui::remember_value("chat_pins", json!(self.model.pins));
                }
                self.rebuild();
                self.model.toast = Some((
                    if pinned {
                        format!("Pinned {name}")
                    } else {
                        format!("Unpinned {name}")
                    },
                    false,
                ));
            }
            Act::Usage => {
                self.dialog = Some(Dialog::Usage(super::usage::UsageDialog::new(topic)));
                self.model.read_info(topic);
            }
            Act::Picture => {
                self.dialog = Some(Dialog::Picture {
                    topic: topic.to_owned(),
                    input: match &chat.picture {
                        Some(vendetta_kit::models::Picture::Emoji(emoji)) => emoji.clone(),
                        _ => String::new(),
                    },
                })
            }
            Act::Managers => {
                self.dialog = Some(Dialog::Managers(Managers::new(topic, &self.model)));
            }
        }
        Outcome::Stay
    }
}

/// The `avatar` request for what the picture dialog holds: an emoji, an
/// image file's path, or nothing to remove the picture. A terminal cannot
/// crop or shrink an image, so one past what the server takes is refused here.
pub(crate) fn picture_args(topic: &str, input: &str) -> Result<serde_json::Value, String> {
    use base64::Engine as _;
    let input = input.trim();
    if input.is_empty() {
        return Ok(json!({"topic": topic}));
    }
    let Some(path) = crate::chat::attach::existing_file(input) else {
        if input.contains(char::is_whitespace) || input.len() > 32 || input.contains('/') {
            return Err(format!("No image at {input}, and an emoji has no spaces."));
        }
        return Ok(json!({"topic": topic, "emoji": input}));
    };
    let bytes = std::fs::read(&path).map_err(|error| format!("Could not read {input}: {error}"))?;
    if bytes.len() > PICTURE_BYTES {
        return Err("The picture is over 512 KiB; the apps shrink one, the chooser can't.".into());
    }
    let mime = match imagesize::image_type(&bytes) {
        Ok(imagesize::ImageType::Jpeg) => "image/jpeg",
        Ok(imagesize::ImageType::Png) => "image/png",
        Ok(imagesize::ImageType::Webp) => "image/webp",
        _ => return Err("A picture is a JPEG, PNG, or WebP.".into()),
    };
    let size =
        imagesize::blob_size(&bytes).map_err(|_| "That image has no size to read.".to_owned())?;
    if size.width > PICTURE_SIDE || size.height > PICTURE_SIDE {
        return Err(format!(
            "The picture is {}×{}; at most 1024 px a side. The apps crop and shrink one, the chooser can't.",
            size.width, size.height
        ));
    }
    Ok(json!({
        "topic": topic,
        "image": base64::engine::general_purpose::STANDARD.encode(&bytes),
        "mime": mime,
    }))
}

/// The most bytes and pixels a side a chat picture has, as the server takes.
const PICTURE_BYTES: usize = 512 * 1024;
const PICTURE_SIDE: usize = 1024;

/// The managers dialog: the chat's managers, checked, oldest first, then
/// every other agent but the Master and those beneath it, which would make a
/// cycle; typing narrows by name. Save sets exactly those checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Managers {
    pub topic: String,
    /// What it had, oldest first.
    current: Vec<String>,
    pub picked: Vec<String>,
    pub query: String,
    pub at: usize,
}

impl Managers {
    pub(crate) fn new(topic: &str, model: &super::model::Model) -> Self {
        let current: Vec<String> = model
            .topic(topic)
            .map(|t| t.managers.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m != topic && model.topic(m).is_some())
            .collect();
        Self {
            topic: topic.to_owned(),
            picked: current.clone(),
            current,
            query: String::new(),
            at: 0,
        }
    }

    /// Every chat above `id` in its teams, at any depth.
    fn above(model: &super::model::Model, id: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let mut level = vec![id.to_owned()];
        while !level.is_empty() {
            let mut next = Vec::new();
            for at in &level {
                for m in model
                    .topic(at)
                    .map(|t| t.managers.clone())
                    .unwrap_or_default()
                {
                    if m != id && !found.contains(&m) {
                        found.push(m.clone());
                        next.push(m);
                    }
                }
            }
            level = next;
        }
        found
    }

    /// The rows shown: its managers, then the others the query matches.
    pub(crate) fn rows(&self, model: &super::model::Model) -> Vec<String> {
        let query = self.query.to_lowercase();
        let mut others: Vec<&vendetta_kit::models::Topic> = model
            .chat
            .state
            .topics
            .values()
            .filter(|t| !t.master && t.id != self.topic && !self.current.contains(&t.id))
            .filter(|t| !Self::above(model, &t.id).contains(&self.topic))
            .filter(|t| query.is_empty() || t.title.to_lowercase().contains(&query))
            .collect();
        others.sort_by_key(|a| a.title.to_lowercase());
        self.current
            .iter()
            .cloned()
            .chain(others.into_iter().map(|t| t.id.clone()))
            .collect()
    }

    /// A key: Some(topic, managers, toast) once saved.
    pub(crate) fn key(
        &mut self,
        key: KeyEvent,
        model: &super::model::Model,
    ) -> Option<(String, Vec<String>, String)> {
        let rows = self.rows(model);
        let last = rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Down | KeyCode::Tab => self.at = (self.at + 1).min(last),
            KeyCode::Up | KeyCode::BackTab => self.at = self.at.saturating_sub(1),
            KeyCode::Char(' ') => {
                if let Some(id) = rows.get(self.at) {
                    if let Some(i) = self.picked.iter().position(|m| m == id) {
                        self.picked.remove(i);
                    } else {
                        self.picked.push(id.clone());
                    }
                }
            }
            KeyCode::Enter => {
                let name =
                    |id: &String| model.topic(id).map(|t| t.title.clone()).unwrap_or_default();
                let done = match self.picked.as_slice() {
                    [] => "No managers".to_owned(),
                    [one] => format!("Managed by {}", name(one)),
                    many => format!("{} managers", many.len()),
                };
                return Some((self.topic.clone(), self.picked.clone(), done));
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.at = 0;
            }
            KeyCode::Char(c) if crate::keys::plain(&key) => {
                self.query.push(c);
                self.at = 0;
            }
            _ => {}
        }
        None
    }

    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, model: &super::model::Model) {
        use crate::dialog::{BLUE, FG, MUTED};
        use ratatui::style::Style;
        use ratatui::text::Line;
        let rows = self.rows(model);
        let mut lines = vec![
            Line::styled(format!("Find: {}▏", self.query), Style::default().fg(FG)),
            Line::default(),
        ];
        for (index, id) in rows.iter().enumerate() {
            let Some(t) = model.topic(id) else { continue };
            let mark = if self.picked.contains(id) {
                "[x]"
            } else {
                "[ ]"
            };
            let group = t
                .group
                .as_ref()
                .and_then(|g| model.chat.state.groups.get(g))
                .map_or("Other".to_owned(), |g| g.name.clone());
            let style = if index == self.at {
                Style::default().fg(BLUE).bold()
            } else {
                Style::default().fg(FG)
            };
            lines.push(Line::styled(format!("{mark} {} · {group}", t.title), style));
        }
        if rows.is_empty() {
            lines.push(Line::styled(
                "No agent matches.",
                Style::default().fg(MUTED),
            ));
        }
        lines.push(Line::default());
        lines.push(Line::styled(
            "↑↓ move · Space check · type to find · Enter save · Esc cancel",
            Style::default().fg(MUTED),
        ));
        let screen = frame.area();
        let height = (lines.len() as u16 + 2).min(screen.height);
        let inner = crate::dialog::modal(
            frame,
            "Managers",
            crate::dialog::width_for(screen.width, 72),
            height,
        );
        frame.render_widget(ratatui::widgets::Paragraph::new(lines), inner);
    }
}
