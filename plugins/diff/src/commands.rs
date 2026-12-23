//! `vendetta diff` command handlers (`open`, `update`, `list`, `show`, `addressed`, `close`, `forget`).

use crate::plugin::{Caller, Plugin, change_link};
use crate::store::{self, Change, CommentState, State};
use crate::{comments, git, now_ms};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

pub(crate) struct StartChange<'a> {
    pub(crate) owner: String,
    pub(crate) place: &'a git::Place,
    pub(crate) sandbox: Option<String>,
    pub(crate) base: String,
    pub(crate) branch: Option<String>,
    pub(crate) range: Option<(String, String)>,
    pub(crate) title: String,
}

impl Plugin {
    /// Whether `caller` may change `change`: the owner, its agent, or one of
    /// its managers.
    fn may_change(&self, caller: &Caller, change: &Change) -> bool {
        caller.owner
            || caller.conversation_key.as_deref() == Some(change.owner.as_str())
            || caller.conversation_key.as_ref().is_some_and(|key| {
                self.context
                    .managers
                    .get(&change.owner)
                    .is_some_and(|managers| managers.contains(key))
            })
    }

    /// The change a command names, or the caller's only open one on its
    /// current branch.
    fn named(&self, args: &Value, caller: &Caller) -> Result<String> {
        if let Some(id) = args["id"].as_str() {
            ensure!(self.store.changes.contains_key(id), "No change {id}");
            return Ok(id.to_owned());
        }
        let key = caller
            .conversation_key
            .as_deref()
            .context("Name the change")?;
        let place = caller.cwd.as_deref().and_then(|cwd| caller.place(cwd).ok());
        let mine: Vec<&Change> = self
            .store
            .changes
            .values()
            .filter(|c| c.owner == key && c.state == State::Open)
            .collect();
        let on_branch: Vec<&&Change> = mine
            .iter()
            .filter(|c| {
                place.as_ref().is_some_and(|p| {
                    p.common == c.repo.common && p.branch.as_deref() == c.branch.as_deref()
                })
            })
            .collect();
        match (on_branch.as_slice(), mine.as_slice()) {
            ([one], _) => Ok(one.id.clone()),
            ([], [one]) => Ok(one.id.clone()),
            ([], []) => bail!("You have no open change: open one with `vendetta diff open TITLE`"),
            _ => bail!("You have several open changes: name one"),
        }
    }

    fn summary(&self, change: &Change) -> Value {
        let latest = change.latest();
        json!({
            "id": change.id, "title": change.title, "branch": change.branch, "base": change.base,
            "state": change.state.word(), "merged": change.merged.as_ref().map(|m| m.how.clone()),
            "branch_gone": change.branch_gone,
            "revision": latest.map(|r| r.n), "commits": latest.map_or(0, |r| r.commit_count()),
            "add": latest.map_or(0, |r| r.add), "del": latest.map_or(0, |r| r.del),
            "open_comments": change.open_comments(), "owner": change.owner,
            "link": change_link(&change.id),
        })
    }

    /// `vendetta diff …`.
    pub(crate) fn command(&mut self, action: &str, args: &Value, caller: &Caller) -> Result<Value> {
        match action {
            "open" => self.open(args, caller),
            "update" => {
                let id = self.named(args, caller)?;
                let common = self.store.changes[&id].repo.common.clone();
                self.refresh_repo_first(&common, &id)?;
                if let Some(title) = args["title"].as_str().filter(|t| !t.trim().is_empty()) {
                    ensure!(
                        self.may_change_id(caller, &id),
                        "Only its agent, a manager of it, or the owner changes it"
                    );
                    let change = self.store.changes.get_mut(&id).expect("named");
                    change.title = title.trim().to_owned();
                    self.save()?;
                }
                Ok(self.summary(&self.store.changes[&id]))
            }
            "list" => {
                let key = caller.conversation_key.clone();
                let team = args["team"] == true;
                let all = args["all"] == true || (caller.owner && key.is_none());
                let list: Vec<Value> = self
                    .store
                    .changes
                    .values()
                    .filter(|c| {
                        all || key.as_deref() == Some(c.owner.as_str())
                            || (team
                                && key.as_ref().is_some_and(|key| {
                                    self.context
                                        .managers
                                        .get(&c.owner)
                                        .is_some_and(|m| m.contains(key))
                                }))
                    })
                    .map(|c| self.summary(c))
                    .collect();
                Ok(json!({"changes": list}))
            }
            "show" => {
                let id = self.named(args, caller)?;
                let key = self.store.changes[&id].owner.clone();
                let _ = self.read_comments(&key);
                let change = &self.store.changes[&id];
                let mut summary = self.summary(change);
                summary["revisions"] = json!(change.revisions.iter().map(|r| json!({
                    "n": r.n, "tip": r.tip, "count": r.commit_count(), "commits": r.commits.iter().map(|c| json!({"sha": c.sha, "subject": c.subject})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>());
                summary["comments"] = json!(change.comments.iter().enumerate().map(|(i, c)| json!({
                    "number": i + 1, "mark": c.mark, "revision": c.rev, "path": c.path, "side": c.side,
                    "line": c.line, "state": match c.state { CommentState::Open => "open", CommentState::Addressed => "addressed" },
                    "note": self.texts.notes.get(&(c.message.clone(), c.mark)),
                })).collect::<Vec<_>>());
                Ok(summary)
            }
            "addressed" => {
                let id = self.named(args, caller)?;
                ensure!(
                    self.may_change_id(caller, &id),
                    "Only its agent, a manager of it, or the owner changes it"
                );
                let all = args["all"] == true;
                let numbers: Vec<u64> = args["comments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                    .collect();
                ensure!(all || !numbers.is_empty(), "Name the comments, or all");
                let change = self.store.changes.get_mut(&id).expect("named");
                for number in &numbers {
                    ensure!(
                        (1..=change.comments.len() as u64).contains(number),
                        "No comment {number}"
                    );
                }
                let mut marked = 0;
                for (i, comment) in change.comments.iter_mut().enumerate() {
                    if all || numbers.contains(&(i as u64 + 1)) {
                        comment.state = CommentState::Addressed;
                        marked += 1;
                    }
                }
                change.active_ms = now_ms();
                self.save()?;
                Ok(json!({"id": id, "addressed": marked}))
            }
            "close" => {
                let id = self.named(args, caller)?;
                ensure!(
                    self.may_change_id(caller, &id),
                    "Only its agent, a manager of it, or the owner closes it"
                );
                let change = self.store.changes.get_mut(&id).expect("named");
                ensure!(
                    change.state != State::Merged || args["force"] == true,
                    "It is merged already"
                );
                change.close(now_ms());
                self.save()?;
                Ok(self.summary(&self.store.changes[&id]))
            }
            "forget" => {
                ensure!(
                    caller.owner,
                    "Only the owner forgets a change, from their own shell"
                );
                let id = args["id"].as_str().context("Name the change")?.to_owned();
                let change = self
                    .store
                    .changes
                    .remove(&id)
                    .with_context(|| format!("No change {id}"))?;
                if let Ok(mirror) = self.mirror(&change.repo.common) {
                    let _ = mirror.unpin(&format!("{id}/"));
                }
                self.index
                    .retain(|page, _| comments::page_change(page).as_deref() != Some(id.as_str()));
                self.snapshots.remove(&id);
                self.save()?;
                Ok(json!({"id": id, "forgotten": true}))
            }
            other => bail!("Unknown command {other}"),
        }
    }

    fn may_change_id(&self, caller: &Caller, id: &str) -> bool {
        self.store
            .changes
            .get(id)
            .is_some_and(|change| self.may_change(caller, change))
    }

    fn open(&mut self, args: &Value, caller: &Caller) -> Result<Value> {
        let title = args["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty() && title.chars().count() <= 200)
            .context("Give the change a title of at most 200 characters")?
            .to_owned();
        let owner = match (caller.conversation_key.clone(), args["agent"].as_str()) {
            (_, Some(agent)) if caller.owner => agent.to_owned(),
            (Some(key), None) => key,
            (_, Some(_)) => bail!("An agent opens changes for itself"),
            (None, None) => bail!("Run it from the agent's own shell, or name --agent"),
        };
        let cwd = args["cwd"]
            .as_str()
            .filter(|_| caller.owner)
            .or(caller.cwd.as_deref())
            .context("No working directory")?;
        let place = caller.place(cwd)?;
        self.mirror(&place.common)?.fetch(&place.common)?;
        self.stamps
            .insert(place.common.clone(), git::refs_stamp(&place.common));
        let base = match args["base"].as_str() {
            Some(base) => base.to_owned(),
            None => self.default_base(&place.common)?,
        };
        let range = match args["range"].as_str() {
            Some(range) => {
                let (from, to) = range.split_once("..").context("A range is FROM..TO")?;
                let mirror = self.mirror(&place.common)?;
                let from = mirror
                    .resolve(from)
                    .with_context(|| format!("No commit {from}"))?;
                let to = mirror
                    .resolve(to)
                    .with_context(|| format!("No commit {to}"))?;
                Some((from, to))
            }
            None => None,
        };
        let branch = args["branch"]
            .as_str()
            .map(str::to_owned)
            .or(place.branch.clone());
        if range.is_none() {
            let branch = branch
                .as_deref()
                .context("Detached HEAD: name --branch, or a --range")?;
            ensure!(
                branch != base,
                "You are on {base}, the base: commit on a branch of your own, or open a --range"
            );
            ensure!(
                self.mirror(&place.common)?.has_branch(branch),
                "No branch {branch}"
            );
            if let Some(open) = self.store.changes.values().find(|c| {
                c.owner == owner
                    && c.state == State::Open
                    && c.repo.common == place.common
                    && c.branch.as_deref() == Some(branch)
                    && c.range.is_none()
            }) {
                bail!(
                    "{branch} already has your open change {} ({}): run `vendetta diff update`",
                    open.id,
                    open.title
                );
            }
        }
        let id = self.start(StartChange {
            owner,
            place: &place,
            sandbox: caller.sandbox.clone(),
            base,
            branch,
            range,
            title,
        })?;
        Ok(self.summary(&self.store.changes[&id]))
    }

    /// Opens a change and follows it. Its id.
    pub(crate) fn start(&mut self, change_req: StartChange<'_>) -> Result<String> {
        let StartChange {
            owner,
            place,
            sandbox,
            base,
            branch,
            range,
            title,
        } = change_req;
        let who = self.context.people.get(&owner).cloned().unwrap_or_default();
        // A deleted chat run again: its old deletion says nothing of a new change.
        let chat_deleted = self
            .deleted
            .as_ref()
            .is_some_and(|deleted| deleted.contains(&owner));
        let now = now_ms();
        let id = self.store.new_id(&format!(
            "{owner}\n{}\n{title}\n{now}",
            place.common.display()
        ));
        let mut change = Change {
            id: id.clone(),
            title,
            repo: store::Repo {
                common: place.common.clone(),
                top: place.top.clone(),
                remote: git::origin_page(&place.common),
                sandbox,
            },
            branch,
            base,
            range,
            owner,
            owner_title: who.title,
            project: if who.project.is_empty() {
                place
                    .top
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                who.project
            },
            created_ms: now,
            closed_ms: None,
            state: State::Open,
            revisions: Vec::new(),
            merged: None,
            branch_gone: false,
            chat_deleted,
            pr: None,
            comments: Vec::new(),
            active_ms: now,
            checked: None,
            wait: None,
            judged: None,
        };
        change.refresh(self.mirror(&place.common)?, false, now)?;
        ensure!(
            !change.revisions.is_empty(),
            "Nothing to show: {} has no commits",
            change.branch.as_deref().unwrap_or("the range")
        );
        self.store.changes.insert(id.clone(), change);
        self.context
            .uncovered
            .remove(&self.store.changes[&id].owner);
        self.save()?;
        self.watch.watch(&self.watched());
        Ok(id)
    }
}
