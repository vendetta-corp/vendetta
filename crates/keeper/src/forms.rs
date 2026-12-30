//! A form the program asks for, such as an MCP server's, and a harness's own questions as the
//! question card every app has, and the owner's answer read back.

use serde_json::{Map, Value, json};
use vendetta_protocol::{Answer, Question, QuestionItem, QuestionOption};

const ACCEPT: &str = "Accept";
const DECLINE: &str = "Decline";
/// What an optional field of a form is answered with where it is to stay out.
const EMPTY: &str = "Leave empty";
/// The most characters of a server's name on a card that shows nothing else of it.
const MAX_SERVER: usize = 100;

/// What the answer to one item becomes.
pub enum Takes {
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

/// The numbers a question takes.
#[derive(Default)]
pub struct Range {
    whole: bool,
    least: Option<f64>,
    most: Option<f64>,
    step: Option<f64>,
    /// JSON Schema `multipleOf` is relative to 0, a question's own step to `least`.
    from_zero: bool,
}

#[derive(PartialEq)]
enum Asked {
    /// The harness's own questions.
    Questions,
    /// A form, its fields by name.
    Form,
    /// A form that only takes a yes or a no.
    Consent,
}

/// A question card, and how its answer goes back.
pub struct Card {
    pub question: Question,
    /// By the place of each item: what it is called where it goes, and what it takes.
    items: Vec<(String, Takes)>,
    asked: Asked,
}

/// The words in `value`, where it has any.
pub fn text(value: &Value) -> Option<String> {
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
    pub fn of(field: &Value, [least, most, step]: [&str; 3]) -> Self {
        Self {
            whole: field["type"] == "integer",
            least: field[least].as_f64(),
            most: field[most].as_f64(),
            step: field[step].as_f64().filter(|step| *step > 0.0),
            from_zero: step == "multipleOf",
        }
    }

    /// What it takes, in words.
    pub fn says(&self) -> String {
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

/// The options of a field that has them: each one's label and value.
pub fn choices(field: &Value) -> Option<Vec<(String, Value)>> {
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

/// A form as the program asks for it, each part as its line has it.
pub struct Form<'a> {
    /// Who asks.
    pub server: &'a Value,
    pub message: &'a Value,
    /// `form` where it is none, or `url`.
    pub mode: &'a Value,
    pub url: &'a Value,
    pub schema: &'a Value,
    /// The names of its fields as the server wrote them, where known.
    pub order: &'a Value,
}

/// The card of `form`, whose id is `id`. One with a field no app can show says so, and can only be
/// declined: neither the program nor the server takes a reason.
pub fn form(id: &str, form: &Form) -> Card {
    let server = text(form.server).unwrap_or_else(|| "An MCP server".into());
    let message = text(form.message).unwrap_or_else(|| format!("{server} asks"));
    shown(id, form, &server, &message)
        .filter(|card| card.question.validate().is_ok())
        .unwrap_or_else(|| {
            let server: String = server.chars().take(MAX_SERVER).collect();
            let message = format!("{server} asks");
            let no = "Vendetta can't show this form, so it can only be declined.";
            consent(id, &server, &message, no.into(), &[DECLINE])
        })
}

/// `fields` under what the server says, as a card.
fn card(
    id: &str,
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
    Card {
        question: Question {
            id: id.to_owned(),
            questions,
        },
        items,
        asked,
    }
}

/// A card that takes one of `options` alone.
fn consent(id: &str, server: &str, message: &str, question: String, options: &[&str]) -> Card {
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
    card(id, server, message, fields, Asked::Consent)
}

/// The form as the server asks it; none for one no app can show.
fn shown(id: &str, form: &Form, server: &str, message: &str) -> Option<Card> {
    let consent = |question, options: &[&str]| consent(id, server, message, question, options);
    let schema = form.schema;
    let fields = schema["properties"].as_object();
    match (form.mode.as_str().unwrap_or("form"), fields) {
        ("url", _) => text(form.url).map(|url| {
            consent(
                format!("Open this address, then accept:\n{url}"),
                &[ACCEPT, DECLINE],
            )
        }),
        ("form", Some(fields)) if fields.is_empty() => {
            Some(consent(String::new(), &[ACCEPT, DECLINE]))
        }
        ("form", Some(fields)) => {
            // As the server wrote them, where known.
            let order = form.order.as_array().into_iter().flatten();
            let mut names: Vec<&str> = order.filter_map(Value::as_str).collect();
            names.retain(|name| fields.contains_key(*name));
            names.extend(fields.keys().map(String::as_str).filter(|name| {
                !form
                    .order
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
            items.map(|items| card(id, server, message, items, Asked::Form))
        }
        _ => None,
    }
}

impl Card {
    /// The harness's own questions, each with the name its answer goes back under; the card has
    /// the id `id`. Why there can be none, else.
    pub fn questions(id: &str, asked: Vec<(String, QuestionItem, Takes)>) -> Result<Self, String> {
        let (mut questions, mut items) = (Vec::new(), Vec::new());
        for (at, (name, mut item, takes)) in asked.into_iter().enumerate() {
            item.id = at.to_string();
            questions.push(item);
            items.push((name, takes));
        }
        let question = Question {
            id: id.to_owned(),
            questions,
        };
        question.validate().map_err(|error| error.to_string())?;
        Ok(Self {
            question,
            items,
            asked: Asked::Questions,
        })
    }

    /// Whether it is a form, not the harness's own questions.
    pub fn is_form(&self) -> bool {
        self.asked != Asked::Questions
    }

    /// What the owner's answers give, by name, and their notes; none where one is not what its
    /// item takes.
    pub fn said(&self, answers: &[Answer]) -> Option<(Map<String, Value>, Map<String, Value>)> {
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
                notes.insert(name.clone(), json!(note));
            }
            if self.is_form() && picked.iter().any(|label| label == EMPTY) {
                if picked.len() > 1 {
                    return None;
                }
                continue;
            }
            let value = match takes {
                // The owner's own last.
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
        Some((said, notes))
    }

    /// The owner's answers to a form, as MCP has them.
    pub fn answered(&self, answers: &[Answer]) -> Option<Value> {
        let (said, _) = self.said(answers)?;
        Some(match self.asked {
            Asked::Consent if said.values().any(|value| value == ACCEPT) => {
                json!({"action": "accept", "content": {}})
            }
            Asked::Consent => declined(),
            Asked::Form | Asked::Questions => json!({"action": "accept", "content": said}),
        })
    }
}

/// A form nobody answers, as MCP has it.
pub fn declined() -> Value {
    json!({"action": "decline"})
}

fn within(size: usize, least: Option<u64>, most: Option<u64>) -> bool {
    let size = size as u64;
    least.is_none_or(|least| size >= least) && most.is_none_or(|most| size <= most)
}
