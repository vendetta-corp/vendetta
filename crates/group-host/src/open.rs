//! The calls to workers that nobody can say yet that they are over. The keeper waits for each only
//! so long, but one that its worker takes up very late may still do what it says: meanwhile its
//! member is asked nothing at another worker, where the same turn could be given once more.

use crate::{Groups, Home};
use serde_json::Value;
use std::{sync::mpsc, time::Duration};

/// How many calls to one worker are open at once, those among them that nobody waits for.
const CALLS: usize = 8;

/// The member a call is about: its group and its number.
pub(crate) type Of = (String, u32);

/// The open calls, each with its worker's name. One about no member tells the worker which groups
/// there are.
#[derive(Default)]
pub(crate) struct Open(Vec<(String, Option<Of>)>);

impl Open {
    /// Whether a call about this member is open at another worker than `line`.
    pub fn elsewhere(&self, line: &str, group: &str, no: u32) -> bool {
        let its = |of: &Of| of.0 == group && of.1 == no;
        let mut calls = self.0.iter();
        calls.any(|(at, of)| at != line && of.as_ref().is_some_and(its))
    }

    /// Whether `line` may still take up a list of the groups. A member that joins there before that
    /// would be put out by it, and its turn cancelled for good.
    pub fn lists(&self, line: &str) -> bool {
        self.0.iter().any(|(at, of)| at == line && of.is_none())
    }

    /// Whether a call about a member of `group` is open anywhere.
    pub fn is_about(&self, group: &str) -> bool {
        let of = self.0.iter().filter_map(|(_, of)| of.as_ref());
        of.into_iter().any(|of| of.0 == group)
    }

    fn begins(&mut self, line: &str, of: Option<Of>) -> bool {
        let there = self.0.iter().filter(|(at, _)| at == line).count();
        if there < CALLS {
            self.0.push((line.to_owned(), of));
        }
        there < CALLS
    }

    fn ends(&mut self, line: &str, of: Option<&Of>) {
        let its = |call: &(String, Option<Of>)| call.0 == line && call.1.as_ref() == of;
        if let Some(at) = self.0.iter().position(its) {
            self.0.swap_remove(at);
        }
    }
}

impl<H: Home> Groups<H> {
    pub(crate) fn open(&self) -> std::sync::MutexGuard<'_, Open> {
        self.open
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Makes a call to a worker and is back by `limit`, with an error if need be. The call is open
    /// until [`Home::ask`] is back.
    pub(crate) fn ask(
        &self,
        line: &str,
        of: Option<Of>,
        method: &'static str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        let it = self.me.upgrade().ok_or("the groups are gone")?;
        if !self.open().begins(line, of.clone()) {
            return Err("too many calls wait for an answer".into());
        }
        let (answer, came) = mpsc::channel();
        let (at, about) = (line.to_owned(), of.clone());
        let call = move || {
            let said = it.home.ask(&at, method, params);
            it.open().ends(&at, about.as_ref());
            if answer.send(said).is_err() && !vendetta_instance::ended() {
                // Nobody waited any more: what this call held up goes on.
                it.done(it.state());
            }
        };
        let made = vendetta_instance::Builder::new()
            .name("group-member".into())
            .spawn(call);
        if let Err(error) = made {
            self.open().ends(line, of.as_ref());
            return Err(error.to_string());
        }
        came.recv_timeout(limit)
            .unwrap_or_else(|_| Err("no answer in time".into()))
    }
}
