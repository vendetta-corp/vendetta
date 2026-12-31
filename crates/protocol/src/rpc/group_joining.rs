//! How a worker that joined a coordinator brings it the groups it kept until then
//! (docs/protocol.md, "Group chats"): its own two calls over the link. The files of messages go
//! ahead of them by `group_attach`. Each call may be made again: what is there already stays as it is.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// [`GroupBring`]'s method.
pub const GROUP_BRING: &str = "group_bring";
/// [`GroupHandOver`]'s method.
pub const GROUP_HAND_OVER: &str = "group_hand_over";

/// The next rows of a group, in order; none to ask how far it got, and without its file only whether
/// the coordinator has it. Answered by [`GroupBrought`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupBring {
    /// The id by which the coordinator that is meant knows this worker.
    pub worker: String,
    pub group: String,
    pub title: String,
    pub created_ms: i64,
    /// The group's file as it is now, with the first call: one that the coordinator could not take
    /// is refused before anything of it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<BroughtRow>,
}

/// A row as the worker's message log has it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BroughtRow {
    /// Its number, which it keeps.
    pub n: i64,
    /// What it is of: one of the same source is the same row.
    pub source: String,
    /// `message`, `reply` or `notice`.
    pub kind: String,
    pub at_ms: i64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<BroughtFile>,
}

impl std::fmt::Debug for BroughtRow {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("BroughtRow")
            .field("n", &self.n)
            .field("text_bytes", &self.text.len())
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BroughtFile {
    /// Where `group_attach` wrote it.
    pub path: String,
    pub media_type: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupBrought {
    /// The last row that is there.
    pub n: i64,
}

/// The group's file, once all its rows are there: from now on the coordinator keeps the group.
/// Answered by [`GroupTaken`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupHandOver {
    /// As in [`GroupBring`].
    pub worker: String,
    pub group: String,
    pub file: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupTaken {
    /// The group was deleted there: nobody keeps it.
    #[serde(default, skip_serializing_if = "super::off")]
    pub deleted: bool,
}
