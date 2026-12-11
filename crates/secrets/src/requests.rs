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
    Described, GrantedBy, SecretRef, SecretRequest, SecretValue, VaultName,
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
/// when the request ends. `SecretValue`'s `Debug` shows only lengths.
#[derive(Clone, Debug, Default)]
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
    /// Calls waiting on it now: a decision with none gets the agent a notice.
    pub waiting: usize,
    /// A once decision was used.
    pub used: bool,
}

#[derive(Default)]
pub(crate) struct Requests {
    open: Mutex<BTreeMap<String, Open>>,
    changed: Condvar,
}

impl Requests {
    pub(crate) fn add(&self, open: Open) {
        self.open
            .lock()
            .unwrap()
            .insert(open.request.id.clone(), open);
    }

    /// A request as it stands, without an ask's answer, which only
    /// [`Self::take_answer`] hands out.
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

    /// An ask's answer, taken once.
    pub(crate) fn take_answer(&self, id: &str) -> Option<SecretValue> {
        self.open.lock().unwrap().get_mut(id)?.answer.take()
    }

    /// Expires the undecided ones past their time and forgets the settled
    /// ones kept long enough: the ones that expired now.
    pub(crate) fn expire(&self, now_ms: u64) -> Vec<Open> {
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
        // than the request would have lived.
        for request in open.values_mut() {
            if request.request.expires_ms <= now_ms {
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

    /// Waits until `id` is settled, `until`, or `stop`: its decision, if any.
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

    pub(crate) fn wait(&self, id: &str, until: Instant, stop: &AtomicBool) -> Option<Decision> {
        let mut open = self.open.lock().unwrap();
        if let Some(found) = open.get_mut(id) {
            found.waiting += 1;
        }
        let decision = loop {
            match open.get(id) {
                None => break Some(Decision::Expired),
                Some(found) if found.decision.is_some() => break found.decision.clone(),
                Some(_) => {}
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || stop.load(Ordering::Acquire) {
                break None;
            }
            open = self.changed.wait_timeout(open, left.min(LOOK)).unwrap().0;
        };
        if let Some(found) = open.get_mut(id) {
            found.waiting = found.waiting.saturating_sub(1);
        }
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::secrets::{Access, Actor, Scope};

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
                reason: None,
                command: None,
                scopes: vec![Scope::Session],
            },
            items: Vec::new(),
            decision: None,
            settled_ms: None,
            held: None,
            vault: None,
            answer: None,
            waiting: 0,
            used: false,
        }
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
            requests.wait("b", Instant::now(), &AtomicBool::new(false)),
            Some(Decision::Expired)
        );
        requests.expire(20 + KEPT_MS);
        assert!(requests.get("a").is_none());
        assert!(requests.get("b").is_some());
        // Undecided and out of time: no decision yet.
        requests.add(open("c", 1000));
        assert_eq!(
            requests.wait("c", Instant::now(), &AtomicBool::new(false)),
            None
        );
    }
}
