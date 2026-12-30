//! Retirement of uncertain operations without replay: offline and revision-bound
//! here, or by the router once a fence outlives its timeout. No transport or
//! Control is constructed here.
use super::*;
use sha2::{Digest, Sha256};

const MAX_RETIRED_OPERATIONS: usize = 64;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Disposition {
    WithoutReplay,
    /// The router retired the fence after its timeout.
    Expired,
    /// The turn an uncertain interrupt targeted ended, so it can do nothing more.
    TurnEnded,
    /// An unconfirmed prompt delivery, settled at once: its message says so,
    /// and the chat takes the next one.
    Unconfirmed,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RetiredOperation {
    pending: Pending,
    provider: String,
    conversation_key: String,
    process_key: String,
    destination: Option<Destination>,
    consumed_offset: Option<i64>,
    retired_at_ms: i64,
    disposition: Disposition,
}

impl RetiredOperation {
    /// Whether it is a creation of the chat.
    pub(super) fn creates(&self) -> bool {
        matches!(self.pending, Pending::Create)
    }
}

#[derive(Serialize)]
pub struct Inspection {
    pub(crate) checkpoint: String,
    pub(crate) revision: String,
    pub(crate) operations: Vec<Operation>,
}

#[derive(Serialize)]
pub(crate) struct Operation {
    pub(crate) operation: String,
    pub(crate) kind: &'static str,
    pub(crate) name: String,
    pub(crate) retire_supported: bool,
}

pub(super) fn revision(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}

fn create_shape(topic: &Topic) -> bool {
    topic.destination.is_none()
        && !topic.closed
        && !topic.deleted
        && !topic.closing
        && topic.rename.is_none()
        && topic.rename_after_ms.is_none()
        && topic.state.is_none()
        && topic.observed_ms.is_none()
        && topic.supported.is_none()
        && topic.progress.is_empty()
        && topic.retired_input.is_none()
        && topic.question_id.is_none()
        && !topic.question_pending
        && topic.question_menus.is_empty()
        && topic.running.is_none()
        && topic.card.is_none()
        && topic.control.is_none()
        && topic.latest_reply.is_none()
        && topic.final_reference.is_none()
}

pub(super) fn quarantined_create(topic: &Topic) -> bool {
    topic.superseded
        && topic.pending.is_none()
        && create_shape(topic)
        && topic.retired_operations.len() == 1
        && topic.retired_operations.first().is_some_and(|receipt| {
            matches!(receipt.pending, Pending::Create)
                && receipt.provider == topic.provider
                && receipt.conversation_key == topic.conversation_key
                && receipt.process_key == topic.process_key
                && receipt.destination.is_none()
        })
}

/// A conversation's receipts follow it to its new chat.
pub(super) fn follow_chat(topic: &mut Topic) {
    if topic.destination.is_some() {
        for receipt in &mut topic.retired_operations {
            receipt.destination.clone_from(&topic.destination);
        }
    }
}

pub(super) fn validate_receipt(state: &State, topic: &Topic) -> Result<()> {
    ensure!(
        topic.retired_operations.len() <= MAX_RETIRED_OPERATIONS,
        "Too many retired operation receipts"
    );
    // Receipts keep naming the chat a topic gave up, until it has another.
    let chatless = topic.destination.is_none()
        && (topic.deleted || matches!(topic.pending, Some(Pending::Create)));
    let here = |destination: &Option<Destination>| chatless || *destination == topic.destination;
    let mut previous_offset = None;
    for receipt in &topic.retired_operations {
        ensure!(
            crate::owner_chat(&state.platform)
                && vendetta_protocol::ProviderId::valid(&receipt.provider)
                && receipt.provider == topic.provider
                && bounded(&receipt.conversation_key, 8192)
                && bounded(&receipt.process_key, 8192)
                && receipt.retired_at_ms > 0
                && receipt.consumed_offset.is_none_or(|offset| {
                    offset >= 0 && state.offset.is_some_and(|current| current >= offset)
                }),
            "Invalid retired operation identity or watermark"
        );
        match &receipt.pending {
            Pending::Create => ensure!(
                quarantined_create(topic),
                "Invalid retired creation quarantine"
            ),
            Pending::Resume {
                sequence,
                previous_process,
            } => ensure!(
                *sequence >= 0
                    && previous_offset.is_none_or(|offset| *sequence >= offset)
                    && bounded(previous_process, 8192)
                    && *previous_process == receipt.process_key
                    && topic.session_known
                    && here(&receipt.destination)
                    && receipt
                        .consumed_offset
                        .is_some_and(|offset| offset > *sequence)
                    && receipt.destination.as_ref().is_some_and(valid_destination),
                "Invalid retired resume receipt"
            ),
            Pending::DeleteTopic { sequence } => ensure!(
                *sequence >= 0 && topic.deleted && here(&receipt.destination),
                "Invalid retired topic deletion receipt"
            ),
            Pending::Input { sequence }
            | Pending::Interrupt { sequence }
            | Pending::Terminate { sequence, .. }
            | Pending::ConversationReset { sequence, .. } => ensure!(
                *sequence >= 0 && here(&receipt.destination),
                "Invalid retired operation receipt"
            ),
            Pending::Close | Pending::Reopen | Pending::Notice | Pending::Blocked => ensure!(
                here(&receipt.destination),
                "Invalid retired operation receipt"
            ),
            Pending::Reply { .. } => bail!("Unsupported retired operation receipt"),
        }
        previous_offset = receipt.consumed_offset;
    }
    Ok(())
}

pub(super) fn supported(state: &State, topic: &Topic) -> bool {
    if topic.retired_operations.len() >= MAX_RETIRED_OPERATIONS || topic.deleted || topic.superseded
    {
        // Capacity is explicit: never evict or overwrite earlier audit evidence.
        return false;
    }
    match &topic.pending {
        Some(Pending::Create) => topic.retired_operations.is_empty() && create_shape(topic),
        Some(Pending::Resume {
            sequence,
            previous_process,
        }) => {
            topic.session_known
                && topic.destination.is_some()
                && (!topic.closing || topic.closed)
                && *sequence >= 0
                && *previous_process == topic.process_key
                && state.offset.is_some_and(|offset| offset > *sequence)
                && topic.retired_operations.last().is_none_or(|receipt| {
                    receipt
                        .consumed_offset
                        .is_some_and(|offset| *sequence >= offset)
                })
                && state.update.as_ref().is_none_or(|claim| {
                    claim.sequence != *sequence
                        && topic.destination.as_ref() != Some(&claim.destination)
                })
                && !state.albums.iter().any(|album| {
                    album.collecting && topic.destination.as_ref() == Some(&album.destination)
                })
        }
        // Replies expire through their own durable delivery timeout.
        Some(Pending::Reply { .. }) | None => false,
        Some(
            Pending::Input { sequence }
            | Pending::Interrupt { sequence }
            | Pending::Terminate { sequence, .. }
            | Pending::DeleteTopic { sequence }
            | Pending::ConversationReset { sequence, .. },
        ) => *sequence >= 0 && unclaimed(state, topic),
        Some(Pending::Close | Pending::Reopen | Pending::Notice | Pending::Blocked) => {
            unclaimed(state, topic)
        }
    }
}

/// No owner update for this topic is being handled right now.
fn unclaimed(state: &State, topic: &Topic) -> bool {
    state
        .update
        .as_ref()
        .is_none_or(|claim| topic.destination.as_ref() != Some(&claim.destination))
}

pub(super) fn kind(pending: &Pending) -> &'static str {
    match pending {
        Pending::Create => "create",
        Pending::Resume { .. } => "resume",
        Pending::Reply { .. } => "reply",
        Pending::Input { .. } => "input",
        Pending::ConversationReset { .. } => "conversation_reset",
        Pending::Interrupt { .. } => "interrupt",
        Pending::Terminate { .. } => "terminate",
        Pending::DeleteTopic { .. } => "delete_topic",
        Pending::Close => "close",
        Pending::Reopen => "reopen",
        Pending::Notice => "notice",
        Pending::Blocked => "blocked",
    }
}

fn operation(checkpoint: &str, revision: &str, topic: &Topic) -> Result<String> {
    // JSON tuple encoding is unambiguous; the full revision also binds every
    // surrounding claim, destination, cursor and previously retired receipt.
    Ok(self::revision(&serde_json::to_vec(&(
        "vendetta-retirement-v1",
        checkpoint,
        revision,
        &topic.conversation_key,
        &topic.process_key,
        &topic.destination,
        &topic.pending,
    ))?))
}

fn inspection(checkpoint: &str, revision: String, state: &State) -> Result<Inspection> {
    let operations = state
        .topics
        .iter()
        .filter_map(|topic| {
            topic.pending.as_ref().map(|pending| {
                Ok(Operation {
                    operation: operation(checkpoint, &revision, topic)?,
                    kind: kind(pending),
                    name: topic.name.clone(),
                    retire_supported: supported(state, topic),
                })
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Inspection {
        checkpoint: checkpoint.into(),
        revision,
        operations,
    })
}

fn load(directory: &Path, checkpoint: &str) -> Result<(StateFile, State, String)> {
    ensure!(
        directory.is_absolute()
            && !checkpoint.contains(['/', '\\'])
            && checkpoint.starts_with("messaging-telegram-")
            && checkpoint.ends_with(".json"),
        "Invalid recovery checkpoint path"
    );
    // Recovery never creates a directory or a missing checkpoint.
    private_directory(directory)?;
    fs::symlink_metadata(directory.join(checkpoint))
        .context("Recovery checkpoint does not exist")?;
    let mut revision = String::new();
    let (store, state) =
        StateFile::open_with_revision(directory.join(checkpoint), Some(&mut revision))?;
    let state = state.context("Recovery checkpoint does not exist")?;
    ensure!(
        checkpoint == format!("messaging-telegram-{}-{}.json", state.account, state.owner),
        "Recovery checkpoint filename does not match its scope"
    );
    state.validate_scope("telegram", &state.account, &state.owner, false, false, None)?;
    Ok((store, state, revision))
}

pub fn inspect(directory: &Path) -> Result<Vec<Inspection>> {
    ensure!(
        directory.is_absolute(),
        "Recovery directory must be absolute"
    );
    match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    private_directory(directory)?;
    let mut checkpoints = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(name) = name.to_str()
            && name.starts_with("messaging-telegram-")
            && name.ends_with(".json")
        {
            checkpoints.push(name.to_owned());
        }
    }
    checkpoints.sort();
    checkpoints
        .into_iter()
        .map(|checkpoint| {
            let (_, state, revision) = load(directory, &checkpoint)?;
            inspection(&checkpoint, revision, &state)
        })
        .collect()
}

pub fn retire(
    directory: &Path,
    checkpoint: &str,
    revision: &str,
    operation: &str,
) -> Result<Inspection> {
    let (mut store, mut state, current_revision) = load(directory, checkpoint)?;
    ensure!(revision == current_revision, "Recovery revision is stale");
    let current = inspection(checkpoint, current_revision, &state)?;
    let selected = current
        .operations
        .iter()
        .find(|item| item.operation == operation)
        .context("Recovery operation is missing or mismatched")?;
    ensure!(
        selected.retire_supported,
        "Recovery operation cannot be retired"
    );
    let index = state
        .topics
        .iter()
        .position(|topic| {
            topic.pending.is_some()
                && self::operation(checkpoint, revision, topic).is_ok_and(|key| key == operation)
        })
        .context("Recovery operation is missing")?;
    retire_fence(&mut state, index, Disposition::WithoutReplay)?;
    // The save writes the state file whole, as its next generation.
    state.generation += 1;
    state.validate_scope("telegram", &state.account, &state.owner, false, false, None)?;
    // Complete fallible presentation before the only persistent mutation.
    let result = inspection(
        checkpoint,
        self::revision(&serde_json::to_vec(&state)?),
        &state,
    )?;
    store.save(&mut state, true)?;
    Ok(result)
}

/// Settle one supported fence without replay and keep its audit receipt. An
/// uncertain topic deletion is treated as done: never retried or recreated.
pub(super) fn retire_fence(
    state: &mut State,
    index: usize,
    disposition: Disposition,
) -> Result<()> {
    ensure!(
        supported(state, &state.topics[index]),
        "Recovery operation cannot be retired"
    );
    settle(state, index, disposition)
}

/// Settle an unconfirmed prompt delivery at once, without replay, even while
/// an update for its chat is being handled: it never blocks the next one.
/// At capacity, the oldest prompt receipt makes room.
pub(super) fn release_input(state: &mut State, index: usize) -> Result<()> {
    let owner_chat = crate::owner_chat(&state.platform);
    let topic = &mut state.topics[index];
    ensure!(
        matches!(topic.pending, Some(Pending::Input { .. })),
        "No unconfirmed prompt delivery to release"
    );
    // Only owner chats keep retired receipts.
    if !owner_chat {
        topic.pending = None;
        return Ok(());
    }
    if topic.retired_operations.len() >= MAX_RETIRED_OPERATIONS {
        let oldest = topic
            .retired_operations
            .iter()
            .position(|receipt| matches!(receipt.pending, Pending::Input { .. }))
            .context("Retired operation receipts are full")?;
        topic.retired_operations.remove(oldest);
    }
    settle(state, index, Disposition::Unconfirmed)
}

fn settle(state: &mut State, index: usize, disposition: Disposition) -> Result<()> {
    let offset = state.offset;
    let topic = &mut state.topics[index];
    let pending = topic.pending.take().context("Recovery fence is missing")?;
    match pending {
        Pending::Create => topic.superseded = true,
        Pending::DeleteTopic { .. } => {
            topic.deleted = true;
            topic.closed = true;
            topic.closing = false;
            topic.forget_delivery();
            topic.progress.clear();
            topic.running = None;
            topic.question_id = None;
            topic.question_pending = false;
            topic.question_menus.clear();
        }
        _ => {}
    }
    topic.retired_operations.push(RetiredOperation {
        pending,
        provider: topic.provider.clone(),
        conversation_key: topic.conversation_key.clone(),
        process_key: topic.process_key.clone(),
        destination: topic.destination.clone(),
        consumed_offset: offset,
        retired_at_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .try_into()
            .context("Recovery timestamp overflow")?,
        disposition,
    });
    Ok(())
}
