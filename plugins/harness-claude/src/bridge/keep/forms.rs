//! Claude's questions and an MCP server's form as the question card every app has, and the owner's
//! answer as Claude takes it.

use super::turns::plain;
use serde_json::{Value, json};
use vendetta_keeper::forms::{Card as Shown, Form, Range, Takes, declined, form as shown, text};
use vendetta_protocol::{Answer, Question, QuestionItem};

const DISMISSED: &str = "The owner dismissed the question from Vendetta without an answer.";

/// A question card, and how its answer goes back.
pub(super) struct Card {
    shown: Shown,
    /// The input of an `AskUserQuestion`; none of a form.
    asked: Option<Value>,
}

/// The card of an `AskUserQuestion`, or why there can be none.
pub(super) fn questions(request_id: &str, input: &Value) -> Result<Card, String> {
    let mut items: Vec<(String, QuestionItem, Takes)> = Vec::new();
    for asked in input["questions"].as_array().into_iter().flatten() {
        let mut question = text(&asked["question"]).ok_or("A question has no text")?;
        // Claude has the answers by the question's text.
        let name = asked["question"].as_str().unwrap_or_default().to_owned();
        if items.iter().any(|(other, ..)| *other == name) {
            return Err("Two questions are the same".into());
        }
        let takes = match asked["kind"].as_str().unwrap_or("choice") {
            "choice" | "text" => Takes::Words,
            "number" => {
                let range = Range::of(asked, ["min", "max", "step"]);
                let unit = text(&asked["unit"]).map_or(String::new(), |unit| format!(", {unit}"));
                question += &format!("\n({}{unit})", range.says());
                Takes::Number(range)
            }
            other => return Err(format!("A question of the kind {other} is not known")),
        };
        let options = match &asked["options"] {
            Value::Null => Vec::new(),
            options => serde_json::from_value(options.clone())
                .map_err(|_| "Its options can't be read".to_owned())?,
        };
        let item = QuestionItem {
            id: String::new(),
            question,
            header: text(&asked["header"]),
            options,
            multi: asked["multiSelect"] == true,
            recommended: None,
            custom: true,
        };
        items.push((name, item, takes));
    }
    Ok(Card {
        shown: Shown::questions(&plain(request_id), items)?,
        asked: Some(input.clone()),
    })
}

/// The card of an MCP server's form.
pub(super) fn form(request_id: &str, request: &Value) -> Card {
    let form = Form {
        server: &request["mcp_server_name"],
        message: &request["message"],
        mode: &request["mode"],
        url: &request["url"],
        schema: &request["requested_schema"],
        order: &request["property_order"],
    };
    Card {
        shown: shown(&plain(request_id), &form),
        asked: None,
    }
}

impl Card {
    pub(super) fn question(&self) -> &Question {
        &self.shown.question
    }

    /// Whether an MCP server asks, not Claude.
    pub(super) fn is_form(&self) -> bool {
        self.asked.is_none()
    }

    /// The owner's answers as Claude takes them; none where one is not what its item takes.
    pub(super) fn answered(&self, answers: &[Answer]) -> Option<Value> {
        let Some(input) = &self.asked else {
            return self.shown.answered(answers);
        };
        let (mut said, notes) = self.shown.said(answers)?;
        let mut input = input.clone();
        // A number is told as it was typed too.
        for value in said.values_mut().filter(|value| !value.is_string()) {
            *value = json!(value.to_string());
        }
        input["answers"] = Value::Object(said);
        if !notes.is_empty() {
            let notes = notes.into_iter();
            input["annotations"] = notes
                .map(|(name, note)| (name, json!({"notes": note})))
                .collect();
        }
        Some(json!({"behavior": "allow", "updatedInput": input}))
    }

    /// The owner dismissed it: a question ends the turn, as in the terminal.
    pub(super) fn dismissed(&self) -> Value {
        match self.asked {
            Some(_) => json!({"behavior": "deny", "message": DISMISSED, "interrupt": true}),
            None => declined(),
        }
    }
}
