//! Claude's questions and an MCP server's form as the question card every app has, and the owner's
//! answer as Claude takes it.

use super::turns::plain;
use serde_json::{Map, Value, json};
use vendetta_protocol::{Answer, Question, QuestionItem, QuestionOption};

const ACCEPT: &str = "Accept";
const DECLINE: &str = "Decline";
/// What an optional field of a form is answered with where it is to stay out.
const EMPTY: &str = "Leave empty";
/// The most characters of a server's name on a card that shows nothing else of it.
const MAX_SERVER: usize = 100;
const DISMISSED: &str = "The owner dismissed the question from Vendetta without an answer.";

/// What the answer to one item becomes.
enum Takes {
    /// The labels picked, and any words of the owner's own.
    Words,
    /// The value of the option picked, by label.
    One(Vec<(String, Value)>),
    /// Those of all picked, at least and at most so many.
    Many(Vec<(String, Value)>, Option<u64>, Option<u64>),
    /// Text of at least and at most so many characters.
    Text(Option<u64>, Option<u64>),
    Number(Range),
}

#[derive(Default)]
struct Range {
    whole: bool,
    least: Option<f64>,
    most: Option<f64>,
    step: Option<f64>,
    /// JSON Schema `multipleOf` is relative to 0; `AskUserQuestion` `step` is relative to `least`.
    from_zero: bool,
}

enum Asked {
    /// `AskUserQuestion`, by its input.
    Tool(Value),
    /// A form, its fields by name.
    Form,
    /// A form that only takes a yes or a no.
    Consent,
}

/// A question card, and how its answer goes back.
pub(super) struct Card {
    pub(super) question: Question,
    /// By the place of each item: what it is called where it goes, and what it takes.
    items: Vec<(String, Takes)>,
    asked: Asked,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn option(label: &str) -> QuestionOption {
    QuestionOption {
        label: label.into(),
        description: None,
        preview: None,
    }
}

impl Range {
    fn of(field: &Value, [least, most, step]: [&str; 3]) -> Self {
        Self {
            whole: field["type"] == "integer",
            least: field[least].as_f64(),
            most: field[most].as_f64(),
            step: field[step].as_f64().filter(|step| *step > 0.0),
            from_zero: step == "multipleOf",
        }
    }

    /// What it takes, in words.
    fn says(&self) -> String {
        let mut said = vec![
            if self.whole {
                "a whole number"
            } else {
                "a number"
            }
            .to_owned(),
        ];
        said.extend(self.least.map(|least| format!("from {least}")));
        said.extend(self.most.map(|most| format!("up to {most}")));
        said.extend(self.step.map(|step| format!("in steps of {step}")));
        said.join(" ")
    }

    fn read(&self, said: &str) -> Option<Value> {
        let number: f64 = said.trim().parse().ok().filter(|n: &f64| n.is_finite())?;
        let base = if self.from_zero {
            0.0
        } else {
            self.least.unwrap_or(0.0)
        };
        let steps = (number - base) / self.step.unwrap_or(1.0);
        let fits = self.least.is_none_or(|least| number >= least)
            && self.most.is_none_or(|most| number <= most)
            && (self.step.is_none() || (steps - steps.round()).abs() < 1e-9)
            && (!self.whole || number.fract() == 0.0);
        // A whole number is one in JSON too.
        let whole = number.fract() == 0.0 && number.abs() < 9e15;
        fits.then(|| match whole {
            true => json!(number as i64),
            false => json!(number),
        })
    }
}

/// The card of an `AskUserQuestion`, or why there can be none.
pub(super) fn questions(request_id: &str, input: &Value) -> Result<Card, String> {
    let (mut questions, mut items) = (Vec::new(), Vec::new());
    for asked in input["questions"].as_array().into_iter().flatten() {
        let mut question = text(&asked["question"]).ok_or("A question has no text")?;
        // Claude has the answers by the question's text.
        let name = asked["question"].as_str().unwrap_or_default().to_owned();
        if items.iter().any(|(other, _)| *other == name) {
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
        questions.push(QuestionItem {
            id: questions.len().to_string(),
            question,
            header: text(&asked["header"]),
            options,
            multi: asked["multiSelect"] == true,
            recommended: None,
            custom: true,
        });
        items.push((name, takes));
    }
    let question = Question {
        id: plain(request_id),
        questions,
    };
    question.validate().map_err(|error| error.to_string())?;
    Ok(Card {
        question,
        items,
        asked: Asked::Tool(input.clone()),
    })
}

/// The options of a field that has them: each one's label and value.
fn choices(field: &Value) -> Option<Vec<(String, Value)>> {
    let titled = field["oneOf"].as_array().or(field["anyOf"].as_array());
    if let Some(titled) = titled {
        return titled
            .iter()
            .map(|one| {
                let value = one.get("const")?;
                Some((text(&one["title"]).or_else(|| text(value))?, value.clone()))
            })
            .collect();
    }
    let names = &field["enumNames"];
    let values = field["enum"].as_array()?.iter().enumerate();
    values
        .map(|(at, value)| Some((text(&names[at]).or_else(|| text(value))?, value.clone())))
        .collect()
}

/// A form's field as an item of the card; none for one no app can show.
fn field(name: &str, field: &Value, required: bool) -> Option<(QuestionItem, Takes)> {
    let mut question = text(&field["title"]).unwrap_or_else(|| name.to_owned());
    if let Some(more) = text(&field["description"]) {
        question += &format!("\n{more}");
    }
    let size = |least: &str, most: &str| (field[least].as_u64(), field[most].as_u64());
    let takes = match field["type"].as_str()? {
        "boolean" => Takes::One(vec![
            ("Yes".into(), json!(true)),
            ("No".into(), json!(false)),
        ]),
        "array" => {
            let (least, most) = size("minItems", "maxItems");
            Takes::Many(choices(&field["items"])?, least, most)
        }
        "string" => match choices(field) {
            Some(choices) => Takes::One(choices),
            None if ["enum", "oneOf", "anyOf"]
                .iter()
                .any(|key| !field[key].is_null()) =>
            {
                return None;
            }
            None => {
                let (least, most) = size("minLength", "maxLength");
                let mut hints: Vec<String> = text(&field["format"]).into_iter().collect();
                hints.extend(least.map(|least| format!("at least {least} characters")));
                hints.extend(most.map(|most| format!("at most {most} characters")));
                if !hints.is_empty() {
                    question += &format!("\n({})", hints.join(", "));
                }
                Takes::Text(least, most)
            }
        },
        "number" | "integer" => {
            let range = Range::of(field, ["minimum", "maximum", "multipleOf"]);
            question += &format!("\n({})", range.says());
            Takes::Number(range)
        }
        _ => return None,
    };
    let (mut options, mut recommended) = (Vec::new(), None);
    if let Takes::One(choices) | Takes::Many(choices, ..) = &takes {
        options = choices.iter().map(|(label, _)| option(label)).collect();
        recommended = choices
            .iter()
            .position(|(_, value)| *value == field["default"]);
    }
    if !required {
        options.push(option(EMPTY));
    }
    let item = QuestionItem {
        id: String::new(),
        question,
        header: None,
        options,
        multi: matches!(takes, Takes::Many(..)),
        recommended,
        custom: matches!(takes, Takes::Text(..) | Takes::Number(_)),
    };
    Some((item, takes))
}

/// The card of an MCP server's form. One with a field no app can show says so, and can only be
/// declined: neither Claude nor the server takes a reason.
pub(super) fn form(request_id: &str, request: &Value) -> Card {
    let server = text(&request["mcp_server_name"]).unwrap_or_else(|| "An MCP server".into());
    let message = text(&request["message"]).unwrap_or_else(|| format!("{server} asks"));
    shown(request_id, request, &server, &message)
        .filter(|card| card.question.validate().is_ok())
        .unwrap_or_else(|| {
            let server: String = server.chars().take(MAX_SERVER).collect();
            let message = format!("{server} asks");
            let no = "Vendetta can't show this form, so it can only be declined.";
            consent(request_id, &server, &message, no.into(), &[DECLINE])
        })
}

/// `fields` under what the server says, as a card.
fn card(
    request_id: &str,
    server: &str,
    message: &str,
    mut fields: Vec<(String, QuestionItem, Takes)>,
    asked: Asked,
) -> Card {
    for (at, (_, item, _)) in fields.iter_mut().enumerate() {
        item.id = at.to_string();
        item.header = Some(server.to_owned());
    }
    let first = &mut fields[0].1.question;
    *first = [message, first.as_str()].join("\n\n").trim_end().to_owned();
    let mut questions = Vec::new();
    let mut items = Vec::new();
    for (name, item, takes) in fields {
        questions.push(item);
        items.push((name, takes));
    }
    let id = plain(request_id);
    Card {
        question: Question { id, questions },
        items,
        asked,
    }
}

/// A card that takes one of `options` alone.
fn consent(
    request_id: &str,
    server: &str,
    message: &str,
    question: String,
    options: &[&str],
) -> Card {
    let item = QuestionItem {
        id: String::new(),
        question,
        header: None,
        options: options.iter().map(|label| option(label)).collect(),
        multi: false,
        recommended: None,
        custom: false,
    };
    let fields = vec![(String::new(), item, Takes::Words)];
    card(request_id, server, message, fields, Asked::Consent)
}

/// The form as the server asks it; none for one no app can show.
fn shown(request_id: &str, request: &Value, server: &str, message: &str) -> Option<Card> {
    let consent =
        |question, options: &[&str]| consent(request_id, server, message, question, options);
    let schema = &request["requested_schema"];
    let fields = schema["properties"].as_object();
    match (request["mode"].as_str().unwrap_or("form"), fields) {
        ("url", _) => text(&request["url"]).map(|url| {
            consent(
                format!("Open this address, then accept:\n{url}"),
                &[ACCEPT, DECLINE],
            )
        }),
        ("form", Some(fields)) if fields.is_empty() => {
            Some(consent(String::new(), &[ACCEPT, DECLINE]))
        }
        ("form", Some(fields)) => {
            // As the server wrote them, where Claude says so.
            let order = request["property_order"].as_array().into_iter().flatten();
            let mut names: Vec<&str> = order.filter_map(Value::as_str).collect();
            names.retain(|name| fields.contains_key(*name));
            names.extend(fields.keys().map(String::as_str).filter(|name| {
                !request["property_order"]
                    .as_array()
                    .is_some_and(|order| order.iter().any(|one| one == name))
            }));
            let needed = |name: &str| {
                let required = schema["required"].as_array();
                required.is_some_and(|all| all.iter().any(|one| one == name))
            };
            let items: Option<Vec<_>> = names
                .into_iter()
                .map(|name| {
                    let (item, takes) = field(name, &fields[name], needed(name))?;
                    Some((name.to_owned(), item, takes))
                })
                .collect();
            items.map(|items| card(request_id, server, message, items, Asked::Form))
        }
        _ => None,
    }
}

impl Card {
    /// Whether an MCP server asks, not Claude.
    pub(super) fn is_form(&self) -> bool {
        !matches!(self.asked, Asked::Tool(_))
    }

    /// The owner's answers as Claude takes them; none where one is not what its item takes.
    pub(super) fn answered(&self, answers: &[Answer]) -> Option<Value> {
        self.question.validate_answers(answers).ok()?;
        let mut said = Map::new();
        let mut notes = Map::new();
        for (item, (name, takes)) in self.question.questions.iter().zip(&self.items) {
            let answer = answers.iter().find(|answer| answer.id == item.id)?;
            let (picked, own) = (&answer.selected_options, answer.custom_input.as_deref());
            // None of a list is an answer, where the list may be empty.
            if picked.is_empty() && own.is_none() && !matches!(takes, Takes::Many(..)) {
                return None;
            }
            if let Some(note) = &answer.note {
                notes.insert(name.clone(), json!({"notes": note}));
            }
            if self.is_form() && picked.iter().any(|label| label == EMPTY) {
                if picked.len() > 1 {
                    return None;
                }
                continue;
            }
            let value = match takes {
                // Joined as Claude joins them, the owner's own last.
                Takes::Words => {
                    let all = picked.iter().map(String::as_str).chain(own);
                    json!(all.collect::<Vec<_>>().join(", "))
                }
                Takes::One(choices) => {
                    let (_, value) = choices.iter().find(|(label, _)| picked.contains(label))?;
                    value.clone()
                }
                Takes::Many(choices, least, most) => {
                    let values = choices.iter().filter(|(label, _)| picked.contains(label));
                    let values: Vec<_> = values.map(|(_, value)| value.clone()).collect();
                    within(values.len(), *least, *most).then_some(json!(values))?
                }
                Takes::Text(least, most) => {
                    let own = own?;
                    within(own.chars().count(), *least, *most).then_some(json!(own))?
                }
                Takes::Number(range) => range.read(own?)?,
            };
            said.insert(name.clone(), value);
        }
        Some(match &self.asked {
            Asked::Form => json!({"action": "accept", "content": said}),
            Asked::Consent if said.values().any(|value| value == ACCEPT) => {
                json!({"action": "accept", "content": {}})
            }
            Asked::Consent => json!({"action": "decline"}),
            Asked::Tool(input) => {
                let mut input = input.clone();
                // A number is told as it was typed too.
                for value in said.values_mut().filter(|value| !value.is_string()) {
                    *value = json!(value.to_string());
                }
                input["answers"] = Value::Object(said);
                if !notes.is_empty() {
                    input["annotations"] = Value::Object(notes);
                }
                json!({"behavior": "allow", "updatedInput": input})
            }
        })
    }

    /// The owner dismissed it: a question ends the turn, as in the terminal.
    pub(super) fn dismissed(&self) -> Value {
        match self.asked {
            Asked::Tool(_) => json!({"behavior": "deny", "message": DISMISSED, "interrupt": true}),
            Asked::Form | Asked::Consent => json!({"action": "decline"}),
        }
    }
}

fn within(size: usize, least: Option<u64>, most: Option<u64>) -> bool {
    let size = size as u64;
    least.is_none_or(|least| size >= least) && most.is_none_or(|most| size <= most)
}
