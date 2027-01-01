//! Context polling, turn-end branch detection, transcript comments, and GitHub PR sync.

use crate::commands::StartChange;
use crate::pages::Who;
use crate::plugin::{Live, Plugin, in_turn};
use crate::store::{self, Change, State};
use crate::{CALL_TIME, HISTORY, PULLS, comments, git, now_ms};
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

impl Plugin {
    /// Reads agents and teams, and ended conversations after an event of theirs alone: agents at
    /// work change by the second.
    pub(crate) fn read_context(&mut self) -> Result<()> {
        let agents = self
            .client
            .call_timeout("list_agents", json!({}), CALL_TIME)?;
        if self.history_stale {
            self.read_history()?;
        }
        let teams = self.client.call_timeout("teams", json!({}), CALL_TIME)?;
        let mut people = self.past.clone();
        let mut live = HashMap::new();
        for agent in agents["agents"].as_array().into_iter().flatten() {
            let key = agent["conversation_key"].as_str().unwrap_or_default();
            if key.is_empty() {
                continue;
            }
            people.insert(
                key.to_owned(),
                Who {
                    title: agent["title"].as_str().unwrap_or_default().to_owned(),
                    project: agent["project"].as_str().unwrap_or_default().to_owned(),
                },
            );
            live.insert(
                key.to_owned(),
                Live {
                    id: agent["id"].as_str().unwrap_or_default().to_owned(),
                    pid: agent["pid"].as_u64().unwrap_or(0) as u32,
                    state: agent["state"].as_str().unwrap_or_default().to_owned(),
                    process_key: agent["process_key"].as_str().unwrap_or_default().to_owned(),
                    updated_ms: agent["updated_ms"].as_i64().unwrap_or(0),
                    turn_ms: agent["turn_started_ms"].as_i64().filter(|ms| *ms > 0),
                },
            );
        }
        let managers: BTreeMap<String, Vec<String>> =
            serde_json::from_value(teams["managers"].clone()).unwrap_or_default();
        let now = now_ms();
        let working = |agent: &Live| matches!(agent.state.as_str(), "running" | "starting");
        // A turn began after the state the agent was last seen in, by its own
        // records' time: never later than its first commit, however late
        // this plugin, settling its reads, saw it running.
        let since = |agent: &Live| Some(agent.updated_ms).filter(|ms| (1..=now).contains(ms));
        for (key, agent) in &live {
            let before = self.live.get(key);
            if working(agent) && !before.is_some_and(working) {
                let began = before
                    .and_then(since)
                    .or_else(|| since(agent))
                    .unwrap_or(now);
                self.turn_began.insert(key.clone(), began);
            }
        }
        self.turn_began.retain(|key, _| live.contains_key(key));
        // A turn began (its harness said so, or its state changed to running):
        // the work tree is held as it is now, in place of the last turn's.
        for (key, agent) in &live {
            let Some(began) = agent.turn_ms else { continue };
            if self.turns.began(key) == Some(began) {
                continue;
            }
            // The last turn's count goes with its snapshot.
            self.clear_turn_counts(|owner| owner == key);
            // A sandbox's work tree is its container's: never read from the host.
            let place = if vendetta_protocol::sandbox_identity(key).is_some() {
                None
            } else {
                self.agent_place(key, agent)
            };
            match place {
                Some(place) => self.turns.begin(&self.root, key, place.top, began),
                None => self.turns.forget(key),
            }
        }
        self.turns.retain(|key| live.contains_key(key));
        // An exited agent takes its count.
        self.clear_turn_counts(|owner| !live.contains_key(owner));
        // A turn ended: seen running, now idle; or, too quick for two reads to
        // see it run, an idle time that moved on with a new final reply. An
        // idle agent's time also moves without a turn, as when it is renamed.
        let mut ended: Vec<(String, i64)> = Vec::new();
        let seen: Vec<(String, Live)> = self
            .live
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, before) in &seen {
            let Some(after) = live.get(key).filter(|after| after.state == "idle") else {
                continue;
            };
            if working(before) {
                // Its newest reply, for telling a quick turn later.
                self.replied_since(key, after);
                ended.push((key.clone(), after.updated_ms));
            } else if before.state == "idle"
                && after.updated_ms > before.updated_ms
                && self.replied_since(key, after)
            {
                if let Some(began) = since(before) {
                    self.turn_began.insert(key.clone(), began);
                }
                ended.push((key.clone(), after.updated_ms));
            }
        }
        self.live = live;
        self.context.people = people;
        self.context.managers = managers;
        self.find_deleted();
        for (key, ended_ms) in ended {
            self.clear_turn_counts(|owner| owner == key);
            // Its open Uncommitted views read the work tree again.
            let pages: Vec<String> = self
                .held
                .iter()
                .filter(|page| {
                    comments::page_of(page).is_some_and(|(id, shows)| {
                        matches!(shows, comments::Shows::Work | comments::Shows::Turn)
                            && self.store.changes.get(&id).is_some_and(|c| c.owner == key)
                    })
                })
                .cloned()
                .collect();
            self.reread.extend(pages);
            // A message sent mid-turn is in its transcript by the turn's end.
            if self.prompted.remove(&key).is_some()
                && let Err(error) = self.read_comments(&key)
            {
                eprintln!("vendetta-diff: comments of {key}: {error:#}");
            }
            if let Err(error) = self.turn_ended(&key, ended_ms) {
                eprintln!("vendetta-diff: checking {key}'s branch: {error:#}");
            }
            // A pull request it may have opened this turn: its replies link the change.
            self.check_pulls(false, Some(&key));
        }
        Ok(())
    }

    /// Forgets the This turn count of each change whose owner `gone` names:
    /// the tab shows none until the view is built again.
    fn clear_turn_counts(&mut self, gone: impl Fn(&str) -> bool) {
        let changes = &self.store.changes;
        self.turn_counts
            .retain(|id, _| changes.get(id).is_none_or(|c| !gone(&c.owner)));
    }

    /// Where an agent works. A sandbox's agent: its sandbox says, and the
    /// work tree must be inside that sandbox's clone, read from files alone;
    /// its pid is the container's, never read here.
    fn agent_place(&self, key: &str, live: &Live) -> Option<git::Place> {
        if let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(key) {
            let said = self
                .client
                .call_timeout("agent_place", json!({"id": live.id}), CALL_TIME)
                .ok()?;
            let top = PathBuf::from(said["top"].as_str()?);
            let clone = vendetta_protocol_rt::state_directory()
                .join("sandboxes")
                .join(sandbox)
                .join(sandbox);
            if !top.starts_with(&clone)
                || top
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return None;
            }
            return git::place_from_files(&top, said["branch"].as_str().map(str::to_owned)).ok();
        }
        let cwd = vendetta_protocol_rt::process::cwd(live.pid)?;
        git::place(&cwd).ok()
    }

    /// Whether an idle agent wrote a final reply since its newest one known;
    /// the first asked of an agent only learns which is newest.
    fn replied_since(&mut self, key: &str, live: &Live) -> bool {
        let Ok(history) = self.client.call_timeout(
            "read_agent_history",
            json!({"id": live.id, "limit": 4}),
            CALL_TIME,
        ) else {
            return false;
        };
        let newest = history["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|entry| entry["owner"] != true && entry["anchor"].is_string())
            .and_then(|entry| entry["anchor"].as_str())
            .unwrap_or_default()
            .to_owned();
        let known = self.last_final.insert(key.to_owned(), newest.clone());
        known.is_some_and(|known| known != newest)
    }

    /// An agent ended its turn: its changes follow its branch; commits it
    /// made this turn on a branch none of its changes follows open one,
    /// titled as the agent is, else by the branch's first commit. Commits
    /// in none of its changes are noted on its pages.
    fn turn_ended(&mut self, key: &str, ended_ms: i64) -> Result<()> {
        let Some(live) = self.live.get(key).cloned() else {
            return Ok(());
        };
        let Some(place) = self.agent_place(key, &live) else {
            self.context.uncovered.remove(key);
            return Ok(());
        };
        let Some(branch) = place.branch.clone() else {
            return Ok(());
        };
        let stamp = git::refs_stamp(&place.common);
        if self.stamps.get(&place.common) != Some(&stamp) {
            self.refresh_repo(&place.common)?;
            self.stamps.insert(place.common.clone(), stamp);
        }
        let base = self.default_base(&place.common)?;
        if branch == base {
            self.context.uncovered.remove(key);
            return Ok(());
        }
        let mirror = self.mirror(&place.common)?;
        let Some(tip) = mirror.resolve(&format!("refs/heads/{branch}")) else {
            return Ok(());
        };
        let base_ref = [
            format!("refs/heads/{base}"),
            format!("refs/remotes/origin/{base}"),
        ]
        .into_iter()
        .find(|r| mirror.resolve(r).is_some())
        .context("No base")?;
        let fork = mirror.merge_base(&base_ref, &tip)?;
        let commits = mirror.commits(&fork, &tip)?;
        let mine = |c: &&Change| {
            c.repo.common == place.common && c.owner == key && c.state != State::Closed
        };
        let revisions = || {
            self.store
                .changes
                .values()
                .filter(mine)
                .flat_map(|c| c.revisions.iter())
        };
        let covered: HashSet<&str> = revisions()
            .flat_map(|r| r.commits.iter())
            .map(|commit| commit.sha.as_str())
            .collect();
        // A revision keeps only its newest commits: those before them are its too.
        let oldest: HashSet<&str> = revisions()
            .filter(|r| !r.whole())
            .filter_map(|r| r.commits.first())
            .map(|commit| commit.sha.as_str())
            .collect();
        let older = commits
            .iter()
            .rposition(|c| oldest.contains(c.sha.as_str()))
            .map_or(0, |at| at + 1);
        let uncovered: Vec<&git::Commit> = commits[older..]
            .iter()
            .filter(|c| !covered.contains(c.sha.as_str()))
            .collect();
        if uncovered.is_empty() {
            self.context.uncovered.remove(key);
            return Ok(());
        }
        // Committed this turn, by the agent's own records of when it began and
        // went idle, on a branch none of its changes follows: a change of its
        // own. A commit made after, by anyone, is not this turn's.
        let began = self.turn_began.get(key).copied().unwrap_or(self.started_ms);
        let this_turn = |time_ms: i64| in_turn(time_ms, began, ended_ms);
        let followed = self
            .store
            .changes
            .values()
            .filter(mine)
            .any(|c| c.branch.as_deref() == Some(branch.as_str()));
        if !followed && uncovered.iter().any(|c| this_turn(c.time_ms)) {
            // An untitled agent is listed by its project or folder: no title.
            let folder = place.top.file_name().map(|n| n.to_string_lossy());
            let title = self
                .context
                .people
                .get(key)
                .map(|who| (who.title.trim(), who.project.as_str()))
                .filter(|(title, project)| {
                    !title.is_empty() && title != project && Some(*title) != folder.as_deref()
                })
                .map(|(title, _)| title.to_owned())
                .unwrap_or_else(|| commits[0].subject.trim().to_owned());
            let title: String = title.chars().take(200).collect();
            let sandbox =
                vendetta_protocol::sandbox_identity(key).map(|(sandbox, _)| sandbox.to_owned());
            let id = self.start(StartChange {
                owner: key.to_owned(),
                place: &place,
                sandbox,
                base,
                branch: Some(branch),
                range: None,
                title,
            })?;
            eprintln!("vendetta-diff: opened {id} for {key}");
            return Ok(());
        }
        self.context
            .uncovered
            .insert(key.to_owned(), (branch, uncovered.len()));
        Ok(())
    }

    fn read_history(&mut self) -> Result<()> {
        let history = self
            .client
            .call_timeout("list_history", json!({}), CALL_TIME)?;
        self.past.clear();
        self.archived.clear();
        for entry in history["entries"].as_array().into_iter().flatten() {
            let key = entry["conversation_key"].as_str().unwrap_or_default();
            if key.is_empty() {
                continue;
            }
            self.past.insert(
                key.to_owned(),
                Who {
                    title: entry["title"].as_str().unwrap_or_default().to_owned(),
                    project: entry["project"].as_str().unwrap_or_default().to_owned(),
                },
            );
            if let Some(id) = entry["id"].as_str() {
                self.archived.insert(key.to_owned(), id.to_owned());
            }
        }
        self.history_stale = false;
        Ok(())
    }

    /// Reads a conversation's recent transcript for the owner's marks on
    /// its changes. Whether any were new.
    pub(crate) fn read_comments(&mut self, key: &str) -> Result<bool> {
        if !self.store.changes.values().any(|c| c.owner == key) {
            return Ok(false);
        }
        let id = match self.live.get(key) {
            Some(live) => live.id.clone(),
            None => match self.archived.get(key) {
                Some(id) => id.clone(),
                None => return Ok(false),
            },
        };
        let history = self.client.call_timeout(
            "read_agent_history",
            json!({"id": id, "limit": HISTORY}),
            CALL_TIME,
        )?;
        let entries = history["messages"].as_array().cloned().unwrap_or_default();
        let mut added = false;
        for (i, entry) in entries.iter().enumerate() {
            if entry["owner"] != true {
                continue;
            }
            let text = entry["text"].as_str().unwrap_or_default();
            let sent = comments::parse(text);
            if sent.is_empty() {
                continue;
            }
            let message = entry["key"].as_str().unwrap_or_default().to_owned();
            let sent_ms = entry["ts_ms"].as_i64().unwrap_or(0);
            if let Some(reply) = entries[i + 1..]
                .iter()
                .find(|e| e["owner"] != true && e["response"] != true)
            {
                self.texts.replies.insert(
                    message.clone(),
                    (
                        reply["text"].as_str().unwrap_or_default().to_owned(),
                        reply["ts_ms"].as_i64().unwrap_or(0),
                    ),
                );
            }
            for mark in sent {
                self.texts
                    .notes
                    .insert((message.clone(), mark.mark), mark.note.clone());
                let Some(change_id) = comments::page_change(&mark.page) else {
                    continue;
                };
                let known = self.store.changes.get(&change_id).is_some_and(|c| {
                    c.owner == key
                        && !c
                            .comments
                            .iter()
                            .any(|old| old.message == message && old.mark == mark.mark)
                });
                if !known {
                    continue;
                }
                if let Some(comment) = self.comment_from(&mark, &message, sent_ms)? {
                    let change = self.store.changes.get_mut(&change_id).expect("found");
                    change.comments.push(comment);
                    change.active_ms = now_ms();
                    added = true;
                }
            }
        }
        if added {
            self.save()?;
        }
        Ok(added)
    }

    /// Looks up open changes' pull requests on GitHub, through the github
    /// plugin, once their branch is on the remote. Whether any changed.
    /// Looks up open changes' pull requests: each every [`PULLS`], or with
    /// `force` now; `of` an agent, only its changes with none found yet.
    pub(crate) fn check_pulls(&mut self, force: bool, of: Option<&str>) -> bool {
        let now = now_ms();
        let due: Vec<(String, String, String)> = self
            .store
            .changes
            .values()
            .filter(|c| c.state == State::Open)
            .filter(|c| of.is_none_or(|key| c.owner == key && c.pr.is_none()))
            .filter(|c| {
                force
                    || of.is_some()
                    || c.pr
                        .as_ref()
                        .is_none_or(|pr| now - pr.checked_ms >= PULLS.as_millis() as i64)
            })
            .filter_map(|c| {
                let base = git::web_base(c.repo.remote.as_deref()?)?;
                let repo = base.strip_prefix("https://github.com/")?.to_owned();
                let branch = c.branch.clone()?;
                let mirror = self.mirrors.get(&c.repo.common)?;
                mirror
                    .resolve(&format!("refs/remotes/origin/{branch}"))
                    .map(|_| (c.id.clone(), repo, branch))
            })
            .collect();
        let mut changed = false;
        for (id, repo, branch) in due {
            let Ok(found) = self.client.call_timeout(
                "plugin_call",
                json!({"plugin": "github", "action": "pulls", "args": {"repo": repo, "branch": branch}}),
                Duration::from_secs(15),
            ) else {
                continue;
            };
            let Some(pull) = found["pulls"].as_array().and_then(|pulls| pulls.first()) else {
                continue;
            };
            let pr = store::Pr {
                url: pull["url"].as_str().unwrap_or_default().to_owned(),
                number: pull["number"].as_u64().unwrap_or(0),
                state: pull["state"].as_str().unwrap_or_default().to_owned(),
                checked_ms: now,
            };
            let change = self.store.changes.get_mut(&id).expect("listed");
            if change
                .pr
                .as_ref()
                .is_none_or(|old| old.url != pr.url || old.state != pr.state)
            {
                changed = true;
            }
            if pr.state == "merged" && change.state == State::Open {
                change.state = State::Merged;
                change.merged = Some(store::Merged {
                    how: "pr".into(),
                    at_ms: now,
                    landed: change.latest().map_or(0, |r| r.commit_count()),
                });
                changed = true;
            }
            change.pr = Some(pr);
        }
        if changed {
            let _ = self.save();
        }
        changed
    }
}
