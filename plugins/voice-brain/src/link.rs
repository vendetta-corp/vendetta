//! What the brain asks of the worker and of the hub and provider, through
//! the worker: [`Link`], which [`Worker`] serves over control connections
//! and tests stand in for.

use crate::context::{self, Asked, Message, View};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use vendetta_protocol::{
    InputBlockReason,
    rpc::{
        agents::ListAgents,
        conversation::{ReadAgentHistory, ReadAgentProgress, ReadAgentQuestion, ReadAgentTodos},
    },
};
use vendetta_protocol_rt::Client;

/// How many prompts and replies a context reads.
const HISTORY: usize = 20;
/// How long the worker may take to give the harness's command.
const COMMAND_TIME: Duration = Duration::from_secs(8);
/// A peer's call: its deadline and a little more for the worker's answer.
const PEER_SLACK: Duration = Duration::from_millis(500);

/// A live agent as the brain names and finds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Agent {
    /// Its handle, on the connection that listed it.
    pub id: String,
    pub conversation_key: String,
    pub process_key: String,
    pub title: String,
    pub project: String,
    pub master: bool,
    pub state: String,
    pub activity_ms: i64,
}

impl Agent {
    pub(crate) fn name(&self) -> String {
        if self.master {
            "Master".into()
        } else if !self.title.is_empty() {
            self.title.clone()
        } else {
            self.project.clone()
        }
    }
}

/// The model process's command: argv and `NAME`, `value` environment.
pub(crate) type Command = (Vec<String>, Vec<(String, String)>);

pub(crate) trait Link: Send + Sync {
    fn agents(&self) -> Result<Vec<Agent>>;
    /// The agent's context, as [`View`] holds it.
    fn read(&self, agent: &Agent) -> Result<View>;
    /// Sends `text` to the agent as Voice's; an error says why not.
    fn prompt(&self, id: &str, text: &str) -> Result<()>;
    fn interrupt(&self, id: &str) -> Result<()>;
    /// The open question, read fresh.
    fn question(&self, id: &str) -> Result<Option<Asked>>;
    fn answer(&self, id: &str, question: &str, answers: Value) -> Result<()>;
    /// Entries numbered past `after` of the activity feed, and the newest number.
    fn activity(&self, after: u64) -> Result<(Vec<Value>, u64)>;
    /// A peer's service method, within `deadline`.
    fn service(
        &self,
        service: &str,
        method: &str,
        args: Value,
        deadline: Duration,
    ) -> Result<Value>;
    /// The plugin serving `service` now.
    fn server_of(&self, service: &str) -> Result<Option<String>>;
    fn talk_command(&self, harness: &str, params: Value) -> Result<Command>;
}

/// The worker, over three connections: reads and actions, a provider's
/// `say` (which must never wait behind a slow read), and the other peer calls.
pub(crate) struct Worker {
    reads: Client,
    say: Client,
    peers: Client,
}

impl Worker {
    pub(crate) fn connect(socket: &Path) -> Result<Self> {
        Ok(Self {
            reads: Client::connect(socket, "voice-brain")?,
            say: Client::connect(socket, "voice-brain")?,
            peers: Client::connect(socket, "voice-brain")?,
        })
    }

    pub(crate) fn closed(&self) -> bool {
        self.reads.closed() || self.say.closed() || self.peers.closed()
    }
}

/// `send_message`-like receipts: an error when nothing went.
fn refused(answer: &Value) -> Result<()> {
    if answer["rejected"] == true || answer["submitted"] == false {
        let why = InputBlockReason::told(answer).unwrap_or("refused");
        bail!("{}", context::one_line(why));
    }
    Ok(())
}

fn not_interrupted(answer: &Value) -> Result<()> {
    if answer["rejected"] == true || answer["interrupt_sent"] == false {
        let why = answer["reason"].as_str().map(|code| {
            InputBlockReason::from_code(code).map_or(code, |reason| reason.stop_message())
        });
        bail!("{}", why.unwrap_or("it was not interrupted"));
    }
    Ok(())
}

impl Link for Worker {
    fn agents(&self) -> Result<Vec<Agent>> {
        let list = self.reads.request(&ListAgents {})?;
        Ok(list
            .agents
            .into_iter()
            .map(|agent| Agent {
                id: agent.id,
                conversation_key: agent.conversation_key,
                process_key: agent.process_key,
                title: agent.title,
                project: if agent.project_name.is_empty() {
                    agent.project
                } else {
                    agent.project_name
                },
                master: agent.master,
                state: serde_json::to_value(agent.state)
                    .ok()
                    .and_then(|state| state.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                activity_ms: agent.updated_ms,
            })
            .collect())
    }

    fn read(&self, agent: &Agent) -> Result<View> {
        let id = agent.id.clone();
        let history = self
            .reads
            .request(&ReadAgentHistory {
                before_ms: None,
                id: id.clone(),
                limit: Some(HISTORY),
                ..ReadAgentHistory::default()
            })
            .map(|history| {
                history
                    .messages
                    .into_iter()
                    .filter(|message| !message.response)
                    .map(|message| Message {
                        owner: message.owner,
                        text: message.text,
                        key: message.key,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let plan = self
            .reads
            .request(&ReadAgentTodos { id: id.clone() })
            .ok()
            .and_then(|todos| todos.todos)
            .map(|todos| {
                todos
                    .phases
                    .into_iter()
                    .flat_map(|phase| phase.items)
                    .map(|item| {
                        let status = serde_json::to_value(item.status)
                            .ok()
                            .and_then(|status| status.as_str().map(str::to_owned))
                            .unwrap_or_default();
                        (item.text, status)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let question = self.question(&id).unwrap_or_default();
        let (turn, progress) = if agent.state == "running" {
            self.reads
                .request(&ReadAgentProgress {
                    id: id.clone(),
                    cursor: None,
                    from_turn_start: true,
                    content: vendetta_protocol::ProgressContent {
                        commentary: true,
                        tool_calls: true,
                        ..Default::default()
                    },
                })
                .map(|progress| {
                    let turn = progress.turn_id.or(Some(String::new()));
                    let text = context::end(&progress.text, context::PROGRESS).to_owned();
                    (turn, text)
                })
                .unwrap_or_default()
        } else {
            (None, String::new())
        };
        Ok(View {
            conversation_key: agent.conversation_key.clone(),
            name: agent.name(),
            project: agent.project.clone(),
            master: agent.master,
            state: agent.state.clone(),
            history,
            plan,
            question,
            turn,
            progress,
        })
    }

    fn prompt(&self, id: &str, text: &str) -> Result<()> {
        let answer = self.reads.call(
            "plugin_prompt",
            json!({"id": id, "text": text, "label": "Voice"}),
        )?;
        refused(&answer)
    }

    fn interrupt(&self, id: &str) -> Result<()> {
        let params = vendetta_protocol_rt::with_request_id(json!({"id": id}))?;
        let answer = self.reads.call("interrupt_agent", params)?;
        not_interrupted(&answer)
    }

    fn question(&self, id: &str) -> Result<Option<Asked>> {
        let asked = self.reads.request(&ReadAgentQuestion { id: id.into() })?;
        Ok(asked
            .question
            .and_then(|question| serde_json::to_value(question).ok())
            .and_then(|question| Asked::from_wire(&question)))
    }

    fn answer(&self, id: &str, question: &str, answers: Value) -> Result<()> {
        let params = vendetta_protocol_rt::with_request_id(
            json!({"id": id, "question_id": question, "answers": answers}),
        )?;
        refused(&self.reads.call("answer_agent_question", params)?)
    }

    fn activity(&self, after: u64) -> Result<(Vec<Value>, u64)> {
        let answer = self.peers.call("activity", json!({"after": after}))?;
        let events = answer["events"].as_array().cloned().unwrap_or_default();
        Ok((events, answer["seq"].as_u64().unwrap_or(after)))
    }

    fn service(
        &self,
        service: &str,
        method: &str,
        args: Value,
        deadline: Duration,
    ) -> Result<Value> {
        let client = if method == "say" {
            &self.say
        } else {
            &self.peers
        };
        client.call_timeout(
            "service_call",
            json!({"service": service, "method": method, "args": args,
                "deadline_ms": deadline.as_millis() as u64}),
            deadline + PEER_SLACK,
        )
    }

    fn server_of(&self, service: &str) -> Result<Option<String>> {
        let services = self.peers.call("services", json!({}))?;
        Ok(services["services"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["name"] == service)
            .and_then(|entry| entry["plugin"].as_str().map(str::to_owned)))
    }

    fn talk_command(&self, harness: &str, params: Value) -> Result<Command> {
        let answer = self.peers.call_timeout(
            "harness_call",
            json!({"harness": harness, "request": {"method": "talk_command", "params": params}}),
            COMMAND_TIME,
        )?;
        let argv: Vec<String> = serde_json::from_value(answer["argv"].clone())
            .context("the harness gave no talk command")?;
        let env: Vec<String> = serde_json::from_value(answer["env"].clone()).unwrap_or_default();
        if argv.first().is_none_or(|program| program.is_empty()) {
            return Err(anyhow!("{harness} gave no talk command"));
        }
        let env = env
            .iter()
            .filter_map(|assignment| assignment.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        Ok((argv, env))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_said_in_words() {
        let said = |answer: Result<()>| answer.unwrap_err().to_string();
        assert_eq!(
            said(refused(
                &json!({"submitted": false, "reason": "unknown_state"})
            )),
            InputBlockReason::UnknownState.message()
        );
        assert_eq!(
            said(refused(
                &json!({"rejected": true, "message": "It moved on."})
            )),
            "It moved on."
        );
        assert_eq!(
            said(not_interrupted(
                &json!({"interrupt_sent": false, "reason": "unavailable"})
            )),
            InputBlockReason::Unavailable.stop_message()
        );
        assert!(refused(&json!({"submitted": true})).is_ok());
        assert!(not_interrupted(&json!({"interrupt_sent": true})).is_ok());
    }
}
