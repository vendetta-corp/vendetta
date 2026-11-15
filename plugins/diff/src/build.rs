//! A change's views, built on request: Branch vs base, Commits and one
//! commit, and Uncommitted. Each reads only what its first screen shows:
//! files and counts first, the patches of the files it puts on the page, and
//! the rest when the owner opens them; the comments sit on the lines that
//! hold their content.

use crate::{
    Plugin, comments, diff,
    git::FileStat,
    now_ms, pages,
    store::{Change, Comment, CommentState, WorkAnchor},
    views::{self, Part, ThreadView, View, ViewFile},
    work,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{collections::HashMap, rc::Rc};

/// What the first screen spends on hunks before later files come on request.
const FIRST: usize = 200 * 1024;
/// How many files the first screen shows with their hunks.
const FIRST_FILES: usize = 40;
/// What a page spends on hunks at most, files the owner opened included.
const MOST: usize = 1800 * 1024;
/// Commits a list shows at a time.
const COMMITS: usize = 200;
/// Files a view shows at a time.
const FILES: usize = 300;

/// What a built page holds, to read the owner's marks on it back.
#[derive(Default)]
pub struct PageIndex {
    /// The revision it shows, or that was latest when built.
    pub rev: u32,
    /// The commit it shows.
    pub commit: Option<String>,
    /// HEAD of the work tree it shows.
    pub head: Option<String>,
    pub parts: HashMap<String, Part>,
    pub files: HashMap<String, String>,
}

/// A file as a view lists it, before its hunks.
struct Listed {
    path: String,
    old_path: Option<String>,
    status: &'static str,
    add: u32,
    del: u32,
    binary: bool,
    generated: bool,
    /// Too large to read: listed only.
    skipped: bool,
}

fn status_word(stat: &FileStat) -> &'static str {
    match (stat.binary, stat.letter) {
        (true, _) => "binary",
        (_, 'A') => "added",
        (_, 'D') => "deleted",
        (_, 'R' | 'C') => "renamed",
        _ => "modified",
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

impl Plugin {
    /// Builds one of a change's views; `None` when the page is no view.
    pub(crate) fn build_view(&mut self, page: &str) -> Result<Option<Value>> {
        let Some((id, shows)) = comments::page_of(page) else {
            return Ok(None);
        };
        let change = self
            .store
            .changes
            .get(&id)
            .context("No such change")?
            .clone();
        Ok(Some(match (page.split('-').next(), shows) {
            (Some("commits"), comments::Shows::Revision(n)) => {
                self.commits_page(page, &change, n)?
            }
            (_, comments::Shows::Revision(n)) => self.branch_page(page, &change, n)?,
            (_, comments::Shows::Commit(short)) => self.commit_page(page, &change, &short)?,
            (_, comments::Shows::Work) => self.work_page(page, &change)?,
        }))
    }

    fn revision_of(change: &Change, n: Option<u32>) -> Result<&crate::store::Revision> {
        match n {
            Some(n) => change.revision(n).context("No such revision"),
            None => change.latest().context("It has no commits yet"),
        }
    }

    /// The pages each view of this change opens as, at revision `n` if named.
    fn view_pages(change: &Change, n: Option<u32>) -> [String; 3] {
        let suffix = n.map(|n| format!("-r{n}")).unwrap_or_default();
        [
            format!("change-{}{suffix}", change.id),
            format!("commits-{}{suffix}", change.id),
            format!("work-{}", change.id),
        ]
    }

    fn segmented(&self, change: &Change, n: Option<u32>, selected: View, commits: usize) -> Value {
        let pages = Self::view_pages(change, n);
        let uncommitted = self
            .snapshots
            .get(&change.id)
            .map(|s| s.files.len() + s.more);
        views::segmented(
            selected,
            &change.base,
            [&pages[0], &pages[1], &pages[2]],
            commits,
            uncommitted,
        )
    }

    /// The first files a view shows, more as the owner asks; how many it leaves out.
    fn shown_files(&self, page: &str, mut files: Vec<Listed>) -> (Vec<Listed>, usize) {
        let limit = self
            .more
            .get(&format!("{page}\nfiles"))
            .copied()
            .unwrap_or(FILES);
        let hidden = files.len().saturating_sub(limit);
        files.truncate(limit);
        (files, hidden)
    }

    /// The "more files" button, when files are left out.
    fn more_files(hidden: usize) -> Vec<(String, Value)> {
        if hidden == 0 {
            return Vec::new();
        }
        vec![(
            "more-files".to_owned(),
            json!({"kind": "button", "style": "secondary",
            "label": format!("Show {} more of {hidden} files", FILES.min(hidden)),
            "on": {"action": "more", "args": {"files": true}}}),
        )]
    }

    /// Which files a page puts its hunks on: the first few while within the
    /// first screen's budget, and those the owner opened while within the page's.
    fn choose(&self, page: &str, files: &[Listed]) -> Vec<(bool, Option<&'static str>)> {
        let mut spent = 0usize;
        let mut shown = 0usize;
        files
            .iter()
            .map(|file| {
                let reason = if file.binary {
                    Some("binary")
                } else if diff::lockfile(&file.path) {
                    Some("lockfile")
                } else if file.generated {
                    Some("generated")
                } else if file.skipped || file.add + file.del > pages::LARGE {
                    Some("large")
                } else {
                    None
                };
                // About what a line costs on the page, its numbers and marks included.
                let cost = (file.add + file.del + 6) as usize * 90;
                let opened = self
                    .expanded
                    .contains(&(page.to_owned(), file.path.clone()));
                let inline = if file.binary || file.skipped {
                    false
                } else if opened {
                    // Opened, it always comes, up to what the page holds.
                    true
                } else {
                    reason.is_none() && shown < FIRST_FILES && spent + cost <= FIRST
                };
                if inline {
                    spent += cost;
                    shown += 1;
                }
                (inline, reason)
            })
            .collect()
    }

    /// Turns listed files and their patches into a view's files, and records
    /// what the page holds for marks.
    fn view_files(
        files: &[Listed],
        chosen: &[(bool, Option<&'static str>)],
        patch: impl Fn(&str) -> Option<Rc<diff::File>>,
        item: &dyn Fn(&str) -> String,
        index: &mut PageIndex,
    ) -> Vec<ViewFile> {
        let mut room = MOST;
        files
            .iter()
            .zip(chosen)
            .map(|(file, (inline, reason))| {
                let mut parts = if *inline {
                    patch(&file.path)
                        .map(|patch| views::hunk_parts(&file.path, &patch, &item(&file.path)))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                // The page holds at most so much: past it, the file says so.
                let mut cut = false;
                let mut kept = 0;
                for part in &parts {
                    let size = serde_json::to_string(&part.node).map_or(0, |t| t.len());
                    if size > room {
                        cut = true;
                        break;
                    }
                    room -= size;
                    kept += 1;
                }
                parts.truncate(kept);
                index
                    .files
                    .insert(views::file_key(&file.path), file.path.clone());
                for part in &parts {
                    index.parts.insert(part.key.clone(), part.clone());
                }
                ViewFile {
                    path: file.path.clone(),
                    old_path: file.old_path.clone(),
                    status: file.status,
                    add: file.add,
                    del: file.del,
                    reason: *reason,
                    lazy: !inline,
                    bare: file.binary || file.skipped,
                    parts,
                    cut,
                }
            })
            .collect()
    }

    /// Comments placed on a view's files.
    fn threads(
        &self,
        change: &Change,
        files: &[ViewFile],
        wanted: impl Fn(&Comment) -> Option<(String, bool)>,
    ) -> Vec<ThreadView> {
        let mut out = Vec::new();
        for comment in &change.comments {
            let Some((origin, own)) = wanted(comment) else {
                continue;
            };
            let Some(file) = files.iter().find(|f| f.path == comment.path) else {
                continue;
            };
            let parts: Vec<&Part> = file.parts.iter().collect();
            let placed = comments::place(comment, &parts, !file.lazy);
            let (at, outdated) = match placed {
                Ok(at) => (at, comment.outdated),
                // Elsewhere than where it was made, it shows only where its line is.
                Err(()) if !own => continue,
                Err(()) => (None, true),
            };
            if !own && at.is_none() && comment.line_hash.is_some() {
                continue;
            }
            let state = if outdated {
                "outdated"
            } else if comment.state == CommentState::Addressed {
                "addressed"
            } else {
                "open"
            };
            let mut kicker = format!("Mark {}", comment.mark);
            if !origin.is_empty() {
                kicker.push_str(" · ");
                kicker.push_str(&origin);
            }
            if outdated {
                kicker.push_str(", changed since");
            } else if at.is_none() && file.lazy && comment.line.is_some() {
                kicker.push_str(" · load the diff for its line");
            }
            let note = self
                .texts
                .notes
                .get(&(comment.message.clone(), comment.mark))
                .cloned()
                .unwrap_or_else(|| "This note is no longer in the chat's recent history".into());
            let mut items = vec![("owner".to_owned(), note, comment.sent_ms)];
            if let Some((reply, at)) = self.texts.replies.get(&comment.message) {
                items.push(("agent".to_owned(), reply.clone(), *at));
            }
            out.push(ThreadView {
                key: views::h12(&format!("{}\n{}", comment.message, comment.mark)),
                number: comment.mark,
                path: comment.path.clone(),
                at,
                state,
                kicker,
                items,
            });
        }
        out
    }

    fn header_title(change: &Change) -> String {
        change.title.clone()
    }

    /// Branch vs base: the branch's whole diff against where it forked.
    fn branch_page(&mut self, page: &str, change: &Change, n: Option<u32>) -> Result<Value> {
        let revision = Self::revision_of(change, n)?.clone();
        let latest = change.latest().map_or(revision.n, |r| r.n);
        self.mirror(&change.repo.common)?;
        let mirror = &self.mirrors[&change.repo.common];
        let base_tip = change.base_ref(mirror).and_then(|r| mirror.resolve(&r));
        let ahead = match &base_tip {
            Some(base) => self.cache.count(mirror, &revision.tip, base).unwrap_or(0),
            None => 0,
        };
        let set = self
            .cache
            .set(mirror, &revision.merge_base, &revision.tip)?;
        let files: Vec<Listed> = set
            .files
            .iter()
            .map(|f| Listed {
                path: f.path.clone(),
                old_path: f.old_path.clone(),
                status: status_word(f),
                add: f.add,
                del: f.del,
                binary: f.binary,
                generated: set.generated.contains(&f.path),
                skipped: false,
            })
            .collect();
        let (files, hidden) = self.shown_files(page, files);
        let chosen = self.choose(page, &files);
        let paths: Vec<&str> = files
            .iter()
            .zip(&chosen)
            .filter(|(_, c)| c.0)
            .map(|(f, _)| f.path.as_str())
            .collect();
        let mirror = &self.mirrors[&change.repo.common];
        let set = self
            .cache
            .load(mirror, &revision.merge_base, &revision.tip, &paths)?;
        // No revision in it: the same hunk keeps its node across revisions.
        let item = |path: &str| format!("change {} · {path}", change.id);
        let mut index = PageIndex {
            rev: revision.n,
            ..PageIndex::default()
        };
        let view_files = Self::view_files(&files, &chosen, |p| set.patch(p), &item, &mut index);
        let n_shown = revision.n;
        let threads = self.threads(change, &view_files, |c| {
            if c.rev == 0 || c.rev > n_shown {
                return None;
            }
            let origin = if c.work.is_some() {
                "from uncommitted".to_owned()
            } else if let Some(commit) = &c.commit {
                format!("on commit {}", &commit[..commit.len().min(8)])
            } else if c.rev < n_shown {
                format!("from r{}", c.rev)
            } else {
                String::new()
            };
            Some((origin, true))
        });
        let state = pages::state_words(change);
        let branch = change.branch.as_deref().unwrap_or("fixed range");
        let mut subtitle = format!(
            "{} · {branch} → {} · {state} · r{}{}",
            self.context.title_of(change),
            change.base,
            revision.n,
            if latest > 1 {
                format!(" of {latest}")
            } else {
                String::new()
            }
        );
        if ahead > 0 {
            subtitle.push_str(&format!(
                " · {} is {} ahead",
                change.base,
                plural(ahead as usize, "commit", "commits")
            ));
        }
        let mut header = json!({"kind": "header", "title": Self::header_title(change), "subtitle": subtitle, "trailing": []});
        let mut notices = Vec::new();
        let mut extra = Vec::new();
        if let Some(pr) = &change.pr {
            extra.push((
                "pr".to_owned(),
                json!({"kind": "button", "label": format!("PR #{}", pr.number),
                "icon": {"symbol": "git"}, "style": "secondary", "on": {"url": pr.url}}),
            ));
            header["trailing"] = json!(["pr"]);
        }
        notices.extend(pages::change_notices(change, revision.n, latest));
        if change.revisions.len() > 1 {
            let (key, list, rows) = pages::revision_rows(change, revision.n);
            extra.extend(rows);
            notices.push((key, list));
        }
        let segmented = self.segmented(change, n, View::Branch, revision.commits.len());
        let tree: Vec<(String, &'static str, u32, u32)> = view_files
            .iter()
            .map(|f| (f.path.clone(), f.status, f.add, f.del))
            .collect();
        let built = views::page(
            views::Page {
                id: page,
                title: &change.title,
                header,
                segmented,
                notices,
                tree,
                files: &view_files,
                threads: &threads,
                after: Self::more_files(hidden),
                extra,
                chat_key: &change.owner,
            },
            item,
        );
        self.index.insert(page.to_owned(), index);
        Ok(built)
    }

    /// The branch's commits, newest first, each opening its own diff.
    fn commits_page(&mut self, page: &str, change: &Change, n: Option<u32>) -> Result<Value> {
        let revision = Self::revision_of(change, n)?.clone();
        self.mirror(&change.repo.common)?;
        let mirror = &self.mirrors[&change.repo.common];
        let commits = self
            .cache
            .commits(mirror, &revision.merge_base, &revision.tip)?;
        let local = if change.repo.remote.is_some() {
            Some(self.cache.not_on_remote(mirror, &revision.tip)?)
        } else {
            None
        };
        let limit = self.more.get(page).copied().unwrap_or(COMMITS);
        let mut nodes = Vec::new();
        let mut keys = Vec::new();
        for commit in commits.iter().take(limit) {
            let short = &commit.sha[..12.min(commit.sha.len())];
            let key = format!("commit:{short}");
            let mut spans = vec![
                json!({"text": commit.author, "faint": true}),
                json!({"text": format!("+{} −{}", commit.add, commit.del), "mono": true}),
                json!({"time": commit.time_ms, "style": "age"}),
            ];
            if local.as_ref().is_some_and(|l| !l.contains(&commit.sha)) {
                spans.insert(1, json!({"text": "pushed", "faint": true}));
            }
            spans.insert(
                0,
                json!({"text": &commit.sha[..8.min(commit.sha.len())], "mono": true}),
            );
            nodes.push((
                key.clone(),
                json!({"kind": "row",
                "title": commit.subject, "spans": spans,
                "on": {"page": format!("commit-{}-{short}", change.id)},
                "search": [commit.subject, commit.author, commit.sha]}),
            ));
            keys.push(key);
        }
        let mut after = Vec::new();
        if commits.len() > limit {
            after.push(("more".to_owned(), json!({"kind": "button", "style": "secondary",
                "label": format!("Show {} more", COMMITS.min(commits.len() - limit)), "on": {"action": "more"}})));
        }
        let list = json!({"kind": "list", "title": format!("{}, newest first", plural(commits.len(), "commit", "commits")),
            "children": keys, "empty": "No commits"});
        let header = json!({"kind": "header", "title": Self::header_title(change), "search": true,
            "search_label": "Search commits",
            "subtitle": format!("{} · {} → {} · r{}", self.context.title_of(change),
                change.branch.as_deref().unwrap_or("fixed range"), change.base, revision.n)});
        let segmented = self.segmented(change, n, View::Commits, commits.len());
        let notices = vec![("commits".to_owned(), list)];
        let built = views::page(
            views::Page {
                id: page,
                title: &change.title,
                header,
                segmented,
                notices,
                tree: Vec::new(),
                files: &[],
                threads: &[],
                after,
                extra: nodes,
                chat_key: &change.owner,
            },
            |_| String::new(),
        );
        self.index.insert(
            page.to_owned(),
            PageIndex {
                rev: revision.n,
                ..PageIndex::default()
            },
        );
        Ok(built)
    }

    /// One commit's own diff, against its first parent.
    fn commit_page(&mut self, page: &str, change: &Change, short: &str) -> Result<Value> {
        let sha = change
            .revisions
            .iter()
            .rev()
            .flat_map(|r| r.commits.iter())
            .map(|c| c.sha.clone())
            .find(|sha| sha.starts_with(short))
            .context("That commit is in none of the change's revisions")?;
        let latest = change.latest().map_or(0, |r| r.n);
        let revision = change.latest().context("No revision")?.clone();
        self.mirror(&change.repo.common)?;
        let mirror = &self.mirrors[&change.repo.common];
        let parent = mirror.parent(&sha);
        let stat = self
            .cache
            .commits(mirror, &revision.merge_base, &revision.tip)
            .ok()
            .and_then(|all| all.iter().find(|c| c.sha == sha).cloned());
        let local = if change.repo.remote.is_some() {
            Some(self.cache.not_on_remote(mirror, &revision.tip)?)
        } else {
            None
        };
        let set = self.cache.set(mirror, &parent, &sha)?;
        let files: Vec<Listed> = set
            .files
            .iter()
            .map(|f| Listed {
                path: f.path.clone(),
                old_path: f.old_path.clone(),
                status: status_word(f),
                add: f.add,
                del: f.del,
                binary: f.binary,
                generated: set.generated.contains(&f.path),
                skipped: false,
            })
            .collect();
        let (files, hidden) = self.shown_files(page, files);
        let chosen = self.choose(page, &files);
        let paths: Vec<&str> = files
            .iter()
            .zip(&chosen)
            .filter(|(_, c)| c.0)
            .map(|(f, _)| f.path.as_str())
            .collect();
        let mirror = &self.mirrors[&change.repo.common];
        let set = self.cache.load(mirror, &parent, &sha, &paths)?;
        let short8 = &sha[..8];
        let item = |path: &str| format!("change {} commit {short8} · {path}", change.id);
        let mut index = PageIndex {
            rev: latest,
            commit: Some(sha.clone()),
            ..PageIndex::default()
        };
        let view_files = Self::view_files(&files, &chosen, |p| set.patch(p), &item, &mut index);
        let threads = self.threads(change, &view_files, |c| {
            if c.commit.as_deref() == Some(sha.as_str()) {
                Some((String::new(), true))
            } else if c.rev > 0 {
                // A comment made elsewhere shows here where this commit added its line.
                Some((
                    if c.work.is_some() {
                        "from uncommitted".into()
                    } else {
                        format!("from r{}", c.rev)
                    },
                    false,
                ))
            } else {
                None
            }
        });
        let (subject, author, add, del) = stat
            .map(|s| (s.subject, s.author, s.add, s.del))
            .unwrap_or_else(|| (sha.clone(), String::new(), 0, 0));
        let mut header = json!({"kind": "header", "title": subject,
            "subtitle": format!("{short8} · {author} · +{add} −{del} · in {}", change.title), "trailing": []});
        let mut notices = Vec::new();
        let mut extra = Vec::new();
        notices.push((
            "back".to_owned(),
            json!({"kind": "button", "label": "Back to commits", "style": "ghost",
            "on": {"page": format!("commits-{}", change.id)}}),
        ));
        if let (Some(base), Some(local)) = (
            change.repo.remote.as_deref().and_then(crate::git::web_base),
            &local,
        ) && !local.contains(&sha)
        {
            extra.push(("forge".to_owned(), json!({"kind": "button", "label": "Open on the forge",
                "icon": {"symbol": "git"}, "style": "secondary", "on": {"url": format!("{base}/commit/{sha}")}})));
            header["trailing"] = json!(["forge"]);
        }
        let segmented = self.segmented(change, None, View::Commits, revision.commits.len());
        let tree: Vec<(String, &'static str, u32, u32)> = view_files
            .iter()
            .map(|f| (f.path.clone(), f.status, f.add, f.del))
            .collect();
        let built = views::page(
            views::Page {
                id: page,
                title: &change.title,
                header,
                segmented,
                notices,
                tree,
                files: &view_files,
                threads: &threads,
                after: Self::more_files(hidden),
                extra: Vec::new(),
                chat_key: &change.owner,
            },
            item,
        );
        self.index.insert(page.to_owned(), index);
        Ok(built)
    }

    /// Reads the change's work tree again.
    pub(crate) fn read_work(&mut self, change: &Change) -> Option<Rc<work::Snapshot>> {
        // A machine's clone is its container's: nothing of the host reads its work tree.
        if change.repo.machine.is_some() || !change.repo.top.is_dir() {
            self.snapshots.remove(&change.id);
            return None;
        }
        match work::read(&change.repo.top, &self.root.join("scratch"), now_ms()) {
            Ok(snapshot) => {
                let snapshot = Rc::new(snapshot);
                self.snapshots.insert(change.id.clone(), snapshot.clone());
                Some(snapshot)
            }
            Err(error) => {
                eprintln!(
                    "muxscope-diff: reading {}: {error:#}",
                    change.repo.top.display()
                );
                None
            }
        }
    }

    /// Uncommitted: staged, unstaged, and untracked changes, never part of a
    /// revision; read again whenever the page is opened (it is `fresh`) and at
    /// the agent's turn's end.
    fn work_page(&mut self, page: &str, change: &Change) -> Result<Value> {
        let reread = self.reread.remove(page) || !self.snapshots.contains_key(&change.id);
        let snapshot = if reread {
            self.read_work(change)
        } else {
            self.snapshots.get(&change.id).cloned()
        };
        let latest = change.latest().map_or(0, |r| r.n);
        let header = json!({"kind": "header", "title": Self::header_title(change),
            "subtitle": format!("{} · uncommitted in {}", self.context.title_of(change), change.repo.top.display())});
        let commits = change.latest().map_or(0, |r| r.commits.len());
        let segmented = self.segmented(change, None, View::Uncommitted, commits);
        let Some(snapshot) = snapshot else {
            let notice = json!({"kind": "notice", "kicker": "Not on this computer", "tone": "muted",
            "text": match &change.repo.machine {
                Some(machine) => format!("This change's work tree is in the machine {machine}: Uncommitted shows only work trees on this computer."),
                None => "This change's work tree is not on this computer: Uncommitted shows only work trees on this computer.".to_owned(),
            }});
            let built = views::page(
                views::Page {
                    id: page,
                    title: &change.title,
                    header,
                    segmented,
                    notices: vec![("missing".into(), notice)],
                    tree: Vec::new(),
                    files: &[],
                    threads: &[],
                    after: Vec::new(),
                    extra: Vec::new(),
                    chat_key: &change.owner,
                },
                |_| String::new(),
            );
            self.index.insert(
                page.to_owned(),
                PageIndex {
                    rev: latest,
                    ..PageIndex::default()
                },
            );
            return Ok(built);
        };
        let files: Vec<Listed> = snapshot
            .files
            .iter()
            .map(|f| Listed {
                path: f.path.clone(),
                old_path: None,
                status: f.kind.word(),
                add: f.add,
                del: f.del,
                binary: f.binary,
                generated: false,
                skipped: f.skipped,
            })
            .collect();
        let (files, hidden) = self.shown_files(page, files);
        let chosen = self.choose(page, &files);
        let item = |path: &str| format!("change {} uncommitted · {path}", change.id);
        let mut index = PageIndex {
            rev: latest,
            head: Some(snapshot.head.clone()),
            ..PageIndex::default()
        };
        let patches: HashMap<String, Rc<diff::File>> = snapshot
            .files
            .iter()
            .filter_map(|f| f.hunks.clone().map(|h| (f.path.clone(), Rc::new(h))))
            .collect();
        let view_files = Self::view_files(
            &files,
            &chosen,
            |p| patches.get(p).cloned(),
            &item,
            &mut index,
        );
        let threads = self.threads(change, &view_files, |c| {
            (c.work.is_some() && c.rev == 0).then(|| (String::new(), true))
        });
        let mut notices = vec![
            (
                "uncommitted".to_owned(),
                json!({"kind": "notice", "kicker": "Not committed yet", "tone": "ask",
                "text": format!("Staged, unstaged, and untracked changes in {}. They are never part of a revision or merged state; comments on them move to the commit that holds their line.", change.repo.top.display())}),
            ),
            (
                "read".to_owned(),
                json!({"kind": "row", "kicker": "Read",
                "spans": [{"time": snapshot.at_ms, "style": "age"}, {"text": "again when you open this view or the agent's turn ends", "faint": true}]}),
            ),
        ];
        if snapshot.files.is_empty() {
            notices.push((
                "clean".into(),
                json!({"kind": "empty", "title": "Nothing uncommitted",
                "text": "Every change in the work tree is committed."}),
            ));
        }
        if snapshot.more > 0 {
            notices.push((
                "more".into(),
                json!({"kind": "text", "style": "caption",
                "text": format!("{} more files changed, not shown", snapshot.more)}),
            ));
        }
        let tree: Vec<(String, &'static str, u32, u32)> = view_files
            .iter()
            .map(|f| (f.path.clone(), f.status, f.add, f.del))
            .collect();
        let built = views::page(
            views::Page {
                id: page,
                title: &change.title,
                header,
                segmented,
                notices,
                tree,
                files: &view_files,
                threads: &threads,
                after: Self::more_files(hidden),
                extra: Vec::new(),
                chat_key: &change.owner,
            },
            item,
        );
        self.index.insert(page.to_owned(), index);
        Ok(built)
    }

    /// A mark the owner sent on one of this plugin's pages, as a comment.
    pub(crate) fn comment_from(
        &mut self,
        sent: &comments::Sent,
        message: &str,
        sent_ms: i64,
    ) -> Result<Option<Comment>> {
        type Found = Option<(String, Option<(String, u32, String)>)>;
        let found = |index: &PageIndex| -> Found {
            if let Some(part) = index.parts.get(&sent.node) {
                let line = sent
                    .lines
                    .and_then(|(first, _)| comments::marked_line(part, first));
                return Some((part.path.clone(), line));
            }
            index.files.get(&sent.node).map(|path| (path.clone(), None))
        };
        if !self
            .index
            .get(&sent.page)
            .is_some_and(|i| found(i).is_some())
        {
            // Built before this plugin last started: build it again to read it.
            if let Some(built) = self.build_view(&sent.page).ok().flatten() {
                drop(built);
            }
        }
        let Some(index) = self.index.get(&sent.page) else {
            return Ok(None);
        };
        let Some((path, line)) = found(index) else {
            return Ok(None);
        };
        let (side, number, hash) = match line {
            Some((side, number, hash)) => (Some(side), Some(number), Some(hash)),
            None => (None, None, None),
        };
        let (rev, commit, work) = match (&index.head, &index.commit) {
            (Some(head), _) => (
                0,
                None,
                Some(WorkAnchor {
                    head: head.clone(),
                    hunk: sent.node.clone(),
                }),
            ),
            (None, Some(commit)) => (index.rev, Some(commit.clone()), None),
            (None, None) => (index.rev, None, None),
        };
        Ok(Some(Comment {
            message: message.to_owned(),
            mark: sent.mark,
            rev,
            path,
            side,
            line: number,
            state: CommentState::Open,
            sent_ms,
            line_hash: hash,
            commit,
            work,
            outdated: false,
        }))
    }

    /// Moves the uncommitted comments whose file a new revision changed onto
    /// it: on the line with their content, else outdated. Whether any moved.
    pub(crate) fn carry(&mut self, id: &str) -> Result<bool> {
        let change = self
            .store
            .changes
            .get(id)
            .context("No such change")?
            .clone();
        let Some(revision) = change.latest().cloned() else {
            return Ok(false);
        };
        let waiting: Vec<usize> = change
            .comments
            .iter()
            .enumerate()
            .filter(|(_, c)| c.rev == 0 && c.work.is_some())
            .map(|(i, _)| i)
            .collect();
        if waiting.is_empty() {
            return Ok(false);
        }
        self.mirror(&change.repo.common)?;
        let mirror = &self.mirrors[&change.repo.common];
        let paths: Vec<String> = waiting
            .iter()
            .map(|i| change.comments[*i].path.clone())
            .collect();
        let set = self
            .cache
            .set(mirror, &revision.merge_base, &revision.tip)?;
        let present: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|p| set.files.iter().any(|f| f.path == *p))
            .collect();
        if present.is_empty() {
            return Ok(false);
        }
        let set = self
            .cache
            .load(mirror, &revision.merge_base, &revision.tip, &present)?;
        let mut moves = Vec::new();
        for i in waiting {
            let comment = &change.comments[i];
            if !present.contains(&comment.path.as_str()) {
                continue;
            }
            let parts = set
                .patch(&comment.path)
                .map(|patch| views::hunk_parts(&comment.path, &patch, ""))
                .unwrap_or_default();
            let refs: Vec<&Part> = parts.iter().collect();
            moves.push((i, comments::carry(comment, &refs)));
        }
        let moved = !moves.is_empty();
        let stored = self.store.changes.get_mut(id).context("No such change")?;
        for (i, line) in moves {
            let comment = &mut stored.comments[i];
            comment.rev = revision.n;
            match line {
                Some(line) => {
                    comment.side = Some("new".into());
                    comment.line = Some(line);
                }
                None => comment.outdated = true,
            }
        }
        if moved {
            self.save()?;
        }
        Ok(moved)
    }

    /// The owner opened a file whose hunks were not on the page, or asked for
    /// more commits: the page is built again, and only what is new travels.
    pub(crate) fn load(&mut self, page: &str, args: &Value, more: bool) -> Result<()> {
        if more && args["files"] == true {
            *self.more.entry(format!("{page}\nfiles")).or_insert(FILES) += FILES;
        } else if more {
            *self.more.entry(page.to_owned()).or_insert(COMMITS) += COMMITS;
        } else {
            let file = args["file"].as_str().context("Name the file")?;
            self.expanded.insert((page.to_owned(), file.to_owned()));
        }
        // A work page loads from the snapshot it showed, not a new read.
        let Some(built) = self.build_view(page)? else {
            bail!("No such page")
        };
        self.client
            .call_timeout("ui_set_page", built, crate::CALL_TIME)?;
        Ok(())
    }
}
