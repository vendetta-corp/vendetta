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
    /// Chats, shared projects, and agents of a worker that keeps no records
    /// stay where they are.
    pub(super) fn regroup_chats(&mut self, agents: &[Agent]) -> Result<()> {
        if !self.transport.capabilities().groups_projects {
            return Ok(());
        }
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
            let movable = agent.shared.is_none()
                && !agent.project_id.is_empty()
                && crate::project_key(agent) != vendetta_protocol::CHATS;
            let away = movable
                && self.state.projects.iter().any(|old| {
                    old.id.as_deref() == Some(group.as_str())
                        && old.project != crate::project_key(agent)
                        && old.project != vendetta_protocol::CHATS
                        && crate::split_shared_project(&old.project).is_none()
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
            // A group whose every chat, ended and deleted ones too, belongs to
            // one other project was only ever theirs by mistake, as one made
            // while an agent's folder was misread: it goes with them.
            let only_these = || {
                self.state.topics.iter().enumerate().all(|(index, topic)| {
                    topic.destination.as_ref().and_then(|d| d.group.as_deref())
                        != Some(from.as_str())
                        || leaving.iter().any(|&(moving, _)| moving == index)
                })
            };
            if keys.len() == 1 && (named && leaving.len() == chats.len() || only_these()) {
                let Some(into) = self.project_group(first)? else {
                    continue;
                };
                self.move_chats(&from, &into, None)?;
                continue;
            }
            // Each group the live chats leave for, with theirs; a sandbox's
            // ended chats here go where its live ones do, when all go to one.
            let mut moving: BTreeMap<String, (BTreeSet<usize>, BTreeSet<&str>)> = BTreeMap::new();
            let mut sandboxes: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
            for (index, agent) in leaving {
                let Some(into) = self.project_group(agent)? else {
                    continue;
                };
                if let Some((sandbox, _)) =
                    vendetta_protocol::sandbox_identity(&agent.conversation_key)
                {
                    sandboxes.entry(sandbox).or_default().insert(into.clone());
                }
                moving.entry(into).or_default().0.insert(index);
            }
            for (sandbox, into) in sandboxes {
                if let [into] = Vec::from_iter(into).as_slice() {
                    moving.entry(into.clone()).or_default().1.insert(sandbox);
                }
            }
            let live: BTreeSet<&str> = agents
                .iter()
                .map(|agent| agent.conversation_key.as_str())
                .collect();
            for (into, (indexes, sandboxes)) in moving {
                let threads: BTreeSet<String> = self
                    .state
                    .topics
                    .iter()
                    .enumerate()
                    .filter(|(index, topic)| {
                        indexes.contains(index)
                            || !topic.deleted
                                && !live.contains(topic.conversation_key.as_str())
                                && vendetta_protocol::sandbox_identity(&topic.conversation_key)
                                    .is_some_and(|(sandbox, _)| sandboxes.contains(sandbox))
                    })
                    .filter_map(|(_, topic)| {
                        let destination = topic.destination.as_ref()?;
                        (destination.group.as_deref() == Some(from.as_str()))
                            .then(|| destination.thread.clone())
                            .flatten()
                    })
                    .collect();
                if !threads.is_empty() {
                    self.move_chats(&from, &into, Some(&threads))?;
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
        if threads.is_none() {
            self.state
                .projects
                .retain(|group| group.id.as_deref() != Some(from));
            self.arranged.remove(from);
        }
        self.save()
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
