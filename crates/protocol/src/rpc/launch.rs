//! Creating and resuming agents.

use super::{off, request};
use crate::Profile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Resumes a history entry's conversation: in the folder it lives in, or in `cwd`, where it lives
/// from then on.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResumeAgent {
    pub id: String,
    /// Only the owner's to give, and only for a harness that keeps the folder in its transcript
    /// (Claude Code): for one whose folder was renamed, moved, or is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

request!(ResumeAgent = "resume_agent" => Resumed);

/// Where [`ResumeAgent`] resumed the conversation.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Resumed {
    /// Its terminal's pane, `session:window.pane`; for a sandbox's, the
    /// host's attach pane, empty without one.
    pub target: String,
    pub server_key: String,
    pub launch_token: Option<String>,
    pub next: String,
    /// Resumed in a project sandbox: where, in the sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxPane>,
    /// A sandbox's: the host's attach pane, as `target` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmux_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    /// A sandbox's resumed process, once it lists it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    /// A sandbox's conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
}

/// Where a new agent starts: a tmux Agents window, a new terminal window, or no terminal at all
/// (`headless`, for a harness that declares it).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    #[default]
    Tmux,
    Terminal,
    Headless,
}

/// A launch's model and effort; one left out takes the harness's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    /// The model, as the harness names it (`opus`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning effort, as the harness names it (`medium`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }
}

/// Starts an agent on this worker's host or one of its sandboxes.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Its working directory. With `project` empty too, a chat: in Chats, in
    /// a folder Vendetta makes, named from `name`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// The project session whose Agents tab shows it; empty takes the cwd's
    /// git root's, or Chats outside any repository.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The project's record (`list_projects`): with it, `cwd` may be empty,
    /// and the agent starts in its checkout on `place`, cloned there first
    /// when it can be.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
    /// Where it runs: `host` or a sandbox; `auto` for the computer the
    /// coordinator picks in turn, which the answer's `place` names; the
    /// project's `default_place` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// The coordinator picked this place for a launch on `auto`: refused, for
    /// the next computer to be asked, where the harness is missing or signed
    /// out, lacks the login of the `model` of a `fit`, or the repository can't be read, before anything is saved.
    #[serde(default, skip_serializing_if = "off")]
    pub picked: bool,
    /// A folder inside the checkout, relative, for a launch by `project_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    /// The SSH host of `[hosts]` the project's own sandbox is made on,
    /// when this launch makes it; this host when absent.
    #[serde(default, rename = "host", skip_serializing_if = "Option::is_none")]
    pub on_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_profile: Option<Profile>,
    /// Where the agent starts: `tmux` (regular, in a terminal), `terminal` (a new terminal
    /// window), or `headless` (without a terminal). Absent takes the team's or computer's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    /// The terminal, such as tmux or kitty, when not `[launch] terminal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The provider's model; its default when absent, or for an agent a
    /// manager creates, its workflows' team setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The provider's effort, as `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// A form named `model` and `effort`, by what most computers start with:
    /// what does not start here is left out instead of refused.
    #[serde(default, skip_serializing_if = "off")]
    pub fit: bool,
    /// The login it starts on: a provider its harness runs on and its
    /// source. Absent: its harness's `default_login`, or where placement
    /// denies that, the first one allowed. Refused `login_unavailable` while
    /// the coordinator cannot serve one named `coordinator`, `login_denied`
    /// where a placement rule denies it: named without its source, each of
    /// that provider's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginPick>,
    /// The manager whose team the new agent joins, muted, from its start: no
    /// listing shows it without that manager. Default: the calling agent,
    /// which becomes a manager if it was not one; none for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// Start a manager, briefed with its team and `task` once it takes input.
    #[serde(default, skip_serializing_if = "off")]
    pub manager: bool,
    /// The conversations the new manager manages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// The owner's request for the new manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// What the new manager's agents run with, by provider.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub team: BTreeMap<String, Choice>,
    /// A named role a workflow applying in its project declares
    /// (`[roles.NAME]`): the agent reads its text after its base role's, and
    /// starts on its harness, model, and effort unless the create names them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// A first prompt for a new agent (not a manager, whose is `task`): sent
    /// once it takes input, through `send_message`'s guards, never replayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The new conversation goes once idle for `[auto_delete] ephemeral_after`.
    #[serde(default, skip_serializing_if = "off")]
    pub ephemeral: bool,
    /// The first message, or a manager's request, names files on this host, which a project
    /// sandbox's agent cannot read: refused there.
    #[serde(default, skip_serializing_if = "off")]
    pub files: bool,
    /// Photos sent with the first message, as `send_image` takes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::MessageImage>,
    /// Check the first message, start the agent, and answer at once with its
    /// `process_key`, sending nothing: the caller delivers the message with
    /// [`DeliverFirst`]. A manager's brief waits for that call too.
    #[serde(default, skip_serializing_if = "off")]
    pub defer_prompt: bool,
    /// Check everything a launch would, start nothing, and answer
    /// `{checked: true}`.
    #[serde(default, skip_serializing_if = "off")]
    pub check_only: bool,
    /// With `chat`: save the first message on the agent's computer before anything starts, also with
    /// `check_only`, under the chat's id as its `request`. It goes to the agent once that runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_first: Option<SaveFirst>,
    /// The id of the chat it is started for, a UUID its caller made: the agent
    /// carries it in its environment, and `list_agents` returns it as `chat`. A harness declaring
    /// `session_at_launch` takes it as its conversation's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// The agent that creates it, by conversation or process key, for a caller
    /// no agent runs: `VENDETTA_AGENT`. The agent that runs the caller wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
}

request!(CreateAgent = "create_agent" => Created);

/// How a first message is saved ([`CreateAgent::save_first`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveFirst {
    /// The files its words name, as `send_message` takes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

/// Whether `error` is a worker's refusal of a field of a new chat's create, which it is too old to
/// know.
pub fn refuses_chat(error: &str) -> bool {
    ["chat", "save_first", "fit"]
        .iter()
        .any(|field| error.contains(&format!("unknown field `{field}`")))
}

/// [`refuses_chat`], as the owner reads it: `what` is `computer NAME` or `sandbox NAME`.
pub fn runs_older(what: &str) -> String {
    format!("The {what} runs an older Vendetta. Update it, then try again.")
}

/// Whether `error`, a computer's answer to a launch, says that nothing started
/// there and another computer may do better: Auto asks the next one. Any other,
/// and one whose answer was lost, ends the launch.
pub fn asks_the_next(error: &str) -> bool {
    use super::projects::refusals as code;
    let codes = [
        code::UNKNOWN,
        code::NO_CHECKOUT,
        code::UNREACHABLE,
        code::WORKER_UNREACHABLE,
        code::HARNESS_DENIED,
        code::LOGIN_DENIED,
        code::LOGIN_UNAVAILABLE,
        code::HARNESS_NOT_READY,
        crate::WORKER_STARTING,
    ];
    // A computer that tells no harnesses yet says in words that it has not this one.
    let older = [
        "Unsupported provider",
        "provider must be one of",
        "'s plugin is off",
        "is not on the worker's PATH",
        "is not an executable file",
        "runs an older Vendetta",
    ];
    // Said also of one that ran the launch and was then removed.
    if error.starts_with(super::coordinator::WORKER_REMOVED) {
        return false;
    }
    codes.iter().any(|code| {
        error
            .strip_prefix(code)
            .is_some_and(|rest| rest.starts_with(':'))
    }) || older.iter().any(|words| error.contains(words))
}

/// Why no computer starts `harness`: each that refused, by name, with its reason.
pub fn none_starts(harness: &str, refusals: &[(String, String)]) -> String {
    let code = |why: &str| {
        let (code, _) = why.split_once(": ")?;
        let is = !code.is_empty() && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        is.then(|| code.to_owned())
    };
    // The code they share, for who reads it; none in the sentences.
    let shared = refusals.first().and_then(|(_, why)| code(why));
    let shared = shared.filter(|shared| {
        refusals
            .iter()
            .all(|(_, why)| code(why).as_ref() == Some(shared))
    });
    let first = shared.unwrap_or_else(|| super::projects::refusals::HARNESS_NOT_READY.to_owned());
    let mut text = format!("{first}: No computer can start {harness} now.");
    for (computer, why) in refusals {
        let why = code(why).map_or(why.as_str(), |code| &why[code.len() + 2..]);
        text += &format!(" On {computer}: {}.", why.trim_end_matches('.'));
    }
    text
}

/// What [`CreateAgent`] did: checked it, with `check_only`, began to
/// make its place, or started it.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Created {
    Checked(Checked),
    Making(Box<Making>),
    Launched(Box<Launched>),
}

/// A launch [`CreateAgent`] checked and did not start.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Checked {
    pub checked: bool,
    /// The conversation its first message is saved for (`save_first`): it goes once the agent runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The project sandbox it would start in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// The place it would start on, of a launch by `project_id` or `place`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// The kind of the run it would make first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<super::hosts::RunKind>,
}

/// The job making the launch's place first: nothing started, and the same
/// launch is asked again on `place` once it is done.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Making {
    pub job: super::people::Job,
    /// A run's is its name.
    pub place: String,
    /// The kind of the run it makes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<super::hosts::RunKind>,
    /// The project it clones there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone: Option<Cloning>,
}

/// A project's clone a launch waits for.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Cloning {
    /// Its origin, with no login in it.
    pub url: String,
    /// The folder, on a host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
    /// The host its new sandbox is made on, when one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Where a new agent started.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "placement", rename_all = "lowercase")]
pub enum Launched {
    /// In a new terminal window, outside every host.
    Terminal(InTerminal),
    /// In its project's Agents tab of a terminal.
    Managed(Box<Managed>),
}

/// An agent started in a terminal window of its own.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct InTerminal {
    /// The cwd's git root's name.
    pub project: String,
    pub cwd: String,
    pub provider: String,
    pub launch_token: Option<String>,
    pub next: String,
    /// The login it started on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<crate::rpc::ui::AgentLogin>,
}

/// An agent started in a host's pane.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Managed {
    /// `session:window.pane`; empty, as the three after it, for a headless one.
    pub target: String,
    pub tmux_session_id: String,
    pub window: String,
    pub pane: String,
    pub project: String,
    pub provider: String,
    pub launch_token: Option<String>,
    pub server_key: String,
    /// It joined its starter's team muted.
    pub muted: bool,
    pub ephemeral: bool,
    pub next: String,
    /// The login it started on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<crate::rpc::ui::AgentLogin>,
    /// The computer a launch on `auto` got, or the sandbox there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Its process, while discovery has not named another: what
    /// `deliver_first` takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    /// Why it has no `process_key`: its pane's process could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_error: Option<String>,
    /// Its conversation, once a first message or brief named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// Whether its first message was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_error: Option<String>,
    /// Still starting when the launch returned: its first message is held,
    /// and goes once it takes input while its process runs.
    #[serde(default, skip_serializing_if = "off")]
    pub prompt_held: bool,
    /// Its first message is saved (`save_first`), whatever `prompted` and `prompt_held` say.
    #[serde(default, skip_serializing_if = "off")]
    pub saved: bool,
    /// It is a manager.
    #[serde(default, skip_serializing_if = "off")]
    pub manager: bool,
    /// Whether the manager's brief was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub briefed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_error: Option<String>,
    /// Still starting when the launch returned: its brief is held, and goes
    /// once it takes input while its process runs.
    #[serde(default, skip_serializing_if = "off")]
    pub brief_held: bool,
    /// Started for a manager: whether it joined the manager's team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_error: Option<String>,
    /// Why its named role was not saved, when it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_error: Option<String>,
    /// Why the name it was given was not saved, for a harness that takes
    /// none at launch, when it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_error: Option<String>,
    /// Started in a project sandbox: `target` and `pane` are the host's
    /// attach pane, and this the sandbox's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxPane>,
    /// Started in another person's shared project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedWith>,
}

/// Where a sandbox's agent started, in the sandbox.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxPane {
    pub name: String,
    pub state: crate::SandboxState,
    pub target: String,
    pub pane: Option<String>,
    /// The host's pane attached to the sandbox.
    pub host_pane: Option<String>,
}

/// The person whose shared project an agent started in.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharedWith {
    pub person: String,
}

/// One bounded wait for an agent `create_agent {defer_prompt}` started to
/// take input, then its first message sent once, through `send_message`'s
/// guards. Never retried by the worker: a caller asks again only after an
/// outcome that sent nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverFirst {
    /// The launch receipt's `process_key`, or the conversation key a
    /// previous reply named.
    pub agent: String,
    /// The receipt's `server_key` and `pane`, which find the agent while
    /// discovery names another process in its pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::MessageImage>,
    /// The first message's own id, as `send_message` takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// It is a manager, whose brief `create_agent {defer_prompt}` left to
    /// this call: the message goes in it as the request.
    #[serde(default, skip_serializing_if = "off")]
    pub brief: bool,
    /// How long this call waits, at most 15000.
    pub wait_ms: u64,
}

request!(DeliverFirst = "deliver_first" => Delivered);

/// What became of one [`DeliverFirst`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FirstOutcome {
    /// The agent took the first message.
    Sent,
    /// The agent takes input, and there was no message to send.
    Ready,
    /// Still starting; nothing was sent.
    Waiting,
    /// A provider dialog in its terminal waits for the owner; nothing was sent.
    NeedsYou,
    /// Its process is gone; nothing was sent.
    Gone,
    /// It takes input but refused the message; nothing was sent.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Delivered {
    pub outcome: FirstOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The agent's conversation, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The message's row, as `send_message` says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<super::conversation::GivenRow>,
}

/// The login a create starts on: a provider, and its source; no source
/// takes that provider's configured one, or where placement denies that, its
/// other (`--login PROVIDER`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginPick {
    pub provider: crate::LoginProvider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::rpc::ui::LoginSource>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_no_computer_starts_it_reads_as_sentences() {
        let refusal = |computer: &str, why: &str| (computer.to_owned(), why.to_owned());
        assert_eq!(
            none_starts(
                "claude",
                &[
                    refusal("a", "no_checkout: the repository can't be read"),
                    refusal("b", "it is not linked."),
                ]
            ),
            "harness_not_ready: No computer can start claude now. \
             On a: the repository can't be read. On b: it is not linked."
        );
        assert_eq!(
            none_starts("claude", &[refusal("a", "no_checkout: it can't be read")]),
            "no_checkout: No computer can start claude now. On a: it can't be read."
        );
        assert_eq!(
            none_starts("claude", &[]),
            "harness_not_ready: No computer can start claude now."
        );
    }
}
