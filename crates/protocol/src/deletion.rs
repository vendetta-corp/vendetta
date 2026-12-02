//! What one confirmation closes and deletes: terminals, conversations, and
//! the topics and chats bound to them. The chooser shows a plan; the worker
//! rebuilds it from its own state and carries it out only if it is unchanged.
use crate::{
    TopicRef,
    agent::Agent,
    history::Entry,
    pane::{Pane, Scope, TerminalRef},
    process::process_start,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Where a bound topic lives and what it is called, for a confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Place {
    /// Where it lives, such as `telegram`, as the plugin that bound it says.
    pub platform: String,
    /// The topic's name without its status symbol.
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Session,
    Window,
    Pane,
}

impl From<Kind> for Scope {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Session => Self::Session,
            Kind::Window => Self::Window,
            Kind::Pane => Self::Pane,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectionScope {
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
    pub fn contains(&self, pane: &Pane<Agent>) -> bool {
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
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Deletion {
    pub targets: Vec<(Kind, TerminalRef)>,
    pub panes: Vec<(String, String, u32, String)>,
    pub entries: Vec<(Entry, Vec<TopicRef>)>,
    pub server: String,
    pub scopes: Vec<SelectionScope>,
    pub scoped_members: Vec<(String, String, String, String, u32, String)>,
    /// Where each topic lives and its name, for showing the plan; never
    /// compared or sent.
    #[serde(skip)]
    pub places: Vec<(TopicRef, Place)>,
}

impl Deletion {
    pub fn scope_members(
        scopes: &[SelectionScope],
        panes: &[Pane<Agent>],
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
                    process_start(pane.pid),
                )
            })
            .collect();
        members.sort();
        members.dedup();
        members
    }

    pub fn validate_members(&self, panes: &[Pane<Agent>]) -> Result<()> {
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
    pub fn contains(targets: &[(Kind, TerminalRef)], pane: &Pane<Agent>) -> bool {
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

    pub fn pane_keys(
        targets: &[(Kind, TerminalRef)],
        panes: &[Pane<Agent>],
    ) -> Vec<(String, String, u32, String)> {
        let mut keys: Vec<_> = panes
            .iter()
            .filter(|pane| Self::contains(targets, pane))
            .map(|pane| {
                (
                    pane.server.clone(),
                    pane.id.clone(),
                    pane.pid,
                    process_start(pane.pid),
                )
            })
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    /// A plan for `targets` and `entries`, each with the topics and chats
    /// bound to it and where they live.
    pub fn new(
        server: &str,
        targets: Vec<(Kind, TerminalRef)>,
        panes: &[Pane<Agent>],
        entries: Vec<(Entry, Vec<(TopicRef, Place)>)>,
    ) -> Self {
        let mut places = Vec::new();
        let entries = entries
            .into_iter()
            .map(|(entry, bound)| {
                let topics = bound.iter().map(|(topic, _)| topic.clone()).collect();
                places.extend(bound);
                (entry, topics)
            })
            .collect();
        Self {
            panes: Self::pane_keys(&targets, panes),
            targets,
            entries,
            server: server.into(),
            scopes: Vec::new(),
            scoped_members: Vec::new(),
            places,
        }
    }

    /// Whether this plan deletes exactly one conversation and closes nothing.
    pub fn only_one_conversation(&self) -> bool {
        self.targets.is_empty()
            && self.panes.is_empty()
            && self.scopes.is_empty()
            && self.scoped_members.is_empty()
            && self.entries.len() == 1
    }

    /// Where a planned topic lives and what it is called.
    pub fn place(&self, topic: &TopicRef) -> Option<&Place> {
        self.places
            .iter()
            .find(|(bound, _)| bound == topic)
            .map(|(_, place)| place)
    }
}
