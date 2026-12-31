//! People in group chats (docs/protocol.md, "People in group chats"): what a person of the host
//! asks of the groups they were added to, and all that they are told of one. The worker with their
//! link says who they are; nothing in a call does. Each answer lists what goes out: a new field of
//! the owner's is no field here.

use super::{Request, off, plugins::Done, request};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// A person's calls: nobody else makes any.
pub const PERSONS: [&str; 6] = [
    PersonGroups::METHOD,
    PersonGroupRead::METHOD,
    PersonGroupFile::METHOD,
    PersonGroupSend::METHOD,
    PersonGroupStop::METHOD,
    PersonGroupLeave::METHOD,
];

/// One of [`PERSONS`] as a worker passes it on to the coordinator it is joined to: [`ForPerson`].
pub const GROUP_FOR_PERSON: &str = "group_for_person";
/// All people of a worker, told to that coordinator: [`WorkersPeople`].
pub const GROUP_PEOPLE: &str = "group_people";

/// The most rows of one page.
pub const MAX_ROWS: usize = 100;
/// The most raw bytes of one piece of a picture.
pub const MAX_PIECE: usize = 4 * 1024 * 1024;

/// The groups they are in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroups {}

request!(PersonGroups = "person_groups" => PersonGroupList);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroupList {
    pub groups: Vec<PersonGroup>,
    /// Some group can't be read now, and they may be in it: one that is missing is not over.
    #[serde(default, skip_serializing_if = "off")]
    pub partial: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroup {
    pub id: String,
    pub title: String,
    /// Their own number in it. The owner is 0.
    pub you: u32,
    /// The agents in it now.
    pub members: Vec<PersonMember>,
    /// The people in it now, themselves among them.
    pub people: Vec<PersonNamed>,
    /// Whom their own newest messages asked, and any older one that waits, runs or is held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<PersonAsk>,
    /// The first row they may read, and the newest there is.
    pub first: i64,
    pub last: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonNamed {
    pub no: u32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonMember {
    pub no: u32,
    pub name: String,
    pub state: PersonMemberIs,
}

/// How a member stands with what the group asked of it. What it does else is not said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonMemberIs {
    Rests,
    /// It has not begun.
    Waits,
    Works,
    /// It asks its owner something, and goes on once they answer.
    WaitsForOwner,
}

/// One member asked by one message of theirs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonAsk {
    pub row: i64,
    pub member: u32,
    pub state: PersonAskIs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<PersonAskEnd>,
    /// It can be asked again: `person_group_send` with `again`.
    #[serde(default, skip_serializing_if = "off")]
    pub again: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonAskIs {
    /// Not given to the member yet: `person_group_stop` with its `row` takes it back.
    Waiting,
    /// It waits until the owner lets the member answer.
    Held,
    Given,
    Answered,
    /// The member answered in its own chat.
    OwnChat,
    Unanswered,
    Cancelled,
    /// Nobody can say whether it arrived.
    MayHaveArrived,
}

/// Why it ended without an answer: all that a person is told of that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonAskEnd {
    /// The owner cancelled it.
    Owner,
    /// They cancelled it themselves.
    You,
    Stopped,
    /// The member is in the group no more.
    Left,
    /// The member could not answer.
    Failed,
}

/// The rows of a group: the newest ones, those before `before`, or those after `after`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroupRead {
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<i64>,
    /// At most 100, which it is when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

request!(PersonGroupRead = "person_group_read" => PersonRows);

/// Rows in order. Some numbers between `first` and `last` have none: what those say is not for
/// people.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonRows {
    pub rows: Vec<PersonRow>,
    pub first: i64,
    pub last: i64,
    /// There are more: after `last` when `after` was asked, else before `first`.
    #[serde(default, skip_serializing_if = "off")]
    pub more: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonRow {
    pub n: i64,
    pub at_ms: i64,
    pub kind: PersonRowKind,
    /// Who wrote it, came or went: 0 is the owner.
    pub from: u32,
    /// What the group calls them; empty for the owner.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Their app's id of it, on what they wrote themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// The row was longer.
    #[serde(default, skip_serializing_if = "off")]
    pub cut: bool,
    /// It names this person or answers them.
    #[serde(default, skip_serializing_if = "off")]
    pub to_you: bool,
    /// The row it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re: Option<i64>,
    /// It answers one from before they came.
    #[serde(default, skip_serializing_if = "off")]
    pub re_earlier: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PersonFile>,
    /// How many files an agent linked in it, which stay with the owner.
    #[serde(default, skip_serializing_if = "none")]
    pub linked: usize,
}

fn none(count: &usize) -> bool {
    *count == 0
}

impl fmt::Debug for PersonRow {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PersonRow")
            .field("n", &self.n)
            .field("kind", &self.kind)
            .field("from", &self.from)
            .field("text_bytes", &self.text.len())
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonRowKind {
    Message,
    Reply,
    Joined,
    Left,
    /// The agent answered in its own chat.
    OwnChat,
}

/// A file of a message. Only a picture can be read: `person_group_file`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonFile {
    pub media_type: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "off")]
    pub picture: bool,
}

/// A piece of a picture of row `n`, `file` its place among that row's files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroupFile {
    pub group: String,
    pub n: i64,
    pub file: usize,
    #[serde(default)]
    pub offset: u64,
}

request!(PersonGroupFile = "person_group_file" => PersonPiece);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonPiece {
    pub media_type: String,
    /// The whole picture's.
    pub size: u64,
    /// Base64, at most 4 MiB of raw bytes.
    pub data: String,
}

impl fmt::Debug for PersonPiece {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PersonPiece")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Writes a message of theirs. It asks whom it names, and whose message it answers. With `again`
/// it writes nothing: a member is asked once more what one of theirs asked.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroupSend {
    pub group: String,
    /// Their app's id of it: 1 to 64 letters, digits, `-` or `_`. Sent again it is the same message.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The number of the message it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re: Option<i64>,
    /// 20 at most, together 8 MiB.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PersonUpload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<PersonAskOf>,
}

impl fmt::Debug for PersonGroupSend {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PersonGroupSend")
            .field("group", &self.group)
            .field("client_id", &self.client_id)
            .field("text_bytes", &self.text.len())
            .field("files", &self.files.len())
            .field("again", &self.again)
            .finish_non_exhaustive()
    }
}

request!(PersonGroupSend = "person_group_send" => PersonSent);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonUpload {
    /// Without a dot.
    pub extension: String,
    /// Base64.
    pub data: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonAskOf {
    pub row: i64,
    /// The member.
    pub no: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonSent {
    /// The message's number. It is saved.
    pub n: i64,
}

/// Stop: cancels all that waits in the group and ends what runs, or what member `no` has. With
/// `row` it only takes back what that message of theirs asks `no`, while that waits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroupStop {
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<i64>,
}

request!(PersonGroupStop = "person_group_stop" => Done);

/// They leave the group. What they said stays.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonGroupLeave {
    pub group: String,
}

request!(PersonGroupLeave = "person_group_leave" => Done);

/// A person, by the word of the worker whose they are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkersPerson {
    pub name: String,
    pub created_ms: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForPerson {
    pub person: WorkersPerson,
    pub method: String,
    pub params: serde_json::Value,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkersPeople {
    pub people: Vec<WorkersPerson>,
    /// When the worker looked: one made after that may be missing.
    pub as_of_ms: i64,
}

/// What a person is told of an error, whatever it says: one of a short list, without a name, a
/// path or a computer.
pub fn said(error: &str) -> &'static str {
    const SAID: [&str; 14] = [
        "group_none: There is no such group for you",
        "group_invalid: The request is not one that groups take",
        "group_deleted: This group was deleted",
        "group_no_room: Nothing new can be kept there now",
        "group_too_long: The message is too long for a group",
        "group_no_message: That message is not there for you",
        "group_not_now: There is nothing to change about that message now",
        "group_not_in: That agent is not in the group",
        "group_too_fast: You can write 10 messages a minute. Try again shortly",
        "group_too_many: 8 of your messages wait. Try again once one was answered",
        "group_too_large: The files of a message are 8 MiB together at most",
        "group_off: Group chats are switched off",
        "group_away: The group can't be reached now. Try again later",
        "group_failed: That did not work. Try again",
    ];
    let code = |said: &&&str| {
        said.split_once(':').is_some_and(|(code, _)| {
            error
                .strip_prefix(code)
                .is_some_and(|rest| rest.starts_with(':'))
        })
    };
    let found = SAID.iter().find(code);
    found.copied().unwrap_or(SAID[SAID.len() - 1])
}

/// Adds a person of the host to a group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupAddPerson {
    pub group: String,
    /// Their name on the host, as `list_people` has it.
    pub person: String,
    /// The worker whose person they are, by its id: the one that is asked when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// What the group calls them: their display name when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// They read all that was said so far, too.
    #[serde(default, skip_serializing_if = "off")]
    pub all: bool,
}

request!(GroupAddPerson = "group_add_person" => super::group_chats::GroupChat);

/// Asks a worker who one of its people is, for the keeper of a group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupPerson {
    pub person: String,
}

request!(GroupPerson = "group_person" => GroupPersonIs);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupPersonIs {
    pub name: String,
    pub display_name: String,
    pub created_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_says_no_more_than_the_list_has() {
        for error in [
            "Cannot read /Users/ana/x.json on studio",
            "group_no_member: codex:studio:1: gone: Its chat is not there",
            "group_awayness: studio",
            "",
        ] {
            assert_eq!(said(error), "group_failed: That did not work. Try again");
        }
        let said = said("group_none: studio has no such group");
        assert_eq!(said, "group_none: There is no such group for you");
    }
}
