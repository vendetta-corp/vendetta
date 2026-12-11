//! The shared harness: a scripted worker (`Harness`), the fake transport and transcribers, and fixtures every stage uses.

use super::*;
use crate::Capabilities;
use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

#[cfg(feature = "testing")]
pub use crate::testing::*;

/// The harnesses the scripted worker lists, as the shipped ones declare
/// themselves.
pub fn fixture_harnesses() -> vendetta_protocol::Harnesses {
    serde_json::from_value(fixture_harnesses_json()).unwrap()
}

fn fixture_harnesses_json() -> Value {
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
            &["launch", "native_images", "native_interaction"],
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

#[derive(Default)]
pub struct Harness {
    /// Voice downloads fail as too large for the transport to fetch.
    pub oversized_voice: bool,
    /// The worker refuses every mutation with this text, for a sandbox.
    pub sandbox_refusal: Option<String>,
    /// Pages a sandbox serves by name, and image files by path inside it.
    pub sandbox_pages: HashMap<String, Vec<u8>>,
    pub sandbox_files: HashMap<String, Vec<u8>>,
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
    /// The worker's fired alerts, newest first.
    pub alerts: Vec<Value>,
    /// The worker's notes for agents' chats, oldest first.
    pub notes: Vec<Value>,
    /// Notes between people in the shared chat of `conversation-a`.
    pub person_notes: Vec<Value>,
    /// The worker's tracked prompts, as `prompts` lists them.
    pub prompts: Vec<Value>,
    /// Open secret requests, as `secret_requests` lists them; a decision
    /// ends one.
    pub secret_requests: Vec<Value>,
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
    pub refuse_interrupt: bool,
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
    pub fail_discovery: bool,
    pub fail_input: bool,
    /// `read_agent_messages` fails, as for an agent another worker cannot read.
    pub fail_messages: bool,
    pub reject_input: bool,
    pub input_receipt: Option<Value>,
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
    pub stop_after_input: Option<Arc<AtomicBool>>,
    pub break_store_after_input: Option<PathBuf>,
    pub stop_after_send: Option<Arc<AtomicBool>>,
    pub batches: HashMap<Option<String>, Value>,
    pub commentary: std::collections::VecDeque<Value>,
    pub todos: Option<Value>,
    /// What `agent_info` answers; unset, it fails.
    pub info: Option<Value>,
    pub after_todos: Option<Vec<Value>>,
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
    pub paginate_plain: bool,
    pub cleared_keyboards: Vec<(Destination, String)>,
    pub calls: Vec<(String, Value)>,
    /// Each retried command's method and `request_id`, asks again included;
    /// `calls` has them without it.
    pub request_ids: Vec<(String, String)>,
    /// The worker's answers by request ID, as it keeps them.
    pub answered: HashMap<String, Value>,
    /// This method's next answer is lost with the link, after it ran.
    pub lose_answer: Option<&'static str>,
    /// The worker refuses a history deletion's plan, so /delete deletes the topic alone.
    pub refuse_history_plan: bool,
    /// What `process_gone` answers: proven gone, and because its project was removed.
    pub gone: (bool, bool),
    /// Linked to a coordinator, as `coordinator_status` answers.
    pub linked: bool,
    /// This endpoint's worker id in its fleet, as `coordinator_status` answers.
    pub fleet_id: Option<String>,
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
    pub sent_images: Vec<(Destination, Vec<u8>, Option<String>)>,
    /// Linked documents attach, as on a chat service, up to 1 KiB each.
    pub takes_files: bool,
    /// The router runs away from its worker, as the coordinator's app does.
    pub away_from_worker: bool,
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
    pub break_store_on_rename: Option<PathBuf>,
    pub stop_after_rename: Option<Arc<AtomicBool>>,
    pub deleted_topics: Vec<Destination>,
    pub fail_delete: bool,
    pub fail_close: bool,
    pub reject_close: bool,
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
    /// The owner's messages Cancel was offered on.
    pub cancellables: Vec<String>,
    /// The worker's answer to `cancel_prompt`; it cancels when none.
    pub cancel_reply: Option<Value>,
    /// The permission dialog open in the agent, as its bridge reads it.
    pub approval: Option<Value>,
    /// The answer's receipt; else accepted for the open dialog.
    pub approval_receipt: Option<Value>,
    /// The dialog `read_agent_dialog` answers with.
    pub dialog: Option<Value>,
    /// `answer_agent_dialog`'s receipt; else answered for the open dialog.
    pub dialog_receipt: Option<Value>,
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
    /// The transport's alerting switch, and its state at each send.
    pub alerting: bool,
    pub sent_alerting: Vec<bool>,
}

pub struct FakeTransport(pub Arc<Mutex<Harness>>);

pub struct FakeTranscriber {
    pub harness: Arc<Mutex<Harness>>,
    pub text: String,
}

impl vendetta_transcription::Transcriber for FakeTranscriber {
    fn transcribe(
        &self,
        _audio: vendetta_transcription::Audio,
        _stop: &AtomicBool,
    ) -> Result<String> {
        let mut harness = self.harness.lock();
        harness.transcriptions += 1;
        if let Some(agents) = harness.after_transcription.take() {
            harness.agents = agents;
        }
        if let Some(question) = harness.after_transcription_question.take() {
            harness.questions.insert("live-a".into(), question);
        }
        ensure!(
            !harness.fail_transcription,
            "Synthetic transcription failure"
        );
        Ok(self.text.clone())
    }
}

/// Status cards and the dashboard as plain data, for tests that do not read
/// how a platform draws them.
pub struct PlainDrawing;

impl crate::StatusDrawing for PlainDrawing {
    fn card(&self, entry: &crate::StatusEntry) -> crate::Rendered {
        plain(json!([plain_entry(entry)]))
    }
    fn dashboard(
        &self,
        entries: &[crate::StatusEntry],
        health: &crate::DashboardHealth,
    ) -> Vec<crate::Rendered> {
        vec![plain(json!({
            "entries": entries.iter().map(plain_entry).collect::<Vec<_>>(),
            "observed_ms": health.observed_ms, "available": health.available,
        }))]
    }
    fn view(
        &self,
        entries: &[crate::StatusEntry],
        health: &crate::DashboardHealth,
        filter: &str,
        page: usize,
    ) -> crate::Rendered {
        plain(json!({
            "entries": entries.iter().map(plain_entry).collect::<Vec<_>>(),
            "observed_ms": health.observed_ms, "filter": filter, "page": page,
        }))
    }
    fn inactive_dashboard(&self, first_url: Option<&str>) -> crate::Rendered {
        plain(json!({"inactive": first_url}))
    }
    fn action(&self, data: &str) -> Option<crate::DashboardAction> {
        if data == "d:refresh" {
            return Some(crate::DashboardAction::Refresh);
        }
        let (filter, page) = data.strip_prefix("d:view:")?.split_once(':')?;
        Some(crate::DashboardAction::View {
            filter: filter.into(),
            page: page.parse().ok()?,
        })
    }
}

fn plain(payload: Value) -> crate::Rendered {
    crate::Rendered { payload }
}

fn plain_entry(entry: &crate::StatusEntry) -> Value {
    json!({
        "project": entry.project, "title": entry.title, "provider": entry.provider,
        "kind": entry.kind.label(), "detail": entry.detail, "updated_ms": entry.updated_ms,
        "channel_url": entry.channel_url, "latest_url": entry.latest_url,
        "control_token": entry.control_token, "can_stop": entry.can_stop,
    })
}

impl Transport for FakeTransport {
    fn capabilities(&self) -> Capabilities {
        // Read before the lock below: `platform` takes it too.
        let platform = self.platform();
        let state = self.0.lock();
        Capabilities {
            groups_projects: state.groups_projects,
            owner_chat: crate::owner_chat(platform),
            deletes_unconfirmed: platform == "discord",
            settles_unbound_deletions: platform == "telegram",
            stop_guards_state: platform != "discord",
            retries_voice: matches!(platform, "telegram" | "discord"),
            silent_renames: state.silent_renames,
            shows_from_memory: state.shows_from_memory,
            question_cards: state.question_cards,
            approval_buttons: state.approval_buttons,
            takes_files: state.takes_files,
            away_from_worker: state.away_from_worker,
            ..Capabilities::default()
        }
    }
    fn status_drawing(&self) -> Option<Arc<dyn crate::StatusDrawing>> {
        let harness = self.0.lock();
        harness.status_enabled.then(|| {
            harness
                .drawing
                .clone()
                .unwrap_or_else(|| Arc::new(PlainDrawing))
        })
    }
    fn topic_word(&self) -> &'static str {
        if self.0.lock().telegram {
            "Telegram topic"
        } else {
            "topic"
        }
    }
    fn acknowledge_input(
        &mut self,
        destination: &Destination,
        message_id: &str,
        outcome: InputOutcome,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.acknowledgment_state_path {
            let state: State = on_disk(path)?;
            assert!(state.update.is_none());
            assert!(state.offset.is_some());
            assert!(
                !state
                    .topics
                    .iter()
                    .any(|topic| { matches!(topic.pending, Some(Pending::Input { .. })) })
            );
        }
        harness
            .acknowledgments
            .push((destination.clone(), message_id.into(), outcome));
        ensure!(!harness.fail_acknowledgment, "Reaction receipt lost");
        Ok(())
    }
    fn bot_username(&self) -> Option<&str> {
        Some("owned_bot")
    }

    fn status_root(&self) -> Option<Destination> {
        self.0.lock().status_enabled.then(|| destination(None))
    }
    fn set_chats(&mut self, chats: &[crate::Chat]) {
        self.0.lock().chats = Some(chats.to_vec());
    }
    fn set_quiet(&mut self, quiet: bool) {
        self.0.lock().quiet = quiet;
    }
    fn set_alerting(&mut self, alerting: bool) {
        self.0.lock().alerting = alerting;
    }
    fn status_link(&self, destination: &Destination, message_id: Option<&str>) -> Option<String> {
        self.0.lock().status_enabled.then(|| {
            format!(
                "https://discord.com/channels/1/{}{}",
                destination.thread.as_deref().unwrap_or("2"),
                message_id.map(|id| format!("/{id}")).unwrap_or_default()
            )
        })
    }
    fn create_status(
        &mut self,
        destination: &Destination,
        message: &super::super::Rendered,
    ) -> Result<super::super::StatusCreateOutcome> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.status_state_path {
            let state: State = on_disk(path)?;
            let receipt = if destination.thread.is_some() {
                state
                    .topics
                    .iter()
                    .find(|topic| topic.destination.as_ref() == Some(destination))
                    .and_then(|topic| topic.card.as_ref())
                    .unwrap()
            } else {
                &state
                    .dashboard
                    .iter()
                    .find(|page| page.receipt.creating)
                    .unwrap()
                    .receipt
            };
            assert!(receipt.creating && receipt.message_id.is_none());
        }
        harness
            .status_creates
            .push((destination.clone(), message.payload.clone()));
        ensure!(
            !harness.fail_status_before_dispatch,
            "Status request not dispatched"
        );
        if let Some(delay) = harness.defer_status_create {
            return Ok(super::super::StatusCreateOutcome::Deferred(delay));
        }
        if harness.fail_status_create {
            return Ok(super::super::StatusCreateOutcome::Uncertain);
        }
        Ok(super::super::StatusCreateOutcome::Created(format!(
            "status-{}",
            harness.status_creates.len()
        )))
    }
    fn reconcile_status(
        &mut self,
        destination: &Destination,
        id: &str,
        message: &super::super::Rendered,
    ) -> Result<bool> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.status_state_path {
            let state: State = on_disk(path)?;
            assert!(
                state
                    .topics
                    .iter()
                    .filter_map(|topic| topic.card.as_ref())
                    .chain(state.dashboard.iter().map(|page| &page.receipt))
                    .any(|receipt| receipt.message_id.as_deref() == Some(id) && !receipt.creating)
            );
        }
        harness
            .status_reads
            .push((destination.clone(), id.into(), message.payload.clone()));
        ensure!(!harness.fail_status_read, "Status read unavailable");
        Ok(!std::mem::take(&mut harness.missing_status))
    }
    fn platform(&self) -> &str {
        let harness = self.0.lock();
        if harness.telegram {
            "telegram"
        } else if harness.discord {
            "discord"
        } else {
            "fake"
        }
    }
    fn account(&self) -> &str {
        "account"
    }
    fn owner(&self) -> &str {
        "owner"
    }
    fn poll(
        &mut self,
        offset: Option<i64>,
        _destinations: &[Destination],
        _history: &[HistoryCursor],
    ) -> Result<Vec<Incoming>> {
        let harness = self.0.lock();
        let text = harness
            .updates
            .iter()
            .filter(|(sequence, _, _, _)| offset.is_none_or(|offset| *sequence >= offset))
            .map(|(sequence, text, destination, authorized)| Incoming {
                sequence: *sequence,
                message_id: Some(format!("owner-message-{sequence}")),
                text: Some(text.clone()),
                authorized: *authorized,
                ..Incoming::new(destination.clone())
            });
        Ok(text
            .chain(
                harness
                    .rich_updates
                    .iter()
                    .filter(|update| offset.is_none_or(|offset| update.sequence >= offset))
                    .cloned(),
            )
            .collect())
    }
    fn created_cursor(&self, _destination: &Destination) -> Option<HistoryCursor> {
        None
    }
    fn create_group(&mut self, project: &str, _name: &str) -> Result<String> {
        let mut harness = self.0.lock();
        let path = harness.group_state_path.as_ref().expect("group state path");
        let state: State = serde_json::from_slice(&fs::read(path)?).unwrap();
        assert!(
            state
                .projects
                .iter()
                .any(|group| group.project == project && group.id.is_none())
        );
        harness.group_creates.push(project.into());
        if let Some(stop) = &harness.stop_after_group {
            stop.store(true, Ordering::Release);
        }
        ensure!(
            harness.fail_group.as_deref() != Some(project),
            "lost category receipt"
        );
        Ok(harness
            .group_receipt
            .clone()
            .unwrap_or_else(|| format!("group-{}", harness.group_creates.len())))
    }
    fn arrange_group(
        &mut self,
        group: &str,
        project: &str,
        rename: bool,
        first: bool,
    ) -> Result<()> {
        self.0
            .lock()
            .arranged_groups
            .push((group.into(), project.into(), rename, first));
        Ok(())
    }
    fn move_chats(&mut self, from: &str, into: &str, threads: Option<&[String]>) -> Result<bool> {
        self.0
            .lock()
            .moved_chats
            .push((from.into(), into.into(), threads.map(<[String]>::to_vec)));
        Ok(true)
    }
    fn place_first(&mut self, destination: &Destination) -> Result<()> {
        self.0.lock().placed_first.push(destination.clone());
        Ok(())
    }
    fn opened_for(&mut self, agent: &Agent) -> crate::Opened {
        self.0
            .lock()
            .opened
            .get(&agent.process_key)
            .cloned()
            .unwrap_or(crate::Opened::None)
    }
    fn create(&mut self, _name: &str, group: Option<&str>) -> Result<Destination> {
        let mut harness = self.0.lock();
        harness.record_effect("create");
        if harness.groups_projects {
            let path = harness.group_state_path.as_ref().expect("group state path");
            let state: State = serde_json::from_slice(&fs::read(path)?).unwrap();
            assert!(group.is_some());
            assert!(
                state
                    .projects
                    .iter()
                    .any(|entry| entry.id.as_deref() == group)
            );
        } else {
            assert!(group.is_none());
        }
        harness.creates += 1;
        ensure!(!harness.fail_create, "lost create receipt");
        let mut destination = destination(Some(&harness.creates.to_string()));
        destination.group = harness
            .destination_group
            .clone()
            .unwrap_or_else(|| group.map(str::to_owned));
        Ok(destination)
    }
    fn rename(&mut self, _destination: &Destination, name: &str) -> Result<RenameOutcome> {
        let mut harness = self.0.lock();
        harness.record_effect(&format!("rename {name}"));
        harness.rename_reads += 1;
        ensure!(!harness.fail_rename_read, "pre-dispatch read failed");
        harness.renamed.push(name.into());
        if let Some(path) = &harness.break_store_on_rename {
            fs::write(path, b"external repair in progress").unwrap();
        }
        if let Some(stop) = &harness.stop_after_rename {
            stop.store(true, Ordering::Release);
        }
        Ok(harness
            .rename_outcomes
            .pop_front()
            .unwrap_or(RenameOutcome::Applied))
    }
    fn confirm_rename(&mut self, _destination: &Destination, name: &str) -> Result<bool> {
        let mut harness = self.0.lock();
        harness.confirmed_names.push(name.into());
        ensure!(!harness.fail_confirm, "confirmation read failed");
        Ok(harness.remote_name.as_deref() == Some(name))
    }
    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        let mut harness = self.0.lock();
        harness.deleted_topics.push(destination.clone());
        harness.lifecycle.push("deleted");
        ensure!(!harness.fail_delete, "lost topic deletion receipt");
        Ok(())
    }
    fn render(&self, text: &str, format: Format) -> Result<Vec<super::super::Rendered>> {
        if self.0.lock().status_enabled && text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let (parts, markdown): (Vec<_>, _) = match format {
            Format::Plain if self.0.lock().paginate_plain => {
                let mut parts = Vec::new();
                let mut start = 0;
                let mut units = 0;
                for (offset, ch) in text.char_indices() {
                    if units + ch.len_utf16() > 4096 {
                        parts.push(&text[start..offset]);
                        start = offset;
                        units = 0;
                    }
                    units += ch.len_utf16();
                }
                parts.push(&text[start..]);
                (parts, false)
            }
            Format::Plain | Format::Question => (vec![text], false),
            Format::Markdown => (text.split('|').collect(), true),
        };
        Ok(parts
            .into_iter()
            .map(|text| super::super::Rendered {
                payload: json!({"text": text, "markdown": markdown}),
            })
            .collect())
    }
    fn render_progress(&self, text: &str) -> Result<super::super::Rendered> {
        Ok(super::super::Rendered {
            payload: json!({"text":text,"markdown":false}),
        })
    }
    fn send_tracked(
        &mut self,
        destination: &Destination,
        message: &super::super::Rendered,
    ) -> Result<String> {
        self.send(destination, message)?;
        let mut harness = self.0.lock();
        let id = harness.send_attempts.to_string();
        harness.tracked.push((destination.clone(), id.clone()));
        Ok(id)
    }
    fn shows_message(&self, _destination: &Destination, id: &str) -> Option<bool> {
        Some(self.0.lock().shown.as_ref()?.contains(id))
    }
    fn is_newest(&self, destination: &Destination, id: &str) -> Option<bool> {
        let harness = self.0.lock();
        let newest = harness
            .tracked
            .iter()
            .rev()
            .find(|(to, _)| to == destination)
            .is_some_and(|(_, newest)| newest == id);
        Some(newest && !harness.posted_since)
    }
    fn show_progress(
        &mut self,
        destination: &Destination,
        progress: Option<&crate::app_wire::Progress>,
    ) {
        self.0
            .lock()
            .strips
            .push((destination.clone(), serde_json::to_value(progress).unwrap()));
    }
    fn input_delivery(
        &mut self,
        _destination: &Destination,
        message_id: &str,
        delivery: Option<crate::app_wire::Receipt>,
    ) -> Result<bool> {
        let mut harness = self.0.lock();
        if !harness.holds_behind_questions {
            return Ok(false);
        }
        harness.input_deliveries.push((message_id.into(), delivery));
        Ok(true)
    }
    fn input_cancellable(&mut self, _destination: &Destination, message_id: &str) -> Result<bool> {
        let mut harness = self.0.lock();
        if !harness.holds_behind_questions {
            return Ok(false);
        }
        harness.cancellables.push(message_id.into());
        Ok(true)
    }
    fn edit(
        &mut self,
        destination: &Destination,
        id: &str,
        message: &super::super::Rendered,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.record_effect("edit");
        harness
            .edits
            .push((destination.clone(), id.into(), message.payload.clone()));
        ensure!(
            !harness.fail_edit
                && !harness.fail_edit_only
                && harness.fail_edit_at != Some(harness.edits.len()),
            "lost edit receipt"
        );
        match harness.edit_failure {
            Some("gone") => Err(anyhow::Error::new(crate::MessageGone)
                .context("Telegram editMessageText refused (400): message to edit not found")),
            Some("refused") => Err(anyhow::Error::new(crate::Refused {
                retry_after: Some(Duration::from_secs(7)),
            })
            .context("Telegram editMessageText rate limited; not retried")),
            Some(_) => {
                bail!("Telegram editMessageText transport failure; outcome may be uncertain")
            }
            None => Ok(()),
        }
    }
    fn settle_approval(
        &mut self,
        destination: &Destination,
        id: &str,
        decision: crate::app_wire::ApprovalDecision,
        answerable: Option<crate::app_wire::Answerable>,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.settled.push((id.into(), decision));
        if let Some(answerable) = answerable {
            harness.unanswerable.push((id.into(), answerable));
        }
        drop(harness);
        self.clear_keyboard(destination, id)
    }
    fn clear_unanswerable(
        &mut self,
        destination: &Destination,
        id: &str,
        answerable: crate::app_wire::Answerable,
    ) -> Result<()> {
        self.0.lock().unanswerable.push((id.into(), answerable));
        self.clear_keyboard(destination, id)
    }
    fn clear_keyboard(&mut self, destination: &Destination, id: &str) -> Result<()> {
        let mut harness = self.0.lock();
        harness
            .cleared_keyboards
            .push((destination.clone(), id.into()));
        ensure!(!harness.fail_edit, "lost keyboard edit receipt");
        Ok(())
    }
    fn send(&mut self, _destination: &Destination, message: &super::super::Rendered) -> Result<()> {
        let mut harness = self.0.lock();
        let text = message.payload["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        harness.record_effect(&format!("send {text}"));
        // Discord refuses a control it does not route, before any request.
        if harness.discord
            && let Some(valid) = harness.discord_callbacks
        {
            for row in message.payload["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
            {
                for button in row.as_array().into_iter().flatten() {
                    let id = button["callback_data"].as_str().unwrap_or_default();
                    ensure!(valid(id), "Unexpected Discord action");
                }
            }
        }
        harness.send_attempts += 1;
        ensure!(
            harness.fail_send_at != Some(harness.send_attempts),
            "lost delivery receipt"
        );
        if let Some((attempt, retry_after)) = harness.refuse_send_at
            && attempt == harness.send_attempts
        {
            return Err(crate::Refused { retry_after }.into());
        }
        harness.sent.push(message.payload.clone());
        let quiet = harness.quiet;
        harness.sent_quiet.push(quiet);
        let alerting = harness.alerting;
        harness.sent_alerting.push(alerting);
        if let Some(stop) = &harness.stop_after_send {
            stop.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn kept_file(&mut self, document: &super::super::RemoteDocument) -> Result<PathBuf> {
        self.0
            .lock()
            .kept_files
            .get(&document.id)
            .cloned()
            .context("The file is no longer kept")
    }
    fn download_document(&mut self, document: &super::super::RemoteDocument) -> Result<Vec<u8>> {
        let mut harness = self.0.lock();
        harness.document_downloads += 1;
        if let Some(agents) = harness.after_document.take() {
            harness.agents = agents;
        }
        if let Some(question) = harness.after_document_question.take() {
            harness.questions.insert("live-a".into(), question);
        }
        harness
            .documents
            .get(&document.id)
            .cloned()
            .context("Missing document")
    }
    fn download(&mut self, photo: &super::super::RemotePhoto) -> Result<vendetta_media::Image> {
        self.0.lock().photo_downloads += 1;
        let bytes = self
            .0
            .lock()
            .photos
            .get(&photo.id)
            .cloned()
            .context("Unknown fixture photo")?;
        vendetta_media::Image::from_bytes(bytes)
    }
    fn download_voice(
        &mut self,
        voice: &super::super::RemoteVoice,
    ) -> Result<vendetta_transcription::Audio> {
        let mut harness = self.0.lock();
        harness.voice_downloads += 1;
        if harness.oversized_voice {
            return Err(
                super::super::OversizedVoice("This voice note is over 20 MB".into()).into(),
            );
        }
        let bytes = harness
            .voices
            .get(&voice.id)
            .cloned()
            .context("Unknown fixture voice")?;
        vendetta_transcription::Audio::from_bytes(bytes)
    }
    fn pin_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
    ) -> std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal> {
        let mut harness = self.0.lock();
        harness
            .linked_files
            .get_or_insert_with(|| crate::linked_files::LinkedFiles::new(1024))
            .pin(anchor, kind, path)
    }
    fn send_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        media: &crate::Attached,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        let file = harness
            .linked_files
            .as_ref()
            .context("nothing pinned")?
            .read(anchor, &media.blob)?;
        harness
            .sent_files
            .push((file.name, file.bytes, media.label.clone()));
        Ok(())
    }
    fn send_image(
        &mut self,
        destination: &Destination,
        image: &vendetta_media::Image,
        caption: Option<&str>,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.send_attempts += 1;
        ensure!(
            harness.fail_send_at != Some(harness.send_attempts),
            "lost image receipt"
        );
        if let Some((attempt, retry_after)) = harness.refuse_send_at
            && attempt == harness.send_attempts
        {
            return Err(crate::Refused { retry_after }.into());
        }
        harness.sent_images.push((
            destination.clone(),
            image.bytes().to_vec(),
            caption.map(str::to_owned),
        ));
        Ok(())
    }
    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        self.0
            .lock()
            .callbacks
            .push((id.to_owned(), text.to_owned()));
        ensure!(!self.0.lock().fail_callback, "Callback acknowledgment lost");
        Ok(())
    }
    fn answer_callback_refusal(&mut self, id: &str, text: &str) -> Result<()> {
        self.0.lock().refusals.push(text.to_owned());
        self.answer_callback(id, text)
    }
    fn is_private_view(&self, id: &str) -> bool {
        self.0.lock().private_callbacks.contains(id)
    }
    fn answer_view(&mut self, id: &str, message: &super::super::Rendered) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(stop) = &harness.stop_after_view {
            stop.store(true, Ordering::Release);
        }
        harness.views.push((id.to_owned(), message.payload.clone()));
        ensure!(!harness.fail_view, "lost private view receipt");
        Ok(())
    }
    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        self.send(
            destination,
            &super::super::Rendered {
                payload: json!({"text":text,"force_reply":true}),
            },
        )?;
        Ok(self.0.lock().send_attempts.to_string())
    }
}

pub fn destination(thread: Option<&str>) -> Destination {
    Destination {
        channel: "owner".into(),
        thread: thread.map(str::to_owned),
        group: None,
    }
}

impl Harness {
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

pub fn agent(state: &str) -> Value {
    json!({"id":"live-a","provider":"omp","conversation_key":"conversation-a","process_key":"process-a",
            "session_id":"session-a","project":"project","title":"Worker","state":state,
            "server_key":"server-exact","tmux_session_id":"$1","window":"@1","pane":"%1"})
}

pub fn voice_fixture(state: &str, text: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture(state);
    router.tick().unwrap();
    harness.lock().voices.insert(
        "private-voice-file".into(),
        STANDARD
            .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
            .unwrap(),
    );
    router.transcriber = Some(Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: text.into(),
    }));
    (directory, harness, router)
}

pub fn retry_button(harness: &Arc<Mutex<Harness>>) -> Option<String> {
    harness.lock().sent.iter().rev().find_map(|message| {
        let button = &message["reply_markup"]["inline_keyboard"][0][0];
        (button["text"] == "Retry").then(|| button["callback_data"].as_str().unwrap().to_owned())
    })
}

/// Ticks until no voice is being transcribed, as the plugin's loop does.
pub fn settle_voice(router: &mut Router) -> Result<()> {
    let started = Instant::now();
    let mut result = Ok(());
    while !router.spoken.is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "Voice never settled"
        );
        std::thread::sleep(Duration::from_millis(2));
        result = result.and(router.tick());
    }
    result
}

/// One tick, then the voice it started, transcribed off the router thread.
pub fn tick_voice(router: &mut Router) -> Result<()> {
    let first = router.tick();
    first.and(settle_voice(router))
}

pub fn queue_voice(router: &Router, harness: &Arc<Mutex<Harness>>, sequence: i64) {
    let mut incoming = rich_update(
        sequence,
        router.state.topics[0].destination.clone().unwrap(),
    );
    incoming.voice = Some(super::super::RemoteVoice {
        id: "private-voice-file".into(),
        unique_id: "private-voice-identity".into(),
        size: None,
        duration: 1,
    });
    harness.lock().rich_updates.push(incoming);
}

pub fn sent_texts(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter_map(|message| message["text"].as_str().map(str::to_owned))
        .collect()
}

pub fn local_request(
    router: &mut Router,
    harness: &Arc<Mutex<Harness>>,
    state: DeletionState,
) -> Deletion {
    let topic = &router.state.topics[0];
    let request = Deletion {
        id: "1-1-1".into(),
        provider: topic.provider.to_string(),
        conversation_key: topic.conversation_key.clone(),
        process_key: topic.process_key.clone(),
        topics: vec![vendetta_protocol::TopicRef {
            account: router.transport.account().into(),
            owner: router.transport.owner().into(),
            destination: topic.destination.clone().unwrap(),
            service: router.service.clone(),
        }],
        state,
        process_exited: true,
    };
    harness.lock().deletions.push(request.clone());
    request
}

pub fn delete_click(router: &Router, yes: bool) -> Incoming {
    let confirmation = router.delete_confirmations.values().next().unwrap();
    let mut update = rich_update(100, confirmation.destination.clone());
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: "delete-callback".into(),
        data: format!("{}:{}", confirmation.token, if yes { "yes" } else { "no" }),
        message_id: confirmation.message_id.clone(),
    });
    update
}

pub fn batch(cursor: &str, messages: &[(&str, &str)], more: bool) -> Value {
    json!({"cursor":cursor,"supported":true,"has_more":more,"reset":false,"untrusted":true,
            "messages":messages.iter().map(|(id,text)| json!({"id":id,"text":text})).collect::<Vec<_>>()})
}

pub fn open(
    path: PathBuf,
    harness: Arc<Mutex<Harness>>,
    has_master: bool,
    stop: Arc<AtomicBool>,
) -> Router {
    let transport = Box::new(FakeTransport(harness.clone()));
    open_with(path, harness, has_master, stop, transport)
}

pub fn open_with(
    path: PathBuf,
    harness: Arc<Mutex<Harness>>,
    has_master: bool,
    stop: Arc<AtomicBool>,
    transport: Box<dyn Transport>,
) -> Router {
    let control_harness = harness.clone();
    let worker = harness.clone();
    let script = move |name: &str, args: Value| -> Result<Value> {
        let mut harness = control_harness.lock();
        harness.calls.push((name.into(), args.clone()));
        if !super::is_observation(name) {
            harness.record_effect(name);
        }
        if let Some(refusal) = &harness.refuse_reads
            && name == "read_agent_messages"
        {
            bail!("{refusal}");
        }
        if let Some(refusal) = &harness.sandbox_refusal
            && matches!(
                name,
                "send_message"
                    | "send_image"
                    | "interrupt_agent"
                    | "close_agent"
                    | "resume_agent"
                    | "create_agent"
            )
        {
            bail!("{refusal}");
        }
        match name {
            "harnesses" => Ok(json!({"harnesses": fixture_harnesses_json()})),
            "read_agent_page" => {
                let page = args["page"].as_str().unwrap_or_default();
                let data = harness
                    .sandbox_pages
                    .get(page)
                    .context("sandbox_unsupported: No such page in the sandbox.")?;
                Ok(json!({"id":args["id"],"page":page,"data":STANDARD.encode(data)}))
            }
            "stage_agent_file" => {
                let piece = STANDARD.decode(args["data"].as_str().unwrap_or_default())?;
                ensure!(piece.len() <= vendetta_protocol::rpc::people::MAX_STAGED_PIECE);
                let upload = match args["upload"].as_str() {
                    Some(upload) => upload.to_owned(),
                    None => {
                        ensure!(args["offset"] == 0);
                        format!("upload-{}", harness.staged.len())
                    }
                };
                let size = args["size"].as_u64().unwrap();
                let extension = args["extension"].as_str().unwrap().to_owned();
                let kind = if args["video"] == true {
                    "video"
                } else {
                    "document"
                };
                let (bytes, path) = harness.staged.entry(upload.clone()).or_default();
                ensure!(args["offset"].as_u64() == Some(bytes.len() as u64));
                bytes.extend_from_slice(&piece);
                if bytes.len() as u64 == size {
                    *path = Some(format!(
                        "/remote/worker-files.media/{kind}-{upload}.{extension}"
                    ));
                }
                Ok(json!({"id": args["id"], "upload": upload, "path": path}))
            }
            "read_agent_file_image" => {
                let path = args["path"].as_str().unwrap_or_default();
                let data = harness.sandbox_files.get(path).context("No such image")?;
                Ok(
                    json!({"id":args["id"],"image":{"mime_type":"image/png","data":STANDARD.encode(data)}}),
                )
            }
            "start_master" => {
                // The worker starts what its own `[master.start]` says.
                assert_eq!(args, json!({}));
                if let Some(path) = &harness.master_start_state {
                    let state: State = on_disk(path)?;
                    assert_eq!(state.offset, Some(2));
                    assert_eq!(state.update.as_ref().unwrap().sequence, 1);
                }
                if let Some(agents) = harness.started_agents.take() {
                    harness.agents = agents;
                }
                ensure!(!harness.fail_master_start, "Uncertain startup");
                Ok(
                    json!({"target":"$1:@1.%1","tmux_session_id":"$1","window":"@1",
                        "pane":"%1","server_key":"server-exact","project":vendetta_protocol::CHATS,"created":true}),
                )
            }
            "confirm_master_start" => Ok(json!({"confirmed":true})),
            "report_shown" => Ok(json!({})),
            "alerts" => Ok(json!({"alerts":harness.alerts})),
            "live" => Ok(json!({"activities": []})),
            "agent_notes" => Ok(json!({"notes":harness.notes})),
            "people" => Ok(json!({"me": {"name": "ana", "display_name": "Ana"}, "people": []})),
            "person_notes" if args["conversation_key"] == "conversation-a" => {
                Ok(json!({"notes":harness.person_notes}))
            }
            "prompts" => Ok(json!({"prompts":harness.prompts})),
            "secret_requests" => {
                ensure!(
                    !harness.secret_approvals_off,
                    "owner_only: this platform's secret approvals are off"
                );
                Ok(json!({"requests": harness.secret_requests}))
            }
            "secret_decide" => {
                harness.secret_decisions.push(args.clone());
                let before = harness.secret_requests.len();
                harness
                    .secret_requests
                    .retain(|request| request["id"] != args["request"]);
                ensure!(
                    harness.secret_requests.len() < before,
                    "secrets_expired: That request expired"
                );
                Ok(json!({}))
            }
            "secret_grants" => Ok(json!({"grants": harness.secret_grants})),
            "deletions_list" => Ok(json!({"requests":harness.deletions})),
            "deletions_transition" => {
                let expected: DeletionState = serde_json::from_value(args["expected"].clone())?;
                let next: DeletionState = serde_json::from_value(args["next"].clone())?;
                ensure!(
                    matches!(
                        (expected, next),
                        (
                            DeletionState::Prepared,
                            DeletionState::Ready | DeletionState::Blocked
                        ) | (
                            DeletionState::Ready,
                            DeletionState::Uncertain
                                | DeletionState::Blocked
                                | DeletionState::Deleted
                        ) | (
                            DeletionState::Uncertain,
                            DeletionState::Deleted | DeletionState::Blocked
                        ) | (DeletionState::Blocked, DeletionState::Uncertain)
                    ),
                    "Invalid deletion receipt transition"
                );
                let request = harness
                    .deletions
                    .iter_mut()
                    .find(|request| request.id == args["id"])
                    .context("Unknown deletion request")?;
                ensure!(
                    request.state == expected,
                    "Deletion receipt changed; operation not replayed"
                );
                request.state = next;
                Ok(json!({}))
            }
            "deletions_recover_prepared" => {
                let request = harness
                    .deletions
                    .iter_mut()
                    .find(|request| request.id == args["id"])
                    .context("Unknown deletion request")?;
                let recovered = request.state == DeletionState::Prepared && request.process_exited;
                if recovered {
                    request.state = DeletionState::Ready;
                }
                Ok(json!({"recovered":recovered}))
            }
            "process_replaced" => Ok(json!({"replaced":harness.replaced.contains(&(
                args["previous"].as_str().unwrap().to_owned(),
                args["current"].as_str().unwrap().to_owned(),
            ))})),
            "read_agent_history" => {
                harness.history_reads += 1;
                if let Some(error) = harness.fail_history {
                    anyhow::bail!(error);
                }
                Ok(json!({"supported":true,"messages":harness.transcript_history}))
            }
            "services" => Ok(json!({"services": harness.services})),
            "service_call" if args["method"] == "run_status" => {
                let schedule = args["args"]["schedule"].as_str().unwrap();
                Ok(match harness.runs.get(schedule) {
                    Some((status, eligible)) => json!({"status": status, "eligible": eligible}),
                    None => json!({"status": null}),
                })
            }
            "service_call" if args["method"] == "run_receipt" => {
                let schedule = args["args"]["schedule"].as_str().unwrap().to_owned();
                let status = args["args"]["status"].as_str().unwrap().to_owned();
                harness.runs.get_mut(&schedule).context("Unknown run")?.0 = status;
                Ok(json!({}))
            }
            "service_call" if args["method"] == "projection" => {
                let path = harness
                    .hub_snapshot_path
                    .clone()
                    .context("Personal hub is disabled")?;
                let value: Value = serde_json::from_slice(&fs::read(path)?)?;
                ensure!(
                    value.is_object() && value.get("error").is_none(),
                    "Personal hub error"
                );
                Ok(value)
            }
            "list_agents" => {
                ensure!(!harness.fail_discovery, "discovery unavailable");
                if let Some(listing) = harness.listings.pop_front() {
                    return Ok(json!({"agents":listing}));
                }
                Ok(json!({"agents":harness.agents}))
            }
            "idle_agent_status" => Ok(json!({
                "id":args["id"], "eligible":harness.idle_eligible,
                "reason":if harness.idle_eligible { "safely idle" } else { "unsupported or unsafe" },
                "activity_key":harness.idle_activity.as_deref().unwrap_or("baseline"),
            })),
            "list_history" => Ok(json!({"entries":harness.history})),
            "list_workers" => harness
                .workers
                .clone()
                .context("Unknown method list_workers: this is a worker"),
            "coordinator_status" => Ok(json!({
                "state": if harness.linked { "linked" } else { "unreachable" },
                "worker_id": harness.fleet_id,
            })),
            "process_gone" => {
                Ok(json!({"gone": harness.gone.0, "project_removed": harness.gone.1}))
            }
            "plan_history_deletion" => {
                ensure!(!harness.refuse_history_plan, "Refuses a live agent");
                let entry = harness
                    .history
                    .iter()
                    .find(|entry| entry["id"] == args["id"]);
                let entry = entry.context("Unknown history handle")?;
                Ok(json!({"plan": {"conversation_key": entry["conversation_key"]}}))
            }
            "delete_history" => {
                harness.lifecycle.push("conversation deleted");
                let key = args["plan"]["conversation_key"].clone();
                harness
                    .history
                    .retain(|entry| entry["conversation_key"] != key);
                Ok(json!({}))
            }
            "resume_agent" => {
                if let Some(path) = &harness.resume_state_path {
                    let state: State = on_disk(path)?;
                    assert!(matches!(
                        state.topics[0].pending,
                        Some(Pending::Resume { sequence: 1, .. })
                    ));
                    assert_eq!(state.offset, Some(2));
                }
                if let Some(agents) = harness.resumed_agents.take() {
                    harness.agents = agents;
                }
                ensure!(!harness.fail_resume, "Lost restore receipt");
                let lagging = std::mem::take(&mut harness.listings_after_resume);
                harness.listings.extend(lagging);
                if let Some(receipt) = &harness.resume_receipt {
                    return Ok(receipt.clone());
                }
                Ok(json!({"target":"$1:@1.%1","server_key":"server-exact"}))
            }
            "read_agent" => {
                // As the worker: an agent outside tmux has no terminal, so
                // only a readiness check answers for it, with no text.
                let terminal = harness
                    .agents
                    .iter()
                    .find(|agent| agent["id"] == args["id"])
                    .map(|agent| agent["pane"] != "");
                ensure!(
                    terminal == Some(true) || (terminal.is_some() && args["check_input"] == true),
                    "This agent has no terminal that Vendetta can type into."
                );
                if let Some(agents) = harness.after_read.take() {
                    harness.agents = agents;
                }
                if let Some(stop) = &harness.stop_on_read {
                    stop.store(true, Ordering::Release);
                }
                let text = if terminal == Some(true) {
                    "UNTRUSTED TERMINAL DATA"
                } else {
                    ""
                };
                let mut snapshot = json!({"id":args["id"],"text":text,"untrusted":true});
                if args["check_input"] == true {
                    // A dialog open in the terminal holds input, as the worker reads it.
                    let block = harness
                        .readiness_block
                        .clone()
                        .or_else(|| harness.dialog.is_some().then(|| "terminal_prompt".into()));
                    snapshot["input_ready"] = json!(block.is_none());
                    snapshot["input_blocked_reason"] = json!(block);
                }
                Ok(snapshot)
            }
            "read_agent_messages" if harness.fail_messages => {
                anyhow::bail!("Agent control operation failed; inspect the provider terminal")
            }
            "read_agent_messages" | "prepare_agent_messages" => {
                if name == "prepare_agent_messages"
                    && let Some(agents) = harness.after_baseline.take()
                {
                    harness.agents = agents;
                }
                if name == "prepare_agent_messages"
                    && let Some(path) = &harness.break_store_on_baseline
                {
                    fs::write(path, b"external repair in progress")?;
                }
                // From the process's start, with no cursor: a cursor there and
                // nothing read yet, as a worker answers.
                if args["cursor"].is_null() && args["since_start"] == true {
                    let mut result = batch("since-start", &[], false);
                    result["id"] = args["id"].clone();
                    return Ok(result);
                }
                let cursor = args["cursor"].as_str().map(str::to_owned);
                let mut result =
                    harness.batches.get(&cursor).cloned().unwrap_or_else(|| {
                        batch(cursor.as_deref().unwrap_or("baseline"), &[], false)
                    });
                result["id"] = args["id"].clone();
                Ok(result)
            }
            "read_agent_progress" => {
                let mut result = harness.commentary.pop_front().unwrap_or_else(|| {
                    json!({
                        "supported":false,"cursor":"","text":"","turn_id":null,"reset":false
                    })
                });
                result["id"] = args["id"].clone();
                Ok(result)
            }
            "read_agent_todos" => {
                let result = json!({
                    "id":args["id"],
                    "supported":harness.supported_todos.unwrap_or(harness.todos.is_some()),
                    "todos":harness.todos.clone().unwrap_or(Value::Null),
                });
                if let Some(agents) = harness.after_todos.take() {
                    harness.agents = agents;
                }
                Ok(result)
            }
            "agent_info" => harness.info.clone().context("No agent info scripted"),
            "read_agent_dialog" => Ok(json!({"id":args["id"],"dialog":harness.dialog.clone()})),
            "answer_agent_dialog" => {
                if let Some(receipt) = &harness.dialog_receipt {
                    return Ok(receipt.clone());
                }
                let id = args["id"].as_str().unwrap();
                if harness
                    .dialog
                    .as_ref()
                    .is_none_or(|open| open["id"] != args["dialog_id"])
                {
                    return Ok(json!({"id":id,"answered":false,"rejected":true,"reason":"closed"}));
                }
                harness.dialog = None;
                for agent in &mut harness.agents {
                    if agent["id"] == id {
                        agent["state"] = json!("running");
                    }
                }
                Ok(json!({"id":id,"answered":true}))
            }
            "read_agent_approval" => {
                Ok(json!({"id":args["id"],"approval":harness.approval.clone()}))
            }
            "answer_agent_approval" => {
                if let Some(receipt) = &harness.approval_receipt {
                    return Ok(receipt.clone());
                }
                let id = args["id"].as_str().unwrap();
                if harness
                    .approval
                    .as_ref()
                    .is_none_or(|open| open["id"] != args["approval_id"])
                {
                    return Ok(json!({"id":id,"answered":false,"rejected":true}));
                }
                harness.approval = None;
                for agent in &mut harness.agents {
                    if agent["id"] == id {
                        agent["state"] = json!("running");
                    }
                }
                Ok(json!({"id":id,"answered":true,"allow":args["allow"]}))
            }
            "read_agent_question" => Ok(json!({
                "id":args["id"],"question":harness.questions.get(args["id"].as_str().unwrap()),
                "images_supported":harness.native_images.contains(args["id"].as_str().unwrap()),
            })),
            "answer_agent_question" => {
                ensure!(!harness.fail_input, "question receipt lost");
                if let Some(receipt) = &harness.answer_receipt {
                    return Ok(receipt.clone());
                }
                let id = args["id"].as_str().unwrap();
                if harness.reject_answer
                    || harness
                        .questions
                        .get(id)
                        .is_none_or(|question| question["id"] != args["question_id"])
                {
                    return Ok(json!({"id":id,"submitted":false,"rejected":true}));
                }
                harness.questions.remove(id);
                for agent in &mut harness.agents {
                    if agent["id"] == id {
                        agent["question_pending"] = json!(false);
                        agent["state"] = json!(if args["cancel"] == true {
                            "idle"
                        } else {
                            "running"
                        });
                    }
                }
                Ok(json!({"id":id,"submitted":true}))
            }
            "send_message" | "send_image" => {
                if args["text"] == "/new" && args["require_idle"] == true {
                    if let Some(path) = &harness.reset_state_path {
                        let state: State = on_disk(path)?;
                        assert!(matches!(
                            state.topics[0].pending,
                            Some(Pending::ConversationReset {
                                sequence: 1,
                                candidate: None,
                                ..
                            })
                        ));
                        assert_eq!(state.offset, Some(2));
                        assert_eq!(state.topics[0].conversation_key, "conversation-a");
                    }
                    if let Some(agents) = harness.after_reset.take() {
                        harness.agents = agents;
                    }
                }
                ensure!(!harness.fail_input, "paste receipt lost");
                if let Some(dialog) = harness.dialog_on_input.take() {
                    harness.dialog = Some(dialog);
                    // A Mod tells of it, reading `input`; Codex's state never knows.
                    if harness.agents[0]["provider"] != "codex" {
                        harness.agents[0]["state"] = json!("input");
                    }
                    return Ok(
                        json!({"id":args["id"],"submitted":false,"rejected":true,"reason":"terminal_prompt"}),
                    );
                }
                if let Some(receipt) = &harness.input_receipt {
                    return Ok(receipt.clone());
                }
                if harness.reject_input {
                    return Ok(json!({"id":args["id"],"submitted":false,"rejected":true}));
                }
                if let Some(stop) = &harness.stop_after_input {
                    stop.store(true, Ordering::Release);
                }
                if let Some(path) = &harness.break_store_after_input {
                    fs::write(path, b"external repair in progress")?;
                }
                Ok(json!({"id":args["id"],"submitted":true,"completed":false}))
            }
            "cancel_prompt" => Ok(harness
                .cancel_reply
                .clone()
                .unwrap_or_else(|| json!({"prompt":args["prompt"],"cancelled":true}))),
            "interrupt_agent" => {
                if let Some(path) = &harness.status_state_path {
                    let state: State = on_disk(path)?;
                    assert!(matches!(
                        state.topics[0].pending,
                        Some(Pending::Interrupt { .. })
                    ));
                }
                ensure!(!harness.fail_interrupt, "Lost interrupt receipt");
                if harness.refuse_interrupt {
                    return Ok(
                        json!({"id":args["id"],"interrupt_sent":false,"rejected":true,"reason":"not_running"}),
                    );
                }
                Ok(json!({"id":args["id"],"interrupt_sent":true}))
            }
            "mute_agents" => {
                let muted = args["muted"].as_bool().context("Missing muted")?;
                let keys: Vec<String> = args["agents"]
                    .as_array()
                    .context("Missing agents")?
                    .iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect();
                let harness = &mut *harness;
                for entry in harness
                    .agents
                    .iter_mut()
                    .chain(harness.history.iter_mut())
                    .filter(|_| !harness.mute_lags)
                {
                    if keys.iter().any(|key| entry["conversation_key"] == **key) {
                        entry["muted"] = json!(muted);
                    }
                }
                Ok(json!({"agents":keys,"muted":muted}))
            }
            "keep_agents" => {
                let kept = args["kept"].as_bool().context("Missing kept")?;
                let keys: Vec<String> = args["agents"]
                    .as_array()
                    .context("Missing agents")?
                    .iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect();
                let harness = &mut *harness;
                for entry in harness
                    .agents
                    .iter_mut()
                    .chain(harness.history.iter_mut())
                    .filter(|_| !harness.mute_lags)
                {
                    if keys.iter().any(|key| entry["conversation_key"] == **key) {
                        entry["kept"] = json!(kept);
                        if kept && let Some(entry) = entry.as_object_mut() {
                            entry.remove("deletes_ms");
                        }
                    }
                }
                Ok(json!({"agents":keys,"kept":kept}))
            }
            "close_agent" | "close_idle_agent" => {
                if name == "close_idle_agent"
                    && let Some(path) = &harness.idle_state_path
                {
                    let state: Value = serde_json::to_value(on_disk(path)?)?;
                    assert_eq!(state["idle_stops"][0]["phase"], "requested");
                    assert_eq!(
                        state["idle_stops"][0]["process_key"],
                        harness.agents[0]["process_key"]
                    );
                }
                ensure!(!harness.fail_close, "termination receipt lost");
                if harness.reject_close {
                    return Ok(json!({"id":args["id"],"terminated":false,"rejected":true}));
                }
                if let Some(mut entry) = harness
                    .agents
                    .iter()
                    .find(|agent| agent["id"] == args["id"])
                    .cloned()
                {
                    entry["exited"] = json!(true);
                    entry["resumed"] = json!(false);
                    harness.history.push(entry);
                }
                harness.agents.retain(|agent| agent["id"] != args["id"]);
                harness.lifecycle.push("terminated");
                Ok(json!({"id":args["id"],"terminated":true}))
            }
            _ => bail!("Unexpected control operation"),
        }
    };
    // The worker's side of retried commands: one asked again under its
    // request ID answers its first result and runs nothing.
    let backend = Backend::script(move |name, mut args| {
        let request_id = args
            .as_object_mut()
            .and_then(|args| args.remove("request_id"))
            .and_then(|id| id.as_str().map(str::to_owned));
        let Some(request_id) = request_id else {
            return script(name, args);
        };
        {
            let mut harness = worker.lock();
            harness
                .request_ids
                .push((name.to_owned(), request_id.clone()));
            if let Some(answer) = harness.answered.get(&request_id) {
                return Ok(answer.clone());
            }
        }
        let answer = script(name, args)?;
        let mut harness = worker.lock();
        harness.answered.insert(request_id, answer.clone());
        if harness.lose_answer == Some(name) {
            harness.lose_answer = None;
            return Err(vendetta_protocol::Uncertain(format!(
                "Control request {name} lost its connection"
            ))
            .into());
        }
        Ok(answer)
    });
    let mut router = Router::open(path, backend, transport, has_master, stop, None).unwrap();
    router.configure_harnesses(fixture_harnesses());
    router.configure_default_provider(ProviderId::new("claude").ok());
    router.configure_launch_providers(
        ["omp", "claude"]
            .map(|id| ProviderId::new(id).unwrap())
            .into(),
    );
    router
}

/// The router on the state file in `directory`, as the plugin opens it at each start.
/// The state a next process would read from `path`: the state file with the
/// small file beside it applied (`cursors.rs`).
fn on_disk(path: &Path) -> Result<State> {
    StateFile::open(path.to_owned())?
        .1
        .context("no messaging state")
}

pub fn reopen(directory: &TempDir, harness: &Arc<Mutex<Harness>>) -> Router {
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        false,
        Arc::new(AtomicBool::new(false)),
    );
    // Dialogs are drawn at once unless a test says otherwise.
    router.dialog_drawn_wait = std::time::Duration::ZERO;
    router
}

/// Marks a listed agent the Master, as the worker does: in Chats, in the
/// Master's folder.
pub fn make_master(agent: &mut Value) {
    agent["master"] = json!(true);
    agent["project"] = json!(vendetta_protocol::CHATS);
    agent["cwd"] = json!(vendetta_protocol::master_directory());
}

/// The owner has a Master, and the listed agent `live-a` is it.
pub fn configure_master(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    router.has_master = true;
    let mut guard = harness.lock();
    let harness = &mut *guard;
    for agent in harness
        .agents
        .iter_mut()
        .chain(harness.started_agents.iter_mut().flatten())
    {
        if agent["id"] == "live-a" {
            make_master(agent);
        }
    }
}

pub fn fixture(state: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    platform_fixture(state, false)
}

pub fn platform_fixture(state: &str, telegram: bool) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let harness = Arc::new(Mutex::new(Harness {
        agents: vec![agent(state)],
        telegram,
        ..Harness::default()
    }));
    let router = reopen(&directory, &harness);
    (directory, harness, router)
}

pub fn status_click(router: &Router, action: &str) -> Incoming {
    let topic = &router.state.topics[0];
    let mut update = rich_update(500, topic.destination.clone().unwrap());
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: "status-callback".into(),
        data: format!("s:{}:{action}", topic.control.as_ref().unwrap().token),
        message_id: topic.card.as_ref().unwrap().message_id.clone().unwrap(),
    });
    update
}

pub fn project_agent(project: &str, identity: &str) -> Value {
    let mut value = agent("idle");
    value["project"] = json!(project);
    value["id"] = json!(format!("live-{identity}"));
    value["process_key"] = json!(format!("process-{identity}"));
    value["conversation_key"] = json!(format!("conversation-{identity}"));
    value["session_id"] = json!(format!("session-{identity}"));
    value
}

pub fn update(
    router: &mut Router,
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
    text: &str,
    root: bool,
) {
    let destination = if root {
        destination(None)
    } else {
        router.state.topics[0].destination.clone().unwrap()
    };
    harness
        .lock()
        .updates
        .push((sequence, text.into(), destination, true));
}

pub fn mutations(harness: &Arc<Mutex<Harness>>) -> Vec<(String, Value)> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "send_message" | "interrupt_agent" | "close_agent" | "cancel_prompt"
            )
        })
        .cloned()
        .collect()
}

pub fn historical_update(
    sequence: i64,
    destination: Destination,
    message_id: u64,
    text: &str,
) -> Incoming {
    let mut update = rich_update(sequence, destination.clone());
    update.message_id = None;
    update.text = Some(text.into());
    update.history = Some(HistoryCursor {
        destination,
        message_id,
    });
    update
}

pub fn replies(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter(|value| value["markdown"] == true)
        .map(|value| value["text"].as_str().unwrap().into())
        .collect()
}

pub fn image_bytes() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap()
}

pub fn pending_question(harness: &Arc<Mutex<Harness>>) {
    let mut harness = harness.lock();
    harness.agents[0]["question_pending"] = json!(true);
    harness.questions.insert("live-a".into(), json!({
            "id":"0123456789abcdef0123456789abcdef",
            "questions":[{"id":"choice","question":"Confidential question sentinel",
                "options":[{"label":"Choice A sentinel"},{"label":"Choice B sentinel"}],"custom":true}],
        }));
}

pub fn button(harness: &Arc<Mutex<Harness>>, label: &str) -> String {
    let harness = harness.lock();
    harness
        .sent
        .iter()
        .rev()
        .filter_map(|message| message["reply_markup"]["inline_keyboard"].as_array())
        .flat_map(|rows| rows.iter().filter_map(Value::as_array).flatten())
        .find(|button| button["text"] == label)
        .unwrap()["callback_data"]
        .as_str()
        .unwrap()
        .into()
}

pub fn rich_update(sequence: i64, destination: Destination) -> Incoming {
    Incoming {
        sequence,
        message_id: Some(format!("owner-message-{sequence}")),
        authorized: true,
        ..Incoming::new(destination)
    }
}

pub fn remote_document(id: &str) -> super::super::RemoteDocument {
    super::super::RemoteDocument {
        id: id.into(),
        unique_id: format!("{id}-unique"),
        size: None,
        file_name: Some("../../private \"file\"\n.zip".into()),
        mime_type: Some("application/zip".into()),
        kept: false,
        video: false,
    }
}

pub fn document_paths(prompt: &str) -> Vec<PathBuf> {
    prompt
        .lines()
        .filter_map(|line| {
            line.strip_prefix("Private local path (quoted): ")
                .map(|path| serde_json::from_str(path).unwrap())
        })
        .collect()
}

pub fn click(harness: &Arc<Mutex<Harness>>, sequence: i64, destination: Destination, data: &str) {
    let mut update = rich_update(sequence, destination);
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: format!("callback-{sequence}"),
        data: data.into(),
        message_id: harness.lock().tracked.last().unwrap().1.clone(),
    });
    harness.lock().rich_updates.push(update);
}

pub fn native_answers(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "answer_agent_question")
        .map(|(_, args)| args.clone())
        .collect()
}

pub fn todo_plan(text: &str, status: &str) -> Value {
    json!({"phases":[{"name":"Implementation","items":[{"text":text,"status":status}]}]})
}

pub fn commentary(harness: &Arc<Mutex<Harness>>, turn: &str, text: &str) {
    let mut harness = harness.lock();
    let cursor = format!("progress-{}", harness.calls.len());
    harness.commentary.push_back(json!({
        "supported":true,"cursor":cursor,"turn_id":turn,
        "text":if text.is_empty() { String::new() } else { format!("\n\n{text}") },
        "reset":false,
    }));
}

pub fn allow_progress_edit(router: &mut Router) {
    for live in router.live_text.values_mut() {
        live.next_edit = Some(Instant::now());
        live.retry_at = None;
    }
}

pub fn prepare_dead_resume(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    let mut resumed = h.agents[0].clone();
    resumed["id"] = json!("resumed");
    resumed["process_key"] = json!("process-resumed");
    h.history = vec![json!({
        "id":"archive-a", "provider":"omp", "conversation_key":"conversation-a",
        "process_key":"process-a", "session_id":"session-a", "cwd":"/owned",
        "exited":true, "resumed":false, "title":"Worker", "project":"project"
    })];
    h.resumed_agents = Some(vec![resumed]);
    h.agents.clear();
}

pub fn resume_calls(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "resume_agent")
        .map(|(_, args)| args.clone())
        .collect()
}
pub fn master_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    let mut ready = agent("idle");
    ready["tmux_session_id"] = json!("$1");
    ready["window"] = json!("@1");
    ready["pane"] = json!("%1");
    make_master(&mut ready);
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.started_agents = Some(vec![ready]);
        h.master_start_state = Some(directory.path().join("state.json"));
    }
    router.has_master = true;
    router.configure_master_start(true);
    (directory, harness, router)
}

pub fn master_launch_count(harness: &Arc<Mutex<Harness>>) -> usize {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "start_master")
        .count()
}

pub fn session_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    let backend = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("backend replaced")),
    );
    let shared = harness.clone();
    let cwd = directory.path().to_owned();
    let state_path = cwd.join("state.json");
    router.control = Backend::script(move |name, args| match name {
        "list_tmux_sessions" if shared.lock().fail_list_sessions => bail!("No host runs"),
        "list_tmux_sessions" => Ok(json!({"sessions":[{
            "id":"exact-local-handle","tmux_session_name":"existing","cwd":cwd,
            "tmux_session_id":"$7","attached_clients":0
        }]})),
        "create_agent" => {
            let state: Value = serde_json::from_slice(&fs::read(&state_path)?)?;
            let launch = state["session_launches"]
                .as_array()
                .unwrap()
                .last()
                .unwrap();
            assert!(launch["placement"].is_null());
            assert_eq!(launch["profile"]["name"], args["session_profile"]["name"]);
            let provider = args["provider"].clone();
            let mut args = args;
            if let Some(args) = args.as_object_mut() {
                args.remove("request_id");
            }
            let mut h = shared.lock();
            h.calls.push((name.into(), args));
            ensure!(!h.fail_master_start, "lost launch receipt");
            Ok(
                json!({"target":"$7:@9.%12","tmux_session_id":"$7","window":"@9","pane":"%12","provider":provider,"launch_token":"launch-exact","server_key":"server-exact"}),
            )
        }
        "bind_session_profile" => {
            assert_eq!(args["expected_launch_token"], "launch-exact");
            assert_eq!(args["expected_server_key"], "server-exact");
            shared.lock().calls.push((name.into(), args.clone()));
            Ok(json!({"bound":true,"id":args["id"]}))
        }
        _ => backend.call(name, args),
    });
    (directory, harness, router)
}

pub fn wizard_click(
    harness: &Arc<Mutex<Harness>>,
    destination: Destination,
    label: &str,
) -> Incoming {
    let h = harness.lock();
    let data = h
        .sent
        .iter()
        .rev()
        .filter_map(|message| message["reply_markup"]["inline_keyboard"].as_array())
        .flat_map(|rows| rows.iter())
        .filter_map(Value::as_array)
        .flatten()
        .find(|button| button["text"] == label)
        .unwrap()["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut update = rich_update(1, destination);
    update.callback = Some(super::super::Callback {
        id: "wizard-click".into(),
        data,
        message_id: h.tracked.last().unwrap().1.clone(),
    });
    update
}

pub fn sent_text(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter_map(|value| value["text"].as_str().map(str::to_owned))
        .collect()
}

/// A tiny WAV whose one sample is `tag`, so a scripted transcriber knows it.
pub fn tagged_wav(tag: u16) -> Vec<u8> {
    let mut wav = STANDARD
        .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
        .unwrap();
    let end = wav.len();
    wav[end - 2..].copy_from_slice(&tag.to_le_bytes());
    wav
}

/// Answers each recording as its tag says: what it heard, after the gate
/// opens when it waits, or a failure. Counts how many run at once.
pub struct Scripted {
    pub says: HashMap<u16, Option<&'static str>>,
    pub waits: Vec<u16>,
    pub gate: Arc<AtomicBool>,
    pub running: Arc<std::sync::atomic::AtomicUsize>,
    pub most: Arc<std::sync::atomic::AtomicUsize>,
    pub threads: Arc<Mutex<HashSet<String>>>,
}

impl vendetta_transcription::Transcriber for Scripted {
    fn transcribe(
        &self,
        audio: vendetta_transcription::Audio,
        stop: &AtomicBool,
    ) -> Result<String> {
        use std::sync::atomic::Ordering::SeqCst;
        let bytes = audio.into_bytes();
        let tag = u16::from_le_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]]);
        self.threads
            .lock()
            .insert(std::thread::current().name().unwrap_or_default().to_owned());
        let now = self.running.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(now, SeqCst);
        if self.waits.contains(&tag) {
            while !self.gate.load(SeqCst) && !stop.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.running.fetch_sub(1, SeqCst);
        ensure!(!stop.load(SeqCst), "cancelled");
        self.says[&tag]
            .map(str::to_owned)
            .context("scripted failure")
    }

    /// A text beginning `(cut) ` reports the recording ran past its limit.
    fn transcribe_up_to(
        &self,
        audio: vendetta_transcription::Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<vendetta_transcription::Transcript> {
        let text = self.transcribe(audio, stop)?;
        Ok(match text.strip_prefix("(cut) ") {
            Some(text) => vendetta_transcription::Transcript {
                text: text.into(),
                seconds: max_seconds,
                cut: true,
            },
            None => vendetta_transcription::Transcript {
                text,
                seconds: 1,
                cut: false,
            },
        })
    }
}

/// A reference the core could have issued for a final named `name`.
pub fn final_reference(directory: &Path, name: &str) -> vendetta_protocol::FinalReference {
    vendetta_protocol::FinalReference {
        provider: "omp".into(),
        session_id: "session-a".into(),
        conversation: "conversation-a".into(),
        path: directory.join(format!("{name}.jsonl")),
        record_id: name.into(),
        digest: "0".repeat(64),
        offset: 0,
        device: 0,
        inode: 0,
        sandbox: None,
        peer: None,
        worker: None,
    }
}
pub fn reference_to(text: &str) -> String {
    vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-a"),
        Some(&vendetta_protocol::reference::reply_anchor(text)),
    )
}
