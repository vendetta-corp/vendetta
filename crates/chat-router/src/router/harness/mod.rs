//! The shared harness: a scripted worker (`Harness`), the fake transport and transcribers, and fixtures every stage uses.

use super::*;
use parking_lot::Mutex;
use tempfile::TempDir;

#[cfg(feature = "testing")]
pub use crate::testing::*;

/// The harnesses the scripted worker lists, as the shipped ones declare
/// themselves.
pub fn fixture_harnesses() -> vendetta_protocol::Harnesses {
    serde_json::from_value(fixture_harnesses_json()).unwrap()
}

pub(super) fn fixture_harnesses_json() -> Value {
    let harness = |id: &str, name: &str, capabilities: &[&str], launchable: bool| {
        json!({"id": id, "name": name,
               "icon": {"glyph": "\u{f121}", "fallback": name, "color": "#89b4fa"},
               "capabilities": capabilities, "efforts": [], "launchable": launchable,
               "running": true})
    };
    let mut claude = harness(
        "claude",
        "Claude",
        &[
            "launch",
            "transcripts",
            "defers_baseline",
            "reads_since_start",
            "native_interaction",
            "mod_bridge",
            "names_messages",
            "delivers_now",
            "native_reports",
            "names_at_launch",
            "resumes_from_file",
            "changes_model_live",
            "session_profiles",
            "usage_limits",
            "sandboxes",
        ],
        true,
    );
    claude["reset_refusal"] = json!(
        "Claude conversation reset is local-only. Use /clear in the native Claude terminal. Nothing was sent."
    );
    json!([
        harness(
            "codex",
            "Codex",
            &["launch", "transcripts", "usage_limits", "reads_since_start"],
            true
        ),
        harness(
            "omp",
            "OMP",
            &[
                "launch",
                "transcripts",
                "defers_baseline",
                "reads_since_start",
                "native_images",
                "native_interaction",
                "native_reports",
                "resumes_from_file",
                "resets_from_chat",
                "queues_prompts",
                "delivers_now",
                "question_notes",
                "changes_model_live",
                "session_profiles"
            ],
            true,
        ),
        claude,
        harness(
            "opencode",
            "OpenCode",
            &[
                "launch",
                "transcripts",
                "plugin_transcripts",
                "defers_baseline",
                "reads_since_start",
                "names_messages",
                "native_images",
                "native_interaction"
            ],
            true
        ),
        harness("agy", "Antigravity", &[], false),
    ])
}

pub fn hub_snapshot(generation: &str, count: usize) -> Value {
    json!({"generation":generation,"complete":true,"errors":[],"timezone":"Europe/Athens",
            "as_of":"2026-10-01T12:00:00Z","tasks":
            (0..count).map(|index| json!({"id":format!("task-{index:04}"),
                "title":format!("Private task {index}: **literal** {}", "x".repeat(160)),
                "status":"pending","priority":"normal","project_ids":[]})).collect::<Vec<_>>()})
}

pub fn enable_hub(directory: &TempDir, harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    harness.lock().hub_snapshot_path = Some(directory.path().join("snapshot.json"));
    configure_master(harness, router);
    harness
        .lock()
        .services
        .push(json!({"name": "tasks", "plugin": "hub", "methods": []}));
    router.discover().unwrap();
}

/// Pushes the event that tells of a change.
pub type Tell = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct Harness {
    /// Voice downloads fail as too large for the transport to fetch.
    pub oversized_voice: bool,
    /// The worker refuses every mutation with this text, for a sandbox.
    pub sandbox_refusal: Option<String>,
    /// Pages a sandbox serves by name, and image files by path inside it.
    pub sandbox_pages: HashMap<String, Vec<u8>>,
    pub sandbox_files: HashMap<String, Vec<u8>>,
    /// Files readable on the agent's worker (`read_agent_file`), by path.
    pub remote_files: HashMap<String, Vec<u8>>,
    /// Simulated transport/control error on `read_agent_file`.
    pub remote_file_error: Option<String>,
    /// Files the transport keeps, by document id.
    pub kept_files: HashMap<String, PathBuf>,
    /// Files written on the agent's worker (`stage_agent_file`), by upload:
    /// their bytes so far, and their path once whole.
    pub staged: HashMap<String, (Vec<u8>, Option<String>)>,
    /// The receipt `resume_agent` gives instead of a host terminal's.
    pub resume_receipt: Option<Value>,
    /// Listings `list_agents` gives first, one per call, before `agents`.
    pub listings: std::collections::VecDeque<Vec<Value>>,
    /// Listings queued once `resume_agent` runs, as a lagging sandbox's.
    pub listings_after_resume: Vec<Vec<Value>>,
    /// The worker refuses reading transcripts with this text.
    pub refuse_reads: Option<String>,
    /// Agents, by handle, whose reads the worker never answers.
    pub silent: std::collections::HashSet<String>,
    /// As `silent`, but whether they are there it still answers.
    pub silent_reads: std::collections::HashSet<String>,
    /// No place of an agent's says whether it is there.
    pub silent_places: bool,
    /// The reads left unanswered for those two, and the agents they were about.
    pub hung: Vec<(String, String)>,
    /// It opens a chat for what ended while the router was away, as the apps' do.
    pub opens_missed: bool,
    /// The chats without a computer's name an app opened.
    pub opened_unnamed: Vec<Destination>,
    /// How long each page asked of a worker may still take; it hands over none.
    pub silent_pages: Option<Vec<std::time::Duration>>,
    /// The platform's root chat, when it has one.
    pub root: Option<Destination>,
    /// The worker's fired alerts, newest first.
    pub alerts: Vec<Value>,
    /// The conversations the worker says nothing was ever saved of.
    pub unsaved: std::collections::HashSet<String>,
    /// A worker too old to know `conversation_unsaved`.
    pub unsaved_unknown: bool,
    /// The worker's notes for agents' chats, oldest first.
    pub notes: Vec<Value>,
    /// Notes between people in the shared chat of `conversation-a`.
    pub person_notes: Vec<Value>,
    /// Why the worker that keeps them doesn't answer for them.
    pub fail_person_notes: Option<&'static str>,
    /// Only for chats with this in their key.
    pub fail_person_notes_of: &'static str,
    /// The worker's tracked prompts, as `prompts` lists them.
    pub prompts: Vec<Value>,
    /// Prompts whose worker does not answer `prompts`.
    pub unanswered: Vec<&'static str>,
    /// Open secret requests, as `secret_requests` lists them; a decision
    /// ends one.
    pub secret_requests: Vec<Value>,
    /// The other workers that do not answer `secret_requests`, by id.
    pub secrets_unanswered: Vec<String>,
    /// Those are not linked, so none was asked.
    pub secrets_unlinked: bool,
    /// Each `secret_requests`' arguments, in order.
    pub secret_reads: Vec<Value>,
    /// `secret_decide` is refused with this, as before it leaves the worker.
    pub refuse_secret_decide: Option<String>,
    /// Each `secret_decide`'s arguments, in order.
    pub secret_decisions: Vec<Value>,
    /// The grants `secret_grants` lists.
    pub secret_grants: Vec<Value>,
    /// This platform's approvals are off at the worker.
    pub secret_approvals_off: bool,
    pub idle_activity: Option<String>,
    pub idle_eligible: bool,
    pub idle_state_path: Option<PathBuf>,
    pub status_enabled: bool,
    /// How status cards are drawn: the platform's, else `PlainDrawing`.
    pub drawing: Option<Arc<dyn crate::StatusDrawing>>,
    /// The controls a Discord transport routes, checked on every send.
    pub discord_callbacks: Option<fn(&str) -> bool>,
    pub silent_renames: bool,
    /// Its messages kept in memory, as the app's are: commits before its deliveries are queued.
    pub shows_from_memory: bool,
    pub started_agents: Option<Vec<Value>>,
    pub fail_master_start: bool,
    pub fail_list_sessions: bool,
    pub master_start_state: Option<PathBuf>,
    pub readiness_block: Option<String>,
    pub telegram: bool,
    /// The transport says it is Discord.
    pub discord: bool,
    pub acknowledgments: Vec<(Destination, String, InputOutcome)>,
    pub acknowledgment_state_path: Option<PathBuf>,
    pub fail_acknowledgment: bool,
    pub fail_callback: bool,
    pub status_creates: Vec<(Destination, Value)>,
    pub status_reads: Vec<(Destination, String, Value)>,
    pub fail_status_create: bool,
    pub fail_status_before_dispatch: bool,
    pub defer_status_create: Option<Duration>,
    pub fail_status_read: bool,
    pub missing_status: bool,
    pub status_state_path: Option<PathBuf>,
    pub fail_interrupt: bool,
    /// What `read_agent_question` is refused with.
    pub question_refused: Option<&'static str>,
    /// Why the worker refuses every Stop.
    pub refuse_interrupt: Option<&'static str>,
    /// Why a Send now interrupt stops nothing (`taken`, `after_turn`).
    pub send_now_refused: Option<&'static str>,
    pub agents: Vec<Value>,
    pub history: Vec<Value>,
    pub transcript_history: Vec<Value>,
    pub history_reads: usize,
    /// `read_agent_history` fails with this worker error, as while a sandbox restarts.
    pub fail_history: Option<&'static str>,
    pub resumed_agents: Option<Vec<Value>>,
    pub fail_resume: bool,
    pub resume_state_path: Option<PathBuf>,
    pub after_read: Option<Vec<Value>>,
    /// The history as it is once a read of it was answered, and what tells of that.
    pub after_history: Option<(Vec<Value>, Tell)>,
    pub fail_discovery: bool,
    /// The worker just started and has not found the agents' terminals.
    pub partial_listing: bool,
    /// After so many listings more, one fails, as on a connection that ended.
    pub fail_listing_after: Option<usize>,
    pub fail_input: bool,
    /// `read_agent_messages` fails, as for an agent another worker cannot read.
    pub fail_messages: bool,
    pub reject_input: bool,
    pub input_receipt: Option<Value>,
    /// The agents listed from the next message handed to one on.
    pub agents_on_input: Option<Vec<Value>>,
    pub reset_state_path: Option<PathBuf>,
    pub after_reset: Option<Vec<Value>>,
    pub after_baseline: Option<Vec<Value>>,
    pub break_store_on_baseline: Option<PathBuf>,
    pub fail_create: bool,
    /// What `opened_for` answers, by the agent's process key.
    pub opened: HashMap<String, crate::Opened>,
    pub groups_projects: bool,
    pub group_creates: Vec<String>,
    /// `arrange_group` calls: group, project, rename, first.
    pub arranged_groups: Vec<(String, String, bool, bool)>,
    /// `move_chats` calls: from, into, threads.
    pub moved_chats: Vec<(String, String, Option<Vec<String>>)>,
    /// `place_first` calls.
    pub placed_first: Vec<Destination>,
    pub fail_group: Option<String>,
    pub group_receipt: Option<String>,
    pub destination_group: Option<Option<String>>,
    pub group_state_path: Option<PathBuf>,
    pub stop_after_group: Option<Arc<AtomicBool>>,
    pub fail_send_at: Option<usize>,
    pub refuse_send_at: Option<(usize, Option<Duration>)>,
    pub stop_on_read: Option<Arc<AtomicBool>>,
    /// What the agents become once the owner's next message was matched to
    /// its agent, which takes this many listings, before that agent is
    /// checked again to send it.
    pub change_before_send: Option<(usize, Vec<Value>)>,
    /// Set as the last of `listings` is given.
    pub stop_after_listings: Option<Arc<AtomicBool>>,
    pub stop_after_input: Option<Arc<AtomicBool>>,
    pub break_store_after_input: Option<PathBuf>,
    pub stop_after_send: Option<Arc<AtomicBool>>,
    pub batches: HashMap<Option<String>, Value>,
    pub commentary: std::collections::VecDeque<Value>,
    pub todos: Option<Value>,
    /// What `agent_info` answers; unset, it fails.
    pub info: Option<Value>,
    pub after_todos: Option<Vec<Value>>,
    /// Told of the agents `after_todos` lists, while they are read.
    pub hears_todos: Option<Arc<crate::inbox::Inbox>>,
    /// Each chat's Progress strip as shown, in order: `null` when cleared.
    pub strips: Vec<(Destination, Value)>,
    /// What `read_agent_todos` says of support; else whether `todos` is set.
    pub supported_todos: Option<bool>,
    /// Something else was posted in the chat since its newest tracked send.
    pub posted_since: bool,
    pub tracked: Vec<(Destination, String)>,
    pub edits: Vec<(Destination, String, Value)>,
    pub fail_edit: bool,
    pub fail_edit_only: bool,
    pub fail_edit_at: Option<usize>,
    /// Edits fail as Telegram's do: "gone", "refused" (429), or "uncertain".
    pub edit_failure: Option<&'static str>,
    /// No message that holds this can be made.
    pub fail_render_of: Option<&'static str>,
    pub paginate_plain: bool,
    pub cleared_keyboards: Vec<(Destination, String)>,
    pub calls: Vec<(String, Value)>,
    /// The `request` of each `send_message` that has one, in order; `calls` has them without it.
    pub sent_as: Vec<String>,
    /// The messages whose devices were told to send them again.
    pub lost: Vec<String>,
    /// The platform gives a message again itself, from `rich_updates`; and what it is to keep.
    pub gives_again: bool,
    pub kept: Vec<i64>,
    /// Each retried command's method and `request_id`, asks again included;
    /// `calls` has them without it.
    pub request_ids: Vec<(String, String)>,
    /// The worker's answers by request ID, as it keeps them.
    pub answered: HashMap<String, Value>,
    /// This method's next answer is lost with the link, after it ran.
    pub lose_answer: Option<&'static str>,
    /// The worker refuses a history deletion's plan, so /delete deletes the topic alone.
    pub refuse_history_plan: bool,
    /// Another Delete takes the conversation as `plan_history_deletion` is asked.
    pub history_taken: bool,
    /// Another worker's answer to `delete_agent`; it deletes when none.
    pub delete_agent_reply: Option<std::result::Result<Value, &'static str>>,
    /// The computer of another worker's conversations is off: their deletion waits.
    pub away: bool,
    /// The deletions that wait, as the worker lists them.
    pub waiting_deletions: Vec<Value>,
    /// `delete_history` fails, once its caller's state file shows the intent handed over.
    pub fail_history_deletion: Option<PathBuf>,
    /// `list_history` fails after this many answers.
    pub history_answers: Option<usize>,
    /// What `list_history` is refused with, asked for another worker's conversation.
    pub history_refusal: Option<String>,
    /// `list_history` says that one it leaves out may still be there.
    pub history_incomplete: bool,
    /// The refusal of any history read once an agent was stopped.
    pub history_refused_once_stopped: Option<&'static str>,
    /// What `process_gone` answers: proven gone, and because its project was removed.
    pub gone: (bool, bool),
    /// Processes proven gone, apart from that.
    pub gone_processes: Vec<String>,
    /// The conversations `list_history` says were deleted for good.
    pub deleted: HashSet<String>,
    /// The conversations `list_history` says their process left.
    pub recorded: Vec<String>,
    /// Every chat has a reply the owner has not read, or a message of theirs waiting.
    pub owner_not_done: bool,
    /// How `process_gone` says each process was ended, by its key.
    pub ended: HashMap<String, &'static str>,
    /// Linked to a coordinator, as `coordinator_status` answers.
    pub linked: bool,
    /// This endpoint's worker id in its fleet, as `coordinator_status` answers.
    pub fleet_id: Option<String>,
    /// What `coordinator_status` says of the coordinator's app and this worker's
    /// name (`app_url`, `worker_name`).
    pub fleet_app: Option<(String, String)>,
    /// `coordinator_status` fails.
    pub fail_fleet: bool,
    /// `list_workers`' answer, where the coordinator answers it; refused if none.
    pub workers: Option<Value>,
    pub documents: HashMap<String, Vec<u8>>,
    pub document_downloads: usize,
    pub after_document: Option<Vec<Value>>,
    pub after_document_question: Option<Value>,
    pub updates: Vec<(i64, String, Destination, bool)>,
    pub rich_updates: Vec<Incoming>,
    pub photos: HashMap<String, Vec<u8>>,
    pub voices: HashMap<String, Vec<u8>>,
    pub photo_downloads: usize,
    pub voice_downloads: usize,
    pub transcriptions: usize,
    pub fail_transcription: bool,
    pub after_transcription: Option<Vec<Value>>,
    pub after_transcription_question: Option<Value>,
    pub questions: HashMap<String, Value>,
    pub native_images: HashSet<String>,
    pub reject_answer: bool,
    pub answer_receipt: Option<Value>,
    pub question_call: Option<String>,
    /// The conversations have no transcript of their plugin's.
    pub unwritten: bool,
    pub sent_images: Vec<(Destination, Vec<u8>, Option<String>)>,
    /// Linked documents attach, as on a chat service, up to 1 KiB each.
    pub takes_files: bool,
    /// Pages on the agent's worker (`read_page`), by name.
    pub worker_pages: HashMap<String, Vec<u8>>,
    /// This worker's own app (`app_address`).
    pub app_url: Option<String>,
    /// Linked pages attach, as in the app.
    pub shows_pages: bool,
    /// Whose pages each final reply may show.
    pub page_homes: Vec<super::pages::Home>,
    /// Whose `read_page` says its pages are: its `person` and `sandbox`.
    pub page_owner: Value,
    /// Optional document byte limit for `linked_files` (defaults to 1024).
    pub linked_file_limit: Option<u64>,
    /// The router runs away from its worker, as the coordinator's app does.
    pub away_from_worker: bool,
    /// The router shows its worker's agents alone, as that worker's own app does.
    pub own_alone: bool,
    pub linked_files: Option<crate::linked_files::LinkedFiles>,
    /// Documents sent: their name, bytes, and link's text.
    pub sent_files: Vec<(String, Vec<u8>, String)>,
    pub callbacks: Vec<(String, String)>,
    /// The texts of `callbacks` that said a press did nothing.
    pub refusals: Vec<String>,
    pub views: Vec<(String, Value)>,
    pub private_callbacks: HashSet<String>,
    pub fail_view: bool,
    pub stop_after_view: Option<Arc<AtomicBool>>,
    pub sent: Vec<Value>,
    pub send_attempts: usize,
    pub creates: usize,
    pub renamed: Vec<String>,
    /// The state file to read at each effect (a rename, send, edit, topic
    /// creation, or mutating worker call) into `effect_states`: what a
    /// crash at that effect would leave.
    pub effect_state: Option<PathBuf>,
    pub effect_states: Vec<(String, Value)>,
    pub rename_outcomes: std::collections::VecDeque<RenameOutcome>,
    pub fail_rename_read: bool,
    pub rename_reads: usize,
    pub confirmed_names: Vec<String>,
    pub remote_name: Option<String>,
    pub fail_confirm: bool,
    /// The Master's terminal takes nothing yet, so its start is not confirmed.
    pub fail_confirm_start: bool,
    pub break_store_on_rename: Option<PathBuf>,
    pub stop_after_rename: Option<Arc<AtomicBool>>,
    pub deleted_topics: Vec<Destination>,
    pub fail_delete: bool,
    pub fail_close: bool,
    pub reject_close: bool,
    /// A closed agent does not exit in time.
    pub close_stopping: bool,
    /// Why a closed agent's turn goes on without it.
    pub close_continues: Option<String>,
    pub lifecycle: Vec<&'static str>,
    pub deletions: Vec<Deletion>,
    pub replaced: Vec<(String, String)>,
    pub hub_snapshot_path: Option<PathBuf>,
    /// What `services` lists.
    pub services: Vec<Value>,
    /// Schedule runs a plugin tracks: status and eligibility, by schedule.
    pub runs: HashMap<String, (String, bool)>,
    /// The tracked messages the transport still shows, when it can tell.
    pub shown: Option<HashSet<String>>,
    /// The transport offers Allow/Deny, as the app does.
    pub approval_buttons: bool,
    /// The transport draws question cards, as the app does.
    pub question_cards: bool,
    /// Input sent during a question waits for it, as the app's does.
    pub holds_behind_questions: bool,
    /// Receipts shown on the owner's messages, by message.
    pub input_deliveries: Vec<(String, Option<crate::app_wire::Receipt>)>,
    /// Where the last of them went.
    pub delivered_to: Option<Destination>,
    /// The owner's messages Cancel was offered on.
    pub cancellables: Vec<String>,
    /// What each waiting message was shown to wait for.
    pub waits: Vec<(String, String)>,
    /// What each `hear_prompt` said, and whether its answer is lost.
    pub heard: Vec<Value>,
    pub fail_hearing: bool,
    /// The recordings kept for each of the owner's messages.
    pub recordings: HashMap<String, Vec<String>>,
    /// The worker's answer to `cancel_prompt`; it cancels when none.
    pub cancel_reply: Option<Value>,
    /// The permission dialog open in the agent, as its bridge reads it.
    pub approvals: Vec<Value>,
    /// The answer's receipt; else accepted for the open dialog.
    pub approval_receipt: Option<Value>,
    /// What `answer_agent_approval` is refused with, before it reaches the agent.
    pub approval_refusal: Option<String>,
    /// The agents, by id, whose terminal cannot be read: what is open there
    /// is not known, and a typed prompt is refused.
    pub unread_terminals: Vec<String>,
    /// The dialog a Mod alone still tells of there.
    pub unread_dialog: Option<Value>,
    /// The agents, by id, `read_agent` fails for whatever it is asked.
    pub failing_reads: Vec<String>,
    /// Why the terminal takes no message though no dialog is open there.
    pub terminal_held: Option<String>,
    /// Messages reach the agent past its terminal: a background server has them.
    pub past_terminal: bool,
    /// The dialog `read_agent_dialog` answers with.
    pub dialog: Option<Value>,
    /// `read_agent_dialog` fails.
    pub fail_dialog_reads: bool,
    /// Closes that dialog as soon as an agent's readiness was asked, so a
    /// second question finds it gone.
    pub closes_once_asked: bool,
    /// `answer_agent_dialog`'s receipt; else answered for the open dialog.
    pub dialog_receipt: Option<Value>,
    /// The dialog the agent opens once the open one is answered.
    pub next_dialog: Option<Value>,
    /// A dialog the bridge finds holding the terminal as the next message
    /// is sent: that message is refused `terminal_prompt`, the agent reads
    /// `input`, and this is open.
    pub dialog_on_input: Option<Value>,
    /// How each settled permission dialog ended, by its message.
    pub settled: Vec<(String, crate::app_wire::ApprovalDecision)>,
    /// Cards that lost their buttons saying how they can still be answered.
    pub unanswerable: Vec<(String, crate::app_wire::Answerable)>,
    /// The chats the transport was last told of.
    pub chats: Option<Vec<crate::Chat>>,
    /// A mute reaches listings only when the test says so.
    pub mute_lags: bool,
    /// The transport's quiet switch, and its state at each send.
    pub quiet: bool,
    pub sent_quiet: Vec<bool>,
    /// The chat of each send.
    pub sent_chats: Vec<Destination>,
    /// The transport's routine switch, and its state at each send.
    pub routine: bool,
    pub sent_routine: Vec<bool>,
    /// The transport's flagged switch, and its state at each send.
    pub flagged: bool,
    pub sent_flagged: Vec<bool>,
    /// The transport's alerting switch, and its state at each send.
    pub alerting: bool,
    pub sent_alerting: Vec<bool>,
}

pub fn destination(thread: Option<&str>) -> Destination {
    Destination {
        channel: "owner".into(),
        thread: thread.map(str::to_owned),
        group: None,
    }
}

impl Harness {
    /// Whether the owner's message is marked waiting: as the app's hub, which takes Cancel and a
    /// reason for no other, and after a restart knows of none until it is marked again.
    pub fn shows_waiting(&self, message: &str) -> bool {
        let mut shown = self.input_deliveries.iter().rev();
        let last = shown.find(|(id, _)| id == message);
        last.is_some_and(|(_, last)| *last == Some(crate::app_wire::Receipt::Waiting))
    }

    /// The owner's messages were handed over: `change_before_send` takes hold.
    pub fn handed_over(&mut self) {
        if let Some((matching, changed)) = self.change_before_send.take() {
            let now = std::mem::replace(&mut self.agents, changed);
            self.listings = vec![now; matching].into();
        }
    }

    /// Whether the terminal of the agent `args` names cannot be read.
    fn unread(&self, args: &Value) -> bool {
        self.unread_terminals.iter().any(|id| args["id"] == *id)
    }

    fn record_effect(&mut self, effect: &str) {
        let Some(path) = self.effect_state.clone() else {
            return;
        };
        let (_, state) = StateFile::open(path).unwrap();
        let state = state.expect("state written before an effect");
        self.effect_states
            .push((effect.into(), serde_json::to_value(&state).unwrap()));
    }
}

mod helpers;
mod transport;
mod worker;

pub use helpers::*;
pub use transport::*;
pub use worker::*;
