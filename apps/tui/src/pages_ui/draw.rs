//! Ratatui rendering for plugin pages, navigation tabs, filters, menus, prompts, and overlays.
use super::{
    Composer, Item, LOCAL, Menu, Picker, Prompt, SWATCH_ROW, Screen, Sending, marks::takes_marks,
    secrets::draw_answer, text,
};
use crate::{
    dialog::{self, BLUE, FG, MUTED, RED, SURFACE},
    keys::{Action, Keys},
    plugin_page::{self, View},
    sandboxes_ui::Project,
};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph},
};
use vendetta_ui_common::icons::IconSet;

impl Screen {
    /// What a box that sends to the agent `key` says: once it takes long, why.
    fn sending_words(&self, key: &str, sandboxes: &[Project]) -> String {
        vendetta_protocol::sandbox_identity(key)
            .and_then(|(name, _)| sandboxes.iter().find(|one| one.name == name))
            .and_then(|sandbox| sandbox.waiting(self.sent))
            .unwrap_or_else(|| "Sending…".to_owned())
    }

    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        keys: &Keys,
        icons: &IconSet,
        status: Option<(&str, bool)>,
        sandboxes: &[Project],
    ) {
        let area = frame.area();
        let tray = self
            .view
            .as_ref()
            .is_some_and(|view| !view.drafts.is_empty() && takes_marks(&view.page));
        let [tabs, body, marks, footer] = Layout::vertical([
            Constraint::Length(u16::from(self.navs.len() > 1)),
            Constraint::Fill(1),
            Constraint::Length(u16::from(tray)),
            Constraint::Length(1),
        ])
        .areas(area);
        if tray && let Some(view) = &self.view {
            draw_tray(frame, keys, marks.inner(Margin::new(1, 0)), view);
        }
        self.draw_navs(frame, tabs);
        let body = body.inner(Margin::new(1, 0));
        self.page_area.set(body);
        let answered = self.answered_keys();
        match &self.view {
            Some(view) => view.draw(frame, body, &self.look(icons, &answered)),
            None => {
                let words = if !self.read {
                    "Reading the overview…".to_owned()
                } else if let Some(error) = &self.error {
                    error.clone()
                } else if self.gone {
                    "This page is no longer offered; its plugin stopped.".to_owned()
                } else if self.shown.is_none() {
                    "No plugin offers an overview: turn on [plugins.dashboard].".to_owned()
                } else {
                    "Reading the page…".to_owned()
                };
                frame.render_widget(
                    Paragraph::new(Line::styled(words, Style::default().fg(MUTED))),
                    body,
                );
            }
        }
        // The status, else the keys.
        let own = self
            .status
            .as_ref()
            .map(|(text, error)| (text.as_str(), *error));
        let line = match own.or(status) {
            Some((text, error)) => Line::styled(
                text.to_owned(),
                Style::default().fg(if error { RED } else { FG }),
            ),
            None => dialog::action_hints(keys, &self.hints()),
        };
        frame.render_widget(Paragraph::new(line), footer.inner(Margin::new(1, 0)));
        if let Some(prompt) = &self.prompt {
            let sending = self.sending_words(&prompt.process_key, sandboxes);
            draw_prompt(frame, keys, body, prompt, &sending);
        }
        if let Some(composer) = &self.composer {
            draw_composer(frame, keys, body, composer, self.view.as_ref());
        }
        if let (Some(sending), Some(view)) = (&self.sending, &self.view) {
            let root = view.node(&view.page.root);
            let chat = root.map_or("", |root| text(&root["chat_key"]));
            let words = self.sending_words(chat, sandboxes);
            draw_sending(frame, keys, sending, view, &words);
        }
        if let Some(menu) = &self.menu {
            let title = self
                .chosen()
                .map(|agent| agent.title)
                .or_else(|| {
                    let view = self.view.as_ref()?;
                    let node = view.node(&menu.key)?;
                    Some(
                        [&node["path"], &node["title"], &node["label"]]
                            .into_iter()
                            .map(text)
                            .find(|t| !t.is_empty())
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .unwrap_or_default();
            self.menu_area.set(draw_menu(frame, keys, menu, &title));
        }
        if let Some(picker) = &self.picker {
            draw_picker(frame, keys, picker);
        }
        if let Some(forward) = &self.forward {
            forward.draw(frame, keys);
        }
        if self.filtering.is_some() {
            self.draw_filter(frame, keys);
        }
        if let Some((question, _, _)) = &self.confirm {
            dialog::confirm(frame, keys, question, "", 0);
        }
        if let Some(allowing) = &self.allowing {
            allowing.reading.draw(frame, |read| {
                let next = if read {
                    (Action::Confirm, "allow")
                } else {
                    (Action::Down, "more")
                };
                dialog::action_hints(keys, &[next, (Action::Cancel, "back")])
            });
        }
        if let Some((_, menu)) = &self.vault_menu {
            menu.draw(frame, keys);
        }
        if let Some((id, typed)) = &self.typing_answer
            && let Some(request) = self.secrets.iter().find(|r| r.id == *id)
        {
            draw_answer(frame, keys, request, typed.chars().count());
        }
        if let Some(request) = self
            .always
            .as_ref()
            .and_then(|id| self.secrets.iter().find(|r| r.id == *id))
        {
            let (title, text) = crate::secrets_ui::always_question(request);
            dialog::confirm(frame, keys, &title, &text, 0);
        }
        if let Some(asking) = &self.asking {
            plugin_page::draw_ask(frame, keys, &asking.ask, asking.selected, asking.typing);
        }
        if self.help {
            let pages =
                crate::chat::nav::help_rows(&self.nav_letters(), &keys.label(Action::GoToPage));
            draw_help(frame, keys, &pages);
        }
    }

    pub(super) fn hints(&self) -> Vec<(Action, &'static str)> {
        if let Some(view) = &self.view
            && view.marking.is_some()
        {
            return vec![
                (Action::Down, "more lines"),
                (Action::Mark, "write the note"),
                (Action::Cancel, "cancel"),
            ];
        }
        let marks = self
            .view
            .as_ref()
            .is_some_and(|view| takes_marks(&view.page));
        // What Enter does on the focused node.
        let focused = self
            .view
            .as_ref()
            .and_then(|view| view.node(view.focus.as_deref()?));
        let enter = match focused {
            Some(node) if node["kind"] == "toggle_row" && !node["on"].is_null() => "switch",
            Some(node) if node["kind"] == "toggle_row" => "act",
            Some(node) if node["kind"] == "button" => "press",
            _ => "open",
        };
        let mut hints = vec![(Action::Confirm, enter), (Action::Search, "search")];
        if marks {
            hints.push((Action::Mark, "mark"));
            if self
                .view
                .as_ref()
                .is_some_and(|view| !view.drafts.is_empty())
            {
                hints.push((Action::SendMarks, "send marks"));
            }
        }
        if self
            .view
            .as_ref()
            .is_some_and(|view| !view.facets().is_empty())
        {
            hints.push((Action::Filter, "filter"));
        }
        if self
            .view
            .as_ref()
            .is_some_and(|view| view.facets().iter().any(|facet| facet.toggle))
        {
            hints.push((Action::Switch, "switch"));
        }
        if let Some(view) = &self.view
            && let Some(focus) = &view.focus
            && let Some(node) = view.page.nodes.get(focus)
            && View::folds(node)
        {
            hints.push((
                Action::ToggleBranch,
                if view.section_open(focus, node) {
                    "close"
                } else {
                    "open"
                },
            ));
        } else if let Some(view) = &self.view
            && let Some(focus) = &view.focus
            && view.tree_shown(focus)
        {
            hints.push((
                Action::ToggleBranch,
                if view.open_trees.contains(focus) {
                    "close team"
                } else {
                    "team"
                },
            ));
        }
        if self.chosen().is_some() {
            hints.extend([(Action::Prompt, "message"), (Action::Actions, "actions")]);
        } else if self.focus().is_some_and(|key| self.has_actions(&key)) {
            hints.push((Action::Actions, "actions"));
        }
        if self.focus().is_some_and(|key| self.names_chat(&key)) {
            hints.push((Action::OpenChat, "chat"));
        }
        if self.navs.len() > 1 {
            hints.push((Action::NextProject, "next page"));
        }
        hints.extend([(Action::Help, "keys"), (Action::Cancel, "back")]);
        hints
    }

    pub(super) fn draw_navs(&self, frame: &mut Frame, area: Rect) {
        if area.is_empty() {
            return;
        }
        let mut spans = vec![Span::raw(" ")];
        for nav in &self.navs {
            let current = self.shown.as_ref().is_some_and(|shown| {
                shown.plugin == nav.plugin && nav.on["page"] == shown.page.as_str()
            });
            // A status, a figure in its tone, takes the badge's place.
            let badge = match &nav.status {
                Some(_) => String::new(),
                None => nav
                    .badge
                    .filter(|badge| *badge > 0)
                    .map(|badge| format!(" {badge}"))
                    .unwrap_or_default(),
            };
            let style = if current {
                Style::default().fg(BLUE).underlined()
            } else if nav.plugin == LOCAL && nav.id == "requests" {
                // A notice: something waits for the owner.
                Style::default().fg(dialog::YELLOW)
            } else {
                Style::default().fg(MUTED)
            };
            match &nav.status {
                Some((figure, tone)) => {
                    spans.push(Span::styled(format!(" {} ", nav.label), style));
                    let color = match tone.as_deref() {
                        Some("ask") => Some(dialog::YELLOW),
                        Some("alarm") => Some(RED),
                        Some("ok") => Some(dialog::GREEN),
                        Some("accent") => Some(BLUE),
                        Some("muted") => Some(MUTED),
                        _ => None,
                    };
                    // `ask` and `alarm` put a dot of their tone before it.
                    if matches!(tone.as_deref(), Some("ask" | "alarm"))
                        && let Some(color) = color
                    {
                        spans.push(Span::styled("● ", Style::default().fg(color)));
                    }
                    spans.push(Span::styled(
                        format!("{figure} "),
                        color.map_or(style, |color| Style::default().fg(color)),
                    ));
                }
                None => spans.push(Span::styled(format!(" {}{badge} ", nav.label), style)),
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    pub(super) fn draw_filter(&self, frame: &mut Frame, keys: &Keys) {
        let Some(view) = &self.view else {
            return;
        };
        let facets = view.facets();
        let rows = self.filter_rows();
        let selected = self
            .filtering
            .as_ref()
            .map_or(0, |filtering| filtering.selected);
        let mut option_index = 0;
        let mut lines = Vec::new();
        for (facet, option) in &rows {
            let facet = &facets[*facet];
            match option {
                None => {
                    if !lines.is_empty() {
                        lines.push(Line::default());
                    }
                    lines.push(Line::styled(facet.label.clone(), Style::default().fg(FG)));
                }
                Some(option) => {
                    let (value, label) = &facet.options[*option];
                    let picked = view
                        .filter
                        .facets
                        .get(&facet.id)
                        .is_some_and(|picked| picked.contains(value));
                    let active = option_index == selected;
                    option_index += 1;
                    let line = Line::from(vec![
                        Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                        Span::styled(
                            if picked { "[x] " } else { "[ ] " },
                            Style::default().fg(if picked { BLUE } else { MUTED }),
                        ),
                        Span::styled(label.clone(), Style::default().fg(FG)),
                    ]);
                    lines.push(if active {
                        line.style(Style::default().bg(SURFACE))
                    } else {
                        line
                    });
                }
            }
        }
        let screen = frame.area();
        let height = (lines.len() as u16 + 4).min(screen.height);
        let inner = dialog::modal(frame, "Filter", dialog::width_for(screen.width, 48), height);
        let [list, hints] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        // Keeps the chosen option in view.
        let line = lines
            .iter()
            .position(|line| line.style.bg == Some(SURFACE))
            .unwrap_or(0) as u16;
        let scroll = line.saturating_sub(list.height.saturating_sub(1));
        frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list);
        frame.render_widget(
            Paragraph::new(dialog::hints(&[
                (keys.label(Action::Confirm), "pick"),
                (keys.label(Action::ClearInput), "clear all"),
                (keys.label(Action::Cancel), "done"),
            ])),
            hints,
        );
    }
}

/// The strip over the keys while marks wait: how many, where each is, and
/// the key that sends them.
pub(super) fn draw_tray(frame: &mut Frame, keys: &Keys, area: Rect, view: &View) {
    let mut spans = vec![Span::styled(
        format!(
            " {} {} ",
            view.drafts.len(),
            if view.drafts.len() == 1 {
                "mark"
            } else {
                "marks"
            }
        ),
        Style::default().fg(dialog::YELLOW),
    )];
    for (index, draft) in view.drafts.iter().enumerate() {
        spans.push(Span::styled(
            format!("  {} ", index + 1),
            Style::default().fg(dialog::YELLOW),
        ));
        spans.push(Span::styled(
            dialog::head(&dialog::one_line(&draft.note), 24),
            Style::default().fg(FG),
        ));
    }
    let hint = format!("  {} send", keys.label(Action::SendMarks));
    let room = usize::from(area.width).saturating_sub(dialog::width(&hint));
    let line = Line::from(spans);
    let line = if line.width() > room {
        Line::from(Span::styled(
            dialog::head(&line.to_string(), room),
            Style::default().fg(FG),
        ))
    } else {
        line
    };
    frame.render_widget(Paragraph::new(line), area);
    frame.render_widget(
        Paragraph::new(Span::styled(hint, Style::default().fg(MUTED))).right_aligned(),
        area,
    );
}

/// The note being written, at the bottom: where it marks, then the note.
pub(super) fn draw_composer(
    frame: &mut Frame,
    keys: &Keys,
    area: Rect,
    composer: &Composer,
    view: Option<&View>,
) {
    if area.height < 4 {
        return;
    }
    let number = composer.draft.map_or_else(
        || view.map_or(1, |view| view.drafts.len() + 1),
        |index| index + 1,
    );
    let room = usize::from(area.width.saturating_sub(4));
    let lines = plugin_page::wrap(&composer.text, room.max(8));
    let height = (lines.len() as u16 + 3).min(area.height).max(4);
    let rect = Rect {
        y: area.bottom() - height,
        height,
        ..area
    };
    crate::dialog::scrim(frame, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(dialog::BLANK)
        .title(Span::styled(
            format!(
                " Mark {number} · {} ",
                dialog::head(&composer.place, room.saturating_sub(10))
            ),
            Style::default().fg(dialog::YELLOW),
        ))
        .title_bottom(
            Line::from(Span::styled(
                format!(
                    " {} keep{} · {} cancel ",
                    keys.typing_label(Action::Confirm),
                    if composer.draft.is_some() {
                        " (empty deletes it)"
                    } else {
                        ""
                    },
                    keys.typing_label(Action::Cancel)
                ),
                Style::default().fg(MUTED),
            ))
            .right_aligned(),
        )
        .style(Style::default().bg(dialog::RAISED).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let mut shown: Vec<Line> = if composer.text.is_empty() {
        vec![Line::styled(
            " Note for the agent",
            Style::default().fg(MUTED),
        )]
    } else {
        lines
            .into_iter()
            .map(|line| Line::styled(format!(" {line}"), Style::default().fg(FG)))
            .collect()
    };
    if let Some(last) = shown.last_mut() {
        if composer.text.is_empty() {
            *last = Line::from(vec![
                Span::styled(" █", Style::default().fg(BLUE)),
                Span::styled("Note for the agent", Style::default().fg(MUTED)),
            ]);
        } else {
            last.spans
                .push(Span::styled("█", Style::default().fg(BLUE)));
        }
    }
    let skip = shown.len().saturating_sub(usize::from(inner.height));
    frame.render_widget(Paragraph::new(shown.split_off(skip)), inner);
}

/// The marks to send, numbered, and the owner's message with them.
fn draw_sending(frame: &mut Frame, keys: &Keys, sending: &Sending, view: &View, words: &str) {
    let screen = frame.area();
    let width = dialog::width_for(screen.width, 96);
    let room = usize::from(width.saturating_sub(8));
    let mut lines = Vec::new();
    for (index, draft) in view.drafts.iter().enumerate() {
        let selected = sending.selected == index;
        let marker = Span::styled(if selected { "▌" } else { " " }, Style::default().fg(BLUE));
        let place = Screen::place(view, &draft.node, draft.line, draft.end_line);
        let head = Line::from(vec![
            marker.clone(),
            Span::styled(
                format!(" {} ", index + 1),
                Style::default().fg(dialog::YELLOW),
            ),
            Span::styled(
                format!(" {}", dialog::head(&place, room)),
                Style::default().fg(MUTED),
            ),
        ]);
        let note = Line::from(vec![
            marker,
            Span::styled(
                format!("    {}", dialog::head(&dialog::one_line(&draft.note), room)),
                Style::default().fg(FG),
            ),
        ]);
        for line in [head, note] {
            lines.push(if selected {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            });
        }
    }
    lines.push(Line::default());
    let on_message = sending.selected >= view.drafts.len();
    let message = if sending.text.is_empty() && !on_message {
        Span::styled("Message (optional)", Style::default().fg(MUTED))
    } else {
        Span::styled(
            dialog::tail(&sending.text, room).to_owned(),
            Style::default().fg(FG),
        )
    };
    lines.push(Line::from(vec![
        Span::styled(
            if on_message { "▌" } else { " " },
            Style::default().fg(BLUE),
        ),
        Span::styled(" Message ", Style::default().fg(MUTED)),
        message,
        Span::styled(
            if on_message && sending.sending.is_none() {
                "█"
            } else {
                ""
            },
            Style::default().fg(BLUE),
        ),
    ]));
    let count = view.drafts.len();
    let title = format!("Send {count} {}", if count == 1 { "mark" } else { "marks" });
    let height = (lines.len() as u16 + 5).min(screen.height);
    let inner = dialog::modal(frame, &title, width, height);
    let [list_area, hints] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
    let at = (sending.selected.min(count) * 2) as u16;
    let scroll = at.saturating_sub(list_area.height.saturating_sub(3));
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list_area);
    let hint = if sending.sending.is_some() {
        Line::styled(words.to_owned(), Style::default().fg(MUTED))
    } else if on_message {
        dialog::hints(&[
            (keys.typing_label(Action::Confirm), "send"),
            (keys.label(Action::Up), "the marks"),
            (keys.typing_label(Action::Cancel), "close"),
        ])
    } else {
        dialog::hints(&[
            (keys.typing_label(Action::Confirm), "edit"),
            ("Delete".to_owned(), "delete"),
            ("Ctrl+s".to_owned(), "send"),
            (keys.typing_label(Action::Cancel), "close"),
        ])
    };
    frame.render_widget(Paragraph::new(hint), hints);
}

/// The message box at the bottom of `area`.
fn draw_prompt(frame: &mut Frame, keys: &Keys, area: Rect, prompt: &Prompt, words: &str) {
    if area.height < 3 {
        return;
    }
    let rect = Rect {
        y: area.bottom() - 3,
        height: 3,
        ..area
    };
    crate::dialog::scrim(frame, rect);
    let sending = prompt.sending.is_some();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(dialog::BLANK)
        .title(Span::styled(
            format!(
                " Message {} ",
                dialog::head(
                    &dialog::one_line(&prompt.title),
                    usize::from(rect.width.saturating_sub(14))
                )
            ),
            Style::default().fg(BLUE),
        ))
        .title_bottom(
            Line::from(Span::styled(
                if sending {
                    format!(" {words} ")
                } else {
                    format!(
                        " {} send · {} cancel ",
                        keys.typing_label(Action::Confirm),
                        keys.typing_label(Action::Cancel)
                    )
                },
                Style::default().fg(MUTED),
            ))
            .right_aligned(),
        )
        .style(Style::default().bg(dialog::RAISED).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let room = usize::from(inner.width.saturating_sub(2));
    let flat = dialog::one_line(&prompt.text);
    let shown = dialog::tail(&flat, room);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(shown.to_owned(), Style::default().fg(FG)),
            Span::styled(if sending { "" } else { "█" }, Style::default().fg(BLUE)),
        ])),
        inner,
    );
}

/// A card's actions menu in the dialogs' look: the agent's name over its
/// items, each with its configured key, those that cannot act dimmed; at a
/// right-click, else in the middle. Returns where its rows are.
pub(super) fn draw_menu(frame: &mut Frame, keys: &Keys, menu: &Menu, title: &str) -> Rect {
    let shortcuts: Vec<String> = menu
        .items
        .iter()
        .map(|(item, _, _)| match item {
            Item::Own(action) => keys.label(*action),
            Item::OpenProject(_) | Item::NewAgent(_) | Item::Plugin(..) | Item::Chat(_) => {
                String::new()
            }
        })
        .collect();
    let label_width = menu
        .items
        .iter()
        .map(|(_, label, _)| dialog::width(label))
        .max()
        .unwrap_or_default();
    let key_width = shortcuts
        .iter()
        .map(|key| dialog::width(key))
        .max()
        .unwrap_or_default();
    let screen = frame.area();
    let fitted = label_width + key_width + 7;
    let width = (fitted.max((dialog::width(title) + 6).min(48)) as u16).min(screen.width);
    let height = (menu.items.len() as u16 + 2).min(screen.height);
    let (x, y) = match menu.at {
        Some((column, row)) => (
            if column + width <= screen.right() {
                column
            } else {
                (column + 1).saturating_sub(width)
            },
            if row + height <= screen.bottom() {
                row
            } else {
                (row + 1).saturating_sub(height)
            },
        ),
        None => (
            screen.x + screen.width.saturating_sub(width) / 2,
            screen.y + screen.height.saturating_sub(height) / 2,
        ),
    };
    let rect = Rect::new(x, y, width, height).intersection(screen);
    crate::dialog::scrim(frame, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(dialog::BLANK)
        .title(Span::styled(
            format!(
                " {} ",
                dialog::head(
                    &dialog::one_line(title),
                    usize::from(width.saturating_sub(4))
                )
            ),
            Style::default().fg(BLUE),
        ))
        .style(Style::default().bg(dialog::RAISED).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let lines: Vec<Line> = menu
        .items
        .iter()
        .enumerate()
        .map(|(index, (item, label, enabled))| {
            let key = &shortcuts[index];
            let color = if !enabled {
                MUTED
            } else if matches!(item, Item::Own(Action::Stop | Action::Close)) {
                RED
            } else {
                FG
            };
            let gap = usize::from(inner.width)
                .saturating_sub(dialog::width(label) + dialog::width(key) + 2)
                .max(1);
            let active = index == menu.selected;
            let line = Line::from(vec![
                Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                Span::styled(label.clone(), Style::default().fg(color)),
                Span::raw(" ".repeat(gap)),
                Span::styled(key.clone(), Style::default().fg(BLUE)),
                Span::raw(" "),
            ]);
            if active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
    inner
}

/// A project's colour picker: the 12 colours, two rows of six in hue
/// order, the chosen one boxed and the project's colour now marked ●.
pub(super) fn draw_picker(frame: &mut Frame, keys: &Keys, picker: &Picker) {
    let screen = frame.area();
    let block: u16 = if screen.width >= 46 { 5 } else { 3 };
    let cell = block + 2;
    let grid = cell * u16::from(SWATCH_ROW);
    let title = format!(
        "Color of {}",
        dialog::head(&dialog::one_line(&picker.project), 40)
    );
    let width = (grid + 4)
        .max(dialog::width(&title) as u16 + 6)
        .min(screen.width);
    let height = 11.min(screen.height);
    let inner = dialog::modal_colored(
        frame,
        &title,
        width,
        height,
        plugin_page::project_color(picker.selected),
    );
    let (x0, y0) = (inner.x + inner.width.saturating_sub(grid) / 2, inner.y + 1);
    for color in 0..12u8 {
        let (row, column) = (color / SWATCH_ROW, color % SWATCH_ROW);
        let area = Rect::new(
            x0 + u16::from(column) * cell,
            y0 + u16::from(row) * 3,
            cell,
            3,
        )
        .intersection(inner);
        if area.is_empty() {
            continue;
        }
        if color == picker.selected {
            frame.render_widget(
                Block::default().style(Style::default().bg(dialog::SURFACE)),
                area,
            );
        }
        let shade = plugin_page::project_color(color);
        let buffer = frame.buffer_mut();
        for offset in 0..block {
            let place = Position::new(area.x + 1 + offset, area.y + 1);
            if !inner.contains(place) {
                continue;
            }
            let cell = &mut buffer[(place.x, place.y)];
            if color == picker.current && offset == block / 2 {
                cell.set_symbol("●").set_fg(dialog::BG).set_bg(shade);
            } else {
                cell.set_symbol("█").set_fg(shade);
            }
        }
    }
    if inner.height > 1 {
        let hints = Rect {
            y: inner.bottom() - 1,
            height: 1,
            ..inner
        };
        frame.render_widget(
            Paragraph::new(dialog::hints(&[
                ("←→↑↓".to_owned(), "choose"),
                (keys.label(Action::Confirm), "apply"),
                (keys.label(Action::Cancel), "cancel"),
            ])),
            hints,
        );
    }
}

/// The page's keys, from the configuration.
pub(super) fn draw_help(frame: &mut Frame, keys: &Keys, pages: &[(String, String)]) {
    let mut rows: Vec<(String, &str)> = vec![
        (
            [Action::Up, Action::Down, Action::Collapse, Action::Expand]
                .map(|action| keys.label(action))
                .join(" "),
            "Move along a lane's cards and between lanes, or to what lies that way; on a page without lanes, through its rows and a diff's lines",
        ),
        (
            keys.label(Action::Confirm),
            "Open the selected agent's pane, restore an ended one, or follow what is selected",
        ),
        (
            "1-9".to_owned(),
            "Answer the selected card's question, approval, or request for a secret",
        ),
        (keys.label(Action::Search), "Search the page; Esc clears it"),
        (
            keys.label(Action::ToggleBranch),
            "Open or close the selected manager's team beneath its card, or a folded section",
        ),
        (
            keys.label(Action::OpenChat),
            "Open the chat the selected row names, such as an app in use's agent",
        ),
        (
            keys.label(Action::NextProject),
            "The next of the plugins' pages",
        ),
        (
            keys.label(Action::Stop),
            "Stop the selected agent; its conversation stays restorable",
        ),
        (
            keys.label(Action::Close),
            "Close its terminal; delete an ended conversation",
        ),
        (keys.label(Action::Rename), "Rename the selected agent"),
        (keys.label(Action::Schedule), "Schedule it"),
        (keys.label(Action::Mute), "Mute or unmute it"),
        (
            [Action::Collapse, Action::Expand]
                .map(|action| keys.label(action))
                .join(" "),
            "On a diff's file: fold it, open it",
        ),
    ];
    for (title, actions) in keys.sections() {
        if title == "Overview" {
            rows.extend(actions);
        }
    }
    rows.extend([
        (keys.label(Action::Help), "Keys / return"),
        (keys.label(Action::Cancel), "Leave the overview"),
    ]);
    let mut rows: Vec<(String, String)> = rows
        .into_iter()
        .map(|(key, description)| (key, description.to_owned()))
        .collect();
    // The plugins' pages by their letters.
    rows.extend(pages.iter().cloned());
    dialog::keys_overlay(
        frame,
        "Overview keys",
        &rows,
        "Mouse: click selects and opens, a second click opens a card; right-click a card for its actions; the wheel moves the selection.",
    );
}
