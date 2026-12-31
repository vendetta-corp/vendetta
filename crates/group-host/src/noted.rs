//! What happened in the process that the groups may depend on. It is noted under a lock of its own,
//! held for a moment, and only of agents that a group waits for; the thread `groups` takes it up.

use crate::{Groups, Home, follow::Seen};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

#[derive(Default)]
pub(crate) struct Noted {
    /// When the thread has something to do by itself.
    pub due: Option<Instant>,
    /// The agents a group waits for, each as it was listed last: None once it is not.
    watched: HashMap<String, Option<Seen>>,
    came: Came,
}

#[derive(Default)]
pub(crate) struct Came {
    /// The conversations to look at now.
    pub woken: HashSet<String>,
    /// Those whose chats were deleted, by worker, as that lists them.
    pub gone: HashMap<String, HashSet<String>>,
    pub connected: HashSet<String>,
    pub log_opened: bool,
}

impl Came {
    fn is_empty(&self) -> bool {
        self.woken.is_empty()
            && self.gone.is_empty()
            && self.connected.is_empty()
            && !self.log_opened
    }
}

impl Noted {
    pub fn watch(&mut self, agents: HashSet<String>) {
        self.watched.retain(|agent, _| agents.contains(agent));
        for agent in agents {
            self.watched.entry(agent).or_default();
        }
    }
}

impl<H: Home> Groups<H> {
    /// Changes what is noted and ends the thread's rest.
    pub(crate) fn note(&self, change: impl FnOnce(&mut Noted)) {
        let mut noted = self
            .noted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        change(&mut noted);
        drop(noted);
        self.wake.notify_all();
    }

    pub(crate) fn wait(&self) {
        let mut noted = self
            .noted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while noted.came.is_empty() {
            let now = Instant::now();
            let rest = match noted.due {
                Some(due) if due <= now => return,
                Some(due) => due - now,
                None => YEAR,
            };
            let woken = self.wake.wait_timeout(noted, rest);
            noted = woken.unwrap_or_else(|poison| poison.into_inner()).0;
        }
    }

    pub(crate) fn take_noted(&self) -> Came {
        let mut noted = self
            .noted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        std::mem::take(&mut noted.came)
    }

    /// The agents of a worker, as it lists them now.
    pub fn listed(&self, line: &str, agents: &[Value]) {
        let mut noted = self
            .noted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if noted.watched.is_empty() {
            return;
        }
        let mut now = HashMap::new();
        for agent in agents {
            for key in ["conversation_key", "process_key"] {
                if let Some(key) = agent[key].as_str() {
                    now.insert(key, agent);
                }
            }
        }
        let Noted { watched, came, .. } = &mut *noted;
        for (agent, seen) in watched {
            if self.home.line(agent) != line {
                continue;
            }
            let key = self.home.listed_as(agent);
            let is = now.get(key.as_str()).map(|agent| Seen::of(agent));
            if is != *seen {
                came.woken.insert(agent.clone());
                *seen = is;
            }
        }
        let any = !came.is_empty();
        drop(noted);
        if any {
            self.wake.notify_all();
        }
    }

    /// Whether any conversation is waited for: what is written in others matters to no group.
    pub fn waits(&self) -> bool {
        let noted = self
            .noted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        !noted.watched.is_empty()
    }

    /// Returns once any conversation is waited for, or this instance ends.
    pub fn rest_until_waits(&self) {
        let mut noted = self
            .noted
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while noted.watched.is_empty() && !vendetta_instance::ended() {
            let woken = self.wake.wait(noted);
            noted = woken.unwrap_or_else(|poison| poison.into_inner());
        }
    }

    /// The log of a worker has new rows of these conversations, by the keys it lists them by. What an
    /// agent writes while it works ends no turn.
    pub fn grew(&self, line: &str, agents: &[String]) {
        self.note(|noted| {
            for (agent, seen) in &noted.watched {
                if self.home.line(agent) == line
                    && agents.contains(&self.home.listed_as(agent))
                    && !seen.as_ref().is_some_and(Seen::works)
                {
                    noted.came.woken.insert(agent.clone());
                }
            }
        });
    }

    /// The chats of these conversations of a worker were deleted, by the keys it lists them by.
    pub fn gone(&self, line: &str, agents: impl IntoIterator<Item = String>) {
        self.note(|noted| {
            let gone = noted.came.gone.entry(line.to_owned()).or_default();
            gone.extend(agents);
        });
    }

    /// The log was opened, or opened anew.
    pub fn log_opened(&self) {
        self.note(|noted| noted.came.log_opened = true);
    }

    /// A worker can be asked from now on, or again.
    pub fn connected(&self, line: &str) {
        self.note(|noted| {
            noted.came.connected.insert(line.to_owned());
        });
    }
}
