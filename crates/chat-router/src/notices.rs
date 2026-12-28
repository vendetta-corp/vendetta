//! Vendetta's own messages to a chat. One whose send nobody confirmed holds nothing
//! back and isn't repeated; the delivery log has its line. What asks the owner (a
//! question, dialog, approval or secret request) is shown again, at longer and
//! longer waits, until a send of it is confirmed or it closes.

use super::*;
use crate::Rendered;

/// How soon what may not have arrived is shown again, doubling up to [`MOST`].
const FIRST: Duration = Duration::from_secs(15);
const MOST: Duration = Duration::from_secs(60 * 60);
/// More than a person has open at once; the oldest go first.
const MAX_UNSEEN: usize = 256;
/// What a card shown again starts with.
pub(super) const AGAIN: &str = "Shown again, in case the first did not arrive.\n\n";
/// What a press on any but the newest card of something still open says.
pub(super) const OLDER: &str =
    "This is an older card. Nothing was sent. Answer on the newest one in this chat.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Ask {
    Question,
    Dialog,
    Approval,
    Secret,
}

/// What asks the owner and no send of which is confirmed. On disk before it is
/// sent, so a restart in between shows it again too: ids, never its text.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Unseen {
    ask: Ask,
    pub(super) destination: Destination,
    /// Its id; empty where the chat is only told that the agent asks.
    id: String,
    tries: u32,
    /// When it is shown again: at once after a restart.
    #[serde(skip, default = "Instant::now")]
    at: Instant,
}

/// How long after its first try and `tries` more it is shown again.
pub(super) fn wait(tries: u32) -> Duration {
    FIRST.saturating_mul(1 << tries.min(16)).min(MOST)
}

/// `text` as it is shown again.
pub(super) fn marked(text: &str, again: bool) -> String {
    if again {
        format!("{AGAIN}{text}")
    } else {
        text.to_owned()
    }
}

impl Router {
    /// `send`s one of Vendetta's own messages: none when nobody confirmed it, which
    /// the delivery log says. What led to it is on disk first, so that a restart
    /// says nothing twice.
    #[track_caller]
    pub(super) fn say<T>(
        &mut self,
        destination: &Destination,
        send: impl FnOnce(&mut dyn Transport) -> Result<T>,
    ) -> Result<Option<T>> {
        let caller = std::panic::Location::caller();
        self.save()?;
        self.active()?;
        match send(self.delivery()?) {
            Ok(sent) => Ok(Some(sent)),
            Err(error) => {
                delivery_diagnostics::notice_unconfirmed(destination, &error, caller);
                Ok(None)
            }
        }
    }

    /// [`Self::say`] for a message whose id is needed later.
    #[track_caller]
    pub(super) fn say_tracked(
        &mut self,
        destination: &Destination,
        part: &Rendered,
    ) -> Result<Option<String>> {
        self.say(destination, |transport| {
            let id = transport.send_tracked(destination, part)?;
            ensure!(bounded(&id, 256), "Invalid message receipt");
            Ok(id)
        })
    }

    /// Sends `parts`, and the id of the last, which holds the card; none, and the
    /// rest not tried, once one is not confirmed.
    #[track_caller]
    pub(super) fn say_card(
        &mut self,
        destination: &Destination,
        parts: &[Rendered],
    ) -> Result<Option<String>> {
        let (last, before) = parts.split_last().context("A card has no visible text")?;
        for part in before {
            let said = self.say(destination, |transport| transport.send(destination, part))?;
            if said.is_none() {
                return Ok(None);
            }
        }
        self.say_tracked(destination, last)
    }

    /// Tells the chat `text`, once.
    #[track_caller]
    pub(super) fn notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        self.tell(destination, text).map(|_| ())
    }

    /// A notice that only reports the agent's state, left out where the
    /// client shows that state itself.
    #[track_caller]
    pub(super) fn status_notice(&mut self, destination: &Destination, text: &str) -> Result<bool> {
        if !self.transport.capabilities().shows_status_notices {
            return Ok(true);
        }
        self.tell(destination, text)
    }

    /// Whether the chat was told `text`, as far as is known.
    #[track_caller]
    pub(super) fn tell(&mut self, destination: &Destination, text: &str) -> Result<bool> {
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
        self.notice_parts(destination, &parts)
    }

    /// Sends `parts`, and says whether each is confirmed: the rest is not tried
    /// once one is not.
    #[track_caller]
    pub(super) fn notice_parts(
        &mut self,
        destination: &Destination,
        parts: &[Rendered],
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
                let id = self.say_tracked(destination, part)?;
                if let Some(id) = &id {
                    self.state.topics[index].question_menus.push(id.clone());
                    self.save()?;
                }
                id.is_some()
            } else {
                self.say(destination, |transport| transport.send(destination, part))?
                    .is_some()
            };
            if !said {
                // The footer below what was said is no part of it.
                return Ok(chunk >= parts.len());
            }
        }
        Ok(true)
    }

    fn unseen(&mut self, ask: Ask, destination: &Destination, id: &str) -> Option<&mut Unseen> {
        self.state
            .unseen
            .iter_mut()
            .find(|one| one.ask == ask && one.id == id && one.destination == *destination)
    }

    /// Whether what may not have arrived is to be shown again now.
    pub(super) fn due_again(&mut self, ask: Ask, destination: &Destination, id: &str) -> bool {
        self.unseen(ask, destination, id)
            .is_some_and(|one| Instant::now() >= one.at)
    }

    /// Whether it was sent and may not have arrived.
    pub(super) fn waits_again(&mut self, ask: Ask, destination: &Destination, id: &str) -> bool {
        self.unseen(ask, destination, id).is_some()
    }

    /// Notes that it is sent now, unconfirmed until [`Self::seen`]. True when it
    /// was sent before.
    pub(super) fn asking(&mut self, ask: Ask, destination: &Destination, id: &str) -> Result<bool> {
        let again = match self.unseen(ask, destination, id) {
            Some(one) => {
                one.tries = one.tries.saturating_add(1);
                one.at = Instant::now() + wait(one.tries);
                true
            }
            None => {
                if self.state.unseen.len() >= MAX_UNSEEN {
                    self.state.unseen.remove(0);
                }
                self.state.unseen.push(Unseen {
                    ask,
                    destination: destination.clone(),
                    id: id.to_owned(),
                    tries: 0,
                    at: Instant::now() + wait(0),
                });
                false
            }
        };
        self.save()?;
        Ok(again)
    }

    /// Its send is confirmed.
    pub(super) fn seen(&mut self, ask: Ask, destination: &Destination, id: &str) -> Result<()> {
        self.still_open(ask, destination, |open| open != id)
    }

    /// Of what `ask`s in the chat, only what `open` names is still open.
    pub(super) fn still_open(
        &mut self,
        ask: Ask,
        destination: &Destination,
        open: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let before = self.state.unseen.len();
        self.state
            .unseen
            .retain(|one| one.ask != ask || one.destination != *destination || open(&one.id));
        if self.state.unseen.len() == before {
            return Ok(());
        }
        self.save()
    }

    /// Of the secret requests, wherever they show, only those `open` names are open.
    pub(super) fn secrets_open(&mut self, open: impl Fn(&str) -> bool) {
        self.state
            .unseen
            .retain(|one| one.ask != Ask::Secret || open(&one.id));
    }

    /// A chat with no open topic asks nothing: its agent ended.
    pub(super) fn drop_closed_asks(&mut self) -> Result<()> {
        let before = self.state.unseen.len();
        let topics = &self.state.topics;
        self.state.unseen.retain(|one| {
            let mut open = topics.iter().filter(|topic| !topic.closed);
            one.ask == Ask::Secret
                || open.any(|topic| topic.destination.as_ref() == Some(&one.destination))
        });
        if self.state.unseen.len() == before {
            return Ok(());
        }
        self.save()
    }

    /// When the first of what `ask`s and may not have arrived is shown again.
    pub(super) fn next_again(&self, ask: Ask) -> Option<Instant> {
        let asks = self.state.unseen.iter().filter(|one| one.ask == ask);
        asks.map(|one| one.at).min()
    }

    /// Whether anything of the chat's agent is to be shown again now.
    pub(super) fn any_due_again(&self, destination: &Destination) -> bool {
        let now = Instant::now();
        self.state
            .unseen
            .iter()
            .any(|one| one.ask != Ask::Secret && one.destination == *destination && now >= one.at)
    }

    /// The owner is in the chat now: what may not have arrived there is shown
    /// again now, as what they wrote may wait for its answer.
    pub(super) fn owner_here(&mut self, destination: &Destination) {
        for one in &mut self.state.unseen {
            if one.destination == *destination {
                one.at = Instant::now();
                self.secrets.due |= one.ask == Ask::Secret;
            }
        }
    }

    /// Whether anything that `ask`s in the chat may not have arrived.
    pub(super) fn any_unseen(&self, ask: Ask, destination: &Destination) -> bool {
        let mut unseen = self.state.unseen.iter();
        unseen.any(|one| one.ask == ask && one.destination == *destination)
    }

    /// The time to show things again has come.
    #[cfg(test)]
    pub(super) fn all_due_again(&mut self) {
        for one in &mut self.state.unseen {
            one.at = Instant::now();
        }
        self.secrets.again_now();
    }

    /// How long until the one thing that may not have arrived is shown again.
    #[cfg(test)]
    pub(super) fn next_wait(&self) -> Duration {
        let [one] = self.state.unseen.as_slice() else {
            panic!("{:?}", self.state.unseen);
        };
        one.at.saturating_duration_since(Instant::now())
    }
}
