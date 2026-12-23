//! Regrouping: a live agent's chat in another project's group moves to its
//! project's, and a group left over from before project records, keyed by a
//! terminal session's name, goes with all its chats, as does one holding
//! only chats of another project.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

impl Router {
    /// Puts each live agent's chat in its project's group, a few a tick. A
    /// group keyed by a name (one made before project records, by a terminal
    /// session's name) whose live agents all belong to one other project
    /// merges into that project's group, its ended chats too, and goes; so
    /// does any group whose every chat is one moving to one other project;
    /// otherwise only the live chats move, and a sandbox's ended chats there
    /// follow its live ones leaving for one group: a sandbox is its own
    /// project, whose chats once sat with a checkout of the same repository.
    /// Another person's sandbox's chats move from another of that person's
    /// shared projects; their other shared chats, Chats, and agents of a
    /// worker that keeps no records stay where they are.
    pub(super) fn regroup_chats(&mut self, agents: &[Agent]) -> Result<()> {
        if !self.transport.capabilities().groups_projects {
            return Ok(());
        }
        let live: BTreeSet<&str> = agents
            .iter()
            .map(|agent| agent.conversation_key.as_str())
            .collect();
        // Each group a live chat sits in, with each live chat there: its
        // topic, and its agent when it belongs in another group.
        let mut found: BTreeMap<String, Vec<(usize, Option<&Agent>)>> = BTreeMap::new();
        for agent in agents {
            let Some((index, group)) =
                self.state.topics.iter().enumerate().find_map(|(i, topic)| {
                    (topic.conversation_key == agent.conversation_key
                        && !topic.deleted
                        && !topic.superseded
                        && topic.pending.is_none())
                    .then(|| Some((i, topic.destination.as_ref()?.group.clone()?)))
                    .flatten()
                })
            else {
                continue;
            };
            let key = crate::project_key(agent);
            // Another person's shared project is keyed by its name: only a
            // sandbox's, whose project is its sandbox, moves, from another
            // of that person's.
            let shared = agent.shared.is_some();
            let movable = key != vendetta_protocol::CHATS
                && if shared {
                    sandbox_of(&agent.conversation_key).is_some_and(|(person, _)| person.is_some())
                } else {
                    !agent.project_id.is_empty()
                };
            let away = movable
                && self.state.projects.iter().any(|old| {
                    old.id.as_deref() == Some(group.as_str())
                        && old.project != key
                        && old.project != vendetta_protocol::CHATS
                        && match crate::split_shared_project(&old.project) {
                            None => !shared,
                            Some((_, person)) => crate::split_shared_project(key)
                                .is_some_and(|(_, theirs)| shared && theirs == person),
                        }
                });
            found
                .entry(group)
                .or_default()
                .push((index, away.then_some(agent)));
        }
        for (from, chats) in found {
            let leaving: Vec<(usize, &Agent)> = chats
                .iter()
                .filter_map(|&(index, agent)| Some((index, agent?)))
                .collect();
            let Some(&(_, first)) = leaving.first() else {
                continue;
            };
            let keys: BTreeSet<&str> = leaving.iter().map(|(_, a)| crate::project_key(a)).collect();
            let named =
                self.state.projects.iter().any(|group| {
                    group.id.as_deref() == Some(from.as_str()) && group.name.is_empty()
                });
            // A sandbox's ended chats here follow its live ones when all go to
            // one group: a sandbox is its own project, whose chats once sat
            // with a checkout of the same repository, or, shared, under its
            // repository's name.
            // A sandbox's ended chats here follow its live ones when all go to
            // one group: a sandbox is its own project, whose chats once sat
            // with a checkout of the same repository, or, shared, under its
            // repository's name.
            if keys.len() == 1 {
                let following = followers(
                    &self.state.topics,
                    &from,
                    &live,
                    &leaving.iter().map(|&(_, a)| a).collect::<Vec<_>>(),
                );
                // A group whose every chat, ended and deleted ones too, belongs
                // to one other project was only ever theirs by mistake, as one
                // made while an agent's folder was misread: it goes with them.
                let only_these = self.state.topics.iter().enumerate().all(|(index, topic)| {
                    topic.destination.as_ref().and_then(|d| d.group.as_deref())
                        != Some(from.as_str())
                        || following.contains(&index)
                        || leaving.iter().any(|&(moving, _)| moving == index)
                });
                // A record's group named as the project its chats leave for, its
                // record gone from every live agent: that project took the
                // record's place, as one run in a sandbox of its own (#161),
                // and the group goes with them.
                let replaced = self.state.projects.iter().any(|group| {
                    group.id.as_deref() == Some(from.as_str())
                        && !group.name.is_empty()
                        && crate::split_shared_project(&group.project).is_none()
                        && !first.project_name.is_empty()
                        && group.name == first.project_name
                        && !agents.iter().any(|agent| {
                            agent.project_id == group.project
                                || crate::project_key(agent) == group.project
                        })
                });
                if named && leaving.len() == chats.len() || only_these || replaced {
                    let Some(into) = self.project_group(first)? else {
                        continue;
                    };
                    self.move_chats(&from, &into, None)?;
                    continue;
                }
            }
            // Each group the live chats leave for, with theirs and, when that
            // is its sandbox's only one, the sandbox's ended chats.
            let mut moving: BTreeMap<String, Vec<(usize, &Agent)>> = BTreeMap::new();
            for (index, agent) in leaving {
                let Some(into) = self.project_group(agent)? else {
                    continue;
                };
                moving.entry(into).or_default().push((index, agent));
            }
            let mut groups_of: BTreeMap<(Option<&str>, &str), BTreeSet<&str>> = BTreeMap::new();
            for (into, chats) in &moving {
                for (_, agent) in chats {
                    if let Some(sandbox) = sandbox_of(&agent.conversation_key) {
                        groups_of.entry(sandbox).or_default().insert(into);
                    }
                }
            }
            for (into, chats) in &moving {
                let alone: Vec<&Agent> = chats
                    .iter()
                    .map(|&(_, agent)| agent)
                    .filter(|agent| {
                        sandbox_of(&agent.conversation_key)
                            .and_then(|sandbox| groups_of.get(&sandbox))
                            .is_some_and(|groups| groups.len() == 1)
                    })
                    .collect();
                let mut indexes = followers(&self.state.topics, &from, &live, &alone);
                indexes.extend(chats.iter().map(|&(index, _)| index));
                let threads: BTreeSet<String> = indexes
                    .into_iter()
                    .filter_map(|index| {
                        let destination = self.state.topics[index].destination.as_ref()?;
                        (destination.group.as_deref() == Some(from.as_str()))
                            .then(|| destination.thread.clone())
                            .flatten()
                    })
                    .collect();
                if !threads.is_empty() {
                    self.move_chats(&from, into, Some(&threads))?;
                }
            }
        }
        Ok(())
    }

    /// Moves the chats of group `from` into `into`: those in `threads`, or
    /// with none every one, and then `from` goes. Each saved destination
    /// follows, whatever holds it. Nothing changes where the transport
    /// cannot move chats; a failure is tried again on a later tick.
    fn move_chats(
        &mut self,
        from: &str,
        into: &str,
        threads: Option<&BTreeSet<String>>,
    ) -> Result<()> {
        if from == into {
            return Ok(());
        }
        self.active()?;
        let listed: Option<Vec<String>> = threads.map(|threads| threads.iter().cloned().collect());
        match self.effect()?.move_chats(from, into, listed.as_deref()) {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(error) => {
                eprintln!("Chats could not move to their project's group: {error:#}");
                return Ok(());
            }
        }
        let mut value = serde_json::to_value(&self.state)?;
        regroup(&mut value, from, into, threads);
        self.state = serde_json::from_value(value).context("Regrouped messaging state")?;
        // What waits in memory follows its chat too.
        let moved = |destination: &mut Destination| {
            let chosen = threads.is_none_or(|threads| {
                let thread = destination.thread.as_ref();
                thread.is_some_and(|thread| threads.contains(thread))
            });
            if chosen && destination.group.as_deref() == Some(from) {
                destination.group = Some(into.to_owned());
            }
        };
        self.each_waiting(&moved);
        if threads.is_none() {
            self.state
                .projects
                .retain(|group| group.id.as_deref() != Some(from));
            self.arranged.remove(from);
        }
        self.save()
    }
}

impl Router {
    /// Gives `moved` the chat of everything only memory holds for one.
    fn each_waiting(&mut self, moved: &dyn Fn(&mut Destination)) {
        fn input(update: &mut Incoming, moved: &dyn Fn(&mut Destination)) {
            moved(&mut update.destination);
            if let Some(history) = &mut update.history {
                moved(&mut history.destination);
            }
            for member in &mut update.album {
                input(member, moved);
            }
        }
        let held = self.held_prompts.values_mut();
        let spoken = self.spoken.iter_mut();
        let sending = self.sending.iter_mut();
        held.flat_map(|held| &mut held.updates)
            .chain(spoken.flat_map(|send| std::iter::once(&mut send.update).chain(&mut send.held)))
            .chain(sending.flat_map(|send| std::iter::once(&mut send.update).chain(&mut send.held)))
            .for_each(|update| input(update, moved));
        self.album_inputs().for_each(|update| input(update, moved));
        for retry in &mut self.voice_retries {
            moved(&mut retry.destination);
            input(&mut retry.update, moved);
        }
        for asked in self.delete_confirmations.values_mut() {
            moved(&mut asked.destination);
        }
        for owed in &mut self.owed {
            moved(&mut owed.destination);
        }
        self.receipts.chats().for_each(moved);
        self.session_chats().for_each(moved);
    }
}

/// The ended chats in group `from` of the sandboxes `agents` are of.
fn followers(
    topics: &[Topic],
    from: &str,
    live: &BTreeSet<&str>,
    agents: &[&Agent],
) -> BTreeSet<usize> {
    let sandboxes: BTreeSet<_> = agents
        .iter()
        .filter_map(|agent| sandbox_of(&agent.conversation_key))
        .collect();
    if sandboxes.is_empty() {
        return BTreeSet::new();
    }
    topics
        .iter()
        .enumerate()
        .filter(|(_, topic)| {
            !topic.deleted
                && !live.contains(topic.conversation_key.as_str())
                && topic.destination.as_ref().and_then(|d| d.group.as_deref()) == Some(from)
                && sandbox_of(&topic.conversation_key)
                    .is_some_and(|sandbox| sandboxes.contains(&sandbox))
        })
        .map(|(index, _)| index)
        .collect()
}

/// The sandbox a key is one of, and its sharer for another person's.
fn sandbox_of(key: &str) -> Option<(Option<&str>, &str)> {
    match vendetta_protocol::peer_identity(key) {
        Some((person, inner)) => {
            vendetta_protocol::sandbox_identity(inner).map(|(sandbox, _)| (Some(person), sandbox))
        }
        None => vendetta_protocol::sandbox_identity(key).map(|(sandbox, _)| (None, sandbox)),
    }
}

/// Every destination (an object with a `channel`) in group `from`, of one of
/// `threads` when given, moves to `into`.
fn regroup(value: &mut Value, from: &str, into: &str, threads: Option<&BTreeSet<String>>) {
    match value {
        Value::Object(object) => {
            let chosen = threads.is_none_or(|threads| {
                object
                    .get("thread")
                    .and_then(Value::as_str)
                    .is_some_and(|thread| threads.contains(thread))
            });
            if object.contains_key("channel")
                && chosen
                && let Some(Value::String(group)) = object.get_mut("group")
                && group == from
            {
                *group = into.to_owned();
            }
            for value in object.values_mut() {
                regroup(value, from, into, threads);
            }
        }
        Value::Array(items) => {
            for item in items {
                regroup(item, from, into, threads);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regroup_moves_only_matching_destinations() {
        let mut value = json!({
            "topics": [
                {"destination": {"channel": "app", "thread": "t1", "group": "g1"}},
                {"destination": {"channel": "app", "thread": "t2", "group": "g1"}},
                {"destination": {"channel": "app", "thread": "t3", "group": "g2"}},
            ],
            "other": {"group": "g1"},
        });
        regroup(
            &mut value,
            "g1",
            "g9",
            Some(&BTreeSet::from(["t2".to_owned()])),
        );
        assert_eq!(value["topics"][0]["destination"]["group"], "g1");
        assert_eq!(value["topics"][1]["destination"]["group"], "g9");
        regroup(&mut value, "g1", "g9", None);
        assert_eq!(value["topics"][0]["destination"]["group"], "g9");
        assert_eq!(value["topics"][2]["destination"]["group"], "g2");
        // Not a destination: no channel.
        assert_eq!(value["other"]["group"], "g1");
    }
}
