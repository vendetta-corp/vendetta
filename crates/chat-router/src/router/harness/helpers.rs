//! Fixture builders, fake transcribers, and assertion helpers for the shared router test harness.

use super::super::*;
use super::{Harness, destination, reopen};
use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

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
    incoming.voice = Some(vendetta_media::RemoteVoice {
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
    update.callback = Some(crate::Callback {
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

/// Marks a listed agent the Master, as the worker does: in Chats, in the
/// Master's folder.
pub fn make_master(agent: &mut Value) {
    agent["master"] = json!(true);
    agent["project"] = json!(vendetta_protocol::CHATS);
    agent["cwd"] = json!(vendetta_protocol_rt::master_directory());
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

/// A private folder for a test's state, in memory where the system has one.
/// The router syncs each durable write, and a disk busy with other work holds
/// each fsync for milliseconds: a test of what the router decides waits on
/// none of them.
pub fn state_directory() -> TempDir {
    let memory = std::path::Path::new("/dev/shm");
    memory
        .is_dir()
        .then(|| tempfile::tempdir_in(memory).ok())
        .flatten()
        .unwrap_or_else(|| tempfile::tempdir().unwrap())
}

pub fn platform_fixture(state: &str, telegram: bool) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let directory = state_directory();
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
    update.callback = Some(crate::Callback {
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

pub fn remote_document(id: &str) -> vendetta_media::RemoteDocument {
    vendetta_media::RemoteDocument {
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
    update.callback = Some(crate::Callback {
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

/// After [`prepare_dead_resume`], the conversation is another worker's, which
/// resumes it at `target`: listed here with its pane under `worker` alone.
pub fn resume_elsewhere(harness: &Arc<Mutex<Harness>>, target: &str) {
    const WORKER: &str = "00112233aabbccdd";
    let mut h = harness.lock();
    h.resume_receipt = Some(json!({"target": target, "server_key": "server-exact"}));
    let agent = &mut h.resumed_agents.as_mut().unwrap()[0];
    agent["worker"] = json!({"id": WORKER, "name": "lab", "pid": 5, "pane": agent["pane"],
        "window": agent["window"], "session": agent["tmux_session_id"]});
    for field in ["pane", "window", "tmux_session_id"] {
        agent[field] = json!("");
    }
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

/// The worker has no harness, so it refuses to say what it launches until the answer is set.
pub fn without_harness(router: &mut Router) -> Arc<Mutex<Option<Value>>> {
    let options = Arc::new(Mutex::new(None::<Value>));
    let answer = options.clone();
    let backend = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("backend replaced")),
    );
    router.launch = None;
    router.control = Backend::script(move |name, args| match name {
        "launch_options" => answer
            .lock()
            .clone()
            .context("harness_unavailable: no harness plugin has declared a harness"),
        _ => backend.call(name, args),
    });
    options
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
    update.callback = Some(crate::Callback {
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
