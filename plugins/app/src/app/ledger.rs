//! The commands each device sent, by the ID it made for them: a send's
//! `client_id`, a stop's or an interrupt's `request`. Each is recorded, and
//! saved, with its effect, so the same command again (a retry after a dropped
//! link) is answered with its first result and runs nothing. IDs and results
//! only: never a prompt's text.
//!
//! A send waits in memory, as prompt text is never saved, until the router
//! has durably taken it: until then it is `Queued` with its last update's
//! sequence. The router's offset settles it, after a restart too: below it,
//! taken (`Sent`); not below it and gone from memory, lost in a restart
//! (`Lost`): the device that sent it hears so (`lost`), and the same send
//! again runs. One the router took and its agent's worker never got is lost
//! the same way, as the router says.
//!
//! What it has forgotten it can't tell from what never came: a send first
//! written before then, by the `ago_ms` it says, may have arrived
//! (`may_have_arrived`), and runs only as the owner sends it again.
use super::*;

/// The most commands kept, newest last, and how long one is.
const MAX_COMMANDS: usize = 1024;
const KEPT_MS: i64 = 24 * 60 * 60 * 1000;
/// How far a send's `ago_ms` may be off, by its way here.
pub(super) const CLOCK_MS: i64 = 60 * 1000;
/// What a device hears of a send that may have run, longer ago than this ledger knows.
pub(crate) const UNSURE: &str = "It may have arrived. Check the chat before you send it again.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Command {
    device: String,
    id: String,
    at_ms: i64,
    outcome: Outcome,
}

#[cfg(test)]
impl Command {
    /// As if it had come `ms` earlier.
    pub(super) fn age(&mut self, ms: i64) {
        self.at_ms -= ms;
    }
}

/// What became of a command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Outcome {
    /// A send the router has taken, now the chat's message `message`; `outcome` once its agent's
    /// computer has it, or it was refused or cancelled.
    Sent {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<wire::Outcome>,
    },
    /// A send waiting in memory for the router, whose last update is `sequence`.
    Queued {
        message: String,
        sequence: i64,
        #[serde(default)]
        topic: Option<String>,
    },
    /// A send lost in a restart before the router took it, as the chat's
    /// message `message` of `topic`: the same send again runs.
    Lost {
        message: String,
        #[serde(default)]
        topic: Option<String>,
    },
    /// A request still running, answered with its reply type and action.
    Running { reply: String, action: String },
    /// A request that ended with this reply.
    Done { reply: Value },
}

/// Commands that ran while the plugin stopped have no result it knows.
pub(super) fn restarted(commands: &mut [Command]) {
    for command in commands {
        if let Outcome::Running { reply, action } = &command.outcome {
            command.outcome = Outcome::Done {
                reply: json!({"type": reply, "action": action, "ok": false, "uncertain": true,
                    "message": "Vendetta restarted while it ran; check before trying again."}),
            };
        }
    }
}

pub(super) fn valid(commands: &[Command]) -> bool {
    commands.len() <= MAX_COMMANDS
        && commands.iter().all(|command| {
            !command.device.is_empty()
                && command.device.len() <= 128
                && !command.id.is_empty()
                && command.id.len() <= 64
        })
}

#[cfg(test)]
impl State {
    /// As a day later.
    pub(crate) fn forget_commands(&mut self) {
        self.persisted.commands.clear();
        self.persisted.forgotten_ms = crate::app_devices::now_ms();
    }

    /// As if every command had come `ms` earlier.
    pub(crate) fn age_commands(&mut self, ms: i64) {
        for command in &mut self.persisted.commands {
            command.age(ms);
        }
    }
}

impl State {
    /// What became of `device`'s command `id`, when it sent it before.
    pub(crate) fn command(&self, device: &str, id: &str) -> Option<Outcome> {
        self.persisted
            .commands
            .iter()
            .rev()
            .find(|command| command.device == device && command.id == id)
            .map(|command| command.outcome.clone())
    }

    /// Records `device`'s command `id` and saves it before its effect goes
    /// on: an error leaves nothing recorded, and the command must not run.
    pub(crate) fn record_command(
        &mut self,
        device: &str,
        id: &str,
        outcome: Outcome,
    ) -> Result<()> {
        let now = crate::app_devices::now_ms();
        let before = (self.persisted.commands.clone(), self.persisted.forgotten_ms);
        let commands = &mut self.persisted.commands;
        commands.retain(|command| !(command.device == device && command.id == id));
        commands.push(Command {
            device: device.to_owned(),
            id: id.to_owned(),
            at_ms: now,
            outcome,
        });
        let excess = commands.len().saturating_sub(MAX_COMMANDS);
        let mut at = 0;
        let forgotten = commands.extract_if(.., |command| {
            at += 1;
            // One lost is its device's to hear of, however long that is away.
            let lost = matches!(command.outcome, Outcome::Lost { .. });
            at <= excess || (now - command.at_ms >= KEPT_MS && !lost)
        });
        let newest = forgotten.map(|command| command.at_ms).max();
        self.persisted.forgotten_ms = newest.unwrap_or(0).max(self.persisted.forgotten_ms);
        if let Err(error) = self.save() {
            (self.persisted.commands, self.persisted.forgotten_ms) = before;
            return Err(error.context("The command could not be saved, so it did not run"));
        }
        Ok(())
    }

    /// Whether a send not known here, first written `ago_ms` ago by a device paired at `paired_ms`,
    /// may have run all the same: under an earlier pairing, or before what the ledger still knows.
    pub(crate) fn may_have_arrived(&self, paired_ms: i64, ago_ms: i64) -> bool {
        let first = crate::app_devices::now_ms().saturating_sub(ago_ms);
        first < paired_ms || first <= self.persisted.forgotten_ms.saturating_add(CLOCK_MS)
    }

    /// The message a send became, and its outcome, for as long as its chat here has it: also past
    /// what the ledger knows.
    pub(crate) fn sent_as(&self, client_id: &str) -> Option<(String, Option<wire::Outcome>)> {
        let mut messages = self.messages.values().flatten();
        let message = messages.find(|message| {
            message.from == wire::Sender::Owner && message.client_id.as_deref() == Some(client_id)
        })?;
        Some((message.id.clone(), message.outcome))
    }

    /// The send that is message `id` has its `outcome`: its device keeps it no longer. Saved with
    /// what is saved next; lost before that, the device only asks once more.
    pub(crate) fn send_ended(&mut self, id: &str, outcome: wire::Outcome) {
        for command in self.persisted.commands.iter_mut().rev() {
            if let Outcome::Sent { message, .. } | Outcome::Queued { message, .. } =
                &command.outcome
                && message == id
            {
                command.outcome = Outcome::Sent {
                    message: id.to_owned(),
                    outcome: Some(outcome),
                };
                return;
            }
        }
    }

    /// Settles the sends waiting for the router, given the offset below which
    /// it has durably taken every update (none before its first) and the
    /// updates still waiting in memory.
    pub(crate) fn settle_sends(&mut self, offset: Option<i64>) {
        let waiting: HashSet<i64> = self.incoming.iter().map(|update| update.sequence).collect();
        let mut lost = false;
        let mut changed = false;
        for command in &mut self.persisted.commands {
            let Outcome::Queued {
                message,
                sequence,
                topic,
            } = &command.outcome
            else {
                continue;
            };
            if offset.is_some_and(|offset| *sequence < offset) {
                command.outcome = Outcome::Sent {
                    message: message.clone(),
                    outcome: None,
                };
            } else if !waiting.contains(sequence) {
                // Lost with the memory it waited in: the device sends it again.
                lost = true;
                command.outcome = Outcome::Lost {
                    message: message.clone(),
                    topic: topic.clone(),
                };
            } else {
                continue;
            }
            changed = true;
        }
        if lost {
            // Each device that sent one hears it, connected now or later.
            self.lost_sends += 1;
            self.wakers.wake();
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: sends the router took were not saved: {error:#}");
        }
    }

    /// The router took the send `id`, and a restart cut it short before its
    /// agent's worker had it: whether a device is told to send it again.
    pub(crate) fn send_lost(&mut self, id: &str, message: &str, topic: &Option<String>) -> bool {
        let mut commands = self.persisted.commands.iter_mut().rev();
        let Some(command) = commands.find(|command| command.id == id) else {
            return false;
        };
        command.outcome = Outcome::Lost {
            message: message.to_owned(),
            topic: topic.clone(),
        };
        self.lost_sends += 1;
        self.wakers.wake();
        if let Err(error) = self.save() {
            eprintln!("app: a send cut short by a restart was not saved: {error:#}");
        }
        true
    }

    /// `device`'s sends lost in a restart, for it to send again: the
    /// `lost` frame, or none.
    pub(crate) fn lost_frame(&self, device: &str) -> Option<Value> {
        let sends: Vec<Value> = self
            .persisted
            .commands
            .iter()
            .filter(|command| command.device == device)
            .filter_map(|command| match &command.outcome {
                Outcome::Lost { message, topic } => {
                    Some(json!({"client_id": command.id, "id": message, "topic": topic}))
                }
                _ => None,
            })
            .collect();
        (!sends.is_empty()).then(|| json!({"type": "lost", "sends": sends}))
    }

    /// Forgets a command that never ran.
    pub(crate) fn forget_command(&mut self, device: &str, id: &str) {
        self.persisted
            .commands
            .retain(|command| !(command.device == device && command.id == id));
        self.command_waiters
            .remove(&(device.to_owned(), id.to_owned()));
        let _ = self.save();
    }

    /// A connection that sent a running command again hears its result too.
    pub(crate) fn await_command(&mut self, device: &str, id: &str, connection: u64) {
        let waiters = self
            .command_waiters
            .entry((device.to_owned(), id.to_owned()))
            .or_default();
        if waiters.len() < 16 && !waiters.contains(&connection) {
            waiters.push(connection);
        }
    }

    /// A request ended with `reply`: recorded, and told to every connection
    /// that sent it again meanwhile. Recording it is best effort: its effect
    /// is done either way.
    pub(crate) fn finish_command(&mut self, device: &str, id: &str, reply: &Value) {
        if let Err(error) = self.record_command(
            device,
            id,
            Outcome::Done {
                reply: reply.clone(),
            },
        ) {
            eprintln!("app: a request's result was not saved: {error:#}");
        }
        for connection in self
            .command_waiters
            .remove(&(device.to_owned(), id.to_owned()))
            .unwrap_or_default()
        {
            self.reply(connection, reply.clone());
        }
    }
}
