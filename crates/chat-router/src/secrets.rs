//! Secret requests' approval cards (docs/app-protocol.md, "Secret requests";
//! docs/dev/plans/secrets.md, "Approval card"). Rules:
//!
//! - Each open request `secret_requests` lists gets one card, in its agent's
//!   chat or the root chat, on each platform whose `secret_approvals` is on;
//!   the apps' policy turns Telegram or Discord off at the worker, which then
//!   refuses their reads.
//! - One a worker raised itself goes to the root chat, and stands for every
//!   worker that waits for the very same. Workers that come and go meanwhile
//!   change that card in place, its buttons anew: a press decides for the
//!   workers it named and no other.
//! - A card whose workers are all out of reach is hidden in place: at once when
//!   they are not linked, else as soon as a press finds it so. The same message
//!   holds it again, silently and with new buttons, once one of them lists it.
//! - A press decides once through `secret_decide`, the card forgotten before
//!   the answer goes out; a save's press carries the vault the presser saw.
//! - A request that ends anywhere settles its card, which drops the command.
//! - The checkpoint keeps which message shows which request, never a reason
//!   or command.
//! - Everything the agent, its provider, or the password manager wrote goes
//!   through [`shown`] (one line, no direction or invisible characters) and
//!   into `StyledText::code`, which Telegram sends as code entities and
//!   Discord escapes, mentions and links included: none of it is live.
//! - Messaging calls only `secret_requests`, `secret_decide`, and
//!   `secret_grants`.

use super::notices::{AGAIN, Ask, OLDER};
use super::*;
use crate::app_wire as wire;
use crate::{Rendered, StyledText};
use vendetta_protocol::secrets::{
    self as contract, Access, Actor, Changed, ConfirmSubject, DecideArgs, ErrorCode, Scope,
    SecretRequest,
};

/// Vaults a save's card offers at most.
const MAX_VAULTS: usize = 10;
/// A failed read, or one some worker was asked and did not answer, waits this long
/// before the next, or `VENDETTA_TEST_SECRETS_RETRY_MS` in a test.
fn retry() -> Duration {
    crate::timer("SECRETS_RETRY", Duration::from_secs(30))
}
/// Characters a title, vault, or name shows at most.
const MAX_NAME: usize = 100;
/// Characters a confirmation change's title (config key and status) shows at
/// most: wider than [`MAX_NAME`] so long dotted keys are never cut off.
const MAX_CHANGE_TITLE: usize = 512;
/// Characters a reason or command shows at most.
const MAX_WORDS: usize = 200;

#[derive(Default)]
pub(super) struct Secrets {
    /// This platform shows cards (`secret_approvals`).
    pub(super) enabled: bool,
    /// The worker reported a change since the last read.
    pub(super) due: bool,
    /// The worker refused the last read: this platform's cards are off there.
    off: bool,
    /// Requests were read at least once, at `read_ms`.
    read: bool,
    read_ms: u64,
    /// Each open request as last read, by ID: what its card shows.
    open: HashMap<String, SecretRequest>,
    pub(super) retry_at: Option<Instant>,
    /// A worker asked did not answer the last read, a card was not shown or may not have arrived:
    /// read again then, though nothing is reported. A change meanwhile is read at once, as is a worker linked again.
    again_at: Option<Instant>,
}

impl Secrets {
    #[cfg(test)]
    pub(super) fn again_now(&mut self) {
        self.again_at = Some(Instant::now());
    }

    pub(super) fn changed(&mut self, changed: &[Changed]) {
        // A decision ends a request, and grants and the policy say how.
        self.due |= changed.iter().any(|changed| {
            matches!(
                changed,
                Changed::Requests | Changed::Grants | Changed::Policy
            )
        });
    }
}

/// What a card's message shows.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Shows {
    #[default]
    Card,
    /// An edit went out, and whether it arrived is not known: made again either way.
    Unsure,
    /// Nothing to decide: no worker it is of can be reached.
    Away,
}

/// A card on screen. Forgotten before its answer goes out, so an answer is
/// never replayed.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SecretMenu {
    request: String,
    /// The other workers' requests it stands for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    also: Vec<String>,
    destination: Destination,
    message: String,
    /// Binds the buttons to this card.
    token: String,
    expires_ms: u64,
    #[serde(default, skip_serializing_if = "SecretMenu::is_card")]
    now: Shows,
}

impl SecretMenu {
    fn is_card(now: &Shows) -> bool {
        *now == Shows::Card
    }

    fn ids(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.request).chain(&self.also)
    }

    /// Whether it shows `request`, or some of what that stands for.
    fn shows(&self, request: &SecretRequest) -> bool {
        ids(request).any(|id| self.ids().any(|own| own == id))
    }

    /// Those of its workers that did not answer.
    fn silent<'a>(
        &'a self,
        answer: &'a contract::RequestsAnswer,
    ) -> impl Iterator<Item = &'a contract::SilentWorker> {
        self.ids().filter_map(|id| answer.silent(id))
    }
}

/// `request`'s id, and those of the others its card stands for.
fn ids(request: &SecretRequest) -> impl Iterator<Item = &String> {
    std::iter::once(&request.id).chain(also(request).iter().map(|other| &other.request))
}

fn also(request: &SecretRequest) -> &[contract::AlsoOn] {
    match &request.requester {
        Actor::Worker { also, .. } => also,
        _ => &[],
    }
}

fn token() -> Result<String> {
    let bytes = crate::random_bytes::<16>()?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

enum Read {
    Requests(contract::RequestsAnswer),
    /// This platform's approvals are off at the worker.
    Off,
    Failed,
}

use vendetta_protocol::now_ms;

impl Router {
    /// The open requests, or `only` that one, which its worker alone is asked for
    /// when it is this one's.
    fn read_secret_requests(&mut self, only: Option<&str>) -> Read {
        if self.active().is_err() {
            return Read::Failed;
        }
        let args = contract::RequestsArgs {
            request: only.map(str::to_owned),
        };
        let answer = self.control.call(contract::SECRET_REQUESTS, json!(args));
        let refused = |error: &anyhow::Error| {
            (error.chain()).any(|cause| cause.to_string().starts_with("owner_only"))
        };
        let was_off = std::mem::take(&mut self.secrets.off);
        let parsed = answer.and_then(|value| serde_json::from_value(value).context("Not readable"));
        match parsed {
            Ok(answer) => Read::Requests(answer),
            Err(error) if refused(&error) => {
                self.secrets.off = true;
                if !was_off {
                    eprintln!("Secret requests are refused to this platform: no cards");
                }
                Read::Off
            }
            Err(error) => {
                // Once, not at each retry; the worker's words may name a secret.
                if self.secrets.retry_at.is_none() {
                    let kind = crate::router::control_described(&error);
                    let kind = kind.unwrap_or_else(|| "no readable answer".into());
                    eprintln!("Secret requests not read ({kind})");
                }
                Read::Failed
            }
        }
    }

    /// A worker's link changed: a card of one that went is hidden.
    pub(super) fn secret_workers_changed(&mut self) {
        let elsewhere = |id: &String| vendetta_protocol::prompt_worker(id).is_some();
        let mut cards = self.state.secret_cards.iter();
        self.secrets.due |= cards.any(|card| card.now != Shows::Away && card.ids().any(elsewhere));
    }

    /// Reads the open requests after the worker reports a change, or a card
    /// passes its expiry: shows a card for each new one, and settles each card
    /// whose request ended. A failed read is retried after a while, and so is one
    /// that some worker was asked and did not answer.
    pub(super) fn deliver_secrets(&mut self) {
        if !self.secrets.enabled {
            return;
        }
        let now = now_ms();
        let read_ms = self.secrets.read_ms;
        let expiring = self
            .state
            .secret_cards
            .iter()
            .any(|card| card.expires_ms > read_ms && card.expires_ms <= now);
        let again = self.secrets.again_at.is_some_and(|at| Instant::now() >= at);
        if self.secrets.read && !self.secrets.due && !expiring && !again
            || self.secrets.retry_at.is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        self.secrets.due = false;
        let answer = match self.read_secret_requests(None) {
            Read::Requests(answer) => answer,
            Read::Off => contract::RequestsAnswer::default(),
            Read::Failed => {
                self.secrets.due = true;
                self.secrets.retry_at = Some(Instant::now() + retry());
                return;
            }
        };
        self.secrets.retry_at = None;
        self.secrets.read = true;
        self.secrets.read_ms = now;
        // One that is not linked is reported once it is.
        let missed = answer.unanswered.iter().any(|silent| silent.asked);
        self.secrets.again_at = missed.then(|| Instant::now() + retry());
        let requests = &answer.requests;
        let mut grants = None;
        // Another worker's request, while that worker does not answer: open still,
        // as far as is known, until its time is up.
        let mut shown = HashSet::new();
        for card in self.state.secret_cards.clone() {
            // One card each, though several were of other requests before.
            let request = requests
                .iter()
                .find(|request| card.shows(request))
                .filter(|request| shown.insert(&request.id));
            if request.is_none() && card.silent(&answer).next().is_some() && card.expires_ms > now {
                // One asked in vain may only be slow: a press finds out.
                if card.now != Shows::Away && card.silent(&answer).all(|silent| !silent.asked) {
                    self.hide_secret(&card, &silent_names(&card, &answer));
                }
                continue;
            }
            if let Some(request) = request {
                // A card the transport lost, as the app's after a restart, comes back
                // in its place: an edit alerts nobody again.
                let lost = |router: &Self| {
                    let transport = &router.transport;
                    transport.shows_message(&card.destination, &card.message) == Some(false)
                };
                let was_lost = lost(self);
                if was_lost || card.now != Shows::Card || !ids(request).eq(card.ids()) {
                    self.restate_secret(&card, request);
                }
                // One that can't come back is sent anew, and the devices that hold it
                // are told that it ended.
                if was_lost && lost(self) {
                    (self.state.secret_cards).retain(|kept| {
                        (&kept.destination, &kept.message) != (&card.destination, &card.message)
                    });
                    if let Some(transport) = self.effect_or_skip() {
                        let _ = transport.clear_keyboard(&card.destination, &card.message);
                    }
                }
                continue;
            }
            let decision = self.ended(&card, now, &mut grants);
            self.settle_secret(&card, decision);
        }
        self.secrets
            .open
            .retain(|id, _| answer.silent(id).is_some());
        self.secrets.open.extend(
            requests
                .iter()
                .map(|request| (request.id.clone(), request.clone())),
        );
        self.secrets_open(|id| {
            requests.iter().any(|request| request.id == id) || answer.silent(id).is_some()
        });
        let _ = self.save();
        let mut failed = false;
        for request in requests {
            if self
                .state
                .secret_cards
                .iter()
                .any(|card| card.shows(request))
            {
                continue;
            }
            // Tried again after a while: the others are shown meanwhile.
            if let Err(error) = self.show_secret(request) {
                eprintln!("A secret card not shown ({})", crate::diagnostic(&error));
                failed = true;
            }
        }
        // One whose card may not have arrived is shown again. A time already past
        // stands for one that could not be shown now, as while its computer is away.
        let now = Instant::now();
        let again = self.next_again(Ask::Secret);
        let again = again.map(|at| if at <= now { now + retry() } else { at });
        let failed = failed.then(|| now + retry());
        let earlier = self.secrets.again_at.into_iter();
        self.secrets.again_at = earlier.chain(again).chain(failed).min();
    }

    /// How a request this card showed ended elsewhere: allowed as a grant
    /// shows it, expired, or closed.
    fn ended(
        &mut self,
        card: &SecretMenu,
        now: u64,
        grants: &mut Option<Vec<contract::Grant>>,
    ) -> wire::SecretDecision {
        let grants = grants.get_or_insert_with(|| {
            self.control
                .call(contract::SECRET_GRANTS, json!({}))
                .ok()
                .and_then(|value| serde_json::from_value::<contract::GrantsAnswer>(value).ok())
                .map(|answer| answer.grants)
                .unwrap_or_default()
        });
        if let Some(grant) = grants.iter().find(|grant| grant.request == card.request) {
            return wire::SecretDecision {
                state: wire::SecretState::Allowed,
                scope: Some(wire_scope(grant.scope)),
                vault: (grant.access == Access::Save)
                    .then(|| grant.items.first().map(|item| shown(&item.vault, MAX_NAME)))
                    .flatten(),
            };
        }
        decision(if card.expires_ms <= now {
            wire::SecretState::Expired
        } else {
            wire::SecretState::Closed
        })
    }

    /// The card in place, its workers and its buttons as `request` says now.
    fn restate_secret(&mut self, card: &SecretMenu, request: &SecretRequest) {
        let Ok(token) = token() else {
            return;
        };
        let part = self
            .secret_parts(request, &token, None, false)
            .ok()
            .filter(|parts| parts.len() == 1)
            .and_then(|mut parts| parts.pop());
        let also = ids(request).skip(1).cloned().collect();
        self.edit_secret(card, part, |kept| {
            kept.token = token;
            kept.request.clone_from(&request.id);
            kept.also = also;
            kept.now = Shows::Card;
        });
    }

    /// Hides the card while `names`, its workers, can't be reached: the apps drop a
    /// message without content, and count it nowhere; a chat service says why.
    fn hide_secret(&mut self, card: &SecretMenu, names: &str) {
        let Ok(token) = token() else {
            return;
        };
        let part = if self.transport.capabilities().secret_cards {
            Some(Rendered {
                payload: json!({"text": ""}),
            })
        } else {
            let mut text = StyledText::default();
            text.push("A request from ");
            text.push_code(names);
            text.push(", which can't be reached now. It comes back here once it can.");
            let parts = self.transport.render_styled(&text).ok();
            parts.and_then(|mut parts| parts.pop())
        };
        self.edit_secret(card, part, |kept| {
            // The buttons of before decide nothing.
            kept.token = token;
            kept.now = Shows::Away;
        });
    }

    /// Edits the card's message to `part`, and then the card, saved as unsure until
    /// the edit is known to have arrived. Tried again after a while; a message that is gone takes its card along, so a new one can come.
    fn edit_secret(
        &mut self,
        card: &SecretMenu,
        part: Option<Rendered>,
        change: impl FnOnce(&mut SecretMenu),
    ) {
        let mut cards = self.state.secret_cards.iter_mut();
        if let Some(kept) = cards.find(|kept| kept.token == card.token) {
            kept.now = Shows::Unsure;
        }
        let _ = self.save();
        let edited = part.and_then(|part| {
            let transport = self.effect_or_skip()?;
            Some(transport.edit(&card.destination, &card.message, &part))
        });
        let mut cards = self.state.secret_cards.iter_mut();
        match edited {
            Some(Ok(())) => {
                if let Some(kept) = cards.find(|kept| kept.token == card.token) {
                    change(kept);
                }
            }
            Some(Err(error)) if error.is::<crate::MessageGone>() => {
                (self.state.secret_cards).retain(|kept| kept.token != card.token);
            }
            _ => {
                self.secrets.due = true;
                self.secrets.retry_at = Some(Instant::now() + retry());
            }
        }
    }

    fn show_secret(&mut self, request: &SecretRequest) -> Result<()> {
        let topic = match &request.requester {
            Actor::Agent(agent) => self.state.topics.iter().rev().find(|topic| {
                topic.conversation_key == agent.conversation_key
                    && !topic.deleted
                    && !topic.superseded
            }),
            Actor::Worker { .. } => None,
            _ => return Ok(()),
        };
        let destination = topic
            .and_then(|topic| topic.destination.clone())
            .or_else(|| self.transport.root_chat());
        let Some(destination) = destination else {
            return Ok(());
        };
        if self.waits_again(Ask::Secret, &destination, &request.id)
            && !self.due_again(Ask::Secret, &destination, &request.id)
        {
            return Ok(());
        }
        let again = self.asking(Ask::Secret, &destination, &request.id)?;
        let token = token()?;
        let parts = self.secret_parts(request, &token, None, again)?;
        // Only the owner answers it: it sounds even in a muted chat.
        self.transport.unrecorded().set_alerting(true);
        let sent = self.say_card(&destination, &parts);
        self.transport.unrecorded().set_alerting(false);
        let Some(message) = sent? else {
            return Ok(());
        };
        self.state.secret_cards.push(SecretMenu {
            request: request.id.clone(),
            also: ids(request).skip(1).cloned().collect(),
            destination: destination.clone(),
            message,
            token,
            expires_ms: request.expires_ms,
            now: Shows::Card,
        });
        // In whichever chat an earlier card of it went.
        self.secrets_open(|id| id != request.id);
        self.save()
    }

    /// The card as this transport shows it: open with its buttons, or
    /// settled with how it ended.
    fn secret_parts(
        &self,
        request: &SecretRequest,
        token: &str,
        decision: Option<&wire::SecretDecision>,
        again: bool,
    ) -> Result<Vec<Rendered>> {
        let minutes = contract::DEFAULT_PROJECT_MINUTES;
        let mut text = StyledText::default();
        if again {
            text.push(AGAIN);
        }
        push_card_text(&mut text, request, decision, now_ms());
        let card = wire_card(request, token, minutes, decision.cloned())
            .context("A secret request names nobody")?;
        let mut parts = self.transport.render_styled(&text)?;
        let last = parts.last_mut().context("Secret card has no text")?;
        if decision.is_none() {
            last.payload["reply_markup"] = json!({"inline_keyboard": [
                card.choices.iter()
                    .map(|choice| json!({"text": choice.label, "callback_data": choice.data}))
                    .collect::<Vec<_>>(),
                [{"text": "Deny", "callback_data": card.deny}],
            ]});
        }
        if self.transport.capabilities().secret_cards {
            last.payload["secret"] = serde_json::to_value(&card)?;
        }
        Ok(parts)
    }

    /// Shows how the card's request ended in place of its buttons; best
    /// effort, never retried. Forgotten first.
    fn settle_secret(&mut self, card: &SecretMenu, decision: wire::SecretDecision) {
        self.state
            .secret_cards
            .retain(|kept| kept.token != card.token);
        let _ = self.save();
        // One the transport lost, as in a restart, only loses its buttons on the devices.
        let lost = self
            .transport
            .shows_message(&card.destination, &card.message)
            == Some(false);
        let edited = self
            .secrets
            .open
            .get(&card.request)
            .filter(|_| !lost)
            .and_then(|request| {
                self.secret_parts(request, &card.token, Some(&decision), false)
                    .ok()
            })
            .filter(|parts| parts.len() == 1)
            .and_then(|mut parts| parts.pop());
        let shown = edited.is_some_and(|part| {
            self.effect_or_skip().is_some_and(|transport| {
                transport
                    .edit(&card.destination, &card.message, &part)
                    .is_ok()
            })
        });
        if !shown && let Some(transport) = self.effect_or_skip() {
            let _ = transport.clear_keyboard(&card.destination, &card.message);
        }
    }

    /// A press found the card's workers, `names`, out of reach: it is hidden, and read
    /// again, as one that still answers brings it back.
    fn found_away(&mut self, update: &Incoming, card: &SecretMenu, names: &str) -> Result<()> {
        self.callback_refusal(
            update,
            &format!(
                "{names} can't be reached now. Nothing was decided; the request comes back once it can."
            ),
        );
        self.hide_secret(card, names);
        self.secrets.due = true;
        self.save()
    }

    /// The owner's press on a card: answers its request once, with the vault
    /// the owner saw picked for a save.
    pub(super) fn secret_callback(&mut self, update: &Incoming) -> Result<()> {
        const GONE: &str = "This request is no longer open. Nothing was decided.";
        let callback = update.callback.as_ref().context("Missing secret press")?;
        let fields: Vec<&str> = callback.data.split(':').collect();
        let (token, action, vault) = match fields.as_slice() {
            ["k", token, action] => (*token, *action, None),
            ["k", token, action, index] => match index.parse::<usize>() {
                Ok(index) => (*token, *action, Some(index)),
                Err(_) => {
                    self.callback_refusal(update, "Unknown control. Nothing was decided.");
                    return Ok(());
                }
            },
            _ => {
                self.callback_refusal(update, "Unknown control. Nothing was decided.");
                return Ok(());
            }
        };
        let Some(card) = self
            .state
            .secret_cards
            .iter()
            .find(|card| {
                card.token == token
                    && card.destination == update.destination
                    && card.message == callback.message_id
            })
            .cloned()
        else {
            let shown =
                (self.state.secret_cards.iter()).any(|card| card.destination == update.destination);
            let again = self.any_unseen(Ask::Secret, &update.destination);
            self.callback_refusal(update, if shown || again { OLDER } else { GONE });
            return Ok(());
        };
        // One for several workers is asked of each.
        let only = card.also.is_empty().then_some(&*card.request);
        let request = match self.read_secret_requests(only) {
            Read::Requests(answer) => {
                let silent = silent_names(&card, &answer);
                let open = (answer.requests.iter())
                    .find(|request| card.shows(request))
                    .map(|request| only_shown(request.clone(), &card))
                    .map(|request| {
                        let kept = self.secrets.open.get(&card.request);
                        let absent = absent(&card, &request, kept, &answer);
                        (request, absent)
                    });
                if open.is_none() && card.expires_ms > now_ms() && !silent.is_empty() {
                    return self.found_away(update, &card, &silent);
                }
                open
            }
            Read::Off => None,
            Read::Failed => {
                self.callback_refusal(
                    update,
                    "Vendetta could not be reached. Nothing was decided.",
                );
                return Ok(());
            }
        };
        let Some((request, absent)) = request else {
            let decision = self.ended(&card, now_ms(), &mut None);
            self.settle_secret(&card, decision);
            self.callback_refusal(update, GONE);
            return Ok(());
        };
        self.secrets
            .open
            .insert(card.request.clone(), request.clone());
        let allow = action != "deny";
        let scope = if allow {
            match scope_named(action).filter(|scope| request.scopes.contains(scope)) {
                Some(scope) => Some(scope),
                None => {
                    self.callback_refusal(
                        update,
                        "That choice is no longer offered. Nothing was decided.",
                    );
                    return Ok(());
                }
            }
        } else {
            None
        };
        // A save goes to the vault the owner saw picked, else the agent's.
        let vaults = request
            .save
            .as_ref()
            .map(offered_vaults)
            .unwrap_or_default();
        let picked = match vault {
            Some(index) if allow => match vaults.get(index) {
                Some(vault) => Some(vault.clone()),
                None => {
                    self.callback_refusal(
                        update,
                        "That vault is no longer offered. Nothing was decided.",
                    );
                    return Ok(());
                }
            },
            Some(_) => None,
            None => None,
        };
        // An ask is answered with what the owner typed, which only its choice carries.
        let value = match (&update.secret_value, request.access) {
            (Some(_), _) if !allow || request.access != Access::Ask => {
                self.callback_refusal(update, "Only an ask takes a value. Nothing was decided.");
                return Ok(());
            }
            (None, Access::Ask) if allow => {
                self.callback_refusal(update, "Type the value first. Nothing was sent.");
                return Ok(());
            }
            (value, _) => value.clone(),
        };
        // Forgotten before the answer goes out: it is never replayed.
        self.state
            .secret_cards
            .retain(|kept| kept.token != card.token);
        self.save()?;
        let minutes = contract::DEFAULT_PROJECT_MINUTES;
        let args = DecideArgs {
            request: request.id.clone(),
            allow,
            scope,
            minutes: (scope == Some(Scope::Project)).then_some(minutes),
            vault: picked.as_ref().map(|vault| vault.id.clone()),
            value,
            also: ids(&request).skip(1).cloned().collect(),
        };
        self.active()?;
        let answer = self
            .control
            .call(contract::SECRET_DECIDE, serde_json::to_value(&args)?);
        // Another worker may have taken a minute over it.
        self.beat();
        // Refused before it left: the request is as open as it was.
        if answer.as_ref().err().is_some_and(unreachable) {
            self.state.secret_cards.push(card.clone());
            return self.found_away(update, &card, &runs_on(&request));
        }
        if let Some(why) = answer.as_ref().err().and_then(unsent) {
            self.state.secret_cards.push(card);
            self.save()?;
            self.callback_refusal(update, &why);
            return Ok(());
        }
        let expired = answer.as_ref().err().is_some_and(|error| {
            error
                .chain()
                .any(|cause| ErrorCode::of(&cause.to_string()) == Some(ErrorCode::Expired))
        });
        let decision = match &answer {
            Ok(_) if allow => wire::SecretDecision {
                state: wire::SecretState::Allowed,
                scope: scope.map(wire_scope),
                vault: request
                    .save
                    .as_ref()
                    .map(|save| shown(&picked.as_ref().unwrap_or(&save.vault).name, MAX_NAME)),
            },
            Ok(_) => decision(wire::SecretState::Denied),
            Err(_) if expired => decision(wire::SecretState::Expired),
            Err(_) => decision(wire::SecretState::Closed),
        };
        self.settle_secret(&card, decision.clone());
        let mut said = StyledText::default();
        outcome(&decision, request.access, is_command(&request), &mut said);
        match answer {
            Ok(answer) => {
                let answer: contract::DecideAnswer =
                    serde_json::from_value(answer).unwrap_or_default();
                let mut missed = missed(&request, &answer.missed);
                missed.extend(absent);
                if !missed.is_empty() {
                    // Open there still: it gets a card of its own.
                    self.secrets.due = true;
                    said.push(&format!(
                        " Not on {}, which gets its own card while it waits there.",
                        missed.join(", ")
                    ));
                }
                self.callback_notice(update, &said.text)
            }
            Err(_) if expired => {
                self.callback_refusal(update, "This request expired. Nothing was decided.")
            }
            Err(_) => {
                // Open still, it gets a card of its own, once its worker says so.
                self.secrets.due = true;
                self.callback_refusal(
                    update,
                    "The decision's outcome is unknown; check `vendetta secret requests` in a terminal.",
                )
            }
        }
        Ok(())
    }
}

/// `names`, for a sentence of at most 200 characters, as Telegram's answer to a press.
fn joined(names: &[String]) -> String {
    shown(&vendetta_kit::secret_card::computers(names), MAX_NAME)
}

/// The names of `card`'s workers that did not answer; empty when each did.
fn silent_names(card: &SecretMenu, answer: &contract::RequestsAnswer) -> String {
    let names: Vec<String> = (card.silent(answer))
        .map(|silent| shown(&silent.name, MAX_NAME))
        .collect();
    if names.is_empty() {
        return String::new();
    }
    joined(&names)
}

/// The workers `request` waits on, by name.
fn runs_on(request: &SecretRequest) -> String {
    let names = match &request.requester {
        Actor::Agent(agent) => agent.worker.iter().cloned().collect(),
        _ => computers(request),
    };
    if names.is_empty() {
        return "Its computer".into();
    }
    joined(&names)
}

/// `request` for the workers `card` named alone: one that came since the owner
/// read it is not decided by their press.
fn only_shown(mut request: SecretRequest, card: &SecretMenu) -> SecretRequest {
    let named = |id: &String| card.ids().any(|own| own == id);
    let first = named(&request.id);
    if let Actor::Worker { name, also } = &mut request.requester {
        also.retain(|other| named(&other.request));
        if !first && !also.is_empty() {
            let other = also.remove(0);
            request.id = other.request;
            *name = Some(other.name);
        }
    }
    request
}

/// Each worker `request` stands for: its own request there, and its name.
fn workers(request: &SecretRequest) -> impl Iterator<Item = (&String, String)> {
    let first = computers(request).into_iter().next();
    let first = first.unwrap_or_else(|| "this computer".into());
    let others = also(request).iter();
    std::iter::once((&request.id, first))
        .chain(others.map(|other| (&other.request, shown(&other.name, MAX_NAME))))
}

/// The names of the workers a decision for several did not reach.
fn missed(request: &SecretRequest, missed: &[contract::Missed]) -> Vec<String> {
    workers(request)
        .filter(|(id, _)| missed.iter().any(|missed| missed.request == **id))
        .map(|(_, name)| name)
        .collect()
}

/// The names of the workers `card` named that `request`, as read at the press, lacks:
/// from the request as the card showed it, `kept`, else as the read names a silent one.
fn absent(
    card: &SecretMenu,
    request: &SecretRequest,
    kept: Option<&SecretRequest>,
    answer: &contract::RequestsAnswer,
) -> Vec<String> {
    card.ids()
        .filter(|id| ids(request).all(|read| read != *id))
        .map(|id| {
            let named = kept.and_then(|kept| workers(kept).find(|(own, _)| *own == id));
            let silent = || Some(shown(&answer.silent(id)?.name, MAX_NAME));
            (named.map(|(_, name)| name))
                .or_else(silent)
                .unwrap_or_else(|| "a computer that no longer answers".into())
        })
        .collect()
}

/// The workers that raised `request` themselves, by name; none that has no name.
fn computers(request: &SecretRequest) -> Vec<String> {
    let names = request.requester.computers();
    names.iter().map(|name| shown(name, MAX_NAME)).collect()
}

/// Whether a decision failed as its worker could not be reached, before it was sent.
fn unreachable(error: &anyhow::Error) -> bool {
    let mut causes = error.chain().map(ToString::to_string);
    causes.any(|cause| cause.starts_with("worker_unreachable: "))
}

/// What to say of a decision that failed before anything was sent, when it did.
fn unsent(error: &anyhow::Error) -> Option<String> {
    error.chain().map(ToString::to_string).find_map(|cause| {
        (ErrorCode::of(&cause) == Some(ErrorCode::Unsealed)).then(|| {
            let (_, why) = cause.split_once(": ").unwrap_or_default();
            // Telegram's answer to a press is 200 characters at most.
            format!("Nothing was sent: {}.", shown(why, 170))
        })
    })
}

fn decision(state: wire::SecretState) -> wire::SecretDecision {
    wire::SecretDecision {
        state,
        scope: None,
        vault: None,
    }
}

fn wire_scope(scope: Scope) -> wire::SecretScope {
    match scope {
        Scope::Session => wire::SecretScope::Session,
        Scope::Once => wire::SecretScope::Once,
        Scope::Project => wire::SecretScope::Project,
        Scope::Always => wire::SecretScope::Always,
    }
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::Session => "session",
        Scope::Once => "once",
        Scope::Project => "project",
        Scope::Always => "always",
    }
}

fn scope_named(name: &str) -> Option<Scope> {
    [Scope::Session, Scope::Once, Scope::Project, Scope::Always]
        .into_iter()
        .find(|scope| scope_name(*scope) == name)
}

fn scope_label(scope: Scope, minutes: u32) -> String {
    match scope {
        Scope::Session => "This session".into(),
        Scope::Once => "Once".into(),
        Scope::Project if minutes.is_multiple_of(60) => format!("Project, {} h", minutes / 60),
        Scope::Project => format!("Project, {minutes} min"),
        Scope::Always => "Always".into(),
    }
}

/// The vaults a save's card offers: the agent's first, then the others the
/// worker lists, at most [`MAX_VAULTS`].
fn offered_vaults(save: &contract::SaveTarget) -> Vec<contract::VaultName> {
    let mut vaults = vec![save.vault.clone()];
    for vault in &save.vaults {
        if vaults.len() < MAX_VAULTS && !vaults.iter().any(|kept| kept.id == vault.id) {
            vaults.push(vault.clone());
        }
    }
    vaults
}

/// Text someone else wrote (the agent, its provider, or the password
/// manager), as a card shows it: one line, without control, direction, or
/// invisible characters, at most `max` characters.
pub(crate) fn shown(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut space = false;
    for character in text.chars() {
        if vendetta_kit::secret_card::hidden(character) {
            continue;
        }
        if character.is_whitespace() || character.is_control() {
            space = !out.is_empty();
            continue;
        }
        if count + usize::from(space) >= max {
            out.push('…');
            return out;
        }
        if space {
            out.push(' ');
            count += 1;
            space = false;
        }
        out.push(character);
        count += 1;
    }
    out
}

/// The agent, as the card's first line names it: its title quoted as its
/// own words, so a title such as "You" can't read as the owner, then its
/// provider, project, sandbox, worker when another than this one, and person.
fn who(agent: &contract::AgentRef, text: &mut StyledText) {
    match agent.title.as_deref().map(|title| shown(title, MAX_NAME)) {
        Some(title) if !title.is_empty() => {
            text.push("Agent “");
            text.push_code(&title);
            text.push("”");
        }
        _ => text.push("An agent"),
    }
    let mut first = true;
    let mut detail = |text: &mut StyledText, label: &str, value: &Option<String>| {
        let Some(value) = value.as_deref().map(|value| shown(value, MAX_NAME)) else {
            return;
        };
        if value.is_empty() {
            return;
        }
        text.push(if first { " (" } else { ", " });
        first = false;
        text.push(label);
        text.push_code(&value);
    };
    detail(text, "", &agent.provider);
    detail(text, "", &agent.project);
    detail(text, "sandbox ", &agent.sandbox);
    detail(text, "on ", &agent.worker);
    detail(text, "for ", &agent.person);
    if !first {
        text.push(")");
    }
}

/// The card in plain words: who asks for what, the agent's reason and
/// command (only while open), and when it expires or how it ended.
fn push_card_text(
    text: &mut StyledText,
    request: &SecretRequest,
    decision: Option<&wire::SecretDecision>,
    now: u64,
) {
    let raised = matches!(request.requester, Actor::Worker { .. });
    match &request.requester {
        Actor::Agent(agent) => who(agent, text),
        Actor::Worker { .. } => {
            text.push(&vendetta_kit::secret_card::computers(&computers(request)));
        }
        _ => text.push("An agent"),
    }
    let parts = |text: &mut StyledText, parts: &[(&str, &str)]| {
        for (index, (label, value)) in parts.iter().enumerate() {
            if index > 0 {
                text.push(" · ");
            }
            text.push(label);
            text.push_code(&shown(value, MAX_NAME));
        }
    };
    match (&request.ask, &request.confirm, &request.save) {
        (Some(ask), _, _) => {
            text.push(" asks you for a value: ");
            text.push_code(&shown(&ask.label, MAX_NAME));
            if let Some(origin) = &ask.origin {
                text.push("\nTo type into ");
                text.push_code(&shown(origin, MAX_NAME));
            }
        }
        (_, Some(confirm), _) => {
            let several = raised && !also(request).is_empty();
            text.push(if several { " ask" } else { " asks" });
            text.push(" you to confirm ");
            text.push(&shown(&confirm.title, MAX_NAME));
            for change in &confirm.changes {
                text.push("\n");
                text.push(&shown(&change.title, MAX_CHANGE_TITLE));
                text.push(": ");
                text.push(&shown(&change.detail, MAX_WORDS));
            }
        }
        (_, _, Some(save)) => {
            text.push(" asks to save a secret\n");
            parts(
                text,
                &[
                    ("", &save.title),
                    ("", &save.fields.join(", ")),
                    ("to ", &save.vault.name),
                    ("", &save.provider),
                ],
            );
        }
        (None, None, None) => {
            text.push(" asks for a secret");
            for item in &request.items {
                text.push("\n");
                parts(
                    text,
                    &[
                        ("", &item.title),
                        ("", &item.field),
                        ("", &item.vault),
                        ("", &item.provider),
                    ],
                );
            }
        }
    }
    if let Some(reason) = request
        .reason
        .as_deref()
        .map(|reason| shown(reason, MAX_WORDS))
        && !reason.is_empty()
    {
        text.push("\nReason, in the agent's words: ");
        text.push_code(&reason);
    }
    if decision.is_none()
        && let Some(command) = request
            .command
            .as_deref()
            .map(|command| shown(command, MAX_WORDS))
        && !command.is_empty()
    {
        text.push("\nCommand, in the agent's words: ");
        text.push_code(&command);
    }
    text.push("\n");
    match decision {
        Some(decision) => outcome(decision, request.access, is_command(request), text),
        None if request.expires_ms >= contract::UNTIL_DECIDED_MS => {
            text.push("It waits until you decide.");
        }
        None => {
            let left = request
                .expires_ms
                .saturating_sub(now)
                .div_ceil(60_000)
                .max(1);
            text.push(&format!(
                "Expires in {left} minute{}.",
                if left == 1 { "" } else { "s" }
            ));
        }
    }
}

/// Whether the request asks the owner to run a command.
fn is_command(request: &SecretRequest) -> bool {
    request
        .confirm
        .as_ref()
        .is_some_and(|confirm| confirm.subject == ConfirmSubject::Command)
}

/// How a card's request ended, as one sentence.
fn outcome(decision: &wire::SecretDecision, access: Access, command: bool, text: &mut StyledText) {
    let allowed = match decision.state {
        wire::SecretState::Allowed if access == Access::Ask => "Sent",
        wire::SecretState::Allowed if access == Access::Confirm && command => "Allowed",
        wire::SecretState::Allowed if access == Access::Confirm => "Confirmed",
        wire::SecretState::Allowed => match decision.scope {
            Some(wire::SecretScope::Session) => "Allowed for this session",
            Some(wire::SecretScope::Once) => "Allowed once",
            Some(wire::SecretScope::Project) => "Allowed for the project",
            Some(wire::SecretScope::Always) => "Always allowed in the project",
            None => "Allowed",
        },
        wire::SecretState::Denied => return text.push("Denied."),
        wire::SecretState::Expired => return text.push("Expired undecided."),
        wire::SecretState::Closed => return text.push("Answered elsewhere, or ended."),
    };
    text.push(allowed);
    if let Some(vault) = &decision.vault {
        text.push(", saved to ");
        text.push_code(vault);
    }
    text.push(".");
}

/// The card's `secret` for the app, its fields as the text shows them.
fn wire_card(
    request: &SecretRequest,
    token: &str,
    minutes: u32,
    decision: Option<wire::SecretDecision>,
) -> Option<wire::SecretCard> {
    let name = |value: &Option<String>| value.as_deref().map(|value| shown(value, MAX_NAME));
    let requester = match &request.requester {
        Actor::Agent(agent) => wire::SecretRequester {
            name: name(&agent.title).unwrap_or_default(),
            provider: name(&agent.provider),
            project: name(&agent.project),
            sandbox: name(&agent.sandbox),
            worker: name(&agent.worker),
            person: name(&agent.person),
            computers: None,
        },
        Actor::Worker { .. } => wire::SecretRequester {
            computers: Some(computers(request)),
            ..Default::default()
        },
        _ => return None,
    };
    Some(wire::SecretCard {
        request: request.id.clone(),
        access: match request.access {
            Access::Read => wire::SecretAccess::Read,
            Access::Save => wire::SecretAccess::Save,
            Access::Ask => wire::SecretAccess::Ask,
            Access::Confirm => wire::SecretAccess::Confirm,
        },
        requester,
        items: request
            .items
            .iter()
            .map(|item| wire::SecretItem {
                reference: shown(&item.reference.to_string(), 1024),
                provider: shown(&item.provider, MAX_NAME),
                vault: shown(&item.vault, MAX_NAME),
                title: shown(&item.title, MAX_NAME),
                kind: shown(&item.kind, MAX_NAME),
                field: shown(&item.field, MAX_NAME),
            })
            .collect(),
        save: request.save.as_ref().map(|save| wire::SecretSave {
            provider: shown(&save.provider, MAX_NAME),
            title: shown(&save.title, MAX_NAME),
            fields: save
                .fields
                .iter()
                .map(|field| shown(field, MAX_NAME))
                .collect(),
            vault: save.vault.id.clone(),
            vaults: offered_vaults(save)
                .into_iter()
                .map(|vault| wire::SecretVault {
                    id: vault.id,
                    name: shown(&vault.name, MAX_NAME),
                })
                .collect(),
        }),
        ask: request.ask.as_ref().map(|ask| wire::SecretAsk {
            label: shown(&ask.label, MAX_NAME),
            origin: ask.origin.as_deref().map(|origin| shown(origin, MAX_NAME)),
        }),
        confirm: request.confirm.as_ref().map(|confirm| wire::SecretConfirm {
            command: confirm.subject == ConfirmSubject::Command,
            title: shown(&confirm.title, MAX_NAME),
            changes: confirm
                .changes
                .iter()
                .map(|change| wire::SecretChange {
                    title: shown(&change.title, MAX_CHANGE_TITLE),
                    detail: shown(&change.detail, MAX_WORDS),
                })
                .collect(),
        }),
        reason: request
            .reason
            .as_deref()
            .map(|reason| shown(reason, MAX_WORDS))
            .filter(|reason| !reason.is_empty()),
        command: request
            .command
            .as_deref()
            .filter(|_| decision.is_none())
            .map(|command| shown(command, MAX_WORDS))
            .filter(|command| !command.is_empty()),
        expires_ms: (request.expires_ms < contract::UNTIL_DECIDED_MS)
            .then(|| i64::try_from(request.expires_ms).unwrap_or(i64::MAX)),
        choices: request
            .scopes
            .iter()
            .map(|scope| wire::SecretChoice {
                scope: wire_scope(*scope),
                label: match request.access {
                    Access::Ask => "Send".to_owned(),
                    Access::Confirm if is_command(request) => "Allow".to_owned(),
                    Access::Confirm => "Confirm".to_owned(),
                    _ => scope_label(*scope, minutes),
                },
                data: format!("k:{token}:{}", scope_name(*scope)),
            })
            .collect(),
        deny: format!("k:{token}:deny"),
        decision,
    })
}

#[cfg(test)]
#[path = "secrets/tests.rs"]
pub(super) mod tests;
