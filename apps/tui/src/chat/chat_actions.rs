//! The open chat's actions, Alt+. (the kit's `chatActions`), as the apps'
//! chat menu lists them (`vendetta_kit::chat_menu`), then the plugins'
//! `chat_menu` items. Voice and voice mode, which need a microphone, are
//! left out. Picked by digit, or ↑↓ and Enter.
use ratatui::layout::Rect;
use serde_json::Value;
use vendetta_kit::agent_toasts::ToastSubject;
use vendetta_kit::chat_menu;
use vendetta_kit::models::Topic;

/// How long an ephemeral chat may stay idle, as the worker's default.
const EPHEMERAL_AFTER_MS: i64 = 30 * 60_000;

/// What an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Interrupt,
    /// Pinned first in the list, or not.
    Mute(bool),
    /// A manager's replies to team updates alert the owner, or are quiet.
    TeamUpdates(bool),
    Keep(bool),
    /// Listed first in its project, or its team, on every device; or not.
    Pin(bool),
    Ephemeral(bool),
    Read,
    /// Out of a group another keeps.
    LeaveGroup,
    Find,
    Terminal,
    /// Who is in the group.
    Agents,
    Rename,
    Move,
    GiveUpMove {
        from: String,
    },
    Picture,
    Managers,
    Usage,
    TeamChoices,
    /// Leave the manager's team.
    Release,
    StopManaging,
    Start,
    /// A failed start, again.
    Retry,
    Restart,
    /// Switch between headless and a terminal, keeping its conversation.
    SwitchHeadless(bool),
    Stop,
    Delete,
    /// Takes back a deletion that waits; or, once it was refused, puts its note away.
    TakeBack {
        refused: bool,
    },
    /// Hidden until a time the owner picks; or woken.
    Snooze(bool),
    /// Done with; or back.
    Settle(bool),
    /// A plugin's item: its plugin and node.
    Plugin(String, String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub label: String,
    pub act: Act,
    /// Chosen now: an entry the kit disables (Restart while a Stop is on its
    /// way, an action already on its way) is dimmed and does nothing.
    pub enabled: bool,
}

/// The open menu: its chat, its entries, `at` highlighted.
#[derive(Clone, Debug)]
pub(crate) struct Menu {
    pub topic: String,
    pub entries: Vec<Entry>,
    pub at: usize,
}

/// What the chat is beyond its topic, for its menu.
#[derive(Clone, Debug, Default)]
pub(crate) struct About {
    /// The chat, or a manager's team at any depth, has something unread.
    pub unread: bool,
    /// Its worker is out of reach.
    pub unreachable: bool,
    /// The owner pinned it.
    pub pinned: bool,
    /// Its actions on their way to the server.
    pub pending: Vec<String>,
    /// Its harness supports moving and another linked computer exists.
    pub can_move: bool,
    /// When the chat is currently moving, the computer it left (for "Stay on NAME").
    pub moving_from: Option<String>,
    /// The server's `agents restart` takes `headless`.
    pub restart_headless: bool,
    /// This computer's own worker ID when connected to its own app server.
    pub own_worker: Option<String>,
}

/// The chat's entries, in the apps' order; `title_of` names another chat.
pub(crate) fn entries(
    topic: &Topic,
    about: About,
    contributions: &[Value],
    title_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<Entry> {
    let worker = topic
        .worker
        .as_ref()
        .filter(|w| about.own_worker.as_deref() != Some(w.id.as_str()))
        .map(|w| w.name.as_str());
    let harness_headless = topic.headless
        || topic
            .provider
            .as_deref()
            .is_some_and(|provider| crate::launch_options::can_headless(worker, None, provider));
    let context = chat_menu::Context {
        interrupt: true,
        unread: about.unread,
        unreachable: about.unreachable,
        host_away: about.unreachable,
        pinned: about.pinned,
        pending: about.pending,
        can_move: about.can_move,
        harness_headless,
        restart_headless: about.restart_headless,
        ..chat_menu::Context::default()
    };
    let mut out = vec![Entry {
        label: "Search in chat".into(),
        act: Act::Find,
        enabled: true,
    }];
    if topic.group_chat.is_some() {
        out.push(Entry {
            label: vendetta_kit::group::AGENTS.into(),
            act: Act::Agents,
            enabled: true,
        });
    }
    // Sections are rules in the apps' menus; this one lists by number.
    for item in chat_menu::menu(&chat_menu::Chat::of(topic), &context, title_of)
        .into_iter()
        .flatten()
    {
        let act = match item.action {
            // Interrupt shows only while there is a turn to end, keeping
            // the other entries' digits.
            "interrupt" if item.enabled => Act::Interrupt,
            "interrupt" => continue,
            "mute" => Act::Mute(true),
            "unmute" => Act::Mute(false),
            "teamUpdatesOn" => Act::TeamUpdates(true),
            "teamUpdatesOff" => Act::TeamUpdates(false),
            "keep" => Act::Keep(true),
            "unkeep" => Act::Keep(false),
            "pin" => Act::Pin(true),
            "unpin" => Act::Pin(false),
            "ephemeral" => Act::Ephemeral(true),
            "notEphemeral" => Act::Ephemeral(false),
            "read" => Act::Read,
            "terminal" => Act::Terminal,
            "usage" => Act::Usage,
            "rename" => Act::Rename,
            "move" => Act::Move,
            "picture" => Act::Picture,
            "managers" => Act::Managers,
            "teamChoices" => Act::TeamChoices,
            "removeFromManager" => Act::Release,
            "stopManaging" => Act::StopManaging,
            "start" => Act::Start,
            "retry" => Act::Retry,
            "restart" => Act::Restart,
            "goHeadless" => Act::SwitchHeadless(true),
            "goTerminal" => Act::SwitchHeadless(false),
            "stop" | "pause" => Act::Stop,
            "delete" => Act::Delete,
            "leaveGroup" => Act::LeaveGroup,
            "takeBack" => Act::TakeBack { refused: false },
            "snooze" => Act::Snooze(true),
            "unsnooze" => Act::Snooze(false),
            "settle" => Act::Settle(true),
            "unsettle" => Act::Settle(false),
            // Voice needs a microphone; the rest the chooser does elsewhere.
            _ => continue,
        };
        out.push(Entry {
            label: item.title,
            act,
            enabled: item.enabled,
        });
    }
    // The apps' OK beside the note, which has no button here.
    let refused = topic.deletion.as_ref().map(|deletion| deletion.state)
        == Some(vendetta_app_wire::DeletionState::Refused);
    if refused {
        out.push(Entry {
            label: "Dismiss \"Not deleted\"".into(),
            act: Act::TakeBack { refused },
            enabled: !(context.pending.iter()).any(|pending| pending == "takeBack"),
        });
    }
    if let Some(from) = about.moving_from {
        out.push(Entry {
            label: format!("Stay on {from}"),
            act: Act::GiveUpMove { from },
            enabled: !(context.pending.iter()).any(|pending| pending == "giveUpMove"),
        });
    }
    // The plugins' items, for a live agent, an ended one, or both.
    let live = topic.state != vendetta_kit::models::AgentState::Exited;
    let plugins = contributions
        .iter()
        .filter(|entry| entry["slot"] == "chat_menu")
        .filter(|entry| {
            entry["when"]["live"]
                .as_bool()
                .is_none_or(|wanted| wanted == live)
        })
        .filter(|_| topic.shared.is_none() && topic.group_chat.is_none() && !about.unreachable)
        .filter_map(|entry| {
            Some(Entry {
                label: entry["label"].as_str()?.to_owned(),
                act: Act::Plugin(
                    entry["plugin"].as_str()?.to_owned(),
                    entry["id"].as_str()?.to_owned(),
                ),
                enabled: true,
            })
        });
    // Before stop and delete, as the apps put them.
    let at = out
        .iter()
        .position(|entry| {
            matches!(
                entry.act,
                Act::Start
                    | Act::Retry
                    | Act::Restart
                    | Act::SwitchHeadless(_)
                    | Act::Stop
                    | Act::Delete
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
        self.menu_of(topic, false);
    }

    /// The actions of the chat `topic` names without opening it, as the By
    /// state view offers them: what needs the open chat (search, rename, its
    /// terminal, its team's choices) stays listed, dimmed, so no digit moves.
    pub(crate) fn open_menu_for(&mut self, topic: &str) -> bool {
        let Some(topic) = self.model.topic(topic).cloned() else {
            return false;
        };
        self.menu_of(topic, true);
        true
    }

    fn menu_of(&mut self, topic: Topic, unopened: bool) {
        let can_move = !self.model.moving.contains_key(&topic.id)
            && self.model.can_move(&topic)
            && !vendetta_kit::chat_move::targets(
                &self.model.workers,
                topic.worker.as_ref().map(|w| w.id.as_str()),
                self.model.self_worker.as_deref(),
            )
            .is_empty();
        let moving_from = self
            .model
            .moving
            .get(&topic.id)
            .and_then(|m| m.from.clone());
        let about = About {
            unread: !self.model.markable(&topic.id).is_empty(),
            unreachable: self.model.unreachable(&topic).is_some(),
            pinned: self.model.pinned(&topic.id),
            pending: self.model.pending_actions(&topic.id),
            can_move,
            moving_from,
            restart_headless: self.model.chat.state.features.restart_headless,
            own_worker: self.own_worker().map(str::to_owned),
        };
        let mut entries = entries(&topic, about, &self.model.contributions, &|id| {
            self.model.topic(id).map(|t| t.title.clone())
        });
        if unopened {
            for entry in &mut entries {
                if matches!(
                    entry.act,
                    Act::Find | Act::Agents | Act::Rename | Act::Terminal | Act::TeamChoices
                ) {
                    entry.enabled = false;
                }
            }
        }
        // The cursor starts on what can be picked.
        let at = entries.iter().position(|e| e.enabled).unwrap_or(0);
        self.chat_menu = Some(Menu {
            entries,
            topic: topic.id,
            at,
        });
    }

    /// A menu or dialog the chat view holds is open.
    pub(crate) fn overlay_open(&self) -> bool {
        self.chat_menu.is_some() || self.dialog.is_some()
    }

    /// Whether `key` opens a chat's actions here.
    pub(crate) fn opens_menu(&self, key: KeyEvent) -> bool {
        self.keys.action(key, false) == Some(super::keymap::ChatAction::ChatActions)
    }

    /// The menu and dialog over the screen behind, which is not the chat view's.
    /// `keep` is the rows (top, bottom) of the selection:
    /// the menu goes above them when it fits, else below, never over them.
    pub(crate) fn draw_overlays(&mut self, frame: &mut ratatui::Frame, keep: Option<(u16, u16)>) {
        let area = frame.area();
        if let Some(menu) = &self.chat_menu {
            let need = menu.entries.len() as u16 + 3;
            let place = keep.and_then(|(top, bottom)| {
                let above = Rect {
                    height: top.saturating_sub(area.y),
                    ..area
                };
                let below = Rect {
                    y: bottom + 1,
                    height: area.bottom().saturating_sub(bottom + 1),
                    ..area
                };
                [above, below].into_iter().find(|r| r.height >= need)
            });
            super::reading::draw_chat_menu(frame, place.unwrap_or(area), menu);
        }
        self.draw_open_dialog(frame);
    }

    /// The dialog the open chat holds, over a screen that shows it as a panel.
    pub(crate) fn draw_open_dialog(&self, frame: &mut ratatui::Frame) {
        if let Some(dialog) = &self.dialog {
            self.draw_dialog(frame, dialog);
        }
    }

    /// The actions on their way for a chat, for tests.
    #[cfg(test)]
    pub(crate) fn pending_for_test(&self, topic: &str) -> Vec<String> {
        self.model.pending_actions(topic)
    }

    /// Forgets a toast the screen showed.
    pub(crate) fn clear_toast(&mut self) {
        self.model.toast = None;
    }

    /// The key that opens a chat's actions, as written in a footer.
    pub(crate) fn actions_label(&self) -> String {
        self.keys
            .label(super::keymap::ChatAction::ChatActions)
            .unwrap_or_default()
    }

    /// What the last action said, for a screen that has no status line of the chat's.
    pub(crate) fn toast_text(&self) -> Option<(String, bool)> {
        self.model.toast.clone()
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
        let mut menu = self.chat_menu.take().expect("open");
        // One the kit disables now stays highlighted and does nothing.
        if menu.entries.get(index).is_some_and(|e| !e.enabled) {
            menu.at = index;
            self.chat_menu = Some(menu);
            return Outcome::Stay;
        }
        let Some(entry) = menu.entries.into_iter().nth(index) else {
            return Outcome::Stay;
        };
        let outcome = self.run_chat_act(&menu.topic, entry.act);
        self.flush();
        outcome
    }

    pub(super) fn run_chat_act(&mut self, topic: &str, act: Act) -> Outcome {
        let Some(chat) = self.model.topic(topic).cloned() else {
            return Outcome::Stay;
        };
        let name = if chat.master {
            "Master".to_owned()
        } else {
            chat.title.clone()
        };
        let subject = |on: bool| ToastSubject {
            name: name.clone(),
            on,
            ..ToastSubject::default()
        };
        let mut agent = |action: &str, args: serde_json::Value, subject: ToastSubject| {
            self.model.agent_action(topic, action, args, subject);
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
                subject(muted),
            ),
            Act::TeamUpdates(on) => agent(
                "set_team_updates",
                json!({"topic": topic, "on": on}),
                subject(on),
            ),
            Act::Keep(kept) => agent(
                "keep",
                json!({"topic": topic, "kept": kept}),
                ToastSubject {
                    detail: "the chat".into(),
                    ..subject(kept)
                },
            ),
            Act::Pin(pinned) => agent(
                "pin",
                json!({"topic": topic, "pinned": pinned}),
                subject(pinned),
            ),
            Act::Ephemeral(ephemeral) => agent(
                "ephemeral",
                json!({"topic": topic, "ephemeral": ephemeral}),
                ToastSubject {
                    detail: vendetta_kit::agent_toasts::idle_words(EPHEMERAL_AFTER_MS),
                    ..subject(ephemeral)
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
                    subject: subject(false),
                });
            }
            Act::SwitchHeadless(headless) => {
                self.dialog = Some(Dialog::Confirm {
                    topic: topic.to_owned(),
                    title: if headless {
                        "Go on headless?".into()
                    } else {
                        "Go on in a terminal?".into()
                    },
                    body: vendetta_kit::restart::switch_prompt(headless).into(),
                    action: "restart",
                    args: json!({"topic": topic, "headless": headless}),
                    subject: subject(false),
                });
            }
            Act::Start => {
                if let Some(declared) = &chat.declared {
                    let mut args = json!({"folder": declared.folder, "id": declared.id});
                    if let Some(worker) = &declared.worker {
                        args["at"] = json!(worker);
                    }
                    agent("start_declared", args, subject(false));
                }
            }
            Act::Retry => {
                self.model.retry_start(topic);
            }
            // Leaves the one team it is drawn under, else every team.
            Act::Release => {
                let leaving =
                    chat_menu::leaving(&chat_menu::Chat::of(&chat), None).map(str::to_owned);
                let manager = leaving.as_deref().and_then(|m| self.model.topic(m));
                let subject = ToastSubject {
                    name: manager.map(|m| m.title.clone()).unwrap_or_default(),
                    on: manager.is_some(),
                    ..ToastSubject::default()
                };
                let mut args = json!({"topics": [topic]});
                if let Some(manager) = &leaving {
                    args["manager"] = json!(manager);
                }
                self.model.agent_action(topic, "release", args, subject);
            }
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
                    subject: ToastSubject::default(),
                });
            }
            // The chat and, a manager's, its team at any depth, as the apps.
            Act::Read => {
                self.model.mark_read_covering(topic);
                self.flush();
            }
            Act::LeaveGroup => {
                self.dialog = Some(Dialog::Confirm {
                    topic: topic.to_owned(),
                    title: format!("Leave {}?", chat.title),
                    body: vendetta_kit::group::LEAVING.to_owned(),
                    action: "group_leave",
                    args: json!({"topic": topic}),
                    subject: ToastSubject::default(),
                });
            }
            Act::Agents => {
                self.dialog = Some(Dialog::Agents(super::group::Agents::new(topic)));
            }
            Act::Find => self.start_find(),
            Act::Terminal => return self.terminal(),
            Act::Rename => {
                self.focus = Focus::Chat;
                return self.rename();
            }
            Act::Move => {
                self.dialog = Some(Dialog::Move(super::chat_move::MoveDialog::new(
                    &chat,
                    &self.model,
                )));
            }
            Act::GiveUpMove { from } => {
                self.model
                    .move_agent(topic, 0, Some(from), None, None, None, true, None);
            }
            Act::Stop => {
                self.dialog = Some(Dialog::Stop {
                    topic: topic.to_owned(),
                })
            }
            Act::Snooze(true) => {
                self.dialog = Some(Dialog::Snooze(super::snooze::Snooze::new(
                    topic,
                    super::now_ms(),
                    super::snooze::local_offset_min(),
                )));
            }
            Act::Snooze(false) => {
                agent("unsnooze", json!({"topic": topic}), ToastSubject::default())
            }
            Act::Settle(settle) => agent(
                if settle { "settle" } else { "unsettle" },
                json!({"topic": topic}),
                ToastSubject::default(),
            ),
            Act::TakeBack { refused } => agent(
                "take_back_deletion",
                json!({"topic": topic}),
                subject(refused),
            ),
            Act::Delete => {
                self.dialog = Some(Dialog::Delete {
                    topics: vec![topic.to_owned()],
                })
            }
            Act::TeamChoices => {
                return Outcome::TeamChoices {
                    chat: super::ChatName::of(&chat),
                    name,
                };
            }
            Act::Plugin(plugin, node) => self.model.plugin_action(topic, &plugin, &node),
            Act::Usage => {
                let headless = self.model.topic(topic).is_some_and(|t| t.headless);
                self.dialog = Some(Dialog::Usage(super::usage::UsageDialog::new(
                    topic, headless,
                )));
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

    /// Asks before `topic`'s agent restarts with `login`.
    pub(super) fn ask_login(&mut self, topic: &str, login: &vendetta_kit::logins::KitLoginEntry) {
        let name = self
            .model
            .topic(topic)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        self.dialog = Some(Dialog::Confirm {
            topic: topic.to_owned(),
            title: vendetta_kit::restart::question(&name, None, Some(&login.label)),
            body: vendetta_kit::logins::RESTARTS.into(),
            action: "restart",
            args: json!({
                "topic": topic,
                "login": {"provider": login.provider, "source": login.source},
            }),
            subject: ToastSubject {
                name,
                login: Some(login.label.clone()),
                ..ToastSubject::default()
            },
        });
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

    /// A key: Some(topic, managers, what the toast names) once saved.
    pub(crate) fn key(
        &mut self,
        key: KeyEvent,
        model: &super::model::Model,
    ) -> Option<(String, Vec<String>, ToastSubject)> {
        let rows = self.rows(model);
        match key.code {
            KeyCode::Down | KeyCode::Tab => self.at = crate::select::down(self.at, rows.len()),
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
                let subject = ToastSubject {
                    name: self
                        .picked
                        .first()
                        .and_then(|id| model.topic(id))
                        .map(|t| t.title.clone())
                        .unwrap_or_default(),
                    count: self.picked.len() as u32,
                    ..ToastSubject::default()
                };
                return Some((self.topic.clone(), self.picked.clone(), subject));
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
                .map_or("Other".to_owned(), |g| g.title());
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
