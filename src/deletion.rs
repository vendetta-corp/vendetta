//! Closing terminals and deleting conversations with their topics and chats.
//! The chooser shows a plan; the worker rebuilds it from its own state and
//! carries it out only if it is unchanged, so nothing unconfirmed is touched.
use crate::{
    codex::Monitor,
    host::{Host, Hosts, Pane, TerminalRef},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Session,
    Window,
    Pane,
}

impl From<Kind> for crate::host::Scope {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Session => Self::Session,
            Kind::Window => Self::Window,
            Kind::Pane => Self::Pane,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SelectionScope {
    Project(String),
    Window {
        project: String,
        server: String,
        session: String,
        window: String,
    },
    Pane {
        server: String,
        session: String,
        pane: String,
    },
}

impl SelectionScope {
    pub(crate) fn contains(&self, pane: &Pane) -> bool {
        match self {
            Self::Project(project) => pane.project() == project,
            Self::Window {
                project,
                server,
                session,
                window,
            } => {
                pane.server == *server
                    && pane.project() == project
                    && pane.session == *session
                    && pane.window == *window
            }
            Self::Pane {
                server,
                session,
                pane: id,
            } => pane.server == *server && pane.session == *session && pane.id == *id,
        }
    }
}

/// What one confirmation closes and deletes, with the identities it must still
/// match when carried out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Deletion {
    pub(crate) targets: Vec<(Kind, TerminalRef)>,
    pub(crate) panes: Vec<(String, String, u32, String)>,
    pub(crate) entries: Vec<(crate::history::Entry, Vec<crate::lifecycle::TopicRef>)>,
    pub(crate) server: String,
    pub(crate) scopes: Vec<SelectionScope>,
    pub(crate) scoped_members: Vec<(String, String, String, String, u32, String)>,
    /// Where each topic lives and its name, for showing the plan; never
    /// compared or sent.
    #[serde(skip)]
    pub(crate) places: Vec<(crate::lifecycle::TopicRef, crate::lifecycle::Place)>,
}

impl Deletion {
    pub(crate) fn scope_members(
        scopes: &[SelectionScope],
        panes: &[Pane],
    ) -> Vec<(String, String, String, String, u32, String)> {
        let mut members: Vec<_> = panes
            .iter()
            .filter(|pane| scopes.iter().any(|scope| scope.contains(pane)))
            .map(|pane| {
                (
                    pane.server.clone(),
                    pane.session.clone(),
                    pane.id.clone(),
                    pane.project().to_owned(),
                    pane.pid,
                    crate::codex::process_start(pane.pid),
                )
            })
            .collect();
        members.sort();
        members.dedup();
        members
    }

    pub(crate) fn validate_members(&self, panes: &[Pane]) -> Result<()> {
        anyhow::ensure!(
            self.scopes.is_empty()
                || Self::scope_members(&self.scopes, panes) == self.scoped_members,
            "Selected panes changed; review a fresh confirmation"
        );
        // A pane in a linked window is one process across all memberships.
        // Killing it is allowed only if every membership is explicitly selected.
        for pane in panes
            .iter()
            .filter(|pane| Self::contains(&self.targets, pane))
        {
            anyhow::ensure!(
                panes
                    .iter()
                    .filter(|other| other.server == pane.server && other.id == pane.id)
                    .all(|other| Self::contains(&self.targets, other)),
                "Selected pane belongs to an unselected linked project; select every linked membership"
            );
        }
        Ok(())
    }
    pub(crate) fn contains(targets: &[(Kind, TerminalRef)], pane: &Pane) -> bool {
        targets.iter().any(|(kind, location)| {
            location.server == pane.server
                && match kind {
                    Kind::Session => location.target == pane.session,
                    Kind::Window => location.target == format!("{}:{}", pane.session, pane.window),
                    Kind::Pane => {
                        location.target == format!("{}:{}.{}", pane.session, pane.window, pane.id)
                    }
                }
        })
    }

    pub(crate) fn pane_keys(
        targets: &[(Kind, TerminalRef)],
        panes: &[Pane],
    ) -> Vec<(String, String, u32, String)> {
        let mut keys: Vec<_> = panes
            .iter()
            .filter(|pane| Self::contains(targets, pane))
            .map(|pane| {
                (
                    pane.server.clone(),
                    pane.id.clone(),
                    pane.pid,
                    crate::codex::process_start(pane.pid),
                )
            })
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    pub(crate) fn new(
        server: &str,
        targets: Vec<(Kind, TerminalRef)>,
        panes: &[Pane],
        entries: Vec<crate::history::Entry>,
    ) -> Result<Self> {
        let directory = crate::lifecycle::directory();
        let mut places = Vec::new();
        let entries = entries
            .into_iter()
            .map(|entry| {
                let bound = crate::lifecycle::bound(&directory, &entry)?;
                let topics = bound.iter().map(|(topic, _)| topic.clone()).collect();
                places.extend(bound);
                Ok((entry, topics))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            panes: Self::pane_keys(&targets, panes),
            targets,
            entries,
            server: server.into(),
            scopes: Vec::new(),
            scoped_members: Vec::new(),
            places,
        })
    }

    /// Deleting one exited conversation from the history, with its topics
    /// and chats; it closes no terminal.
    pub(crate) fn exited(server: &str, entry: crate::history::Entry) -> Result<Self> {
        anyhow::ensure!(entry.exited, "Only an exited conversation can be deleted");
        Self::new(server, Vec::new(), &[], vec![entry])
    }

    /// Whether this plan deletes exactly one conversation and closes nothing.
    pub(crate) fn only_one_conversation(&self) -> bool {
        self.targets.is_empty()
            && self.panes.is_empty()
            && self.scopes.is_empty()
            && self.scoped_members.is_empty()
            && self.entries.len() == 1
    }

    /// Where a planned topic lives and what it is called.
    pub(crate) fn place(
        &self,
        topic: &crate::lifecycle::TopicRef,
    ) -> Option<&crate::lifecycle::Place> {
        self.places
            .iter()
            .find(|(bound, _)| bound == topic)
            .map(|(_, place)| place)
    }

    fn validate(&self, hosts: &Hosts, chooser: u32) -> Result<()> {
        for (entry, _) in &self.entries {
            if entry.exited {
                anyhow::ensure!(
                    entry.process_exited(),
                    "An archived process is still running; refresh selection"
                );
            }
        }
        if self.targets.is_empty() && self.scopes.is_empty() {
            return Ok(());
        }
        let mut panes = hosts.panes()?;
        Monitor::default().refresh(&mut panes);
        anyhow::ensure!(
            self.targets
                .iter()
                .all(|(_, target)| panes.iter().any(|pane| pane.server == target.server)),
            "Terminal host changed; review a fresh confirmation"
        );
        self.validate_members(&panes)?;
        anyhow::ensure!(
            Self::pane_keys(&self.targets, &panes) == self.panes,
            "Selected panes changed; review a fresh confirmation"
        );
        let processes = crate::codex::processes();
        let mut pid = chooser;
        for _ in 0..128 {
            anyhow::ensure!(
                !self
                    .panes
                    .iter()
                    .any(|(_, _, selected, _)| *selected == pid),
                "Cannot close the chooser or an ancestor terminal"
            );
            let Some((parent, _)) = processes.get(&pid) else {
                break;
            };
            if *parent == pid {
                break;
            }
            pid = *parent;
        }
        let live = crate::history::live_entries(&panes, &[]);
        let mut expected: Vec<_> = self
            .entries
            .iter()
            .filter(|(entry, _)| !entry.exited)
            .map(|(entry, _)| (entry.agent_key(), entry.session_id.clone()))
            .collect();
        let mut actual: Vec<_> = live
            .iter()
            .filter(|entry| {
                !entry.exited
                    && panes
                        .iter()
                        .any(|pane| Self::contains(&self.targets, pane) && entry.matches_pane(pane))
            })
            .map(|entry| (entry.agent_key(), entry.session_id.clone()))
            .collect();
        expected.sort();
        expected.dedup();
        actual.sort();
        actual.dedup();
        anyhow::ensure!(
            actual == expected,
            "Selected conversations changed; review a fresh confirmation"
        );
        Ok(())
    }

    /// Carries out the plan for the chooser process `chooser`, which, with its
    /// ancestors, is never closed.
    pub(crate) fn execute(&self, hosts: &Hosts, chooser: u32) -> Result<()> {
        self.validate(hosts, chooser)?;
        let directory = crate::lifecycle::directory();
        let requests = crate::lifecycle::prepare(&directory, &self.entries)?;
        // A declared agent the owner closes is paused before its pane goes,
        // so its exit is never taken for one to resume.
        let keys: Vec<String> = self
            .entries
            .iter()
            .flat_map(|(entry, _)| {
                [
                    crate::lifecycle::conversation(entry),
                    crate::lifecycle::process(entry),
                ]
            })
            .collect();
        // Unreadable declared agents never block the owner's deletion: then
        // nothing restarts one either.
        let paused =
            crate::project_file::pause(&keys.iter().map(String::as_str).collect::<Vec<_>>())
                .unwrap_or_else(|error| {
                    eprintln!("Declared agents unreadable; deleting without pausing: {error:#}");
                    Vec::new()
                });
        // The agents no close has gone out to yet (an exited one never needs
        // one): only theirs is a pause to take back if this fails. One whose
        // close went out stays paused, exited by now or not.
        let mut unclosed: Vec<(String, String)> = self
            .entries
            .iter()
            .map(|(entry, _)| {
                (
                    crate::lifecycle::conversation(entry),
                    crate::lifecycle::process(entry),
                )
            })
            .collect();
        let result = (|| {
            let original = if self.targets.is_empty() {
                Vec::new()
            } else {
                hosts.panes()?
            };
            // Revalidate after durable preparation, before the first local mutation.
            self.validate(hosts, chooser)?;
            let mut remaining = self.clone();
            for (kind, target) in &self.targets {
                if !remaining
                    .targets
                    .iter()
                    .any(|(_, pending)| pending == target)
                {
                    continue;
                }
                remaining.validate(hosts, chooser)?;
                let target_scope = [(*kind, target.clone())];
                let selected: HashSet<_> = original
                    .iter()
                    .filter(|pane| Self::contains(&target_scope, pane))
                    .map(|pane| (pane.server.as_str(), pane.id.as_str()))
                    .collect();
                hosts.close((*kind).into(), target)?;
                remaining.targets.retain(|(_, pending)| {
                    pending != target
                        && !pending.target.rsplit_once('.').is_some_and(|(_, id)| {
                            selected.contains(&(pending.server.as_str(), id))
                        })
                });
                remaining.panes.retain(|(server, id, _, _)| {
                    !selected.contains(&(server.as_str(), id.as_str()))
                });
                remaining.scoped_members.retain(|(server, _, id, _, _, _)| {
                    !selected.contains(&(server.as_str(), id.as_str()))
                });
                remaining.entries.retain(|(entry, _)| {
                    entry.exited
                        || !selected.contains(&(entry.server.as_str(), entry.pane.as_str()))
                });
                unclosed = remaining
                    .entries
                    .iter()
                    .map(|(entry, _)| {
                        (
                            crate::lifecycle::conversation(entry),
                            crate::lifecycle::process(entry),
                        )
                    })
                    .collect();
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while self
                .entries
                .iter()
                .any(|(entry, _)| !entry.process_exited())
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            anyhow::ensure!(
                self.entries.iter().all(|(entry, _)| entry.process_exited()),
                "Local close was not confirmed; topic and chat cleanup remains blocked"
            );
            for (entry, _) in &self.entries {
                // A machine's entry is in its own history, which it deleted.
                if crate::machines::route::entry_machine(entry).is_some() {
                    continue;
                }
                let mut exited = entry.clone();
                exited.exited = true;
                crate::history::delete(&exited)?;
            }
            for request in &requests {
                crate::lifecycle::recover_prepared(&directory, request)?;
            }
            Ok(())
        })();
        if result.is_err() {
            // Only a close that never went out or was refused takes back its pause.
            let unclosed: Vec<String> = unclosed
                .into_iter()
                .flat_map(|(conversation, process)| [conversation, process])
                .collect();
            let _ = crate::project_file::unpause(&paused, &unclosed);
            for request in &requests {
                if !crate::lifecycle::recover_prepared(&directory, request).unwrap_or(false) {
                    let _ = crate::lifecycle::transition(
                        &directory,
                        &request.id,
                        crate::lifecycle::State::Prepared,
                        crate::lifecycle::State::Blocked,
                    );
                }
            }
        }
        result
    }
}

impl Deletion {
    /// Rebuilds a confirmed plan from the current state and carries it out
    /// only if it is unchanged.
    pub(crate) fn carry_out(confirmed: &Deletion, hosts: &Hosts, chooser: u32) -> Result<()> {
        let server = hosts.server_key()?;
        let mut panes = hosts.panes()?;
        Monitor::default().refresh(&mut panes);
        let mut fresh = Deletion::new(
            &server,
            confirmed.targets.clone(),
            &panes,
            confirmed
                .entries
                .iter()
                .map(|(entry, _)| entry.clone())
                .collect(),
        )?;
        fresh.scoped_members = Deletion::scope_members(&confirmed.scopes, &panes);
        fresh.scopes = confirmed.scopes.clone();
        anyhow::ensure!(
            serde_json::to_value(&fresh)? == serde_json::to_value(confirmed)?,
            "Selected panes changed; review a fresh confirmation"
        );
        fresh.validate_members(&panes)?;
        fresh.execute(hosts, chooser)?;
        // A deleted conversation leaves its team; a deleted manager's members are free.
        let gone: Vec<String> = fresh
            .entries
            .iter()
            .map(|(entry, _)| crate::lifecycle::conversation(entry))
            .collect();
        let _ = crate::teams::update(|teams| {
            teams.forget(|key| gone.iter().any(|deleted| deleted == key));
            Ok(())
        });
        let _ = crate::mutes::update(|mutes| {
            crate::mutes::forget(mutes, |key| gone.iter().any(|deleted| deleted == key));
            Ok(())
        });
        // A deleted conversation is no longer shared with anyone.
        let _ = crate::peers::shares::update(|shares| {
            Ok(shares.retain(|share| {
                share
                    .conversation_key
                    .as_ref()
                    .is_none_or(|key| !gone.iter().any(|deleted| deleted == key))
            }))
        });
        let processes: Vec<String> = fresh
            .entries
            .iter()
            .map(|(entry, _)| crate::lifecycle::process(entry))
            .collect();
        let _ = crate::kept::update(|kept| {
            crate::kept::forget(kept, |key| {
                gone.iter().chain(&processes).any(|deleted| deleted == key)
            });
            Ok(())
        });
        // A declared agent whose conversation the owner deleted is paused,
        // and starts fresh when they start it again.
        let deleted: Vec<String> = gone.iter().chain(&processes).cloned().collect();
        let _ = crate::project_file::forget_conversations(&deleted);
        Ok(())
    }
}
