//! The model, the effort and the mode, which agy's server takes as options of the conversation.

use super::{Desk, request};
use crate::{joined_choice, split_choice};
use serde_json::{Value, json};
use vendetta_harness::native::{ModelSwitch, Running};

const MODEL: &str = "model";
const EFFORT: &str = "thought_level";
const MODE: &str = "mode";
/// Before the number of a request that sets one.
pub(super) const REQUEST: &str = "c-";

struct Asked {
    request: String,
    option: &'static str,
    to: String,
    /// The worker's command it is for; none as the conversation opens.
    command: Option<String>,
    /// The same command sets the model before it.
    after_model: bool,
}

#[derive(Default)]
pub(super) struct Choices {
    model: Option<String>,
    effort: Option<String>,
    next: u64,
    asked: Vec<Asked>,
}

/// What one answer settles.
pub(super) enum Settled {
    /// Others of the same command are on their way, or none asked.
    Not,
    /// The conversation's own, as it opens.
    Opening(Result<(), String>),
    /// What the change came to, in a sentence for the chat.
    Command(String, Result<String, String>),
}

/// The value option `id` has now, of those agy tells.
fn current<'v>(options: &'v Value, id: &str) -> Option<&'v str> {
    let mut options = options.as_array()?.iter();
    options.find(|option| option["id"] == id)?["currentValue"].as_str()
}

impl Choices {
    /// Whether an answer is still to come.
    pub(super) fn waits(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Asks for what is given of the three, the model first: its efforts are its own.
    pub(super) fn ask(
        &mut self,
        desk: &mut Desk,
        [model, effort, mode]: [Option<&str>; 3],
        command: Option<&str>,
    ) {
        for (option, to) in [(MODEL, model), (EFFORT, effort), (MODE, mode)] {
            let Some(to) = to else { continue };
            self.next += 1;
            let request = format!("{REQUEST}{}", self.next);
            let one = Asked {
                request,
                option,
                to: to.to_owned(),
                command: command.map(str::to_owned),
                after_model: option != MODEL && model.is_some(),
            };
            self.asked.push(one);
            if self.asked.len() == 1 {
                self.send(desk);
            }
        }
    }

    /// Asks for the first of those that wait. agy carries out two sent together side by side, and
    /// the effort then goes to the model before.
    fn send(&self, desk: &mut Desk) {
        let Some(first) = self.asked.first() else {
            return;
        };
        let session = &desk.host.identity.session_id;
        let params = json!({"sessionId": session, "configId": first.option, "value": first.to});
        let line = request(&first.request, "session/set_config_option", params);
        desk.out.push(line);
    }

    /// The owner's `/model X` or `/effort X`, sent as the command `id`.
    pub(super) fn change(&mut self, desk: &mut Desk, id: &str, what: &str, to: &str) {
        let (model, effort) = match what {
            "model" => {
                let (model, effort) = split_choice(to);
                (Some(model), effort)
            }
            _ => (None, Some(to)),
        };
        if model.is_some() {
            let took = desk.snapshot().switch.take().and_then(|last| last.took);
            desk.snapshot().switch = Some(ModelSwitch {
                id: id.to_owned(),
                running: true,
                took,
            });
        }
        self.ask(desk, [model, effort, None], Some(id));
    }

    pub(super) fn answered(&mut self, desk: &mut Desk, id: &str, line: &Value) -> Settled {
        let Some(at) = self.asked.iter().position(|asked| asked.request == id) else {
            return Settled::Not;
        };
        let asked = self.asked.remove(at);
        let options = &line["result"]["configOptions"];
        let took = current(options, asked.option) == Some(&*asked.to);
        self.told(desk, options);
        let result = match (took, asked.option) {
            (true, _) => Ok(()),
            (_, MODEL) => Err(format!("Antigravity has no model `{}`", asked.to)),
            (_, EFFORT) => Err(format!("This model has no effort `{}`", asked.to)),
            _ => Err(format!("Antigravity has no mode `{}`", asked.to)),
        };
        let more = |other: &Asked| other.command == asked.command;
        if result.is_ok() && self.asked.iter().any(more) {
            self.send(desk);
            return Settled::Not;
        }
        // One refusal is enough of an answer: the rest is not asked for.
        self.asked.retain(|other| !more(other));
        self.send(desk);
        let Some(command) = asked.command else {
            return Settled::Opening(result);
        };
        let running = self
            .running()
            .map(|running| joined_choice(&running.model, running.effort.as_deref()));
        if let Some(switch) = &mut desk.snapshot().switch
            && switch.id == command
        {
            switch.running = false;
            if result.is_ok() || asked.after_model {
                switch.took.clone_from(&running);
            }
        }
        let now = format!("Now on {}.", running.unwrap_or_default());
        let result = match result {
            Ok(()) => Ok(now),
            Err(why) if asked.after_model => Err(format!("{now} {why}.")),
            Err(why) => Err(format!("{why}. Nothing was changed.")),
        };
        Settled::Command(command, result)
    }

    /// The conversation's options as they are now. While a change is under way an update may still
    /// tell the ones before it.
    pub(super) fn updated(&mut self, desk: &mut Desk, options: &Value) {
        if !self.waits() {
            self.told(desk, options);
        }
    }

    pub(super) fn told(&mut self, desk: &mut Desk, options: &Value) {
        if !options.is_array() {
            return;
        }
        let now = |id| current(options, id).map(str::to_owned);
        let (model, effort) = (now(MODEL), now(EFFORT));
        let changed = self.model.is_some() && (&self.model, &self.effort) != (&model, &effort);
        (self.model, self.effort) = (model, effort);
        desk.host.own.running = self.running();
        let mode = now(MODE).filter(|mode| mode != "default");
        desk.snapshot().permission_mode = mode;
        if changed {
            let at = chrono::Utc::now().timestamp_millis();
            let was = desk.host.choice_ms.unwrap_or_default();
            desk.host.choice_ms = Some(at.max(was + 1));
        }
    }

    fn running(&self) -> Option<Running> {
        let model = self.model.as_deref()?;
        Some(Running {
            model: model.to_owned(),
            effort: self.effort.clone(),
        })
    }

    pub(super) fn noted(&self) -> Value {
        json!({"model": self.model, "effort": self.effort})
    }

    pub(super) fn restore(&mut self, desk: &mut Desk, noted: &Value) {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        self.model = text(&noted["model"]);
        self.effort = text(&noted["effort"]);
        desk.host.own.running = self.running();
    }
}
