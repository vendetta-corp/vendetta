//! What a sandbox's clone holds and the owner's repository does not: what
//! `status` lists, and what deleting the clone, or a project's folder, would
//! lose. What could not be read is said so, never "none".

use super::super::{
    Sandbox,
    clone::{self, At, Loose, lacking, owner_git as git, unknown_heads},
    container::{plural, run as checked},
    provisioner::{Container, Image, Status},
    ssh_hosts,
};
use super::{Sandboxes, lifecycle::own_volume};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

/// What the clone holds, all of it or its branches alone: read in the sandbox
/// while it runs, else in a throwaway run on the clone, of its container's
/// image or, with no container, of the one there. `None` when no clone was
/// ever finished.
pub(super) fn clone_holds(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: Option<&Container>,
    all: bool,
) -> Result<Option<clone::Holds>> {
    let runtime = context.on(sandbox)?;
    if container.is_some_and(|container| container.status == Status::Running) {
        return clone::read(&runtime, sandbox, At::Running, all);
    }
    // A run on a volume that is not there would make it.
    let whose = if sandbox.mounts() {
        if !sandbox.clone.try_exists()? {
            return Ok(None);
        }
        None
    } else {
        let Some(volume) = own_volume(context, sandbox, &sandbox.clone_volume)? else {
            return Ok(None);
        };
        volume.user
    };
    let reference = match container {
        Some(container) => container.image.clone(),
        None => image_there(context, sandbox)?
            .context("it has no container, and no sandbox image is there to read its clone with")?,
    };
    // Read as whose it is: the image built last may have another user.
    let user = match whose {
        Some(user) => user,
        None => context.images_for(sandbox)?.runtime.image_user()?,
    };
    let image = Image { reference, user };
    clone::read(&runtime, sandbox, At::Image(&image), all)
}

/// An image `sandbox`'s runtime has, to read its clone with: the one built
/// last, or where it is pulled the one its host pulled last, as nobody may
/// have pushed a newer one.
fn image_there(context: &Sandboxes, sandbox: &Sandbox) -> Result<Option<String>> {
    let runtime = context.on(sandbox)?;
    if let Some((on, _)) = &sandbox.on_host
        && runtime.pulls()?.is_some()
    {
        return Ok(ssh_hosts::pulled(&context.state, on));
    }
    let Some(built) = context.images_for(sandbox)?.built()? else {
        return Ok(None);
    };
    // The record outlives the image.
    Ok(runtime.image_id(&built.tag)?.map(|_| built.tag))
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
    let heads = checked(remote, "Listing the sandbox's branches")?;
    unknown_heads(&sandbox.repo, &heads)
}

/// The clone's branches whose commits the owner's repo lacks, wherever the
/// clone is. A look starts nothing where an image is pulled: a sandbox that
/// does not run there is one whose branches are not read.
pub(super) fn unfetched(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: Option<&Container>,
) -> Result<Vec<String>> {
    if sandbox.mounts() {
        return unfetched_here(sandbox);
    }
    let runs = container.is_some_and(|container| container.status == Status::Running);
    if !runs && context.pulls(sandbox)? {
        if container.is_none() && own_volume(context, sandbox, &sandbox.clone_volume)?.is_none() {
            return Ok(Vec::new());
        }
        let (is, then) = match container {
            Some(_) => ("does not run", "start"),
            None => ("has no container", "create"),
        };
        bail!(
            "it {is}, and reading them would start one for it: vendetta sandbox {then} {} first",
            sandbox.name
        );
    }
    match clone_holds(context, sandbox, container, false)? {
        Some(holds) => unknown_heads(&sandbox.repo, &holds.heads),
        None => Ok(Vec::new()),
    }
}

/// What deleting a sandbox's clone, or a project's folder, would lose.
#[derive(Default)]
pub(crate) struct Left {
    /// Its branches not fetched.
    pub branches: Vec<String>,
    /// What no fetch brings.
    pub loose: Loose,
    /// What could not be read, each with why.
    pub unread: Vec<(&'static str, String)>,
}

/// One thing that would be lost.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Loss {
    pub said: String,
    /// What the consent is to: `said`, or without why it could not be read,
    /// which differs from one reading to the next.
    pub agreed: String,
}

/// [`Left`] of `sandbox`, whose container is `container`.
pub(crate) fn left(context: &Sandboxes, sandbox: &Sandbox, container: Option<&Container>) -> Left {
    let mut left = Left::default();
    let mut heads = String::new();
    match clone_holds(context, sandbox, container, true).map(Option::unwrap_or_default) {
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
        match clone::read_folder(folder) {
            Ok(loose) => left.loose = loose,
            Err(error) => left.missed("changes and commits", &error),
        }
        left
    }

    fn missed(&mut self, what: &'static str, error: &anyhow::Error) {
        self.unread.push((what, format!("{error:#}")));
    }

    /// The same, read once it was stopped, `before` while it ran: a worktree not
    /// all in the clone, which only the running sandbox could read, is as it was
    /// then.
    pub(super) fn since(mut self, before: &Self) -> Self {
        for folder in std::mem::take(&mut self.loose.unseen) {
            match before.loose.changes.get(&folder) {
                Some(count) => {
                    self.loose.changes.insert(folder, *count);
                }
                None => self.loose.unseen.push(folder),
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
            unseen,
        } = &self.loose;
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
            (unpushed.len(), "commit", "commits", " not pushed"),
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
                agreed: said.clone(),
                said,
            });
        }
        let only = "only the running sandbox reads a worktree that is not all in its clone: \
                    start it first";
        let outside = unseen
            .iter()
            .map(|folder| (format!("changes in {folder}"), only));
        let unread = self
            .unread
            .iter()
            .map(|(what, why)| ((*what).to_owned(), why.as_str()));
        losses.extend(unread.chain(outside).map(|(what, why)| Loss {
            said: format!(
                "In {place}, {what} could not be read ({why}): work there that is nowhere else \
                 would be lost"
            ),
            agreed: format!("In {place}, {what} not read"),
        }));
        losses
    }

    /// Refuses while anything would be lost, or could not be read.
    pub(super) fn nothing(&self, name: &str) -> Result<()> {
        let losses: Vec<String> = self
            .losses(name)
            .into_iter()
            .map(|loss| loss.said)
            .collect();
        ensure!(
            losses.is_empty(),
            "{}. vendetta sandbox fetch {name} brings its branches, and only those; --force \
             deletes it all, ignored files too",
            losses.join(". ")
        );
        Ok(())
    }
}
