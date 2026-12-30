//! Agents in project sandboxes: their files, pages, refusals, and resumes.

use super::*;

/// An agent in the project sandbox `groceries`, as the host worker lists
/// it: wrapped keys, pid 0, no host tmux fields, and `sandbox`.
pub(super) fn sandbox_agent(state: &str, pid: u32) -> Value {
    let process = vendetta_protocol::process_key("boot", "claude", pid, "9");
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 170, "9", "session-m");
    json!({"id":format!("sandbox-{pid}"),"provider":"claude",
            "conversation_key":vendetta_protocol::sandbox_key("groceries", &conversation).unwrap(),
            "process_key":vendetta_protocol::sandbox_key("groceries", &process).unwrap(),
            "session_id":"session-m","project":"groceries","title":"Shopping","state":state,
            "pid":0,"server_key":"","tmux_session_id":"","window":"","pane":"","sessions":[],
            "cwd":"/state/sandboxes/groceries/groceries",
            "sandbox":{"name":"groceries","state":"running","pid":pid,"pane":"%3","window":"@1",
                "session":"$0","host_pane":null}})
}

fn sandbox_fixture(state: &str, telegram: bool) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture(state, telegram);
    harness.lock().agents = vec![sandbox_agent(state, 170)];
    router.pages = directory.path().join("pages");
    router.tick().unwrap();
    (directory, harness, router)
}

const REFUSAL: &str = "sandbox_unreachable: The sandbox groceries cannot be reached.";

#[test]
fn a_sandbox_agents_chat_carries_its_sandbox() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    assert_eq!(router.state.topics.len(), 1);
    let chats = harness.lock().chats.clone().unwrap();
    assert_eq!(
        chats[0].sandbox,
        Some(crate::app_wire::AgentSandbox {
            name: "groceries".into(),
            state: crate::app_wire::SandboxState::Running,
        })
    );
    // A listing whose sandbox this plugin cannot read is not a host agent:
    // discovery refuses it.
    let mut odd = sandbox_agent("idle", 170);
    odd["sandbox"]["name"] = json!("Not A Name");
    harness.lock().agents = vec![odd];
    assert!(router.discover().is_err());
}

#[test]
fn a_prompt_waits_for_its_sandbox_and_the_next_one_behind_it() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    router.retry_after = Duration::ZERO;
    harness.lock().sandbox_refusal = Some(REFUSAL.into());
    for (sequence, text) in [(1, "first"), (2, "second")] {
        update(&mut router, &harness, sequence, text, false);
        router.tick().unwrap();
    }
    assert!(router.state.topics[0].pending.is_none());
    let held = router.held_prompts.values().next().unwrap();
    assert_eq!(
        held.wait.why.as_deref(),
        Some("Waiting: the sandbox groceries cannot be reached")
    );
    let tried = mutations(&harness).len();
    harness.lock().sandbox_refusal = None;
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    let sent: Vec<_> = sent[tried..]
        .iter()
        .map(|(_, args)| &args["text"])
        .collect();
    assert_eq!(sent, ["first", "second"]);
}

#[test]
fn a_prompt_to_a_stopped_sandbox_is_refused_with_its_reason() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    harness.lock().sandbox_refusal =
        Some("sandbox_stopped: The sandbox groceries is stopped.".into());
    update(&mut router, &harness, 1, "first", false);
    router.tick().unwrap();
    assert!(router.held_prompts.is_empty());
    assert_eq!(
        sent_texts(&harness),
        ["Nothing was submitted. The sandbox groceries is stopped."]
    );
}

#[test]
fn a_refused_stop_releases_its_claim_and_says_why() {
    let (_directory, harness, mut router) = sandbox_fixture("running", false);
    harness.lock().sandbox_refusal =
        Some("sandbox_stopped: The sandbox groceries is stopped.".into());
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text == "Nothing was sent. The sandbox groceries is stopped."),
        "{:?}",
        sent_texts(&harness)
    );
}

#[test]
fn a_sandbox_agents_photos_go_as_bytes_and_no_file_is_written_here() {
    let (directory, harness, mut router) = sandbox_fixture("idle", false);
    harness.lock().photos.insert("image".into(), image_bytes());
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("Look".into());
    incoming.photo = Some(vendetta_media::RemotePhoto {
        id: "image".into(),
        unique_id: "unique".into(),
        size: Some(image_bytes().len() as u64),
    });
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    let sent: Vec<(String, Value)> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_message" | "send_image"))
        .cloned()
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "send_image");
    assert_eq!(sent[0].1["text"], "Look");
    assert!(!directory.path().join("state.media").exists());
}

#[test]
fn photo_reads_a_sandbox_agents_file_inside_its_sandbox() {
    let (directory, harness, mut router) = sandbox_fixture("idle", false);
    // A host file at the same path is never opened.
    let path = directory.path().join("shot.png");
    fs::write(&path, b"not an image").unwrap();
    harness
        .lock()
        .sandbox_files
        .insert(path.display().to_string(), image_bytes());
    update(
        &mut router,
        &harness,
        1,
        &format!("/photo {}", path.display()),
        false,
    );
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_images[0].1, image_bytes());
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "read_agent_file_image"
                && args["path"] == path.display().to_string())
    );
}

fn sandbox_reference() -> Value {
    json!({"provider":"claude","session_id":"session-m",
            "conversation":vendetta_protocol::conversation_key("boot", "claude", 170, "9", "session-m"),
            "path":"/agent/.claude/projects/x/session-m.jsonl","record_id":"r1",
            "digest":"a".repeat(64),"offset":0,"device":1,"inode":2,"sandbox":"groceries"})
}

#[test]
fn a_sandbox_reply_brings_its_images_and_never_names_a_file_here() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    let image = STANDARD.encode(image_bytes());
    harness.lock().batches.insert(
        Some("baseline".into()),
        json!({"cursor":"next","supported":true,"has_more":false,"reset":false,"untrusted":true,
            "local_root":"/home/owner/Pictures",
        "messages":[
            {"id":"r1","text":"Here it is.","images":[{"mime_type":"image/png","data":image}],
             "final_reference":sandbox_reference()},
            {"id":"r2","text":"Named a file.","image_refs":["/etc/passwd.png"]},
            {"id":"r3","text":"Could not load.","images_error":"too large"},
        ]}),
    );
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        ["Here it is.", "Named a file.", "Could not load."]
    );
    assert_eq!(harness.lock().sent_images.len(), 1);
    assert_eq!(harness.lock().sent_images[0].1, image_bytes());
    let loaded = sent_texts(&harness)
        .iter()
        .filter(|text| text.starts_with("Image attachments could not be safely loaded"))
        .count();
    assert_eq!(loaded, 2);
    let reference = router.state.topics[0].final_reference.clone().unwrap();
    assert_eq!(reference.sandbox.as_deref(), Some("groceries"));
    // A sandbox reference that names another sandbox is not this agent's.
    let mut other: vendetta_protocol::FinalReference =
        serde_json::from_value(sandbox_reference()).unwrap();
    other.sandbox = Some("other".into());
    let agent: Agent = serde_json::from_value(sandbox_agent("idle", 170)).unwrap();
    assert!(sandboxes::final_belongs(&reference, &agent));
    assert!(!sandboxes::final_belongs(&other, &agent));
}

#[test]
fn a_sandbox_replys_pages_are_copied_here_under_its_name() {
    let (directory, harness, mut router) = sandbox_fixture("idle", false);
    harness
        .lock()
        .sandbox_pages
        .insert("plan".into(), b"<html>plan</html>".to_vec());
    let host_page = directory.path().join("pages").join("plan.html");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "next",
            &[(
                "r1",
                &format!(
                    "See [the plan](file:///agent/.local/state/vendetta/pages/plan.html), \
                         [mine](file://{}) and [gone](file:///p/missing.html).",
                    host_page.display()
                ),
            )],
            false,
        ),
    );
    router.tick().unwrap();
    let copied = directory.path().join("pages").join("groceries--plan.html");
    assert_eq!(fs::read(&copied).unwrap(), b"<html>plan</html>");
    let reply = replies(&harness).remove(0);
    assert_eq!(
        reply,
        format!(
            "See [the plan](file://{0}), [mine](file://{0}) and gone.",
            copied.display()
        )
    );
    assert!(!reply.contains("missing"));
}

/// Another worker names its sandboxes as it likes: its page never replaces
/// that of a sandbox here with the same name.
#[test]
fn another_workers_sandbox_page_replaces_none_of_a_sandbox_here() {
    const WORKER: &str = "00112233aabbccdd";
    let (directory, harness, mut router) = platform_fixture("idle", false);
    let pages = directory.path().join("pages");
    router.pages = pages.clone();
    fs::create_dir_all(&pages).unwrap();
    let own = pages.join("groceries--plan.html");
    fs::write(&own, b"mine").unwrap();
    let mut agent = sandbox_agent("idle", 170);
    for field in ["process_key", "conversation_key"] {
        let key = agent[field].as_str().unwrap();
        agent[field] = json!(vendetta_protocol::worker_key(WORKER, key).unwrap());
    }
    agent["worker"] = json!({"id": WORKER, "name": "lab", "pid": 0, "pane": "", "window": "",
                             "session": ""});
    {
        let mut h = harness.lock();
        h.agents = vec![agent];
        h.worker_pages
            .insert("groceries--plan".into(), b"theirs".to_vec());
        let link = "See [the plan](file:///agent/pages/plan.html).";
        let replies = batch("next", &[("r1", link)], false);
        h.batches.insert(Some("baseline".into()), replies);
    }
    router.tick().unwrap();
    router.tick().unwrap();
    let copied = pages.join("lab~groceries--plan.html");
    assert_eq!(
        replies(&harness),
        [format!("See [the plan](file://{}).", copied.display())]
    );
    assert_eq!(fs::read(&copied).unwrap(), b"theirs");
    assert_eq!(fs::read(&own).unwrap(), b"mine");
}

#[test]
fn a_sandbox_conversation_resumes_by_its_sandbox_and_the_prompt_waits_for_it() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", true);
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    harness.lock().history[0]["id"] = json!("archive-m");
    // The worker blanks a sandbox entry's folder: it names nothing here.
    harness.lock().history[0]["cwd"] = json!("");
    // Not linked: nothing started, and the prompt waits.
    harness.lock().sandbox_refusal = Some(REFUSAL.into());
    router.retry_after = Duration::ZERO;
    update(&mut router, &harness, 2, "continue", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(router.held_prompts.len(), 1);
    let resumed = sandbox_agent("idle", 171);
    {
        let mut h = harness.lock();
        h.sandbox_refusal = None;
        h.resume_receipt = Some(json!({"sandbox":{"name":"groceries","state":"running"},
                "process_key":resumed["process_key"],"conversation_key":resumed["conversation_key"],
                "target":"$0:@1.%3","server_key":"inner-server"}));
        h.resumed_agents = Some(vec![resumed]);
    }
    router.tick().unwrap();
    let sent = mutations(&harness);
    let sent: Vec<_> = sent
        .iter()
        .filter(|(_, args)| args["text"] == "continue")
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1["id"], "sandbox-171");
}

#[test]
fn a_stopped_sandboxes_topic_waits_for_its_transcript_without_failing_ticks() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    {
        let mut h = harness.lock();
        let mut exited = h.agents.remove(0);
        exited["exited"] = json!(true);
        h.history.push(exited);
        h.refuse_reads = Some("sandbox_stopped: The sandbox groceries is stopped.".into());
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(
        !router.state.topics[0].closed,
        "closed before its transcript was read"
    );
    // Once the sandbox answers, the topic is closed as any exited agent's.
    harness.lock().refuse_reads = None;
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
}

/// Closed before its first message, it left no conversation: its chat ends,
/// once no listing that lags can name it any more.
#[test]
fn an_exited_agent_elsewhere_with_no_conversation_left_ends_its_chat() {
    for (refusal, ends) in [
        ("Agent closed or restarted; refresh list_agents", true),
        ("worker_unreachable: worker b is not linked", true),
        ("share_none: this is not shared with you", true),
        ("sandbox_stopped: The sandbox groceries is stopped.", false),
        ("peer_unreachable: Ana cannot be reached", false),
    ] {
        let (_directory, harness, mut router) = sandbox_fixture("idle", false);
        {
            let mut h = harness.lock();
            h.agents.clear();
            h.refuse_reads = Some(refusal.into());
        }
        router.tick().unwrap();
        assert!(!router.state.topics[0].closed, "{refusal}: closed at once");
        router.absent_wait = std::time::Duration::ZERO;
        router.tick().unwrap();
        assert_eq!(router.state.topics[0].closed, ends, "{refusal}");
    }
}

/// How often the history was asked of one conversation.
pub(super) fn histories_asked(harness: &Arc<Mutex<Harness>>) -> usize {
    let harness = harness.lock();
    let calls = harness.calls.iter();
    calls
        .filter(|(name, args)| name == "list_history" && args["conversation_key"].is_string())
        .count()
}

/// The worker has yet to reach the sandbox, so its history leaves the agent out and says it is
/// incomplete: no exit, so its open card and its chat stay, until the history has its end.
#[test]
fn an_incomplete_history_that_lacks_an_agent_ends_neither_its_card_nor_its_chat() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    harness.lock().approval_buttons = true;
    super::question_menus::open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    router.absent_wait = Duration::ZERO;
    router.left_retry = Duration::from_secs(600);
    let mut entry = {
        let mut h = harness.lock();
        h.history_incomplete = true;
        h.agents.remove(0)
    };
    router.tick().unwrap();
    // Asked once, it is not asked again at every turn.
    let asked = histories_asked(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(asked > 0);
    assert_eq!(histories_asked(&harness), asked);
    assert!(!router.state.topics[0].closed);
    assert!(harness.lock().unanswerable.is_empty());

    entry["exited"] = json!(true);
    harness.lock().history = vec![entry];
    // Its minute is over.
    for asked in router.unheard.values_mut() {
        *asked = asked.checked_sub(chats::UNHEARD_RECHECK).unwrap();
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert_eq!(harness.lock().unanswerable.len(), 1);
}

/// The router starts with the worker, which has yet to reach the sandbox: the
/// history names the agent only later, and its last answer still comes.
#[test]
fn an_agent_that_exited_as_the_worker_restarted_is_waited_for() {
    let (directory, harness, mut router) = sandbox_fixture("idle", false);
    router.tick().unwrap();
    let cursor = router.state.topics[0].cursor.clone();
    assert!(cursor.is_some());
    drop(router);
    let mut entry = harness.lock().agents.remove(0);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    entry["id"] = json!("archive-m");
    entry["exited"] = json!(true);
    {
        let mut h = harness.lock();
        h.history = vec![entry];
        h.batches
            .insert(cursor, batch("end", &[("last", "LAST")], false));
    }
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["LAST"]);
    assert!(router.state.topics[0].closed);
}

/// Listed again after a pass without it, it is waited for anew once it exits.
#[test]
fn an_agent_listed_again_is_waited_for_anew() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", false);
    harness.lock().refuse_reads = Some("Agent closed or restarted; refresh list_agents".into());
    let listed = std::mem::take(&mut harness.lock().agents);
    router.tick().unwrap();
    assert_eq!(router.absent.len(), 1);
    harness.lock().agents = listed;
    router.tick().unwrap();
    assert!(router.absent.is_empty());
}

#[test]
fn a_sandbox_resume_waits_for_the_process_its_receipt_names() {
    let (_directory, harness, mut router) = sandbox_fixture("idle", true);
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    harness.lock().history[0]["id"] = json!("archive-m");
    harness.lock().history[0]["cwd"] = json!("");
    let stale = sandbox_agent("idle", 172);
    let resumed = sandbox_agent("idle", 171);
    {
        let mut h = harness.lock();
        h.resume_receipt = Some(json!({"sandbox":{"name":"groceries","state":"running"},
                "process_key":resumed["process_key"],"conversation_key":resumed["conversation_key"]}));
        h.resumed_agents = Some(vec![resumed]);
    }
    update(&mut router, &harness, 2, "continue", false);
    // The sandbox's listing lags the receipt by a few reads.
    harness.lock().listings_after_resume = (0..4).map(|_| vec![stale.clone()]).collect();
    router.tick().unwrap();
    assert!(harness.lock().calls.iter().any(|(name, args)| {
        name == "send_message" && args == &json!({"id":"sandbox-171","text":"continue"})
    }));
}

/// Another worker's entry that cannot be read is left out: this worker's chats
/// go on. One of its own is still refused.
#[test]
fn an_unreadable_entry_of_another_worker_holds_up_no_chat() {
    const WORKER: &str = "00112233aabbccdd";
    let mut theirs = sandbox_agent("idle", 171);
    for field in ["process_key", "conversation_key"] {
        let key = theirs[field].as_str().unwrap();
        theirs[field] = json!(vendetta_protocol::worker_key(WORKER, key).unwrap());
    }
    let odd = |field: &str, value: Value| {
        let mut entry = theirs.clone();
        entry[field] = value;
        entry
    };
    let mut sandbox = theirs.clone();
    sandbox["sandbox"]["name"] = json!("Not A Name");
    let unreadable = [
        sandbox,
        odd("title", json!(5)),
        odd("id", json!("")),
        odd("process_key", Value::Null),
        odd("conversation_key", Value::Null),
        odd("project_id", json!("a\nb")),
    ];

    let (_directory, harness, mut router) = platform_fixture("idle", false);
    router.tick().unwrap();
    let own = harness.lock().agents.clone();
    harness.lock().agents = own.iter().cloned().chain(unreadable).collect();
    assert_eq!(router.discover().unwrap().len(), own.len());
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("r1", "the answer")], false),
    );
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(
        replies(&harness)
            .iter()
            .any(|reply| reply.contains("the answer")),
        "{:?}",
        replies(&harness)
    );
    update(&mut router, &harness, 1, "go on", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).last().unwrap().1["text"], "go on");

    let mut bad = own[0].clone();
    bad["title"] = json!(5);
    harness.lock().agents = vec![bad];
    assert!(router.discover().is_err());
}
