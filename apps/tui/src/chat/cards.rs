//! Questions, approvals, answers, and button rows as the apps show them,
//! drawn as lines with a bar on their left. Which buttons show, to whom,
//! and how a card is worded come from the kit (`question`, `approval`);
//! a card with buttons also gives what pressing each sends (`CardHit`),
//! numbered as drawn so a digit picks one.
use super::markdown::{dim, inline, paragraph, wrap};
use crate::approvals;
use crate::dialog::{GREEN, MAUVE, PEACH, RED, YELLOW};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::HashSet;
use std::ops::Range;
use vendetta_app_wire::{Answered, ButtonRole, Question};
use vendetta_kit::approval::{self, AlwaysWords, ApprovalCard};
use vendetta_kit::models::Message;
use vendetta_kit::question;
use vendetta_kit::rows::QuestionThread;

/// A card's buttons: what each press sends, in the order drawn, for the
/// message it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardHit {
    pub message: String,
    pub topic: Option<String>,
    /// The question its choices answer: another one makes it another card.
    pub asks: String,
    pub choices: Vec<Choice>,
    /// Always allow on an open approval card, reached by its own key.
    pub always: Option<AlwaysChoice>,
    /// The transcript's lines it is drawn on, its message's words included.
    pub lines: Range<usize>,
}

impl CardHit {
    /// It asks what `other` did, wherever each is drawn.
    pub(crate) fn same(&self, other: &CardHit) -> bool {
        self.message == other.message
            && self.topic == other.topic
            && self.asks == other.asks
            && self.choices == other.choices
            && self.always == other.always
    }
}

/// Always allow on an approval card: its full call and the rules pressing it saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AlwaysChoice {
    pub call: ApprovalCard,
    pub always: AlwaysWords,
}

/// Optional words asked before sending a plan's Reject or an approval's Deny.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WordsPrompt {
    pub title: String,
    pub prompt: String,
    pub action: String,
}

/// One button: the `press` data and role it sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub label: String,
    pub data: String,
    pub role: Option<String>,
    /// A multi-select option: a press ticks it here, as the router answers
    /// a toggle only with a toast.
    pub toggles: bool,
    /// What is asked before it is sent.
    pub first: Option<First>,
    /// Optional words asked before sending (a plan's Reject, or Deny with `deny_words`).
    pub words: Option<WordsPrompt>,
}

/// What pressing an approval's Allow asks first, over all of the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct First {
    pub call: ApprovalCard,
    /// Always, as its card doesn't show all of it; else only while the screen doesn't.
    pub always: bool,
}

fn role_name(role: Option<ButtonRole>) -> Option<String> {
    role.map(|role| {
        match role {
            ButtonRole::Destructive => "destructive",
            ButtonRole::Cancel => "cancel",
            ButtonRole::Reply => "reply",
        }
        .to_owned()
    })
}

/// Lines inside a card's bar: `width` is the card's whole width.
struct Card {
    bar: Style,
    width: usize,
    /// Its buttons show the key each takes; without, a key presses none of them now.
    keys: bool,
    lines: Vec<Line<'static>>,
}

impl Card {
    fn new(color: Color, width: usize) -> Card {
        Card {
            bar: Style::default().fg(color),
            width,
            keys: true,
            lines: Vec::new(),
        }
    }

    fn with_keys(self, keys: bool) -> Card {
        Card { keys, ..self }
    }

    /// What stands before a button that `key` presses.
    fn key(&self, key: impl std::fmt::Display) -> Option<Span<'static>> {
        self.keys.then(|| Span::styled(format!("{key} "), dim()))
    }

    fn inner(&self) -> usize {
        self.width.saturating_sub(2).max(4)
    }

    fn push(&mut self, line: Line<'static>) {
        let mut spans = vec![Span::styled("┃ ", self.bar)];
        spans.extend(line.spans);
        self.lines.push(Line::from(spans));
    }

    fn extend(&mut self, lines: impl IntoIterator<Item = Line<'static>>) {
        for line in lines {
            self.push(line);
        }
    }

    fn text(&mut self, text: &str, style: Style) {
        let lines = paragraph(text, style, self.inner(), &[], &[]);
        self.extend(lines);
    }

    fn note(&mut self, note: Option<&str>) {
        if let Some(note) = note {
            let lines = wrap(
                &[Span::styled(format!("ⓘ {note}"), dim())],
                self.inner(),
                Vec::new(),
                vec![Span::raw("  ")],
            );
            self.extend(lines);
        }
    }

    /// Buttons on one line each wrapped: `3 Submit`, the number a digit presses.
    /// `extra` stands after them as the quieter one, with its own key.
    fn buttons(
        &mut self,
        numbered: &[(usize, String, bool, Option<ButtonRole>)],
        extra: Option<(&str, &str)>,
    ) {
        let mut spans = Vec::new();
        for (index, (number, label, primary, role)) in numbered.iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw("   "));
            }
            spans.extend(self.key(number));
            let mut style = Style::default().add_modifier(Modifier::BOLD);
            if *primary {
                style = style.fg(GREEN);
            } else if *role == Some(ButtonRole::Destructive) {
                style = style.fg(RED);
            } else if *role == Some(ButtonRole::Cancel) {
                style = dim();
            }
            spans.push(Span::styled(format!("[{label}]"), style));
        }
        if let Some((key, label)) = extra {
            if !spans.is_empty() {
                spans.push(Span::raw("   "));
            }
            spans.extend(self.key(key));
            spans.push(Span::styled(format!("[{label}]"), dim()));
        }
        let lines = wrap(&spans, self.inner(), Vec::new(), Vec::new());
        self.extend(lines);
    }
}

/// A live question menu: its header and step, prompt, options, extras, and
/// actions; the buttons only when `buttons` (`question::shows_buttons`).
/// `toggled` holds the multi-select options pressed here since the card
/// last changed: each flips its tick, as the apps keep it. `keys`: a digit answers it now.
pub(crate) fn question_card(
    message: &Message,
    page: &Question,
    toggled: &HashSet<String>,
    buttons: bool,
    keys: bool,
    width: usize,
) -> (Vec<Line<'static>>, Option<CardHit>) {
    let mut card = Card::new(YELLOW, width).with_keys(keys);
    let (label, step) = question::heading(page);
    let mut head = vec![Span::styled(
        format!("● {label}"),
        Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
    )];
    if let Some(step) = step {
        head.push(Span::styled(format!(" · {step}"), dim()));
    }
    card.push(Line::from(head));
    if !page.prompt.is_empty() {
        card.text(&page.prompt, Style::default());
    }
    if page.multi {
        card.text(question::MULTI_HINT, dim());
    }
    let mut choices = Vec::new();
    for option in &page.options {
        choices.push(Choice {
            label: option.label.clone(),
            data: option.data.clone(),
            role: None,
            toggles: page.multi,
            first: None,
            words: None,
        });
        let number = if buttons {
            choices.len()
        } else {
            option.number as usize
        };
        let ticked = option.selected != (page.multi && toggled.contains(&option.data));
        let mark = match (page.multi, ticked) {
            (true, true) => "[x]",
            (true, false) => "[ ]",
            (false, true) => "(•)",
            (false, false) => "( )",
        };
        let number = if keys {
            number.to_string()
        } else {
            String::new()
        };
        let lead = format!("{number:>2} {mark} ");
        let hang = " ".repeat(lead.chars().count());
        let mut spans = vec![Span::styled(lead, dim())];
        spans.extend(inline(&option.label, Style::default()));
        if option.recommended {
            spans.push(Span::styled(" · Recommended", Style::default().fg(GREEN)));
        }
        let lines = wrap(
            &spans,
            card.inner(),
            Vec::new(),
            vec![Span::raw(hang.clone())],
        );
        card.extend(lines);
        if let Some(detail) = &option.detail {
            let lines = paragraph(
                detail,
                dim(),
                card.inner(),
                &[Span::raw(hang.clone())],
                &[Span::raw(hang.clone())],
            );
            card.extend(lines);
        }
    }
    for extra in &page.extras {
        card.text(extra, dim());
    }
    if buttons && !page.actions.is_empty() {
        let numbered: Vec<_> = page
            .actions
            .iter()
            .map(|action| {
                choices.push(Choice {
                    label: action.text.clone(),
                    data: action.data.clone(),
                    role: role_name(action.role),
                    toggles: false,
                    first: None,
                    words: None,
                });
                (
                    choices.len(),
                    action.text.clone(),
                    question::is_primary(&action.text),
                    action.role,
                )
            })
            .collect();
        card.buttons(&numbered, None);
    }
    card.note(approval::answerable_note(page.answerable.as_ref()).as_deref());
    let hit = (buttons && !choices.is_empty()).then(|| CardHit {
        message: message.id.clone(),
        topic: message.topic.clone(),
        asks: page.prompt.clone(),
        choices,
        always: None,
        lines: 0..0,
    });
    (card.lines, hit)
}

/// A permission dialog: open, its tool, what it is for, its command, edit and
/// other arguments folded unless `opened`, why it asks, and its buttons when `buttons`
/// (`question::shows_buttons`); settled, one line saying how it ended, its body too once `opened`.
/// One that doesn't show all of its call is allowed only after it was read: its Allow ends in `…`.
/// `keys`: a digit and `always_key` answer it now.
pub(crate) fn approval_card(
    message: &Message,
    opened: bool,
    buttons: bool,
    keys: bool,
    always_key: Option<&str>,
    width: usize,
) -> (Vec<Line<'static>>, Option<CardHit>) {
    let Some(dialog) = &message.approval else {
        return (Vec::new(), None);
    };
    let shown = approval::card(dialog, message.always.as_ref(), message.deny_words);
    let mut card = Card::new(PEACH, width).with_keys(keys);
    if shown.open {
        card.push(Line::from(vec![
            Span::styled(
                format!("⏺ {}", shown.tool),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(" · Needs approval", Style::default().fg(PEACH)),
        ]));
    } else {
        let (glyph, color) = match shown.outcome.as_deref() {
            Some(outcome) if outcome.starts_with("Allowed") || outcome == "Approved" => {
                ("✓", GREEN)
            }
            Some("Denied" | "Rejected") => ("✗", RED),
            _ => ("⊘", crate::dialog::MUTED),
        };
        let mut summary = shown.tool.clone();
        if !opened {
            for part in [Some(&shown.title), shown.agent.as_ref()] {
                part.iter()
                    .for_each(|part| summary += &format!(" · {part}"));
            }
        }
        let arrow = if opened { "▾" } else { "▸" };
        let spans = vec![
            Span::styled(format!("{glyph} "), Style::default().fg(color)),
            Span::styled(
                shown.outcome.clone().unwrap_or_default(),
                Style::default().fg(color),
            ),
            Span::styled(format!(" · {summary} {arrow}"), dim()),
        ];
        let lines = wrap(&spans, card.inner(), Vec::new(), vec![Span::raw("  ")]);
        card.extend(lines);
    }
    if shown.open || opened {
        card.extend(approvals::rows(&shown, opened, card.inner()));
        card.note(shown.partial.as_ref().map(|partial| partial.note.as_str()));
    }
    let mut choices = Vec::new();
    let mut always_choice = None;
    if shown.open && buttons {
        let always_first = shown.partial.is_some() || (shown.folds() && !opened);
        let pressed: Vec<_> = message.buttons.iter().flatten().collect();
        let primary = pressed
            .iter()
            .position(|b| b.role != Some(ButtonRole::Cancel));
        let numbered: Vec<_> = pressed
            .iter()
            .enumerate()
            .map(|(index, button)| {
                let is_cancel = button.role == Some(ButtonRole::Cancel)
                    || button.text.to_lowercase().contains("deny");
                let first = (!is_cancel).then(|| First {
                    call: shown.clone(),
                    always: always_first,
                });
                let words = (shown.deny_words && is_cancel).then(|| {
                    if shown.plan.is_some() {
                        WordsPrompt {
                            title: "Reject the plan".into(),
                            prompt: "What should change? Optional.".into(),
                            action: button.text.clone(),
                        }
                    } else {
                        WordsPrompt {
                            title: button.text.clone(),
                            prompt: "Why? Optional.".into(),
                            action: button.text.clone(),
                        }
                    }
                });
                let more = if first.is_some() && always_first {
                    "…"
                } else {
                    ""
                };
                let label = format!("{}{more}", button.text);
                choices.push(Choice {
                    label: label.clone(),
                    data: button.data.clone(),
                    role: role_name(button.role),
                    toggles: false,
                    first,
                    words,
                });
                let primary =
                    Some(index) == primary && button.role != Some(ButtonRole::Destructive);
                (choices.len(), label, primary, button.role)
            })
            .collect();
        let extra = shown.always.as_ref().and_then(|always| {
            let key = always_key?;
            always_choice = Some(AlwaysChoice {
                call: shown.clone(),
                always: always.clone(),
            });
            Some((key, format!("{}…", always.label)))
        });
        card.buttons(
            &numbered,
            extra.as_ref().map(|(key, label)| (*key, label.as_str())),
        );
    }
    card.note(shown.note.as_deref());
    let hit = (!choices.is_empty() || always_choice.is_some()).then(|| CardHit {
        message: message.id.clone(),
        topic: message.topic.clone(),
        asks: message.text.clone(),
        choices,
        always: always_choice,
        lines: 0..0,
    });
    (card.lines, hit)
}

/// A question that takes no more answers, as one quiet line, opened to each
/// question as last asked.
pub(crate) fn resolved_question(
    thread: &QuestionThread,
    opened: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let mut card = Card::new(crate::dialog::MUTED, width);
    let count = thread.asked().len();
    let mut spans = vec![
        Span::styled(format!("◇ Question · {} ", thread.ending.name()), dim()),
        Span::raw(thread.titles().join(" · ")),
    ];
    if count > 1 {
        spans.push(Span::styled(format!(" · {count} questions"), dim()));
    }
    spans.push(Span::styled(if opened { " ▾" } else { " ▸" }, dim()));
    let lines = wrap(&spans, card.inner(), Vec::new(), vec![Span::raw("  ")]);
    card.extend(lines);
    let last = thread.menus().filter_map(|m| m.question.as_ref()).last();
    card.note(approval::answerable_note(last.and_then(|q| q.answerable.as_ref())).as_deref());
    if opened {
        asked(&mut card, thread, true);
    }
    card.lines
}

/// Each question as last asked, read-only, with the owner's replies.
fn asked(card: &mut Card, thread: &QuestionThread, replies: bool) {
    for shown in thread.asked() {
        let page = shown.question;
        let step = if page.review {
            Some("Review".to_owned())
        } else {
            question::heading(page).1
        };
        if let Some(step) = step {
            card.text(&step, dim());
        }
        card.text(&page.prompt, Style::default());
        for option in &page.options {
            let mut spans = vec![Span::styled(format!("{:>2} ", option.number), dim())];
            spans.extend(inline(&option.label, Style::default()));
            if option.recommended {
                spans.push(Span::styled(" · recommended", dim()));
            }
            let lines = wrap(&spans, card.inner(), Vec::new(), vec![Span::raw("   ")]);
            card.extend(lines);
            if let Some(detail) = &option.detail {
                let lead = [Span::raw("   ")];
                let lines = paragraph(detail, dim(), card.inner(), &lead, &lead);
                card.extend(lines);
            }
        }
        for extra in &page.extras {
            card.text(extra, dim());
        }
        if replies {
            for reply in &shown.replies {
                card.text(&format!("↳ {}", reply.text), Style::default().fg(MAUVE));
            }
        }
    }
}

/// The answer the agent took: each question with what was picked or typed;
/// cancelled, what it asked on one line. With its menus, it opens to them.
pub(crate) fn answered_card(
    answered: &Answered,
    thread: Option<&QuestionThread>,
    opened: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let mut card = Card::new(
        if answered.cancelled {
            crate::dialog::MUTED
        } else {
            GREEN
        },
        width,
    );
    if answered.cancelled {
        let asked: Vec<&str> = answered
            .items
            .iter()
            .map(|item| item.header.as_deref().unwrap_or(&item.question))
            .collect();
        let mut spans = vec![Span::styled("⊘ Question cancelled", dim())];
        if !asked.is_empty() {
            spans.push(Span::raw(format!("  {}", asked.join(" · "))));
        }
        let lines = wrap(&spans, card.inner(), Vec::new(), vec![Span::raw("  ")]);
        card.extend(lines);
    } else {
        card.push(Line::styled(
            "✓ Answered",
            Style::default().fg(GREEN).add_modifier(Modifier::BOLD),
        ));
        for item in &answered.items {
            if let Some(header) = &item.header {
                card.text(header, dim());
            }
            card.text(&item.question, Style::default());
            for choice in &item.choices {
                card.text(
                    &format!("→ {choice}"),
                    Style::default().add_modifier(Modifier::BOLD),
                );
            }
            if let Some(custom) = &item.custom {
                card.text(
                    &format!("→ “{custom}”"),
                    super::markdown::emphasis(Style::default()),
                );
            }
            if item.choices.is_empty() && item.custom.is_none() {
                card.text("Nothing picked", dim());
            }
            if let Some(note) = &item.note {
                card.text(&format!("Note: {note}"), dim());
            }
        }
    }
    if let Some(thread) = thread.filter(|t| t.menus().next().is_some()) {
        card.text(
            if opened {
                "▾ Hide what was asked"
            } else {
                "▸ Show what was asked"
            },
            dim(),
        );
        if opened {
            asked(&mut card, thread, false);
        }
    }
    card.lines
}

/// A plain row of buttons, as a confirmation's. `keys`: a digit answers it now.
pub(crate) fn choice_buttons(
    message: &Message,
    keys: bool,
    width: usize,
) -> (Vec<Line<'static>>, CardHit) {
    let mut card = Card::new(crate::dialog::BLUE, width).with_keys(keys);
    let mut choices = Vec::new();
    for row in &message.buttons {
        let numbered: Vec<_> = row
            .iter()
            .map(|button| {
                choices.push(Choice {
                    label: button.text.clone(),
                    data: button.data.clone(),
                    role: role_name(button.role),
                    toggles: false,
                    first: None,
                    words: None,
                });
                (choices.len(), button.text.clone(), false, button.role)
            })
            .collect();
        card.buttons(&numbered, None);
    }
    let hit = CardHit {
        message: message.id.clone(),
        topic: message.topic.clone(),
        asks: message.text.clone(),
        choices,
        always: None,
        lines: 0..0,
    };
    (card.lines, hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::markdown::tests::text;
    use serde_json::json;
    use vendetta_kit::rows::Ending;

    fn message(value: serde_json::Value) -> Message {
        Message::from_json(value).unwrap()
    }

    fn menu(answerable: &str) -> Message {
        message(json!({
            "id": "7", "topic": "t1", "from": "agent", "ts": 1, "kind": "text", "text": "Which?", "format": "question",
            "buttons": [[{"text": "1", "data": "q:1"}, {"text": "2", "data": "q:2"}], [{"text": "Other", "data": "q:o", "role": "reply"}, {"text": "Submit", "data": "q:s"}]],
            "question": {
                "step": 1, "steps": 2, "review": false, "prompt": "Where is it shown?", "multi": false, "freeform": false,
                "options": [
                    {"number": 1, "label": "Under each manager", "detail": "In every team.", "recommended": true, "selected": false, "data": "q:1"},
                    {"number": 2, "label": "Under one", "recommended": false, "selected": true, "data": "q:2"}
                ],
                "actions": [{"text": "Other", "data": "q:o", "role": "reply"}, {"text": "Submit", "data": "q:s"}],
                "extras": ["Note so far: keep it short"], "submits_on_pick": false,
                "answerable": {"by": answerable, "reason": if answerable == "now" { serde_json::Value::Null } else { json!("exited") }}
            }
        }))
    }

    #[test]
    fn a_question_card_numbers_its_options_then_actions() {
        let message = menu("now");
        let page = message.question.clone().unwrap();
        let (lines, hit) = question_card(&message, &page, &HashSet::new(), true, true, 60);
        assert_eq!(
            text(&lines),
            [
                "┃ ● Question · 1 of 2",
                "┃ Where is it shown?",
                "┃  1 ( ) Under each manager · Recommended",
                "┃        In every team.",
                "┃  2 (•) Under one",
                "┃ Note so far: keep it short",
                "┃ 3 [Other]   4 [Submit]",
            ]
        );
        let hit = hit.unwrap();
        assert_eq!(
            (hit.message.as_str(), hit.asks.as_str()),
            ("7", "Where is it shown?")
        );
        assert_eq!(hit.topic.as_deref(), Some("t1"));
        let data: Vec<&str> = hit.choices.iter().map(|c| c.data.as_str()).collect();
        assert_eq!(data, ["q:1", "q:2", "q:o", "q:s"]);
        assert_eq!(hit.choices[2].role.as_deref(), Some("reply"));
    }

    #[test]
    fn a_card_that_takes_no_answer_says_why_without_buttons() {
        let message = menu("message");
        let page = message.question.clone().unwrap();
        let (lines, hit) = question_card(&message, &page, &HashSet::new(), false, true, 80);
        assert!(hit.is_none());
        let shown = text(&lines);
        assert!(!shown.iter().any(|line| line.contains("[Submit]")));
        assert_eq!(
            shown.last().unwrap(),
            "┃ ⓘ The agent exited. Send a message to continue its conversation."
        );
    }

    fn approval(decision: Option<&str>) -> Message {
        let mut dialog = json!({
            "tool": "Edit", "path": "/src/main.rs",
            "old": "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nz", "new": "a\nB\nC\nD\nE\nF\nG\nH\nI\nJ\nK\nz",
            "reason": "Edits need approval"
        });
        if let Some(decision) = decision {
            dialog["decision"] = json!(decision);
        }
        message(json!({
            "id": "9", "topic": "t1", "from": "agent", "ts": 1, "kind": "text", "text": "Approve?", "format": "plain",
            "buttons": [[{"text": "Allow", "data": "a:y"}, {"text": "Deny", "data": "a:n", "role": "cancel"}]],
            "approval": dialog,
        }))
    }

    #[test]
    fn an_open_approval_folds_a_long_edit() {
        let (lines, hit) = approval_card(&approval(None), false, true, true, Some("Alt+A"), 40);
        let shown = text(&lines);
        assert_eq!(
            shown[..5],
            [
                "┃ ⏺ Edit · Needs approval",
                "┃ main.rs",
                "┃ /src/main.rs",
                "┃   a",
                "┃ - b",
            ]
        );
        assert_eq!(
            shown[13..],
            [
                "┃ - k",
                "┃ + B",
                "┃ … 10 more lines",
                "┃ Edits need approval",
                "┃ 1 [Allow…]   2 [Deny]",
            ]
        );
        let first = |hit: Option<CardHit>| -> Vec<Option<First>> {
            hit.unwrap().choices.into_iter().map(|c| c.first).collect()
        };
        let folded = first(hit);
        let asked = folded[0].as_ref().unwrap();
        assert!(asked.always);
        // All of it, whatever the card shows: 22 lines of the edit, its file by name and path, and why.
        assert_eq!(approvals::rows(&asked.call, true, 40).len(), 25);
        assert_eq!(folded[1], None);
        let (opened, hit) = approval_card(&approval(None), true, true, true, Some("Alt+A"), 40);
        let shown = text(&opened);
        assert!(shown.contains(&"┃ + K".to_owned()));
        assert_eq!(shown.last().unwrap(), "┃ 1 [Allow]   2 [Deny]");
        assert!(!first(hit)[0].as_ref().unwrap().always);
    }

    #[test]
    fn an_approval_says_every_argument_as_it_is_and_what_is_missing_before_it_is_allowed() {
        let mut message = approval(None);
        message.approval = serde_json::from_value(json!({
            "tool": "Bash", "title": "Say *hi*", "code": "echo **hi**\n```\nrm x", "path": "/a_b_c",
            "args": "cwd: /etc", "partial": true
        }))
        .unwrap();
        let (lines, hit) = approval_card(&message, false, true, true, Some("Alt+A"), 46);
        assert_eq!(
            text(&lines),
            [
                "┃ ⏺ Bash · Needs approval",
                "┃ Say *hi*",
                "┃ /a_b_c",
                "┃ ╭──────────────────────────────────────────╮",
                "┃ │ echo **hi**                              │",
                "┃ │ ```                                      │",
                "┃ │ rm x                                     │",
                "┃ ╰──────────────────────────────────────────╯",
                "┃ ╭──────────────────────────────────────────╮",
                "┃ │ cwd: /etc                                │",
                "┃ ╰──────────────────────────────────────────╯",
                "┃ ⓘ Not all of this request is shown here. The",
                "┃   agent's terminal shows it whole.",
                "┃ 1 [Allow…]   2 [Deny]",
            ]
        );
        let choices = hit.unwrap().choices;
        let first = choices[0].first.as_ref().unwrap();
        assert!(first.always && first.call.partial.is_some());
        assert_eq!(choices[1].first, None);
    }

    #[test]
    fn a_settled_approval_is_one_line() {
        let (lines, hit) = approval_card(
            &approval(Some("denied")),
            false,
            true,
            true,
            Some("Alt+A"),
            60,
        );
        assert_eq!(text(&lines), ["┃ ✗ Denied · Edit · main.rs ▸"]);
        assert!(hit.is_none());
        let mut subagents = approval(Some("denied"));
        subagents.approval.as_mut().unwrap().agent = Some("Review".into());
        let (lines, _) = approval_card(&subagents, false, true, true, Some("Alt+A"), 60);
        assert_eq!(text(&lines), ["┃ ✗ Denied · Edit · main.rs · Review ▸"]);
    }

    #[test]
    fn always_allow_and_deny_words_show_on_an_open_card() {
        let msg = message(json!({
            "id": "10", "topic": "t1", "from": "agent", "ts": 1, "kind": "text", "text": "Approve?", "format": "plain",
            "buttons": [[{"text": "Allow once", "data": "a:y"}, {"text": "Deny", "data": "a:n", "role": "cancel"}]],
            "approval": {"tool": "Bash", "code": "cargo test"},
            "always": {"says": "Bash(cargo test) in this project, saved in .claude/settings.local.json", "data": "a:always"},
            "deny_words": true,
        }));
        let (lines, hit) = approval_card(&msg, false, true, true, Some("Alt+a"), 60);
        let shown = text(&lines);
        assert_eq!(
            shown.last().unwrap(),
            "┃ 1 [Allow once]   2 [Deny]   Alt+a [Always allow…]"
        );
        let hit = hit.unwrap();
        assert_eq!(hit.choices.len(), 2);
        assert!(hit.choices[0].words.is_none());
        assert!(hit.choices[1].words.is_some());
        let always = hit.always.unwrap();
        assert_eq!(always.always.data, "a:always");
        assert!(always.always.says.contains(".claude/settings.local.json"));
    }

    #[test]
    fn answers_and_resolved_questions() {
        let answered: Answered = serde_json::from_value(json!({
            "cancelled": false,
            "items": [{"header": "Display", "question": "Where?", "choices": ["Under one"], "note": "soon"}]
        }))
        .unwrap();
        assert_eq!(
            text(&answered_card(&answered, None, false, 40)),
            [
                "┃ ✓ Answered",
                "┃ Display",
                "┃ Where?",
                "┃ → Under one",
                "┃ Note: soon"
            ]
        );
        let mut resolved = menu("now");
        resolved.question.as_mut().unwrap().resolved = true;
        let lone = thread(vec![resolved], Ending::Answered);
        assert_eq!(
            text(&resolved_question(&lone, false, 60)),
            ["┃ ◇ Question · answered Where is it shown? ▸"]
        );
    }

    fn step(id: &str, step: u32, prompt: &str) -> Message {
        let mut menu = menu("now");
        menu.id = id.to_owned();
        let page = menu.question.as_mut().unwrap();
        (page.step, page.steps, page.prompt, page.resolved) =
            (Some(step), Some(3), prompt.to_owned(), true);
        menu
    }

    fn thread(run: Vec<Message>, ending: Ending) -> QuestionThread {
        QuestionThread {
            id: run[0].id.clone(),
            run,
            ending,
            receipt: None,
        }
    }

    /// A three-step question cancelled after its second step names and
    /// counts the two it asked, as the apps do, and opens to them.
    #[test]
    fn a_cancelled_question_names_and_counts_what_it_asked() {
        let asked = thread(
            vec![
                step("1", 1, "Target\nWhich one?"),
                step("2", 2, "Date\nWhen?"),
            ],
            Ending::Cancelled,
        );
        assert_eq!(
            text(&resolved_question(&asked, false, 80)),
            ["┃ ◇ Question · cancelled Target · Date · 2 questions ▸"]
        );
        let cancelled: Answered = serde_json::from_value(json!({
            "cancelled": true,
            "items": [{"header": "Target", "question": "Which one?"}, {"header": "Date", "question": "When?"}]
        }))
        .unwrap();
        let shown = text(&answered_card(&cancelled, Some(&asked), true, 80));
        assert_eq!(shown[0], "┃ ⊘ Question cancelled  Target · Date");
        assert_eq!(shown[1], "┃ ▾ Hide what was asked");
        let steps: Vec<&String> = shown.iter().filter(|l| l.contains(" of 3")).collect();
        assert_eq!(steps, ["┃ 1 of 3", "┃ 2 of 3"]);
    }
}
