//! What agy asks the owner: whether a call may run, its questions, a form, and the plan it stops at,
//! each answered once. Nothing here is allowed but by the owner's answer.

use super::tail::{Tail, calls};
use super::work::Work;
use super::{Desk, answer};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use vendetta_harness::edits::key_of;
use vendetta_harness::native::Approval;
use vendetta_keeper::asks::{approval, argument, one_line};
use vendetta_keeper::forms::{self, Card, Takes};
use vendetta_keeper::wire::{Settlement, fitting};
use vendetta_keeper::{MAX_APPROVALS_BYTES, nonce};
use vendetta_protocol::relayed::{MAX_ALWAYS, MAX_PLAN_BYTES};
use vendetta_protocol::{Answer, QuestionItem, QuestionOption};

const APPROVED: &str = "I approve the plan. Go on with it.";
const PLAN: &str = "implementation_plan.md";
const WARNING: &str = "agy.security.warning";
/// The longest reason a card takes, and the end of one that was longer.
const MAX_REASON: usize = 300;
const CUT: &str = " … (cut)";
const UNREADABLE: &str = "Antigravity warned about this call, in a form that can't be shown";
const UNKNOWN: &str = "Antigravity warned about this call; its words can't be shown any more";

/// The options agy offers with a call, by the id each is answered with.
#[derive(Clone, Default)]
struct Options {
    allow: Value,
    deny: Value,
    always: Value,
}

enum Asks {
    Call(Box<Approval>, Options),
    /// The agent's own questions, with the form agy made of them.
    Questions(Card, Value),
    Form(Card),
    /// A plan its turn ended with: agy itself waits for nothing.
    Plan(Box<Approval>),
}

struct Open {
    /// agy's id of the request.
    request: Value,
    /// agy's id of the call.
    call: String,
    asks: Asks,
}

#[derive(Default)]
pub(super) struct Asked {
    /// Oldest first.
    open: Vec<Open>,
    /// What the keeper before had open, until agy answers this one.
    earlier: Vec<Value>,
    /// The turn wrote a plan it asks the owner about.
    planned: bool,
    shown: bool,
}

/// agy's answer to a call: the option of the owner's.
fn picked(option: &Value) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option}})
}

/// A call nobody decided on, which does not run.
fn undecided() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

/// Whether `call` is a sub-agent's, which works on though the turn that made it ended.
fn of_subagent(call: &str) -> bool {
    call.contains(':')
}

/// Tells agy of what it asked that nobody decided on it.
fn leave(desk: &mut Desk, open: &Open) {
    match open.asks {
        Asks::Call(..) => desk.out.push(answer(&open.request, undecided())),
        // agy waits for none.
        Asks::Plan(_) => {}
        _ => desk.out.push(answer(&open.request, forms::declined())),
    }
}

impl Asked {
    /// Whether agy waits for an answer.
    pub(super) fn waits(&self) -> bool {
        let asks = |open: &Open| !matches!(open.asks, Asks::Plan(_));
        !self.earlier.is_empty() || self.open.iter().any(asks)
    }

    /// Whether a question or a form waits.
    pub(super) fn questions(&self) -> bool {
        let mut open = self.open.iter();
        open.any(|open| matches!(open.asks, Asks::Questions(..) | Asks::Form(_)))
    }

    /// Tells what is open; `work` knows the name each call has in the history.
    pub(super) fn show(&mut self, desk: &mut Desk, work: &Work) {
        if self.open.is_empty() && !self.shown {
            return;
        }
        self.shown = !self.open.is_empty();
        let named = |open: &Open| work.row_of(&open.call).map(key_of);
        let card = self.open.iter().find_map(|open| match &open.asks {
            Asks::Questions(card, _) => Some((card, named(open))),
            // A form names none: the worker lets only the owner answer that one.
            Asks::Form(card) => Some((card, None)),
            _ => None,
        });
        let calls = self.open.iter().filter_map(|open| match &open.asks {
            Asks::Call(shown, _) | Asks::Plan(shown) => Some(Approval {
                call: named(open),
                ..(**shown).clone()
            }),
            _ => None,
        });
        let taken = card.as_ref();
        let taken = taken.and_then(|(card, _)| serde_json::to_vec(&card.question).ok());
        let left = MAX_APPROVALS_BYTES.saturating_sub(taken.map_or(0, |said| said.len()));
        let snapshot = desk.snapshot();
        snapshot.approvals = fitting(calls, left);
        snapshot.question = card.as_ref().map(|(card, _)| card.question.clone());
        snapshot.question_call = card.and_then(|(_, call)| call);
    }

    /// agy asks whether a call may run.
    pub(super) fn permission(&mut self, desk: &mut Desk, line: &Value) {
        let params = &line["params"];
        let tool = &params["toolCall"];
        let offered = || params["options"].as_array().into_iter().flatten();
        let of = |kind: &str| offered().find(|option| option["kind"] == kind);
        let id = |option: Option<&Value>| option.map_or(Value::Null, |one| one["optionId"].clone());
        let mut options = Options {
            allow: id(of("allow_once")),
            deny: id(of("reject_once")),
            always: Value::Null,
        };
        let input = match tool["args"].is_object() {
            true => &tool["args"],
            false => &tool["rawInput"],
        };
        let mut always = None;
        for option in offered().filter(|option| option["kind"] == "allow_always") {
            if let Some(says) = says_whole(option) {
                (options.always, always) = (option["optionId"].clone(), Some(says));
                break;
            }
        }
        let call = tool["toolCallId"].as_str().unwrap_or_default();
        let name = tool["name"].as_str().or(tool["title"].as_str());
        let once = of("allow_once").unwrap_or(&Value::Null);
        let warned = reason([params, tool, once]);
        let asks = card(name.unwrap_or_default(), input, &options).map(|mut shown| {
            shown.always = always;
            shown.reason = warned;
            shown.agent = of_subagent(call).then(|| "Sub-agent".to_owned());
            shown
        });
        match asks.filter(|shown| shown.validate().is_ok()) {
            Some(shown) => self.open.push(Open {
                request: line["id"].clone(),
                call: call.to_owned(),
                asks: Asks::Call(Box::new(shown), options),
            }),
            None => desk.out.push(answer(&line["id"], undecided())),
        }
    }

    /// agy asks for a form, which its agent's questions are too.
    pub(super) fn form(&mut self, desk: &mut Desk, line: &Value) {
        let params = &line["params"];
        let Ok(id) = nonce() else {
            return desk.out.push(answer(&line["id"], forms::declined()));
        };
        let schema = &params["requestedSchema"];
        let asks = match questions(&id, schema) {
            Some(card) => Asks::Questions(card, schema["properties"].clone()),
            None => Asks::Form(forms::form(
                &id,
                &forms::Form {
                    server: &json!("Antigravity"),
                    message: &params["message"],
                    mode: &params["mode"],
                    url: &params["url"],
                    schema,
                    order: &Value::Null,
                },
            )),
        };
        self.open.push(Open {
            request: line["id"].clone(),
            call: params["toolCallId"].as_str().unwrap_or_default().to_owned(),
            asks,
        });
    }

    /// agy told more of `call`: what it asked about it is settled once it runs or ended.
    pub(super) fn went_on(&mut self, desk: &mut Desk, call: &str, status: &str) {
        let on = matches!(status, "in_progress" | "completed" | "failed");
        if on && !call.is_empty() {
            self.leave(desk, |other| other == call);
        }
    }

    /// Closes what agy asked about the calls `which` names, undecided.
    fn leave(&mut self, desk: &mut Desk, which: impl Fn(&str) -> bool) {
        for open in self.open.extract_if(.., |open| which(&open.call)) {
            leave(desk, &open);
        }
        let named = |asked: &Value| which(asked["call"].as_str().unwrap_or_default());
        for asked in self.earlier.extract_if(.., |asked| named(asked)) {
            let said = match asked["allow"].is_null() {
                true => forms::declined(),
                false => undecided(),
            };
            desk.out.push(answer(&asked["request"], said));
        }
    }

    /// Whether the call `update` tells of wrote a plan for the owner.
    pub(super) fn wrote(&mut self, update: &Value) {
        let input = &update["args"];
        let path = input["Path"].as_str().or(input["TargetFile"].as_str());
        let plan = path.is_some_and(|path| Path::new(path).ends_with(PLAN));
        self.planned |= plan && input["ArtifactMetadata"]["RequestFeedback"] == true;
    }

    /// A turn ended: with a plan it wrote, that is what it asks. A sub-agent's request stays the
    /// owner's to answer.
    pub(super) fn ended(&mut self, desk: &mut Desk, whole: bool, tail: &Tail) {
        self.leave(desk, |call| !of_subagent(call));
        if std::mem::take(&mut self.planned) && whole {
            self.plan(tail);
        }
    }

    fn plan(&mut self, tail: &Tail) {
        let read = || {
            let path = tail.folder()?.join(PLAN);
            let bytes = vendetta_safe_fs::read_regular_bytes(&path, MAX_PLAN_BYTES as u64).ok()?;
            let plan = String::from_utf8(bytes).ok()?;
            let shown = approval(nonce().ok()?, "Plan", &Value::Null, None);
            let shown = Approval {
                input: BTreeMap::new(),
                full: BTreeMap::new(),
                whole: false,
                plan: Some(argument(&json!(plan))),
                ..shown
            };
            (!plan.trim().is_empty() && shown.validate().is_ok()).then_some(shown)
        };
        // One too long to show stands in the conversation, and a message answers it.
        self.open.extend(read().map(|shown| Open {
            request: Value::Null,
            call: String::new(),
            asks: Asks::Plan(Box::new(shown)),
        }));
    }

    /// The owner goes on with a message: a plan waits no longer.
    pub(super) fn passed(&mut self) {
        self.planned = false;
        self.open.retain(|open| !matches!(open.asks, Asks::Plan(_)));
    }

    /// The turn is stopped: nothing it asked is decided.
    pub(super) fn stopped(&mut self, desk: &mut Desk) {
        self.leave(desk, |_| true);
    }

    /// The owner's answer to a question or a form.
    pub(super) fn answer(&mut self, desk: &mut Desk, command: &Value) {
        let id = &command["question_id"];
        let at = self.open.iter().position(|open| match &open.asks {
            Asks::Questions(card, _) | Asks::Form(card) => *id == card.question.id,
            _ => false,
        });
        let Some(at) = at else {
            return desk.refuse("That question is no longer open.");
        };
        let answers: Option<Vec<Answer>> = serde_json::from_value(command["answers"].clone()).ok();
        let said = match (&self.open[at].asks, command["cancel"] == true) {
            (_, true) => Some(forms::declined()),
            (Asks::Questions(card, fields), _) => {
                answers.and_then(|answers| answered(card, fields, &answers))
            }
            (Asks::Form(card), _) => answers.and_then(|answers| card.answered(&answers)),
            _ => None,
        };
        // It stays open, for another answer.
        let Some(said) = said else {
            return desk.host.finish(Settlement::Invalid, None, None);
        };
        let open = self.open.remove(at);
        desk.out.push(answer(&open.request, said));
        desk.host.finish(Settlement::Accepted, None, None);
    }

    /// The owner's answer to a call or a plan, and what is to be said to the agent for it.
    pub(super) fn approve(
        &mut self,
        desk: &mut Desk,
        work: &Work,
        command: &Value,
    ) -> Option<String> {
        let id = &command["approval_id"];
        let at = self.open.iter().position(|open| match &open.asks {
            Asks::Call(shown, _) | Asks::Plan(shown) => *id == shown.id,
            _ => false,
        });
        let Some(at) = at else {
            desk.refuse("That permission dialog is no longer open.");
            return None;
        };
        let open = self.open.remove(at);
        let allowed = command["allow"] == true;
        let words = command["words"].as_str().map(str::trim).unwrap_or_default();
        let says = match open.asks {
            Asks::Call(shown, options) => {
                let option = match (allowed, command["always"] == true) {
                    (true, true) if !options.always.is_null() => options.always,
                    (true, _) => options.allow,
                    (false, _) => options.deny,
                };
                desk.out.push(answer(&open.request, picked(&option)));
                let subagent = shown.agent.is_some();
                let call = work.row_of(&open.call).unwrap_or(&open.call).to_owned();
                desk.host.dialog_ended(call, shown.tool, allowed, subagent);
                None
            }
            _ if allowed => Some(APPROVED.to_owned()),
            _ => (!words.is_empty()).then(|| words.to_owned()),
        };
        desk.host.finish(Settlement::Accepted, None, None);
        says
    }

    /// Ids alone, and whether a plan waits, which is a file.
    pub(super) fn noted(&self) -> Value {
        let open = self.open.iter().filter_map(|open| {
            Some(match &open.asks {
                Asks::Call(shown, options) => json!({"request": open.request, "call": open.call,
                    "allow": options.allow, "deny": options.deny, "agent": shown.agent,
                    "warned": shown.reason.is_some()}),
                Asks::Plan(_) => return None,
                _ => json!({"request": open.request, "call": open.call}),
            })
        });
        let open: Vec<_> = open.chain(self.earlier.iter().cloned()).collect();
        let plan = self.open.iter();
        let plan = plan.filter(|open| matches!(open.asks, Asks::Plan(_)));
        json!({"open": open, "planned": self.planned, "plan": plan.count() > 0})
    }

    pub(super) fn restore(&mut self, noted: &Value, tail: &Tail) {
        self.planned = noted["planned"] == true;
        self.earlier = noted["open"].as_array().cloned().unwrap_or_default();
        if noted["plan"] == true {
            self.plan(tail);
        }
    }

    /// agy answered this keeper: what waits is shown again, from the call's row, or else can only
    /// be declined.
    pub(super) fn rejoined(&mut self, desk: &mut Desk, work: &Work, rows: &mut Tail) {
        let earlier = std::mem::take(&mut self.earlier);
        if earlier.is_empty() {
            return;
        }
        let rows = rows.read();
        let made: Vec<_> = rows.iter().flat_map(|row| calls(&row.value)).collect();
        for asked in earlier {
            let call = asked["call"].as_str().unwrap_or_default().to_owned();
            let request = asked["request"].clone();
            if asked["allow"].is_null() {
                // What a form asked is gone with the keeper that had it.
                let shape = json!({"requestedSchema": null, "toolCallId": call, "mode": "gone"});
                self.form(desk, &json!({"id": request, "params": shape}));
                continue;
            }
            let options = Options {
                allow: asked["allow"].clone(),
                deny: asked["deny"].clone(),
                always: Value::Null,
            };
            let row = made
                .iter()
                .find(|made| work.row_of(&call) == Some(&made.id));
            let shown = row.and_then(|row| card(&row.name, &row.input, &options));
            match shown {
                Some(mut shown) => {
                    shown.agent = asked["agent"].as_str().map(str::to_owned);
                    shown.reason = (asked["warned"] == true).then(|| UNKNOWN.to_owned());
                    self.open.push(Open {
                        request,
                        call,
                        asks: Asks::Call(Box::new(shown), options),
                    });
                }
                None => desk.out.push(answer(&request, undecided())),
            }
        }
    }
}

/// The card of a call; none for one that can't be shown or answered.
fn card(tool: &str, input: &Value, options: &Options) -> Option<Approval> {
    let answerable = !options.allow.is_null() && !options.deny.is_null();
    if !answerable || !input.is_object() {
        return None;
    }
    let shown = approval(nonce().ok()?, &one_line(tool, 128), input, None);
    // agy takes no words with a refusal.
    let shown = Approval {
        words: false,
        ..shown
    };
    shown.validate().is_ok().then_some(shown)
}

/// agy's own warning about what it offers, in one line; an error where it has one of another shape.
fn warning(of: &Value) -> Result<Option<String>, ()> {
    let warning = &of["_meta"][WARNING];
    if warning.is_null() {
        return Ok(None);
    }
    let said = [&warning["title"], &warning["message"]];
    let said: Vec<_> = said.into_iter().filter_map(forms::text).collect();
    let said = said.join(": ").replace(char::is_control, " ");
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    if said.is_empty() {
        Err(())
    } else {
        Ok(Some(said))
    }
}

/// Every warning of agy's about a call, for its card: whole, or marked as cut.
fn reason<const N: usize>(of: [&Value; N]) -> Option<String> {
    let mut all: Vec<String> = Vec::new();
    for one in of {
        let said = warning(one).unwrap_or_else(|()| Some(UNREADABLE.to_owned()));
        all.extend(said.filter(|said| !all.contains(said)));
    }
    let said = all.join(" · ");
    if said.chars().count() > MAX_REASON {
        let kept = said.chars().take(MAX_REASON - CUT.chars().count());
        return Some(kept.chain(CUT.chars()).collect());
    }
    (!said.is_empty()).then_some(said)
}

/// What an "always" of agy's allows, where its text says it whole: it quotes what it is for.
fn says_whole(option: &Value) -> Option<String> {
    let name = forms::text(&option["name"])?;
    let (_, quoted) = name.split_once('\'')?;
    let (what, _) = quoted.rsplit_once('\'')?;
    let cut = what.trim().is_empty() || name.contains('…') || name.contains("...");
    let warned = warning(option).ok()?;
    let warned = warned.map_or(String::new(), |said| format!(". Antigravity warns: {said}"));
    let says = format!("{name}{warned}");
    let fits = says.chars().count() <= MAX_ALWAYS && !says.contains(char::is_control);
    (!cut && fits).then_some(says)
}

/// The place of an item's field, and that of the owner's own words for it.
fn names(at: usize) -> (String, String) {
    (format!("q{}", at + 1), format!("q{}_other", at + 1))
}

/// The options of a question's field, one pick or several.
fn choices(field: &Value) -> Option<Vec<(String, Value)>> {
    match field["type"] == "array" {
        true => forms::choices(&field["items"]),
        false => forms::choices(field),
    }
}

/// The agent's own questions, as agy makes a form of them: `q1`, and `q1_other` for other words.
fn questions(id: &str, schema: &Value) -> Option<Card> {
    let fields = schema["properties"].as_object()?;
    let mut asked = Vec::new();
    let mut known = 0;
    for at in 0.. {
        let (name, other) = names(at);
        let Some(field) = fields.get(&name) else {
            break;
        };
        let custom = fields.contains_key(&other);
        known += 1 + usize::from(custom);
        let options = choices(field)?
            .into_iter()
            .map(|(label, _)| QuestionOption {
                label,
                description: None,
                preview: None,
            });
        let item = QuestionItem {
            id: String::new(),
            question: forms::text(&field["title"])?,
            header: None,
            options: options.collect(),
            multi: field["type"] == "array",
            recommended: None,
            custom,
        };
        asked.push((name, item, Takes::Words));
    }
    if asked.is_empty() || known != fields.len() {
        return None;
    }
    Card::questions(id, asked).ok()
}

/// The owner's answers in agy's fields; none where one is missing.
fn answered(card: &Card, fields: &Value, answers: &[Answer]) -> Option<Value> {
    card.question.validate_answers(answers).ok()?;
    let mut content = Map::new();
    for (at, item) in card.question.questions.iter().enumerate() {
        let answer = answers.iter().find(|answer| answer.id == item.id)?;
        let (name, other) = names(at);
        let labels = &answer.selected_options;
        let options = choices(&fields[&name])?;
        let picks = options
            .into_iter()
            .filter(|(label, _)| labels.contains(label));
        let mut picks: Vec<Value> = picks.map(|(_, value)| value).collect();
        let own = [answer.custom_input.as_deref(), answer.note.as_deref()];
        let mut own: Vec<&str> = own.into_iter().flatten().collect();
        if picks.is_empty() && own.is_empty() {
            return None;
        }
        if item.multi {
            content.insert(name, json!(picks));
        } else if own.is_empty() {
            content.insert(name, picks.remove(0));
        } else {
            // agy takes the one or the other.
            own.splice(0..0, labels.iter().map(String::as_str));
        }
        if !own.is_empty() {
            content.insert(other, json!(own.join(". ")));
        }
    }
    Some(json!({"action": "accept", "content": content}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({"type": "object", "properties": {
            "q1": {"type": "string", "title": "Drink?", "oneOf": [
                {"const": "1", "title": "Tea"}, {"const": "2", "title": "Milk"}]},
            "q1_other": {"type": "string", "title": "Other"},
            "q2": {"type": "array", "title": "Extras?", "items": {"anyOf": [
                {"const": "1", "title": "Sugar"}, {"const": "2", "title": "Lemon"}]}},
            "q2_other": {"type": "string", "title": "Other"},
        }})
    }

    fn said(answers: Value) -> Option<Value> {
        let schema = schema();
        let card = questions("00000000000000000000000000000001", &schema).unwrap();
        let answers: Vec<Answer> = serde_json::from_value(answers).unwrap();
        let said = answered(&card, &schema["properties"], &answers)?;
        Some(said["content"].clone())
    }

    #[test]
    fn answers_go_to_their_fields_by_the_options_values() {
        let one = said(json!([
            {"id": "0", "selected_options": ["Milk"]},
            {"id": "1", "selected_options": ["Sugar", "Lemon"], "custom_input": "ice"},
        ]));
        assert_eq!(
            one.unwrap(),
            json!({"q1": "2", "q2": ["1", "2"], "q2_other": "ice"})
        );
        let own = said(json!([
            {"id": "0", "selected_options": [], "custom_input": "water"},
            {"id": "1", "selected_options": ["Lemon"]},
        ]));
        assert_eq!(own.unwrap(), json!({"q1_other": "water", "q2": ["2"]}));
    }

    #[test]
    fn a_pick_with_a_note_is_told_in_words() {
        let said = said(json!([
            {"id": "0", "selected_options": ["Tea"], "note": "green"},
            {"id": "1", "selected_options": ["Lemon"]},
        ]));
        assert_eq!(said.unwrap()["q1_other"], "Tea. green");
    }

    #[test]
    fn a_form_with_other_fields_is_no_question() {
        let mut schema = schema();
        schema["properties"]["name"] = json!({"type": "string"});
        assert!(questions("00000000000000000000000000000001", &schema).is_none());
    }

    #[test]
    fn always_is_offered_only_where_its_text_tells_what_it_allows() {
        let named = |name: &str| says_whole(&json!({"name": name}));
        let whole = "Yes, and always allow in this conversation for commands that start with 'git'";
        assert_eq!(named(whole).as_deref(), Some(whole));
        assert!(named("Always allow").is_none());
        assert!(named("Yes, and always allow access to '/a/very/lo…'").is_none());
        assert!(named("Yes, and always allow access to ''").is_none());
        let risky = json!({"name": whole, "_meta": {WARNING: {"message": "Runs anything"}}});
        assert!(
            says_whole(&risky)
                .unwrap()
                .ends_with("warns: Runs anything")
        );
        let unread = json!({"name": whole, "_meta": {WARNING: ["Runs anything"]}});
        assert!(says_whole(&unread).is_none());
    }

    #[test]
    fn a_warning_is_shown_whole_or_marked_as_cut() {
        let warns = |words: &str| json!({"_meta": {WARNING: {"title": "Risk", "message": words}}});
        let (call, once) = (warns("Runs\nanything"), warns("Reads all"));
        assert_eq!(
            reason([&Value::Null, &call, &once, &call]).as_deref(),
            Some("Risk: Runs anything · Risk: Reads all")
        );
        assert!(reason([&json!({"_meta": {}})]).is_none());
        let cut = reason([&warns(&"word ".repeat(80))]).unwrap();
        assert!(
            cut.chars().count() == MAX_REASON && cut.ends_with(CUT),
            "{cut}"
        );
        let unread = json!({"_meta": {WARNING: "Runs anything"}});
        assert_eq!(reason([&unread]).as_deref(), Some(UNREADABLE));
    }
}
