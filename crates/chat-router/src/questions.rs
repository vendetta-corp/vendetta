//! In-memory question and answer routing between agents and transports.

use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use vendetta_protocol::{Capability, HarnessInfo};

use vendetta_protocol::{Answer, Question};

const MAX_TEXT_BYTES: usize = 16 * 1024;

/// A transport action, not a provider permission decision. The router owns delivery
/// and at-most-once resolution; all question and answer payloads remain in memory.
pub enum Action {
    Selected(String),
    Render,
    AwaitText(String),
    Submit(Vec<Answer>),
    Cancel,
}

#[derive(Default)]
struct Selection {
    options: Vec<bool>,
    custom: Option<String>,
    note: Option<String>,
    answered: bool,
}

#[derive(Clone, Copy)]
enum TextKind {
    Custom,
    Note,
}

struct Reply {
    page: usize,
    kind: TextKind,
    target: Option<String>,
    menu: Option<String>,
}

/// Why a typed answer cannot be one, as its writer reads it.
#[derive(Debug)]
pub(crate) struct Unfit(String);

impl std::fmt::Display for Unfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unfit {}

/// Memory-only Telegram presentation of a native question. Rendered text must be
/// sent as plain text, never Markdown/HTML. Callback data carries no source text.
pub struct Draft {
    question: Question,
    selections: Vec<Selection>,
    notes: bool,
    page: usize,
    generation: u32,
    reply: Option<Reply>,
    /// A dialog's terminal takes no cancel the app can send: Escape there
    /// would also stop the turn.
    cancellable: bool,
    /// Its field takes one line of a dialog's length.
    one_line: bool,
    /// The key of the tool call that asks it.
    pub(crate) call: Option<String>,
}

impl Draft {
    /// `harness` is the asking agent's.
    pub(crate) fn new(question: Question, harness: Option<&HarnessInfo>) -> Result<Self> {
        ensure!(
            harness.is_some_and(|harness| harness.has(Capability::NativeInteraction)),
            "Provider has no native question UI"
        );
        Self::built(question, harness)
    }

    fn built(question: Question, harness: Option<&HarnessInfo>) -> Result<Self> {
        question.validate()?;
        let selections = question
            .questions
            .iter()
            .map(|item| Selection {
                options: vec![false; item.options.len()],
                ..Selection::default()
            })
            .collect();
        Ok(Self {
            question,
            selections,
            notes: harness.is_some_and(|harness| harness.has(Capability::QuestionNotes)),
            page: 0,
            generation: 0,
            reply: None,
            cancellable: true,
            one_line: false,
            call: None,
        })
    }

    /// A dialog the agent's terminal shows that its bridge did not raise, as
    /// one question: answered with one of its options, or the text its field
    /// takes, never cancelled. Any harness: one with no native questions
    /// shows it too (Codex's pickers). `one_line` when its field takes no more.
    pub(crate) fn dialog(
        question: Question,
        harness: Option<&HarnessInfo>,
        one_line: bool,
    ) -> Result<Self> {
        ensure!(
            question.questions.len() == 1 && !question.questions[0].multi,
            "A dialog asks one question"
        );
        Ok(Self {
            notes: false,
            cancellable: false,
            one_line,
            ..Self::built(question, harness)?
        })
    }

    pub(crate) fn nonce(&self) -> &str {
        &self.question.id
    }

    fn page_token(&self) -> String {
        if self.page == self.selections.len() {
            "review".into()
        } else {
            self.page.to_string()
        }
    }

    fn token(&self, action: &str, option: Option<usize>) -> String {
        let mut token = format!(
            "q:{}:{}:{}-{}",
            self.nonce(),
            self.page_token(),
            action,
            self.generation
        );
        if let Some(option) = option {
            token.push(':');
            token.push_str(&option.to_string());
        }
        token
    }

    fn button(&self, text: String, action: &str, option: Option<usize>) -> Result<Value> {
        let data = self.token(action, option);
        ensure!(
            text.encode_utf16().count() <= 128 && data.len() <= 64,
            "Question button exceeds Telegram limits"
        );
        Ok(json!({ "text": text, "callback_data": data }))
    }

    /// The answer as the agent took it, for clients that show it as a card;
    /// cancelled, the questions with nothing picked.
    pub(crate) fn answered(&self, cancelled: bool) -> crate::app_wire::Answered {
        let items = self
            .question
            .questions
            .iter()
            .zip(&self.selections)
            .map(|(item, selection)| crate::app_wire::AnsweredItem {
                header: item.header.clone(),
                question: item.question.clone(),
                choices: if cancelled {
                    Vec::new()
                } else {
                    item.options
                        .iter()
                        .zip(&selection.options)
                        .filter(|(_, selected)| **selected)
                        .map(|(option, _)| option.label.clone())
                        .collect()
                },
                custom: selection.custom.clone().filter(|_| !cancelled),
                note: selection.note.clone().filter(|_| !cancelled),
            })
            .collect();
        crate::app_wire::Answered { cancelled, items }
    }

    pub(crate) fn submitted_summary(&self) -> String {
        let mut text = String::from("Question answered.\n");
        self.render_answers(&mut text);
        text
    }

    fn render_answers(&self, text: &mut String) {
        for (index, (item, selection)) in self
            .question
            .questions
            .iter()
            .zip(&self.selections)
            .enumerate()
        {
            text.push_str(&format!("\nQuestion {}\n", index + 1));
            if let Some(header) = &item.header {
                text.push_str(header);
                text.push('\n');
            }
            text.push_str(&item.question);
            text.push('\n');
            for (option, selected) in item.options.iter().zip(&selection.options) {
                if *selected {
                    text.push_str("Choice: ");
                    text.push_str(&option.label);
                    text.push('\n');
                }
            }
            if !selection.options.iter().any(|selected| *selected) && selection.custom.is_none() {
                text.push_str("No choices selected.\n");
            }
            Self::render_extra(text, selection);
        }
    }

    pub(crate) fn render(&self) -> Result<(String, Value)> {
        let mut text = String::new();
        let mut rows = Vec::new();
        if self.page == self.selections.len() {
            text.push_str("Review answers\n");
            self.render_answers(&mut text);
            rows.push(vec![
                self.button("Back".into(), "back", None)?,
                self.button("Submit".into(), "submit", None)?,
            ]);
        } else {
            let item = &self.question.questions[self.page];
            let selection = &self.selections[self.page];
            text.push_str(&format!(
                "Question {} of {}\n",
                self.page + 1,
                self.selections.len()
            ));
            if let Some(header) = &item.header {
                text.push_str(header);
                text.push('\n');
            }
            text.push_str(&item.question);
            text.push_str(if item.multi {
                "\n\nChoose any options, then Done (none is allowed).\n"
            } else if item.options.is_empty() {
                "\n\nUse Other / custom to reply with your answer.\n"
            } else {
                "\n\nChoose one option.\n"
            });
            for (index, option) in item.options.iter().enumerate() {
                text.push_str(&format!("\n{}. {}", index + 1, option.label));
                if item.recommended == Some(index) {
                    text.push_str(" (recommended)");
                }
                if selection.options[index] {
                    text.push_str(" (selected)");
                }
                text.push('\n');
                for detail in [&option.description, &option.preview].into_iter().flatten() {
                    text.push_str(detail);
                    text.push('\n');
                }
                rows.push(vec![self.button(
                    (index + 1).to_string(),
                    "pick",
                    Some(index),
                )?]);
            }
            Self::render_extra(&mut text, selection);
            let mut controls = Vec::new();
            if item.custom {
                controls.push(self.button("Other / custom".into(), "custom", None)?);
            }
            if self.notes {
                controls.push(self.button("Add / edit note".into(), "note", None)?);
            }
            if item.multi {
                controls.push(self.button("Done".into(), "done", None)?);
            }
            if self.page > 0 {
                controls.push(self.button("Back".into(), "back", None)?);
            }
            if !controls.is_empty() {
                rows.push(controls);
            }
        }
        if self.cancellable {
            rows.push(vec![self.button("Cancel".into(), "cancel", None)?]);
        }
        ensure!(
            rows.iter().all(|row| row.len() <= 8) && rows.iter().map(Vec::len).sum::<usize>() <= 32,
            "Question keyboard exceeds Telegram limits"
        );
        Ok((text, json!({ "inline_keyboard": rows })))
    }

    /// The current page as a native card, with the same buttons as `render`.
    pub(crate) fn card(&self) -> Result<crate::app_wire::Question> {
        use crate::app_wire::{Button, Question, QuestionOption, button_role};
        let button = |text: &str, action: &str, option: Option<usize>| -> Result<Button> {
            let data = self.button(text.into(), action, option)?["callback_data"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Ok(Button {
                text: text.into(),
                role: button_role(text, &data),
                data,
            })
        };
        let cancel = button("Cancel", "cancel", None)?;
        if self.page == self.selections.len() {
            let mut prompt = String::new();
            self.render_answers(&mut prompt);
            return Ok(Question {
                step: None,
                steps: None,
                review: true,
                prompt: prompt.trim().to_owned(),
                multi: false,
                freeform: false,
                options: Vec::new(),
                actions: [
                    Some(button("Back", "back", None)?),
                    Some(button("Submit", "submit", None)?),
                    self.cancellable.then_some(cancel),
                ]
                .into_iter()
                .flatten()
                .collect(),
                extras: Vec::new(),
                submits_on_pick: false,
                resolved: false,
                answerable: Some(crate::app_wire::Answerable::NOW),
            });
        }
        let item = &self.question.questions[self.page];
        let selection = &self.selections[self.page];
        let prompt = match &item.header {
            Some(header) => format!("{header}\n{}", item.question),
            None => item.question.clone(),
        };
        let mut options = Vec::new();
        for (index, option) in item.options.iter().enumerate() {
            let detail: Vec<&str> = [&option.description, &option.preview]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            options.push(QuestionOption {
                number: index as u32 + 1,
                label: option.label.clone(),
                detail: (!detail.is_empty()).then(|| detail.join("\n")),
                recommended: item.recommended == Some(index),
                selected: selection.options[index],
                data: button(&(index + 1).to_string(), "pick", Some(index))?.data,
            });
        }
        let mut actions = Vec::new();
        if item.custom {
            actions.push(button("Other / custom", "custom", None)?);
        }
        if self.notes {
            actions.push(button("Add / edit note", "note", None)?);
        }
        if item.multi {
            actions.push(button("Done", "done", None)?);
        }
        if self.page > 0 {
            actions.push(button("Back", "back", None)?);
        }
        if self.cancellable {
            actions.push(cancel);
        }
        let mut extras = String::new();
        Self::render_extra(&mut extras, selection);
        Ok(Question {
            step: Some(self.page as u32 + 1),
            steps: Some(self.selections.len() as u32),
            review: false,
            prompt: prompt.trim().to_owned(),
            multi: item.multi,
            freeform: item.options.is_empty(),
            options,
            actions,
            extras: extras
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
            submits_on_pick: !item.multi && self.selections.len() == 1,
            resolved: false,
            answerable: Some(crate::app_wire::Answerable::NOW),
        })
    }

    fn render_extra(text: &mut String, selection: &Selection) {
        if let Some(custom) = &selection.custom {
            text.push_str("\nCustom answer: ");
            text.push_str(custom);
            text.push('\n');
        }
        if let Some(note) = &selection.note {
            text.push_str(
                if selection.custom.is_some() || selection.options.iter().any(|selected| *selected)
                {
                    "\nNote: "
                } else {
                    "\nNote (not sent without a choice or custom answer): "
                },
            );
            text.push_str(note);
            text.push('\n');
        }
    }

    fn move_to(&mut self, page: usize) -> Result<Action> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Question UI exhausted"))?;
        self.page = page;
        self.generation = generation;
        self.reply = None;
        Ok(Action::Render)
    }

    fn answers(&self) -> Result<Vec<Answer>> {
        ensure!(
            self.selections.iter().all(|selection| selection.answered),
            "Question has unanswered items"
        );
        let answers = self
            .question
            .questions
            .iter()
            .zip(&self.selections)
            .map(|(item, selection)| Answer {
                id: item.id.clone(),
                selected_options: item
                    .options
                    .iter()
                    .zip(&selection.options)
                    .filter(|(_, selected)| **selected)
                    .map(|(option, _)| option.label.clone())
                    .collect(),
                custom_input: selection.custom.clone(),
                note: if selection.custom.is_some()
                    || selection.options.iter().any(|selected| *selected)
                {
                    selection.note.clone()
                } else {
                    None
                },
            })
            .collect::<Vec<_>>();
        self.question.validate_answers(&answers)?;
        Ok(answers)
    }

    fn advance(&mut self) -> Result<Action> {
        self.selections[self.page].answered = true;
        self.reply = None;
        if self.selections.len() == 1 {
            Ok(Action::Submit(self.answers()?))
        } else {
            self.move_to(self.page + 1)
        }
    }

    /// Only exact tokens for the current page generation are accepted. Revisiting
    /// a page does not reactivate its old buttons. Multi toggles keep the current
    /// keyboard live and acknowledge state through a toast rather than rerendering.
    pub(crate) fn callback(&mut self, data: &str) -> Result<Action> {
        ensure!(data.len() <= 64, "Invalid question callback");
        if self.cancellable && data == self.token("cancel", None) {
            self.reply = None;
            return Ok(Action::Cancel);
        }
        if self.page > 0 && data == self.token("back", None) {
            return self.move_to(self.page - 1);
        }
        if self.page == self.selections.len() {
            ensure!(
                data == self.token("submit", None),
                "Invalid or stale question callback"
            );
            return Ok(Action::Submit(self.answers()?));
        }
        let item = &self.question.questions[self.page];
        for index in 0..item.options.len() {
            if data != self.token("pick", Some(index)) {
                continue;
            }
            self.reply = None;
            let selection = &mut self.selections[self.page];
            if item.multi {
                selection.options[index] = !selection.options[index];
                return Ok(Action::Selected(format!(
                    "Option {} {}",
                    index + 1,
                    if selection.options[index] {
                        "selected"
                    } else {
                        "removed"
                    }
                )));
            }
            selection.options.fill(false);
            selection.options[index] = true;
            selection.custom = None;
            return self.advance();
        }
        if item.multi && data == self.token("done", None) {
            return self.advance();
        }
        let (kind, prompt) = if item.custom && data == self.token("custom", None) {
            let prompt = if self.one_line {
                "Reply to this message with your answer (one line, up to 2,000 characters)."
            } else {
                "Reply to this message with your custom answer (up to 16 KiB)."
            };
            (TextKind::Custom, prompt)
        } else if self.notes && data == self.token("note", None) {
            (
                TextKind::Note,
                "Reply to this message with a note (up to 16 KiB). The note accompanies your answer; it does not select an option.",
            )
        } else {
            bail!("Invalid or stale question callback");
        };
        self.reply = Some(Reply {
            page: self.page,
            kind,
            target: None,
            menu: None,
        });
        Ok(Action::AwaitText(prompt.into()))
    }

    /// Bind both the delivered ForceReply prompt and the menu whose verified
    /// callback selected this text answer. Desktop clients may reply to that menu.
    pub(crate) fn set_reply_target(&mut self, target: String, menu: String) {
        if let Some(reply) = &mut self.reply
            && !target.is_empty()
            && !menu.is_empty()
        {
            reply.target = Some(target);
            reply.menu = Some(menu);
        }
    }

    /// Text replied to this question. It answers the pending Other / custom
    /// or note when it replies to that prompt or the menu pressed; otherwise,
    /// when it replies to a live menu of this question (`menu`), it is the
    /// current page's custom answer.
    pub(crate) fn text(
        &mut self,
        reply_to: Option<&str>,
        text: &str,
        menu: bool,
    ) -> Result<Action> {
        let pending = self.reply.as_ref().filter(|reply| {
            reply.page == self.page
                && reply.target.as_deref().is_some()
                && (reply.target.as_deref() == reply_to || reply.menu.as_deref() == reply_to)
        });
        let kind = match pending {
            Some(reply) => reply.kind,
            // A reply to a live menu that takes no typed answer picks the
            // option it names, by its number or its label.
            None if menu
                && reply_to.is_some()
                && self
                    .question
                    .questions
                    .get(self.page)
                    .is_some_and(|item| !item.custom && !item.multi) =>
            {
                let item = &self.question.questions[self.page];
                let wanted = text.trim();
                let index = item
                    .options
                    .iter()
                    .enumerate()
                    .position(|(index, option)| {
                        wanted == (index + 1).to_string()
                            || wanted.eq_ignore_ascii_case(option.label.trim())
                    })
                    .ok_or_else(|| Unfit("Reply with one of the question's options.".into()))?;
                let selection = &mut self.selections[self.page];
                selection.options.fill(false);
                selection.options[index] = true;
                selection.custom = None;
                return self.advance();
            }
            None => {
                ensure!(
                    menu && reply_to.is_some()
                        && self
                            .question
                            .questions
                            .get(self.page)
                            .is_some_and(|item| item.custom),
                    "Reply must target the current question prompt"
                );
                TextKind::Custom
            }
        };
        let unfit = |why: &str| Err(Unfit(why.to_owned()).into());
        if text.trim().is_empty() {
            return unfit("Your answer has no text in it.");
        }
        if text.len() > MAX_TEXT_BYTES {
            return unfit("Your answer is longer than 16 KiB.");
        }
        let long = text.chars().count() > vendetta_protocol::MAX_DIALOG_TEXT;
        if self.one_line && (long || text.chars().any(char::is_control)) {
            return unfit("This field takes one line of up to 2,000 characters.");
        }
        let selection = &mut self.selections[self.page];
        match kind {
            TextKind::Custom => {
                selection.custom = Some(text.to_owned());
                if !self.question.questions[self.page].multi {
                    selection.options.fill(false);
                    return self.advance();
                }
            }
            TextKind::Note => selection.note = Some(text.to_owned()),
        }
        self.move_to(self.page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::harness::fixture_harnesses;
    use vendetta_protocol::{QuestionItem, QuestionOption};

    fn question(multi: bool, count: usize) -> Question {
        Question {
            id: "0123456789abcdef0123456789abcdef".into(),
            questions: (0..count)
                .map(|index| QuestionItem {
                    id: format!("item-{index}"),
                    question: format!("Question {index}?"),
                    header: None,
                    options: ["Alpha", "Beta", "Gamma"]
                        .into_iter()
                        .map(|label| QuestionOption {
                            label: label.into(),
                            description: None,
                            preview: None,
                        })
                        .collect(),
                    multi,
                    recommended: None,
                    custom: true,
                })
                .collect(),
        }
    }

    fn press(draft: &mut Draft, action: &str, option: Option<usize>) -> Action {
        draft.callback(&draft.token(action, option)).unwrap()
    }

    fn submitted(action: Action) -> Vec<Answer> {
        match action {
            Action::Submit(answers) => answers,
            _ => panic!("expected structured submission"),
        }
    }

    #[test]
    fn single_choice_submits_original_label_and_id() {
        let mut draft = Draft::new(question(false, 1), fixture_harnesses().get("omp")).unwrap();
        let answers = submitted(press(&mut draft, "pick", Some(1)));
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].id, "item-0");
        assert_eq!(answers[0].selected_options, ["Beta"]);
        assert!(answers[0].custom_input.is_none());
        assert!(answers[0].note.is_none());
    }

    #[test]
    fn multi_toggles_preserve_source_order_and_allow_empty_selection() {
        let mut draft = Draft::new(question(true, 1), fixture_harnesses().get("opencode")).unwrap();
        assert!(matches!(
            press(&mut draft, "pick", Some(2)),
            Action::Selected(_)
        ));
        press(&mut draft, "pick", Some(0));
        press(&mut draft, "pick", Some(1));
        press(&mut draft, "pick", Some(1));
        let answers = submitted(press(&mut draft, "done", None));
        assert_eq!(answers[0].selected_options, ["Alpha", "Gamma"]);
        let mut empty = Draft::new(question(true, 1), fixture_harnesses().get("omp")).unwrap();
        assert!(
            submitted(press(&mut empty, "done", None))[0]
                .selected_options
                .is_empty()
        );
    }

    #[test]
    fn multiple_questions_review_and_back_edit_without_early_submission() {
        let mut draft = Draft::new(question(false, 2), fixture_harnesses().get("omp")).unwrap();
        let stale = draft.token("pick", Some(0));
        assert!(matches!(press(&mut draft, "pick", Some(0)), Action::Render));
        assert!(draft.callback(&stale).is_err());
        assert!(matches!(press(&mut draft, "pick", Some(1)), Action::Render));
        assert!(draft.render().unwrap().0.contains("Choice: Beta"));
        press(&mut draft, "back", None);
        press(&mut draft, "back", None);
        assert!(draft.callback(&stale).is_err());
        press(&mut draft, "pick", Some(2));
        press(&mut draft, "pick", Some(0));
        let answers = submitted(press(&mut draft, "submit", None));
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].selected_options, ["Gamma"]);
        assert_eq!(answers[1].id, "item-1");
        assert_eq!(answers[1].selected_options, ["Alpha"]);
    }

    #[test]
    fn custom_requires_exact_current_reply_binding_and_preserves_whitespace() {
        let mut draft =
            Draft::new(question(false, 1), fixture_harnesses().get("opencode")).unwrap();
        assert!(draft.text(None, "ordinary chat", false).is_err());
        assert!(matches!(
            press(&mut draft, "custom", None),
            Action::AwaitText(_)
        ));
        assert!(draft.text(None, "unbound", false).is_err());
        draft.set_reply_target("100".into(), "menu-1".into());
        assert!(draft.text(Some("99"), "wrong prompt", false).is_err());
        assert!(draft.text(None, "nearby text", false).is_err());
        assert!(
            draft
                .text(Some("100"), &"x".repeat(MAX_TEXT_BYTES + 1), false)
                .is_err()
        );
        assert!(draft.text(Some("100"), " \n\t ", false).is_err());
        press(&mut draft, "custom", None);
        assert!(draft.text(Some("100"), "previous prompt", false).is_err());
        draft.set_reply_target("101".into(), "menu-2".into());
        assert!(draft.text(Some("menu-1"), "previous menu", false).is_err());
        let answers = submitted(draft.text(Some("101"), "  exact\nanswer  ", false).unwrap());
        assert_eq!(
            answers[0].custom_input.as_deref(),
            Some("  exact\nanswer  ")
        );
        assert!(answers[0].selected_options.is_empty());
    }

    #[test]
    fn a_reply_to_the_live_menu_is_the_custom_answer_without_pressing_other() {
        let mut draft = Draft::new(question(false, 1), fixture_harnesses().get("claude")).unwrap();
        // Only a reply the router matched to this question's live menu.
        assert!(draft.text(Some("menu"), "typed", false).is_err());
        assert!(draft.text(None, "typed", true).is_err());
        let answers = submitted(draft.text(Some("menu"), "typed answer", true).unwrap());
        assert_eq!(answers[0].custom_input.as_deref(), Some("typed answer"));
        assert!(answers[0].selected_options.is_empty());
        // A pressed note still takes the reply to its menu as the note.
        let mut noted = Draft::new(question(false, 1), fixture_harnesses().get("omp")).unwrap();
        press(&mut noted, "note", None);
        noted.set_reply_target("menu".into(), "menu".into());
        assert!(matches!(
            noted.text(Some("menu"), "why", true).unwrap(),
            Action::Render
        ));
        let answers = submitted(noted.text(Some("menu"), "mine", true).unwrap());
        assert_eq!(answers[0].custom_input.as_deref(), Some("mine"));
        assert_eq!(answers[0].note.as_deref(), Some("why"));
        // No custom answer on a question that takes none, nor on the review page.
        let mut source = question(false, 1);
        source.questions[0].custom = false;
        let mut closed = Draft::new(source, fixture_harnesses().get("omp")).unwrap();
        assert!(closed.text(Some("menu"), "typed", true).is_err());
        let mut review = Draft::new(question(false, 2), fixture_harnesses().get("omp")).unwrap();
        press(&mut review, "pick", Some(0));
        press(&mut review, "pick", Some(0));
        assert!(review.text(Some("menu"), "typed", true).is_err());
    }

    #[test]
    fn notes_before_choice_attach_only_to_a_real_answer_and_are_omp_only() {
        let mut draft = Draft::new(question(false, 1), fixture_harnesses().get("omp")).unwrap();
        press(&mut draft, "note", None);
        draft.set_reply_target("note".into(), "menu".into());
        assert!(
            draft
                .text(Some("note"), &"x".repeat(MAX_TEXT_BYTES + 1), false)
                .is_err()
        );
        assert!(matches!(
            draft.text(Some("note"), "  rationale\n", false).unwrap(),
            Action::Render
        ));
        assert!(draft.answers().is_err());
        assert!(draft.text(Some("note"), "duplicate", false).is_err());
        let answers = submitted(press(&mut draft, "pick", Some(0)));
        assert_eq!(answers[0].note.as_deref(), Some("  rationale\n"));
        assert_eq!(answers[0].selected_options, ["Alpha"]);
        let mut other =
            Draft::new(question(false, 1), fixture_harnesses().get("opencode")).unwrap();
        assert!(other.callback(&other.token("note", None)).is_err());
    }

    #[test]
    fn claude_questions_render_as_menus_without_notes() {
        let mut draft = Draft::new(question(false, 1), fixture_harnesses().get("claude")).unwrap();
        assert!(draft.callback(&draft.token("note", None)).is_err());
        let answers = submitted(press(&mut draft, "pick", Some(0)));
        assert_eq!(answers[0].selected_options, ["Alpha"]);
        assert_eq!(answers[0].note, None);
        assert!(Draft::new(question(false, 1), fixture_harnesses().get("codex")).is_err());
        assert!(Draft::new(question(false, 1), fixture_harnesses().get("zeta")).is_err());
    }

    #[test]
    fn a_dialog_has_no_cancel_and_a_reply_to_its_card_picks_the_option_it_names() {
        let mut source = question(false, 1);
        source.questions[0].custom = false;
        let draft =
            Draft::dialog(source.clone(), fixture_harnesses().get("claude"), false).unwrap();
        let card = draft.card().unwrap();
        assert!(
            card.actions.iter().all(|action| action.text != "Cancel"),
            "{:?}",
            card.actions
        );
        assert!(card.submits_on_pick);
        assert!(!draft.render().unwrap().0.contains("Cancel"));
        let (_, markup) = draft.render().unwrap();
        assert!(!markup.to_string().contains("Cancel"));
        let mut pressed =
            Draft::dialog(source.clone(), fixture_harnesses().get("claude"), false).unwrap();
        assert!(pressed.callback(&pressed.token("cancel", None)).is_err());
        assert!(pressed.callback(&pressed.token("custom", None)).is_err());
        for (reply, label) in [("2", "Beta"), ("  alpha ", "Alpha")] {
            let mut draft =
                Draft::dialog(source.clone(), fixture_harnesses().get("claude"), false).unwrap();
            let answers = submitted(draft.text(Some("menu"), reply, true).unwrap());
            assert_eq!(answers[0].selected_options, [label]);
            assert_eq!(answers[0].custom_input, None);
        }
        let mut draft =
            Draft::dialog(source.clone(), fixture_harnesses().get("claude"), false).unwrap();
        assert!(draft.text(Some("menu"), "something else", true).is_err());
        assert!(
            draft.text(Some("menu"), "1", false).is_err(),
            "not a reply to its card"
        );
        // One that takes text: a reply is that text.
        source.questions[0].custom = true;
        let mut draft =
            Draft::dialog(source.clone(), fixture_harnesses().get("claude"), false).unwrap();
        let answers = submitted(draft.text(Some("menu"), "Ada", true).unwrap());
        assert_eq!(answers[0].custom_input.as_deref(), Some("Ada"));
        assert!(
            Draft::dialog(question(true, 1), fixture_harnesses().get("claude"), false).is_err()
        );
        assert!(
            Draft::dialog(question(false, 2), fixture_harnesses().get("claude"), false).is_err()
        );
    }

    #[test]
    fn custom_only_question_accepts_exact_byte_limit_without_trimming() {
        let mut source = question(false, 1);
        source.questions[0].options.clear();
        let mut draft = Draft::new(source, fixture_harnesses().get("omp")).unwrap();
        press(&mut draft, "custom", None);
        draft.set_reply_target("custom".into(), "menu".into());
        let text = "é".repeat(MAX_TEXT_BYTES / 2);
        let answers = submitted(draft.text(Some("custom"), &text, false).unwrap());
        assert_eq!(answers[0].custom_input.as_deref(), Some(text.as_str()));
        assert!(answers[0].selected_options.is_empty());
    }

    #[test]
    fn custom_multi_waits_for_done_and_review_includes_custom_and_notes() {
        let mut draft = Draft::new(question(true, 2), fixture_harnesses().get("omp")).unwrap();
        press(&mut draft, "pick", Some(1));
        press(&mut draft, "custom", None);
        draft.set_reply_target("custom".into(), "menu".into());
        assert!(matches!(
            draft.text(Some("custom"), "my alternative", false).unwrap(),
            Action::Render
        ));
        press(&mut draft, "note", None);
        draft.set_reply_target("note".into(), "menu".into());
        draft.text(Some("note"), "my reason", false).unwrap();
        press(&mut draft, "done", None);
        press(&mut draft, "done", None);
        let rendered = draft.render().unwrap().0;
        assert!(rendered.contains("Choice: Beta"));
        assert!(rendered.contains("Custom answer: my alternative"));
        assert!(rendered.contains("Note: my reason"));
        let answers = submitted(press(&mut draft, "submit", None));
        assert_eq!(answers[0].selected_options, ["Beta"]);
        assert_eq!(answers[0].custom_input.as_deref(), Some("my alternative"));
        assert_eq!(answers[0].note.as_deref(), Some("my reason"));
        assert!(answers[1].selected_options.is_empty());
        let receipt = draft.submitted_summary();
        assert!(receipt.contains("Choice: Beta"));
        assert!(!receipt.contains("Choice: Alpha"));
        assert!(receipt.contains("Custom answer: my alternative"));
        assert!(receipt.contains("Note: my reason"));
        assert!(receipt.contains("No choices selected."));
    }

    #[test]
    fn forged_actions_and_disabled_custom_are_rejected_and_cancel_is_not_an_answer() {
        let mut source = question(false, 1);
        source.questions[0].custom = false;
        let mut draft = Draft::new(source, fixture_harnesses().get("omp")).unwrap();
        let valid = draft.token("pick", Some(0));
        for forged in [
            valid.replacen(draft.nonce(), "ffffffffffffffffffffffffffffffff", 1),
            draft.token("pick", Some(16)),
            draft.token("submit", None),
            draft.token("done", None),
            draft.token("custom", None),
            draft.token("back", None),
            format!("{valid}:extra"),
            valid.replacen(":0:pick", ":1:pick", 1),
        ] {
            assert!(draft.callback(&forged).is_err());
        }
        press(&mut draft, "note", None);
        draft.set_reply_target("note".into(), "menu".into());
        assert!(matches!(press(&mut draft, "cancel", None), Action::Cancel));
        assert!(draft.text(Some("note"), "cancelled", false).is_err());
    }

    #[test]
    fn empty_multi_omits_staged_note_but_keeps_it_when_editing() {
        let mut draft = Draft::new(question(true, 2), fixture_harnesses().get("omp")).unwrap();
        press(&mut draft, "note", None);
        draft.set_reply_target("note".into(), "menu".into());
        draft
            .text(Some("note"), "only with an answer", false)
            .unwrap();
        press(&mut draft, "done", None);
        press(&mut draft, "done", None);
        let answers = submitted(press(&mut draft, "submit", None));
        assert!(answers[0].note.is_none());
        press(&mut draft, "back", None);
        press(&mut draft, "back", None);
        press(&mut draft, "pick", Some(0));
        press(&mut draft, "done", None);
        press(&mut draft, "done", None);
        let answers = submitted(press(&mut draft, "submit", None));
        assert_eq!(answers[0].note.as_deref(), Some("only with an answer"));
    }

    #[test]
    fn rendering_keeps_untrusted_source_text_out_of_buttons_and_within_limits() {
        let mut source = question(true, 1);
        let label = "<b>untrusted</b> [choice](https://example.test) ".repeat(2);
        source.questions[0].options[0].label = label.clone();
        let description = "Description <script>".repeat(300);
        source.questions[0].options[0].description = Some(description.clone());
        source.questions[0].options[0].preview = Some("Preview **literal**".into());
        let draft = Draft::new(source, fixture_harnesses().get("omp")).unwrap();
        let (text, markup) = draft.render().unwrap();
        assert!(text.contains(&label));
        assert!(text.contains(&description));
        assert!(text.contains("Preview **literal**"));
        let rows = markup["inline_keyboard"].as_array().unwrap();
        assert!(
            rows.iter()
                .map(|row| row.as_array().unwrap().len())
                .sum::<usize>()
                <= 32
        );
        for row in rows {
            assert!(row.as_array().unwrap().len() <= 8);
            for button in row.as_array().unwrap() {
                assert!(button["text"].as_str().unwrap().encode_utf16().count() <= 128);
                assert!(button["callback_data"].as_str().unwrap().len() <= 64);
                assert!(
                    !button["callback_data"]
                        .as_str()
                        .unwrap()
                        .contains("untrusted")
                );
            }
        }
    }
}
