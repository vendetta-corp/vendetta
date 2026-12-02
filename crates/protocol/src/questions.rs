use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::{self, Write},
};

pub const MAX_QUESTION_BYTES: usize = 64 * 1024;
pub const MAX_ANSWER_TEXT: usize = 16 * 1024;
pub const MAX_ID_BYTES: usize = 4096;

// These types intentionally do not implement Debug: dialogs and replies are private.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub questions: Vec<QuestionItem>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionItem {
    pub id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub options: Vec<QuestionOption>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub multi: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    #[serde(default = "is_true", skip_serializing_if = "is_true_value")]
    pub custom: bool,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub id: String,
    pub selected_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !value
}
fn is_true() -> bool {
    true
}
fn is_true_value(value: &bool) -> bool {
    *value
}

pub fn valid_nonce(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl Question {
    pub fn validate(&self) -> Result<()> {
        ensure!(valid_nonce(&self.id), "Invalid native question identity");
        ensure!(
            (1..=16).contains(&self.questions.len()),
            "Invalid native question count"
        );
        let mut ids = HashSet::with_capacity(self.questions.len());
        for item in &self.questions {
            ensure!(
                !item.id.is_empty() && item.id.len() <= MAX_ID_BYTES && ids.insert(&item.id),
                "Invalid native question item identity"
            );
            ensure!(
                item.question.len() <= MAX_QUESTION_BYTES
                    && item
                        .header
                        .as_ref()
                        .is_none_or(|s| s.len() <= MAX_QUESTION_BYTES),
                "Native question text exceeds limit"
            );
            ensure!(
                item.options.len() <= 16,
                "Native question has too many options"
            );
            ensure!(
                item.recommended
                    .is_none_or(|index| index < item.options.len()),
                "Invalid native recommended option"
            );
            ensure!(
                item.custom || !item.options.is_empty() || item.multi,
                "Native question has no available answer"
            );
            let mut labels = HashSet::with_capacity(item.options.len());
            for option in &item.options {
                ensure!(
                    !option.label.is_empty()
                        && option.label.chars().count() <= 128
                        && labels.insert(&option.label),
                    "Invalid native question option"
                );
                ensure!(
                    option
                        .description
                        .as_ref()
                        .is_none_or(|s| s.len() <= MAX_QUESTION_BYTES)
                        && option
                            .preview
                            .as_ref()
                            .is_none_or(|s| s.len() <= MAX_QUESTION_BYTES),
                    "Native option text exceeds limit"
                );
            }
        }
        let mut size = SizeLimit::new(MAX_QUESTION_BYTES);
        serde_json::to_writer(&mut size, self)
            .map_err(|_| anyhow!("Native question exceeds serialized limit"))?;
        Ok(())
    }

    pub fn validate_answers(&self, answers: &[Answer]) -> Result<()> {
        self.validate()?;
        ensure!(
            answers.len() == self.questions.len(),
            "Answer every native question exactly once"
        );
        let mut ids = HashSet::with_capacity(answers.len());
        for answer in answers {
            ensure!(ids.insert(&answer.id), "Duplicate native answer identity");
            let item = self
                .questions
                .iter()
                .find(|item| item.id == answer.id)
                .ok_or_else(|| anyhow!("Unknown native answer identity"))?;
            ensure!(
                answer.selected_options.len() <= item.options.len(),
                "Too many selected native options"
            );
            let mut labels = HashSet::with_capacity(answer.selected_options.len());
            for label in &answer.selected_options {
                ensure!(
                    labels.insert(label)
                        && item.options.iter().any(|option| option.label == *label),
                    "Invalid selected native option"
                );
            }
            if let Some(custom) = &answer.custom_input {
                ensure!(
                    item.custom && !custom.trim().is_empty() && custom.len() <= MAX_ANSWER_TEXT,
                    "Invalid native custom answer"
                );
            }
            ensure!(
                answer.note.is_none()
                    || !answer.selected_options.is_empty()
                    || answer.custom_input.is_some(),
                "Native answer note needs an answer"
            );
            ensure!(
                answer
                    .note
                    .as_ref()
                    .is_none_or(|note| note.len() <= MAX_ANSWER_TEXT),
                "Native answer note exceeds limit"
            );
            ensure!(
                item.multi
                    || answer.selected_options.len() + usize::from(answer.custom_input.is_some())
                        == 1,
                "Select exactly one native answer"
            );
        }
        Ok(())
    }
}

/// A writer that fails once more than `maximum` bytes were written.
pub struct SizeLimit {
    written: usize,
    maximum: usize,
}

impl SizeLimit {
    pub fn new(maximum: usize) -> Self {
        Self {
            written: 0,
            maximum,
        }
    }
}

impl Write for SizeLimit {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum - self.written {
            return Err(io::Error::other("Native protocol size limit"));
        }
        self.written += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
