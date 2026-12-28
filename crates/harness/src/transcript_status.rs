//! A harness's agents' status as their transcripts record it, for a harness
//! whose agents' own records are their status (`transcript_status`).

use serde_json::Value;
use vendetta_protocol::State;

/// What an agent's transcript says of its status, read record by record.
pub trait StatusRecords: Send {
    /// The transcript's first record: its conversation, and whether it is the
    /// agent's own conversation rather than a helper's. None for another
    /// harness's file.
    fn header(&mut self, record: &Value) -> Option<(String, bool)>;
    /// Take in one record, oldest first.
    fn observe(&mut self, record: &Value);
    /// The status as of the records taken in; none before one said any.
    fn status(&self) -> Option<Observed>;
}

/// An agent's status as its records say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub state: State,
    pub question_pending: bool,
    /// The key of the tool call that asks it, where the call does nothing else.
    pub question_call: Option<String>,
    /// Worded for the owner; never a prompt's or a tool's content.
    pub detail: String,
    /// When the record that set it was written.
    pub updated_ms: i64,
    /// While [`State::Limited`]: when the usage limit resets, where the
    /// records say.
    pub limit_resets_ms: Option<i64>,
    /// The harness's id of the turn its records belong to, where they name
    /// one: the same turn running again after a brief idle keeps its start.
    pub turn: Option<String>,
}
