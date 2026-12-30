//! What a headless Claude asks the owner: whether a tool may run, a plan, questions, an MCP server's
//! form ([`super::forms`]), each answered once; and `/plan`, the permission mode of a chat. Nothing
//! here is allowed but by the owner's answer.

use super::forms::{self, Card};
use super::turns::{plain, waiting};
use super::{Desk, Talk, answer};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, VecDeque};
use vendetta_harness::edits::key_of;
use vendetta_harness::native::{Approval, DialogEnd, MAX_APPROVAL_ARGUMENTS, MAX_APPROVAL_BYTES};
use vendetta_keeper::wire::{Settlement, fitting};
use vendetta_keeper::{MAX_APPROVALS_BYTES, MAX_FATES};
use vendetta_protocol::Answer;
use vendetta_protocol::prompt_lines::{ends_planning, plan_command};
use vendetta_protocol::relayed::MAX_PLAN_BYTES;

const REFUSED: &str =
    "The owner declined this call from Vendetta. Don't make it again unless they ask for it.";
const REJECTED: &str = "The owner rejected this plan from Vendetta. Stay in plan mode, change the plan, and ask for its approval again.";
const UNSHOWN: &str = "Vendetta can't show the owner this call, so it was not run.";
const LONG_PLAN: &str = "Vendetta can't show the owner this plan: it is empty or over 48 KB. Shorten it, then ask for its approval again.";
/// The most sub-agents whose task is remembered.
const MAX_TASKS: usize = 64;

/// What is open, and what its answer needs.
enum Asks {
    /// A call or a plan, its input, and the rules "always allow" saves.
    Call(Box<Approval>, Value, Vec<Value>),
    Card(Card),
}

/// A dialog Claude waits on.
struct Open {
    request: String,
    call: String,
    asks: Asks,
}

#[derive(Default)]
pub(super) struct Asked {
    /// Oldest first.
    open: Vec<Open>,
    /// The forms the keeper before had open, until Claude says whether its turn goes on.
    earlier: Vec<String>,
    /// The sub-agents begun, by id, and the task of each.
    tasks: VecDeque<(String, String)>,
    /// The mode asked for, until Claude answers: its request, and the command that goes on then.
    mode: Option<(String, Value)>,
    /// The last mode that was not planning.
    before: Option<String>,
}

impl Asked {
    /// For the next keeper ([`super`]): the forms open, by request, which Claude does not say
    /// again, and the mode planning goes back to.
    pub(super) fn noted(&self) -> Value {
        let forms = self.open.iter().filter(|open| match &open.asks {
            Asks::Card(card) => card.is_form(),
            Asks::Call(..) => false,
        });
        let forms = forms.map(|open| &open.request).chain(&self.earlier);
        let forms: Vec<_> = forms.collect();
        json!({"forms": forms, "before": self.before})
    }

    pub(super) fn restore(&mut self, noted: &Value) {
        self.before = noted["before"].as_str().map(str::to_owned);
        let forms = noted["forms"].as_array().into_iter().flatten();
        self.earlier = forms
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
    }

    pub(super) fn rejoined(&mut self, desk: &mut Desk, claude: &Value) {
        if let Some(mode) = claude["current_permission_mode"].as_str() {
            self.now(desk, mode);
        }
        let forms = std::mem::take(&mut self.earlier);
        // Its turn is over, and what it waited on with it.
        if claude["session_state"] == "idle" {
            self.open.clear();
            return self.show(desk);
        }
        // What such a form asked is gone, so the owner can only decline it.
        for form in forms {
            self.form(desk, &form, &Value::Null);
        }
    }

    /// A line from Claude. Gives the `/plan` command that Claude has taken, with what follows it as
    /// its text.
    pub(super) fn heard(&mut self, desk: &mut Desk, line: &Value) -> Option<Value> {
        // Answered another way, or its turn was interrupted.
        if line["type"] == "control_cancel_request" {
            self.open.retain(|open| line["request_id"] != open.request);
            self.earlier.retain(|form| line["request_id"] != *form);
            self.show(desk);
        }
        if line["type"] == "system" {
            if let Some(mode) = line["permissionMode"].as_str() {
                self.now(desk, mode);
            }
            if line["subtype"] == "task_started"
                && let (Some(id), Some(task)) =
                    (line["task_id"].as_str(), line["description"].as_str())
            {
                self.tasks.truncate(MAX_TASKS - 1);
                self.tasks.push_front((id.to_owned(), one_line(task, 300)));
            }
        }
        let asked = self.mode.as_ref().map(|(request, _)| request.as_str());
        let answered = answer(line, asked)?;
        let (_, command) = self.mode.take()?;
        if let Ok(response) = answered
            && let Some(mode) = response["mode"].as_str()
        {
            self.now(desk, mode);
        }
        // Late, another command waits by now, or none: that one was told as uncertain.
        if waiting(desk).as_deref() != command["id"].as_str() {
            return None;
        }
        if answered.is_err() {
            desk.refuse("Claude did not change its permission mode. Nothing was sent.");
            return None;
        }
        Some(command)
    }

    fn now(&mut self, desk: &mut Desk, mode: &str) {
        if mode != "plan" {
            self.before = Some(mode.to_owned());
        }
        desk.snapshot().permission_mode = Some(mode.to_owned());
    }

    /// `/plan`, which Claude has in its terminal alone: `/plan` and `/plan WORDS` begin planning,
    /// `/plan off` ends it. Whether `command` is one.
    pub(super) fn plans(&mut self, desk: &mut Desk, command: &Value) -> bool {
        let text = command["text"].as_str().unwrap_or_default();
        let Some(words) = plan_command(text) else {
            return false;
        };
        if words == "open" {
            desk.refuse("/plan open needs a terminal. Nothing was sent.");
            return true;
        }
        let off = ends_planning(text);
        let mode = match off {
            true => self.before.as_deref().unwrap_or("default"),
            false => "plan",
        };
        match desk.ask(json!({"subtype": "set_permission_mode", "mode": mode})) {
            Ok(request) => {
                let mut command = command.clone();
                command["text"] = json!(if off { "" } else { words });
                self.mode = Some((request, command));
            }
            Err(_) => desk.refuse("The permission mode could not be changed. Try again."),
        }
        true
    }

    fn show(&self, desk: &mut Desk) {
        let card = self.open.iter().find_map(|open| match &open.asks {
            Asks::Card(card) => Some((card, &open.call)),
            Asks::Call(..) => None,
        });
        let calls = self.open.iter().filter_map(|open| match &open.asks {
            Asks::Call(shown, ..) => Some((**shown).clone()),
            Asks::Card(_) => None,
        });
        // One answer to the worker holds them all; the rest show as these are answered.
        let taken = card.and_then(|(card, _)| serde_json::to_vec(&card.question).ok());
        let left = MAX_APPROVALS_BYTES.saturating_sub(taken.map_or(0, |said| said.len()));
        let snapshot = desk.snapshot();
        snapshot.approvals = fitting(calls, left);
        snapshot.question = card.map(|(card, _)| card.question.clone());
        // A form names none: the worker lets only the owner answer that one.
        snapshot.question_call = card
            .filter(|(card, _)| !card.is_form())
            .map(|(_, call)| key_of(call));
    }

    /// Whether a question or a form waits.
    pub(super) fn questions(&self) -> bool {
        self.open
            .iter()
            .any(|open| matches!(open.asks, Asks::Card(_)))
    }

    fn opens(&mut self, desk: &mut Desk, request_id: &str, call: &Value, asks: Asks) {
        self.open.push(Open {
            request: request_id.to_owned(),
            call: call.as_str().unwrap_or_default().to_owned(),
            asks,
        });
        self.show(desk);
    }

    fn has(&self, request_id: &str) -> bool {
        self.open.iter().any(|open| open.request == request_id)
    }

    /// Claude asks whether a tool may run.
    pub(super) fn tool(&mut self, desk: &mut Desk, request_id: &str, request: &Value) {
        // Said again to a new keeper that read it already.
        if self.has(request_id) {
            return;
        }
        let tool = request["tool_name"].as_str().unwrap_or_default();
        let input = &request["input"];
        let asks = match tool {
            "AskUserQuestion" => forms::questions(request_id, input).map(Asks::Card).map_err(|why| {
                format!("Vendetta can't show the owner this question. {why}. Put it in your reply and end your turn; they answer with a message.")
            }),
            _ if !input.is_object() => Err(UNSHOWN.to_owned()),
            _ => {
                let agent = request["agent_id"].as_str().map(|id| {
                    let known = self.tasks.iter().find(|(agent, _)| agent == id);
                    let task = known.map(|(_, task)| task.clone());
                    task.filter(|task| !task.is_empty())
                        .unwrap_or_else(|| "Sub-agent".into())
                });
                let mut shown = approval(request_id, tool, request);
                shown.agent = agent;
                let mut rules = Vec::new();
                if tool == "ExitPlanMode" {
                    shown = plan(shown, input);
                } else if let Some((offered, says)) = always(request) {
                    (shown.always, rules) = (Some(says), offered);
                }
                let bytes = shown.plan.as_ref().and_then(|plan| serde_json::to_vec(plan).ok());
                let long = bytes.is_some_and(|bytes| bytes.len() > MAX_PLAN_BYTES);
                if tool == "ExitPlanMode" && (shown.plan.is_none() || long) {
                    Err(LONG_PLAN.to_owned())
                } else if shown.validate().is_err() {
                    Err(UNSHOWN.to_owned())
                } else {
                    Ok(Asks::Call(Box::new(shown), input.clone(), rules))
                }
            }
        };
        match asks {
            Ok(asks) => self.opens(desk, request_id, &request["tool_use_id"], asks),
            Err(message) => {
                desk.reply(request_id, json!({"behavior": "deny", "message": message}));
            }
        }
    }

    /// An MCP server asks for a form.
    pub(super) fn form(&mut self, desk: &mut Desk, request_id: &str, request: &Value) {
        if self.has(request_id) {
            return;
        }
        let card = forms::form(request_id, request);
        // One the worker would not take is no card at all, and Claude does not wait on it.
        if card.question.validate().is_err() {
            return desk.reply(request_id, card.dismissed());
        }
        self.opens(desk, request_id, &Value::Null, Asks::Card(card));
    }

    /// The owner's answer to a question or a form.
    pub(super) fn answer(&mut self, desk: &mut Desk, command: &Value) {
        let id = &command["question_id"];
        let open = self
            .open
            .iter()
            .enumerate()
            .find_map(|(at, open)| match &open.asks {
                Asks::Card(card) if *id == card.question.id => Some((at, card)),
                _ => None,
            });
        let Some((at, card)) = open else {
            return desk.refuse("That question is no longer open.");
        };
        let answers: Option<Vec<Answer>> = serde_json::from_value(command["answers"].clone()).ok();
        let answer = match command["cancel"] == true {
            true => Some(card.dismissed()),
            false => answers.and_then(|answers| card.answered(&answers)),
        };
        // It stays open, for another answer.
        let Some(answer) = answer else {
            return desk.host.finish(Settlement::Invalid, None, None);
        };
        let open = self.open.remove(at);
        desk.reply(&open.request, answer);
        desk.host.finish(Settlement::Accepted, None, None);
        self.show(desk);
    }

    /// The owner's answer to a call or a plan.
    pub(super) fn approve(&mut self, desk: &mut Desk, command: &Value) {
        let id = &command["approval_id"];
        let at = self
            .open
            .iter()
            .position(|open| matches!(&open.asks, Asks::Call(shown, ..) if *id == shown.id));
        let Some(at) = at else {
            return desk.refuse("That permission dialog is no longer open.");
        };
        let open = self.open.remove(at);
        let Asks::Call(shown, mut input, rules) = open.asks else {
            return;
        };
        let allowed = command["allow"] == true;
        let words = command["words"].as_str().map(str::trim).unwrap_or_default();
        let answer = if allowed {
            // The commands a plan asks to run unasked are not on its card, so not approved.
            if shown.plan.is_some()
                && let Some(input) = input.as_object_mut()
            {
                input.remove("allowedPrompts");
            }
            let mut answer = json!({"behavior": "allow", "updatedInput": input});
            if command["always"] == true {
                answer["updatedPermissions"] = json!(rules);
            }
            answer
        } else {
            let message = match (shown.plan.is_some(), words) {
                (true, "") => REJECTED.to_owned(),
                (false, "") => REFUSED.to_owned(),
                (true, words) => format!(
                    "The owner rejected this plan from Vendetta. What they want changed:\n\n{words}"
                ),
                (false, words) => {
                    format!("The owner declined this call from Vendetta. They say:\n\n{words}")
                }
            };
            json!({"behavior": "deny", "message": message})
        };
        desk.reply(&open.request, answer);
        let ends = &mut desk.host.dialog_ends;
        if ends.len() >= MAX_FATES {
            ends.pop_front();
        }
        ends.push_back(DialogEnd {
            call: open.call,
            tool: shown.tool,
            allowed,
            at_ms: chrono::Utc::now().timestamp_millis(),
            subagent: shown.agent.is_some(),
            owner: true,
        });
        desk.host.finish(Settlement::Accepted, None, None);
        self.show(desk);
    }
}

/// `shown` as the plan Claude asks to go on with, whole.
fn plan(shown: Approval, input: &Value) -> Approval {
    Approval {
        input: BTreeMap::new(),
        full: BTreeMap::new(),
        whole: false,
        plan: input["plan"]
            .as_str()
            .filter(|plan| !plan.trim().is_empty())
            .map(|_| argument(&input["plan"])),
        ..shown
    }
}

/// The rules Claude offers to save with an approval, and what they allow and where they are kept.
/// Only those the owner can be told whole; a mode or a folder it offers beside them is left out.
fn always(request: &Value) -> Option<(Vec<Value>, String)> {
    let (mut rules, mut says) = (Vec::new(), Vec::new());
    for offer in request["permission_suggestions"].as_array()? {
        if offer["type"] != "addRules" || offer["behavior"] != "allow" {
            continue;
        }
        let destination = offer["destination"].as_str();
        let kept = match destination {
            Some("session") => "until this agent ends",
            Some("localSettings") => "in this project, saved in .claude/settings.local.json",
            Some("projectSettings") => {
                "for everyone in this project, saved in .claude/settings.json"
            }
            Some("userSettings") => "in every project, saved in your Claude settings",
            _ => continue,
        };
        let named = offer["rules"].as_array()?.iter().map(|rule| {
            let tool = rule["toolName"]
                .as_str()
                .filter(|tool| !tool.trim().is_empty())?;
            match &rule["ruleContent"] {
                Value::Null => Some((json!({"toolName": tool}), format!("every {tool} call"))),
                Value::String(what) if !what.trim().is_empty() => Some((
                    json!({"toolName": tool, "ruleContent": what}),
                    format!("{tool}({what})"),
                )),
                _ => None,
            }
        });
        let Some(named) = named
            .collect::<Option<Vec<_>>>()
            .filter(|all| !all.is_empty())
        else {
            continue;
        };
        let (saved, named): (Vec<_>, Vec<_>) = named.into_iter().unzip();
        says.push(format!("{} {kept}", named.join(", ")));
        // Of what is told alone, whatever else the offer has.
        rules.push(
            json!({"type": "addRules", "behavior": "allow", "destination": destination,
            "rules": saved}),
        );
    }
    let says = says.join("; ");
    let whole = !says.is_empty()
        && says.chars().count() <= vendetta_protocol::relayed::MAX_ALWAYS
        && !says.contains(char::is_control);
    whole.then_some((rules, says))
}

/// `text` as one line of at most `most` characters.
fn one_line(text: &str, most: usize) -> String {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty());
    first
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect()
}

/// An argument as the owner reads it: a text with its lines, anything else as JSON, a control
/// character by its code.
fn argument(value: &Value) -> String {
    let text = match value.as_str() {
        Some(text) => text.replace("\r\n", "\n"),
        None => value.to_string(),
    };
    let mut said = String::with_capacity(text.len());
    for c in text.chars() {
        match c.is_control() && !matches!(c, '\n' | '\t') {
            true => said += &format!("\\x{:02x}", c as u32),
            false => said.push(c),
        }
    }
    said
}

/// Every argument as far as they fit, the shortest first, and whether that is all of them.
fn arguments(input: &Map<String, Value>) -> (BTreeMap<String, String>, bool) {
    let mut said: Vec<_> = input
        .iter()
        .map(|(name, value)| (name, argument(value)))
        .collect();
    said.sort_by_key(|(_, text)| text.len());
    let (mut full, mut whole, mut left) = (BTreeMap::new(), true, MAX_APPROVAL_BYTES);
    for (name, mut text) in said {
        let nameable =
            !name.is_empty() && name.chars().count() <= 64 && !name.contains(char::is_control);
        // Room for the name, and for the mark of a cut.
        let room = left.saturating_sub(name.len());
        if !nameable || full.len() >= MAX_APPROVAL_ARGUMENTS || room <= 3 {
            whole = false;
            continue;
        }
        if text.len() > room {
            whole = false;
            text.truncate(text.floor_char_boundary(room - 3));
            text.push('…');
        }
        left -= name.len() + text.len();
        full.insert(name.clone(), text);
    }
    (full, whole)
}

fn approval(request_id: &str, tool: &str, request: &Value) -> Approval {
    let none = Map::new();
    let input = request["input"].as_object().unwrap_or(&none);
    let (full, whole) = arguments(input);
    let lines = input.iter().filter_map(|(name, value)| {
        let plain = full.contains_key(name);
        Some((
            name.clone(),
            one_line(value.as_str().filter(|_| plain)?, 200),
        ))
    });
    Approval {
        id: plain(request_id),
        tool: tool.to_owned(),
        input: lines.take(16).collect(),
        full,
        whole,
        plan: None,
        reason: request["decision_reason"]
            .as_str()
            .map(|reason| one_line(reason, 300))
            .filter(|reason| !reason.is_empty()),
        agent: None,
        terminal: false,
        always: None,
        words: true,
        call: request["tool_use_id"].as_str().map(key_of),
    }
}
