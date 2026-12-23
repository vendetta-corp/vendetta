//! What removing a person would lose of their work: read in their own Vendetta
//! as a project's removal reads it, and told to the admin, who is somebody
//! else. So it is counts, and each project's name: never a branch's, a file's
//! or a folder's, nor why something could not be read, which may name one.

use super::super::{Sandbox, checkouts_folder, projects, provisioner};
use super::{
    Sandboxes,
    left::{Counts, Left, Loss, left},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

/// How many projects are read at once.
const AT_ONCE: usize = 8;
/// How long after the first the last one may begin: an admin waits for it.
const BEGINS: Duration = Duration::from_secs(30);
/// How long it all may take, one that began late included.
pub(crate) const WITHIN: Duration = Duration::from_secs(100);

/// What goes with a person.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Losing {
    /// What `--keep-state` keeps.
    pub kept: Vec<Loss>,
    /// What goes with it too: only a container has it.
    pub gone: Vec<Loss>,
}

/// One thing to read.
enum Asked {
    Project(String),
    /// The folders of theirs that are no project's any more.
    Folders(Vec<PathBuf>),
}

/// `vendetta sandbox losing`, in a person's own Vendetta: [`Losing`] as JSON.
pub(super) fn print(config: Option<PathBuf>) -> Result<()> {
    println!("{}", serde_json::to_string(&losing(config)?)?);
    Ok(())
}

fn losing(config: Option<PathBuf>) -> Result<Losing> {
    let person = vendetta_base::settings::person::current()
        .context("Only a person's own Vendetta says what they would lose")?;
    let listed = projects::read(&vendetta_protocol_rt::state_directory())?;
    let settings = super::super::settings(config.clone())?;
    let repos: Vec<&Path> = listed.values().map(|entry| entry.repo.as_path()).collect();
    let folders = folders_besides(&checkouts_folder(&settings), &repos)?;
    let mut asked: Vec<Asked> = listed.keys().cloned().map(Asked::Project).collect();
    if !folders.is_empty() {
        asked.push(Asked::Folders(folders));
    }
    if asked.is_empty() {
        return Ok(Losing::default());
    }
    let context = Sandboxes::load(config)?;
    Ok(each(&asked, BEGINS, |asked| match asked {
        Asked::Project(name) => project(&context, name, &person.root),
        Asked::Folders(folders) => {
            let lefts: Vec<Left> = folders.iter().map(|folder| Left::of(folder)).collect();
            told(&place(asked), &lefts, &Alone::default())
        }
    }))
}

/// What the admin reads it as.
fn place(asked: &Asked) -> String {
    match asked {
        Asked::Project(name) => name.clone(),
        Asked::Folders(folders) if folders.len() == 1 => "a folder of no project".to_owned(),
        Asked::Folders(folders) => format!("{} folders of no project", folders.len()),
    }
}

/// The folders in `checkouts` that are none of `repos`.
fn folders_besides(checkouts: &Path, repos: &[&Path]) -> Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(checkouts) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() && !repos.iter().any(|repo| **repo == entry.path()) {
            folders.push(entry.path());
        }
    }
    Ok(folders)
}

/// What `read` says of each, [`AT_ONCE`] at a time and in their order. One that
/// did not begin within `begins`, or whose reading broke, could not be read.
fn each(asked: &[Asked], begins: Duration, read: impl Fn(&Asked) -> Losing + Sync) -> Losing {
    let (next, start) = (AtomicUsize::new(0), Instant::now());
    let some = || {
        let mut some = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(one) = asked.get(at).filter(|_| start.elapsed() < begins) else {
                return some;
            };
            some.push((at, read(one)));
        }
    };
    let mut read: Vec<(usize, Losing)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..AT_ONCE.min(asked.len()))
            .map(|_| vendetta_instance::scoped(scope, &some))
            .collect();
        let ended = threads.into_iter().filter_map(|thread| thread.join().ok());
        ended.flatten().collect()
    });
    let mut losing = Losing::default();
    for (at, asked) in asked.iter().enumerate() {
        let one = match read.iter().position(|(read, _)| *read == at) {
            Some(found) => read.swap_remove(found).1,
            None => unread(&place(asked)),
        };
        losing.kept.extend(one.kept);
        losing.gone.extend(one.gone);
    }
    losing
}

/// All that could be said of `place` is that it was not read.
pub(crate) fn unread(place: &str) -> Losing {
    Losing {
        kept: vec![not_read(place)],
        gone: vec![Alone::not_read(place)],
    }
}

fn not_read(what: &str) -> Loss {
    Loss::agreed(format!(
        "{what} could not be read: work there that is nowhere else would be lost"
    ))
}

/// What a project of theirs would lose. Its own folder goes with them, unless
/// it is not in `root`, which is theirs.
fn project(context: &Sandboxes, name: &str, root: &Path) -> Losing {
    let Ok(sandbox) = context.sandbox(name) else {
        return unread(name);
    };
    let Ok(container) = context.owned(&sandbox) else {
        return unread(name);
    };
    let mut left = left(context, &sandbox, container.as_ref());
    let mut alone = Alone::taken_from(&mut left, &sandbox);
    if container.is_none() {
        // What only it had is gone.
        alone = Alone::default();
    }
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if real(&sandbox.repo).starts_with(real(root)) {
        let (there, here) = left.with(&sandbox.repo);
        told(name, &[there, here], &alone)
    } else {
        told(name, &[left], &alone)
    }
}

/// What only a container has, not its clone or a volume: `--keep-state` keeps
/// no container.
#[derive(Debug, Default, PartialEq, Eq)]
struct Alone {
    /// Uncommitted changes, in worktrees there.
    changes: usize,
    /// Whether some could not be read.
    unread: bool,
}

impl Alone {
    /// Taken out of what `sandbox` has `left`.
    fn taken_from(left: &mut Left, sandbox: &Sandbox) -> Self {
        let volumes = provisioner::spec(sandbox, "", "").volumes;
        let kept = |folder: &str| {
            let folder = Path::new(folder);
            folder.starts_with(&sandbox.clone)
                || volumes
                    .iter()
                    .any(|volume| folder.starts_with(&volume.path))
        };
        let mut alone = Self {
            changes: 0,
            unread: !left.unread.is_empty(),
        };
        for loose in left.beside.values_mut().chain([&mut left.loose]) {
            loose.changes.retain(|folder, count| {
                let kept = kept(folder);
                alone.changes += if kept { 0 } else { *count };
                kept
            });
            loose.unseen.retain(|folder| {
                let kept = kept(folder);
                alone.unread |= !kept;
                kept
            });
        }
        alone
    }

    fn not_read(place: &str) -> Loss {
        Loss::agreed(format!(
            "In {place}, changes that only its container has could not be read, and would be lost \
             with --keep-state too"
        ))
    }
}

/// `lefts`, all of `place`, and what is `alone` in its container, in the words
/// of a project's removal.
fn told(place: &str, lefts: &[Left], alone: &Alone) -> Losing {
    let (mut counts, mut unread) = (Counts::default(), false);
    for left in lefts {
        counts.branches += left.branches.len();
        unread |= !left.unread.is_empty();
        for loose in left.beside.values().chain([&left.loose]) {
            counts.add(loose);
            unread |= loose.unread.is_some() || !loose.unseen.is_empty();
        }
    }
    let mut losing = Losing::default();
    losing.kept.extend(counts.lost(place, ""));
    if unread {
        losing.kept.push(not_read(&format!("Some of {place}")));
    }
    losing.kept.extend(counts.files(place));
    let changes = Counts {
        changes: alone.changes,
        ..Counts::default()
    };
    if let Some(lost) = changes.lost(place, "") {
        let said = format!(
            "{}, with --keep-state too: only its container has them",
            lost.said
        );
        losing.gone.push(Loss::agreed(said));
    }
    if alone.unread {
        losing.gone.push(Alone::not_read(place));
    }
    losing
}

#[cfg(test)]
mod tests {
    use super::super::super::clone::{Beside, Loose};
    use super::*;
    use vendetta_base::settings::sandboxes::{Project, Settings};

    fn said(losses: &[Loss]) -> Vec<&str> {
        losses.iter().map(|loss| loss.said.as_str()).collect()
    }

    fn sandbox() -> Sandbox {
        let mut settings = Settings::default();
        let project = Project {
            repo: "/p/shop".into(),
            ..Default::default()
        };
        settings.projects.insert("shop".into(), project);
        Sandbox::new(&settings, "shop", Path::new("/state")).unwrap()
    }

    /// The admin is somebody else: how much there is, and no word of theirs.
    #[test]
    fn a_persons_work_is_told_in_counts_alone() {
        let folder = |name: &str| format!("/state/sandboxes/shop/shop/{name}");
        let mut left = Left {
            branches: vec!["secret-branch".into()],
            unread: vec![("changes", "secret-why".into())],
            loose: Loose {
                changes: [
                    (folder("secret"), 1),
                    ("/home/agent/.local/state/secret".into(), 1),
                    ("/tmp/secret".into(), 2),
                ]
                .into(),
                stashes: 1,
                commits: vec!["a".repeat(40)],
                unseen: vec!["/tmp/secret-too".into()],
                ..Loose::default()
            },
            beside: Beside::from([(
                "~/projects/secret".to_owned(),
                Loose {
                    changes: [("/home/agent/.local/share/projects/secret".into(), 3)].into(),
                    unpushed_beside: 4,
                    files: 2,
                    ..Loose::default()
                },
            )]),
            ..Left::default()
        };
        let alone = Alone::taken_from(&mut left, &sandbox());
        assert_eq!((alone.changes, alone.unread), (2, true));
        let losing = told("shop", &[left], &alone);
        assert_eq!(
            said(&losing.kept),
            [
                "In shop, 5 changes not committed, 1 stash, 1 commit on no branch, 4 commits not \
                 pushed, and 1 branch not fetched would be lost",
                "Some of shop could not be read: work there that is nowhere else would be lost",
                "In shop, 2 files in no repository go too",
            ]
        );
        assert_eq!(
            said(&losing.gone),
            [
                "In shop, 2 changes not committed would be lost, with --keep-state too: only its \
                 container has them",
                "In shop, changes that only its container has could not be read, and would be \
                 lost with --keep-state too",
            ]
        );
        assert!(!serde_json::to_string(&losing).unwrap().contains("secret"));
        // Files change no plan, as a project's.
        assert_eq!(losing.kept[2].agreed, None);
        // The folder and the sandbox are one project.
        let one = Left {
            loose: Loose {
                unpushed: ["b".repeat(40)].into(),
                ..Loose::default()
            },
            ..Left::default()
        };
        let both = told("shop", &[one.clone(), one], &Alone::default());
        assert_eq!(
            said(&both.kept),
            ["In shop, 2 commits not pushed would be lost"]
        );
        assert_eq!(
            told("shop", &[Left::default()], &Alone::default()),
            Losing::default()
        );
    }

    /// In their order, however long each takes, and none begun too late.
    #[test]
    fn projects_are_read_at_once_and_within_one_limit() {
        let asked: Vec<Asked> = (0..AT_ONCE)
            .map(|one| Asked::Project(format!("p{one}")))
            .collect();
        let together = std::sync::Barrier::new(AT_ONCE);
        let read = |asked: &Asked| {
            together.wait();
            Losing {
                kept: vec![Loss::agreed(place(asked))],
                gone: Vec::new(),
            }
        };
        let all = each(&asked, Duration::from_secs(60), read);
        assert_eq!(
            said(&all.kept),
            ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"]
        );
        let late = each(&asked[..1], Duration::ZERO, |_| unreachable!());
        assert_eq!(late, unread("p0"));
        assert_eq!(
            said(&late.kept),
            ["p0 could not be read: work there that is nowhere else would be lost"]
        );
        assert_eq!(late.gone.len(), 1);
    }

    #[test]
    fn a_folder_that_is_no_projects_is_read_without_its_name() {
        let checkouts = tempfile::tempdir().unwrap();
        let at = |name: &str| checkouts.path().join(name);
        for name in ["shop", "secret"] {
            std::fs::create_dir(at(name)).unwrap();
        }
        std::fs::write(at("file"), "").unwrap();
        let shop = at("shop");
        let folders = folders_besides(checkouts.path(), &[&shop]).unwrap();
        assert_eq!(folders, [at("secret")]);
        assert_eq!(
            folders_besides(&at("none"), &[]).unwrap(),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            place(&Asked::Folders(folders.clone())),
            "a folder of no project"
        );
        let two = [folders, vec![shop]].concat();
        assert_eq!(place(&Asked::Folders(two)), "2 folders of no project");
    }
}
