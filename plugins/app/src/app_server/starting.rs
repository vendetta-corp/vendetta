//! A new agent from the app: `agents create` opens its chat and replies at
//! once, and a thread of its own starts the agent and delivers its first
//! message, the chat's `start` showing each phase (docs/app-protocol.md, A
//! new agent's start); `retry` runs a failed start again, and deleting a
//! starting chat stops it.
use super::*;
use crate::app::{FirstMessage, LaunchRecord, Prepared, Run, StartRecord};
use vendetta_app_wire::StartPhase;
use vendetta_protocol::rpc::conversation::GivenRow;
use vendetta_protocol::rpc::projects::{AUTO, CHATS_ID, HOST};

/// How long an agent a launch was asked for before a restart has to be listed.
#[cfg(not(test))]
const LAUNCHED: Duration = Duration::from_secs(30);
#[cfg(test)]
const LAUNCHED: Duration = Duration::from_millis(500);
/// How long one `deliver_first` waits in the worker.
const DELIVER_WAIT_MS: u64 = 10_000;
/// How long a start may wait for the agent to take input.
#[cfg(not(test))]
const WAITING_LIMIT: Duration = Duration::from_secs(90);
#[cfg(test)]
const WAITING_LIMIT: Duration = Duration::from_secs(3);
/// [`WAITING_LIMIT`], `VENDETTA_TEST_AGENT_WAITS_MS` in a test.
fn waiting_limit() -> Duration {
    vendetta_protocol::deadline("AGENT_WAITS", WAITING_LIMIT)
}
/// The pause between two looks at what a start waits for, `VENDETTA_TEST_START_LOOK_MS` in a test.
fn look_again() -> Duration {
    vendetta_protocol::timer("START_LOOK", Duration::from_secs(1))
}
/// Of a start whose first message only the process before had.
const RESTARTED: &str =
    "Vendetta restarted while the agent was starting. Retry starts it without the first message.";
/// How long a provider dialog may wait on the owner.
const NEEDS_YOU_LIMIT: Duration = Duration::from_secs(30 * 60);

/// What the worker's `create_agent` is given, but the first message.
const FIRST_FIELDS: &[&str] = &[
    "prompt",
    "images",
    "files",
    "attachments",
    "task",
    "defer_prompt",
];

/// `agents create`, not in a terminal window: checks everything, opens the
/// chat with its first message, starts the agent on a thread of its own,
/// and replies `{topic}` at once.
pub(super) fn create(shared: &Arc<Shared>, device: &str, args: &Value) -> Result<Value> {
    let manager = args["manager"] == true;
    let (mut arguments, first) = if args["attachments"]
        .as_array()
        .is_some_and(|list| !list.is_empty())
    {
        let (arguments, first) = create_with_attachments(shared, device, args)?;
        (arguments, Some(first))
    } else {
        let arguments = create_args(shared, args)?;
        let text = (!manager)
            .then(|| {
                args["prompt"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
            })
            .flatten()
            .map(str::to_owned);
        let first = text.map(|text| crate::app_server::agents::FirstMessage {
            text: Some(text),
            attachments: Vec::new(),
        });
        (arguments, first)
    };
    let (project, project_name) = chat_project(&mut arguments)?;
    let provider = arguments["provider"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    // A new chat's name until its agent names it: its harness's.
    let title = if manager {
        "Manager".to_owned()
    } else {
        vendetta_kit::words::provider_name(&shared.hub.lock().harnesses, &provider)
    };
    // The first message, as the worker takes it; documents saved now.
    let words = if manager { "task" } else { "prompt" };
    let mut prepared = Prepared {
        prompt: arguments[words].as_str().map(str::to_owned),
        images: arguments["images"].as_array().cloned().unwrap_or_default(),
        files: false,
        written: Vec::new(),
    };
    let mut shown = None;
    let mut voice = None;
    if let Some(first) = first {
        let (text, attachments) = (first.text, first.attachments);
        voice = attachments
            .iter()
            .find(|attachment| attachment.kind == AttachmentKind::Voice)
            .map(|attachment| attachment.bytes.to_vec());
        save_documents(shared, &attachments, text.as_deref(), &mut prepared)?;
        shown = Some(FirstMessage {
            text,
            transcript: None,
            attachments,
            ts_ms: crate::app_devices::now_ms(),
        });
    }
    // The worker checks everything a launch would; a refusal opens no chat.
    let chat = vendetta_protocol_rt::process::uuid()?;
    let mut check = arguments.clone();
    check["check_only"] = json!(true);
    // With the chat's id: a computer too old to take it says so now.
    check["chat"] = json!(chat);
    if let Some(prompt) = &prepared.prompt {
        check[words] = json!(prompt);
    }
    if prepared.files {
        check["files"] = json!(true);
    }
    if manager {
        check["defer_prompt"] = json!(true);
    }
    // On the agent's computer before this answers, unless its words are still to be heard.
    if voice.is_none() && saves(&arguments, manager, &prepared) {
        check["save_first"] = json!({"files": prepared.written});
    }
    let saves_first = check["save_first"].is_object();
    let checked = worker_call(shared, "create_agent", check, CALL_TIMEOUT).and_then(|checked| {
        match checked["refused"].as_str() {
            Some(refused) => bail!("{refused}"),
            None => Ok(checked),
        }
    });
    let checked = match checked {
        Ok(checked) => checked,
        Err(error) => {
            forget_files(&prepared.written);
            if saves_first && vendetta_protocol_rt::uncertain(&error) {
                take_back(
                    shared,
                    arguments["place"].as_str().unwrap_or_default(),
                    chat,
                );
            }
            return Err(older(shared, error));
        }
    };
    // The computer Auto picked has the first message, and no other is asked for it.
    if arguments["place"] == AUTO {
        arguments["place"] = json!(checked["place"].as_str().unwrap_or(HOST));
    }
    let (place, run) = shared.hub.lock().start_place(&checked);
    let mut choices = arguments.clone();
    if let Some(fields) = choices.as_object_mut() {
        for field in FIRST_FIELDS {
            fields.remove(*field);
        }
    }
    let record = StartRecord {
        phase: StartPhase::Launching,
        reason: None,
        since_ms: crate::app_devices::now_ms(),
        retry: false,
        manager,
        step: None,
        steps: Vec::new(),
        place,
        run,
        choices,
    };
    let launch = LaunchRecord {
        provider,
        managed_by: managed_by(&arguments),
        conversation_key: checked["conversation_key"].as_str().map(str::to_owned),
        ..LaunchRecord::default()
    };
    let saved = launch.conversation_key.is_some();
    let topic = {
        let mut state = shared.hub.lock();
        let topic = state.open_chat(
            &project,
            project_name.as_deref(),
            &title,
            record,
            launch,
            chat,
        )?;
        let run = state.run_mut(&topic);
        run.first = Some(prepared);
        run.voice = voice;
        run.saved = saved;
        run.running = true;
        topic
    };
    shared.hub.changed.notify_all();
    if let Some(first) = shown
        && let Err(error) = shared.hub.show_waiting_first(&topic, first)
    {
        eprintln!("app: a new agent's first message was not shown: {error:#}");
    }
    if saved {
        name_row(shared, &topic);
    }
    spawn_start(shared, topic.clone());
    Ok(json!(wire::CreatedAgent { topic }))
}

/// Whether a new agent's computer may save its first message, a manager's brief included, before
/// anything starts: another person's computer takes no more than its agent, and files are written on
/// another computer once the agent runs there.
fn saves(arguments: &Value, manager: bool, first: &Prepared) -> bool {
    let place = arguments["place"].as_str().unwrap_or_default();
    let here = ["", HOST].contains(&place);
    arguments["person"].is_null()
        && (manager || first.prompt.is_some() || !first.images.is_empty())
        && (first.written.is_empty() || here)
}

/// Takes the first message of `chat` back, which its computer at `place` may have saved for a chat
/// that is not made, or is deleted: asked until that answers. Of a launch on `auto` whose answer was
/// lost nobody knows the computer: each is asked, and one that does not have it says so.
fn take_back(shared: &Arc<Shared>, place: &str, chat: String) {
    let at = place.split('/').next().unwrap_or_default().to_owned();
    if ["", HOST].contains(&at.as_str()) {
        cancel_saved(shared, move |_| Ok(chat.clone()));
        return;
    }
    let shared = shared.clone();
    let asked = std::thread::Builder::new()
        .name("app-take-back".into())
        .spawn(move || {
            let since = Instant::now();
            let workers = loop {
                match worker_call(&shared, "list_workers", json!({}), CALL_TIMEOUT) {
                    Ok(listed) => break listed["workers"].as_array().cloned().unwrap_or_default(),
                    Err(_)
                        if since.elapsed() < waiting_limit()
                            && !shared.stop.load(Ordering::Relaxed) =>
                    {
                        std::thread::sleep(look_again());
                    }
                    Err(error) => {
                        eprintln!("app: no computer was asked for a message to cancel: {error:#}");
                        return;
                    }
                }
            };
            let asked = workers
                .iter()
                .filter(|worker| at == AUTO || worker["name"] == *at)
                .filter_map(|worker| worker["id"].as_str())
                .map(|id| vendetta_protocol::worker_prompt(id, &chat));
            let mut names: Vec<String> = asked.collect();
            // Without a coordinator, or before it lists any, it is this computer's.
            if names.is_empty() {
                names.push(chat);
            }
            for name in names {
                cancel_saved(&shared, move |_| Ok(name.clone()));
            }
        });
    if let Err(error) = asked {
        eprintln!("app: the message of a chat that is no more was not cancelled: {error:#}");
    }
}

/// [`until_cancelled`], aside.
fn cancel_saved(shared: &Arc<Shared>, named: impl Fn(&Shared) -> Result<String> + Send + 'static) {
    let shared = shared.clone();
    let taken = std::thread::Builder::new()
        .name("app-take-back".into())
        .spawn(move || until_cancelled(&shared, named));
    if let Err(error) = taken {
        eprintln!("app: the message of a chat that is no more was not cancelled: {error:#}");
    }
}

/// Cancels the first message `named` of a chat that is no more: asked until its computer answers.
fn until_cancelled(shared: &Shared, named: impl Fn(&Shared) -> Result<String>) {
    let since = Instant::now();
    while let Err(error) = named(shared).and_then(|name| cancel(shared, &name)) {
        if since.elapsed() >= waiting_limit() || shared.stop.load(Ordering::Relaxed) {
            eprintln!("app: the message of a chat that is no more was not cancelled: {error:#}");
            return;
        }
        std::thread::sleep(look_again());
    }
}

/// Whether the saved message `name` was taken back.
fn cancel(shared: &Shared, name: &str) -> Result<bool> {
    let args = json!({"prompt": name});
    let answer = worker_call(shared, "cancel_prompt", args, CALL_TIMEOUT)?;
    Ok(answer["cancelled"] == true)
}

/// Says which row of the message log a saved first message is.
fn name_row(shared: &Shared, topic: &str) {
    let mut state = shared.hub.lock();
    let Ok(chat) = state.agent_chat(topic) else {
        return;
    };
    let row = GivenRow {
        source: chat,
        ts_ms: 0,
    };
    state.first_row(&shared.hub, topic, Some(&row));
    drop(state);
    shared.hub.changed.notify_all();
}

/// The name of a start's first message where it is saved.
fn saved_name(state: &mut crate::app::State, topic: &str) -> Result<String> {
    let chat = state.agent_chat(topic)?;
    let launch = state.launch_of(topic);
    let keys = launch.map(|launch| [&launch.conversation_key, &launch.process_key]);
    let mut keys = keys.into_iter().flatten().flatten();
    let computer = keys.find_map(|key| vendetta_protocol::worker_identity(key));
    Ok(match computer {
        Some((worker, _)) => vendetta_protocol::worker_prompt(worker, &chat),
        None => chat,
    })
}

/// How a first message stands that the process before this one may have had saved.
enum Stands {
    /// Not there, or cancelled.
    Not,
    /// There: it goes, or says why it does not.
    Saved,
    Read,
}

/// Asks the agent's computer for the first message saved for `topic`, until that answers.
fn stands(shared: &Shared, topic: &str) -> std::result::Result<Stands, Failure> {
    let name =
        saved_name(&mut shared.hub.lock(), topic).map_err(|error| failed(format!("{error:#}")))?;
    let since = Instant::now();
    loop {
        let args = json!({"prompts": [name]});
        let listed = worker_call(shared, "prompts", args, CALL_TIMEOUT).and_then(|listed| {
            Ok(serde_json::from_value::<
                vendetta_protocol::rpc::plugins::Prompts,
            >(listed)?)
        });
        if let Ok(listed) = listed
            && !listed.unanswered.contains(&name)
        {
            use vendetta_protocol::rpc::plugins::Delivery;
            let mut prompts = listed.prompts.into_iter();
            let prompt = prompts.find(|prompt| prompt.prompt == name);
            return Ok(match prompt.and_then(|prompt| prompt.delivery) {
                Some(Delivery::Waiting | Delivery::Dropped) => Stands::Saved,
                Some(Delivery::Read) => Stands::Read,
                _ => Stands::Not,
            });
        }
        if cancelled(shared, topic) || since.elapsed() >= waiting_limit() {
            return Err(failed(
                "The agent's computer did not say whether it has the first message.",
            ));
        }
        std::thread::sleep(look_again());
    }
}

/// Goes on with the starts the process before this one left.
pub(super) fn resume(shared: &Arc<Shared>) {
    let begun = {
        let mut state = shared.hub.lock();
        let begun = state.begun();
        for topic in &begun {
            let run = state.run_mut(topic);
            run.running = true;
            run.restarted = true;
        }
        begun
    };
    for topic in begun {
        spawn_start(shared, topic);
    }
}

/// A refusal of the chat's id by the app's own worker, too old to know it, in words: that
/// worker says it of the others and the sandboxes itself.
fn older(shared: &Shared, error: anyhow::Error) -> anyhow::Error {
    use vendetta_protocol::rpc::launch::{refuses_chat, runs_older};
    if !refuses_chat(&format!("{error:#}")) {
        return error;
    }
    let name = shared.hub.lock().serving_worker();
    anyhow::anyhow!(runs_older(&name.map_or_else(
        || "computer it starts on".to_owned(),
        |name| format!("computer {name}")
    )))
}

/// The conversation of the manager whose team a new agent joins.
fn managed_by(arguments: &Value) -> Option<String> {
    arguments["managed_by"]
        .as_str()
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// The project the new chat opens in, as the router keys its group, and its
/// name when that is a record's id: `project_id` names the record, and the
/// worker finds its checkout on `place`, so `project` does not go with it.
/// Neither project nor folder is a new chat: in Chats, in a folder the worker
/// makes, so neither goes to it; Chats on another place keeps its place.
fn chat_project(arguments: &mut Value) -> Result<(String, Option<String>)> {
    let given = |name: &str| {
        arguments[name]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    // Chats on another worker (`place` one `list_projects` offers for it):
    // a chat started there, in this worker's Chats group.
    if given("project_id").as_deref() == Some(CHATS_ID)
        && given("place").is_some_and(|place| place != vendetta_protocol::rpc::projects::HOST)
    {
        ensure!(
            given("cwd").is_none() && given("subdir").is_none(),
            "A chat has no folder to start in"
        );
        if let Some(fields) = arguments.as_object_mut() {
            fields.remove("project");
        }
        return Ok((vendetta_protocol::CHATS.to_owned(), None));
    }
    let id = given("project_id").filter(|id| id != CHATS_ID);
    if let Some(id) = id {
        ensure!(
            given("cwd").is_none(),
            "A project's agent starts in its checkout"
        );
        let name = given("project");
        if let Some(fields) = arguments.as_object_mut() {
            fields.remove("project");
            fields.remove("cwd");
        }
        return Ok((id, name));
    }
    if let Some(project) = given("project") {
        ensure!(
            given("place").is_none() && given("subdir").is_none(),
            "A place needs the project's id"
        );
        // A project shared with this person: in its group, where its agents list.
        return Ok(match given("person") {
            Some(person) => (crate::shared_project(&person, &project), None),
            None => (project, None),
        });
    }
    ensure!(given("cwd").is_none(), "Missing project");
    if let Some(fields) = arguments.as_object_mut() {
        for field in ["project", "project_id", "cwd", "place", "subdir"] {
            fields.remove(field);
        }
    }
    Ok((vendetta_protocol::CHATS.to_owned(), None))
}

/// Documents and videos as a chat's send gives them: private files in the
/// app router's cache, the prompt naming each after its quoted metadata.
fn save_documents(
    shared: &Shared,
    attachments: &[Attachment],
    text: Option<&str>,
    prepared: &mut Prepared,
) -> Result<()> {
    let documents: Vec<&Attachment> = attachments
        .iter()
        .filter(|attachment| {
            matches!(
                attachment.kind,
                AttachmentKind::Document | AttachmentKind::Video
            )
        })
        .collect();
    if documents.is_empty() {
        return Ok(());
    }
    let mut cache = file_cache(shared)?;
    let mut entries = Vec::new();
    let result = (|| -> Result<()> {
        for document in &documents {
            let path = match &document.video {
                Some(staged) => cache.put_file(
                    staged.path(),
                    document.kind == AttachmentKind::Video,
                    &document.mime,
                    document.file_name.as_deref(),
                )?,
                None => cache.put_document(&document.bytes, document.file_name.as_deref())?,
            };
            prepared.written.push(path.clone());
            // The caption belongs to the first attachment, as in an album.
            let caption = std::ptr::eq(*document, &attachments[0])
                .then_some(text)
                .flatten();
            entries.push(vendetta_media::document_entry(
                if document.kind == AttachmentKind::Video {
                    "Current video"
                } else {
                    "Current document"
                },
                document.file_name.as_deref(),
                Some(&document.mime),
                caption,
                &path,
            )?);
        }
        Ok(())
    })();
    if let Err(error) = result {
        forget_files(&prepared.written);
        return Err(error);
    }
    prepared.prompt = Some(vendetta_media::with_documents(
        &entries,
        text.unwrap_or_default(),
    ));
    prepared.files = true;
    Ok(())
}

/// Where the files of a chat's sends are kept for who reads them.
pub(super) fn file_cache(shared: &Shared) -> Result<vendetta_media::photo_cache::Cache> {
    vendetta_media::photo_cache::Cache::new(shared.directory.join(format!(
        "messaging-app-{}-{}.media",
        crate::app::ACCOUNT,
        crate::app::OWNER
    )))
}

fn forget_files(paths: &[PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

fn spawn_start(shared: &Arc<Shared>, topic: String) {
    let shared = shared.clone();
    std::thread::Builder::new()
        .name("app-start".into())
        .spawn(move || {
            let outcome = run_start(&shared, &topic);
            let cancelled = {
                let mut state = shared.hub.lock();
                let run = state.run_mut(&topic);
                run.running = false;
                let cancelled = run.cancelled;
                // A service that stops saves no failure: the next one goes on with the start, and
                // meets one that is real again.
                if let Err(error) = &outcome
                    && !cancelled
                    && !shared.stop.load(Ordering::Relaxed)
                {
                    let _ = state.set_phase(
                        &topic,
                        StartPhase::Failed,
                        Some(error.reason.clone()),
                        error.retry,
                    );
                }
                cancelled
            };
            if cancelled {
                cancel_started(&shared, &topic);
            }
            shared.hub.changed.notify_all();
        })
        .expect("start thread");
}

/// Why a start failed, and whether Retry is offered.
struct Failure {
    reason: String,
    retry: bool,
}

fn failed(reason: impl Into<String>) -> Failure {
    Failure {
        reason: vendetta_kit::agent_toasts::without_cut_code(&reason.into()),
        retry: true,
    }
}

fn worker_call(shared: &Shared, method: &str, args: Value, timeout: Duration) -> Result<Value> {
    vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?
        .call_timeout(method, args, timeout)
}

fn phase(shared: &Shared, topic: &str, phase: StartPhase, reason: Option<String>) {
    let mut state = shared.hub.lock();
    let start = state.start_of(topic);
    if start.is_none_or(|start| start.phase == phase && start.reason == reason) {
        return;
    }
    if let Err(error) = state.set_phase(topic, phase, reason, false) {
        eprintln!("app: a start's phase was not saved: {error:#}");
    }
    drop(state);
    shared.hub.changed.notify_all();
}

fn cancelled(shared: &Shared, topic: &str) -> bool {
    let state = shared.hub.lock();
    state.topic(topic).is_none()
        || state.run(topic).is_none_or(|run| run.cancelled)
        || shared.stop.load(Ordering::Relaxed)
}

/// Starts the agent behind a starting chat, or waits again on one a failed
/// start left running, and delivers its first message.
fn run_start(shared: &Shared, topic: &str) -> std::result::Result<(), Failure> {
    let (record, launch) = {
        let state = shared.hub.lock();
        (
            state.start_of(topic).cloned(),
            state.launch_of(topic).cloned(),
        )
    };
    let record = record.ok_or_else(|| failed("This chat has no start"))?;
    // A chat whose launch went with its deleted conversation starts afresh.
    let mut launch = launch.unwrap_or_else(|| LaunchRecord {
        provider: record.choices["provider"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        managed_by: managed_by(&record.choices),
        ..LaunchRecord::default()
    });
    let (known, restarted) = {
        let mut state = shared.hub.lock();
        let run = state.run_mut(topic);
        (
            run.saved || run.first.is_some(),
            std::mem::take(&mut run.restarted),
        )
    };
    if !known {
        // Only its computer has it now.
        match stands(shared, topic)? {
            Stands::Saved => shared.hub.lock().run_mut(topic).saved = true,
            Stands::Read => {
                let _ = shared.hub.lock().end_start(topic);
                return Ok(());
            }
            Stands::Not if restarted => return Err(failed(RESTARTED)),
            Stands::Not => {}
        }
        // The launch the process before asked for may not be listed yet.
        if restarted && launch.asked && launch.process_key.is_none() {
            began(shared, topic, &mut launch, || !cancelled(shared, topic));
        }
        if cancelled(shared, topic) {
            return Ok(());
        }
    }
    transcribe(shared, topic)?;
    // An agent an earlier start left running is waited on again.
    let mut found = still_runs(shared, topic, &mut launch)?;
    if !found {
        phase(shared, topic, StartPhase::Launching, None);
        match self::launch(shared, topic, &record, launch) {
            Ok(begun) => launch = begun,
            Err(failure) => {
                // One nobody answered may have begun its agent, which is listed then.
                let asked = shared.hub.lock().launch_of(topic).cloned();
                launch = match asked.filter(|launch| launch.asked && launch.process_key.is_none()) {
                    Some(launch) => launch,
                    None => return Err(failure),
                };
                found = began(shared, topic, &mut launch, || !cancelled(shared, topic));
                if cancelled(shared, topic) {
                    return Ok(());
                }
                if !found {
                    return Err(failure);
                }
            }
        }
    }
    let unsaved = {
        let state = shared.hub.lock();
        state.run(topic).and_then(Run::unsaved).is_some()
    };
    if found && unsaved {
        // The launch nobody answered may have saved it.
        match stands(shared, topic)? {
            Stands::Saved => shared.hub.lock().run_mut(topic).saved = true,
            Stands::Read => {
                name_row(shared, topic);
                let mut state = shared.hub.lock();
                state.first_outcome(topic, true, None);
                let _ = state.end_start(topic);
                return Ok(());
            }
            Stands::Not => {}
        }
    }
    deliver(shared, topic, &launch, record.manager)
}

/// When the process a key names began, by its computer's count; one that can't
/// be read sorts last.
fn process_start(key: &str) -> u64 {
    let key = vendetta_protocol::worker_identity(key).map_or(key, |(_, inner)| inner);
    let key = vendetta_protocol::sandbox_identity(key).map_or(key, |(_, inner)| inner);
    vendetta_protocol::process_identity(key)
        .and_then(|(.., start)| start.parse().ok())
        .unwrap_or(u64::MAX)
}

/// Whether the agent of a launch whose answer was lost is listed, asked for as long as one takes to
/// be, while `wanted`.
fn began(
    shared: &Shared,
    topic: &str,
    launch: &mut LaunchRecord,
    wanted: impl Fn() -> bool,
) -> bool {
    let since = Instant::now();
    while !matches!(still_runs(shared, topic, launch), Ok(true)) {
        if since.elapsed() >= LAUNCHED || !wanted() {
            return false;
        }
        std::thread::sleep(look_again());
    }
    true
}

/// Whether the agent an earlier start began still runs: its process, or, where
/// that was never read, the agent listed with the chat's id, whose keys
/// `launch` takes. Anything short of an answer ends the start: taken as no, it
/// could start a second agent.
fn still_runs(
    shared: &Shared,
    topic: &str,
    launch: &mut LaunchRecord,
) -> std::result::Result<bool, Failure> {
    let ask = |method: &str, args: Value| {
        worker_call(shared, method, args, CALL_TIMEOUT).map_err(|error| {
            failed(format!(
                "Vendetta could not check whether the agent still runs: {error:#}"
            ))
        })
    };
    if let Some(key) = &launch.process_key {
        return Ok(ask("process_gone", json!({"process_key": key}))?["gone"] == false);
    }
    if !launch.asked && launch.pane.is_none() {
        return Ok(false);
    }
    let chat = shared
        .hub
        .lock()
        .agent_chat(topic)
        .map_err(|error| failed(format!("{error:#}")))?;
    let listed = ask("list_agents", json!({}))?;
    let agents = listed["agents"].as_array().into_iter().flatten();
    // What the agent started carries its id too, and its process began after it,
    // whatever the age of the conversation it runs.
    let theirs = agents.filter(|agent| agent["chat"] == *chat);
    let began = |agent: &&Value| process_start(agent["process_key"].as_str().unwrap_or_default());
    let Some(agent) = theirs.min_by_key(began) else {
        if launch.pane.is_none() {
            return Ok(false);
        }
        // Not listed proves nothing: it may still be booting.
        return Err(failed(
            "Vendetta cannot see this chat's agent yet, so nothing was started beside it. Check \
             its terminal; if it is not running, delete this chat and start again.",
        ));
    };
    let key = |field: &str| {
        agent[field]
            .as_str()
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
    };
    launch.process_key = key("process_key");
    launch.conversation_key = key("conversation_key");
    let _ = shared.hub.lock().set_launch(topic, Some(launch.clone()));
    Ok(true)
}

fn transcribe(shared: &Shared, topic: &str) -> std::result::Result<(), Failure> {
    let Some(bytes) = shared
        .hub
        .lock()
        .run(topic)
        .and_then(|run| run.voice.clone())
    else {
        return Ok(());
    };
    let heard = (|| -> Result<String> {
        let client = client(shared)?;
        let transcriber =
            vendetta_transcription::Worker::offered(&client, shared.control.clone(), "messaging")?
                .context("Voice needs transcription, which is not set up")?;
        let max_seconds = shared
            .hub
            .voice_max_seconds
            .load(std::sync::atomic::Ordering::Relaxed);
        let heard = vendetta_transcription::Transcriber::transcribe_up_to(
            &transcriber,
            vendetta_transcription::Audio::from_bytes(bytes)?,
            max_seconds,
            &shared.stop,
        )?;
        ensure!(
            !heard.text.trim().is_empty(),
            "Nothing was heard in the voice note"
        );
        Ok(heard.text)
    })()
    .map_err(|error| failed(format!("The voice note was not transcribed: {error:#}")))?;
    let mut state = shared.hub.lock();
    let run = state.run_mut(topic);
    run.voice = None;
    if let Some(first) = run.first.as_mut() {
        first.prompt = Some(heard.clone());
    }
    state.first_transcript(topic, heard);
    Ok(())
}

/// How often the job making an agent's place is asked after.
const PLACE_POLL: Duration = Duration::from_secs(1);

/// The worker's `create_agent`, deferring the first message, a manager's
/// brief included, once its place is made. The agent carries the chat's id.
fn launch(
    shared: &Shared,
    topic: &str,
    record: &StartRecord,
    mut launch: LaunchRecord,
) -> std::result::Result<LaunchRecord, Failure> {
    let mut arguments = record.choices.clone();
    // One saved goes from there.
    let first = shared.hub.lock().run(topic).and_then(Run::unsaved);
    if let Some(first) = first {
        if saves(&arguments, record.manager, &first) {
            arguments["save_first"] = json!({"files": first.written});
        }
        if let Some(prompt) = &first.prompt {
            arguments[if record.manager { "task" } else { "prompt" }] = json!(prompt);
        }
        if !first.images.is_empty() {
            arguments["images"] = json!(first.images);
        }
        if first.files {
            arguments["files"] = json!(true);
        }
    }
    arguments["defer_prompt"] = json!(true);
    arguments["chat"] = json!(
        shared
            .hub
            .lock()
            .agent_chat(topic)
            .map_err(|error| failed(format!("{error:#}")))?
    );
    let mut told = None;
    let created = vendetta_protocol::rpc::projects::create_after_job(
        |method, arguments| {
            ensure!(!cancelled(shared, topic), "The chat was deleted");
            let launches = method == "create_agent";
            if launches {
                let mut state = shared.hub.lock();
                let bound = state.bound_conversation(topic);
                // Started again, it has the conversation it had.
                launch.replaces = bound.filter(|key| launch.conversation_key.as_ref() != Some(key));
                launch.asked = true;
                let _ = state.set_launch(topic, Some(launch.clone()));
            }
            if launches && arguments["place"] != record.choices["place"] {
                // Its place is made: Retry starts the agent there.
                let place = arguments["place"].clone();
                let _ = shared.hub.lock().set_place(topic, place);
            }
            let asked = arguments["place"].clone();
            let answer = worker_call(shared, method, arguments, run_time())?;
            if answer["job"].is_object() {
                let mut state = shared.hub.lock();
                if let (true, Some(run)) = (answer["run"].is_object(), answer["place"].as_str()) {
                    // By its name, Retry joins this run while it is made. Another
                    // worker's is asked for through its maker.
                    let maker = asked.as_str().and_then(|at| at.split_once('/'));
                    let place = match maker {
                        Some((maker, _)) => format!("{maker}/{run}"),
                        None => run.to_owned(),
                    };
                    let _ = state.set_place(topic, place.into());
                }
                let _ = state.set_start_place(topic, &answer);
                drop(state);
                shared.hub.changed.notify_all();
            }
            Ok(answer)
        },
        arguments,
        vendetta_protocol::timer("PLACE_POLL", PLACE_POLL),
        |job| {
            let step = job["step"].as_str().map(str::to_owned);
            if step != told {
                told.clone_from(&step);
                let steps = serde_json::from_value(job["steps"].clone()).unwrap_or_default();
                let _ = shared.hub.lock().set_step(topic, step, steps);
                shared.hub.changed.notify_all();
            }
        },
    );
    let receipt = match created {
        Ok(receipt) => receipt,
        Err(error) => {
            let uncertain = vendetta_protocol_rt::uncertain(&error);
            launch.asked &= uncertain;
            let _ = shared.hub.lock().set_launch(topic, Some(launch));
            if uncertain {
                return Err(failed(
                    "Vendetta could not tell whether the agent started. Check its terminal before you retry.",
                ));
            }
            let text = older(shared, error).to_string();
            let sentence = wire::Refusal::parse(&text).map_or_else(
                || vendetta_kit::agent_toasts::refusal_words(&text),
                |(_, sentence)| sentence.to_owned(),
            );
            return Err(failed(sentence));
        }
    };
    let text = |field: &str| {
        receipt[field]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    if let Some(provider) = text("provider") {
        launch.provider = provider;
    }
    launch.process_key = text("process_key");
    launch.process_error = text("process_error");
    launch.conversation_key = text("conversation_key").or(launch.conversation_key);
    // A sandbox's receipt names the host's attach pane, not the agent's.
    if receipt["sandbox"].is_null() {
        launch.server_key = text("server_key");
        launch.pane = text("pane");
    }
    {
        let mut state = shared.hub.lock();
        let _ = state.set_launch(topic, Some(launch.clone()));
        if receipt["saved"] == true {
            state.run_mut(topic).saved = true;
        }
    }
    shared.hub.changed.notify_all();
    Ok(launch)
}

/// Waits for the agent to take input, a bounded call at a time, and sends
/// its first message once: a `manager`'s as its brief's request. One saved goes by itself, and this
/// says so in the chat.
fn deliver(
    shared: &Shared,
    topic: &str,
    launch: &LaunchRecord,
    manager: bool,
) -> std::result::Result<(), Failure> {
    use vendetta_protocol::rpc::launch::{Delivered, FirstOutcome};
    let (saved, first) = {
        let state = shared.hub.lock();
        let run = state.run(topic);
        (run.is_some_and(|run| run.saved), run.and_then(Run::unsaved))
    };
    let mut first = first.unwrap_or_default();
    let mut launch = launch.clone();
    let mut agent = launch
        .process_key
        .clone()
        .or_else(|| launch.conversation_key.clone())
        .ok_or_else(|| {
            let why = launch
                .process_error
                .as_deref()
                .map_or_else(String::new, |why| {
                    format!(": {}", why.trim_end_matches('.'))
                });
            failed(format!(
                "The agent's process is unknown{why}. Check its terminal before you retry."
            ))
        })?;
    phase(shared, topic, StartPhase::Waiting, None);
    // A manager's goes in its brief, and a command is no message of the log.
    let is_command = |text: &str| text.trim_start().starts_with('/');
    // One name for however often it is sent: its computer may have it from a try nobody answered.
    let request = (saved || !manager && !first.prompt.as_deref().is_some_and(is_command))
        .then(|| shared.hub.lock().agent_chat(topic).ok())
        .flatten();
    match &request {
        Some(_) if saved => name_row(shared, topic),
        Some(request) => {
            let source = vendetta_protocol::given_source(request);
            let row = GivenRow { source, ts_ms: 0 };
            shared.hub.lock().first_row(&shared.hub, topic, Some(&row));
            shared.hub.changed.notify_all();
        }
        None => {}
    }
    let mut current = StartPhase::Waiting;
    let mut since = Instant::now();
    // The start is over with its message still to go: the agent runs, and shows its own state.
    let up = std::cell::Cell::new(false);
    let over = |why: Failure| {
        if !saved {
            return Err(why);
        }
        if !up.replace(true) {
            let mut state = shared.hub.lock();
            let _ = state.end_start(topic);
            state.run_mut(topic).running = false;
            drop(state);
            shared.hub.changed.notify_all();
        }
        Ok(())
    };
    loop {
        if cancelled(shared, topic) {
            return Ok(());
        }
        let mut arguments = json!({"agent": agent, "wait_ms": DELIVER_WAIT_MS});
        if let (Some(server), Some(pane)) = (&launch.server_key, &launch.pane) {
            arguments["server_key"] = json!(server);
            arguments["pane"] = json!(pane);
        }
        // Its worker keeps them once it is up: asked first whether it is.
        let elsewhere = first.files && vendetta_protocol::worker_identity(&agent).is_some();
        if !elsewhere {
            if let Some(prompt) = &first.prompt {
                arguments["prompt"] = json!(prompt);
            }
            if !first.images.is_empty() {
                arguments["images"] = json!(first.images);
            }
            if let Some(request) = &request {
                arguments["request"] = json!(request);
            }
            if manager {
                arguments["brief"] = json!(true);
            }
        }
        let reply = worker_call(
            shared,
            "deliver_first",
            arguments,
            Duration::from_millis(DELIVER_WAIT_MS) + CALL_TIMEOUT,
        );
        let delivered: Delivered = match reply.and_then(|value| Ok(serde_json::from_value(value)?))
        {
            Ok(delivered) => delivered,
            Err(error) if !saved && vendetta_protocol_rt::uncertain(&error) => {
                // It may have gone: never sent again; the owner may Resend.
                let mut state = shared.hub.lock();
                state.first_outcome(
                    topic,
                    false,
                    Some("Vendetta could not tell whether the agent got this message.".into()),
                );
                if manager {
                    state.notice(
                        topic,
                        "Vendetta could not tell whether the manager got its brief.",
                    );
                }
                let _ = state.end_start(topic);
                return Ok(());
            }
            Err(error) => {
                if since.elapsed() >= waiting_limit() {
                    over(failed(format!("{error:#}")))?;
                }
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        if let Some(key) = &delivered.conversation_key {
            // Only of its process can the worker say that it is gone.
            if launch.process_key.is_none() {
                agent = key.clone();
            }
            let mut state = shared.hub.lock();
            if let Some(mut launch) = state.launch_of(topic).cloned()
                && launch.conversation_key.as_deref() != Some(key.as_str())
            {
                launch.conversation_key = Some(key.clone());
                let _ = state.set_launch(topic, Some(launch));
            }
        }
        let ready = |taken: Option<(bool, Option<String>)>| {
            let mut state = shared.hub.lock();
            if let Some((taken, reason)) = taken {
                state.first_outcome(topic, taken, reason);
            }
            let _ = state.end_start(topic);
            drop(state);
            shared.hub.changed.notify_all();
        };
        match delivered.outcome {
            FirstOutcome::Sent => {
                let row = delivered.row.as_ref();
                shared.hub.lock().first_row(&shared.hub, topic, row);
                ready(Some((true, None)));
                return Ok(());
            }
            FirstOutcome::Ready if elsewhere => {
                // A launch's process may be a script that began the agent as another.
                let there = delivered.conversation_key.as_deref().unwrap_or(&agent);
                stage_files(shared, there, &mut first)
                    .map_err(|error| failed(format!("Its files were not sent: {error:#}")))?;
            }
            FirstOutcome::Ready => {
                ready(None);
                return Ok(());
            }
            FirstOutcome::Refused => {
                if manager {
                    let why = delivered
                        .reason
                        .as_deref()
                        .unwrap_or("it did not take it")
                        .trim_end_matches('.');
                    shared.hub.lock().notice(
                        topic,
                        &format!(
                            "The manager started but was not briefed: {why}. Tell it its task here."
                        ),
                    );
                }
                ready(Some((false, delivered.reason)));
                return Ok(());
            }
            FirstOutcome::Gone => {
                // Restarted meanwhile, it goes on in another process.
                let before = launch.process_key.take();
                if matches!(still_runs(shared, topic, &mut launch), Ok(true))
                    && launch.process_key.is_some()
                    && launch.process_key != before
                {
                    agent = launch.process_key.clone().unwrap_or(agent);
                    continue;
                }
                let why = delivered
                    .reason
                    .unwrap_or_else(|| "The agent exited before it took input".into());
                if !up.get() {
                    return Err(failed(why));
                }
                // The start is over, and offers no Retry: its message says that it did not go.
                if withdraw(shared, topic) {
                    shared.hub.lock().first_outcome(topic, false, Some(why));
                    shared.hub.changed.notify_all();
                }
                return Ok(());
            }
            FirstOutcome::NeedsYou => {
                if current != StartPhase::NeedsYou {
                    current = StartPhase::NeedsYou;
                    since = Instant::now();
                }
                phase(shared, topic, StartPhase::NeedsYou, delivered.reason);
                if since.elapsed() >= NEEDS_YOU_LIMIT {
                    over(failed(
                        "Nothing was answered in its terminal for 30 minutes.",
                    ))?;
                }
                std::thread::sleep(look_again());
            }
            FirstOutcome::Waiting => {
                if current != StartPhase::Waiting {
                    current = StartPhase::Waiting;
                    since = Instant::now();
                    phase(shared, topic, StartPhase::Waiting, None);
                }
                if since.elapsed() >= waiting_limit() {
                    over(failed(
                        format!(
                            "It did not take input in {} seconds. {}",
                            waiting_limit().as_secs(),
                            delivered.reason.unwrap_or_default()
                        )
                        .trim_end()
                        .to_owned(),
                    ))?;
                }
            }
        }
    }
}

/// Writes `first`'s files on the worker `agent` runs on, another than this
/// one, and names them there in its prompt.
fn stage_files(shared: &Shared, agent: &str, first: &mut Prepared) -> Result<()> {
    let client = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
    let id = listed(&client, |listed| {
        listed["process_key"] == agent || listed["conversation_key"] == agent
    })?;
    let mut prompt = first.prompt.take().unwrap_or_default();
    for path in &first.written {
        let there = stage_file(&client, &id, path)?;
        prompt = prompt.replace(
            &serde_json::to_string(path)?,
            &serde_json::to_string(&there)?,
        );
    }
    first.prompt = Some(prompt);
    first.files = false;
    Ok(())
}

/// The file at `path`, in pieces: its path on the worker of agent `id`.
fn stage_file(client: &vendetta_protocol_rt::Client, id: &str, path: &Path) -> Result<PathBuf> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).context("The file is no longer kept")?;
    let size = file.metadata()?.len();
    let mut upload = Value::Null;
    let (mut offset, mut piece) = (
        0,
        vec![0u8; vendetta_protocol::rpc::people::MAX_STAGED_PIECE],
    );
    loop {
        let length = (size - offset).min(piece.len() as u64) as usize;
        file.read_exact(&mut piece[..length])
            .context("The file changed while being sent")?;
        let staged = client.call_timeout(
            "stage_agent_file",
            json!({"id": id, "upload": upload, "offset": offset, "size": size,
                "data": STANDARD.encode(&piece[..length]),
                "extension": path.extension().and_then(|it| it.to_str()).unwrap_or("bin")}),
            CALL_TIMEOUT,
        )?;
        offset += length as u64;
        if offset == size {
            let there = staged["path"].as_str().context("The worker kept no file")?;
            return Ok(there.into());
        }
        upload = staged["upload"].clone();
    }
}

/// The handle `client` lists an agent under.
fn listed(client: &vendetta_protocol_rt::Client, is: impl Fn(&Value) -> bool) -> Result<String> {
    client.call_timeout("list_agents", json!({}), CALL_TIMEOUT)?["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| is(agent))
        .and_then(|agent| agent["id"].as_str())
        .map(str::to_owned)
        .context("Its process is not listed yet")
}

/// `agents retry {topic}`: a failed start with Retry runs again.
pub(super) fn retry(shared: &Arc<Shared>, args: &Value) -> Result<Value> {
    let topic = args["topic"].as_str().context("Missing chat")?.to_owned();
    {
        let mut state = shared.hub.lock();
        let start = state
            .start_of(&topic)
            .context("That chat is not starting")?
            .clone();
        ensure!(
            start.phase == StartPhase::Failed && start.retry,
            "Only a failed start is retried"
        );
        ensure!(
            !state.run(&topic).is_some_and(|run| run.running),
            "This chat's start is running"
        );
        let run = state.run_mut(&topic);
        run.running = true;
        run.cancelled = false;
        state.set_phase(&topic, StartPhase::Launching, None, false)?;
    }
    shared.hub.changed.notify_all();
    spawn_start(shared, topic.clone());
    Ok(json!(wire::RetriedStart { topic }))
}

/// Whether a chat is a new agent's that the router has not bound yet: one
/// starting, or ready with its launch still unbound.
pub(super) fn starting_chat(shared: &Shared, topic: &str) -> bool {
    let state = shared.hub.lock();
    state.start_of(topic).is_some() || state.launch_of(topic).is_some()
}

/// `delete {topic}` of a starting chat: the chat goes at once and its first
/// message never does; a process the start began goes as `delete_agent`
/// deletes, once the start's thread has stopped.
pub(super) fn delete_starting(shared: &Arc<Shared>, topic: &str) -> Result<Value> {
    let running = {
        let mut state = shared.hub.lock();
        // A launch whose answer did not come may have saved it, at the place that was asked for.
        let launch = state.launch_of(topic);
        if launch.is_some_and(|launch| launch.asked && launch.conversation_key.is_none())
            && let Some(start) = state.start_of(topic)
        {
            let place = start.choices["place"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            take_back(shared, &place, state.agent_chat(topic)?);
        }
        let run = state.run_mut(topic);
        run.cancelled = true;
        let running = run.running;
        state.delete_starting(topic)?;
        running
    };
    shared.hub.changed.notify_all();
    match running {
        // Its thread does the rest once it stopped.
        true => {
            if let Some(name) = may_be_saved(shared, topic) {
                cancel_saved(shared, move |_| Ok(name.clone()));
            }
        }
        false => {
            let (shared, topic) = (shared.clone(), topic.to_owned());
            std::thread::Builder::new()
                .name("app-start-end".into())
                .spawn(move || cancel_started(&shared, &topic))
                .context("The agent's end could not be asked for")?;
        }
    }
    Ok(json!({"topic": topic}))
}

/// The name of a start's first message, where its computer may have it.
fn may_be_saved(shared: &Shared, topic: &str) -> Option<String> {
    let mut state = shared.hub.lock();
    let run = state.run(topic).is_some_and(|run| run.saved);
    let launch = state.launch_of(topic);
    let saved = run || launch.is_some_and(|launch| launch.conversation_key.is_some());
    saved.then(|| saved_name(&mut state, topic).ok()).flatten()
}

/// The first message of a chat goes no more, where its computer has it: whether that took it back.
fn withdraw(shared: &Shared, topic: &str) -> bool {
    let name = may_be_saved(shared, topic);
    name.is_some_and(|name| {
        cancel(shared, &name).unwrap_or_else(|error| {
            eprintln!("app: a starting chat's message was not cancelled: {error:#}");
            false
        })
    })
}

/// After a starting chat was deleted: its first message's files and any
/// process the start began.
fn cancel_started(shared: &Shared, topic: &str) {
    if let Some(name) = may_be_saved(shared, topic) {
        until_cancelled(shared, |_| Ok(name.clone()));
    }
    let mut launch = shared.hub.lock().launch_of(topic).cloned();
    // Of a launch whose answer was lost, only the chat's id says which agent it began.
    if let Some(launch) = &mut launch
        && launch.asked
        && launch.process_key.is_none()
    {
        began(shared, topic, launch, || {
            !shared.stop.load(Ordering::Relaxed)
        });
    }
    let run = {
        let mut state = shared.hub.lock();
        state.take_launch(topic);
        state.forget_run(topic)
    };
    if let Some(first) = run.and_then(|run| run.first) {
        forget_files(&first.written);
    }
    let Some(key) = launch.and_then(|launch| launch.conversation_key.or(launch.process_key)) else {
        return;
    };
    let delete = |key: &str| -> Result<std::result::Result<(), String>> {
        let answer = worker_call(shared, "delete_agent", json!({"agent": key}), run_time())?;
        Ok(match answer["rejected"] == true {
            true => Err(answer["reason"].as_str().unwrap_or_default().to_owned()),
            false => Ok(()),
        })
    };
    // One at work already is not deleted before it is stopped.
    let deleted = target(shared, &key).and_then(|key| {
        if delete(&key)?.is_err() {
            stop_agent(shared, &key)?;
            if let Err(why) = delete(&key)? {
                bail!("{why}");
            }
        }
        Ok(())
    });
    if let Err(error) = deleted {
        eprintln!("app: a deleted starting chat's agent was not deleted: {error:#}");
    }
}

/// The commands a starting chat answers itself: they only read.
pub(super) const READ_ONLY: &[&str] = &["/read", "/status"];

/// `/read` or `/status` sent to a starting chat, which the router has not
/// bound: answered here, reading only. `/read` shows the terminal as soon as
/// the start has a process, waiting or needing the owner; nothing reaches
/// the agent's input. The command's message ID.
pub(super) fn read_starting(
    shared: &Arc<Shared>,
    topic: &str,
    client_id: &str,
    command: &str,
) -> Result<String> {
    let (start, launch) = {
        let state = shared.hub.lock();
        (
            state.start_of(topic).cloned(),
            state.launch_of(topic).cloned(),
        )
    };
    let id = shared.hub.lock().owner_command(topic, client_id, command);
    shared.hub.changed.notify_all();
    let owner = shared.clone();
    let topic = topic.to_owned();
    let command = command.to_owned();
    std::thread::Builder::new()
        .name("app-start-read".into())
        .spawn(move || {
            let text = if command == "/status" {
                status_line(start.as_ref())
            } else {
                match launch.as_ref().and_then(|launch| snapshot(&owner, launch).transpose()) {
                    Some(Ok(text)) => format!(
                        "Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n{}",
                        if text.is_empty() { "(empty)" } else { &text }
                    ),
                    Some(Err(error)) => format!("The terminal could not be read: {error:#}"),
                    None => "The agent has no terminal yet: it is still starting.".to_owned(),
                }
            };
            owner.hub.lock().notice(&topic, &text);
            owner.hub.changed.notify_all();
        })
        .expect("read thread");
    Ok(id)
}

fn status_line(start: Option<&StartRecord>) -> String {
    let Some(start) = start else {
        return "The agent is up; its own status follows.".to_owned();
    };
    let phase = match start.phase {
        StartPhase::Launching => "Starting the agent.",
        StartPhase::Waiting => "Waiting for the agent to take input.",
        StartPhase::NeedsYou => "Waiting for you in its terminal.",
        StartPhase::Failed => "The agent didn't start.",
    };
    match &start.reason {
        Some(reason) => format!("{phase}\n{reason}"),
        None => phase.to_owned(),
    }
}

/// The start's agent's terminal, found as `deliver_first` finds it; none
/// before the launch named a process.
fn snapshot(shared: &Shared, launch: &LaunchRecord) -> Result<Option<String>> {
    let keys: Vec<&str> = [&launch.process_key, &launch.conversation_key]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    if keys.is_empty() && launch.pane.is_none() {
        return Ok(None);
    }
    let client = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
    let id = listed(&client, |agent| {
        keys.iter()
            .any(|key| agent["process_key"] == *key || agent["conversation_key"] == *key)
            || match (&launch.server_key, &launch.pane) {
                (Some(server), Some(pane)) => {
                    agent["server_key"] == server.as_str() && agent["pane"] == pane.as_str()
                }
                _ => false,
            }
    })?;
    let read = client.call_timeout("read_agent", json!({"id": id}), CALL_TIMEOUT)?;
    ensure!(
        read["id"] == id && read["untrusted"] == true,
        "Stale agent snapshot"
    );
    Ok(Some(
        read["text"]
            .as_str()
            .context("Invalid agent snapshot")?
            .to_owned(),
    ))
}
