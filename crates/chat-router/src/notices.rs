//! Vendetta's own messages to a chat. One whose send can't be confirmed holds
//! nothing back and isn't repeated: the delivery log has its line. One that asks
//! something of the owner (an approval, a question, that their message was not
//! sent) is shown again until its send is confirmed, or it no longer stands.

use super::*;

/// How soon what the owner must see is shown again, doubling up to [`MOST`].
pub(super) const AGAIN: Duration = Duration::from_secs(15);
const MOST: Duration = Duration::from_secs(15 * 60);
/// How often a text is shown again before it is given up: about an hour.
const TRIES: u32 = 8;
const MAX_OWED: usize = 128;

/// After a restart in the middle of a notice, whose text is kept nowhere.
const LOST: &str = "Vendetta restarted before it could confirm its last message here, which may have said that something you sent did not go. Check that your latest messages reached the agent.";

/// When something unconfirmed is shown again.
pub(super) struct Again {
    at: Instant,
    tries: u32,
}

impl Again {
    fn after(tries: u32, first: Duration) -> Self {
        let wait = first.saturating_mul(1 << tries.min(16)).min(MOST);
        Self {
            at: Instant::now() + wait,
            tries,
        }
    }

    fn due(&self) -> bool {
        Instant::now() >= self.at
    }
}

/// What asks the owner on a card or notice of its own, whose keeper shows it again.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Ask {
    Question,
    Approval,
    Dialog,
    /// By its request, not its conversation.
    Secret,
    /// A session menu or the question about a first message, by its token.
    Session,
}

/// How long what a text says is worth saying, by its conversation.
#[derive(Clone)]
pub(super) enum Stands {
    Always,
    /// While the agent waits for an approval.
    Approval(String),
    /// While it asks a question no card shows.
    Question(String),
    /// While something waits for it.
    Waiting(String),
}

/// A text the owner must see whose send is not confirmed. Memory only: its
/// chat's [`NoticeIntent`] says after a restart that there was one.
pub(super) struct Owed {
    destination: Destination,
    text: String,
    stands: Stands,
    since: Instant,
    again: Again,
}

impl Router {
    /// `send`s one of Vendetta's own messages to `destination`: none when that
    /// could not be confirmed, which the delivery log says and nothing waits for.
    #[track_caller]
    pub(super) fn say<T>(
        &mut self,
        destination: &Destination,
        chunk: usize,
        send: impl FnOnce(&mut dyn Transport) -> Result<T>,
    ) -> Result<Option<T>> {
        let caller = std::panic::Location::caller();
        self.active()?;
        self.mark_notice(destination, chunk);
        let sent = self
            .save()
            .and_then(|()| self.active())
            .and_then(|()| self.delivery().map(send));
        self.unmark_notice(destination);
        let sent = sent?;
        if let Err(error) = &sent {
            delivery_diagnostics::notice_unconfirmed(destination, Some(error), caller);
        }
        self.save()?;
        Ok(sent.ok())
    }

    /// [`Self::say`] of a message whose id is needed later.
    #[track_caller]
    pub(super) fn say_tracked(
        &mut self,
        destination: &Destination,
        chunk: usize,
        part: &crate::Rendered,
    ) -> Result<Option<String>> {
        self.say(destination, chunk, |transport| {
            let id = transport.send_tracked(destination, part)?;
            ensure!(bounded(&id, 256), "Invalid message receipt");
            Ok(id)
        })
    }

    fn mark_notice(&mut self, destination: &Destination, chunk: usize) {
        let notices = &mut self.state.notices;
        if !notices.iter().any(|one| one.destination == *destination) {
            notices.push(NoticeIntent {
                destination: destination.clone(),
                chunk,
            });
        }
    }

    fn unmark_notice(&mut self, destination: &Destination) {
        if !self.owed.iter().any(|one| one.destination == *destination) {
            self.state
                .notices
                .retain(|one| one.destination != *destination);
        }
    }

    /// Tells the chat `text`, once.
    #[track_caller]
    pub(super) fn notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        self.tell(destination, text).map(|_| ())
    }

    /// A notice that only reports the agent's state, left out where the
    /// client shows that state itself.
    #[track_caller]
    pub(super) fn status_notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        if !self.transport.capabilities().shows_status_notices {
            return Ok(());
        }
        self.notice(destination, text)
    }

    #[track_caller]
    pub(super) fn notice_parts(
        &mut self,
        destination: &Destination,
        parts: &[crate::Rendered],
    ) -> Result<()> {
        self.tell_parts(destination, parts).map(|_| ())
    }

    /// Tells the chat what the owner must know, such as that their message was
    /// not sent: shown again until that is confirmed.
    #[track_caller]
    pub(super) fn insist(&mut self, destination: &Destination, text: &str) -> Result<()> {
        self.insist_while(destination, text, Stands::Always)
    }

    /// [`Self::insist`] while it `stands`.
    #[track_caller]
    pub(super) fn insist_while(
        &mut self,
        destination: &Destination,
        text: &str,
        stands: Stands,
    ) -> Result<()> {
        if self.tell(destination, text)? {
            return Ok(());
        }
        self.owe(Owed {
            destination: destination.clone(),
            text: text.to_owned(),
            stands,
            since: Instant::now(),
            again: Again::after(0, self.again_after),
        })
    }

    fn owe(&mut self, owed: Owed) -> Result<()> {
        let same = |one: &Owed| one.destination == owed.destination && one.text == owed.text;
        if self.owed.iter().any(same) {
            return Ok(());
        }
        if self.owed.len() >= MAX_OWED {
            let dropped = self.owed.remove(0);
            self.unmark_notice(&dropped.destination);
        }
        self.mark_notice(&owed.destination, 0);
        self.owed.push(owed);
        self.save()
    }

    /// Whether the chat was told `text`, as far as is known.
    #[track_caller]
    fn tell(&mut self, destination: &Destination, text: &str) -> Result<bool> {
        if let Some((refused, message_id)) = &self.refused
            && refused == destination
        {
            let message_id = message_id.clone();
            self.active()?;
            // Best effort, as the outcome it explains: never a notice instead.
            let _ = self
                .effect()?
                .explain_rejection(destination, &message_id, text);
            return Ok(true);
        }
        let parts = self.transport.render(text, Format::Plain)?;
        self.tell_parts(destination, &parts)
    }

    /// Sends `parts`, and says whether all of them are confirmed: the rest is
    /// not tried once one is not.
    #[track_caller]
    pub(super) fn tell_parts(
        &mut self,
        destination: &Destination,
        parts: &[crate::Rendered],
    ) -> Result<bool> {
        let footer = self
            .lists_tasks(destination)
            .then(|| self.personal_footer());
        let extra = footer
            .as_ref()
            .map(|footer| self.transport.render_styled(footer))
            .transpose()?
            .unwrap_or_default();
        for (chunk, part) in parts.iter().chain(&extra).enumerate() {
            let said = if part.payload.get("reply_markup").is_some() {
                let index = self
                    .state
                    .topics
                    .iter()
                    .position(|topic| topic.destination.as_ref() == Some(destination))
                    .context("Question menu destination is unbound")?;
                ensure!(
                    self.state.topics[index].question_menus.len() < MAX_QUESTION_MENUS,
                    "Too many outstanding question menus"
                );
                let id = self.say_tracked(destination, chunk, part)?;
                if let Some(id) = &id {
                    self.state.topics[index].question_menus.push(id.clone());
                    self.save()?;
                }
                id.is_some()
            } else {
                self.say(destination, chunk, |transport| {
                    transport.send(destination, part)
                })?
                .is_some()
            };
            if !said {
                // The footer below what was said is no part of it.
                return Ok(chunk >= parts.len());
            }
        }
        Ok(true)
    }

    /// Whether what a text says still holds.
    fn stands(&self, owed: &Owed) -> bool {
        let topic = |key: &String| {
            self.state
                .topics
                .iter()
                .find(|topic| topic.conversation_key == *key)
        };
        let deleted =
            self.state.topics.iter().any(|topic| {
                topic.deleted && topic.destination.as_ref() == Some(&owed.destination)
            });
        !deleted
            && match &owed.stands {
                Stands::Always => true,
                Stands::Approval(key) => {
                    topic(key).is_some_and(|topic| topic.state == Some(AgentState::Approval))
                }
                Stands::Question(key) => {
                    topic(key).is_some_and(|topic| topic.question_pending)
                        && !self.questions.contains_key(key)
                }
                Stands::Waiting(key) => self.held_prompts.contains_key(key),
            }
    }

    /// Shows again what the owner must know and may not have seen, and says what
    /// a restart cut off.
    pub(super) fn show_owed(&mut self) -> Result<()> {
        let kept = |owed: &[Owed], one: &NoticeIntent| {
            owed.iter().any(|owed| owed.destination == one.destination)
        };
        let lost: Vec<_> = self
            .state
            .notices
            .extract_if(.., |one| !kept(&self.owed, one))
            .collect();
        if !lost.is_empty() {
            self.save()?;
        }
        for NoticeIntent { destination, .. } in lost {
            let caller = std::panic::Location::caller();
            delivery_diagnostics::notice_unconfirmed(&destination, None, caller);
            self.insist(&destination, LOST)?;
        }
        // What was not asked again closed without a word.
        self.asks_again.retain(|_, again| again.at.elapsed() < MOST);
        while let Some(index) = self
            .owed
            .iter()
            .position(|one| one.again.due() || !self.stands(one))
        {
            let mut one = self.owed.remove(index);
            if !self.stands(&one) {
                self.unmark_notice(&one.destination);
                self.save()?;
                continue;
            }
            let text = format!(
                "From {}, shown again because it may not have arrived:\n\n{}",
                ago(one.since.elapsed()),
                one.text
            );
            let parts = self.transport.render(&text, Format::Plain)?;
            let agent = match &one.stands {
                Stands::Approval(key) => self.handles.get(key).cloned(),
                _ => None,
            };
            let said = match agent {
                Some(agent) => {
                    self.approval_send(&agent, |router| router.tell_parts(&one.destination, &parts))
                }
                None => self.tell_parts(&one.destination, &parts),
            };
            if matches!(said, Ok(true)) {
                continue;
            }
            one.again = Again::after(one.again.tries + 1, self.again_after);
            if one.again.tries < TRIES {
                self.owe(one)?;
            }
            // The rest would likely fail too: at the next tick.
            return said.map(|_| ());
        }
        Ok(())
    }

    /// Notes whether what asks the owner was `shown`, or is to be again.
    pub(super) fn asked(&mut self, ask: Ask, key: &str, shown: bool) {
        let key = (ask, key.to_owned());
        if shown {
            self.asks_again.remove(&key);
            return;
        }
        let tries = self.asks_again.get(&key).map_or(0, |again| again.tries + 1);
        self.asks_again
            .insert(key, Again::after(tries, self.again_after));
    }

    /// Whether what asks the owner was sent just now without a confirmation: it
    /// is not shown again yet.
    pub(super) fn just_asked(&self, ask: Ask, key: &str) -> bool {
        self.asks_again
            .get(&(ask, key.to_owned()))
            .is_some_and(|again| !again.due())
    }

    /// Whether something the agent of the conversation `key` asks is to be
    /// shown again now.
    pub(super) fn ask_due(&self, key: &str) -> bool {
        [Ask::Question, Ask::Approval, Ask::Dialog]
            .into_iter()
            .any(|ask| {
                self.asks_again
                    .get(&(ask, key.to_owned()))
                    .is_some_and(Again::due)
            })
    }

    /// The time to show things again has come.
    #[cfg(test)]
    pub(super) fn notices_due(&mut self) {
        let asks = self.asks_again.values_mut();
        for again in asks.chain(self.owed.iter_mut().map(|owed| &mut owed.again)) {
            again.at = Instant::now();
        }
    }

    /// The conversation `from` goes on as `to`.
    pub(super) fn rekey_notices(&mut self, from: &str, to: &str) {
        for ask in [Ask::Question, Ask::Approval, Ask::Dialog] {
            if let Some(again) = self.asks_again.remove(&(ask, from.to_owned())) {
                self.asks_again.insert((ask, to.to_owned()), again);
            }
        }
        for owed in &mut self.owed {
            if let Stands::Approval(key) | Stands::Question(key) | Stands::Waiting(key) =
                &mut owed.stands
                && key == from
            {
                to.clone_into(key);
            }
        }
    }
}

/// How long ago, in words.
fn ago(since: Duration) -> String {
    match since.as_secs() / 60 {
        0 => "a moment ago".to_owned(),
        1 => "a minute ago".to_owned(),
        minutes => format!("{minutes} minutes ago"),
    }
}
