//! The preview's chat: the selected agent's transcript and message box, the
//! Chats view's own, in place of its terminal. Alt+v switches between them;
//! `[tui.preview] show` picks which shows first.
use super::*;
use crate::chat::Outcome;

impl App {
    /// The process key of the selected agent whose screen only its worker
    /// reads, read-only: a sandbox's, a shared one's, or another worker's.
    pub(super) fn worker_screen(&self) -> Option<String> {
        if self.selected_pane().is_some() {
            return None;
        }
        self.selected_sandbox()
            .filter(|sandbox| !sandbox.paneless)
            .map(|sandbox| sandbox.process_key.clone())
    }

    /// Why the selected agent shows only its chat: it is in no terminal
    /// pane here or on its worker.
    pub(super) fn chat_only(&self) -> Option<String> {
        if self.selected_pane().is_some() {
            return None;
        }
        if let Some(sandbox) = self.selected_sandbox() {
            return sandbox.paneless.then(|| {
                format!(
                    "Runs on {} in no terminal pane.",
                    clean(sandbox.worker.as_deref().unwrap_or_default())
                )
            });
        }
        let agent = self.selected_hostless()?;
        if agent.headless {
            return Some(format!(
                "Headless · pid {}; no terminal to open.",
                agent.pid
            ));
        }
        Some(format!(
            "Runs outside tmux · pid {}; {} switches to its window.",
            agent.pid,
            self.config.keys.label(Action::Confirm)
        ))
    }

    /// Whether the preview shows the selected agent's chat rather than its terminal.
    pub(super) fn chat_panel_shown(&self) -> bool {
        (self.chat_panel || self.chat_only().is_some())
            && self.interaction.is_none()
            && self.selection_detail().is_none()
            && self
                .selected_conversation()
                .is_some_and(|key| !key.is_empty())
    }

    /// Alt+v: the selected agent's chat, or its terminal again.
    pub(super) fn toggle_chat_panel(&mut self) {
        if let Some(why) = self.chat_only() {
            self.notice = why;
            return;
        }
        self.chat_panel = !self.chat_panel;
        self.chat_typing = false;
        self.interaction = None;
        self.chat_panel_key = None;
        if self.chat_panel && !self.config.preview.enabled {
            self.notice = format!(
                "The preview is hidden; {} shows it.",
                self.config.keys.label(Action::Preview)
            );
        }
    }

    /// Keeps the preview's chat on the selected agent: its chat opens as soon
    /// as the app lists it.
    pub(super) fn follow_chat_panel(&mut self) {
        let Some(key) = self.selected_conversation().filter(|key| !key.is_empty()) else {
            return;
        };
        if self.chats.is_none() {
            self.chats = Some(self.new_chats());
        }
        let chats = self.chats.as_mut().expect("made");
        if self.chat_panel_key.as_deref() != Some(key.as_str()) {
            self.chat_typing = false;
            chats.close_open();
            self.chat_panel_key = Some(key.clone());
        }
        if chats.open().is_none() {
            chats.open_conversation(&key);
        }
    }

    /// Enter on a live agent opens its chat, `[tui] enter` (or, as a picker,
    /// `picker_enter`) being `chat`; anything else opens as before. An agent
    /// another person shares runs on their host, its chat in the apps: Enter
    /// says so instead.
    pub(super) fn enter_opens_chat(&self) -> bool {
        self.config.enter == crate::config::Enter::Chat
            && self.config.preview.enabled
            && !self.opens_agents()
            && self.selected_received().is_none()
            && !self.selected_entry().is_some_and(|entry| entry.exited)
            && self
                .selected_conversation()
                .is_some_and(|key| !key.is_empty())
    }

    /// Opens the selected agent's chat in the preview, its message box
    /// taking the keys once the chat is listed; in the Chats view while the
    /// preview is off or does not fit.
    pub(super) fn open_chat_panel(&mut self) {
        if !self.preview_visible(self.screen.width, self.screen.height) {
            self.open_agent_chat();
            return;
        }
        self.by_state = None;
        if !self.chat_panel_shown() {
            self.chat_panel = true;
            self.chat_typing = false;
            self.interaction = None;
            self.chat_panel_key = None;
            self.follow_chat_panel();
        }
        if let Some(chats) = self.chats.as_mut().filter(|chats| chats.open().is_some()) {
            chats.write();
            self.chat_typing = true;
        }
    }

    /// Shift+Enter on the preview's chat: its message box takes the keys.
    pub(super) fn enter_chat_panel(&mut self) {
        match self.chats.as_mut().filter(|chats| chats.open().is_some()) {
            Some(chats) => {
                chats.write();
                self.chat_typing = true;
            }
            None => self.error = "Its chat is not listed yet.".into(),
        }
    }

    /// Takes one event while the preview's chat has the keys; `Some` leaves the loop.
    pub(super) fn chat_panel_event(
        &mut self,
        event: Event,
        terminals: &crate::terminal::Terminals,
        launch_terminal: &Option<String>,
    ) -> Result<Option<Flow>> {
        let Some(chats) = self.chats.as_mut() else {
            self.chat_typing = false;
            return Ok(None);
        };
        let key = match event {
            Event::Paste(text) => {
                chats.paste(&text);
                return Ok(None);
            }
            Event::Mouse(mouse) => {
                chats.mouse(mouse);
                return Ok(None);
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => key,
            _ => return Ok(None),
        };
        self.error.clear();
        self.notice.clear();
        let action = self.config.keys.action(key);
        let chord = key.modifiers.intersects(
            crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::ALT,
        );
        match action {
            // In the message box they are Chats' keys (a new line, queue);
            // Esc leaves it. An open dialog takes every key first.
            Some(Action::PreviewExit | Action::PreviewEnter)
                if !chats.typing() && !chats.overlay_open() =>
            {
                self.chat_typing = false;
                return Ok(None);
            }
            Some(Action::PreviewChat) if !chats.overlay_open() => {
                self.toggle_chat_panel();
                return Ok(None);
            }
            Some(Action::Abort) if chats.clear_box() => return Ok(None),
            Some(Action::Abort) if chord || !chats.typing() => return Ok(Some(Flow::Exit(None))),
            Some(Action::Chats) if (chord || !chats.typing()) && !chats.overlay_open() => {
                self.chat_typing = false;
                self.show_chats();
                return Ok(None);
            }
            _ => {}
        }
        // Esc outside the message box returns to the agents.
        if !chats.typing() && !chats.overlay_open() && key.code == KeyCode::Esc {
            self.chat_typing = false;
            return Ok(None);
        }
        match chats.panel_key(key) {
            Outcome::Terminal { chat, worker } => {
                match self.chat_pane(&chat) {
                    Some(target) => return Ok(Some(Flow::Exit(Some(target)))),
                    // Its screen, read-only, in the chat's place.
                    None if self.worker_screen().is_some() => {
                        self.chat_typing = false;
                        self.chat_panel = false;
                    }
                    None => {
                        self.error = match worker {
                            Some(worker) => format!("This agent runs on {}", clean(&worker)),
                            None => "Its agent shows in no terminal here.".into(),
                        }
                    }
                }
            }
            Outcome::Stay => {}
            Outcome::Hide { .. } => self.chat_typing = false,
            // Every other key acts as it does in Chats.
            outcome => {
                self.chat_typing = false;
                return self.chat_outcome(outcome, terminals, launch_terminal);
            }
        }
        Ok(None)
    }

    /// The selected agent's chat in the preview's place.
    pub(super) fn draw_chat_panel(&mut self, frame: &mut Frame, rect: Rect) {
        let only = self.chat_only();
        // Its keys under the transcript, dim, as the switcher's footer shows them.
        let write = self.config.keys.label(Action::PreviewEnter);
        let idle = if only.is_some() {
            format!("{write} write")
        } else {
            format!(
                "{write} write · {} terminal",
                self.config.keys.label(Action::PreviewChat)
            )
        };
        let hints = (idle, format!("{} return", self.preview_return_keys()));
        let block = Block::default();
        let mut inner = block.inner(rect);
        frame.render_widget(block, rect);
        self.preview_area = inner;
        if let Some(why) = only {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    fit(&why, inner.width),
                    Style::default().fg(MUTED),
                )),
                Rect { height: 1, ..inner },
            );
            inner.y += 1;
            inner.height = inner.height.saturating_sub(1);
        }
        if let Some(chats) = self.chats.as_mut() {
            chats.draw_panel(frame, inner, &self.icons, hints);
        }
    }
}
