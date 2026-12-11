//! A settings page's controls ([settings](docs/dev/plugin-ui.md#settings),
//! docs/dev/plugin-ui-providers.md): a `toggle_row`, a switch or a plain row
//! with its actions, and the `ask` a button, switch, or action asks first.
use super::{Act, Look, On, View, document::Row, on, render, text, tone};
use crate::dialog::{self, BLUE, FG, GREEN, MUTED, RED, YELLOW};
use ratatui::{prelude::*, widgets::Paragraph};
use serde_json::{Value, json};

/// An `ask`: a question before acting, and the choices that answer it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub title: String,
    pub text: String,
    pub note: String,
    pub cancel: String,
    pub choices: Vec<Choice>,
    /// Its fields, typed into or switched before a choice; sent as `context.fields`.
    pub fields: Vec<Field>,
    /// A field of a kind the chooser does not know: no choice is offered, so
    /// none sends what it could not show.
    pub unknown: bool,
}

/// One of an ask's fields: a line of text and what was typed into it, text
/// over lines written in the owner's editor (`kind: "multiline"`), or a
/// switch (`kind: "toggle"`), its value "true" or "false".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    pub id: String,
    pub label: String,
    pub placeholder: String,
    pub value: String,
    pub toggle: bool,
    pub multiline: bool,
}

/// The most lines of a multiline field the dialog shows.
const SHOWN_LINES: usize = 6;

impl Field {
    /// A switch's state.
    pub(crate) fn on(&self) -> bool {
        self.toggle && self.value == "true"
    }

    /// Flips a switch; a text field stays as it is.
    pub(crate) fn flip(&mut self) {
        if self.toggle {
            self.value = (!self.on()).to_string();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub label: String,
    pub destructive: bool,
    /// What picking it calls: the node's action with this choice, the
    /// node's action alone (a switch's turning off), or nothing.
    pub call: Option<Option<usize>>,
}

impl Ask {
    /// An `ask` as published, titled `title` when it names none.
    pub(crate) fn of(value: &Value, title: &str) -> Option<Self> {
        let choices = value["choices"].as_array()?;
        let unknown = value["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|field| match &field["kind"] {
                Value::Null => false,
                Value::String(kind) => kind != "toggle" && kind != "multiline",
                _ => true,
            });
        Some(Self {
            unknown,
            title: match text(&value["title"]) {
                "" => title.to_owned(),
                own => own.to_owned(),
            },
            text: text(&value["text"]).to_owned(),
            note: text(&value["note"]).to_owned(),
            cancel: match text(&value["cancel"]) {
                "" => "Cancel".to_owned(),
                cancel => cancel.to_owned(),
            },
            choices: choices
                .iter()
                .take(if unknown { 0 } else { usize::MAX })
                .enumerate()
                .map(|(index, choice)| Choice {
                    label: text(&choice["label"]).to_owned(),
                    destructive: choice["style"] == "destructive",
                    call: on(&choice["on"])
                        .filter(|on| *on == On::Action)
                        .map(|_| Some(index)),
                })
                .collect(),
            fields: value["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|field| !unknown && !text(&field["id"]).is_empty())
                .take(8)
                .map(|field| {
                    let toggle = field["kind"] == "toggle";
                    let multiline = field["kind"] == "multiline";
                    Field {
                        id: text(&field["id"]).to_owned(),
                        label: text(&field["label"]).to_owned(),
                        placeholder: text(&field["placeholder"]).to_owned(),
                        value: if toggle {
                            (field["value"] == true).to_string()
                        } else {
                            text(&field["value"]).to_owned()
                        },
                        toggle,
                        multiline,
                    }
                })
                .collect(),
        })
    }

    /// `context` for the call: the fields as typed, by id; none without fields.
    pub(crate) fn context(&self) -> Option<Value> {
        (!self.fields.is_empty()).then(|| {
            json!({"fields": self
                .fields
                .iter()
                .map(|field| (field.id.clone(), Value::String(field.value.clone())))
                .collect::<serde_json::Map<_, _>>()})
        })
    }

    /// A switch's `confirm_off`: "Turn off TITLE?", Cancel, Turn off.
    fn turning_off(title: &str, sentence: &str) -> Self {
        Self {
            title: format!("Turn off {title}?"),
            text: sentence.to_owned(),
            note: String::new(),
            cancel: "Cancel".into(),
            choices: vec![Choice {
                label: "Turn off".into(),
                destructive: true,
                call: Some(None),
            }],
            fields: Vec::new(),
            unknown: false,
        }
    }
}

/// A switch's look: on, off, or still applying.
fn switch(node: &Value, busy: bool) -> Span<'static> {
    let locked = node["locked"] == true;
    match (busy || node["busy"] == true, node["value"] == true) {
        (true, _) => Span::styled("… ", Style::default().fg(YELLOW)),
        (false, true) => Span::styled(
            "● On ",
            Style::default()
                .fg(if locked { MUTED } else { GREEN })
                .bold(),
        ),
        (false, false) => Span::styled("○ Off", Style::default().fg(MUTED)),
    }
}

fn actions(node: &Value) -> impl Iterator<Item = &Value> {
    node["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|action| on(&action["on"]).is_some())
}

/// Whether a switch takes a flip here.
fn switched(node: &Value) -> bool {
    on(&node["on"]).is_some()
}

impl View {
    /// Whether the focus stops on it: a switch, or a row with actions.
    pub(super) fn toggle_focusable(node: &Value) -> bool {
        switched(node) || actions(node).next().is_some()
    }

    /// Its first line: the title, then at the right its status and spans,
    /// its actions, and its switch.
    fn toggle_line(&self, key: &str, node: &Value, width: u16, look: &Look) -> Line<'static> {
        let mut right: Vec<Span<'static>> = Vec::new();
        let status = text(&node["status"]);
        if !status.is_empty() {
            let color = tone(&node["tone"]).unwrap_or(MUTED);
            right.push(Span::styled(
                format!("{} ", dialog::one_line(status)),
                Style::default().fg(color),
            ));
        }
        // Where its value comes from, after its status (plugin-ui-settings.md).
        let source = serde_json::from_value(node["source"].clone()).ok();
        let source = match source {
            Some(vendetta_app_wire::SettingSource::Coordinator) => "From coordinator",
            Some(vendetta_app_wire::SettingSource::Here) => "Set here",
            Some(vendetta_app_wire::SettingSource::Default) | None => "",
        };
        if !source.is_empty() {
            right.push(Span::styled(
                format!("{source} "),
                Style::default().fg(MUTED),
            ));
        }
        // Its inline parts, such as when a grant ends, muted as a status is.
        for part in self.spans(node, look) {
            let style = if node["spans"].is_array() && part.style.fg == Some(FG) {
                part.style.fg(MUTED)
            } else {
                part.style
            };
            right.push(Span::styled(format!("{} ", part.content), style));
        }
        for action in actions(node) {
            right.push(Span::styled(
                format!("[{}] ", dialog::one_line(text(&action["label"]))),
                Style::default().fg(BLUE),
            ));
        }
        if switched(node) {
            right.push(switch(node, self.busy.contains(key)));
        }
        let used: usize = right.iter().map(Span::width).sum();
        let room = usize::from(width).saturating_sub(used + 3);
        let title = dialog::head(&dialog::one_line(text(&node["title"])), room);
        let gap = usize::from(width).saturating_sub(1 + dialog::width(&title) + used + 1);
        let mut spans = vec![
            Span::raw(" "),
            // The tone is its status's alone.
            Span::styled(title, Style::default().fg(FG)),
            Span::raw(" ".repeat(gap.max(1))),
        ];
        spans.extend(right);
        Line::from(spans)
    }

    /// A `toggle_row` in a document: its line, focusable when it acts, and
    /// its detail under it.
    pub(super) fn toggle_rows(
        &self,
        key: &str,
        node: &Value,
        width: u16,
        look: &Look,
        out: &mut Vec<Row>,
    ) {
        let line = self.toggle_line(key, node, width, look);
        out.push(if Self::toggle_focusable(node) {
            super::document::focusable(line, key, None, width)
        } else {
            Row {
                line,
                ..Row::default()
            }
        });
        let detail = text(&node["detail"]);
        if !detail.is_empty() {
            for words in super::wrap(detail, usize::from(width).saturating_sub(3)) {
                out.push(Row {
                    line: Line::styled(format!("   {words}"), Style::default().fg(MUTED)),
                    ..Row::default()
                });
            }
        }
    }

    /// A `toggle_row` on a page with lanes: its line and a line of detail.
    pub(super) fn draw_toggle(
        &self,
        buf: &mut Buffer,
        area: Rect,
        key: &str,
        node: &Value,
        look: &Look,
    ) {
        let line = self.toggle_line(key, node, area.width, look);
        let first = Rect { height: 1, ..area };
        render(buf, Paragraph::new(line), first);
        let detail = text(&node["detail"]);
        if !detail.is_empty() && area.height > 1 {
            render(
                buf,
                Paragraph::new(Line::styled(
                    format!("   {}", dialog::one_line(detail)),
                    Style::default().fg(MUTED),
                )),
                Rect {
                    y: area.y + 1,
                    height: 1,
                    ..area
                },
            );
        }
        if Self::toggle_focusable(node) {
            self.drawn.borrow_mut().push((key.to_owned(), first));
        }
    }

    pub(super) fn toggle_height(node: &Value) -> u16 {
        1 + u16::from(!text(&node["detail"]).is_empty())
    }

    /// What Enter does on a `toggle_row`: flip its switch, asking first as
    /// it says; a plain row's one action, or its actions to pick from.
    pub(super) fn toggle_act(&self, key: &str, node: &Value) -> Option<Act> {
        let title = text(&node["title"]);
        if let Some(flip) = on(&node["on"]) {
            if node["locked"] == true {
                let why = match text(&node["status"]) {
                    "" => "it is set elsewhere".to_owned(),
                    status => status.to_owned(),
                };
                return Some(Act::Say(format!("{title} can't change here: {why}.")));
            }
            if self.busy.contains(key) || node["busy"] == true {
                return Some(Act::Say(format!("{title} is still changing.")));
            }
            if let Some(ask) = Ask::of(&node["ask"], title) {
                return Some(Act::Ask(key.to_owned(), None, ask));
            }
            let sentence = text(&node["confirm_off"]);
            if node["value"] == true && !sentence.is_empty() {
                return Some(Act::Ask(
                    key.to_owned(),
                    None,
                    Ask::turning_off(title, sentence),
                ));
            }
            return Some(Act::Follow(flip, key.to_owned(), None));
        }
        match actions(node).count() {
            0 => None,
            1 => self.action_act(key, 0),
            _ => Some(Act::Menu),
        }
    }

    /// What one of a node's `actions` does: ask first when it says, else
    /// follow it.
    pub(crate) fn action_act(&self, key: &str, index: usize) -> Option<Act> {
        let node = self.page.nodes.get(key)?;
        let action = node["actions"].get(index)?;
        let follow = on(&action["on"])?;
        let title = match text(&node["title"]) {
            "" => text(&action["label"]),
            title => title,
        };
        match Ask::of(&action["ask"], title) {
            Some(ask) => Some(Act::Ask(key.to_owned(), Some(index), ask)),
            None => Some(Act::Follow(follow, key.to_owned(), Some(index))),
        }
    }

    /// What Enter does on a button that asks first.
    pub(super) fn button_ask(key: &str, node: &Value) -> Option<Act> {
        let ask = Ask::of(&node["ask"], text(&node["label"]))?;
        Some(Act::Ask(key.to_owned(), None, ask))
    }
}

/// The `ui_call` a choice makes on `node` of `page`, with its action item.
/// A `ui_call`'s params, with the `context` an ask's fields give.
pub(crate) fn call_params(
    plugin: &str,
    page: Option<&str>,
    node: &str,
    item: Option<usize>,
    choice: Option<usize>,
    context: Option<Value>,
) -> Value {
    let mut params = json!({"plugin": plugin, "node": node});
    if let Some(context) = context {
        params["context"] = context;
    }
    if let Some(page) = page {
        params["page"] = json!(page);
    }
    if let Some(item) = item {
        params["item"] = json!(item);
    }
    if let Some(choice) = choice {
        params["choice"] = json!(choice);
    }
    params
}

/// The ask's text and its choices by number, as a modal.
pub(crate) fn draw_ask(
    frame: &mut Frame,
    keys: &crate::keys::Keys,
    ask: &Ask,
    selected: Option<usize>,
    typing: Option<usize>,
) {
    use crate::keys::Action;
    let screen = frame.area();
    let width = dialog::width_for(screen.width, 64);
    let inner_width = usize::from(width.saturating_sub(4));
    let mut lines: Vec<Line> = super::wrap(&ask.text, inner_width)
        .into_iter()
        .filter(|line| !line.is_empty() || !ask.text.is_empty())
        .map(|line| Line::styled(line, Style::default().fg(FG)))
        .collect();
    let update = "Update the chooser to answer this.";
    for note in [ask.note.as_str(), if ask.unknown { update } else { "" }] {
        lines.extend(
            super::wrap(note, inner_width)
                .into_iter()
                .filter(|_| !note.is_empty())
                .map(|line| Line::styled(line, Style::default().fg(MUTED))),
        );
    }
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    // Each field: its label, then its box with what was typed, the cursor in
    // the one being typed into; a switch, its label after its state on one line.
    for (index, field) in ask.fields.iter().enumerate() {
        let active = typing == Some(index);
        if field.toggle {
            let state = if field.on() {
                Span::styled("● On ", Style::default().fg(GREEN).bold())
            } else {
                Span::styled("○ Off", Style::default().fg(MUTED))
            };
            let line = Line::from(vec![
                Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                state,
                Span::raw(" "),
                Span::styled(
                    field.label.clone(),
                    Style::default().fg(if active { FG } else { MUTED }).bold(),
                ),
            ]);
            lines.push(if active {
                line.style(Style::default().bg(dialog::SURFACE))
            } else {
                line
            });
            lines.push(Line::default());
            continue;
        }
        lines.push(Line::styled(
            field.label.clone(),
            Style::default().fg(if active { FG } else { MUTED }).bold(),
        ));
        if field.multiline {
            lines.extend(multiline_lines(field, active, inner_width));
            lines.push(Line::default());
            continue;
        }
        let shown = if field.value.is_empty() && !active {
            Span::styled(field.placeholder.clone(), Style::default().fg(MUTED))
        } else {
            Span::styled(field.value.clone(), Style::default().fg(FG))
        };
        let mut spans = vec![
            Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
            shown,
        ];
        if active {
            spans.push(Span::styled("█", Style::default().fg(BLUE)));
        }
        let line = Line::from(spans);
        lines.push(if active {
            line.style(Style::default().bg(dialog::SURFACE))
        } else {
            line
        });
        lines.push(Line::default());
    }
    for (index, choice) in ask.choices.iter().enumerate() {
        let active = typing.is_none() && selected == Some(index);
        let line = Line::from(vec![
            Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(format!("{} ", index + 1), Style::default().fg(BLUE).bold()),
            Span::styled(
                choice.label.clone(),
                Style::default().fg(if choice.destructive { RED } else { FG }),
            ),
        ]);
        lines.push(if active {
            line.style(Style::default().bg(dialog::SURFACE))
        } else {
            line
        });
    }
    let height = (lines.len() as u16 + 4).min(screen.height);
    let inner = dialog::modal(frame, &ask.title, width, height);
    let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(lines), areas[0]);
    let cancel = ask.cancel.to_lowercase();
    let mut hints = Vec::new();
    // On a switch, Space flips it; on a multiline field, Enter opens the editor and Tab moves on.
    let field = typing.and_then(|at| ask.fields.get(at));
    if field.is_some_and(|f| f.toggle) {
        hints.push(("Space".to_owned(), "flip"));
    }
    if field.is_some_and(|f| f.multiline) {
        hints.push((keys.label(Action::Confirm), "edit"));
        hints.push(("Tab".to_owned(), "next"));
    } else {
        hints.push((
            keys.label(Action::Confirm),
            if typing.is_some() { "next" } else { "choose" },
        ));
    }
    hints.push((keys.label(Action::Cancel), cancel.as_str()));
    frame.render_widget(Paragraph::new(dialog::hints(&hints)), areas[1]);
}

/// A multiline field in the dialog: its first lines in a box, the rest
/// counted, or its placeholder while empty.
fn multiline_lines(field: &Field, active: bool, width: usize) -> Vec<Line<'static>> {
    let bar = || Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE));
    let style = |line: Line<'static>| -> Line<'static> {
        if active {
            line.style(Style::default().bg(dialog::SURFACE))
        } else {
            line
        }
    };
    if field.value.is_empty() {
        let words = match field.placeholder.as_str() {
            "" => "Empty",
            placeholder => placeholder,
        };
        return vec![style(Line::from(vec![
            bar(),
            Span::styled(
                dialog::one_line(words).into_owned(),
                Style::default().fg(MUTED),
            ),
        ]))];
    }
    let all: Vec<&str> = field.value.lines().collect();
    let mut out: Vec<Line<'static>> = all
        .iter()
        .take(SHOWN_LINES)
        .map(|line| {
            let line = dialog::head(&dialog::one_line(line), width.saturating_sub(1));
            style(Line::from(vec![
                bar(),
                Span::styled(line, Style::default().fg(FG)),
            ]))
        })
        .collect();
    if all.len() > SHOWN_LINES {
        let more = all.len() - SHOWN_LINES;
        out.push(style(Line::from(vec![
            bar(),
            Span::styled(
                format!("… {more} more line{}", if more == 1 { "" } else { "s" }),
                Style::default().fg(MUTED),
            ),
        ])));
    }
    out
}
