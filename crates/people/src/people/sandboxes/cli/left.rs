//! What a sandbox's clone holds and the owner's repository does not: what
//! `status` lists, and what deleting the clone and what is beside it, or a
//! project's folder, would lose. What could not be read is said so, never "none".

use super::super::{
    Sandbox,
    clone::{self, All, At, Beside, Loose, lacking, owner_git as git, unknown_heads},
    container::plural,
    provisioner::{Container, DEADLINE, Status},
};
use super::{Sandboxes, lifecycle::owns_volume};
use anyhow::{Context, Result, anyhow, ensure};
use std::path::Path;

/// What the sandbox holds, `all` of it or its clone's branches alone: read in
/// it while it runs, else in a throwaway run on its volumes, of its container's
/// image or, with no container, of the one there.
pub(super) fn holds(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: Option<&Container>,
    all: bool,
) -> Result<All> {
    let runtime = context.on(sandbox)?;
    if container.is_some_and(|container| container.status == Status::Running) {
        return clone::read(&runtime, sandbox, At::Running, all);
    }
    // A run on a volume that is not there would make it.
    let clone = if sandbox.mounts() {
        sandbox.clone.try_exists()?
    } else {
        owns_volume(context, sandbox, &sandbox.clone_volume)?
    };
    let tools = all && owns_volume(context, sandbox, &sandbox.tools_volume)?;
    if !clone && !tools {
        return Ok((Ok(None), Ok(Beside::new())));
    }
    let image = match container {
        Some(container) => container.image.clone(),
        None => {
            let built = context.images_for(sandbox)?.built()?;
            let tag = built.map(|built| built.tag).unwrap_or_default();
            ensure!(
                !tag.is_empty() && runtime.image_id(&tag)?.is_some(),
                "it has no container, and no sandbox image is there to read its clone with"
            );
            tag
        }
    };
    let at = At::Image {
        image: &image,
        clone,
        tools,
    };
    clone::read(&runtime, sandbox, at, all)
}

/// Branches in a mounted clone whose commits the owner's repo does not have.
pub(crate) fn unfetched_here(sandbox: &Sandbox) -> Result<Vec<String>> {
    if !sandbox.clone.try_exists()? {
        return Ok(Vec::new());
    }
    let clone = format!("file://{}", sandbox.clone.display());
    let mut remote = git(&sandbox.repo);
    remote.args([
        "-c",
        "protocol.file.allow=always",
        "ls-remote",
        "--heads",
        &clone,
    ]);
    // What answers is the sandbox's own, and may never.
    let what = "Listing the sandbox's branches";
    let heads = vendetta_provision::bounded_whole(remote, DEADLINE)
        .with_context(|| what.to_owned())?
        .checked(what)?;
    unknown_heads(&sandbox.repo, &heads)
}

/// The clone's branches whose commits the owner's repo lacks, wherever the
/// clone is.
pub(super) fn unfetched(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: Option<&Container>,
) -> Result<Vec<String>> {
    if sandbox.mounts() {
        return unfetched_here(sandbox);
    }
    match holds(context, sandbox, container, false)?.0? {
        Some(holds) => unknown_heads(&sandbox.repo, &holds.heads),
        None => Ok(Vec::new()),
    }
}

/// What deleting a sandbox's volumes, or a project's folder, would lose.
#[derive(Default)]
pub(crate) struct Left {
    /// Its branches not fetched.
    pub branches: Vec<String>,
    /// What no fetch brings.
    pub loose: Loose,
    /// What could not be read, each with why.
    pub unread: Vec<(&'static str, String)>,
    /// What is beside the clone.
    pub beside: Beside,
}

/// One thing that would be lost.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Loss {
    pub said: String,
    /// What the consent is to: `said`, or without why it could not be read,
    /// which differs from one reading to the next. Files in no repository need
    /// none.
    pub agreed: Option<String>,
}

/// [`Left`] of `sandbox`, whose container is `container`.
pub(crate) fn left(context: &Sandboxes, sandbox: &Sandbox, container: Option<&Container>) -> Left {
    let mut left = Left::default();
    let mut heads = String::new();
    let all = holds(context, sandbox, container, true);
    match left.itself(all) {
        Ok(holds) => (left.loose, heads) = (in_none(&sandbox.repo, holds.loose), holds.heads),
        Err(error) if sandbox.mounts() => left.missed("changes", &error),
        Err(error) => left.missed("branches and changes", &error),
    }
    // This host's git reads the branches of a clone here, whatever runs it.
    let branches = if sandbox.mounts() {
        unfetched_here(sandbox)
    } else {
        unknown_heads(&sandbox.repo, &heads)
    };
    match branches {
        Ok(branches) => left.branches = branches,
        Err(error) => left.missed("branches", &error),
    }
    left
}

/// `loose`, less the commits `repo` has.
fn in_none(repo: &Path, mut loose: Loose) -> Loose {
    let all: Vec<&str> = loose.commits.iter().map(String::as_str).collect();
    loose.commits = lacking(repo, &all);
    loose
}

/// `a`, `a and b`, `a, b, and c`.
fn listed(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

impl Left {
    /// [`Left`] of a project's own `folder`.
    pub(crate) fn of(folder: &Path) -> Self {
        let mut left = Self::default();
        match left.itself(clone::read_folder(folder)) {
            Ok(holds) => left.loose = holds.loose,
            Err(error) => left.missed("changes and commits", &error),
        }
        left
    }

    /// What the clone or the folder itself holds, what is beside it noted.
    fn itself(&mut self, all: Result<All>) -> Result<clone::Holds> {
        let (clone, beside) = all.unwrap_or_else(|error| (Err(anyhow!("{error:#}")), Err(error)));
        match beside {
            Ok(beside) => self.beside = beside,
            Err(error) => self.missed("other folders", &error),
        }
        clone.map(Option::unwrap_or_default)
    }

    pub(super) fn missed(&mut self, what: &'static str, error: &anyhow::Error) {
        // It may quote what an agent named.
        let why = format!("{error:#}").replace(char::is_control, "?");
        self.unread.push((what, why));
    }

    /// The same, read once it was stopped, `before` while it ran: a worktree
    /// outside the clone and `~/projects`, which only the running sandbox could
    /// read, is as it was then.
    pub(super) fn since(mut self, before: &Self) -> Self {
        let beside = self.beside.iter_mut();
        let beside = beside.filter_map(|(name, now)| Some((now, before.beside.get(name)?)));
        for (now, before) in beside.chain([(&mut self.loose, &before.loose)]) {
            let unseen = std::mem::take(&mut now.unseen);
            // One whose repository is elsewhere is read there alone.
            if let [folder] = &unseen[..]
                && *now == Loose::default()
                && (before.unread.is_some() || before.changes.contains_key(folder))
            {
                *now = before.clone();
                continue;
            }
            for folder in unseen {
                match before.changes.get(&folder) {
                    Some(count) => {
                        now.changes.insert(folder, *count);
                    }
                    None => now.unseen.push(folder),
                }
            }
        }
        self
    }

    /// What of it, all that is in `place`, would be lost: what is known, and
    /// each thing that could not be read.
    pub(crate) fn losses(&self, place: &str) -> Vec<Loss> {
        let Loose {
            changes,
            stashes,
            unfinished,
            commits,
            unpushed,
            unpushed_beside,
            unseen,
            files,
            unread,
        } = &self.loose;
        let unpushed = unpushed.len() + unpushed_beside;
        let fetches = format!(" not fetched ({})", self.branches.join(", "));
        let parts: Vec<String> = [
            (
                changes.values().sum(),
                "change",
                "changes",
                " not committed",
            ),
            (*stashes, "stash", "stashes", ""),
            (
                *unfinished,
                "rebase or merge",
                "rebases or merges",
                " not finished",
            ),
            (commits.len(), "commit", "commits", " on no branch"),
            (unpushed, "commit", "commits", " not pushed"),
            (self.branches.len(), "branch", "branches", &fetches),
        ]
        .into_iter()
        .filter(|(count, ..)| *count > 0)
        .map(|(count, one, many, more)| format!("{}{more}", plural(count, one, many)))
        .collect();
        let mut losses = Vec::new();
        if !parts.is_empty() {
            let said = format!("In {place}, {} would be lost", listed(&parts));
            losses.push(Loss {
                agreed: Some(said.clone()),
                said,
            });
        }
        let only = "only the running sandbox reads a worktree outside its clone and ~/projects: \
                    start it first";
        let outside = unseen
            .iter()
            .map(|folder| (format!("changes in {folder}"), only));
        let some = unread.iter().map(|why| ("some of it", why));
        let unread = (self.unread.iter().map(|(what, why)| (*what, why)))
            .chain(some)
            .map(|(what, why)| (what.to_owned(), why.as_str()));
        losses.extend(unread.chain(outside).map(|(what, why)| Loss {
            said: format!(
                "In {place}, {what} could not be read ({why}): work there that is nowhere else \
                 would be lost"
            ),
            agreed: Some(format!("In {place}, {what} not read")),
        }));
        if *files > 0 {
            let (one, many) = ("file in no repository goes", "files in no repository go");
            losses.push(Loss {
                said: format!("In {place}, {} too", plural(*files, one, many)),
                agreed: None,
            });
        }
        // Which ones it had no time for differs from one reading to the next: one
        // consent is then to all of them.
        let late = self.late(place);
        losses.extend(late.iter().map(|late| Loss {
            said: late.clone(),
            agreed: Some(late.clone()),
        }));
        let first = losses.len();
        for (name, loose) in &self.beside {
            let one = Self {
                loose: loose.clone(),
                ..Self::default()
            };
            losses.extend(if name.starts_with('/') {
                one.losses(name)
            } else {
                one.losses(&format!("{place}'s {name}"))
            });
        }
        for loss in &mut losses[first..] {
            if late.is_some() && loss.agreed.is_some() {
                loss.agreed.clone_from(&late);
            }
        }
        losses
    }

    /// Said once some of what is beside the clone in `place` was not read in time.
    fn late(&self, place: &str) -> Option<String> {
        let late = |loose: &Loose| loose.unread.as_deref() == Some(clone::LATE);
        self.beside.values().any(late).then(|| {
            format!(
                "In {place}, not all of the other folders could be read in time: everything in \
                 them goes"
            )
        })
    }

    /// Refuses while anything that needs consent would be lost, or could not be
    /// read.
    pub(super) fn nothing(&self, name: &str) -> Result<()> {
        let losses = self.losses(name);
        let none = losses.iter().all(|loss| loss.agreed.is_none());
        // No fetch brings what is beside the clone.
        let beside = format!("In {name}'s ");
        let late = self.late(name);
        let agreed = |loss: &Loss| {
            let agreed = loss.agreed.as_ref();
            agreed.is_some_and(|it| it.starts_with(&beside) || late.as_ref() == Some(it))
        };
        let brings = if losses.iter().any(agreed) {
            "its clone's branches, and only those; push the rest from inside it."
        } else {
            "its branches, and only those;"
        };
        let losses: Vec<String> = losses.into_iter().map(|loss| loss.said).collect();
        ensure!(
            none,
            "{}. vendetta sandbox fetch {name} brings {brings} --force deletes it all, ignored \
             files too",
            losses.join(". ")
        );
        Ok(())
    }
}
