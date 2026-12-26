//! Unit tests for sandbox CLI, image metadata/building, and lifecycle helpers.

use super::*;
use std::path::Path;

#[test]
fn a_sandboxs_folder_goes_whole_while_something_keeps_adding_to_it_by_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("sandboxes/gitdemo");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (folder, stop) = (folder.clone(), stop.clone());
        // As a proxy serves its socket again while the folder is there.
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if folder.exists() {
                    let _ = std::fs::create_dir_all(folder.join("claude"));
                    let _ = std::fs::write(folder.join("claude/claude.sock"), "");
                }
            }
        })
    };
    for _ in 0..200 {
        std::fs::create_dir_all(folder.join("gitdemo/.git/objects")).unwrap();
        std::fs::write(folder.join("gitdemo/.git/HEAD"), "ref").unwrap();
        remove_folder(&folder).unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
    // Nothing of it is left aside; a folder gone already is fine.
    let _ = std::fs::remove_dir_all(&folder);
    remove_folder(&folder).unwrap();
    let left: Vec<_> = std::fs::read_dir(dir.path().join("sandboxes"))
        .unwrap()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Its copies of the shared skills are read-only, folders too.
#[test]
fn a_sandboxs_folder_goes_with_the_read_only_skill_copies_in_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("sandboxes/gitdemo");
    let copy = folder.join("vendetta-tools/store/0a1b");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join("SKILL.md"), "x").unwrap();
    for (path, mode) in [(copy.join("SKILL.md"), 0o444), (copy.clone(), 0o555)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    remove_folder(&folder).unwrap();
    assert!(
        std::fs::read_dir(dir.path().join("sandboxes"))
            .unwrap()
            .next()
            .is_none()
    );
}

/// Two at once would each make again what the other was making.
#[test]
fn one_command_at_a_time_holds_a_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let held = |name: &str| {
        let folder = state.join("sandboxes");
        vendetta_protocol_rt::lock_state_file(&folder, &format!(".{name}.lock"))
            .unwrap()
            .is_none()
    };
    let first = Held::take(&state, "demo").unwrap();
    assert!(held("demo"));
    // Another sandbox is nobody's yet.
    drop(Held::take(&state, "other").unwrap());
    let waiting = {
        let state = state.clone();
        std::thread::spawn(move || Held::take(&state, "demo").unwrap())
    };
    // It goes with its sandbox: who waited for it holds a new one, at its path.
    first.forget();
    let second = waiting.join().unwrap();
    assert!(held("demo"));
    drop(second);
    assert!(!held("demo"));
}

#[test]
fn a_clone_here_is_moved_in_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (state, repo) = (dir.path().join("state"), dir.path().join("demo"));
    let git = |words: &[&str]| {
        let ran = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=o", "-c", "user.email=o@example.com"])
            .args(words)
            .output()
            .unwrap();
        assert!(ran.status.success(), "{words:?}: {ran:?}");
    };
    std::fs::create_dir(&repo).unwrap();
    git(&["init", "--quiet"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "one"]);
    let mut settings = Settings::default();
    settings.projects.insert(
        "demo".into(),
        super::super::Project {
            repo: repo.clone(),
            ..Default::default()
        },
    );
    let sandbox = Sandbox::new(&settings, "demo", &state).unwrap();
    // One cut off before: made again, never taken for the clone.
    let aside = sandbox.directory.join(".clone.part");
    std::fs::create_dir_all(aside.join(".git")).unwrap();
    assert!(!sandbox.clone.exists());
    clone(&sandbox).unwrap();
    assert!(sandbox.clone.join(".git/HEAD").exists());
    assert!(!aside.exists());
    // A clone there already is never made over.
    std::fs::write(sandbox.clone.join("work"), "").unwrap();
    clone(&sandbox).unwrap_err();
    assert!(sandbox.clone.join("work").exists());
}

/// A repository and a sandbox's clone of it, made in a folder of their own.
struct Fetching {
    _root: tempfile::TempDir,
    repo: PathBuf,
    clone: PathBuf,
}

impl Fetching {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let world = Self {
            repo: root.path().join("repo"),
            clone: root.path().join("clone"),
            _root: root,
        };
        std::fs::create_dir(&world.repo).unwrap();
        Self::git(&world.repo, &["init", "--quiet", "--initial-branch=main"]);
        // Git itself would delete what a fetch keeps.
        Self::git(&world.repo, &["config", "fetch.prune", "true"]);
        Self::commit(&world.repo, "one");
        world.clone_again();
        world
    }

    fn git(folder: &Path, words: &[&str]) -> String {
        let ran = std::process::Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["-c", "user.name=o", "-c", "user.email=o@example.com"])
            .args(words)
            .output()
            .unwrap();
        assert!(ran.status.success(), "{words:?}: {ran:?}");
        String::from_utf8(ran.stdout).unwrap().trim().to_owned()
    }

    fn commit(folder: &Path, text: &str) -> String {
        Self::git(folder, &["commit", "--quiet", "--allow-empty", "-m", text]);
        Self::git(folder, &["rev-parse", "HEAD"])
    }

    /// As a purge and a fresh add make it.
    fn clone_again(&self) {
        let _ = std::fs::remove_dir_all(&self.clone);
        let (from, to) = (self.repo.display(), self.clone.display());
        let words = ["clone", "--quiet", "--no-tags"];
        Self::git(
            Path::new("/"),
            &[&words[..], &[&from.to_string(), &to.to_string()]].concat(),
        );
    }

    /// A branch of the clone's with a commit of its own, checked out.
    fn branch(&self, name: &str) -> String {
        Self::git(&self.clone, &["checkout", "--quiet", "-B", name, "main"]);
        Self::commit(&self.clone, name)
    }

    /// The clone without its branch `name`.
    fn delete(&self, name: &str) {
        Self::git(&self.clone, &["checkout", "--quiet", "main"]);
        Self::git(&self.clone, &["branch", "--quiet", "-D", name]);
    }

    fn fetch(&self) -> Result<lifecycle::Fetched> {
        let from = format!("file://{}", self.clone.display());
        lifecycle::fetch_from(&self.repo, Some(&from))
    }

    fn kept(&self) -> Vec<String> {
        self.fetch().unwrap().kept
    }

    /// The branches fetched, by name.
    fn fetched(&self) -> Vec<String> {
        Self::git(
            &self.repo,
            &[
                "for-each-ref",
                "--format=%(refname:lstrip=3)",
                "refs/remotes/sandbox/",
            ],
        )
        .lines()
        .map(str::to_owned)
        .collect()
    }
}

/// One the sandbox deleted: what was fetched of it is nowhere else.
#[test]
fn a_fetched_branch_goes_only_while_something_else_has_its_commits() {
    let world = Fetching::new();
    let work = world.branch("work");
    let fetched = world.fetch().unwrap();
    assert_eq!((fetched.branches, fetched.kept.len()), (2, 0));
    assert_eq!(
        fetched.said(),
        "Fetched 2 branches into refs/remotes/sandbox/"
    );
    world.delete("work");
    let fetched = world.fetch().unwrap();
    assert_eq!(
        fetched.said(),
        "Fetched 1 branch into refs/remotes/sandbox/\n\
         Kept sandbox/work, which the sandbox no longer has: nothing else has the commits"
    );
    assert_eq!(world.fetched(), ["main", "work"]);
    // A sandbox with no branches at all says nothing else of them.
    let none = lifecycle::fetch_from(&world.repo, None).unwrap();
    assert_eq!(
        (none.branches, &none.kept[..]),
        (0, &["work".to_owned()][..])
    );
    // The owner looking at it is no ref that has them; a branch of theirs is.
    Fetching::git(&world.repo, &["checkout", "--quiet", "sandbox/work"]);
    assert_eq!(world.kept(), ["work"]);
    Fetching::git(&world.repo, &["branch", "mine", &work]);
    assert!(world.kept().is_empty());
    assert_eq!(world.fetched(), ["main"]);
}

#[test]
fn a_fetched_branch_that_was_rewritten_says_what_it_had() {
    let world = Fetching::new();
    let work = world.branch("work");
    world.fetch().unwrap();
    // Of two that had them, the one the sandbox no longer has keeps them.
    Fetching::git(&world.clone, &["branch", "copy"]);
    world.fetch().unwrap();
    Fetching::git(&world.clone, &["branch", "--quiet", "-D", "copy"]);
    Fetching::git(&world.clone, &["reset", "--quiet", "--hard", "main"]);
    let new = Fetching::commit(&world.clone, "again");
    let fetched = world.fetch().unwrap();
    assert_eq!(fetched.kept, ["copy"]);
    assert!(fetched.rewritten.is_empty());
    for (reference, at) in [("copy", &new), ("work", &work)] {
        let reference = format!("refs/remotes/sandbox/{reference}");
        Fetching::git(&world.repo, &["update-ref", &reference, at]);
    }
    let fetched = world.fetch().unwrap();
    assert_eq!(fetched.rewritten, [("work".to_owned(), work.clone())]);
    assert_eq!(
        fetched.said(),
        format!(
            "Fetched 2 branches into refs/remotes/sandbox/\n\
             sandbox/work was rewritten there, and nothing else has the commits it had: \
             git branch NAME {} keeps them",
            &work[..12]
        )
    );
    // With them in a branch of the owner's there is nothing to say.
    Fetching::git(
        &world.repo,
        &["update-ref", "refs/remotes/sandbox/work", &work],
    );
    Fetching::git(&world.repo, &["branch", "mine", &work]);
    assert!(world.fetch().unwrap().rewritten.is_empty());
}

/// A new clone has the owner's branches again, and its agents name theirs as
/// the last ones did.
#[test]
fn what_an_earlier_clone_brought_is_out_of_a_new_ones_way() {
    let world = Fetching::new();
    let fix = world.branch("fix/one");
    let elsewhere = world.branch("elsewhere");
    Fetching::git(&world.clone, &["checkout", "--quiet", "main"]);
    let main = Fetching::commit(&world.clone, "work on main");
    world.fetch().unwrap();
    Fetching::git(&world.repo, &["branch", "mine", &elsewhere]);
    // A HEAD on it is no ref that keeps it.
    Fetching::git(&world.repo, &["checkout", "--quiet", "sandbox/fix/one"]);
    lifecycle::set_aside(&world.repo).unwrap();
    assert_eq!(world.fetched(), ["elsewhere"]);
    Fetching::git(&world.repo, &["checkout", "--quiet", "main"]);
    let kept = |at: &str| {
        let kept = format!("refs/remotes/sandbox-kept/{at}");
        Fetching::git(&world.repo, &["rev-parse", "--verify", &kept])
    };
    assert_eq!(kept(&format!("fix/one-{}", &fix[..12])), fix);
    // Its new names, the old ones again, take nothing from these.
    world.clone_again();
    let new = world.branch("fix/one");
    let fetched = world.fetch().unwrap();
    assert!(fetched.kept.is_empty() && fetched.rewritten.is_empty());
    assert_eq!(kept(&format!("fix/one-{}", &fix[..12])), fix);
    // And once more, with another commit of the same name.
    lifecycle::set_aside(&world.repo).unwrap();
    lifecycle::set_aside(&world.repo).unwrap();
    for (name, commit) in [("fix/one", &fix), ("fix/one", &new), ("main", &main)] {
        assert_eq!(&kept(&format!("{name}-{}", &commit[..12])), commit);
    }
}

/// Each would be the other's reason to go.
#[test]
fn two_fetched_branches_of_one_commit_do_not_both_go() {
    let world = Fetching::new();
    let work = world.branch("work");
    Fetching::git(&world.clone, &["branch", "copy", &work]);
    assert!(world.kept().is_empty());
    world.clone_again();
    assert_eq!(world.kept().len(), 1);
    assert_eq!(world.fetched().len(), 2);
}

#[test]
fn a_branch_renamed_in_the_sandbox_is_not_in_its_own_way() {
    let world = Fetching::new();
    world.branch("work");
    assert!(world.kept().is_empty());
    // Merged on under another name, `work` a folder of git's now.
    Fetching::git(&world.clone, &["branch", "-m", "work", "work/two"]);
    Fetching::commit(&world.clone, "more");
    assert!(world.kept().is_empty());
    assert_eq!(world.fetched(), ["main", "work/two"]);
    // One whose commits nothing else has is said, and nothing of either goes.
    world.delete("work/two");
    world.branch("work");
    Fetching::commit(&world.clone, "other");
    let refused = world.fetch().err().unwrap().to_string();
    assert!(
        refused.contains("sandbox/work/two is in the way of the sandbox's branch work"),
        "{refused}"
    );
    assert_eq!(world.fetched(), ["main", "work/two"]);
    // As it says to.
    Fetching::git(&world.repo, &["branch", "work/two", "sandbox/work/two"]);
    assert!(world.kept().is_empty());
    assert_eq!(world.fetched(), ["main", "work"]);
}

fn left(branches: &[&str], loose: super::super::clone::Loose) -> Left {
    Left {
        branches: branches.iter().map(|&name| name.to_owned()).collect(),
        loose,
        ..Left::default()
    }
}

#[test]
fn a_purge_names_all_that_would_go_and_refuses() {
    use super::super::clone::Loose;
    let clean = || Loose {
        changes: [("/c".to_owned(), 0)].into(),
        ..Loose::default()
    };
    left(&[], clean()).nothing("demo").unwrap();
    let refused = |left: Left| left.nothing("demo").unwrap_err().to_string();
    // What is known is named beside what is not.
    let all = Left {
        unread: vec![("changes", "gone".to_owned())],
        ..left(
            &["work", "x"],
            Loose {
                changes: [("/c".to_owned(), 1), ("/c/tree".to_owned(), 2)].into(),
                stashes: 1,
                unfinished: 1,
                commits: vec!["a".repeat(40), "b".repeat(40)],
                unpushed: ["c".repeat(40)].into(),
                unseen: vec!["/tmp/tree".into()],
                ..Loose::default()
            },
        )
    };
    assert_eq!(
        refused(all),
        "In demo, 3 changes not committed, 1 stash, 1 rebase or merge not finished, 2 commits on \
         no branch, 1 commit not pushed, and 2 branches not fetched (work, x) would be lost. In \
         demo, changes could not be read (gone): work there that is nowhere else would be lost. \
         In demo, changes in /tmp/tree could not be read (only the running sandbox reads a \
         worktree outside its clone and ~/projects: start it first): work there that is nowhere \
         else would be lost. vendetta sandbox fetch demo brings its branches, and only those; \
         --force deletes it all, ignored files too"
    );
    // Any one of them is enough.
    let one = |change: fn(&mut Loose)| {
        let mut loose = clean();
        change(&mut loose);
        left(&[], loose)
    };
    for left in [
        left(&["work"], clean()),
        one(|loose| loose.stashes = 1),
        one(|loose| loose.unfinished = 1),
        one(|loose| loose.commits = vec!["a".repeat(40)]),
        one(|loose| loose.unpushed = ["c".repeat(40)].into()),
        one(|loose| loose.changes = [("/c".to_owned(), 1)].into()),
        one(|loose| loose.unseen = vec!["/tmp/tree".into()]),
        Left {
            unread: vec![("branches", "gone".to_owned())],
            ..left(&[], clean())
        },
    ] {
        assert!(refused(left).contains("would be lost"));
    }
}

/// In the same words, each by its name.
#[test]
fn a_purge_names_what_is_beside_the_clone() {
    use super::super::clone::Loose;
    let with = |beside: Vec<(&str, Loose)>| Left {
        beside: (beside.into_iter())
            .map(|(name, loose)| (name.to_owned(), loose))
            .collect(),
        ..Left::default()
    };
    let changes = |count| Loose {
        changes: [("/p/shop".to_owned(), count)].into(),
        ..Loose::default()
    };
    let files = |files| Loose {
        files,
        ..Loose::default()
    };
    // Files alone are named, and need no `--force`.
    let some = with(vec![("chats", files(1)), ("~/projects/shop", changes(0))]);
    some.nothing("demo").unwrap();
    let said: Vec<String> = (some.losses("demo").into_iter())
        .map(|loss| loss.said)
        .collect();
    assert_eq!(said, ["In demo's chats, 1 file in no repository goes too"]);
    let late = Loose {
        unread: Some("it takes too long".to_owned()),
        ..Loose::default()
    };
    let all = with(vec![
        ("~/projects", late),
        ("~/projects/notes", files(3)),
        ("~/projects/shop", changes(1)),
    ]);
    let refused = all.nothing("demo").unwrap_err().to_string();
    assert!(
        refused.starts_with(
            "In demo, not all of the other folders could be read in time: everything in them goes. \
             In demo's ~/projects, some of it could not be read (it takes too long): work there \
             that is nowhere else would be lost. In demo's ~/projects/notes, 3 files in no \
             repository go too. In demo's ~/projects/shop, 1 change not committed would be lost. "
        ),
        "{refused}"
    );
    // No fetch brings those.
    assert!(
        refused.ends_with(
            " vendetta sandbox fetch demo brings its clone's branches, and only those; push the \
             rest from inside it. --force deletes it all, ignored files too"
        ),
        "{refused}"
    );
    // Once one was not read in time the consent is to all of them, whichever it was; else to each.
    let agreed = |left: &Left| {
        let agreed = left.losses("demo").into_iter();
        let mut agreed: Vec<_> = agreed.filter_map(|loss| loss.agreed).collect();
        agreed.dedup();
        agreed
    };
    let unread = |why: &str| Loose {
        unread: Some(why.to_owned()),
        ..Loose::default()
    };
    let read = |name, why, count| {
        let shop = ("~/projects/a", changes(count));
        agreed(&with(vec![shop, (name, unread(why))]))
    };
    let late = super::super::clone::LATE;
    assert_eq!(read("~/projects/b", late, 1), read("~/projects/c", late, 2));
    let damaged = "git cannot read it whole";
    assert_ne!(read("b", damaged, 1), read("b", damaged, 2));
    assert_ne!(read("b", damaged, 1), read("c", damaged, 1));
    // No text of a sandbox's reaches the terminal as it came.
    let mut failed = Left::default();
    failed.missed("changes", &anyhow::anyhow!("in \u{1b}[2Ja\u{9b}b"));
    assert_eq!(failed.unread[0].1, "in ?[2Ja?b");
    // Where nothing beside the clone would be lost, a fetch is enough.
    let mut fetched = with(vec![("chats", files(1)), ("~/projects/shop", changes(0))]);
    fetched.branches = vec!["work".to_owned()];
    assert_eq!(
        fetched.nothing("demo").unwrap_err().to_string(),
        "In demo, 1 branch not fetched (work) would be lost. In demo's chats, 1 file in no \
         repository goes too. vendetta sandbox fetch demo brings its branches, and only those; \
         --force deletes it all, ignored files too"
    );
    // Its worktree elsewhere is as it was while the sandbox ran.
    let unseen = Loose {
        unseen: vec!["/p/shop".into()],
        ..Loose::default()
    };
    let now = with(vec![("shop", unseen.clone())]).since(&with(vec![("shop", changes(0))]));
    now.nothing("demo").unwrap();
    let now = with(vec![("shop", unseen.clone())]).since(&with(vec![]));
    assert_eq!(now.losses("demo").len(), 1);
    // One whose repository is elsewhere has its commits there too.
    let mut ran = changes(0);
    ran.unpushed_beside = 2;
    let ran = with(vec![("shop", ran)]);
    let now = with(vec![("shop", unseen)]).since(&ran);
    let said = now.nothing("demo").unwrap_err().to_string();
    assert!(
        said.starts_with("In demo's shop, 2 commits not pushed would be lost. "),
        "{said}"
    );
    assert_eq!(now.losses("demo"), ran.losses("demo"));
    // In a project's own folder it is a path.
    let own = with(vec![("/p/shop/deps/lib", files(1))]);
    assert_eq!(
        own.losses("/p/shop")[0].said,
        "In /p/shop/deps/lib, 1 file in no repository goes too"
    );
}

/// Only the running sandbox reads a worktree outside its clone and `~/projects`.
#[test]
fn a_stopped_sandboxes_worktrees_are_as_they_were_while_it_ran() {
    use super::super::clone::Loose;
    let unseen = |folders: &[&str]| Loose {
        changes: [("/c".to_owned(), 0)].into(),
        unseen: folders.iter().map(|&folder| folder.to_owned()).collect(),
        ..Loose::default()
    };
    let ran = |count| {
        let mut loose = unseen(&[]);
        loose.changes.insert("/tmp/tree".into(), count);
        left(&[], loose)
    };
    let said = |left: Left| -> Vec<String> {
        let losses = left.losses("demo").into_iter();
        losses.filter_map(|loss| loss.agreed).collect()
    };
    let now = left(&[], unseen(&["/tmp/tree"])).since(&ran(0));
    assert!(said(now).is_empty());
    let now = left(&[], unseen(&["/tmp/tree"])).since(&ran(2));
    assert_eq!(
        said(now),
        ["In demo, 2 changes not committed would be lost"]
    );
    // One made since is not known, nor one that was unknown before.
    let now = left(&[], unseen(&["/tmp/tree", "/tmp/new"])).since(&ran(0));
    assert_eq!(said(now), ["In demo, changes in /tmp/new not read"]);
    let before = left(&[], unseen(&["/tmp/tree"]));
    let now = left(&[], unseen(&["/tmp/tree"])).since(&before);
    assert_eq!(said(now), ["In demo, changes in /tmp/tree not read"]);
}

/// A container whose process is gone goes in one recreate: its runtime
/// refuses to remove it until a stop settles it.
#[test]
fn a_recreate_takes_down_a_container_whose_process_is_gone_in_one_go() {
    use std::cell::{Cell, RefCell};
    let calls = RefCell::new(Vec::new());
    let settled = Cell::new(false);
    let stop = || {
        calls.borrow_mut().push("stop");
        settled.set(true);
        anyhow::bail!("conmon exited prematurely")
    };
    let remove = || {
        calls.borrow_mut().push("remove");
        ensure!(settled.get(), "container is running");
        Ok(())
    };
    // The runtime said running; this host proved its process gone.
    take_down(false, true, stop, remove).unwrap();
    assert_eq!(*calls.borrow(), ["remove", "stop", "remove"]);
    // Read stopped with nothing proven (a runtime in a VM or on another
    // host): a refused remove is the error, and nothing is stopped.
    calls.borrow_mut().clear();
    settled.set(false);
    let refused = take_down(false, false, stop, remove).unwrap_err();
    assert_eq!(refused.to_string(), "container is running");
    assert_eq!(*calls.borrow(), ["remove"]);
    // Running, with --stop: one that did not stop stays.
    calls.borrow_mut().clear();
    take_down(true, false, stop, remove).unwrap_err();
    assert_eq!(*calls.borrow(), ["stop"]);
}

#[test]
fn a_persons_refresh_waits_for_their_worker_to_move_its_sandboxes() {
    use std::time::Duration;
    let old = vec!["chats".to_owned(), "shop".to_owned()];
    // Moved one at a time: done once neither is left.
    let mut looks = 0;
    let left = wait_moved(
        old.clone(),
        Duration::from_secs(5),
        Duration::ZERO,
        |names| {
            looks += 1;
            names.iter().skip(1).cloned().collect()
        },
    );
    assert!(left.is_empty());
    assert_eq!(looks, 2);
    // Never moved: what is left once the wait is over.
    let left = wait_moved(old.clone(), Duration::ZERO, Duration::ZERO, |names| {
        names.to_vec()
    });
    assert_eq!(left, old);
}

#[test]
fn a_busy_sandbox_fails_the_refresh_only_when_its_worker_never_moves_it() {
    let old = vec!["chats".to_owned()];
    let failed = || anyhow::bail!("its update failed");
    assert!(refreshed(&[], &[], failed).is_ok());
    assert!(refreshed(&[], &old, || Ok(())).is_ok());
    let error = format!("{:#}", refreshed(&[], &old, failed).unwrap_err());
    assert!(
        error.contains("chats") && error.ends_with("its update failed"),
        "{error}"
    );
    assert!(refreshed(&old, &[], || Ok(())).is_err());
}

#[test]
fn an_install_pulls_its_own_image_once_latest_has_moved_on() {
    use std::os::unix::fs::PermissionsExt;
    // A registry of two images by tag, each the commit it was built from, and a
    // runtime that pulls from it: `:latest` is a newer main.
    let folder = tempfile::tempdir().unwrap();
    let registry = folder.path().join("sandbox");
    let image = |tag: &str| folder.path().join(format!("sandbox:{tag}"));
    std::fs::write(image("latest"), "newer").unwrap();
    std::fs::write(image("abcdef"), "installed").unwrap();
    let mut runtime = Runtime::stand_in("podman", (1000, 1000));
    runtime.driver.path = folder.path().join("vendetta-provision-stand");
    std::fs::write(
        &runtime.driver.path,
        r#"#!/bin/sh
reference=$(printf '%s' "$*" | sed 's/.*"reference":"\([^"]*\)".*/\1/')
case "$*" in
    *'"pull_command"'*) echo "{\"ok\":{\"argv\":[\"test\",\"-e\",\"$reference\"]}}" ;;
    *'"image_label"'*) echo "{\"ok\":\"$(cat "$reference")\"}" ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&runtime.driver.path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let context = Sandboxes {
        settings: Settings {
            registry: registry.to_str().unwrap().into(),
            ..Settings::default()
        },
        runtime,
        state: folder.path().into(),
        instance: String::new(),
        built: folder.path().join("image.json"),
    };
    let (published, commit) =
        image::pull_published(&context, "installed", "abcdef", "BUILD").unwrap();
    assert_eq!(published, image("abcdef").to_str().unwrap());
    assert_eq!(commit, "installed");
    // One CI has not built yet is not made up for by another's.
    let error = image::pull_published(&context, "unpushed", "123456", "BUILD").unwrap_err();
    assert!(error.to_string().contains("commit unpushed"), "{error:#}");
}

#[test]
fn only_a_runtime_refusing_the_images_files_is_checked_again() {
    let refused = anyhow::anyhow!(
        "omp exited with code 126 in the check: Error: runc: exec: \"/bin/sh\": \
         stat /bin/sh: permission denied: OCI permission denied"
    )
    .context("omp in the image does not reach Vendetta's Claude proxy");
    assert!(super::refused_own_files(&refused));
    let broken = anyhow::anyhow!("omp exited with code 1 in the check: 401 Unauthorized");
    assert!(!super::refused_own_files(&broken));
}

#[test]
fn a_replaced_worker_judges_images_by_the_installed_sources() {
    use std::os::unix::fs::PermissionsExt;
    let install = tempfile::tempdir().unwrap();
    let installed = install.path().join("vendetta");
    let write = |body: &str| {
        std::fs::write(&installed, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let running = std::path::Path::new("/old/vendetta (deleted)");
    write(r#"[ "$*" = "sandbox image sources" ] && echo aaaa"#);
    assert_eq!(
        super::sources_of(running, &installed).unwrap().as_deref(),
        Some("aaaa")
    );
    // The next install's answer, not the first one kept.
    write(r#"[ "$*" = "sandbox image sources" ] && echo bbbbbbbb"#);
    assert_eq!(
        super::sources_of(running, &installed).unwrap().as_deref(),
        Some("bbbbbbbb")
    );
    // One built from no commit has none.
    write("echo; exit 0");
    assert_eq!(super::sources_of(running, &installed).unwrap(), None);
    // Not replaced: this build's own.
    assert_eq!(
        super::sources_of(&installed, &installed)
            .unwrap()
            .as_deref(),
        super::SOURCES
    );
}

#[test]
fn only_a_bind_mounted_inside_a_volume_has_its_mount_point_made() {
    use vendetta_provision::{Bind, Spec, Volume};
    let bind = |source: &str, path: &str| Bind {
        source: source.into(),
        path: path.into(),
        read_only: false,
    };
    let volume = |path: &str| Volume {
        volume: format!("v{path}"),
        path: path.into(),
    };
    let spec = Spec {
        volumes: vec![
            volume("/home/agent/.claude"),
            volume("/home/agent/.local/state"),
        ],
        binds: vec![
            // A host VM's: its user is the image's, so its clone is under the volume.
            bind(
                "/home/agent/.local/state/vendetta/sandboxes/shop/shop",
                "/home/agent/.local/state/vendetta/sandboxes/shop/shop",
            ),
            // A desktop's: another home.
            bind(
                "/home/o/.local/state/x/inbox",
                "/home/o/.local/state/x/inbox",
            ),
            bind("/srv/claude", "/run/vendetta-claude"),
            // A sibling's name is no prefix of it.
            bind("/x", "/home/agent/.local/stateful"),
        ],
        ..Spec::default()
    };
    assert_eq!(
        super::mount_points_in_volumes(&spec),
        ["/home/agent/.local/state/vendetta/sandboxes/shop/shop"]
    );
}

#[test]
fn a_vm_images_context_adds_the_guest_agent_and_a_hosts_its_podman() {
    use super::*;
    let install = tempfile::tempdir().unwrap();
    let executable = install.path().join("vendetta");
    let sandbox_binaries = [
        "vendetta-terminal-tmux",
        "vendetta-diff",
        "vendetta-apps",
        "vendetta-harness-claude",
        "vendetta-harness-omp",
        "vendetta-harness-codex",
        "vendetta-harness-agy",
    ];
    for name in std::iter::once("vendetta").chain(sandbox_binaries) {
        std::fs::write(install.path().join(name), name).unwrap();
    }
    let names = |target| -> Vec<&str> {
        context_files_of(&executable, target)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    // The sandbox's context as it always was, so its tags stay.
    let sandbox = names(Target::Sandbox);
    assert_eq!(
        sandbox,
        [
            "Dockerfile",
            "integrations/sandbox/entrypoint.sh",
            "vendetta",
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
        ]
    );
    // A VM image without the agent installed says what to do.
    let error = context_files_of(&executable, Target::Guest)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("vendetta-guest is not installed beside vendetta"),
        "{error}"
    );
    std::fs::write(install.path().join("vendetta-guest"), "guest").unwrap();
    assert_eq!(
        names(Target::Guest),
        [&sandbox[..], &["vendetta-guest"]].concat()
    );
    assert!(context_files_of(&executable, Target::Host).is_err());
    std::fs::write(install.path().join("vendetta-provision-podman"), "podman").unwrap();
    assert_eq!(
        names(Target::Host),
        [
            &sandbox[..],
            &["vendetta-guest", "vendetta-provision-podman"]
        ]
        .concat()
    );
    let hash = |target| context_hash(&context_files_of(&executable, target).unwrap());
    assert_ne!(hash(Target::Sandbox), hash(Target::Guest));
    assert_ne!(hash(Target::Guest), hash(Target::Host));
}

#[test]
fn a_projects_size_changes_and_goes_back_to_the_default() {
    use super::*;
    let settings = super::super::Settings::default();
    let mut entry: super::super::projects::Entry = serde_json::from_value(
        serde_json::json!({"repo": "/r", "origin": "existing", "created_ms": 0, "runtime": "vm"}),
    )
    .unwrap();
    set_size(&settings, &mut entry, Some("4g"), Some(4), Some("30G")).unwrap();
    assert_eq!(
        (entry.memory.as_deref(), entry.cpus, entry.disk.as_deref()),
        (Some("4g"), Some(4), Some("30G"))
    );
    set_size(&settings, &mut entry, Some(""), Some(0), None).unwrap();
    assert_eq!(
        (entry.memory.as_deref(), entry.cpus, entry.disk.as_deref()),
        (None, None, Some("30G"))
    );
    assert!(set_size(&settings, &mut entry, None, None, Some("1G")).is_err());
    entry.runtime = Some("podman".into());
    let refused = set_size(&settings, &mut entry, None, Some(2), None).unwrap_err();
    assert!(refused.to_string().contains("VM sandbox only"), "{refused}");
    set_size(&settings, &mut entry, Some("1g"), None, None).unwrap();
}

#[test]
fn a_vm_sandbox_keeps_this_hosts_image_of_its_own_target() {
    use super::*;
    let state = Path::new("/state");
    assert_eq!(
        built_file_for(state, "vm"),
        state.join("sandboxes/image-guest.json")
    );
    assert_eq!(
        built_file_for(state, "podman"),
        state.join("sandboxes/image.json")
    );
    let context = Sandboxes {
        settings: Settings::default(),
        runtime: Runtime::stand_in("microvm", (1000, 1000)),
        state: state.into(),
        instance: String::new(),
        built: built_file_for(state, "microvm"),
    };
    assert_eq!(context.image_name(), "vendetta-sandbox-guest");
    assert_eq!(
        context.registry(),
        "ghcr.io/vendetta-corp/vendetta-sandbox-guest"
    );
    assert!(tag_prefix(&context, "abc").starts_with("vendetta-sandbox-guest:"));
    let container = Sandboxes {
        runtime: Runtime::stand_in("podman", (1000, 1000)),
        ..context.clone()
    };
    assert_eq!(container.image_name(), "vendetta-sandbox");
    // A VM's runtime holds its image; an SSH host's is this host's container one.
    let mut settings = Settings {
        runtime: "vm".into(),
        ..Settings::default()
    };
    settings.projects.insert(
        "g".into(),
        super::super::Project {
            repo: "/r".into(),
            runtime: Some("microvm".into()),
            ..Default::default()
        },
    );
    let sandbox = Sandbox::new(&settings, "g", state).unwrap();
    assert_eq!(image_runtime(&settings, &sandbox), "microvm");
    assert_eq!(container_runtime(&settings), "podman");
}

#[test]
fn proxied_prefixes_are_the_gitconfigs_rewritten_remotes() {
    let config = "# Vendetta\n[url \"http://vendetta-git/git.example.dev/\"]\n\tinsteadOf = https://git.example.dev/\n\tinsteadOf = git@git.example.dev:\n[http \"http://vendetta-git/\"]\n\tproxy = \"socks5h://localhost/run/vendetta-claude/git.sock\"\n";
    assert_eq!(
        proxied_prefixes(config),
        ["https://git.example.dev/", "git@git.example.dev:"]
    );
}

#[test]
fn only_this_installs_tag_is_current_and_a_pin_carries_over() {
    let context = Sandboxes {
        settings: Settings::default(),
        runtime: Runtime::stand_in("docker", (1001, 1001)),
        state: PathBuf::from("/nonexistent"),
        instance: String::new(),
        built: PathBuf::from("/nonexistent/image.json"),
    };
    let prefix = tag_prefix(&context, "abc123");
    let built = |tag: String| Built {
        tag,
        id: "sha256:1".into(),
        revision: None,
        sources: None,
        compiled: false,
    };
    assert!(built_matches(&context, &built(prefix.clone()), "abc123", None).unwrap());
    assert!(
        built_matches(
            &context,
            &built(format!("{prefix}-claude2.1.300")),
            "abc123",
            None
        )
        .unwrap()
    );
    // An image an earlier install built, its context's hash another.
    assert!(!built_matches(&context, &built(prefix.clone()), "def456", None).unwrap());
    assert!(!built_matches(&context, &built(format!("{prefix}-token")), "abc123", None).unwrap());
    assert_eq!(
        pinned_claude(&format!("{prefix}-claude2.1.300")),
        Some("2.1.300")
    );
    assert_eq!(
        pinned_claude(&format!("{prefix}-claude2.1.300-token")),
        Some("2.1.300")
    );
    assert_eq!(pinned_claude(&prefix), None);
}

#[test]
fn a_pulled_image_is_current_only_for_its_own_sources() {
    let mut context = Sandboxes {
        settings: Settings::default(),
        runtime: Runtime::stand_in("podman", (1000, 1000)),
        state: PathBuf::from("/nonexistent"),
        instance: String::new(),
        built: PathBuf::from("/nonexistent/image.json"),
    };
    let pulled = Built {
        tag: "vendetta-sandbox:aaaa".into(),
        id: "sha256:1".into(),
        revision: Some("c1".into()),
        sources: Some("aaaa".into()),
        compiled: false,
    };
    let current = |context: &Sandboxes, own| built_matches(context, &pulled, "x", own).unwrap();
    assert!(current(&context, Some("aaaa")));
    assert!(!current(&context, Some("bbbb")));
    // An install not built from a clean commit never takes a pulled image.
    assert!(!current(&context, None));
    // Nor one that no longer pulls: token mode builds its own.
    context.settings.claude_proxy = super::super::ProxyMode::Token;
    assert!(!current(&context, Some("aaaa")));
    context.settings.claude_proxy = super::super::ProxyMode::Socket;
    context.settings.registry.clear();
    assert!(!current(&context, Some("aaaa")));
    // One compiled here from the install's checkout is current without pulling,
    // for its own sources and the proxy mode it was built for.
    let compiled = Built {
        compiled: true,
        ..pulled.clone()
    };
    let current = |context: &Sandboxes, own| built_matches(context, &compiled, "x", own).unwrap();
    assert!(current(&context, Some("aaaa")));
    assert!(!current(&context, Some("bbbb")));
    context.settings.claude_proxy = super::super::ProxyMode::Token;
    assert!(!current(&context, Some("aaaa")));
}

#[test]
fn an_image_that_cannot_be_pulled_names_this_installs_commit() {
    assert_eq!(
        image::not_pulled("bbb222", "BUILD"),
        "No image of this install's commit bbb222 could be pulled: CI is still building it (it \
         does after each push to main), or the commit is unpushed, its build failed, or it is over \
         14 days old and no release. Run vendetta sandbox image refresh once CI is done, or build \
         it here with BUILD"
    );
}

#[test]
fn a_local_compile_builds_what_the_dockerfiles_build_stage_does() {
    let (image, packages) = build_stage(DOCKERFILE).unwrap();
    assert!(image.starts_with("docker.io/library/rust:"), "{image}");
    for package in [
        "vendetta",
        "vendetta-terminal-tmux",
        "vendetta-diff",
        "vendetta-apps",
        "vendetta-harness-claude",
        "vendetta-harness-omp",
        "vendetta-harness-codex",
        "vendetta-harness-agy",
    ] {
        assert!(
            packages.iter().any(|p| p == package),
            "{package} in {packages:?}"
        );
    }
}

#[test]
fn ci_builds_the_image_when_its_sources_change() {
    let script = include_str!("../../../../../../integrations/sandbox/sources.sh");
    let workflow = include_str!("../../../../../../.github/workflows/sandbox-image.yml");
    let list = script
        .split("for path in ")
        .nth(1)
        .and_then(|rest| rest.split("; do").next())
        .unwrap();
    let paths: Vec<&str> = list
        .split_whitespace()
        .filter(|word| *word != "\\")
        .collect();
    assert!(
        paths.contains(&"src") && paths.contains(&"Cargo.lock"),
        "{paths:?}"
    );
    for path in paths {
        assert!(
            workflow.contains(&format!("      - {path}\n"))
                || workflow.contains(&format!("      - {path}/**\n")),
            "the workflow's paths miss {path}"
        );
    }
    // Each commit's image stays, under the tag its install pulls: no later push takes its place.
    assert_eq!(image::published("ghcr.io/x", "abc"), "ghcr.io/x:abc");
    assert!(workflow.contains("hash=$(sh integrations/sandbox/sources.sh)\n"));
    assert!(workflow.contains("HASH: ${{ steps.sources.outputs.hash }}\n"));
    assert!(workflow.contains(" --tag \"$REGISTRY/$image:$HASH\" --push "));
    assert!(workflow.contains("  group: sandbox-image-${{ github.sha }}\n"));
    assert!(!workflow.contains("cancel-in-progress"));
}

#[test]
fn branches_sent_in_are_plain_names() {
    for good in ["main", "agent/feature-1", "v1.2"] {
        assert!(valid_branch(good), "{good}");
    }
    for bad in [
        "", "-x", "a..b", "a b", "a/", ".a", "a//b", "a:b", "a~1", "HEAD^",
    ] {
        assert!(!valid_branch(bad), "{bad}");
    }
}

#[test]
fn the_shipped_image_has_no_sudo_and_names_its_sandbox() {
    assert!(
        !DOCKERFILE
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .any(|line| line.contains("sudo"))
    );
    assert!(DOCKERFILE.contains("chmod ug-s"));
    // Vendetta's and Claude's programs are root's, and nothing the agent
    // owns is on PATH.
    assert!(DOCKERFILE.contains(
        "--chown=root:root --chmod=0755 /vendetta /vendetta-terminal-tmux /vendetta-diff /vendetta-apps /vendetta-harness-claude /vendetta-harness-omp /vendetta-harness-codex /vendetta-harness-agy /usr/local/bin/"
    ));
    assert!(
        DOCKERFILE.contains("install -o root -g root -m 0755 /tmp/claude /usr/local/bin/claude")
    );
    assert!(DOCKERFILE.contains("ENV PATH=/usr/local/bin:/usr/bin:/bin"));
    assert!(
        !ENTRYPOINT
            .lines()
            .any(|line| line.trim_start().starts_with("vendetta "))
    );
    assert!(ENTRYPOINT.contains("VENDETTA_SANDBOX"));
}

const PROXIED: &str = "[url \"http://vendetta-git/git.example.dev/\"]\n\tinsteadOf = https://git.example.dev/\n\tinsteadOf = ssh://git@git.example.dev/\n\tinsteadOf = git@git.example.dev:\n";

#[test]
fn a_clones_origin_is_the_remote_without_user_info_in_a_form_the_proxy_rewrites() {
    let served = || Some(vec!["git.example.dev".to_owned()]);
    for (written, origin) in [
        (
            "https://git.example.dev/o/r.git",
            "https://git.example.dev/o/r.git",
        ),
        (
            "https://me:pw@git.example.dev/o/r.git",
            "https://git.example.dev/o/r.git",
        ),
        (
            "https://token@git.example.dev/o/r.git",
            "https://git.example.dev/o/r.git",
        ),
        (
            "ssh://git:pw@git.example.dev/o/r",
            "ssh://git@git.example.dev/o/r",
        ),
        (
            "ssh://git@git.example.dev/o/r",
            "ssh://git@git.example.dev/o/r",
        ),
        ("git@git.example.dev:o/r.git", "git@git.example.dev:o/r.git"),
        // Forms no prefix rewrites, or that the proxy refuses.
        (
            "ssh://git@git.example.dev:2222/o/r.git",
            "https://git.example.dev/o/r.git",
        ),
        (
            "me@git.example.dev:o/r.git",
            "https://git.example.dev/o/r.git",
        ),
        (
            "http://me:pw@Git.Example.dev/o/r",
            "https://git.example.dev/o/r",
        ),
        (
            "git@git.example.dev:/o/r.git",
            "git@git.example.dev:o/r.git",
        ),
        (
            "https://git.example.dev/o/r.git?private_token=pw",
            "https://git.example.dev/o/r.git",
        ),
    ] {
        // Its gitconfig alone, as with a provider's host; or, not written yet,
        // the served hosts alone.
        for (gitconfig, served) in [(PROXIED, None), ("", served())] {
            assert_eq!(
                lifecycle::proxied_origin(written, gitconfig, || served).as_deref(),
                Some(origin),
                "{written}"
            );
        }
    }
    for elsewhere in ["https://me:pw@other.dev/o/r", "/srv/r", ""] {
        assert_eq!(lifecycle::proxied_origin(elsewhere, PROXIED, served), None);
    }
    assert_eq!(
        lifecycle::proxied_origin("https://me:pw@git.example.dev/o/r", "", || None),
        None
    );
}

/// Every file of a sandbox's clone, and the origin `clone::make` is given for
/// one made inside the sandbox, name the remote without its user info; the
/// owner's keeps it.
#[test]
fn a_clone_holds_the_remote_without_user_info_and_the_repository_keeps_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("r");
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=o", "-c", "user.email=o@x"])
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
        String::from_utf8(done.stdout).unwrap().trim().to_owned()
    };
    std::fs::create_dir(&repo).unwrap();
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let written = "https://me:invented-pw@git.example.dev/o/r.git";
    git(&["remote", "add", "origin", written]);
    let mut settings = Settings::default();
    settings.projects.insert(
        "r".into(),
        super::super::Project {
            repo: repo.clone(),
            ..Default::default()
        },
    );
    let mut sandbox = Sandbox::new(&settings, "r", &dir.path().join("state")).unwrap();
    let target = dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("gitconfig"), PROXIED).unwrap();
    sandbox.git_dir = Some(target);
    std::fs::create_dir_all(sandbox.clone.parent().unwrap()).unwrap();

    let origin = "https://git.example.dev/o/r.git";
    assert_eq!(lifecycle::origin_url(&sandbox).as_deref(), Some(origin));
    lifecycle::clone(&sandbox).unwrap();
    let config = std::fs::read_to_string(sandbox.clone.join(".git/config")).unwrap();
    assert!(config.contains(origin), "{config}");
    let mut folders = vec![sandbox.clone.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            } else {
                let bytes = std::fs::read(entry.path()).unwrap();
                let text = String::from_utf8_lossy(&bytes);
                assert!(!text.contains("invented-pw"), "{:?}", entry.path());
            }
        }
    }
    assert_eq!(git(&["config", "remote.origin.url"]), written);
    // Another to push to as well: git fetches from the first.
    let mirror = "https://git.example.dev/mirror/r.git";
    git(&["remote", "set-url", "--add", "origin", mirror]);
    assert_eq!(lifecycle::origin_url(&sandbox).as_deref(), Some(origin));
    // An empty one clears those before it.
    git(&["config", "--add", "remote.origin.url", ""]);
    git(&["config", "--add", "remote.origin.url", mirror]);
    assert_eq!(lifecycle::origin_url(&sandbox).as_deref(), Some(mirror));
    // Written through the owner's own short name for the host, and rewritten
    // to a proxy of the asking session's: the short name's host alone is served.
    git(&["config", "--replace-all", "remote.origin.url", "ex:o/r.git"]);
    assert_eq!(lifecycle::origin_url(&sandbox), None);
    let short = "url.https://me:invented-pw@git.example.dev/.insteadOf";
    git(&["config", short, "ex:"]);
    assert_eq!(lifecycle::origin_url(&sandbox).as_deref(), Some(origin));
    let proxy = "url.http://127.0.0.1:1/git.example.dev/.insteadOf";
    git(&["config", proxy, "https://git.example.dev/"]);
    git(&["config", "remote.origin.url", origin]);
    assert_eq!(lifecycle::origin_url(&sandbox).as_deref(), Some(origin));
}

#[test]
fn a_dash_reads_the_clone_url_from_stdin() {
    let read = |given: &str, input: &str| super::clone_url(given, input.as_bytes());
    assert_eq!(
        read("https://h.dev/r", "unread").unwrap(),
        "https://h.dev/r"
    );
    assert_eq!(
        read("-", "https://me:pw@h.dev/r\n").unwrap(),
        "https://me:pw@h.dev/r"
    );
    assert!(read("-", "").is_err());
}
