//! What the model's tags do, each once, never retried: a failed or
//! uncertain one waits for the floor as `failed ACTION: WHY`.

use super::{Brain, HUB, HUB_DEADLINE};
use crate::{
    context::{Asked, one_line},
    floor::Item,
    link::Agent,
    tags::{Action, Reply},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

impl Brain {
    /// Runs `actions` in order, off the caller's thread.
    pub(super) fn act(&self, call: &str, actions: Vec<Action>) {
        if actions.is_empty() {
            return;
        }
        let brain = self.this();
        let call = call.to_owned();
        std::thread::spawn(move || {
            for action in actions {
                let what = match &action {
                    Action::Send(_) => "send",
                    Action::Stop => "stop",
                    Action::Answer(_) => "answer",
                    Action::Focus(_) => "focus",
                    Action::Skip | Action::Hangup => continue,
                };
                if let Err(error) = brain.run(&call, action) {
                    brain.failed(
                        &call,
                        &format!("{what}: {}", one_line(&format!("{error:#}"))),
                    );
                }
            }
            brain.ask_floor();
        });
    }

    fn failed(&self, call: &str, why: &str) {
        let mut guard = self.lock();
        if let Some(open) = guard.as_mut().filter(|open| open.id == call) {
            open.floor
                .push(Item::Failed(why.chars().take(200).collect()));
        }
    }

    fn run(&self, call: &str, action: Action) -> Result<()> {
        if let Action::Focus(name) = action {
            return self.focus_named(call, &name);
        }
        let agent = self.focused(call)?;
        match action {
            Action::Send(text) => self.link.prompt(&agent.id, &text),
            Action::Stop => {
                ensure!(agent.state == "running", "it is not running");
                self.link.interrupt(&agent.id)
            }
            Action::Answer(reply) => {
                ensure!(
                    agent.state != "approval",
                    "approvals are given on screen, never by voice"
                );
                let asked = self
                    .link
                    .question(&agent.id)?
                    .context("no question is open")?;
                let answers = answers(&asked, &reply)?;
                self.link.answer(&agent.id, &asked.id, answers)
            }
            Action::Focus(_) | Action::Skip | Action::Hangup => Ok(()),
        }
    }

    /// The focused agent, listed now, its handle on the brain's connection.
    fn focused(&self, call: &str) -> Result<Agent> {
        let focus = {
            let guard = self.lock();
            let open = guard
                .as_ref()
                .filter(|open| open.id == call)
                .context("the call ended")?;
            open.focus.clone()
        };
        self.link
            .agents()?
            .into_iter()
            .find(|agent| match &focus {
                Some(key) => agent.conversation_key == *key,
                None => agent.master,
            })
            .context("the agent is gone")
    }

    /// `<focus>NAME</focus>`: the agent NAME names, as Jump ranks titles and
    /// projects, or the Master; the hub shows its chat, then the model learns it.
    fn focus_named(&self, call: &str, name: &str) -> Result<()> {
        let agents = self.link.agents()?;
        let agent = find(&agents, name).with_context(|| format!("no agent is called {name}"))?;
        let key = (!agent.master).then(|| agent.conversation_key.clone());
        // Held now, so the hub's own `focus` back for it changes nothing.
        let before = {
            let mut guard = self.lock();
            let open = guard
                .as_mut()
                .filter(|open| open.id == call)
                .context("the call ended")?;
            std::mem::replace(&mut open.focus, key.clone())
        };
        let answer = self.link.service(
            HUB,
            "focus",
            json!({"call": call, "conversation_key": key}),
            HUB_DEADLINE,
        );
        if let Err(error) = answer {
            if let Some(open) = self.lock().as_mut().filter(|open| open.id == call) {
                open.focus = before;
            }
            let error = format!("{error:#}");
            if error.contains("no_chat") {
                bail!("{} has no chat", agent.name());
            }
            bail!("the call could not move to {}", agent.name());
        }
        self.refocus(call, key);
        Ok(())
    }
}

/// The agent `name` names: "Master", else the best of Jump's ranking.
pub(super) fn find<'a>(agents: &'a [Agent], name: &str) -> Option<&'a Agent> {
    let name = name.trim();
    let bare = name
        .strip_prefix("the ")
        .or_else(|| name.strip_prefix("The "))
        .unwrap_or(name);
    if bare.eq_ignore_ascii_case("master") {
        return agents.iter().find(|agent| agent.master);
    }
    let named: Vec<&Agent> = agents.iter().filter(|agent| !agent.master).collect();
    let choices: Vec<vendetta_kit::switcher::Choice> = named
        .iter()
        .map(|agent| vendetta_kit::switcher::Choice {
            title: &agent.title,
            project: Some(agent.project.as_str()),
            activity: agent.activity_ms,
            ..Default::default()
        })
        .collect();
    let best = *vendetta_kit::switcher::rank(&choices, bare, 1).first()?;
    Some(named[best])
}

/// `answer_agent_question`'s answers for a spoken reply: a single choice by
/// number or by its option's name, or a typed answer where the card takes
/// one. Several questions, several picks, and approvals stay on screen.
pub(super) fn answers(asked: &Asked, reply: &Reply) -> Result<Value> {
    let [item] = asked.items.as_slice() else {
        bail!("it asks several questions: answer them on screen");
    };
    ensure!(!item.multi, "several may be picked: answer it on screen");
    let option = |number: usize| {
        item.options
            .get(number.wrapping_sub(1))
            .with_context(|| format!("there is no option {number}"))
    };
    let picked = match reply {
        Reply::Option(number) => Some(option(*number)?.clone()),
        Reply::Text(text) => {
            let text = text.trim();
            match text.parse::<usize>() {
                Ok(number) => Some(option(number)?.clone()),
                Err(_) => item
                    .options
                    .iter()
                    .find(|option| option.trim().eq_ignore_ascii_case(text))
                    .cloned(),
            }
        }
    };
    Ok(match (picked, reply) {
        (Some(label), _) => json!([{"id": item.id, "selected_options": [label]}]),
        (None, Reply::Text(text)) => {
            ensure!(item.custom, "it takes no typed answer: pick an option");
            json!([{"id": item.id, "selected_options": [], "custom_input": text.trim()}])
        }
        (None, Reply::Option(_)) => unreachable!("an option number picks or fails"),
    })
}
