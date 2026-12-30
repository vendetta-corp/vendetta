//! What a headless Claude asks the owner: whether a tool may run, a plan, questions, an MCP server's
//! form ([`super::forms`]), each answered once; and `/plan`, the permission mode of a chat. Nothing
//! here is allowed but by the owner's answer, or by their setting for one kind ([`super::removals`]).

use super::forms::{self, Card};
use super::removals::{self, Check};
use super::turns::plain;
use super::{Desk, Talk, answer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::time::Instant;
use vendetta_harness::edits::key_of;
use vendetta_harness::native::Approval;
use vendetta_keeper::asks::{approval, argument, one_line};
use vendetta_keeper::wire::{Settlement, fitting};
use vendetta_keeper::{MAX_APPROVALS_BYTES, nonce};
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
    /// The owner turned Claude's removal checks off for this Claude.
    removals_off: bool,
    /// Claude said at the start of this turn what it loaded, and no mod was in it.
    unmodded: bool,
    /// The removal checks held until Claude says whether that counts.
    checks: Vec<Check>,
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
        json!({"forms": forms, "before": self.before, "removals_off": self.removals_off})
    }

    pub(super) fn removals(&mut self, off: bool) {
        self.removals_off = off;
    }

    pub(super) fn restore(&mut self, noted: &Value) {
        self.before = noted["before"].as_str().map(str::to_owned);
        self.removals_off = noted["removals_off"] == true;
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
            self.checks
                .retain(|check| line["request_id"] != check.request_id);
            self.show(desk);
        }
        if line["type"] == "system" {
            if let Some(mode) = line["permissionMode"].as_str() {
                self.now(desk, mode);
            }
            if line["subtype"] == "init" {
                self.unmodded = self.removals_off && removals::unmodded(&line["plugins"]);
            }
            if line["subtype"] == "task_started"
                && let (Some(id), Some(task)) =
                    (line["task_id"].as_str(), line["description"].as_str())
            {
                self.tasks.truncate(MAX_TASKS - 1);
                self.tasks.push_front((id.to_owned(), one_line(task, 300)));
            }
        }
        // Mods load between turns.
        if line["type"] == "result" {
            self.unmodded = false;
        }
        self.check(desk, line);
        let asked = self.mode.as_ref().map(|(request, _)| request.as_str());
        let answered = answer(line, asked)?;
        let (_, command) = self.mode.take()?;
        if let Ok(response) = answered
            && let Some(mode) = response["mode"].as_str()
        {
            self.now(desk, mode);
        }
        // Late, another command waits by now, or none: that one was told as uncertain.
        if desk.waiting() != command["id"].as_str() {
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
        let taken = card.and_then(|(card, _)| serde_json::to_vec(card.question()).ok());
        let left = MAX_APPROVALS_BYTES.saturating_sub(taken.map_or(0, |said| said.len()));
        let snapshot = desk.snapshot();
        snapshot.approvals = fitting(calls, left);
        snapshot.question = card.map(|(card, _)| card.question().clone());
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
            || self.held().any(|held| held == request_id)
    }

    /// The requests whose answer Claude's settings decide first.
    pub(super) fn held(&self) -> impl Iterator<Item = &str> {
        self.checks.iter().map(|check| check.request_id.as_str())
    }

    /// Whether Claude's removal checks are off now: with no mod, in no other mode, nor on the way to one.
    fn unchecked(&self, desk: &mut Desk) -> bool {
        self.removals_off
            && self.unmodded
            && self.mode.is_none()
            && desk.snapshot().permission_mode.as_deref() == Some("bypassPermissions")
    }

    /// What `line` settles of the checks held: the call runs, or the owner is asked.
    fn check(&mut self, desk: &mut Desk, line: &Value) {
        let mut checks = self.checks.iter_mut().enumerate();
        let settled = checks.find_map(|(at, check)| Some((at, check.heard(line)?)));
        let Some((at, may_run)) = settled else { return };
        let Check {
            request_id,
            mut request,
            ..
        } = self.checks.remove(at);
        if may_run && self.unchecked(desk) {
            let input = request["input"].take();
            desk.reply(
                &request_id,
                json!({"behavior": "allow", "updatedInput": input}),
            );
        } else {
            self.shows(desk, &request_id, &request);
        }
    }

    /// Asks the owner where Claude did not say in time. Whether anything changed.
    pub(super) fn tick(&mut self, desk: &mut Desk, now: Instant) -> bool {
        let late: Vec<_> = self
            .checks
            .extract_if(.., |held| held.overdue(now))
            .collect();
        for check in &late {
            self.shows(desk, &check.request_id, &check.request);
        }
        !late.is_empty()
    }

    /// Claude asks whether a tool may run.
    pub(super) fn tool(&mut self, desk: &mut Desk, request_id: &str, request: &Value) {
        // Said again to a new keeper that read it already.
        if self.has(request_id) {
            return;
        }
        if self.unchecked(desk)
            && removals::asks(request)
            && let Ok(check) = Check::begin(desk, request_id, request)
        {
            return self.checks.push(check);
        }
        self.shows(desk, request_id, request);
    }

    /// Puts what Claude asks before the owner.
    fn shows(&mut self, desk: &mut Desk, request_id: &str, request: &Value) {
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
                let call = request["tool_use_id"].as_str();
                let mut shown = approval(plain(request_id), tool, input, call);
                shown.reason = request["decision_reason"]
                    .as_str()
                    .map(|reason| one_line(reason, 300))
                    .filter(|reason| !reason.is_empty());
                shown.agent = agent;
                let mut rules = Vec::new();
                if tool == "ExitPlanMode" {
                    shown = plan(shown, input);
                } else if let Some((offered, says)) = always(request) {
                    (shown.always, rules) = (Some(says), offered);
                }
                if tool == "ExitPlanMode" && shown.plan.is_none() {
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
        if card.question().validate().is_err() {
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
                Asks::Card(card) if *id == card.question().id => Some((at, card)),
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
        let allowed = command["allow"] == true;
        if allowed && self.asks_again(desk, at) {
            return;
        }
        let open = self.open.remove(at);
        let Asks::Call(shown, mut input, rules) = open.asks else {
            return;
        };
        let words = command["words"].as_str().map(str::trim).unwrap_or_default();
        let answer = if allowed {
            if let (Some(approved), Some(input)) = (&shown.plan, input.as_object_mut()) {
                // The commands it asks to run unasked are not on its card, so not approved.
                input.remove("allowedPrompts");
                // Claude goes on with the text given here only where it is not the one it asked
                // with; else it reads the plan's file again.
                let end = if input["plan"] == **approved {
                    "\n"
                } else {
                    ""
                };
                input.insert("plan".into(), json!(format!("{approved}{end}")));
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
        let subagent = shown.agent.is_some();
        (desk.host).dialog_ended(open.call, shown.tool, allowed, subagent);
        desk.host.finish(Settlement::Accepted, None, None);
        self.show(desk);
    }

    /// Whether the plan open `at` is in its file as another one than its card shows, and not
    /// approved so: the owner is asked about that one instead.
    fn asks_again(&mut self, desk: &mut Desk, at: usize) -> bool {
        let Asks::Call(shown, input, _) = &mut self.open[at].asks else {
            return false;
        };
        let written = match &shown.plan {
            Some(_) => json!(input["planFilePath"].as_str().and_then(written)),
            None => return false,
        };
        if written.is_null() || shown.plan.as_ref() == Some(&argument(&written)) {
            return false;
        }
        shown.plan = showable(&written);
        match nonce() {
            Ok(id) if shown.plan.is_some() => shown.id = id,
            _ => {
                let open = self.open.remove(at);
                desk.reply(
                    &open.request,
                    json!({"behavior": "deny", "message": LONG_PLAN}),
                );
            }
        }
        // Without words, as where a terminal shows it: the card before reads as over.
        desk.host.finish(Settlement::Rejected, None, None);
        self.show(desk);
        true
    }
}

/// What the plan's file at `path` has now, empty where that can't be read; none without a file.
fn written(path: &str) -> Option<String> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path);
    let file = match opened {
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        opened => opened.ok(),
    };
    let mut bytes = Vec::new();
    if let Some(file) = file.filter(|file| file.metadata().is_ok_and(|about| about.is_file())) {
        // Line ends may be shown shorter: more than this is too long either way.
        let most = 2 * MAX_PLAN_BYTES as u64 + 1;
        if file.take(most).read_to_end(&mut bytes).is_err() {
            bytes.clear();
        }
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A plan as its card shows it; none where it is empty or too long for one.
fn showable(plan: &Value) -> Option<String> {
    plan.as_str().filter(|plan| !plan.trim().is_empty())?;
    let shown = argument(plan);
    let bytes = serde_json::to_vec(&shown).ok()?;
    (bytes.len() <= MAX_PLAN_BYTES).then_some(shown)
}

/// `shown` as the plan Claude asks to go on with, whole.
fn plan(shown: Approval, input: &Value) -> Approval {
    Approval {
        input: BTreeMap::new(),
        full: BTreeMap::new(),
        whole: false,
        plan: showable(&input["plan"]),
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
