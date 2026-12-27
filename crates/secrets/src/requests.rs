//! Approval requests, in the worker's memory only: a worker restart ends
//! them, and their callers get `secrets_expired`. A decided or expired
//! request stays a while, so a caller asking again with its id learns what
//! became of it.

use std::collections::BTreeMap as Fields;
use std::{
    collections::BTreeMap,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    Actor, ConfirmSubject, Described, GrantedBy, SecretRef, SecretRequest, SecretValue, VaultName,
};

use vendetta_protocol::secrets::ANSWER_KEPT_MS;

/// How long a decided or expired request is kept for its caller.
const KEPT_MS: u64 = vendetta_protocol::secrets::REQUEST_LIFETIME_MS;
/// How often a waiting call checks whether its caller went.
const LOOK: Duration = Duration::from_millis(200);

/// A reference as its provider resolved it.
#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub reference: SecretRef,
    pub described: Described,
}

impl Resolved {
    pub(crate) fn scheme(&self) -> &str {
        self.reference.scheme()
    }
}

/// A save's values, held while the owner decides: memory only, dropped
/// when the request ends. No fields: the owner decides ahead of the command
/// that mints them. `SecretValue`'s `Debug` shows only lengths.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub fields: Fields<String, SecretValue>,
    pub username: Option<String>,
    pub urls: Vec<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Allowed(GrantedBy),
    Denied,
    Expired,
}

#[derive(Clone, Debug)]
pub(crate) struct Open {
    pub request: SecretRequest,
    pub items: Vec<Resolved>,
    pub decision: Option<Decision>,
    /// When it was decided or expired.
    pub settled_ms: Option<u64>,
    /// A save's values until it is saved, denied, or expired.
    pub held: Option<Held>,
    /// A save's vault, as the owner picked it.
    pub vault: Option<VaultName>,
    /// An ask's answer until its agent takes it, it is denied, or
    /// [`ANSWER_KEPT_MS`] after the owner gave it.
    pub answer: Option<SecretValue>,
    /// Its answer is on its way to a call, which may still miss it.
    pub handing: bool,
    /// The whole command its values go to, hashed: the card shows only its start.
    pub command: Option<[u8; 32]>,
    /// Calls waiting on it now: a decision with none gets the agent a notice.
    pub waiting: usize,
    /// Whether the call [`Requests::add`] gave this copy is in `waiting` already.
    pub counted: bool,
    /// It was decided while a call that had gone still counted as waiting.
    pub unheard: bool,
    /// A once decision, or an ask's answer, was used.
    pub used: bool,
    /// The requests whose failed saves' values this card took.
    pub from: Vec<String>,
}

/// How long a call waits for an answer on its way to another: longer than one try takes.
const HANDING: Duration = Duration::from_secs(12);

/// What [`Requests::hand_answer`] finds.
pub(crate) enum Answer {
    Value(SecretValue),
    /// Another call may be getting it.
    Handing,
    /// A call had it.
    Used,
    /// Nobody took it in time.
    Gone,
}

/// The least time a card has left for a repeat to wait on it, not on one of its own.
const JOIN_LEFT_MS: u64 = 2 * 60 * 1000;

impl Open {
    /// `request`, undecided, with nothing held for it.
    pub(crate) fn of(request: SecretRequest) -> Self {
        Self {
            request,
            items: Vec::new(),
            decision: None,
            settled_ms: None,
            held: None,
            vault: None,
            answer: None,
            handing: false,
            command: None,
            waiting: 0,
            counted: false,
            unheard: false,
            used: false,
            from: Vec::new(),
        }
    }

    /// Whether the call opening `new` can wait on this card: nothing else would get
    /// what the owner gives it, and the owner has time to answer.
    fn takes(&self, new: &Self) -> bool {
        // A config's confirmation gives a call nothing: any number can wait on it.
        let gives = self
            .request
            .confirm
            .as_ref()
            .is_none_or(|confirm| confirm.subject == ConfirmSubject::Command);
        self.repeats(new)
            && (self.waiting == 0 || !gives)
            && self.request.expires_ms >= new.request.at_ms + JOIN_LEFT_MS
    }

    /// Whether `other` would show the owner this very card, for the same requester
    /// and whole command and, of a save, with the same values.
    fn repeats(&self, other: &Self) -> bool {
        let shown = |open: &Self| SecretRequest {
            id: String::new(),
            at_ms: 0,
            expires_ms: 0,
            requester: Actor::Owner,
            ..open.request.clone()
        };
        let same = match (&self.request.requester, &other.request.requester) {
            // Its title may change meanwhile; a grant for its project may not.
            (Actor::Agent(a), Actor::Agent(b)) => {
                a.conversation_key == b.conversation_key && a.project == b.project
            }
            // An agent waits on the card its worker raised of the same.
            (Actor::Worker { .. }, Actor::Agent(_)) => true,
            (a, b) => a == b,
        };
        same && self.command == other.command
            && self.held == other.held
            && shown(self) == shown(other)
    }
}

/// What became of a request to be opened: the card its call waits on, counted there.
pub(crate) enum Added {
    New(Box<Open>),
    /// It repeats this one, still undecided.
    Again(Box<Open>),
    /// Too many wait for the owner already.
    Full,
}

/// How many failed saves' values are kept for one requester, a sandbox's agents
/// together: which of them asks is the sandbox's word.
pub(crate) const KEPT_MOST: usize = 16;
/// How many are kept in all, each within a save's bounds: some 9 MiB.
pub(crate) const KEPT_TOTAL: usize = 64;

/// How many cards wait for the owner for one requester, a sandbox's agents together
/// as in [`KEPT_MOST`].
pub(crate) const OPEN_MOST: usize = 16;
/// How many of agents' wait in all; a save's hold its values, as [`KEPT_TOTAL`] bounds.
/// The owner's own terminal is outside it: agents never keep the owner from asking.
pub const OPEN_TOTAL: usize = 64;

/// A failed save's values, for whoever asked to save them.
struct Unsaved {
    requester: Actor,
    /// `None` while a call saves them again: the place is theirs meanwhile.
    held: Option<Held>,
    expires_ms: u64,
}

/// Whether `a` and `b` share one limit of open cards and of kept values.
fn together(a: &Actor, b: &Actor) -> bool {
    match (a, b) {
        (Actor::Agent(a), Actor::Agent(b)) if a.sandbox.is_some() => a.sandbox == b.sandbox,
        (Actor::Agent(a), Actor::Agent(b)) => a.conversation_key == b.conversation_key,
        (a, b) => a == b,
    }
}

#[derive(Default)]
pub(crate) struct Requests {
    open: Mutex<BTreeMap<String, Open>>,
    changed: Condvar,
    /// Values whose save failed, by the request that saves them: memory only.
    unsaved: Mutex<BTreeMap<String, Unsaved>>,
}

impl Requests {
    /// Keeps a failed save's values for `requester` as `id`, as long as a
    /// request lives; false when it has too many kept already.
    pub(crate) fn keep(&self, id: &str, requester: Actor, held: Held, now_ms: u64) -> bool {
        let mut unsaved = self.unsaved.lock().unwrap();
        unsaved.retain(|_, kept| kept.expires_ms > now_ms);
        let theirs = unsaved
            .values()
            .filter(|kept| together(&requester, &kept.requester));
        if !unsaved.contains_key(id) && (theirs.count() >= KEPT_MOST || unsaved.len() >= KEPT_TOTAL)
        {
            return false;
        }
        unsaved.insert(
            id.to_owned(),
            Unsaved {
                requester,
                held: Some(held),
                expires_ms: now_ms + KEPT_MS,
            },
        );
        true
    }

    /// Who the values kept as `id` are for, and their fields' names, if any are.
    pub(crate) fn kept_for(&self, id: &str, now_ms: u64) -> Option<(Actor, Vec<String>)> {
        let unsaved = self.unsaved.lock().unwrap();
        let kept = unsaved.get(id).filter(|kept| kept.expires_ms > now_ms)?;
        let held = kept.held.as_ref()?;
        Some((
            kept.requester.clone(),
            held.fields.keys().cloned().collect(),
        ))
    }

    /// The values kept as `id`, taken to be saved again: [`Self::keep`] puts them
    /// back, [`Self::forget_kept`] ends them.
    pub(crate) fn take_kept(&self, id: &str, now_ms: u64) -> Option<Held> {
        let mut unsaved = self.unsaved.lock().unwrap();
        let kept = unsaved.get_mut(id)?;
        kept.expires_ms = now_ms + KEPT_MS;
        kept.held.take()
    }

    /// The values kept as `from` are on the card `to` now.
    pub(crate) fn moved(&self, from: String, to: &str) {
        if let Some(open) = self.open.lock().unwrap().get_mut(to) {
            open.from.push(from);
        }
    }

    /// The card that took the values once kept as `id`.
    pub(crate) fn moved_to(&self, id: &str) -> Option<SecretRequest> {
        let open = self.open.lock().unwrap();
        let mut cards = open.values();
        let card = cards.find(|open| open.from.iter().any(|from| from == id))?;
        Some(card.request.clone())
    }

    pub(crate) fn forget_kept(&self, id: &str) {
        self.unsaved.lock().unwrap().remove(id);
    }

    /// Agents whose provider named their conversation keep their requests and their
    /// failed saves' values; whether any request moved.
    pub(crate) fn rename(&self, pairs: &[(String, String)]) -> bool {
        let moved = |requester: &mut Actor| {
            let Actor::Agent(agent) = requester else {
                return false;
            };
            let to = pairs
                .iter()
                .find(|(from, to)| *from == agent.conversation_key && from != to);
            if let Some((_, to)) = to {
                agent.conversation_key.clone_from(to);
            }
            to.is_some()
        };
        for kept in self.unsaved.lock().unwrap().values_mut() {
            moved(&mut kept.requester);
        }
        let mut any = false;
        for open in self.open.lock().unwrap().values_mut() {
            any |= moved(&mut open.request.requester);
        }
        any
    }

    /// Opens a request, unless its call can wait on one still open, or its requester,
    /// or all agents together, have too many open. The call counts as waiting from here
    /// on, so no other joins it before [`Self::wait`].
    pub(crate) fn add(&self, new: Open) -> Added {
        let mut open = self.open.lock().unwrap();
        let joined = |open: &mut Open| {
            open.waiting += 1;
            Box::new(Open {
                counted: true,
                ..open.clone()
            })
        };
        if let Some(same) = open
            .values_mut()
            .find(|open| open.decision.is_none() && open.takes(&new))
        {
            return Added::Again(joined(same));
        }
        let waiting = || {
            open.values().filter(|open| {
                open.decision.is_none() && open.request.expires_ms > new.request.at_ms
            })
        };
        let requester = &new.request.requester;
        let theirs = waiting().filter(|open| together(requester, &open.request.requester));
        let agents = waiting()
            .filter(|open| !matches!(open.request.requester, Actor::Owner | Actor::Worker { .. }));
        if theirs.count() >= OPEN_MOST
            || (*requester != Actor::Owner && agents.count() >= OPEN_TOTAL)
        {
            return Added::Full;
        }
        Added::New(joined(open.entry(new.request.id.clone()).or_insert(new)))
    }

    /// Puts up the worker's own card, outside what agents may have open; false
    /// while it is up already.
    pub(crate) fn raise(&self, new: Open) -> bool {
        let mut open = self.open.lock().unwrap();
        let id = new.request.id.clone();
        let up = open.get(&id).is_some_and(|open| open.decision.is_none());
        if !up {
            open.insert(id, new);
        }
        !up
    }

    /// Moves the end of an open request.
    #[cfg(test)]
    pub(crate) fn ends(&self, id: &str, at_ms: u64) {
        let mut open = self.open.lock().unwrap();
        open.get_mut(id).unwrap().request.expires_ms = at_ms;
    }

    /// A request as it stands, without an ask's answer, which only
    /// [`Self::hand_answer`] hands out.
    pub(crate) fn get(&self, id: &str) -> Option<Open> {
        let mut found = self.open.lock().unwrap().get(id).cloned()?;
        found.answer = None;
        Some(found)
    }

    /// The undecided ones, oldest first.
    pub(crate) fn undecided(&self) -> Vec<Open> {
        let mut open: Vec<Open> = self
            .open
            .lock()
            .unwrap()
            .values()
            .filter(|open| open.decision.is_none())
            .cloned()
            .collect();
        open.sort_by_key(|open| (open.request.at_ms, open.request.id.clone()));
        open
    }

    /// The saves whose values wait on their card, oldest first: undecided, or
    /// allowed and not taken yet.
    pub(crate) fn holding(&self, now_ms: u64) -> Vec<Open> {
        let mut open: Vec<Open> = self.open.lock().unwrap().values().cloned().collect();
        open.retain(|open| {
            let held = open.held.as_ref();
            held.is_some_and(|held| !held.fields.is_empty()) && open.request.expires_ms > now_ms
        });
        open.sort_by_key(|open| (open.request.at_ms, open.request.id.clone()));
        open
    }

    /// Settles an undecided request; `None` when there is none such.
    pub(crate) fn settle(&self, id: &str, decision: Decision, now_ms: u64) -> Option<Open> {
        self.settle_save(id, decision, now_ms, None)
    }

    /// As [`Self::settle`], with a save's vault as the owner picked it. A
    /// denied save's values go at once.
    pub(crate) fn settle_save(
        &self,
        id: &str,
        decision: Decision,
        now_ms: u64,
        vault: Option<VaultName>,
    ) -> Option<Open> {
        let mut open = self.open.lock().unwrap();
        let found = open.get_mut(id).filter(|open| open.decision.is_none())?;
        if !matches!(decision, Decision::Allowed(_)) {
            found.held = None;
            found.answer = None;
        }
        found.decision = Some(decision);
        found.settled_ms = Some(now_ms);
        found.vault = vault.or(found.vault.take());
        let settled = found.clone();
        drop(open);
        self.changed.notify_all();
        Some(settled)
    }

    /// Allows an ask with the owner's answer, held for its agent.
    pub(crate) fn settle_answer(
        &self,
        id: &str,
        granted: GrantedBy,
        now_ms: u64,
        answer: SecretValue,
    ) -> Option<Open> {
        let mut open = self.open.lock().unwrap();
        let found = open.get_mut(id).filter(|open| open.decision.is_none())?;
        found.decision = Some(Decision::Allowed(granted));
        found.settled_ms = Some(now_ms);
        found.answer = Some(answer);
        let mut settled = found.clone();
        settled.answer = None;
        drop(open);
        self.changed.notify_all();
        Some(settled)
    }

    /// An ask's answer, for one call at a time: the card keeps it, no longer than it
    /// would, until [`Self::handed`] says whether the call has it. One on its way to
    /// another call is waited for, at most [`HANDING`]; `mine`: to this one.
    pub(crate) fn hand_answer(&self, id: &str, mine: bool) -> Answer {
        let until = Instant::now() + HANDING;
        let mut open = self.open.lock().unwrap();
        loop {
            let Some(found) = open.get_mut(id) else {
                return Answer::Gone;
            };
            let Some(answer) = found.answer.clone() else {
                return if found.used {
                    Answer::Used
                } else {
                    Answer::Gone
                };
            };
            if mine || !found.handing {
                found.handing = true;
                return Answer::Value(answer);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Answer::Handing;
            }
            open = self.changed.wait_timeout(open, left).unwrap().0;
        }
    }

    /// Whether an ask's answer is on its card, free to be taken.
    pub(crate) fn answered(&self, id: &str) -> bool {
        let open = self.open.lock().unwrap();
        open.get(id)
            .is_some_and(|found| found.answer.is_some() && !found.handing)
    }

    /// Whether the call [`Self::hand_answer`] gave the answer has it.
    pub(crate) fn handed(&self, id: &str, taken: bool) {
        if let Some(found) = self.open.lock().unwrap().get_mut(id) {
            found.handing = false;
            if taken {
                found.answer = None;
                found.used = true;
            }
        }
        self.changed.notify_all();
    }

    /// A decision whose only call had gone, once: whether it was allowed.
    pub(crate) fn take_unheard(&self, id: &str) -> Option<(Open, bool)> {
        let mut open = self.open.lock().unwrap();
        let found = open.get_mut(id)?;
        if !std::mem::take(&mut found.unheard) {
            return None;
        }
        let allowed = matches!(found.decision, Some(Decision::Allowed(_)));
        let mut found = found.clone();
        found.answer = None;
        Some((found, allowed))
    }

    /// Expires the undecided ones past their time and forgets the settled
    /// ones kept long enough: the ones that expired now.
    pub(crate) fn expire(&self, now_ms: u64) -> Vec<Open> {
        self.unsaved
            .lock()
            .unwrap()
            .retain(|_, kept| kept.expires_ms > now_ms);
        let mut open = self.open.lock().unwrap();
        let mut expired = Vec::new();
        for request in open.values_mut() {
            if request.decision.is_none() && request.request.expires_ms <= now_ms {
                request.decision = Some(Decision::Expired);
                request.settled_ms = Some(now_ms);
                request.held = None;
                request.answer = None;
                expired.push(request.clone());
            }
        }
        open.retain(|_, request| request.settled_ms.is_none_or(|at| at + KEPT_MS > now_ms));
        // An allowed save nobody came back for keeps its values no longer
        // than the request would have lived; its grant ends one asked ahead.
        for request in open.values_mut() {
            let valued = request
                .held
                .as_ref()
                .is_some_and(|held| !held.fields.is_empty());
            if valued && request.request.expires_ms <= now_ms {
                request.held = None;
            }
            if request
                .settled_ms
                .is_some_and(|at| at + ANSWER_KEPT_MS <= now_ms)
            {
                request.answer = None;
            }
        }
        drop(open);
        if !expired.is_empty() {
            self.changed.notify_all();
        }
        expired
    }

    /// Marks an allowed request used: true the first time only.
    pub(crate) fn use_once(&self, id: &str) -> bool {
        let mut open = self.open.lock().unwrap();
        match open.get_mut(id) {
            Some(found) if !found.used => {
                found.used = true;
                true
            }
            _ => false,
        }
    }

    /// A save's values, taken once to be saved.
    pub(crate) fn take_held(&self, id: &str) -> Option<Held> {
        self.open.lock().unwrap().get_mut(id)?.held.take()
    }

    /// Waits until `id` is settled, `until`, or `stop`: its decision, if any. After
    /// `stop` there is none, though the owner just decided: nobody would hear it, so
    /// what they gave stays for the request's next call.
    /// `counted`: [`Self::add`] counted this call as waiting.
    pub(crate) fn wait(
        &self,
        id: &str,
        counted: bool,
        until: Instant,
        stop: &AtomicBool,
    ) -> Option<Decision> {
        let mut open = self.open.lock().unwrap();
        let mut undecided = false;
        if let Some(found) = open.get_mut(id) {
            undecided = found.decision.is_none();
            if !counted {
                found.waiting += 1;
            }
        }
        let decision = loop {
            match open.get(id) {
                None => break Some(Decision::Expired),
                Some(_) if stop.load(Ordering::Acquire) => break None,
                Some(found) if found.decision.is_some() => break found.decision.clone(),
                Some(_) => {}
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break None;
            }
            open = self.changed.wait_timeout(open, left.min(LOOK)).unwrap().0;
        };
        if let Some(found) = open.get_mut(id) {
            found.waiting = found.waiting.saturating_sub(1);
            found.unheard = undecided
                && decision.is_none()
                && found.waiting == 0
                && matches!(
                    found.decision,
                    Some(Decision::Allowed(_) | Decision::Denied)
                );
        }
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::secrets::{Access, Scope};

    fn open(id: &str, at_ms: u64) -> Open {
        Open {
            request: SecretRequest {
                id: id.into(),
                access: Access::Read,
                at_ms,
                expires_ms: at_ms + 100,
                requester: Actor::Owner,
                items: Vec::new(),
                save: None,
                ask: None,
                confirm: None,
                // Each its own card.
                reason: Some(id.into()),
                command: None,
                scopes: vec![Scope::Session],
            },
            items: Vec::new(),
            decision: None,
            settled_ms: None,
            held: None,
            vault: None,
            answer: None,
            handing: false,
            command: None,
            waiting: 0,
            counted: false,
            unheard: false,
            used: false,
            from: Vec::new(),
        }
    }

    /// Between having its card and waiting on it, a call is no less there.
    #[test]
    fn a_call_waits_on_its_card_from_the_moment_it_has_it() {
        let requests = Requests::default();
        let add = |id: &str| {
            let mut same = open("same", 10);
            same.request.id = id.into();
            same.request.expires_ms = 10 + KEPT_MS;
            requests.add(same)
        };
        assert!(matches!(add("a"), Added::New(_)));
        assert!(matches!(add("b"), Added::New(_)));
        // Its wait over, the next call has its card, and is there at once too.
        requests.wait("a", true, Instant::now(), &AtomicBool::new(false));
        assert!(matches!(add("c"), Added::Again(same) if same.request.id == "a"));
        assert!(matches!(add("d"), Added::New(_)));
    }

    #[test]
    fn a_decision_wakes_its_waiter_and_expiry_ends_the_rest() {
        let requests = std::sync::Arc::new(Requests::default());
        requests.add(open("a", 10));
        requests.add(open("b", 5));
        assert_eq!(
            requests
                .undecided()
                .iter()
                .map(|o| o.request.id.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        let waiter = {
            let requests = requests.clone();
            vendetta_instance::spawn(move || {
                requests.wait(
                    "a",
                    false,
                    Instant::now() + Duration::from_secs(5),
                    &AtomicBool::new(false),
                )
            })
        };
        // sleep-ok: lets the waiter start waiting first; it gets the decision either way.
        std::thread::sleep(Duration::from_millis(50));
        assert!(requests.settle("a", Decision::Denied, 20).is_some());
        assert!(requests.settle("a", Decision::Denied, 20).is_none());
        assert_eq!(waiter.join().unwrap(), Some(Decision::Denied));
        // b expires at 105; a, settled at 20, is forgotten after its keeping.
        let expired = requests.expire(105);
        assert_eq!(expired.len(), 1);
        assert_eq!(
            requests.wait("b", false, Instant::now(), &AtomicBool::new(false)),
            Some(Decision::Expired)
        );
        requests.expire(20 + KEPT_MS);
        assert!(requests.get("a").is_none());
        assert!(requests.get("b").is_some());
        // Undecided and out of time: no decision yet.
        requests.add(open("c", 1000));
        assert_eq!(
            requests.wait("c", false, Instant::now(), &AtomicBool::new(false)),
            None
        );
    }
}
