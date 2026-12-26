//! The chat list devices show as given (docs/app-protocol.md, Chat list):
//! computed with `vendetta-list-order` over the chats, again only when what
//! it reads changed, and sent as a `list` event only when it differs.
use super::*;
use std::hash::{Hash, Hasher};
use vendetta_list_order as order;
use vendetta_protocol::services::{EndedChat, MAX_ENDED_CHATS};

/// Projects home lists though they have no chats, as the worker knows them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct KnownProjects {
    /// This person's sandbox projects, in the sandbox list's order.
    pub(crate) sandboxes: Vec<String>,
    /// Projects of the history's exited conversations, the newest updated first.
    pub(crate) history: Vec<String>,
    /// Projects a `vendetta.toml` names, in `project_files` order.
    pub(crate) files: Vec<String>,
}

impl KnownProjects {
    /// The sandbox projects listed apart: a person's Chats sandbox is their
    /// Chats row, never a project of its own.
    pub(crate) fn sandboxes_of(
        listed: vendetta_protocol::rpc::people::SandboxProjectList,
    ) -> Vec<String> {
        listed
            .projects
            .into_iter()
            .filter(|project| !project.chats)
            .map(|project| project.name)
            .collect()
    }
}

/// Events after which the list may differ.
const MOVES_THE_LIST: &[&str] = &["topic", "topic_deleted", "group", "group_removed", "pinned"];

impl State {
    /// Whether an event just emitted may change the list.
    pub(super) fn moves_the_list(event: &Value) -> bool {
        event["type"]
            .as_str()
            .is_some_and(|kind| MOVES_THE_LIST.contains(&kind))
    }

    /// Holds the list while many chats change at once; [`Self::release_list`]
    /// sends it once.
    pub(super) fn hold_list(&mut self) {
        self.list_hold += 1;
    }

    pub(super) fn release_list(&mut self) {
        self.list_hold = self.list_hold.saturating_sub(1);
        if self.list_hold == 0 && self.list_dirty {
            self.sync_list();
        }
    }

    /// Something the list reads changed: it follows, once any hold ends.
    pub(super) fn list_moved(&mut self) {
        self.list_dirty = true;
        if self.list_hold == 0 {
            self.sync_list();
        }
    }

    pub(crate) fn known_projects(&self) -> KnownProjects {
        self.known_projects.clone()
    }

    /// The projects the worker knows of with no chats: the list follows.
    pub(crate) fn set_known_projects(&mut self, known: KnownProjects) {
        if self.known_projects != known {
            self.known_projects = known;
            self.list_moved();
        }
    }

    /// Sends the list if what it reads changed meanwhile: before a snapshot,
    /// a welcome, or events go to a device.
    pub(crate) fn flush_list(&mut self) {
        if self.list_dirty && self.list_hold == 0 {
            self.sync_list();
        }
    }

    /// The list as devices hold it now.
    pub(crate) fn chat_list(&self) -> &wire::ChatList {
        &self.list
    }

    /// Computes the list again when what it reads changed, and emits it when
    /// it differs from the last sent.
    pub(crate) fn sync_list(&mut self) {
        self.list_dirty = false;
        let topics: Vec<(&TopicMeta, bool, Vec<String>)> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted && !self.worker_gone(&topic.id))
            .map(|topic| {
                (
                    topic,
                    self.topic_state(topic) == TopicState::Exited,
                    self.topic_managers(topic),
                )
            })
            .collect();
        let chats: Vec<order::Chat> = topics
            .iter()
            .map(|(topic, exited, managers)| order::Chat {
                id: &topic.id,
                group: topic.group.as_deref(),
                master: self.has_master && self.masters.contains(&topic.id),
                managers: managers.iter().map(String::as_str).collect(),
                created_ms: topic.created_ms,
                declared: self.declared.contains_key(&topic.id),
                exited: *exited,
            })
            .collect();
        let groups = self.wire_groups();
        let pins = self.topic_pins();
        let order_ids = self.topic_order();
        let empty = self.empty_projects(&groups);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for chat in &chats {
            (chat.id, chat.group, chat.master, &chat.managers).hash(&mut hasher);
            (chat.created_ms, chat.declared, chat.exited).hash(&mut hasher);
        }
        for group in &groups {
            (&group.id, &group.name, &group.shared_by).hash(&mut hasher);
        }
        (&pins.agents, &pins.projects, &order_ids, &empty).hash(&mut hasher);
        let inputs = hasher.finish();
        if inputs == self.list_inputs && !self.list.is_empty() {
            return;
        }
        let titles: Vec<String> = groups.iter().map(wire::Group::title).collect();
        let group_pairs: Vec<(&str, &str)> = groups
            .iter()
            .zip(&titles)
            .map(|(g, title)| (g.id.as_str(), title.as_str()))
            .collect();
        fn strs(list: &[String]) -> Vec<&str> {
            list.iter().map(String::as_str).collect()
        }
        let empty_pairs: Vec<(&str, &str)> = empty
            .iter()
            .map(|(id, title)| (id.as_str(), title.as_str()))
            .collect();
        let built = order::list(
            &chats,
            &order::Inputs {
                groups: &group_pairs,
                order: &strs(&order_ids),
                pinned: &strs(&pins.agents),
                projects: &strs(&pins.projects),
                empty: &empty_pairs,
                chats: &chats_id(&groups),
            },
        );
        let list = wire_list(&built, &chats);
        drop(chats);
        drop(topics);
        self.list_inputs = inputs;
        if list != self.list {
            self.list = list;
            let mut event = serde_json::to_value(&self.list).expect("wire types serialize");
            event["type"] = json!("list");
            self.emit(event);
        }
    }

    /// The exited chats the list holds, each once, in its order: what
    /// `ended_chats` answers. One never bound to a conversation is left out.
    pub(crate) fn ended_chats(&mut self) -> Vec<EndedChat> {
        self.flush_list();
        let groups: HashMap<String, wire::Group> = self
            .wire_groups()
            .into_iter()
            .map(|group| (group.id.clone(), group))
            .collect();
        let mut seen = HashSet::new();
        self.list
            .sections
            .iter()
            .flat_map(|section| section.rows.iter().map(move |row| (section, row)))
            .filter(|(_, row)| seen.insert(row.topic.as_str()))
            .filter_map(|(section, row)| {
                let meta = self.topic(&row.topic)?;
                if self.topic_state(meta) != TopicState::Exited {
                    return None;
                }
                let conversation_key = self.conversation_keys.get(&row.topic)?.clone();
                // The router names a chat `PROJECT / TITLE` by its project's name.
                let label = meta
                    .group
                    .as_deref()
                    .and_then(|group| self.group_label(group));
                // Its own project: a team member's row nests under its manager
                // in the manager's, which may come first.
                let own = meta.group.as_ref().and_then(|group| groups.get(group));
                Some(EndedChat {
                    conversation_key,
                    title: wire::clean_title(parse_name(&meta.name).1, label.as_deref()),
                    project: own.map_or_else(|| section.title.clone(), wire::Group::title),
                    project_id: own
                        .or_else(|| groups.get(&section.id))
                        .and_then(|group| group.project_id.clone()),
                    provider: self.providers.get(&row.topic).cloned().unwrap_or_default(),
                    worker: self
                        .elsewhere(&row.topic)
                        .then(|| self.topic_worker(&row.topic))
                        .flatten()
                        .map(|worker| worker.name),
                })
            })
            .take(MAX_ENDED_CHATS)
            .collect()
    }

    /// Projects home lists with no chats, `(id, title)`, in the order they
    /// follow those with chats: Chats; those shared with this person, by
    /// name; their sandbox projects; their other groups; those only the
    /// history knows; those only a `vendetta.toml` names.
    fn empty_projects(&self, groups: &[wire::Group]) -> Vec<(String, String)> {
        let own = |name: &str| {
            groups
                .iter()
                .find(|g| g.shared_by.is_none() && g.name == name)
                .map_or_else(|| format!("project:{name}"), |g| g.id.clone())
        };
        let mut out = vec![(chats_id(groups), vendetta_protocol::CHATS.to_owned())];
        let mut by_name: Vec<&wire::Group> = groups.iter().collect();
        by_name.sort_by(|a, b| a.name.cmp(&b.name));
        out.extend(
            by_name
                .iter()
                .filter(|g| g.shared_by.is_some())
                .map(|g| (g.id.clone(), g.title())),
        );
        let known = &self.known_projects;
        out.extend(known.sandboxes.iter().map(|name| (own(name), name.clone())));
        out.extend(
            by_name
                .iter()
                .filter(|g| g.shared_by.is_none())
                .map(|g| (g.id.clone(), g.name.clone())),
        );
        for name in known.history.iter().chain(&known.files) {
            out.push((own(name), name.clone()));
        }
        out
    }
}

/// The list of wire `topics` in `groups`, with no pins, manual order, or
/// projects without chats: what a fixture's snapshot carries.
#[cfg(test)]
pub(crate) fn topics_list(topics: &[wire::Topic], groups: &[wire::Group]) -> wire::ChatList {
    let chats: Vec<order::Chat> = topics
        .iter()
        .map(|topic| order::Chat {
            id: &topic.id,
            group: topic.group.as_deref(),
            master: topic.master,
            managers: topic.managers.iter().map(String::as_str).collect(),
            created_ms: topic.created_ms,
            declared: topic.declared.is_some(),
            exited: topic.state == TopicState::Exited,
        })
        .collect();
    let titles: Vec<String> = groups.iter().map(wire::Group::title).collect();
    let group_pairs: Vec<(&str, &str)> = groups
        .iter()
        .zip(&titles)
        .map(|(group, title)| (group.id.as_str(), title.as_str()))
        .collect();
    let built = order::list(
        &chats,
        &order::Inputs {
            groups: &group_pairs,
            chats: &chats_id(groups),
            ..order::Inputs::default()
        },
    );
    wire_list(&built, &chats)
}

/// The Chats section's ID: one's own group named Chats, else `chats`.
fn chats_id(groups: &[wire::Group]) -> String {
    groups
        .iter()
        .find(|g| g.shared_by.is_none() && g.name == vendetta_protocol::CHATS)
        .map_or_else(
            || vendetta_protocol::rpc::projects::CHATS_ID.to_owned(),
            |g| g.id.clone(),
        )
}

/// The list as the wire carries it, chats by topic ID.
fn wire_list(list: &order::List, chats: &[order::Chat]) -> wire::ChatList {
    let band = |band: order::Band| match band {
        order::Band::Pinned => wire::ListBand::Pinned,
        order::Band::Declared => wire::ListBand::Declared,
        order::Band::Live => wire::ListBand::Live,
        order::Band::Exited => wire::ListBand::Exited,
    };
    wire::ChatList {
        master: list.master.map(|m| chats[m].id.to_owned()),
        sections: list
            .sections
            .iter()
            .map(|section| wire::ListSection {
                id: section.id.clone(),
                title: section.title.clone(),
                rows: section
                    .rows
                    .iter()
                    .map(|row| wire::ListRow {
                        topic: chats[row.chat].id.to_owned(),
                        depth: row.depth,
                        band: band(row.band),
                        managed_by: row.managed_by.map(|m| chats[m].id.to_owned()),
                        elsewhere: row.elsewhere,
                    })
                    .collect(),
            })
            .collect(),
    }
}
