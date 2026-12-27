//! Background action worker for resuming agents, downloading prompt media, and sending prompts.

use super::{
    ActionJob, ActionOutcome, RPC_TIMEOUT, WorkerClient,
    delivery::{listed_before, prompt_before, sent_hash},
    worker_request,
};
use crate::{config::GroupBinding, state::Listed, telegram_io::InboundMedia};
use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_media::{
    Image, MAX_DOCUMENT_BYTES, MAX_IMAGE_BYTES, photo_cache::Cache as PhotoCache,
};
use vendetta_protocol::{
    AgentInfo, ResumedReadiness, State, resumed_agent_readiness,
    rpc::{
        agents::{ListAgents, ListHistory},
        conversation::ReadAgentMessages,
        launch::ResumeAgent,
        plugins::PluginPrompt,
    },
};
use vendetta_protocol_rt::{terminating, uncertain};
use vendetta_telegram_bot::api::{BotClient, MAX_VOICE_DOWNLOAD};

const MAX_COMBINED_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_COMBINED_DOCUMENT_BYTES: usize = 40 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct ActionTimings {
    pub(super) typing_interval: Duration,
    pub(super) resume_wait: Duration,
    pub(super) resume_poll: Duration,
}

/// Settles a stop against a prompt about to go: once closed, none is sent.
pub(super) struct SendGate {
    state: AtomicU8,
    stop: Arc<AtomicBool>,
}

const OPEN: u8 = 0;
const SENDING: u8 = 1;
const CLOSED: u8 = 2;

impl SendGate {
    pub(super) fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            state: AtomicU8::new(OPEN),
            stop,
        }
    }

    /// Whether the plugin was asked to stop, so nothing new is begun.
    pub(super) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || terminating()
    }

    /// Whether a prompt may go now.
    fn begin(&self) -> bool {
        self.state
            .compare_exchange(OPEN, SENDING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// The prompt's outcome is told, or it did not go and is tried again later.
    fn end(&self) {
        let _ = self
            .state
            .compare_exchange(SENDING, OPEN, Ordering::AcqRel, Ordering::Acquire);
    }

    /// Lets no further prompt go. Whether one is being sent, its outcome still to come.
    pub(super) fn close(&self) -> bool {
        self.state.swap(CLOSED, Ordering::AcqRel) == SENDING
    }
}

struct ActionContext<'a> {
    actions: &'a dyn WorkerClient,
    bot: &'a BotClient,
    timings: ActionTimings,
    gate: &'a SendGate,
}

#[derive(Clone, Copy)]
struct ChatTarget {
    chat_id: i64,
    thread_id: Option<i64>,
}

struct DeliverPromptInput<'a> {
    target: ChatTarget,
    message_id: i64,
    binding: &'a GroupBinding,
    prompt_text: &'a str,
    media: &'a InboundMedia,
    target_key: &'a str,
    needs_resume: bool,
    already_baselined: bool,
}

pub(super) fn actions_worker<A: WorkerClient>(
    actions: A,
    bot: BotClient,
    mut media_cache: PhotoCache,
    rx: mpsc::Receiver<ActionJob>,
    tx: mpsc::Sender<ActionOutcome>,
    timings: ActionTimings,
    gate: &SendGate,
) {
    let ctx = ActionContext {
        actions: &actions,
        bot: &bot,
        timings,
        gate,
    };
    while let Ok(job) = rx.recv() {
        if gate.stopping() {
            break;
        }
        match job {
            ActionJob::DeliverPrompt {
                chat_id,
                thread_id,
                message_id,
                binding,
                prompt_text,
                media,
                target_key,
                needs_resume,
                already_baselined,
            } => {
                let outcome = execute_deliver_prompt(
                    &ctx,
                    &mut media_cache,
                    DeliverPromptInput {
                        target: ChatTarget { chat_id, thread_id },
                        message_id,
                        binding: &binding,
                        prompt_text: &prompt_text,
                        media: &media,
                        target_key: &target_key,
                        needs_resume,
                        already_baselined,
                    },
                );
                if matches!(outcome, ActionOutcome::Failed { offered: false, .. })
                    && gate.stopping()
                {
                    // Not a failure to report: the stop asks for the message again.
                    break;
                }
                let told = tx.send(outcome);
                gate.end();
                if told.is_err() {
                    break;
                }
            }
        }
    }
}

enum WaitError {
    Rejected(String),
    Failed(String),
}

fn wait_for_resumed_ready(
    ctx: &ActionContext<'_>,
    target: ChatTarget,
    target_key: &str,
    deadline: Instant,
    last_typing_at: &mut Instant,
) -> std::result::Result<AgentInfo, WaitError> {
    let ActionContext {
        actions,
        bot,
        timings,
        gate,
    } = *ctx;
    let ChatTarget { chat_id, thread_id } = target;
    let ActionTimings {
        typing_interval,
        resume_poll,
        ..
    } = timings;
    loop {
        if gate.stopping() {
            return Err(WaitError::Failed("Plugin is stopping".into()));
        }
        if last_typing_at.elapsed() >= typing_interval {
            let _ = bot.send_chat_action(chat_id, thread_id, "typing");
            *last_typing_at = Instant::now();
        }
        let list = worker_request(actions, &ListAgents {}, RPC_TIMEOUT)
            .map_err(|err| WaitError::Failed(format!("{err:#}")))?;
        if let Some(found) = list
            .agents
            .into_iter()
            .find(|a| a.conversation_key == target_key)
        {
            if found.state == State::Approval {
                return Err(WaitError::Rejected("approval".into()));
            }
            if found.question_pending {
                return Err(WaitError::Rejected("question_pending".into()));
            }
            if found.state == State::Running {
                return Err(WaitError::Rejected("working".into()));
            }
            let checked = actions
                .call_timeout(
                    "read_agent",
                    json!({"id": found.id, "lines": 1, "check_input": true}),
                    RPC_TIMEOUT,
                )
                .map_err(|err| WaitError::Failed(format!("{err:#}")))?;
            match resumed_agent_readiness(
                found.state,
                found.question_pending,
                false,
                &checked,
                &found.id,
            )
            .map_err(|err| WaitError::Failed(format!("{err:#}")))?
            {
                ResumedReadiness::Ready => return Ok(found),
                ResumedReadiness::Blocked(reason) => return Err(WaitError::Rejected(reason)),
                ResumedReadiness::Pending => {}
            }
        }
        if Instant::now() >= deadline {
            return Err(WaitError::Rejected("unknown_state".into()));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        thread::sleep(resume_poll.min(remaining));
    }
}

fn execute_deliver_prompt(
    ctx: &ActionContext<'_>,
    media_cache: &mut PhotoCache,
    input: DeliverPromptInput<'_>,
) -> ActionOutcome {
    let ActionContext {
        actions,
        bot,
        timings,
        gate,
    } = *ctx;
    let ActionTimings {
        resume_wait,
        resume_poll,
        ..
    } = timings;
    let DeliverPromptInput {
        target,
        message_id,
        binding,
        prompt_text,
        media,
        target_key,
        needs_resume,
        already_baselined,
    } = input;
    let ChatTarget { chat_id, thread_id } = target;
    let fail = |error: String| ActionOutcome::Failed {
        chat_id,
        message_id,
        conversation_key: target_key.to_owned(),
        error,
        offered: false,
    };
    let reject = |reason: String| ActionOutcome::Rejected {
        chat_id,
        message_id,
        conversation_key: target_key.to_owned(),
        reason,
    };

    let mut last_typing_at = Instant::now();
    let (mut live_agent, resume_deadline) = if needs_resume {
        let hist = match worker_request(
            actions,
            &ListHistory {
                limit: None,
                conversation_key: Some(target_key.to_owned()),
                conversation_keys: Vec::new(),
            },
            RPC_TIMEOUT,
        ) {
            Ok(list) => list,
            Err(err) => return fail(format!("{err:#}")),
        };
        let Some(entry) = hist
            .entries
            .into_iter()
            .find(|e| e.conversation_key == target_key)
        else {
            return fail("Conversation is no longer available to resume".into());
        };
        let _ = bot.send_chat_action(chat_id, thread_id, "typing");
        last_typing_at = Instant::now();
        if let Err(err) = worker_request(
            actions,
            &ResumeAgent {
                id: entry.id,
                for_agent: false,
            },
            RPC_TIMEOUT,
        ) {
            return fail(format!("Could not resume agent: {err:#}"));
        }
        let deadline = Instant::now() + resume_wait;
        match wait_for_resumed_ready(ctx, target, target_key, deadline, &mut last_typing_at) {
            Ok(found) => (found, Some(deadline)),
            Err(WaitError::Rejected(reason)) => return reject(reason),
            Err(WaitError::Failed(error)) => return fail(error),
        }
    } else {
        let list = match worker_request(actions, &ListAgents {}, RPC_TIMEOUT) {
            Ok(list) => list,
            Err(err) => return fail(format!("{err:#}")),
        };
        let Some(found) = list
            .agents
            .into_iter()
            .find(|a| a.conversation_key == target_key)
        else {
            return fail("Bound agent is no longer live".into());
        };
        (found, None)
    };

    let baseline_cursor = if !already_baselined {
        match worker_request(
            actions,
            &ReadAgentMessages {
                id: live_agent.id.clone(),
                cursor: None,
                since_start: false,
                load_images: false,
            },
            RPC_TIMEOUT,
        ) {
            Ok(resp) if resp.supported => Some(resp.cursor),
            Ok(_) => None,
            Err(err) => return fail(format!("{err:#}")),
        }
    } else {
        None
    };

    let final_prompt = match prepare_prompt_with_media(bot, media_cache, prompt_text, media) {
        Ok(prompt) => prompt,
        Err(err) => return fail(format!("Failed to download media: {err:#}")),
    };

    // The listing first: a prompt sent between the two reads is then counted as a copy before
    // the group's, and the group's replies are dropped rather than another's posted.
    let listed_before = listed_before(actions, target_key);
    let prompt_before = prompt_before(actions, &live_agent.id);

    // Never retry an uncertain plugin_prompt! Only a clean preflight
    // `unknown_state` right after a resume is retryable within the deadline.
    loop {
        if !gate.begin() {
            return fail("Plugin is stopping".into());
        }
        match worker_request(
            actions,
            &PluginPrompt {
                id: live_agent.id.clone(),
                text: final_prompt.clone(),
                label: binding.label.clone(),
                require_idle: true,
            },
            RPC_TIMEOUT,
        ) {
            Ok(receipt) if receipt.submitted => {
                let prompt_hash = sent_hash(
                    actions,
                    target_key,
                    receipt.prompt.as_deref(),
                    &final_prompt,
                );
                return ActionOutcome::Submitted {
                    chat_id,
                    thread_id,
                    message_id,
                    conversation_key: target_key.to_owned(),
                    baseline_cursor,
                    prompt_hash: Some(prompt_hash),
                    prompt_before,
                    listed: Listed {
                        id: receipt.prompt.clone(),
                        before: listed_before.clone(),
                    },
                };
            }
            Ok(receipt) => {
                let is_unknown_state = receipt.reason.as_deref() == Some("unknown_state")
                    || receipt.message.as_deref() == Some("unknown_state");
                let reason = receipt
                    .message
                    .or(receipt.reason)
                    .unwrap_or_else(|| "rejected".into());
                if needs_resume
                    && is_unknown_state
                    && let Some(deadline) = resume_deadline
                    && Instant::now() < deadline
                {
                    gate.end();
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if !remaining.is_zero() {
                        thread::sleep(resume_poll.min(remaining));
                    }
                    match wait_for_resumed_ready(
                        ctx,
                        target,
                        target_key,
                        deadline,
                        &mut last_typing_at,
                    ) {
                        Ok(refreshed) => {
                            live_agent = refreshed;
                            continue;
                        }
                        Err(WaitError::Rejected(r)) => return reject(r),
                        Err(WaitError::Failed(error)) => return fail(error),
                    }
                }
                return reject(reason);
            }
            Err(err) if uncertain(&err) => {
                return ActionOutcome::Uncertain {
                    chat_id,
                    message_id,
                    conversation_key: target_key.to_owned(),
                };
            }
            Err(err) => {
                return ActionOutcome::Failed {
                    chat_id,
                    message_id,
                    conversation_key: target_key.to_owned(),
                    error: format!("{err:#}"),
                    offered: true,
                };
            }
        }
    }
}

pub(super) fn prepare_prompt_with_media(
    bot: &BotClient,
    media_cache: &mut PhotoCache,
    base_text: &str,
    media: &InboundMedia,
) -> Result<String> {
    if media.is_empty() {
        return Ok(base_text.to_owned());
    }
    ensure!(
        media.photos.len() <= 10,
        "At most 10 photos are allowed per prompt"
    );
    ensure!(
        media.documents.len() <= 10,
        "At most 10 documents are allowed per prompt"
    );

    let mut doc_entries = Vec::new();
    let mut doc_bytes = 0usize;
    for doc in &media.documents {
        if let Some(size) = doc.document.size {
            ensure!(
                size <= MAX_DOCUMENT_BYTES as u64,
                "Document exceeds the 20 MiB limit"
            );
        }
        let bytes = bot.download_file(
            &doc.document.id,
            &doc.document.unique_id,
            doc.document.size,
            MAX_DOCUMENT_BYTES,
            true,
        )?;
        doc_bytes = doc_bytes.saturating_add(bytes.len());
        ensure!(
            doc_bytes <= MAX_COMBINED_DOCUMENT_BYTES,
            "Documents exceed the combined 40 MiB limit"
        );
        let path = media_cache.put_document(&bytes, doc.document.file_name.as_deref())?;
        doc_entries.push(vendetta_media::document_entry(
            &doc.label,
            doc.document.file_name.as_deref(),
            doc.document.mime_type.as_deref(),
            doc.caption.as_deref(),
            &path,
        )?);
    }

    for voice in &media.voices {
        let bytes = bot.download_file(
            &voice.id,
            &voice.unique_id,
            voice.size,
            MAX_VOICE_DOWNLOAD,
            false,
        )?;
        let path = media_cache.put_document(&bytes, Some("voice.ogg"))?;
        doc_entries.push(vendetta_media::document_entry(
            "Voice note",
            Some("voice.ogg"),
            Some("audio/ogg"),
            None,
            &path,
        )?);
    }

    let mut prompt = if doc_entries.is_empty() {
        base_text.to_owned()
    } else {
        vendetta_media::with_documents(&doc_entries, base_text)
    };

    let mut img_bytes = 0usize;
    for photo in &media.photos {
        if let Some(size) = photo.size {
            ensure!(
                size <= MAX_IMAGE_BYTES as u64,
                "Photo exceeds the 8 MiB limit"
            );
        }
        let bytes = bot.download_file(
            &photo.id,
            &photo.unique_id,
            photo.size,
            MAX_IMAGE_BYTES,
            true,
        )?;
        let image = Image::from_bytes(bytes)?;
        img_bytes = img_bytes.saturating_add(image.bytes().len());
        ensure!(
            img_bytes <= MAX_COMBINED_IMAGE_BYTES,
            "Photos exceed the combined 16 MiB limit"
        );
        let path = media_cache.put(&image)?;
        prompt = vendetta_protocol::with_photo_file(&prompt, &path);
    }

    Ok(prompt)
}
