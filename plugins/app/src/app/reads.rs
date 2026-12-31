//! Read markers, unread counts, and the pushes new messages send.
use super::*;

impl State {
    /// Marks each chat read up to its message, saving once: a project's or a
    /// team's Mark as read. Each chat that moved gets its own `read` event.
    pub(crate) fn mark_reads(&mut self, reads: &[(Option<String>, u64)]) -> Result<()> {
        let mut moved = Vec::new();
        for (topic, upto) in reads {
            let (topic, upto) = (topic.as_deref(), *upto);
            let changed = match topic {
                None if upto > self.persisted.root_read => {
                    self.persisted.root_read = upto;
                    true
                }
                Some(id) => match self.persisted.topics.get_mut(id) {
                    Some(meta) if !meta.deleted && upto > meta.read => {
                        meta.read = upto;
                        meta.unread.retain(|id| *id > upto);
                        true
                    }
                    _ => false,
                },
                None => false,
            };
            if changed {
                moved.push((topic, upto));
            }
        }
        if moved.is_empty() {
            return Ok(());
        }
        self.save()?;
        let mut cleared = Vec::new();
        for (topic, upto) in moved {
            if let Some(topic) = topic {
                self.place_all_read(topic);
            }
            self.emit_read(topic, upto);
            cleared.push(crate::apns::Cleared {
                topic: topic.map(str::to_owned),
                upto: Some(upto.to_string()),
                message: None,
            });
        }
        // Read anywhere: every device drops those notices and its badge follows.
        self.clear_notices(cleared);
        Ok(())
    }

    /// Unread across the chats that notify, for the app icon badge, by the
    /// apps' own rule (the kit's `unread`, over `ChatState.totalUnread`): an
    /// agent's messages past the chat's read marker, in
    /// agent chats that are not muted. The root chat is not one: the apps show
    /// no unread for it. Counted from each chat's saved `unread`, so a restart,
    /// which leaves earlier messages to the message log alone, changes nothing.
    pub(crate) fn unread(&self) -> usize {
        self.persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted && !self.muted.contains(&topic.id))
            .filter(|topic| !self.hidden(&topic.id))
            .map(|topic| topic.unread.iter().filter(|id| **id > topic.read).count())
            .sum()
    }

    /// Keeps a chat's saved `unread` as its message now counts, saving when
    /// it changes: added as it lands or an edit makes it count, gone if an edit
    /// makes it not, never one at or before the read marker.
    pub(super) fn track_unread(&mut self, message: &wire::Message) {
        let (Some(topic), Ok(id)) = (message.topic.as_deref(), message.id.parse::<u64>()) else {
            return;
        };
        let Some(meta) = self.persisted.topics.get_mut(topic) else {
            return;
        };
        let counts = counts_unread(message) && id > meta.read;
        let changed = match (meta.unread.binary_search(&id), counts) {
            (Err(at), true) => {
                meta.unread.insert(at, id);
                if meta.unread.len() > MAX_TOPIC_MESSAGES {
                    meta.unread.remove(0);
                }
                true
            }
            (Ok(at), false) => {
                meta.unread.remove(at);
                true
            }
            _ => false,
        };
        if changed && let Err(error) = self.save() {
            eprintln!("app: an unread message was not saved: {error:#}");
        }
    }

    /// This endpoint's read marker of each chat the fleet names alike, by its
    /// `fleet_key`: what a linked worker's app passes on to the coordinator's.
    /// A deleted chat's is its last message, so the coordinator's, which keeps
    /// it, counts none of what this one let go.
    /// None while this worker's id is unknown, since its own chats' keys name it.
    pub(crate) fn fleet_reads(&self) -> Option<vendetta_protocol_rt::app_reads::Reads> {
        self.worker_id.as_ref()?;
        Some(
            self.persisted
                .topics
                .values()
                .filter_map(|meta| {
                    // A chat deleted here was let go: read up to its last message.
                    let marker = match meta.unread.last() {
                        Some(newest) if meta.deleted => meta.read.max(*newest),
                        _ => meta.read,
                    };
                    (marker > 0).then_some((self.topic_fleet_key(&meta.id)?, marker))
                })
                .collect(),
        )
    }

    /// Takes the fleet's read markers, on the coordinator's own app: each chat
    /// a key names reads up to that moment and what reached it within
    /// [`RELAY_LAG_MS`] after, never past what landed here. One save and one
    /// clear for all.
    pub(crate) fn take_fleet_reads(
        &mut self,
        reads: &vendetta_protocol_rt::app_reads::Reads,
    ) -> Result<()> {
        // Never past the newest ID minted here: every later message's is higher.
        let newest = self.persisted.last_id;
        let marks: Vec<(Option<String>, u64)> = self
            .persisted
            .topics
            .values()
            .filter(|meta| !meta.deleted)
            .filter_map(|meta| {
                let marker = reads.get(&self.topic_fleet_key(&meta.id)?)?;
                let upto = marker.saturating_add(RELAY_LAG_MS * 1000).min(newest);
                // Only a chat it reads something in: devices hear of nothing else.
                let covers = meta.unread.iter().any(|id| *id > meta.read && *id <= upto);
                covers.then(|| (Some(meta.id.clone()), upto))
            })
            .collect();
        self.mark_reads(&marks)
    }

    /// The file beside the chats' named `name`.
    pub(crate) fn beside(&self, name: &str) -> std::path::PathBuf {
        self.directory.join(name)
    }

    /// Tells every device that these notices are done: each removes them,
    /// and the badge shows what is unread now.
    pub(crate) fn clear_notices(&self, clear: Vec<crate::apns::Cleared>) {
        if clear.is_empty() || self.push.is_empty() {
            return;
        }
        let notice = crate::apns::Notice::clearing(clear, self.unread(), self.worker_id.clone());
        for push in &self.push {
            let _ = push.try_send(notice.clone());
        }
    }
}

/// How long after a worker's copy of a message the coordinator's may land: a
/// read passed on covers what reached the coordinator that soon after.
pub(crate) const RELAY_LAG_MS: u64 = 2_000;

/// Whether a message counts as unread once past its chat's read marker, as
/// the apps count it: an agent's, not a history copy, a worker's note, a
/// Progress card or update, a turn's running Progress copy, or its in-between
/// responses, nor one emptied to hide it. A timer is news as it starts, as the
/// apps show it.
pub(super) fn counts_unread(message: &wire::Message) -> bool {
    message.from == Sender::Agent
        && !message.history
        && !message.quiet
        && !is_progress(message)
        && message.format != TextFormat::Progress
        && message.responses.is_empty()
        && !(message.text.trim().is_empty()
            && vendetta_kit::models::Message::from_wire(message.clone()).is_blank())
}

/// A Progress card or update: it notifies no one and counts as read.
pub(super) fn is_progress(message: &wire::Message) -> bool {
    matches!(
        message.format,
        TextFormat::ProgressCard | TextFormat::ProgressUpdate
    )
}

/// Whether a message may push: never a turn's in-between work, its running
/// copy or the responses it carries, only what ends or stops a turn and what an
/// agent sends on purpose; an alert always; a worker's note and a look at the
/// terminal never.
pub(super) fn pushes(message: &wire::Message) -> bool {
    !message.quiet
        && !vendetta_kit::models::is_terminal_look(message)
        && (message.alert.is_some()
            || !(message.format == TextFormat::Progress
                || !message.responses.is_empty()
                || is_progress(message)))
}

/// Whether a message is an agent's final reply, as the kit's `Message::is_final`
/// reads it: Markdown, not a worker's note (`note`) or an approval's alert
/// (`alerting`), and carrying no responses, question, approval, secret or alert.
pub(super) fn is_final_reply(message: &wire::Message, note: bool, alerting: bool) -> bool {
    !note
        && !alerting
        && message.from == Sender::Agent
        && message.format == TextFormat::Markdown
        && message.responses.is_empty()
        && message.question.is_none()
        && message.approval.is_none()
        && message.secret.is_none()
        && message.alert.is_none()
}

/// The log line for a reply a quiet turn keeps from pushing, when a push
/// device waits and the message would otherwise push.
pub(super) fn quiet_turn_skip(state: &State, message: &wire::Message) -> Option<String> {
    if state.push.is_empty() || !pushes(message) {
        return None;
    }
    let chat = message.topic.as_deref().unwrap_or("root");
    Some(format!("App push skipped for topic {chat}: quiet turn"))
}

/// Queue a push notification for an agent message when no device is looking.
pub(super) fn notify(state: &mut State, message: &wire::Message) {
    notify_as(state, message, false, false);
}

/// [`notify`], `alerting` for an approval, which sounds even in a muted chat,
/// and `flagged` for a reply its agent flagged for the owner, which rings.
pub(super) fn notify_as(state: &mut State, message: &wire::Message, alerting: bool, flagged: bool) {
    if state.push.is_empty() {
        return;
    }
    let chat = message.topic.as_deref().unwrap_or("root");
    if state.hidden(chat) {
        return;
    }
    if !pushes(message) {
        if message.quiet
            && message.format != TextFormat::Progress
            && message.responses.is_empty()
            && !is_progress(message)
        {
            eprintln!("App push skipped for topic {chat}: message is quiet");
        }
        return;
    }
    let topic = message.topic.clone();
    // A muted chat notifies no one, but for its agent's alerts and approvals.
    let muted = topic.as_ref().is_some_and(|id| state.muted.contains(id));
    if muted && message.alert.is_none() && !alerting {
        eprintln!("App push skipped for topic {chat}: chat is muted");
        return;
    }
    state.prune_foreground(std::time::Instant::now());
    // An alert reaches every device not in the foreground, where the app
    // plays it as it arrives; anything else waits while any device looks.
    let mut except: Vec<String> = if message.alert.is_some() {
        state
            .foreground
            .keys()
            .filter_map(|connection| state.devices.get(connection).cloned())
            .collect()
    } else if state
        .foreground
        .values()
        .any(|claim| claim.topic.is_none() || claim.topic == topic)
    {
        eprintln!("App push skipped for topic {chat}: a device is in the foreground");
        return;
    } else {
        Vec::new()
    };
    // A device in command mode hears of other chats from the Master.
    if !state.master_chat(topic.as_deref()) {
        except.extend(state.command_devices());
    }
    // A root-chat alert or timer is titled with its computer or what sounded it.
    let (title, subtitle) = match (message.origin.as_ref(), message.notice.as_ref()) {
        (origin, notice)
            if topic.is_none()
                && (message.alert.is_some() || message.timer.is_some())
                && (origin.is_some() || notice.is_some()) =>
        {
            let name = origin.and_then(|o| o.name.as_deref());
            let computer = notice.and_then(|n| n.computer.as_deref());
            let label = match (name, computer) {
                (Some("vendetta"), Some(computer)) | (None, Some(computer)) => computer.to_owned(),
                (Some(name), Some(computer)) => format!("{name} · {computer}"),
                (Some(name), None) => format!("From {name}"),
                (None, None) => "Notices".to_owned(),
            };
            (label, None)
        }
        _ => titled(state, topic.as_deref()),
    };
    let body = match message.kind {
        // Only who asks and for what: never the agent's reason or command.
        _ if message.secret.is_some() => secret_notice(message.secret.as_ref().unwrap()),
        Kind::Image => "Image".to_owned(),
        Kind::Speech => "Voice reply".to_owned(),
        Kind::Audio => match message
            .blobs
            .first()
            .and_then(|blob| blob.file_name.as_deref())
        {
            Some(name) => format!("Audio {name}"),
            None => "Audio".to_owned(),
        },
        _ => message.text.clone(),
    };
    let question = message.format == TextFormat::Question || message.has_buttons();
    // What is unread once this message lands, as the apps will count it: a
    // new one adds itself, an edit (a timer ringing) is already counted.
    let landing = state.message(&topic, &message.id).is_none();
    let badge = state.unread()
        + usize::from(landing && !muted && topic.is_some() && counts_unread(message));
    let fleet_key = topic
        .as_deref()
        .and_then(|topic| state.topic_fleet_key(topic));
    let notice = crate::apns::Notice {
        title,
        body,
        topic,
        fleet_key,
        worker: state.worker_id.clone(),
        question,
        flagged,
        badge,
        sound: message.alert,
        except,
        mention: None,
        subtitle,
        message: Some(message.id.clone()),
        clear: Vec::new(),
        // Linked: the coordinator's app pushes, but to the browsers only this one can sign for.
        quiet: state.quiet,
    };
    for push in &state.push {
        let _ = push.try_send(notice.clone());
    }
}

/// A secret request card's notice: "Agent “Release” asks for GitHub PAT",
/// the title quoted as the agent's own words.
fn secret_notice(card: &wire::SecretCard) -> String {
    let raised = card.requester.computers.as_ref();
    let who = if let Some(names) = raised {
        vendetta_kit::secret_card::computers(names)
    } else if card.requester.name.is_empty() {
        "An agent".to_owned()
    } else {
        format!("Agent “{}”", card.requester.name)
    };
    if let Some(ask) = &card.ask {
        return format!("{who} asks you for “{}”", ask.label);
    }
    if let Some(confirm) = &card.confirm {
        let several = raised.is_some_and(|names| names.len() > 1);
        let asks = if several { "ask" } else { "asks" };
        return format!("{who} {asks} you to confirm {}", confirm.title);
    }
    match &card.save {
        Some(save) => format!("{who} asks to save {}", save.title),
        None => {
            let titles: Vec<&str> = card.items.iter().map(|item| item.title.as_str()).collect();
            format!("{who} asks for {}", titles.join(", "))
        }
    }
}

/// Push a note that mentions this person to their devices, unless the chat
/// is muted or a device shows it: the chat's title, the author, and the text.
pub(super) fn notify_note(state: &mut State, message: &wire::Message, author: &str) {
    let body = format!("{author}: {}", message.text);
    let (topic, id) = (message.topic.clone(), message.id.clone());
    notify_said(state, topic, id, body, Some(author.to_owned()));
}

/// Tells a person's devices that the row `id` of a group is to them: who wrote it, not what.
pub(super) fn notify_group(state: &mut State, topic: &str, id: String, body: String) {
    notify_said(state, Some(topic.to_owned()), id, body, None);
}

fn notify_said(
    state: &mut State,
    topic: Option<String>,
    message: String,
    body: String,
    mention: Option<String>,
) {
    if state.push.is_empty() {
        return;
    }
    state.prune_foreground(std::time::Instant::now());
    if (topic.as_ref()).is_some_and(|id| state.muted.contains(id) || state.hidden(id))
        || state
            .foreground
            .values()
            .any(|claim| claim.topic.is_none() || claim.topic == topic)
    {
        return;
    }
    let except = if state.master_chat(topic.as_deref()) {
        Vec::new()
    } else {
        state.command_devices().into_iter().collect()
    };
    let (title, subtitle) = titled(state, topic.as_deref());
    let fleet_key = topic
        .as_deref()
        .and_then(|topic| state.topic_fleet_key(topic));
    let notice = crate::apns::Notice {
        title,
        body,
        topic,
        fleet_key,
        worker: state.worker_id.clone(),
        question: false,
        flagged: false,
        badge: state.unread(),
        sound: None,
        except,
        mention,
        subtitle,
        message: Some(message),
        clear: Vec::new(),
        // Linked: the coordinator's app pushes, but to the browsers only this one can sign for.
        quiet: state.quiet,
    };
    for push in &state.push {
        let _ = push.try_send(notice.clone());
    }
    state.notice_sent = true;
}
