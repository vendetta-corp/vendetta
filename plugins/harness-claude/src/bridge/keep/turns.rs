//! Turns and messages: what is given to a headless Claude, under which id, and what became of it.

use super::super::side::Told;
use super::super::wire::transcript;
use super::{Desk, Talk, answer};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;
use vendetta_harness::native::{Delivery, ModelSwitch, StoredRow};
use vendetta_harness::wire::{MAX_COMMANDS, MAX_DESCRIPTION_CHARS, Reported, valid_name};
use vendetta_harness_claude::{Switch, only_in_terminal, switch_said};
use vendetta_keeper::MAX_FATES;
use vendetta_keeper::given::{Given, choice};
use vendetta_keeper::wire::Settlement;
use vendetta_protocol::prompt_lines::plan_command;

/// How long one given at rest has to begin before it is told as waiting: Claude may just have
/// begun a turn of its own.
const BEGINS: Duration = Duration::from_millis(300);
/// How long a command has to end, for its answer, before it is told as begun.
const ENDS: Duration = Duration::from_secs(1);
/// What Claude says of a command it has only in a terminal.
const NOT_HERE: &str = "isn't available in this environment.";

/// A command id, 32 hex digits, as the UUID Claude takes, and back ([`plain`]).
pub(super) fn dashed(id: &str) -> String {
    let part = |from: usize, to: usize| id.get(from..to).unwrap_or_default();
    [
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32),
    ]
    .join("-")
}
pub(super) fn plain(uuid: &str) -> String {
    uuid.replace('-', "")
}

#[derive(Default)]
pub(super) struct Turns {
    /// The messages given to this Claude, by command id, oldest first, and what became of each.
    given: Given,
    /// Those of them Claude has not said it has: given again when they come again, as Claude runs
    /// one it knows by its id only once.
    unsure: Vec<String>,
    /// The ids its transcript has from before this process: one given then is not given again.
    earlier: HashSet<u128>,
    /// The commands Claude said it takes, without their slash.
    commands: HashSet<String>,
    /// What Claude was asked and has not answered.
    asked: Vec<Asked>,
    /// The commands among the messages that have not ended.
    slashes: Vec<Slash>,
    /// The command Claude carries out.
    now: Option<String>,
    /// The last one given while Claude was at rest: it begins at once.
    at_once: Option<String>,
    /// A turn goes on, since Claude named what it works with.
    in_turn: bool,
    /// The last turn has its result, no failure, and Claude began no other since.
    done: bool,
    /// The messages the turn that runs, or ran last, began with or took since.
    has: Vec<String>,
    /// That turn has its result: the next message begins another.
    over: bool,
    /// The messages whose words the next one's row begins with.
    merged: Vec<String>,
    /// The conversation has a name, or one is on its way.
    pub(super) named: bool,
    /// Whether a non-slash prompt was already submitted in this session.
    prompted: bool,
    /// The `--name` given for a new conversation, sent via `rename_session` once `initialize`
    /// succeeds.
    initial_name: Option<String>,
}

struct Slash {
    id: String,
    /// What a `/model` or an `/effort` is to change, and to what.
    sets: Option<(&'static str, String)>,
}

impl Slash {
    fn new(id: String, text: &str) -> Self {
        let sets = choice(text).map(|(what, to)| (what, to.to_owned()));
        Self { id, sets }
    }

    /// For the next keeper: a name alone, never other words typed there.
    fn noted(&self) -> Value {
        let name = |to: &&(_, String)| to.1.len() <= 100 && !to.1.contains(char::is_whitespace);
        json!(self.sets.as_ref().filter(name))
    }

    fn restored(id: String, noted: &Value) -> Self {
        let to = noted[1].as_str().unwrap_or_default();
        let what = noted[0].as_str().unwrap_or_default();
        Self::new(id, &format!("/{what} {to}"))
    }
}

/// A request on its way to Claude.
struct Asked {
    request: String,
    /// The worker's command it is for.
    command: Option<String>,
    what: Ask,
}

enum Ask {
    /// To end the turn, for Send now of a message when one is named.
    Stop(Option<String>),
    /// To give this message back; `again` when the keeper before this one had asked.
    Withdraw { id: String, again: bool },
    /// For a title, else the conversation gets this one.
    Title(String),
}

impl Turns {
    pub(super) fn new(earlier: HashSet<u128>, initial_name: Option<String>) -> Self {
        Self {
            earlier,
            named: initial_name.is_some(),
            initial_name,
            ..Self::default()
        }
    }

    /// For the next keeper ([`super`]): the messages not read yet, whether Claude has each and
    /// whether it was asked for it back, the command it carries out, and what is known of the turn.
    pub(super) fn noted(&self) -> Value {
        let slash = |id: &str| self.slashes.iter().find(|slash| slash.id == id);
        let messages: Value = (self.unread().into_iter())
            .map(|id| {
                json!({"id": id, "sure": !self.unsure.contains(&id), "back": self.asked_back(&id),
                    "slash": slash(&id).is_some(), "sets": slash(&id).map(Slash::noted)})
            })
            .collect();
        let now = self.now.as_deref().and_then(slash);
        let now = now.map(|slash| json!({"id": slash.id, "sets": slash.noted()}));
        json!({"messages": messages, "now": now, "named": self.named,
            "has": self.has, "over": self.over})
    }

    fn asked_back(&self, id: &str) -> bool {
        let mut asked = self.asked.iter();
        asked.any(|ask| matches!(&ask.what, Ask::Withdraw { id: back, .. } if back == id))
    }

    /// The messages given and not read.
    pub(super) fn unread(&self) -> Vec<String> {
        self.given.unread().map(str::to_owned).collect()
    }

    /// Whether Claude has a message it has not begun.
    pub(super) fn waits(&self) -> bool {
        self.unread().iter().any(|id| !self.unsure.contains(id))
    }

    /// Whether what `command` names is not what runs: that began with it alone, or goes on after it,
    /// and nothing that Claude has may begin another by now.
    pub(super) fn is_other(&self, command: &Value, runs: bool) -> bool {
        let is = |turn| self.has == [turn] && !(self.over && (!runs || !self.unread().is_empty()));
        command["turn"].as_str().is_some_and(|turn| !is(turn))
    }

    pub(super) fn restore(&mut self, desk: &mut Desk, noted: &Value) {
        self.named = noted["named"] == true;
        self.has = serde_json::from_value(noted["has"].clone()).unwrap_or_default();
        self.over = noted["over"] == true;
        if let Some(id) = noted["now"]["id"].as_str() {
            self.given.note(id.to_owned(), Delivery::Read);
            let slash = Slash::restored(id.to_owned(), &noted["now"]["sets"]);
            self.carries_out(desk, slash);
        }
        for message in noted["messages"].as_array().into_iter().flatten() {
            let Some(id) = message["id"].as_str().map(str::to_owned) else {
                continue;
            };
            if message["sure"] != true {
                self.unsure.push(id.clone());
            }
            self.given.note(id.clone(), Delivery::Waiting);
            if message["slash"] == true {
                let slash = Slash::restored(id.clone(), &message["sets"]);
                self.slashes.push(slash);
            }
            if self.in_transcript(&id) {
                self.has(&id);
                self.read(desk, id);
            } else if message["back"] == true {
                let _ = self.ask_back(desk, id, true);
            }
        }
    }

    pub(super) fn rejoined(&mut self, desk: &mut Desk, claude: &Value) {
        self.in_turn = claude["session_state"] != "idle";
        // At rest it holds no message, so those it had are read, but for one it was asked to give
        // back. One it never said it has may not have reached it.
        if !self.in_turn {
            for id in self.unread() {
                if !self.unsure.contains(&id) && !self.asked_back(&id) {
                    self.read(desk, id);
                }
            }
            // Nor does it carry out a command.
            let unread = self.unread();
            self.slashes.retain(|slash| unread.contains(&slash.id));
            self.now = None;
            if let Some(switch) = &mut desk.snapshot().switch {
                switch.running = false;
            }
        }
    }

    fn read(&mut self, desk: &mut Desk, id: String) {
        self.settled(desk, id, Delivery::Read);
    }

    fn settled(&mut self, desk: &mut Desk, id: String, now: Delivery) {
        self.unsure.retain(|unsure| *unsure != id);
        self.given.became(&id, now);
        desk.host.report(id, now);
    }

    /// The turn that runs has the message `id`.
    fn has(&mut self, id: &str) {
        if std::mem::take(&mut self.over) {
            self.has.clear();
        }
        self.has.push(id.to_owned());
    }

    fn in_transcript(&self, id: &str) -> bool {
        u128::from_str_radix(id, 16).is_ok_and(|id| self.earlier.contains(&id))
    }

    /// Claude's answer to the first request.
    pub(super) fn opened(&mut self, desk: &mut Desk, response: &Value) {
        self.takes(desk, &response["commands"]);
        if let Some(title) = self.initial_name.take() {
            self.named = true;
            desk.snapshot().title = Some(Some(title.clone()));
            let _ = desk.ask(json!({"subtype": "rename_session", "title": title}));
        }
    }

    /// Whether the last turn is over, though Claude may not have said that it rests.
    pub(super) fn done(&self) -> bool {
        self.done
    }

    /// The commands Claude takes now, which the apps list.
    fn takes(&mut self, desk: &mut Desk, commands: &Value) {
        let commands = || commands.as_array().into_iter().flatten();
        self.commands = commands()
            .flat_map(|command| {
                let aliases = command["aliases"].as_array().into_iter().flatten();
                std::iter::once(&command["name"]).chain(aliases)
            })
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
        let shown = commands().filter_map(|command| {
            let name = command["name"].as_str().filter(|name| valid_name(name))?;
            let said = command["description"].as_str().unwrap_or_default();
            let ending = command["descriptionEnding"].as_str().unwrap_or_default();
            let said = said.strip_suffix(ending).unwrap_or(said);
            let source = match command["source"].as_str() {
                _ if command["builtin"] == true => "builtin",
                Some(source @ ("builtin" | "plugin" | "mcp")) => source,
                // Which of the owner's files it is, its reader finds.
                _ => "user",
            };
            Some(Reported {
                name: name.to_owned(),
                description: said.chars().take(MAX_DESCRIPTION_CHARS).collect(),
                source: source.to_owned(),
            })
        });
        desk.host.commands = Some(shown.take(MAX_COMMANDS).collect());
    }

    pub(super) fn heard(&mut self, desk: &mut Desk, line: &Value) -> Option<Switch> {
        let mut asked = self.asked.iter();
        if let Some(at) = asked.position(|asked| answer(line, Some(&asked.request)).is_some()) {
            let asked = self.asked.remove(at);
            self.told(desk, asked, line);
        }
        match line["type"].as_str().unwrap_or_default() {
            "system" => self.system(desk, line),
            "command_lifecycle" => self.became(desk, line),
            // Said back as the transcript stores it, under the id it was given by.
            "user" if line["isReplay"] == true => {
                let uuid = line["uuid"].as_str().unwrap_or_default();
                let id = plain(uuid);
                if self.given.fate(&id).is_none() {
                    self.earlier.extend(u128::from_str_radix(&id, 16));
                    return None;
                }
                let rows = &mut desk.host.rows;
                if !rows.iter().any(|row| row.id == id) {
                    self.merged.push(id.clone());
                    // Of several that begin a turn together, the last is said within it, and its row
                    // has them all.
                    if self.in_turn {
                        for (part, id) in (0..).zip(self.merged.drain(..)) {
                            if rows.len() >= MAX_FATES {
                                rows.pop_front();
                            }
                            let row = uuid.to_owned();
                            rows.push_back(StoredRow { id, row, part });
                        }
                    }
                }
                // All it says of one that a keeper gave it before.
                self.began(desk, id);
            }
            "result" => {
                (self.in_turn, self.over) = (false, true);
                self.done = line["is_error"] != true;
                if self.now.is_some() && line["num_turns"] == 0 {
                    return self.answered(desk, line["result"].as_str().unwrap_or_default());
                }
            }
            _ => {}
        }
        None
    }

    fn system(&mut self, desk: &mut Desk, line: &Value) {
        match line["subtype"].as_str().unwrap_or_default() {
            "session_state_changed" => {
                let running = line["state"] != "idle";
                // The line's own id names the turn it began.
                if running && !desk.running {
                    self.done = false;
                    desk.snapshot().turn = line["uuid"].as_str().map(str::to_owned);
                }
                desk.running = running;
                if !running {
                    self.in_turn = false;
                    compacting(desk, false);
                }
            }
            // Each turn begins with it.
            "init" => (self.in_turn, self.done) = (true, false),
            "status" => compacting(desk, line["status"] == "compacting"),
            "commands_changed" => self.takes(desk, &line["commands"]),
            "session_title_changed" => {
                let title = line["title"]
                    .as_str()
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_owned);
                if title.is_some() {
                    self.named = true;
                    self.asked.retain(|ask| !matches!(ask.what, Ask::Title(_)));
                }
                desk.snapshot().title = Some(title);
            }
            _ => {}
        }
    }

    /// What the command under way answered, which no turn of the model's did.
    fn answered(&mut self, desk: &mut Desk, said: &str) -> Option<Switch> {
        let switched = switch_said(said);
        let slash = self
            .slashes
            .iter()
            .find(|s| Some(&s.id) == self.now.as_ref());
        let sets = slash.and_then(|slash| slash.sets.clone());
        // Claude says it otherwise than any other effort.
        let kept = sets.is_some() && switched.is_none() && !said.starts_with("Ultracode ");
        if let Some(switch) = &mut desk.snapshot().switch
            && Some(&switch.id) == self.now.as_ref()
        {
            switch.running = false;
            if let (false, Some(("model", model))) = (kept, sets) {
                switch.took = Some(model);
            }
        }
        if self.now.is_some() && self.now.as_deref() == desk.waiting() {
            let status = match kept || said.trim_end().ends_with(NOT_HERE) {
                true => Settlement::Rejected,
                false => Settlement::Accepted,
            };
            let said = Some(said.to_owned());
            desk.host.finish(status, Some(Delivery::Read), said);
        }
        switched
    }

    /// Claude answered what it was `asked` with `line`.
    fn told(&mut self, desk: &mut Desk, asked: Asked, line: &Value) {
        let answer = answer(line, Some(&asked.request)).and_then(Result::ok);
        let status = match asked.what {
            Ask::Stop(now) => match (answer, now) {
                (None, _) => Settlement::Rejected,
                (Some(said), Some(now)) => {
                    let mut left = said["still_queued"].as_array().into_iter().flatten();
                    // The turn took it before it ended. Taken back first, it could not be given
                    // again: Claude passes over an id it had.
                    let taken = said["still_queued"].is_array()
                        && !left.any(|id| id.as_str().map(plain).as_ref() == Some(&now));
                    match taken {
                        true => Settlement::ReadAndStopped,
                        false => Settlement::Accepted,
                    }
                }
                _ => Settlement::Accepted,
            },
            Ask::Withdraw { id, again } => {
                let back = answer.map(|said| said["cancelled"] == true);
                let waits = self
                    .given
                    .fate(&id)
                    .is_some_and(|fate| fate == Delivery::Waiting);
                // Asked twice, the first time may have got it back: only one it read is stored.
                let back = back.map(|back| {
                    back || again && waits && {
                        self.earlier = earlier(&desk.host.identity.session_id);
                        !self.in_transcript(&id)
                    }
                });
                match back {
                    Some(true) => self.settled(desk, id, Delivery::Cancelled),
                    Some(false) if again && waits => self.read(desk, id),
                    _ => {}
                }
                match back {
                    Some(true) => Settlement::Accepted,
                    Some(false) => Settlement::Rejected,
                    None => Settlement::Uncertain,
                }
            }
            Ask::Title(other) => {
                let title = answer
                    .as_ref()
                    .and_then(|said| said["title"].as_str())
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .unwrap_or(&other);
                desk.snapshot().title = Some(Some(title.to_owned()));
                let _ = desk.ask(json!({"subtype": "rename_session", "title": title}));
                return;
            }
        };
        // Late, another command waits by now, or none.
        if asked.command.is_some() && asked.command.as_deref() == desk.waiting() {
            desk.host.finish(status, None, None);
        }
    }

    /// Asks Claude `request`, for the worker's command that waits unless it is for a title.
    fn ask(&mut self, desk: &mut Desk, request: Value, what: Ask) -> anyhow::Result<()> {
        let request = desk.ask(request)?;
        let command = desk.waiting().filter(|_| !matches!(what, Ask::Title(_)));
        let command = command.map(str::to_owned);
        self.asked.push(Asked {
            request,
            command,
            what,
        });
        Ok(())
    }

    fn ask_back(&mut self, desk: &mut Desk, id: String, again: bool) -> anyhow::Result<()> {
        let request = json!({"subtype": "cancel_async_message", "message_uuid": dashed(&id)});
        self.ask(desk, request, Ask::Withdraw { id, again })
    }

    /// What Claude says became of a message: `queued` is given, `started` read.
    fn became(&mut self, desk: &mut Desk, line: &Value) {
        let id = plain(line["command_uuid"].as_str().unwrap_or_default());
        let state = line["state"].as_str().unwrap_or_default();
        // Any other says nothing of it.
        if !matches!(state, "queued" | "started" | "completed" | "cancelled") {
            return;
        }
        self.unsure.retain(|unsure| *unsure != id);
        let Some(fate) = self.given.fate(&id) else {
            return;
        };
        match state {
            // Claude may say it once more of one it began.
            "queued" if fate == Delivery::Waiting => {
                desk.host.report(id.clone(), fate);
                if self.at_once.as_ref() == Some(&id) {
                    desk.within(&id, BEGINS);
                } else {
                    desk.settles(&id, fate);
                }
            }
            "started" => self.began(desk, id),
            state @ ("completed" | "cancelled") => {
                if fate == Delivery::Waiting {
                    let now = match state {
                        "cancelled" => Delivery::Cancelled,
                        _ => Delivery::Read,
                    };
                    self.settled(desk, id.clone(), now);
                }
                self.now.take_if(|now| *now == id);
                self.slashes.retain(|slash| slash.id != id);
                let fate = self.given.fate(&id).unwrap_or(fate);
                desk.settles(&id, fate);
            }
            _ => {}
        }
    }

    /// Claude has read the message, or carries out the command.
    fn began(&mut self, desk: &mut Desk, id: String) {
        if self
            .given
            .fate(&id)
            .is_none_or(|fate| fate != Delivery::Waiting)
        {
            return;
        }
        self.has(&id);
        self.read(desk, id.clone());
        self.done = false;
        if let Some(at) = self.slashes.iter().position(|slash| slash.id == id) {
            desk.within(&id, ENDS);
            let slash = self.slashes.remove(at);
            self.carries_out(desk, slash);
        } else {
            desk.settles(&id, Delivery::Read);
        }
    }

    fn carries_out(&mut self, desk: &mut Desk, slash: Slash) {
        if matches!(slash.sets, Some(("model", _))) {
            let took = desk.snapshot().switch.take().and_then(|was| was.took);
            desk.snapshot().switch = Some(ModelSwitch {
                id: slash.id.clone(),
                running: true,
                took,
            });
        }
        self.now = Some(slash.id.clone());
        self.slashes.push(slash);
    }

    /// Settles a message whose time is up by what is known of it: whether anything is.
    pub(super) fn overdue(&mut self, desk: &mut Desk) -> bool {
        let known = desk.waiting().map(str::to_owned);
        let known = known.filter(|id| !self.unsure.contains(id));
        let fate = known.and_then(|id| self.given.fate(&id));
        if let Some(fate) = fate {
            desk.host.finish(Settlement::Accepted, Some(fate), None);
        }
        fate.is_some()
    }

    /// Why `text` is not given to Claude as it is now: a sentence for the owner.
    fn refuses(&self, text: &str) -> Option<String> {
        if text.starts_with('!') {
            return Some("An agent without a terminal runs no `!` commands. Ask for the command in words, or start the message with something else.".into());
        }
        let word = text.split_whitespace().next()?.strip_prefix('/')?;
        // It would give the conversation another id, as a regular agent refuses it too.
        if matches!(word, "clear" | "new" | "reset") {
            return Some(format!(
                "/{word} starts another conversation, which only a terminal can do. Create a new agent instead. Nothing was sent."
            ));
        }
        // Any other word is no command: a path, or words that only begin with a slash.
        (!self.commands.contains(word) && only_in_terminal(word))
            .then(|| format!("Claude has no /{word} without a terminal. Nothing was sent."))
    }

    /// Has Claude name a conversation that has no name, from its first message or, for a manager,
    /// from its owner's first request: it does so by itself only in a terminal.
    fn name(&mut self, desk: &mut Desk, text: &str, naming: &Value) {
        let from = naming["from"].as_str();
        let first = !self.prompted && self.earlier.is_empty();
        if self.named || naming == "none" || from.is_none() && !first {
            return;
        }
        self.named = true;
        if !self.earlier.is_empty() && has_title(&desk.host.identity.session_id) {
            return;
        }
        let from = from.unwrap_or(text);
        let about: String = from.chars().take(4000).collect();
        let request = json!({"subtype": "generate_session_title", "description": about});
        let _ = self.ask(desk, request, Ask::Title(short_title(from)));
    }

    /// Whether `command` is a message this Claude was given.
    pub(super) fn had(&mut self, command: &Value) -> bool {
        self.given
            .fate(command["id"].as_str().unwrap_or_default())
            .is_some()
    }

    /// `/plan` is done: the message that came with it goes now.
    pub(super) fn planned(&mut self, desk: &mut Desk, command: &Value) {
        if command["text"] != "" {
            return self.submit(desk, command);
        }
        let id = command["id"].as_str().unwrap_or_default().to_owned();
        self.given.note(id.clone(), Delivery::Read);
        desk.host
            .finish(Settlement::Accepted, Some(Delivery::Read), None);
        desk.host.report(id, Delivery::Read);
    }

    pub(super) fn submit(&mut self, desk: &mut Desk, command: &Value) {
        let id = command["id"].as_str().unwrap_or_default().to_owned();
        let text = command["text"].as_str().unwrap_or_default();
        // One that comes again is told how it stands, never run.
        let known = self.given.fate(&id);
        if let Some(fate) = known.filter(|_| !self.unsure.contains(&id)) {
            // Its answer is still to come.
            if self.now.as_ref() == Some(&id) {
                return desk.within(&id, ENDS);
            }
            return desk.host.finish(Settlement::Accepted, Some(fate), None);
        }
        // Claude may have taken it where no keeper heard that.
        if known.is_some() {
            self.earlier.extend(earlier(&desk.host.identity.session_id));
        }
        let uuid = dashed(&id);
        let session = desk.host.identity.session_id.clone();
        if self.in_transcript(&id) {
            match known {
                Some(_) => self.read(desk, id),
                None => self.given.note(id, Delivery::Read),
            }
            return desk
                .host
                .finish(Settlement::Accepted, Some(Delivery::Read), None);
        }
        // Planning began at the first try of it.
        let planned = plan_command(text).filter(|_| known.is_some());
        let text = planned.unwrap_or(text).trim_start();
        if known.is_none()
            && let Some(why) = self.refuses(text)
        {
            return desk.refuse(&why);
        }
        let word = text.split_whitespace().next().unwrap_or_default();
        let slash = (word.strip_prefix('/')).is_some_and(|word| self.commands.contains(word));
        // The Mod's sign for a slash that is no command, which readers take off again.
        let sign = if text.starts_with('/') && !slash {
            "\u{2060}"
        } else {
            ""
        };
        // Behind a command it waits too, where it would join the turn before that one.
        let behind = self.slashes.iter().any(|slash| slash.id != id);
        if slash {
            self.slashes.retain(|slash| slash.id != id);
            self.slashes.push(Slash::new(id.clone(), text));
        } else if known.is_none() {
            self.name(desk, text, &command["naming"]);
            self.prompted = true;
        }
        let mut line = json!({
            "type": "user",
            "message": {"role": "user", "content": format!("{sign}{text}")},
            "parent_tool_use_id": null,
            "session_id": session,
            "uuid": uuid,
        });
        if behind {
            line["priority"] = json!("later");
        }
        desk.out.push(line);
        // Settled once Claude says it has it.
        self.at_once = (!desk.running).then(|| id.clone());
        if known.is_none() {
            self.unsure.push(id.clone());
            self.given.note(id, Delivery::Waiting);
        }
    }

    /// Ends the turn. For Send now only while its message waits; one the turn took before stays in the
    /// conversation.
    pub(super) fn interrupt(&mut self, desk: &mut Desk, command: &Value) {
        let prompt = command["prompt"].as_str().map(str::to_owned);
        if command["held"] == true {
            let waits = match &prompt {
                Some(id) => self.given.waits(id),
                None => self.given.unread().next().is_some(),
            };
            if !waits {
                return desk.host.finish(Settlement::Taken, None, None);
            }
        }
        let request = json!({"subtype": "interrupt"});
        if self.ask(desk, request, Ask::Stop(prompt)).is_err() {
            desk.refuse("The turn could not be interrupted. Try again.");
        }
    }

    /// Takes a message back that Claude has not read.
    pub(super) fn withdraw(&mut self, desk: &mut Desk, command: &Value) {
        let id = command["prompt"].as_str().unwrap_or_default().to_owned();
        let waits = self
            .given
            .fate(&id)
            .is_some_and(|fate| fate == Delivery::Waiting);
        if !waits || self.ask_back(desk, id, false).is_err() {
            desk.host.finish(Settlement::Rejected, None, None);
        }
    }
}

/// Tells that Claude compacts the conversation, or no longer does.
fn compacting(desk: &mut Desk, now: bool) {
    if std::mem::replace(&mut desk.snapshot().compacting, now) && !now {
        desk.host.note_compacted();
    }
}

fn has_title(session: &str) -> bool {
    let file = transcript(session).and_then(|path| std::fs::File::open(path).ok());
    file.is_some_and(|mut file| {
        let claude = &vendetta_harness_claude::Claude;
        vendetta_harness::Plugin::conversation_title(claude, &mut file, session).is_some()
    })
}

/// The first sentence of `text`, cut short, as the Mod names a conversation no model did
/// (`titles.js`).
fn short_title(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = (text.match_indices(['.', '!', '?'])).find(|(at, _)| text[at + 1..].starts_with(' '));
    let first = end.map_or(&*text, |(at, _)| &text[..=at]);
    if first.chars().count() <= 50 {
        return first.to_owned();
    }
    let cut: String = first.chars().take(49).collect();
    format!("{}…", cut.trim_end())
}

/// Every id in the transcript of `session`, read once: a message's stands there whether it began a
/// turn or joined one, and Claude itself runs one that joined again in a new process.
pub(super) fn earlier(session: &str) -> HashSet<u128> {
    let mut ids = HashSet::new();
    if let Some(file) = transcript(session).and_then(|path| std::fs::File::open(path).ok()) {
        let _ = quoted_ids(file, &mut ids);
    }
    ids
}

/// The quoted UUIDs in `text`.
pub(super) fn quoted_ids(
    mut text: impl std::io::Read,
    ids: &mut HashSet<u128>,
) -> std::io::Result<()> {
    /// A UUID with its quotes.
    const LONG: usize = 38;
    let (mut read, mut kept) = (vec![0; 256 * 1024], 0);
    loop {
        let more = text.read(&mut read[kept..])?;
        let whole = kept + more;
        for (at, _) in read[..whole]
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'"')
        {
            if let Some(quoted) = read[at..whole].get(1..LONG)
                && quoted[LONG - 2] == b'"'
                && [8, 13, 18, 23].iter().all(|dash| quoted[*dash] == b'-')
                && let Ok(id) = std::str::from_utf8(&quoted[..LONG - 2])
                && let Ok(id) = u128::from_str_radix(&plain(id), 16)
            {
                ids.insert(id);
            }
        }
        if more == 0 {
            return Ok(());
        }
        // One may go on in what comes next.
        kept = whole.min(LONG - 1);
        read.copy_within(whole - kept..whole, 0);
    }
}
