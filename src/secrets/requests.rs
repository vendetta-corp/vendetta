//! Approval requests, in the worker's memory only: a worker restart ends
//! them, and their callers get `secrets_expired`. A decided or expired
//! request stays a while, so a caller asking again with its id learns what
//! became of it.

use std::{
    collections::BTreeMap,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{Described, GrantedBy, SecretRef, SecretRequest};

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

    pub(crate) fn get(&self, id: &str) -> Option<Open> {
        self.open.lock().unwrap().get(id).cloned()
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
        let mut open = self.open.lock().unwrap();
        let found = open.get_mut(id).filter(|open| open.decision.is_none())?;
        found.decision = Some(decision);
        found.settled_ms = Some(now_ms);
        let settled = found.clone();
        drop(open);
        self.changed.notify_all();
        Some(settled)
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
                expired.push(request.clone());
            }
        }
        open.retain(|_, request| request.settled_ms.is_none_or(|at| at + KEPT_MS > now_ms));
        drop(open);
        if !expired.is_empty() {
            self.changed.notify_all();
        }
        expired
    }

    /// Waits until `id` is settled, `until`, or `stop`: its decision, if any.
    pub(crate) fn wait(&self, id: &str, until: Instant, stop: &AtomicBool) -> Option<Decision> {
        let mut open = self.open.lock().unwrap();
        loop {
            match open.get(id) {
                None => return Some(Decision::Expired),
                Some(found) if found.decision.is_some() => return found.decision.clone(),
                Some(_) => {}
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || stop.load(Ordering::Acquire) {
                return None;
            }
            open = self.changed.wait_timeout(open, left.min(LOOK)).unwrap().0;
        }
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
                reason: None,
                command: None,
                scopes: vec![Scope::Session],
            },
            items: Vec::new(),
            decision: None,
            settled_ms: None,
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
            std::thread::spawn(move || {
                requests.wait(
                    "a",
                    Instant::now() + Duration::from_secs(5),
                    &AtomicBool::new(false),
                )
            })
        };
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
