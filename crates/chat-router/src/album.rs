//! Media album batching, quiet windows, and attachment validation.

use super::*;

const MAX_RECEIPTS: usize = 4096;
const MAX_PENDING: usize = 128;
#[cfg(not(test))]
const QUIET: Duration = Duration::from_secs(2);
#[cfg(not(test))]
const DEADLINE: Duration = Duration::from_secs(10);
// Unit tests end an album only by moving its clock: a loaded host's slow
// steps never pass these.
#[cfg(test)]
pub(crate) const QUIET: Duration = Duration::from_secs(60);
#[cfg(test)]
pub(crate) const DEADLINE: Duration = Duration::from_secs(600);

/// An album's quiet window and longest collection, lengthened for an owned
/// test by `VENDETTA_TEST_ALBUM_QUIET_MS` and `VENDETTA_TEST_ALBUM_DEADLINE_MS`,
/// so a loaded host's slow polls never split an album.
fn timer(name: &str, real: Duration) -> Duration {
    crate::timer(&format!("ALBUM_{name}"), real)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub(super) destination: Destination,
    pub(super) group: String,
    pub(super) collecting: bool,
    pub(super) sequence: i64,
    pub(super) received_ms: i64,
    pub(super) message_ids: Vec<String>,
    pub(super) deferred_count: usize,
}

pub struct Collection {
    receipt: usize,
    #[cfg(feature = "testing")]
    pub first: Instant,
    #[cfg(not(feature = "testing"))]
    pub(crate) first: Instant,
    #[cfg(feature = "testing")]
    pub last: Instant,
    #[cfg(not(feature = "testing"))]
    pub(crate) last: Instant,
    pub(super) members: Vec<Incoming>,
    target: Option<(String, String)>,
    rejection: Option<Rejection>,
    /// The member count a transport that sends albums whole gave.
    size: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rejection {
    Member,
    Members,
    Photos,
    Documents,
    DocumentSize,
    DocumentBytes,
    Expired,
    BindingUnavailable,
    BindingChanged,
    Capacity,
}

impl Rejection {
    fn message(self) -> &'static str {
        match self {
            Self::Member => {
                "An album member is invalid or unsupported. The entire album was rejected; nothing was submitted."
            }
            Self::Members => {
                "The album exceeds ten members. The entire album was rejected; nothing was submitted."
            }
            Self::Photos => {
                "The album and references exceed ten photos. The entire album was rejected; nothing was submitted; no file fallback was used."
            }
            Self::Documents => {
                "The album and references exceed ten documents. The entire album was rejected; nothing was submitted."
            }
            Self::DocumentSize => {
                "An album document exceeds the 20 MiB limit. The entire album was rejected; nothing was submitted."
            }
            Self::DocumentBytes => {
                "Album documents and references exceed the combined 40 MiB limit. The entire album was rejected; nothing was submitted."
            }
            Self::Expired => {
                "Album collection exceeded its ten-second deadline. The entire album was rejected; nothing was submitted."
            }
            Self::BindingUnavailable => {
                "The album's bound agent could not be inspected. The entire album was rejected; nothing was submitted."
            }
            Self::BindingChanged => {
                "The agent bound when album collection began has changed or is unavailable. The entire album was rejected; nothing was submitted."
            }
            Self::Capacity => {
                "Album collection capacity reached. The entire album was rejected; nothing was submitted."
            }
        }
    }
}

pub(super) struct Deferred {
    receipt: usize,
    pub(super) update: Incoming,
}

impl Router {
    /// The conversation and process each album being collected, and each
    /// message behind one, was sent to.
    pub(super) fn album_targets(&mut self) -> impl Iterator<Item = &mut Option<(String, String)>> {
        let behind = self.deferred_inputs.iter_mut();
        self.albums
            .iter_mut()
            .map(|album| &mut album.target)
            .chain(behind.map(|input| &mut input.update.album_target))
    }

    /// Every member of the albums being collected, and what waits behind them.
    pub(super) fn collected(&self) -> impl Iterator<Item = &Incoming> {
        let behind = self.deferred_inputs.iter().map(|input| &input.update);
        let members = self.albums.iter().flat_map(|album| &album.members);
        members.chain(behind)
    }

    /// Whether `update` belongs to an album whose first members were taken: it stays whole.
    pub(super) fn collects(&self, update: &Incoming) -> bool {
        self.albums.iter().any(|album| {
            let receipt = &self.state.albums[album.receipt];
            receipt.destination == update.destination
                && Some(&receipt.group) == update.media_group_id.as_ref()
        })
    }

    fn album_binding(&mut self, destination: &Destination) -> Result<Option<(String, String)>> {
        if let Some(topic) = self
            .state
            .topics
            .iter()
            .find(|topic| topic.destination.as_ref() == Some(destination))
        {
            return Ok(Some((
                topic.conversation_key.clone(),
                topic.process_key.clone(),
            )));
        }
        if destination.thread.is_none() && self.has_master {
            let agents = self.discover()?;
            if let Some(master) = self.master(&agents) {
                return Ok(Some((
                    master.conversation_key.clone(),
                    master.process_key.clone(),
                )));
            }
            // Its restart brings it back.
            let master = self.state.topics.iter().position(|topic| {
                self.last_master.as_ref() == Some(&topic.conversation_key) && !topic.deleted
            });
            return Ok(master.filter(|index| self.restarting(*index)).map(|index| {
                let topic = &self.state.topics[index];
                (topic.conversation_key.clone(), topic.process_key.clone())
            }));
        }
        Ok(None)
    }
    pub(super) fn validate_albums(state: &State) -> Result<()> {
        ensure!(
            state.albums.len() <= MAX_RECEIPTS,
            "Too many album receipts"
        );
        for (index, receipt) in state.albums.iter().enumerate() {
            ensure!(
                valid_destination(&receipt.destination)
                    && bounded(&receipt.group, 128)
                    && receipt.sequence >= 0
                    && receipt.received_ms > 0,
                "Invalid album receipt"
            );
            ensure!(
                receipt.deferred_count <= MAX_PENDING,
                "Too many deferred album inputs"
            );
            ensure!(
                receipt.message_ids.len() <= 10
                    && receipt.message_ids.iter().all(|id| bounded(id, 256)),
                "Invalid album message receipts"
            );
            ensure!(
                !state.albums[..index]
                    .iter()
                    .any(|prior| prior.destination == receipt.destination
                        && prior.group == receipt.group),
                "Duplicate album receipt"
            );
        }
        Ok(())
    }

    pub(super) fn collect_album(&mut self, update: &Incoming) -> Result<bool> {
        let Some(group) = &update.media_group_id else {
            if let Some(receipt) = self
                .albums
                .iter()
                .rev()
                .find(|album| self.state.albums[album.receipt].destination == update.destination)
                .map(|album| album.receipt)
                .or_else(|| {
                    self.deferred_inputs
                        .iter()
                        .rev()
                        .find(|input| input.update.destination == update.destination)
                        .map(|input| input.receipt)
                })
            {
                let stops = (update.callback.as_ref())
                    .is_some_and(|callback| callback.data == crate::STOP_WAITING);
                if self.deferred_inputs.len() >= MAX_PENDING
                    || (update.callback.is_some() && !stops)
                {
                    self.rejected_input(update, Refusal::AlbumPending, "Album input is pending and this later control or overflow input could not be retained. Nothing from this update was submitted.")?;
                    return Ok(true);
                }
                if self.deferred_inputs.iter().any(|input| {
                    !stops
                        && input.update.destination == update.destination
                        && input.update.message_id == update.message_id
                }) {
                    return Ok(true);
                }
                let target = match self.album_binding(&update.destination) {
                    Err(error) if self.unlisted(&error) => {
                        return self.input_preflight(update, Err(error));
                    }
                    target => target?,
                };
                let mut update = update.clone();
                update.album_target = target;
                self.state.albums[receipt].deferred_count += 1;
                self.save()?;
                self.deferred_inputs.push(Deferred { receipt, update });
                return Ok(true);
            }
            return Ok(false);
        };
        let receipt = self.state.albums.iter().position(|receipt| {
            receipt.destination == update.destination && receipt.group == *group
        });
        if let Some(receipt) = receipt {
            if update
                .message_id
                .as_ref()
                .is_some_and(|id| self.state.albums[receipt].message_ids.contains(id))
            {
                return Ok(true);
            }
            let Some(album) = self
                .albums
                .iter_mut()
                .find(|album| album.receipt == receipt)
            else {
                self.rejected_input(update, Refusal::AlbumClosed, "This album is already closed or was interrupted by restart. The late member was not submitted; no album was replayed.")?;
                return Ok(true);
            };
            if album.members.iter().any(|member| {
                member.sequence == update.sequence || member.message_id == update.message_id
            }) {
                return Ok(true);
            }
            album.last = Instant::now();
            if self.state.albums[receipt].message_ids.len() < 10
                && let Some(id) = &update.message_id
            {
                self.state.albums[receipt].message_ids.push(id.clone());
            }
            if album.rejection.is_none() {
                album.rejection = if update.album_invalid {
                    Some(Rejection::Member)
                } else if album.members.len() >= 10 {
                    Some(Rejection::Members)
                } else {
                    None
                };
            }
            if album.members.len() < 10 {
                album.members.push(update.clone());
            } else {
                // The overflow member is rejected along with all retained siblings.
                self.refuse_input(update, Refusal::AlbumFull)?;
            }
            return Ok(true);
        }
        if self.state.albums.len() >= MAX_RECEIPTS {
            // Receipts are never evicted: refusing new albums preserves restart safety.
            self.rejected_input(update, Refusal::AlbumReceipts, "Album receipt capacity reached. Nothing was submitted; album input remains blocked until its durable receipts are administratively resolved.")?;
            return Ok(true);
        }
        // Collected, it is only in memory: not before its agent can be looked for.
        if let Err(error) = self.discover()
            && self.unlisted(&error)
        {
            return self.input_preflight(update, Err(error));
        }
        let target = self.album_binding(&update.destination);
        let rejection = if update.album_invalid {
            Some(Rejection::Member)
        } else if target.is_err() {
            Some(Rejection::BindingUnavailable)
        } else if self.albums.len() >= MAX_PENDING {
            Some(Rejection::Capacity)
        } else {
            None
        };
        let target = target.ok().flatten();
        let receipt = self.state.albums.len();
        self.state.albums.push(Receipt {
            destination: update.destination.clone(),
            group: group.clone(),
            collecting: rejection.is_none(),
            sequence: update.sequence,
            received_ms: chrono::Utc::now().timestamp_millis(),
            message_ids: update.message_id.iter().cloned().collect(),
            deferred_count: 0,
        });
        // Persist the tombstone before retaining any private contents in memory.
        self.save()?;
        if let Some(reason) = rejection {
            self.rejected_input(update, Refusal::Album(reason), reason.message())?;
            return Ok(true);
        }
        let now = Instant::now();
        self.albums.push(Collection {
            receipt,
            first: now,
            last: now,
            members: vec![update.clone()],
            target,
            rejection: None,
            size: update.album_size,
        });
        Ok(true)
    }

    /// Collects the album of `update` anew: a restart cut it short, and its worker never got it.
    pub(super) fn reopen_album(&mut self, update: &Incoming) -> Result<()> {
        let mut receipts = self.state.albums.iter();
        let receipt = receipts.position(|receipt| {
            receipt.destination == update.destination
                && Some(&receipt.group) == update.media_group_id.as_ref()
        });
        let Some(receipt) = receipt.filter(|_| !self.collects(update)) else {
            return Ok(());
        };
        let target = self.album_binding(&update.destination)?;
        self.state.albums[receipt].collecting = true;
        self.state.albums[receipt].message_ids.clear();
        let now = Instant::now();
        self.albums.push(Collection {
            receipt,
            first: now,
            last: now,
            members: Vec::new(),
            target,
            rejection: None,
            size: update.album_size,
        });
        Ok(())
    }

    pub(super) fn finish_albums(&mut self) -> Result<()> {
        // A collecting receipt without an in-memory collection was interrupted.
        let interrupted: Vec<_> = self
            .state
            .albums
            .iter()
            .enumerate()
            .filter(|(index, receipt)| {
                (receipt.collecting && !self.albums.iter().any(|album| album.receipt == *index))
                    || (receipt.deferred_count > 0
                        && !self
                            .deferred_inputs
                            .iter()
                            .any(|input| input.receipt == *index))
            })
            .map(|(index, receipt)| (index, receipt.destination.clone()))
            .collect();
        for (index, destination) in interrupted {
            self.state.albums[index].collecting = false;
            self.state.albums[index].deferred_count = 0;
            self.save()?;
            self.notice(&destination, "An album collection or its deferred follow-up was interrupted by restart. Unsubmitted private contents were discarded and will not be replayed. Inspect the conversation before retrying.")?;
        }
        let (quiet, deadline) = (timer("QUIET", QUIET), timer("DEADLINE", DEADLINE));
        loop {
            self.refused = None;
            self.release_deferred_inputs()?;
            let Some(index) = self.albums.iter().position(|album| {
                let receipt = &self.state.albums[album.receipt];
                (album.last.elapsed() >= quiet
                    || album.size.is_some_and(|size| album.members.len() >= size)
                    || album.first.elapsed() >= deadline
                    || album.rejection.is_some())
                    && !self.albums.iter().any(|earlier| {
                        earlier.receipt < album.receipt
                            && self.state.albums[earlier.receipt].destination == receipt.destination
                    })
                    && !self.deferred_inputs.iter().any(|input| {
                        input.update.destination == receipt.destination
                            && input.update.sequence < receipt.sequence
                    })
            }) else {
                break;
            };
            let mut album = self.albums.remove(index);
            let receipt = &mut self.state.albums[album.receipt];
            receipt.collecting = false;
            self.save()?;
            album.members.sort_by_key(|member| {
                member
                    .message_id
                    .as_deref()
                    .and_then(|id| id.parse::<i64>().ok())
                    .unwrap_or(member.sequence)
            });
            let mut update = album.members.remove(0);
            update.album = album.members;
            update.album_target = album.target.clone();
            let members = std::iter::once(&update).chain(&update.album);
            let mut images = 0usize;
            let mut documents = 0usize;
            let mut document_bytes = 0u64;
            for member in members {
                images +=
                    usize::from(member.photo.is_some()) + usize::from(member.reply_photo.is_some());
                for document in member
                    .document
                    .iter()
                    .chain(member.reply_document.iter().map(|reply| &reply.document))
                {
                    documents += 1;
                    // An owner's upload is a kept file, bounded when it was sent.
                    if document.kept {
                        continue;
                    }
                    let size = document.size.unwrap_or(0);
                    if size > vendetta_media::MAX_DOCUMENT_BYTES as u64 {
                        album.rejection.get_or_insert(Rejection::DocumentSize);
                    }
                    document_bytes = document_bytes.saturating_add(size);
                }
            }
            if images > 10 {
                album.rejection.get_or_insert(Rejection::Photos);
            }
            if documents > 10 {
                album.rejection.get_or_insert(Rejection::Documents);
            }
            if document_bytes > 40 * 1024 * 1024 {
                album.rejection.get_or_insert(Rejection::DocumentBytes);
            }
            if album.last.saturating_duration_since(album.first) + timer("QUIET", QUIET)
                > timer("DEADLINE", DEADLINE)
            {
                album.rejection.get_or_insert(Rejection::Expired);
            }
            match self.album_binding(&update.destination) {
                Err(_) => {
                    album.rejection.get_or_insert(Rejection::BindingUnavailable);
                }
                Ok(binding) if binding == album.target => {}
                Ok(binding) if self.replaced_by_restart(&album.target, &binding) => {
                    update.album_target = binding;
                }
                Ok(_) => {
                    album.rejection.get_or_insert(Rejection::BindingChanged);
                }
            }
            if let Some(reason) = album.rejection {
                self.rejected_input(&update, Refusal::Album(reason), reason.message())?;
                continue;
            }
            self.dispatch_collected_input(&update)?;
        }
        Ok(())
    }

    fn release_deferred_inputs(&mut self) -> Result<()> {
        while let Some(index) = self.deferred_inputs.iter().position(|input| {
            !self.albums.iter().any(|album| {
                let receipt = &self.state.albums[album.receipt];
                receipt.destination == input.update.destination
                    && receipt.sequence < input.update.sequence
            })
        }) {
            let input = self.deferred_inputs.remove(index);
            self.state.albums[input.receipt].deferred_count -= 1;
            self.dispatch_collected_input(&input.update)?;
        }
        Ok(())
    }

    pub(super) fn dispatch_collected_input(&mut self, update: &Incoming) -> Result<()> {
        self.state.update = Some(UpdateClaim {
            sequence: update.sequence,
            destination: update.destination.clone(),
        });
        self.save()?;
        let followed = self.over_restart(update);
        let update = followed.as_ref().unwrap_or(update);
        let mut handled = self.handle(update);
        if handled.as_ref().is_err_and(unlisted::untaken) {
            handled = self.hold_unlisted(update);
        }
        if let Err(error) = handled {
            delivery_event(DeliveryEvent::HandlerFailed, update, Some(&error));
            self.active()?;
            if self.release_known(update, &error)? {
                // Told; the chat takes the next one.
            } else {
                let _ = self.notice(&update.destination, "The collected input could not be completed and will not be replayed. Any attempted submission may have an uncertain outcome; inspect the agent terminal before retrying.");
            }
        } else {
            delivery_event(DeliveryEvent::Handled, update, None);
        }
        self.active()?;
        self.state.update = None;
        self.save()
    }
}
