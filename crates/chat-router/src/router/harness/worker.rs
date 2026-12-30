//! Scripted worker backend and router fixture setup for the shared router test harness.

use super::super::*;
use super::{FakeTransport, Harness, fixture_harnesses, fixture_harnesses_json, helpers::batch};
use parking_lot::Mutex;
use tempfile::TempDir;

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
        let mut noted = args.clone();
        if matches!(name, "send_message" | "send_image") {
            let request = noted.as_object_mut().unwrap().remove("request");
            let request = request.map(|request| request.as_str().unwrap().to_owned());
            harness.sent_as.extend(request);
        }
        harness.calls.push((name.into(), noted));
        if !super::super::is_observation(name) {
            harness.record_effect(name);
        }
        let process = args["process_key"].as_str();
        let conversation = args["conversation_key"].as_str();
        let about = harness.agents.iter().find(|agent| {
            process.is_some() && agent["process_key"].as_str() == process
                || conversation.is_some() && agent["conversation_key"].as_str() == conversation
                || args["id"].is_string() && agent["id"] == args["id"]
        });
        let id = about.map_or(&args["id"], |agent| &agent["id"]).clone();
        let key = about.and_then(|agent| agent["process_key"].as_str());
        // This worker's own answers of another person's agent: nobody asks that person's machine.
        let own = key.and_then(vendetta_protocol::peer_identity).is_some()
            && !vendetta_protocol::reach::SHARED.contains(&name);
        if super::super::is_observation(name)
            && !own
            && id.as_str().is_some_and(|id| {
                harness.silent.contains(id)
                    || harness.silent_places && name == "process_gone"
                    || harness.silent_reads.contains(id) && process.is_none()
            })
        {
            let id = id.as_str().unwrap_or_default().to_owned();
            harness.hung.push((name.to_owned(), id));
            return Err(vendetta_protocol_rt::Uncertain("Timed out".into()).into());
        }
        if own && args["id"].is_string() {
            return Err(vendetta_protocol_rt::Answered(format!(
                "peer_unsupported: {name} is not offered across a share"
            ))
            .into());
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
            "read_agent_page" | "read_page" if harness.silent_pages.is_some() => {
                let left = vendetta_protocol_rt::deadline::left().context("No limit")?;
                harness.silent_pages.as_mut().unwrap().push(left);
                Err(vendetta_protocol_rt::Uncertain("Timed out".into()).into())
            }
            "read_agent_page" => {
                let page = args["page"].as_str().unwrap_or_default();
                let data = harness
                    .sandbox_pages
                    .get(page)
                    .context("sandbox_unsupported: No such page in the sandbox.")?;
                Ok(json!({"id":args["id"],"page":page,"data":STANDARD.encode(data)}))
            }
            // By its name on the worker: a sandbox's with the sandbox's.
            "read_page" => {
                let page = args["page"].as_str().unwrap_or_default();
                let data = harness.worker_pages.get(page).context("No such page")?;
                let whose = &harness.page_owner;
                Ok(json!({"page": page, "data": STANDARD.encode(data),
                    "person": whose["person"], "sandbox": whose["sandbox"]}))
            }
            "app_address" => Ok(json!({"url": harness.app_url})),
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
            "read_agent_file" => {
                if let Some(err) = &harness.remote_file_error {
                    bail!("{err}");
                }
                let anchor = args["anchor"]
                    .as_str()
                    .filter(|anchor| !anchor.is_empty())
                    .context("Name the reply by its anchor")?;
                let path = args["path"].as_str().unwrap_or_default();
                let req = vendetta_media::video::normalize_path(Path::new(path));
                let cwd = harness
                    .agents
                    .iter()
                    .find(|agent| agent["id"] == args["id"])
                    .and_then(|agent| agent["cwd"].as_str())
                    .unwrap_or_default();
                let base = (!cwd.is_empty()).then(|| Path::new(cwd));
                let linked_kind = harness
                    .batches
                    .values()
                    .flat_map(|batch| batch["messages"].as_array().into_iter().flatten())
                    .filter_map(|message| message["text"].as_str())
                    .find(|text| vendetta_protocol::reference::reply_anchor(text) == anchor)
                    .and_then(|text| {
                        vendetta_media::video::media_references(text)
                            .into_iter()
                            .find_map(|reference| {
                                let (kind, target) =
                                    vendetta_media::video::media_reference_path(&reference.target)?;
                                let resolved = if target.is_absolute() {
                                    target
                                } else {
                                    base?.join(target)
                                };
                                (vendetta_media::video::normalize_path(&resolved) == req)
                                    .then_some(kind)
                            })
                    })
                    .context("not_linked: path is not linked in the referenced reply")?;
                let Some(bytes) = harness.remote_files.get(path) else {
                    return Ok(json!({
                        "id": args["id"],
                        "size": 0,
                        "offset": args["offset"],
                        "data": "",
                        "refusal": "unreadable",
                    }));
                };
                let size = bytes.len() as u64;
                let max_bytes = args["max_bytes"]
                    .as_u64()
                    .unwrap_or(vendetta_media::video::MAX_VIDEO_BYTES);
                if size == 0 {
                    return Ok(json!({
                        "id": args["id"],
                        "size": 0,
                        "offset": args["offset"],
                        "data": "",
                        "refusal": "unreadable",
                    }));
                }
                if size > max_bytes {
                    let code = if size > vendetta_media::video::MAX_VIDEO_BYTES {
                        "too_large"
                    } else {
                        "too_large_here"
                    };
                    return Ok(json!({
                        "id": args["id"],
                        "size": size,
                        "offset": args["offset"],
                        "data": "",
                        "refusal": code,
                    }));
                }
                if linked_kind == vendetta_media::video::Linked::File {
                    let mut cursor = std::io::Cursor::new(bytes.as_slice());
                    if vendetta_media::file::probe(Path::new(path), &mut cursor, size).is_err() {
                        return Ok(json!({
                            "id": args["id"],
                            "size": size,
                            "offset": args["offset"],
                            "data": "",
                            "refusal": vendetta_media::video::Refusal::UnsupportedFile.code(),
                        }));
                    }
                }
                let offset = args["offset"].as_u64().unwrap_or(0) as usize;
                ensure!(offset <= bytes.len());
                let end =
                    (offset + vendetta_protocol::rpc::people::MAX_STAGED_PIECE).min(bytes.len());
                Ok(json!({
                    "id": args["id"],
                    "size": size,
                    "offset": offset,
                    "data": STANDARD.encode(&bytes[offset..end]),
                    "stamp": format!("s:{size}"),
                }))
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
            "confirm_master_start" => {
                ensure!(!harness.fail_confirm_start, "Input is not ready");
                Ok(json!({"confirmed":true}))
            }
            "report_shown" => Ok(json!({})),
            "alerts" => Ok(json!({"alerts":harness.alerts})),
            "live" => Ok(json!({"activities": []})),
            "agent_notes" => Ok(json!({"notes":harness.notes})),
            "people" => Ok(json!({"me": {"name": "ana", "display_name": "Ana"}, "people": []})),
            "person_notes" => {
                let key = args["conversation_key"].as_str().unwrap();
                match harness.fail_person_notes {
                    Some(why) if key.contains(harness.fail_person_notes_of) => bail!("{why}"),
                    _ if key == "conversation-a" => Ok(json!({"notes":harness.person_notes})),
                    _ => Ok(json!({"notes":[]})),
                }
            }
            "prompts" => Ok(json!({"prompts":harness.prompts, "unanswered":harness.unanswered})),
            "secret_requests" => {
                ensure!(
                    !harness.secret_approvals_off,
                    "owner_only: this platform's secret approvals are off"
                );
                harness.secret_reads.push(args.clone());
                let only = |request: &&Value| {
                    args["request"].is_null() || request["id"] == args["request"]
                };
                let requests: Vec<_> = harness.secret_requests.iter().filter(only).collect();
                let silent = |id| {
                    json!({"id": id, "name": "studio", "why": "Did not answer",
                        "asked": !harness.secrets_unlinked})
                };
                let unanswered = harness.secrets_unanswered.iter().map(silent);
                Ok(json!({"requests": requests, "unanswered": unanswered.collect::<Vec<_>>()}))
            }
            "secret_decide" => {
                if let Some(why) = &harness.refuse_secret_decide {
                    anyhow::bail!("{why}");
                }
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
            "waiting_deletions" => Ok(json!({"deletions": harness.waiting_deletions})),
            "take_back_deletion" => {
                let sent = |one: &Value| one["state"] == "sent";
                let its = |one: &Value| one["conversation_key"] == args["agent"];
                if !harness.waiting_deletions.iter().any(its) {
                    let why = "No deletion of it waits any more";
                    return Ok(json!({"taken_back": false, "reason": why}));
                }
                harness
                    .waiting_deletions
                    .retain(|one| !its(one) || sent(one));
                let kept = harness.waiting_deletions.iter().any(its);
                Ok(match kept {
                    true => {
                        json!({"taken_back": false, "reason": "Its computer is deleting it now"})
                    }
                    false => json!({"taken_back": true}),
                })
            }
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
                let left = harness.fail_listing_after.take();
                ensure!(left != Some(0), "Control connection is closed");
                harness.fail_listing_after = left.map(|left| left - 1);
                if let Some(listing) = harness.listings.pop_front() {
                    if harness.listings.is_empty()
                        && let Some(stop) = &harness.stop_after_listings
                    {
                        stop.store(true, Ordering::Release);
                    }
                    return Ok(json!({"agents":listing}));
                }
                if harness.partial_listing {
                    return Ok(json!({"agents":[],"partial":true}));
                }
                Ok(json!({"agents":harness.agents}))
            }
            "idle_agent_status" => Ok(json!({
                "id":args["id"], "eligible":harness.idle_eligible,
                "reason":if harness.idle_eligible { "safely idle" } else { "unsupported or unsafe" },
                "activity_key":harness.idle_activity.as_deref().unwrap_or("baseline"),
            })),
            "list_history" => {
                if let Some(refused) = harness.history_refused_once_stopped
                    && !harness.lifecycle.is_empty()
                {
                    anyhow::bail!(refused);
                }
                if let Some(left) = &mut harness.history_answers {
                    ensure!(*left > 0, "History is busy");
                    *left -= 1;
                }
                let named = args["conversation_keys"].as_array().into_iter().flatten();
                let mut named = named
                    .chain([&args["conversation_key"]])
                    .filter_map(Value::as_str);
                if let Some(refusal) = &harness.history_refusal
                    && named.any(|key| vendetta_protocol::worker_identity(key).is_some())
                {
                    bail!("{refusal}");
                }
                // In a fleet a worker finds only the conversation asked for, by
                // the key it has here: its own plainly, another's wrapped.
                let mut entries = harness.history.clone();
                if harness.fleet_id.is_some()
                    && let Some(key) = args["conversation_key"].as_str()
                {
                    entries.retain(|entry| entry["conversation_key"] == key);
                }
                if let Some((history, tell)) = harness.after_history.take() {
                    harness.history = history;
                    tell();
                }
                let mut listing = json!({"entries":entries});
                if harness.history_incomplete {
                    listing["incomplete"] = json!(true);
                }
                if !harness.recorded.is_empty() {
                    let recorded = harness.recorded.iter();
                    listing["recorded"] = recorded
                        .map(|key| json!({"conversation_key": key}))
                        .collect();
                }
                if args["conversation_keys"].is_array() && !harness.deleted.is_empty() {
                    let deleted = harness.deleted.iter();
                    listing["deleted"] = deleted
                        .map(|key| json!({"conversation_key": key}))
                        .collect();
                }
                // A relay asked by a list says when a worker did not answer.
                if args["conversation_keys"].is_array()
                    && harness
                        .workers
                        .as_ref()
                        .and_then(|listed| listed["workers"].as_array())
                        .is_some_and(|workers| {
                            workers.iter().any(|worker| worker["state"] != "linked")
                        })
                {
                    listing["incomplete"] = json!(true);
                }
                Ok(listing)
            }
            "list_workers" => harness
                .workers
                .clone()
                .context("Unknown method list_workers: this is a worker"),
            "coordinator_status" => {
                ensure!(!harness.fail_fleet, "The worker is busy");
                Ok(json!({
                    "state": if harness.linked { "linked" } else { "unreachable" },
                    "worker_id": harness.fleet_id,
                    "app_url": harness.fleet_app.as_ref().map(|(url, _)| url),
                    "worker_name": harness.fleet_app.as_ref().map(|(_, name)| name),
                }))
            }
            "conversation_unsaved" if harness.unsaved_unknown => {
                anyhow::bail!("Unknown method conversation_unsaved")
            }
            "conversation_unsaved" => Ok(json!({
                "unsaved": args["conversation_key"]
                    .as_str()
                    .is_some_and(|key| harness.unsaved.contains(key)),
            })),
            "process_gone" => {
                // Another fleet worker's process is that worker's to judge.
                let key = args["process_key"].as_str().unwrap_or_default();
                let elsewhere = vendetta_protocol::worker_identity(key)
                    .is_some_and(|(worker, _)| harness.fleet_id.as_deref() != Some(worker));
                let mut gone = json!({
                    "gone": (harness.gone.0 || harness.gone_processes.iter().any(|gone| gone == key))
                        && !elsewhere,
                    "project_removed": harness.gone.1 && !elsewhere,
                });
                if let Some(ended) = harness.ended.get(key) {
                    gone["ended"] = json!(ended);
                }
                Ok(gone)
            }
            // Another worker's conversation, deleted there.
            "delete_agent" => {
                // The owner's of a chat whose computer lists none of it names no more.
                if harness.away {
                    let one = json!({"conversation_key": args["agent"], "asked_ms": 1,
                        "state": "waits", "computer": "beta"});
                    harness.waiting_deletions.push(one);
                    return Ok(json!({"agent": args["agent"], "deleted": false,
                        "deletion": {"asked_ms": 1, "state": "waits", "computer": "beta"}}));
                }
                assert_eq!(args["exited"], true, "one that runs again is left running");
                if let Some(reply) = harness.delete_agent_reply.clone() {
                    return reply.map_err(anyhow::Error::msg);
                }
                let its = |entry: &&Value| entry["conversation_key"] == args["agent"];
                if args["unless_kept"] == true
                    && harness
                        .history
                        .iter()
                        .find(its)
                        .is_some_and(|its| its["kept"] == true)
                {
                    return Ok(
                        json!({"agent": args["agent"], "deleted": false, "rejected": true,
                        "reason": "It is kept; stop keeping it first"}),
                    );
                }
                harness.lifecycle.push("conversation deleted");
                harness
                    .history
                    .retain(|entry| entry["conversation_key"] != args["agent"]);
                Ok(json!({"agent": args["agent"], "deleted": true}))
            }
            "plan_history_deletion" => {
                ensure!(!harness.refuse_history_plan, "Refuses a live agent");
                if harness.history_taken {
                    harness.history.clear();
                }
                let entry = harness
                    .history
                    .iter()
                    .find(|entry| entry["id"] == args["id"]);
                let entry = entry.context("Unknown history handle")?;
                Ok(json!({"plan": {"conversation_key": entry["conversation_key"]}}))
            }
            "delete_history" => {
                if let Some(path) = &harness.fail_history_deletion {
                    let state: State = on_disk(path)?;
                    assert!(state.topics[0].pending.is_none() && state.update.is_some());
                    harness.lifecycle.push("deletion failed");
                    anyhow::bail!("Deletion journal is full");
                }
                let key = args["plan"]["conversation_key"].clone();
                let its = |entry: &&Value| entry["conversation_key"] == key;
                let kept = harness
                    .history
                    .iter()
                    .find(its)
                    .is_some_and(|its| its["kept"] == true);
                ensure!(
                    args["unless_kept"] != true || !kept,
                    "owner_only: the owner keeps this conversation"
                );
                harness.lifecycle.push("conversation deleted");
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
                ensure!(
                    !harness.failing_reads.iter().any(|id| args["id"] == *id),
                    "Agent control operation failed; inspect the provider terminal"
                );
                let unread = harness.unread(&args);
                ensure!(
                    !unread || args["check_input"] == true,
                    "This terminal cannot be read"
                );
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
                    // A harness that takes messages natively needs no screen.
                    let screen = !harness.past_terminal
                        && !harness.agents.iter().any(|agent| {
                            agent["id"] == args["id"]
                                && matches!(agent["provider"].as_str(), Some("omp" | "opencode"))
                        });
                    let block = harness
                        .readiness_block
                        .clone()
                        .or_else(|| (screen && unread).then(|| "screen_unread".into()))
                        .or_else(|| {
                            (screen && harness.dialog.is_some()).then(|| "terminal_prompt".into())
                        });
                    snapshot["input_ready"] = json!(block.is_none());
                    snapshot["input_blocked_reason"] = json!(block);
                    if harness.closes_once_asked {
                        harness.dialog = None;
                    }
                }
                Ok(snapshot)
            }
            "read_agent_messages" if harness.fail_messages => {
                anyhow::bail!("Agent control operation failed; inspect the provider terminal")
            }
            "read_agent_messages" | "prepare_agent_messages" => {
                if (name == "prepare_agent_messages" || args["cursor"].is_null())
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
                result["unwritten"] = json!(harness.unwritten);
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
                    if let Some(inbox) = &harness.hears_todos {
                        inbox.push(vendetta_protocol::Event::Agents);
                    }
                }
                Ok(result)
            }
            "agent_info" => harness.info.clone().context("No agent info scripted"),
            "read_agent_dialog" if harness.fail_dialog_reads => bail!("bridge did not answer"),
            "read_agent_dialog" if harness.unread(&args) => {
                Ok(json!({"id":args["id"],"dialog":harness.unread_dialog.clone(),"unread":true}))
            }
            "read_agent_dialog" => Ok(json!({"id":args["id"],"dialog":harness.dialog.clone(),
                "call":harness.question_call.clone().filter(|_| harness.dialog.is_some()),
                "held":harness.dialog.is_none().then(|| harness.terminal_held.clone())})),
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
                harness.dialog = harness.next_dialog.take();
                let asks = harness.dialog.is_some();
                for agent in &mut harness.agents {
                    if agent["id"] == id && !asks {
                        agent["state"] = json!("running");
                    }
                }
                Ok(json!({"id":id,"answered":true}))
            }
            "read_agent_approval" => {
                Ok(json!({"id":args["id"],"approvals":harness.approvals.clone()}))
            }
            "answer_agent_approval" => {
                if let Some(refusal) = &harness.approval_refusal {
                    bail!("{refusal}");
                }
                if let Some(receipt) = &harness.approval_receipt {
                    return Ok(receipt.clone());
                }
                let id = args["id"].as_str().unwrap();
                let open = harness.approvals.len();
                harness
                    .approvals
                    .retain(|open| open["id"] != args["approval_id"]);
                if harness.approvals.len() == open {
                    return Ok(json!({"id":id,"answered":false,"rejected":true}));
                }
                if harness.approvals.is_empty() {
                    for agent in &mut harness.agents {
                        if agent["id"] == id {
                            agent["state"] = json!("running");
                        }
                    }
                }
                Ok(json!({"id":id,"answered":true,"allow":args["allow"]}))
            }
            "read_agent_question" if harness.question_refused.is_some() => {
                bail!("{}", harness.question_refused.unwrap())
            }
            "read_agent_question" => Ok(json!({
                "id":args["id"],"call":harness.question_call,"question":harness.questions.get(args["id"].as_str().unwrap()),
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
                if let Some(reason) = &harness.terminal_held {
                    return Ok(
                        json!({"id":args["id"],"submitted":false,"rejected":true,"reason":reason}),
                    );
                }
                if let Some(dialog) = harness.dialog_on_input.take() {
                    harness.dialog = Some(dialog);
                    // A Mod tells of it, reading `input`; another's state never knows.
                    if harness.agents[0]["provider"] == "claude" {
                        harness.agents[0]["state"] = json!("input");
                    }
                    return Ok(
                        json!({"id":args["id"],"submitted":false,"rejected":true,"reason":"terminal_prompt"}),
                    );
                }
                if let Some(agents) = harness.agents_on_input.take() {
                    harness.agents = agents;
                }
                if let Some(receipt) = &harness.input_receipt {
                    return Ok(receipt.clone());
                }
                if harness.reject_input {
                    return Ok(
                        json!({"id":args["id"],"submitted":false,"rejected":true,"reason":"unavailable"}),
                    );
                }
                if let Some(stop) = &harness.stop_after_input {
                    stop.store(true, Ordering::Release);
                }
                if let Some(path) = &harness.break_store_after_input {
                    fs::write(path, b"external repair in progress")?;
                }
                Ok(json!({"id":args["id"],"submitted":true,"completed":false}))
            }
            "hear_prompt" => {
                harness.heard.push(args["came"].clone());
                ensure!(!harness.fail_hearing, "Lost hearing receipt");
                let waits = matches!(args["came"].as_str(), Some("goes" | "away"));
                if !waits {
                    for prompt in &mut harness.prompts {
                        if prompt["prompt"] == args["prompt"] {
                            prompt["recordings"] = json!([]);
                        }
                    }
                }
                Ok(json!({"prompt": args["prompt"], "waits": waits}))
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
                if let Some(reason) = harness.send_now_refused
                    && args["held"].is_string()
                {
                    return Ok(
                        json!({"id":args["id"],"interrupt_sent":false,"rejected":true,"reason":reason}),
                    );
                }
                if let Some(reason) = harness.refuse_interrupt {
                    return Ok(
                        json!({"id":args["id"],"interrupt_sent":false,"rejected":true,"reason":reason}),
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
                if harness.close_stopping {
                    let mut closed = json!({"id":args["id"],"terminated":false,"stopping":true});
                    if let Some(why) = &harness.close_continues {
                        closed["continues"] = json!(why);
                    }
                    return Ok(closed);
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
                let mut closed = json!({"id":args["id"],"terminated":true});
                if let Some(why) = &harness.close_continues {
                    closed["continues"] = json!(why);
                }
                Ok(closed)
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
            return Err(vendetta_protocol_rt::Uncertain(format!(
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
pub(super) fn on_disk(path: &Path) -> Result<State> {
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
    router.uncarded_every = std::time::Duration::ZERO;
    router
}
