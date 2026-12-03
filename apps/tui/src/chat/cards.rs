//! Questions, approvals, answers, and button rows as the apps show them,
//! drawn as lines with a bar on their left. Which buttons show, to whom,
//! and how a card is worded come from the kit (`question`, `approval`);
//! a card with buttons also gives what pressing each sends (`CardHit`),
//! numbered as drawn so a digit picks one.
use super::markdown::{dim, inline, markdown_lines, paragraph, wrap};
use crate::dialog::{GREEN, MAUVE, PEACH, RED, YELLOW};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::HashSet;
use vendetta_app_wire::{Answered, ButtonRole, Question};
use vendetta_kit::approval;
use vendetta_kit::models::Message;
use vendetta_kit::question;
use vendetta_kit::rows::Ending;

/// A card's buttons: what each press sends, in the order drawn, for the
/// message it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardHit {
    pub message: String,
    pub topic: Option<String>,
    pub choices: Vec<Choice>,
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
    lines: Vec<Line<'static>>,
}

impl Card {
    fn new(color: Color, width: usize) -> Card {
        Card {
            bar: Style::default().fg(color),
            width,
            lines: Vec::new(),
        }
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
    fn buttons(&mut self, numbered: &[(usize, String, bool, Option<ButtonRole>)]) {
        let mut spans = Vec::new();
        for (index, (number, label, primary, role)) in numbered.iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw("   "));
            }
            spans.push(Span::styled(format!("{number} "), dim()));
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
        let lines = wrap(&spans, self.inner(), Vec::new(), Vec::new());
        self.extend(lines);
    }
}

/// A live question menu: its header and step, prompt, options, extras, and
/// actions; the buttons only when `buttons` (`question::shows_buttons`).
/// `toggled` holds the multi-select options pressed here since the card
/// last changed: each flips its tick, as the apps keep it.
pub(crate) fn question_card(
    message: &Message,
    page: &Question,
    toggled: &HashSet<String>,
    buttons: bool,
    width: usize,
) -> (Vec<Line<'static>>, Option<CardHit>) {
    let mut card = Card::new(YELLOW, width);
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
                });
                (
                    choices.len(),
                    action.text.clone(),
                    question::is_primary(&action.text),
                    action.role,
                )
            })
            .collect();
        card.buttons(&numbered);
    }
    card.note(approval::answerable_note(page.answerable.as_ref()).as_deref());
    let hit = (buttons && !choices.is_empty()).then(|| CardHit {
        message: message.id.clone(),
        topic: message.topic.clone(),
        choices,
    });
    (card.lines, hit)
}

/// A permission dialog: open, its tool, what it is for, its command or edit
/// folded unless `opened`, why it asks, and its buttons when `buttons`
/// (`question::shows_buttons`); settled, one line saying how it ended, its body too once `opened`.
pub(crate) fn approval_card(
    message: &Message,
    opened: bool,
    buttons: bool,
    width: usize,
) -> (Vec<Line<'static>>, Option<CardHit>) {
    let Some(dialog) = &message.approval else {
        return (Vec::new(), None);
    };
    let shown = approval::card(dialog);
    let mut card = Card::new(PEACH, width);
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
            Some(outcome) if outcome.starts_with("Allowed") => ("✓", GREEN),
            Some("Denied") => ("✗", RED),
            _ => ("⊘", crate::dialog::MUTED),
        };
        let summary = if opened {
            shown.tool.clone()
        } else {
            format!("{} · {}", shown.tool, shown.title)
        };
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
        card.text(&shown.title, Style::default().add_modifier(Modifier::BOLD));
        if let Some(path) = shown.path.as_ref().filter(|path| **path != shown.title) {
            card.text(path, dim());
        }
        if let Some(code) = &shown.code {
            let (text, more) = match (&shown.code_folded, opened) {
                (Some(folded), false) => (
                    folded.as_str(),
                    code.lines().count() - folded.lines().count(),
                ),
                _ => (code.as_str(), 0),
            };
            let lines = markdown_lines(&format!("```\n{text}\n```"), card.inner() as u16);
            card.extend(lines);
            if more > 0 {
                card.text(&format!("… {more} more lines"), dim());
            }
        }
        if !shown.diff.is_empty() {
            let count = if opened {
                shown.diff.len()
            } else {
                shown.diff_folded as usize
            };
            for line in &shown.diff[..count.min(shown.diff.len())] {
                let style = match line.sign.as_str() {
                    "+" => Style::default().fg(GREEN),
                    "-" => Style::default().fg(RED),
                    _ => dim(),
                };
                let lines = wrap(
                    &[Span::styled(format!("{} {}", line.sign, line.text), style)],
                    card.inner(),
                    Vec::new(),
                    vec![Span::raw("  ")],
                );
                card.extend(lines);
            }
            if count < shown.diff.len() {
                card.text(&format!("… {} more lines", shown.diff.len() - count), dim());
            }
        }
        if let Some(reason) = &shown.reason {
            card.text(reason, dim());
        }
    }
    let mut choices = Vec::new();
    if shown.open && buttons {
        let pressed: Vec<_> = message.buttons.iter().flatten().collect();
        let primary = pressed
            .iter()
            .position(|b| b.role != Some(ButtonRole::Cancel));
        let numbered: Vec<_> = pressed
            .iter()
            .enumerate()
            .map(|(index, button)| {
                choices.push(Choice {
                    label: button.text.clone(),
                    data: button.data.clone(),
                    role: role_name(button.role),
                    toggles: false,
                });
                let first = Some(index) == primary && button.role != Some(ButtonRole::Destructive);
                (choices.len(), button.text.clone(), first, button.role)
            })
            .collect();
        card.buttons(&numbered);
    }
    card.note(shown.note.as_deref());
    let hit = (!choices.is_empty()).then(|| CardHit {
        message: message.id.clone(),
        topic: message.topic.clone(),
        choices,
    });
    (card.lines, hit)
}

/// A question that takes no more answers, as one quiet line, opened to each
/// question as last asked.
pub(crate) fn resolved_question(
    run: &[Message],
    ending: Ending,
    opened: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let mut card = Card::new(crate::dialog::MUTED, width);
    let count = question::count(run);
    let mut spans = vec![
        Span::styled(format!("◇ Question · {} ", ending.name()), dim()),
        Span::raw(question::title(run)),
    ];
    if count > 1 {
        spans.push(Span::styled(format!(" · {count} questions"), dim()));
    }
    spans.push(Span::styled(if opened { " ▾" } else { " ▸" }, dim()));
    let lines = wrap(&spans, card.inner(), Vec::new(), vec![Span::raw("  ")]);
    card.extend(lines);
    let last = run.iter().rev().find_map(|m| m.question.as_ref());
    card.note(approval::answerable_note(last.and_then(|q| q.answerable.as_ref())).as_deref());
    if opened {
        asked(&mut card, run, true);
    }
    card.lines
}

/// Each question as last asked, read-only, with the owner's replies.
fn asked(card: &mut Card, run: &[Message], replies: bool) {
    for page in question::asked_pages(run) {
        let step = if page.page.review {
            Some("Review".to_owned())
        } else {
            question::heading(&page.page).1
        };
        if let Some(step) = step {
            card.text(&step, dim());
        }
        card.text(&page.page.prompt, Style::default());
        for option in &page.page.options {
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
        for extra in &page.page.extras {
            card.text(extra, dim());
        }
        if replies {
            for reply in &page.replies {
                card.text(&format!("↳ {}", reply.text), Style::default().fg(MAUVE));
            }
        }
    }
}

/// The answer the agent took: each question with what was picked or typed;
/// cancelled, what it asked on one line. With its menus, it opens to them.
pub(crate) fn answered_card(
    answered: &Answered,
    run: Option<&[Message]>,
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
    if let Some(run) = run.filter(|run| !run.is_empty()) {
        card.text(
            if opened {
                "▾ Hide what was asked"
            } else {
                "▸ Show what was asked"
            },
            dim(),
        );
        if opened {
            asked(&mut card, run, false);
        }
    }
    card.lines
}

/// A plain row of buttons, as a confirmation's.
pub(crate) fn choice_buttons(message: &Message, width: usize) -> (Vec<Line<'static>>, CardHit) {
    let mut card = Card::new(crate::dialog::BLUE, width);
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
                });
                (choices.len(), button.text.clone(), false, button.role)
            })
            .collect();
        card.buttons(&numbered);
    }
    let hit = CardHit {
        message: message.id.clone(),
        topic: message.topic.clone(),
        choices,
    };
    (card.lines, hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::markdown::tests::text;
    use serde_json::json;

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
        let (lines, hit) = question_card(&message, &page, &HashSet::new(), true, 60);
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
        assert_eq!(hit.message, "7");
        assert_eq!(hit.topic.as_deref(), Some("t1"));
        let data: Vec<&str> = hit.choices.iter().map(|c| c.data.as_str()).collect();
        assert_eq!(data, ["q:1", "q:2", "q:o", "q:s"]);
        assert_eq!(hit.choices[2].role.as_deref(), Some("reply"));
    }

    #[test]
    fn a_card_that_takes_no_answer_says_why_without_buttons() {
        let message = menu("message");
        let page = message.question.clone().unwrap();
        let (lines, hit) = question_card(&message, &page, &HashSet::new(), false, 80);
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
            "old": "a\nb\nc\nd\ne\nf\ng", "new": "a\nB\nC\nD\nE\nF\ng",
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
    fn an_open_approval_folds_its_edit() {
        let (lines, hit) = approval_card(&approval(None), false, true, 40);
        assert_eq!(
            text(&lines),
            [
                "┃ ⏺ Edit · Needs approval",
                "┃ main.rs",
                "┃ /src/main.rs",
                "┃   a",
                "┃ - b",
                "┃ - c",
                "┃ - d",
                "┃ … 8 more lines",
                "┃ Edits need approval",
                "┃ 1 [Allow]   2 [Deny]",
            ]
        );
        assert_eq!(hit.unwrap().choices.len(), 2);
        let (opened, _) = approval_card(&approval(None), true, true, 40);
        assert!(text(&opened).contains(&"┃ + F".to_owned()));
    }

    #[test]
    fn a_settled_approval_is_one_line() {
        let (lines, hit) = approval_card(&approval(Some("denied")), false, true, 60);
        assert_eq!(text(&lines), ["┃ ✗ Denied · Edit · main.rs ▸"]);
        assert!(hit.is_none());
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
        let lines = resolved_question(std::slice::from_ref(&resolved), Ending::Answered, false, 60);
        assert_eq!(
            text(&lines),
            ["┃ ◇ Question · answered Where is it shown? · 2 questions ▸"]
        );
    }
}
