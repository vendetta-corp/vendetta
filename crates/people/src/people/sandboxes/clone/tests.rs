//! The clone's scripts, run on folders here as a sandbox runs them, and what
//! is read from their answers.

use super::*;
use crate::people::sandboxes::{provisioner::Output as Ran, ssh_hosts::TAKE};
use std::{io::Write, path::PathBuf, process::Output};

/// Runs `script` as the sandbox does, `stdin` piped in.
fn sh(script: &str, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new("/bin/sh")
        .args(["-c", script, "sh"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A script that needs no bundle may end before it is all written.
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

/// Runs `script` as [`send`] does: told `length` bytes, given `input`.
fn sent(script: &str, args: &[&str], length: usize, input: &[u8]) -> Output {
    let length = length.to_string();
    let mut all = vec![length.as_str()];
    all.extend(args);
    sh(&format!("{TAKE}{script}"), &all, input)
}

fn git(repo: &Path, args: &[&str]) -> String {
    git_with(repo, &[], args)
}

/// With `set` in its environment.
fn git_with(repo: &Path, set: &[(&str, &str)], args: &[&str]) -> String {
    let output = owner_git(repo)
        .envs(set.iter().copied())
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A repository with a few files, its bundle, and an empty clone's folder.
struct World {
    _root: tempfile::TempDir,
    repo: PathBuf,
    clone: PathBuf,
    bundle: Vec<u8>,
}

impl World {
    fn new() -> Self {
        Self::with(&[])
    }

    /// With `more` files, each holding its name.
    fn with(more: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (repo, clone) = (root.path().join("repo"), root.path().join("clone"));
        for folder in [&repo, &clone] {
            std::fs::create_dir(folder).unwrap();
        }
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        for (file, text) in [("a.txt", "a\n"), (".hidden", "h\n"), ("src/b.txt", "b\n")] {
            let path = repo.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        for file in more {
            let path = repo.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("{file}\n")).unwrap();
        }
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "--quiet", "-m", "one"]);
        let file = root.path().join("bundle");
        let path = file.display().to_string();
        git(
            &repo,
            &["bundle", "create", "--quiet", &path, "HEAD", "--branches"],
        );
        let bundle = std::fs::read(file).unwrap();
        Self {
            _root: root,
            repo,
            clone,
            bundle,
        }
    }

    /// A make whose bundle ends after `bytes`.
    fn make_cut(&self, bytes: usize) -> Output {
        let clone = self.clone.display().to_string();
        let args = [clone.as_str(), "https://example.com/r.git"];
        sent(MAKE, &args, self.bundle.len(), &self.bundle[..bytes])
    }

    /// As a sandbox makes it. A Mac lacks the programs for that, and reads the
    /// same clone all the same.
    fn make(&self) {
        if cfg!(target_os = "macos") {
            let from = self.clone.with_file_name("bundle").display().to_string();
            let clone = self.clone.display().to_string();
            git(
                &self.repo,
                &["clone", "--quiet", "--no-tags", &from, &clone],
            );
            let url = "https://example.com/r.git";
            git(&self.clone, &["remote", "set-url", "origin", url]);
            return;
        }
        let output = self.make_cut(self.bundle.len());
        assert!(output.status.success(), "{output:?}");
    }

    /// What [`READ`] says of it, told `what`: nothing, `running` or `stopped`.
    fn answer(&self, what: &str) -> Result<String> {
        let clone = self.clone.display().to_string();
        let output = sh(&format!("{INSIDE}{READ}"), &[&clone, what], b"");
        ensure!(output.status.success(), "{output:?}");
        Ok(String::from_utf8(output.stdout)?)
    }

    fn read(&self, all: bool) -> Result<Option<Holds>> {
        holds(&self.answer(if all { "running" } else { "" })?)
    }

    fn loose(&self, what: &str) -> Loose {
        holds(&self.answer(what).unwrap()).unwrap().unwrap().loose
    }

    /// The volume of its sandbox's `~/projects`, beside the clone.
    fn share(&self) -> PathBuf {
        std::fs::canonicalize(self.clone.parent().unwrap()).unwrap()
    }

    fn projects(&self) -> PathBuf {
        self.share().join("projects")
    }

    /// Where an agent started without a project gets its folder.
    fn chats(&self) -> PathBuf {
        let chats = vendetta_protocol_rt::chats_directory();
        let share = chats.ancestors().nth(2).unwrap();
        self.share().join(chats.strip_prefix(share).unwrap())
    }

    /// What [`ALL`] says of both, told `what` and how many `seconds` it has.
    fn all(&self, what: &str, seconds: &str) -> Ran {
        let clone = self.clone.display().to_string();
        let share = self.share().display().to_string();
        let arguments = [READ, &clone, what, &share, seconds];
        let output = sh(&format!("{INSIDE}{ALL}"), &arguments, b"");
        Ran {
            code: output.status.code().unwrap(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn beside(&self, what: &str) -> Beside {
        answers(self.all(what, BESIDE_TIME)).unwrap().1.unwrap()
    }

    /// Its folder, as git names it.
    fn folder(&self) -> String {
        std::fs::canonicalize(&self.clone)
            .unwrap()
            .display()
            .to_string()
    }

    fn looks_made(&self) -> bool {
        let clone = self.clone.display().to_string();
        let output = sh(LOOK, &[&clone], b"");
        assert!(output.status.success(), "{output:?}");
        output.stdout == b"made\n"
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.clone)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn text(&self, file: &str) -> String {
        std::fs::read_to_string(self.clone.join(file)).unwrap()
    }

    /// Whole, clean, its origin set, and nothing of the making left.
    fn assert_finished(&self) {
        assert_eq!(self.names(), [".git", ".hidden", "a.txt", "src"]);
        assert_eq!(git(&self.clone, &["status", "--porcelain"]), "");
        assert_eq!(
            git(&self.clone, &["rev-parse", "HEAD"]),
            git(&self.repo, &["rev-parse", "HEAD"])
        );
        assert_eq!(
            git(&self.clone, &["remote", "get-url", "origin"]),
            "https://example.com/r.git"
        );
        assert!(self.looks_made());
    }

    /// A finished clone taken back to where a make was cut off: whole aside,
    /// with `moved` of its files in their place already.
    fn cut_while_moving(&self, moved: &[&str]) {
        self.make();
        let whole = self.clone.join(".vendetta-clone.whole");
        std::fs::create_dir(&whole).unwrap();
        for name in [".git", ".hidden", "a.txt", "src"] {
            if !moved.contains(&name) {
                std::fs::rename(self.clone.join(name), whole.join(name)).unwrap();
            }
        }
    }
}

#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_clone_is_made_whole_once() {
    let world = World::new();
    assert!(!world.looks_made());
    world.make();
    world.assert_finished();
    world.make();
    world.assert_finished();
}

/// `mv` and `[` read such names as options.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_clone_of_files_named_like_options_is_made() {
    let world = World::with(&["-foo", "-e", "!", "-rf/x", "a b", "--"]);
    world.make();
    assert_eq!(git(&world.clone, &["status", "--porcelain"]), "");
    for name in ["-foo", "-e", "!", "-rf/x", "a b", "--"] {
        assert_eq!(world.text(name), format!("{name}\n"));
    }
    assert!(world.looks_made());
}

/// The clone's work outlives a make run over it, whoever asked for one.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_live_clone_is_never_made_again() {
    let world = World::new();
    world.make();
    git(&world.clone, &["checkout", "--quiet", "-b", "work"]);
    std::fs::write(world.clone.join("new.txt"), "new\n").unwrap();
    git(&world.clone, &["add", "new.txt"]);
    git(&world.clone, &["commit", "--quiet", "-m", "work"]);
    let head = git(&world.clone, &["rev-parse", "HEAD"]);
    std::fs::write(world.clone.join("a.txt"), "changed\n").unwrap();
    std::fs::remove_file(world.clone.join("src/b.txt")).unwrap();
    std::fs::write(world.clone.join("untracked.txt"), "u\n").unwrap();
    // What an earlier make left behind goes, the clone stays.
    std::fs::create_dir_all(world.clone.join(".vendetta-clone.whole/src")).unwrap();
    assert!(!world.looks_made());
    world.make();
    assert_eq!(git(&world.clone, &["rev-parse", "HEAD"]), head);
    assert_eq!(world.text("a.txt"), "changed\n");
    assert_eq!(world.text("untracked.txt"), "u\n");
    assert!(!world.clone.join("src/b.txt").exists());
    assert!(!world.clone.join(".git/.git").exists());
    assert!(world.looks_made());
}

#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_make_cut_off_is_finished_by_the_next() {
    // While cloning: the half is thrown away.
    let world = World::new();
    let half = world.clone.join(".vendetta-clone");
    std::fs::create_dir_all(half.join(".git/objects")).unwrap();
    std::fs::write(half.join("a.txt"), "half").unwrap();
    assert_eq!(world.read(true).unwrap(), None);
    world.make();
    world.assert_finished();
    // The bundle's stream itself cut.
    let world = World::new();
    for bytes in [0, world.bundle.len() / 2, world.bundle.len() - 1] {
        assert_cut_short(&world.make_cut(bytes));
        assert!(world.names().is_empty(), "{:?}", world.names());
    }
    world.make();
    world.assert_finished();
    // While moving, at each step: it goes on.
    for moved in [
        &[][..],
        &["a.txt"],
        &[".hidden", "a.txt"],
        &[".hidden", "a.txt", "src"],
        &[".git", ".hidden", "a.txt", "src"],
    ] {
        let world = World::new();
        world.cut_while_moving(moved);
        assert!(!world.looks_made(), "{moved:?}");
        if !moved.contains(&".git") {
            assert_eq!(world.read(true).unwrap(), None, "{moved:?}");
        }
        world.make();
        world.assert_finished();
    }
}

fn assert_cut_short(output: &Output) {
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && said.contains("cut short"),
        "{output:?}"
    );
}

/// A command inside reads a lost connection as its input's end: the script
/// never sees what came of it.
#[test]
fn what_is_sent_is_used_whole_or_not_at_all() {
    let input = b"0123456789";
    let whole = sent(r#"cat "$f"; echo "$1""#, &["arg"], input.len(), input);
    assert!(whole.status.success(), "{whole:?}");
    assert_eq!(whole.stdout, b"0123456789arg\n");
    for bytes in 0..input.len() {
        let cut = sent(r#"cat "$f""#, &[], input.len(), &input[..bytes]);
        assert_cut_short(&cut);
        assert!(cut.stdout.is_empty(), "{cut:?}");
    }
}

#[test]
fn a_fetch_cut_short_changes_nothing() {
    let world = World::new();
    world.make();
    git(
        &world.repo,
        &["commit", "--quiet", "--allow-empty", "-m", "two"],
    );
    let file = world.repo.join("../update").display().to_string();
    git(
        &world.repo,
        &["bundle", "create", "--quiet", &file, "refs/heads/main"],
    );
    let bundle = std::fs::read(&file).unwrap();
    let clone = world.clone.display().to_string();
    let args = [clone.as_str(), "+refs/heads/main:refs/remotes/owner/main"];
    let owners = || git(&world.clone, &["for-each-ref", "refs/remotes/owner/"]);
    assert_cut_short(&sent(FETCH, &args, bundle.len(), &bundle[..60]));
    assert_eq!(owners(), "");
    let output = sent(FETCH, &args, bundle.len(), &bundle);
    assert!(output.status.success(), "{output:?}");
    assert!(
        owners().ends_with("refs/remotes/owner/main"),
        "{}",
        owners()
    );
}

/// A run may go on inside with its connection gone.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_make_waits_for_one_still_going_and_leaves_what_it_made() {
    let world = World::new();
    // One that waits for the rest of its input, for good, holds nobody up.
    let clone = world.clone.display().to_string();
    let mut hung = Command::new("/bin/sh")
        .args(["-c", &format!("{TAKE}{MAKE}"), "sh", "1000", &clone, "x"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // Another is past that, the lock its own.
    let lock = File::open(&world.clone).unwrap();
    lock.lock().unwrap();
    std::thread::scope(|scope| {
        let second = scope.spawn(|| world.make());
        // The first ends its work before the second may start: agents work in it already.
        let made = World::new();
        made.make();
        std::fs::write(made.clone.join("a.txt"), "changed\n").unwrap();
        assert!(!world.clone.join(".vendetta-clone").exists());
        for name in made.names() {
            std::fs::rename(made.clone.join(&name), world.clone.join(&name)).unwrap();
        }
        lock.unlock().unwrap();
        second.join().unwrap();
    });
    assert_eq!(world.text("a.txt"), "changed\n");
    assert_eq!(git(&world.clone, &["status", "--porcelain"]), "M a.txt");
    drop(hung.stdin.take());
    assert!(!hung.wait().unwrap().success());
    assert_eq!(world.names(), [".git", ".hidden", "a.txt", "src"]);
}

#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn files_in_the_way_of_a_clone_stay() {
    let world = World::new();
    std::fs::create_dir(world.clone.join("src")).unwrap();
    std::fs::write(world.clone.join("src/mine.txt"), "mine\n").unwrap();
    std::fs::write(world.clone.join("a.txt"), "mine\n").unwrap();
    world.make();
    assert_eq!(world.text("a.txt"), "mine\n");
    assert_eq!(world.text("src/mine.txt"), "mine\n");
    // What the clone has beside them is there too.
    assert_eq!(world.text("src/b.txt"), "b\n");
    assert_eq!(
        git(&world.clone, &["status", "--porcelain"]),
        "M a.txt\n?? src/mine.txt"
    );
}

#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn makes_at_once_make_one_clone() {
    let world = World::new();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| world.make());
        }
    });
    world.assert_finished();
}

#[test]
fn only_an_empty_folder_reads_as_no_clone() {
    let world = World::new();
    assert_eq!(world.read(true).unwrap(), None);
    // A VM's volume has its own.
    std::fs::create_dir(world.clone.join("lost+found")).unwrap();
    assert_eq!(world.read(false).unwrap(), None);
    // Files whose .git is gone are somebody's.
    std::fs::write(world.clone.join("notes"), "").unwrap();
    let error = world.read(false).unwrap_err().to_string();
    assert!(error.contains("no clone's"), "{error}");
    // So is a clone git cannot read, and a folder that cannot be entered.
    std::fs::create_dir(world.clone.join(".git")).unwrap();
    world.read(false).unwrap_err();
    let gone = sh(READ, &["/nonexistent/clone", ""], b"");
    assert!(!gone.status.success() && gone.stdout.is_empty(), "{gone:?}");
}

/// A make cut off while moving left the clone's own files there; others are
/// somebody's, as without it.
#[test]
fn files_beside_a_half_moved_clone_are_not_nothing() {
    for (file, whose) in [
        ("notes", true),
        ("a.txt", true),
        (".vendetta-clone/x", false),
    ] {
        let world = World::new();
        world.cut_while_moving(&[".hidden"]);
        std::fs::create_dir(world.clone.join("lost+found")).unwrap();
        assert_eq!(world.read(true).unwrap(), None);
        let path = world.clone.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "mine\n").unwrap();
        if whose {
            let error = world.read(true).unwrap_err().to_string();
            assert!(error.contains("no clone's"), "{file}: {error}");
        } else {
            assert_eq!(world.read(true).unwrap(), None, "{file}");
        }
    }
}

#[test]
fn a_clones_branches_and_changes_are_read() {
    let world = World::new();
    world.make();
    git(&world.clone, &["branch", "work/two"]);
    let sha = git(&world.repo, &["rev-parse", "HEAD"]);
    let heads = format!("{sha}\trefs/heads/main\n{sha}\trefs/heads/work/two\n");
    let read = |all| world.read(all).unwrap().unwrap();
    let changed = |count| Loose {
        changes: [(world.folder(), count)].into(),
        ..Loose::default()
    };
    assert_eq!(read(false).loose, Loose::default());
    assert_eq!(read(false).heads, heads);
    assert_eq!(read(true).loose, changed(0));
    std::fs::write(world.clone.join("a.txt"), "changed\n").unwrap();
    std::fs::write(world.clone.join("changes 7"), "").unwrap();
    assert_eq!(read(true).heads, heads);
    assert_eq!(read(true).loose, changed(2));
}

/// An empty commit in `folder`.
fn commit(folder: &Path, text: &str) -> String {
    git(folder, &["commit", "--quiet", "--allow-empty", "-m", text]);
    git(folder, &["rev-parse", "HEAD"])
}

/// What `fetch` cannot bring, as it is on no branch.
#[test]
fn work_on_no_branch_is_read() {
    let world = World::new();
    world.make();
    // A HEAD on a commit some branch has is nothing more.
    git(&world.clone, &["checkout", "--quiet", "--detach"]);
    assert!(world.loose("running").commits.is_empty());
    let one = commit(&world.clone, "one");
    let two = commit(&world.clone, "two");
    assert_eq!(world.loose("running").commits, [two.clone(), one.clone()]);
    assert_eq!(world.loose("running").stashes, 0);
    for text in ["one\n", "two\n"] {
        std::fs::write(world.clone.join("a.txt"), text).unwrap();
        git(&world.clone, &["stash", "--quiet"]);
    }
    assert_eq!(world.loose("running").stashes, 2);
    git(&world.clone, &["checkout", "--quiet", "main"]);
    assert!(world.loose("running").commits.is_empty());
    // Whatever else has them; one a remote has is there.
    for (name, count) in [
        ("refs/tags/backup", 2),
        ("refs/notes/mine", 2),
        ("refs/remotes/origin/x", 0),
        ("refs/prefetch/remotes/origin/x", 0),
    ] {
        git(&world.clone, &["update-ref", name, &two]);
        assert_eq!(world.loose("running").commits.len(), count, "{name}");
        git(&world.clone, &["update-ref", "-d", name]);
    }

    // Worktrees: one in the clone, no change of the clone's own, one outside.
    let (inside, outside) = (world.clone.join("trees/a b"), world.repo.join("../outside"));
    for folder in [&inside, &outside] {
        let folder = folder.display().to_string();
        git(
            &world.clone,
            &["worktree", "add", "--quiet", "--detach", &folder],
        );
    }
    let outside = std::fs::canonicalize(outside).unwrap();
    let head = commit(&outside, "three");
    std::fs::write(outside.join("new.txt"), "").unwrap();
    std::fs::write(inside.join("new.txt"), "").unwrap();
    std::fs::write(inside.join("b.txt"), "").unwrap();
    let inside = format!("{}/trees/a b", world.folder());
    let outside = outside.display().to_string();
    let running = world.loose("running");
    assert_eq!(running.commits, [head]);
    assert_eq!(
        running.changes,
        [(world.folder(), 0), (inside, 2), (outside, 1)].into()
    );
    assert!(running.unseen.is_empty());
}

/// Its commits are the clone's.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_worktree_outside_is_unseen_where_only_the_clone_is() {
    let world = World::new();
    world.make();
    let outside = world.repo.join("../outside").display().to_string();
    let add = ["worktree", "add", "--quiet", "--detach", &outside];
    git(&world.clone, &add);
    let outside = std::fs::canonicalize(outside).unwrap();
    let head = commit(&outside, "three");
    let outside = outside.display().to_string();
    std::fs::rename(&outside, world.repo.join("../away")).unwrap();
    let stopped = world.loose("stopped");
    assert_eq!(stopped.commits, [head]);
    assert_eq!(stopped.changes, [(world.folder(), 0)].into());
    assert_eq!(stopped.unseen, std::slice::from_ref(&outside));
    // In the sandbox itself it is gone, with nothing in it.
    let running = world.loose("running");
    assert_eq!(running.changes[&outside], 0);
    assert!(running.unseen.is_empty());
    // So it is with an ordinary folder in its place.
    std::fs::create_dir(&outside).unwrap();
    assert_eq!(world.loose("running").changes[&outside], 0);
    // One git cannot read is not one with no changes.
    std::fs::write(Path::new(&outside).join(".git"), "").unwrap();
    world.answer("running").unwrap_err();
}

/// The files of a worktree that is none any more are the clone's own.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn files_of_a_worktree_without_its_git_file_are_read() {
    let world = World::new();
    world.make();
    let tree = world.clone.join("tree");
    let path = tree.display().to_string();
    git(
        &world.clone,
        &["worktree", "add", "--quiet", "--detach", &path],
    );
    std::fs::write(tree.join("new.txt"), "").unwrap();
    std::fs::remove_file(tree.join(".git")).unwrap();
    for what in ["running", "stopped"] {
        assert_eq!(world.loose(what).changes[&world.folder()], 4, "{what}");
    }
}

/// An agent that shrinks the repository keeps the last stash, not its log.
#[test]
fn a_stash_whose_log_expired_is_read() {
    let world = World::new();
    world.make();
    std::fs::write(world.clone.join("a.txt"), "changed\n").unwrap();
    git(&world.clone, &["stash", "--quiet"]);
    git(&world.clone, &["reflog", "expire", "--expire=now", "--all"]);
    git(&world.clone, &["rev-parse", "--verify", "refs/stash"]);
    assert_eq!(world.loose("running").stashes, 1);
}

/// A repository in `folder`, added to the clone as it is.
fn embed(world: &World, folder: &str) -> PathBuf {
    let nested = world.clone.join(folder);
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "--quiet", "--initial-branch=main"]);
    commit(&nested, folder);
    git(&world.clone, &["add", folder]);
    git(&world.clone, &["commit", "--quiet", "-m", "nested"]);
    nested
}

/// Git only warns of some of these, or reads around them.
#[test]
fn what_git_cannot_read_whole_is_an_error() {
    let missing = "1".repeat(40);
    let write = |world: &World, file: &str, text: &str| {
        let path = world.clone.join(".git").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let tree = |world: &World| {
        let tree = world.clone.join("tree").display().to_string();
        let add = ["worktree", "add", "--quiet", "--detach", &tree];
        git(&world.clone, &add);
        std::fs::remove_dir_all(tree).unwrap();
    };
    type Damage<'a> = &'a dyn Fn(&World);
    let damages: [(&str, Damage<'_>); 10] = [
        ("empty branch", &|w| write(w, "refs/heads/work", "")),
        ("empty tag", &|w| write(w, "refs/tags/v1", "")),
        ("empty stash", &|w| write(w, "refs/stash", "")),
        ("tag's commit", &|w| write(w, "refs/tags/v1", &missing)),
        ("stash's commit", &|w| write(w, "refs/stash", &missing)),
        ("HEAD's commit", &|w| write(w, "HEAD", &missing)),
        ("worktree's empty HEAD", &|w| {
            tree(w);
            write(w, "worktrees/tree/HEAD", "");
        }),
        ("worktree's commit", &|w| {
            tree(w);
            write(w, "worktrees/tree/HEAD", &missing);
        }),
        ("submodule with no refs", &|w| {
            write(w, "modules/lib/HEAD", "ref: refs/heads/main\n");
            write(w, "modules/lib/objects/x", "");
        }),
        ("quoted name", &|w| drop(embed(w, "a \"b\""))),
    ];
    let mut read = Vec::new();
    for (name, damage) in damages {
        let world = World::new();
        world.make();
        damage(&world);
        for what in ["running", "stopped"] {
            read.extend(world.answer(what).ok().map(|_| (name, what)));
        }
        if name == "empty branch" {
            read.extend(world.answer("").ok().map(|_| (name, "")));
        }
    }
    assert!(read.is_empty(), "read as whole: {read:?}");
}

/// Git looks further up for a repository when a folder's own is damaged.
#[test]
fn a_repository_above_never_answers_for_the_clone() {
    let world = World::new();
    world.make();
    let above = world.clone.parent().unwrap();
    git(above, &["init", "--quiet"]);
    std::fs::write(above.join(".gitignore"), "*\n").unwrap();
    std::fs::write(world.clone.join("a.txt"), "changed\n").unwrap();
    world.answer("running").unwrap();
    std::fs::write(world.clone.join(".git/HEAD"), "").unwrap();
    for what in ["", "running", "stopped"] {
        assert!(world.answer(what).is_err(), "{what:?}");
    }
}

/// As `core.preferSymlinkRefs` makes it.
#[test]
fn a_clone_whose_head_is_a_link_is_read() {
    let world = World::new();
    world.make();
    let head = world.clone.join(".git/HEAD");
    std::fs::remove_file(&head).unwrap();
    std::os::unix::fs::symlink("refs/heads/main", &head).unwrap();
    std::fs::write(world.clone.join("a.txt"), "changed\n").unwrap();
    let changes = world.loose("running").changes;
    assert_eq!(changes, [(world.folder(), 1)].into());
}

/// A remote's tag came with a fetch, off its branches too. One made here did not.
#[test]
fn commits_only_a_tag_has_are_read_where_they_were_made() {
    let world = World::new();
    world.make();
    let nested = embed(&world, "nested");
    let remote = world.repo.join("../remote").display().to_string();
    let bare = [
        "init",
        "--quiet",
        "--bare",
        "--initial-branch=main",
        &remote,
    ];
    git(&world.repo, &bare);
    git(&nested, &["remote", "add", "origin", &remote]);
    git(&nested, &["push", "--quiet", "origin", "main"]);
    let maker = world.repo.join("../maker").display().to_string();
    git(&world.repo, &["clone", "--quiet", &remote, &maker]);
    git(Path::new(&maker), &["checkout", "--quiet", "--detach"]);
    commit(Path::new(&maker), "release");
    git(Path::new(&maker), &["tag", "v1"]);
    git(Path::new(&maker), &["push", "--quiet", "origin", "v1"]);
    git(&nested, &["fetch", "--quiet", "--tags", "origin"]);

    let unpushed = || {
        let unpushed = folder(&nested).unpushed;
        let named = git(&nested, &["remote"]) == "origin";
        if named {
            far(&nested);
        }
        assert_eq!(world.loose("running").unpushed, unpushed);
        if named {
            git(&nested, &["remote", "set-url", "origin", &remote]);
        }
        unpushed
    };
    assert!(unpushed().is_empty());
    git(&nested, &["checkout", "--quiet", "--detach"]);
    let one = commit(&nested, "one");
    let amend = ["commit", "--quiet", "--allow-empty", "--amend", "-m", "two"];
    git(&nested, &amend);
    let two = git(&nested, &["rev-parse", "HEAD"]);
    git(&nested, &["tag", "backup"]);
    // The HEAD and the tag have it: one commit all the same.
    assert_eq!(unpushed(), [two.clone()].into());
    git(&nested, &["checkout", "--quiet", "main"]);
    assert_eq!(unpushed(), [two.clone()].into());
    // Each way git makes one, in a worktree too.
    let tree = world.repo.join("../tree").display().to_string();
    git(&nested, &["worktree", "add", "--quiet", "--detach", &tree]);
    let tree = Path::new(&tree);
    commit(tree, "three");
    git(tree, &["cherry-pick", "--allow-empty", &one]);
    let picked = git(tree, &["rev-parse", "HEAD"]);
    git(tree, &["merge", "--quiet", "--no-edit", &two]);
    let merge = git(tree, &["rev-parse", "HEAD"]);
    git(tree, &["tag", "tree"]);
    git(tree, &["checkout", "--quiet", "--detach", "main"]);
    let three = git(tree, &["rev-parse", &format!("{picked}~1")]);
    assert_eq!(unpushed(), [two, three, picked, merge].into());
    git(
        &nested,
        &["push", "--quiet", "origin", "tree:refs/heads/work"],
    );
    git(&nested, &["fetch", "--quiet", "origin"]);
    assert!(unpushed().is_empty());
    // Without a remote no tag came from one, whatever its logs still say.
    git(&nested, &["remote", "remove", "origin"]);
    std::fs::remove_dir_all(nested.join(".git/logs")).unwrap();
    assert_eq!(unpushed(), all(&nested));
}

/// What a project's own folder itself holds.
fn folder(folder: &Path) -> Loose {
    let (itself, _) = read_folder(folder).unwrap();
    itself.unwrap().unwrap().loose
}

/// A repository of its own in `folder`, with one commit.
fn repository(folder: &Path) -> String {
    std::fs::create_dir_all(folder).unwrap();
    git(folder, &["init", "--quiet", "--initial-branch=main"]);
    commit(folder, "first")
}

/// An agent's other repositories go with the clone, and no fetch brings them.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_repository_beside_the_clone_is_read_as_the_clone_is() {
    let world = World::new();
    world.make();
    assert_eq!(world.beside("running"), Beside::new());
    let projects = world.projects();
    let shop = projects.join("org/shop");
    let (from, to) = (world.repo.display().to_string(), shop.display().to_string());
    std::fs::create_dir_all(shop.parent().unwrap()).unwrap();
    git(&world.repo, &["clone", "--quiet", &from, &to]);
    far(&shop);
    let clean = Loose {
        changes: [(to.clone(), 0)].into(),
        ..Loose::default()
    };
    let one = [("~/projects/org/shop".to_owned(), clean)];
    assert_eq!(world.beside("running"), one.into());
    // A branch does not help there.
    commit(&shop, "mine");
    for text in ["stashed\n", "changed\n"] {
        std::fs::write(shop.join("a.txt"), text).unwrap();
        if text == "stashed\n" {
            git(&shop, &["stash", "--quiet"]);
        }
    }
    repository(&projects.join("bibliothèque"));
    // One of the clone's worktrees is the clone's to say, one of the shop's the shop's.
    let outside = tempfile::tempdir().unwrap();
    let trees = [
        (&world.clone, projects.join("tree")),
        (&shop, world.chats().join("shop-tree")),
        (&shop, outside.path().join("tree")),
    ];
    for (of, tree) in &trees {
        let path = tree.display().to_string();
        git(of, &["worktree", "add", "--quiet", "--detach", &path]);
        std::fs::write(tree.join("new"), "").unwrap();
    }
    for (what, seen) in [("running", true), ("stopped", false)] {
        let beside = world.beside(what);
        let names: Vec<&String> = beside.keys().collect();
        let expected = ["~/projects/bibliothèque", "~/projects/org/shop"];
        assert_eq!(names, expected, "{what}");
        assert_eq!(beside[expected[0]].unpushed_beside, 1);
        let shop = &beside[expected[1]];
        assert_eq!((shop.unpushed_beside, shop.stashes), (1, 1));
        assert_eq!(shop.changes.values().sum::<usize>(), 2 + usize::from(seen));
        assert_eq!(shop.unseen.is_empty(), seen, "{what}");
        let clone = holds(&world.answer(what).unwrap()).unwrap().unwrap();
        assert_eq!(clone.loose.changes.values().sum::<usize>(), 1, "{what}");
        // Where only the volumes are, it is not.
        if seen {
            std::fs::rename(&trees[2].1, outside.path().join("away")).unwrap();
        }
    }
}

/// One that others push to has no files of its own; `~/projects` has the others in it.
#[test]
fn a_bare_repository_and_one_in_projects_itself_are_read() {
    let world = World::new();
    world.make();
    let projects = world.projects();
    repository(&projects.join("work"));
    // It has a tag of it too, which came with a clone, and not with one that is pushed to.
    git(&projects.join("work"), &["tag", "v1"]);
    let path = |name: &str| projects.join(name).display().to_string();
    let (work, bare, empty) = (path("work"), path("bare.git"), path("empty.git"));
    git(&projects, &["init", "--quiet", "--bare", &empty]);
    git(&projects, &["init", "--quiet", "--bare", &bare]);
    let work = Path::new(&work);
    git(work, &["remote", "add", "origin", &bare]);
    git(work, &["push", "--quiet", "origin", "main", "v1"]);
    // Damaged ones are no plain folders.
    for gone in ["refs", "HEAD"] {
        let damaged = path(&format!("no-{gone}"));
        git(&projects, &["init", "--quiet", "--bare", &damaged]);
        let gone = Path::new(&damaged).join(gone);
        std::fs::rename(&gone, gone.with_extension("gone")).unwrap();
    }
    std::fs::write(projects.join("tracked"), "").unwrap();
    repository(&projects);
    for what in ["running", "stopped"] {
        let beside = world.beside(what);
        let pushed = Loose {
            unpushed_beside: 1,
            ..Loose::default()
        };
        assert_eq!(beside["~/projects/bare.git"], pushed, "{what}");
        assert_eq!(beside["~/projects/empty.git"], Loose::default(), "{what}");
        // Both go.
        assert_eq!(beside["~/projects/work"].unpushed_beside, 1);
        for damaged in ["~/projects/no-refs", "~/projects/no-HEAD"] {
            assert!(beside[damaged].unread.is_some(), "{damaged}");
        }
        let itself = &beside["~/projects"];
        assert_eq!((itself.unpushed_beside, itself.files), (1, 0));
    }
}

/// Once for each folder in `~/projects`, whatever is in it, and once for all chats.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn files_beside_the_clone_in_no_repository_are_counted() {
    let world = World::new();
    world.make();
    let projects = world.projects();
    repository(&projects.join("notes/shop"));
    std::fs::create_dir_all(projects.join("notes/deep/er")).unwrap();
    std::fs::create_dir(projects.join("empty")).unwrap();
    for file in ["notes/a b", "notes/deep/er/.hidden", "alone"] {
        std::fs::write(projects.join(file), "").unwrap();
    }
    for chat in ["2026-12-01-a", "2026-12-02-b"] {
        repository(&world.chats().join(chat).join("shop"));
        std::fs::write(world.chats().join(chat).join("file"), "").unwrap();
    }
    std::os::unix::fs::symlink(&world.clone, projects.join("link")).unwrap();
    let beside = world.beside("running");
    let files: Vec<(&str, usize)> = (beside.iter())
        .map(|(name, loose)| (name.as_str(), loose.files))
        .collect();
    let expected = [
        ("chats", 2),
        ("chats/2026-12-01-a/shop", 0),
        ("chats/2026-12-02-b/shop", 0),
        ("~/projects", 1),
        ("~/projects/notes", 2),
        ("~/projects/notes/shop", 0),
    ];
    assert_eq!(files, expected);
}

/// Neither keeps the other from being read, and nothing is passed over.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn what_is_not_read_beside_the_clone_is_said() {
    let world = World::new();
    world.make();
    let projects = world.projects();
    for name in ["broken", "whole"] {
        repository(&projects.join(name));
    }
    std::fs::write(projects.join("broken/.git/refs/heads/work"), "").unwrap();
    let (clone, beside) = answers(world.all("running", BESIDE_TIME)).unwrap();
    assert!(clone.unwrap().is_some());
    let beside = beside.unwrap();
    let (broken, whole) = (&beside["~/projects/broken"], &beside["~/projects/whole"]);
    let unread = broken.unread.as_deref();
    assert_eq!(unread, Some("git cannot read it whole"));
    assert_eq!((&whole.unread, whole.unpushed_beside), (&None, 1));
    // No time is left for any.
    let (clone, beside) = answers(world.all("running", "0")).unwrap();
    assert!(clone.unwrap().is_some());
    let beside = beside.unwrap();
    assert_eq!(beside.len(), 1);
    let unread = beside["other folders"].unread.as_deref();
    assert_eq!(unread, Some("it takes too long"));
    // A clone that cannot be read.
    std::fs::write(world.clone.join(".git/refs/heads/work"), "").unwrap();
    let (clone, beside) = answers(world.all("running", BESIDE_TIME)).unwrap();
    assert!(clone.is_err());
    assert_eq!(beside.unwrap().len(), 2);
    // A folder that cannot be opened, one that is not listed, and a link to nothing.
    let closed = projects.join("closed");
    std::fs::create_dir(&closed).unwrap();
    let mode = |folder: &Path, mode| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let unread = |name: &str| {
        let beside = world.beside("running");
        assert_eq!(beside[name].unread.as_deref(), Some("it cannot be opened"));
    };
    for (folder, name) in [(&closed, "~/projects/closed"), (&projects, "~/projects")] {
        mode(folder, 0o100);
        // Root opens each.
        if std::fs::read_dir(folder).is_err() {
            unread(name);
        }
        mode(folder, 0o700);
    }
    std::fs::rename(&projects, world.share().join("moved")).unwrap();
    std::os::unix::fs::symlink("nothing", &projects).unwrap();
    unread("~/projects");
}

/// An ignored folder is in no status, and a worktree is told of with its repository.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_repository_in_anothers_ignored_folder_is_read() {
    let world = World::new();
    world.make();
    let shop = world.projects().join("shop");
    for outer in [&world.clone, &shop] {
        if outer == &shop {
            repository(&shop);
        }
        std::fs::write(outer.join(".git/info/exclude"), "deps\n").unwrap();
        repository(&outer.join("deps/lib"));
    }
    let tree = world.projects().join("tree").display().to_string();
    let library = shop.join("deps/lib");
    git(&library, &["worktree", "add", "--quiet", "--detach", &tree]);
    commit(Path::new(&tree), "mine");
    std::fs::write(Path::new(&tree).join("new"), "").unwrap();
    let beside = world.beside("running");
    let unpushed: Vec<(&str, usize)> = (beside.iter())
        .map(|(name, loose)| (name.as_str(), loose.unpushed_beside))
        .collect();
    let expected = [
        ("clone/deps/lib", 1),
        ("~/projects/shop", 1),
        ("~/projects/shop/deps/lib", 2),
    ];
    assert_eq!(unpushed, expected);
    assert_eq!(beside["~/projects/shop/deps/lib"].changes[&tree], 1);
}

/// It is there only while the sandbox runs, and goes with it.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_worktree_of_a_repository_elsewhere_is_read_while_the_sandbox_runs() {
    let world = World::new();
    world.make();
    let away = world.repo.join("../away");
    repository(&away);
    pushed(&away);
    let tree = world.projects().join("tree");
    let path = tree.display().to_string();
    git(&away, &["worktree", "add", "--quiet", "-b", "tree", &path]);
    let read = |what: &str| world.beside(what).remove("~/projects/tree").unwrap();
    let clean = read("running");
    assert_eq!((clean.unpushed_beside, clean.changes[&path]), (0, 0));
    commit(&tree, "mine");
    assert_eq!(read("running").unpushed_beside, 1);
    std::fs::rename(&away, world.repo.join("../gone")).unwrap();
    assert_eq!(read("stopped").unseen, [path]);
    assert!(read("running").unread.is_some());
}

/// Its repository knows only where it was, and another may be there now.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_worktree_that_was_moved_copied_or_replaced_is_read() {
    let world = World::new();
    world.make();
    let projects = world.projects();
    let (shop, away) = (projects.join("shop"), world.repo.join("../away"));
    repository(&shop);
    pushed(&shop);
    repository(&away);
    let tree = |repo: &Path, path: PathBuf| {
        let to = path.display().to_string();
        git(repo, &["worktree", "add", "--quiet", "--detach", &to]);
        path
    };
    let moved = |repo: &Path, path: PathBuf| {
        let to = path.with_extension("moved");
        std::fs::rename(tree(repo, path), &to).unwrap();
        std::fs::write(to.join("new"), "").unwrap();
        to
    };
    moved(&world.clone, projects.join("ours"));
    let theirs = moved(&shop, projects.join("theirs"));
    let copy = projects.join("copy");
    std::fs::create_dir(&copy).unwrap();
    std::fs::copy(theirs.join(".git"), copy.join(".git")).unwrap();
    for file in ["new", "newer"] {
        std::fs::write(copy.join(file), "").unwrap();
    }
    for name in ["clone", "tree"] {
        std::fs::remove_dir_all(tree(&shop, projects.join(name))).unwrap();
    }
    repository(&projects.join("clone"));
    tree(&away, projects.join("tree"));
    for what in ["running", "stopped"] {
        let read: Vec<(String, usize, usize)> = (world.beside(what).into_iter())
            .map(|(name, loose)| {
                let changes = loose.changes.values().sum();
                (
                    name.replace("~/projects/", ""),
                    loose.unpushed_beside,
                    changes,
                )
            })
            .collect();
        let expected = [
            ("clone", 1, 0),
            ("copy", 0, 2),
            ("ours.moved", 0, 1),
            ("shop", 0, 0),
            ("theirs.moved", 0, 1),
            ("tree", 1, 0),
        ];
        let expected = expected.map(|(name, commits, files)| (name.to_owned(), commits, files));
        assert_eq!(read, expected, "{what}");
    }
}

/// As the ones a test reads: a change to it is one of the repository around it.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_bare_repository_that_is_some_others_files_is_not_read() {
    let world = World::new();
    world.make();
    let shop = world.projects().join("shop");
    repository(&shop);
    for outer in [&world.clone, &shop] {
        bare_ones(&world, outer);
    }
    let beside = world.beside("running");
    let names: Vec<&String> = beside.keys().collect();
    let expected = [
        "clone/tests/work.git",
        "~/projects/shop",
        "~/projects/shop/tests/work.git",
    ];
    assert_eq!(names, expected);
}

/// Two in `outer`'s folder `tests`: `tracked.git`, one of its files, and
/// `work.git`.
fn bare_ones(world: &World, outer: &Path) {
    let from = world.repo.display().to_string();
    for name in ["tracked.git", "work.git"] {
        let bare = outer.join("tests").join(name).display().to_string();
        git(outer, &["clone", "--quiet", "--bare", &from, &bare]);
        if name == "tracked.git" {
            git(outer, &["add", "-A"]);
            git(outer, &["commit", "--quiet", "-m", "tests"]);
        }
    }
}

/// A package in `folder` that reads git's folders, and has some of their names.
fn package(folder: &Path) {
    for name in ["objects", "refs"] {
        let folder = folder.join("site-packages/git").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("base.py"), "").unwrap();
    }
}

/// By this computer's own programs, a Mac's too: no sandbox's are there.
#[test]
fn a_projects_own_folder_is_read_as_a_sandbox_is() {
    let world = World::new();
    let repo = std::fs::canonicalize(&world.repo).unwrap();
    std::fs::write(repo.join(".git/info/exclude"), "deps\n").unwrap();
    repository(&repo.join("deps/lib"));
    package(&repo.join("deps"));
    bare_ones(&world, &repo);
    let beside = read_folder(&repo).unwrap().1.unwrap();
    let names: Vec<PathBuf> = beside.keys().map(PathBuf::from).collect();
    assert_eq!(names, [repo.join("deps/lib"), repo.join("tests/work.git")]);
    // It may be a worktree that was moved, with a stash.
    let (old, new) = (repo.with_file_name("old"), repo.with_file_name("new"));
    let path = old.display().to_string();
    git(&repo, &["worktree", "add", "--quiet", "--detach", &path]);
    std::fs::rename(&old, &new).unwrap();
    std::fs::write(repo.join("a.txt"), "stashed\n").unwrap();
    git(&repo, &["stash", "--quiet"]);
    std::fs::write(new.join("new"), "").unwrap();
    let changes = [(new.display().to_string(), 1)];
    assert_eq!(folder(&new).changes, changes.into());
    assert_eq!(folder(&repo).stashes, 1);
}

/// A repository has a `HEAD` or a `config` too.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn folders_with_the_names_of_gits_are_no_repository() {
    let world = World::new();
    world.make();
    std::fs::write(world.clone.join(".git/info/exclude"), ".venv\n").unwrap();
    for outer in [world.clone.join(".venv"), world.projects().join("plain")] {
        package(&outer);
    }
    let plain = Loose {
        files: 2,
        ..Loose::default()
    };
    let beside = world.beside("running");
    assert_eq!(beside, [("~/projects/plain".to_owned(), plain)].into());
}

/// A clone of the project beside it, which a remote has all of.
fn cloned(world: &World, name: &str) -> PathBuf {
    let (from, to) = (
        format!("file://{}", world.repo.display()),
        world.projects().join(name),
    );
    let path = to.display().to_string();
    git(&world.repo, &["clone", "--quiet", &from, &path]);
    far(&to);
    to
}

/// Its origin is a host's, as what is at a path may go too.
fn far(repo: &Path) {
    let url = "https://example.com/r.git";
    git(repo, &["remote", "set-url", "origin", url]);
}

/// All of its `main` is on a host.
fn pushed(repo: &Path) {
    let url = "https://example.com/r.git";
    git(repo, &["remote", "add", "origin", url]);
    git(repo, &["update-ref", "refs/remotes/origin/main", "main"]);
}

/// It goes with the sandbox, or is gone.
#[test]
fn a_remote_at_a_path_that_goes_too_keeps_nothing() {
    let world = World::new();
    world.make();
    let shop = cloned(&world, "shop");
    commit(&shop, "mine");
    let count = |name: &str| world.beside("running")[name].unpushed_beside;
    let outside = tempfile::tempdir().unwrap();
    let away = outside.path().join("bare.git").display().to_string();
    git(&shop, &["init", "--quiet", "--bare", &away]);
    git(&shop, &["remote", "add", "away", &away]);
    git(&shop, &["push", "--quiet", "away", "main"]);
    assert_eq!(count("~/projects/shop"), 1);
    // Whatever its branches are called here.
    let to = "+refs/heads/*:refs/remotes/backup/*";
    git(&shop, &["config", "remote.away.fetch", to]);
    git(&shop, &["fetch", "--quiet", "away"]);
    assert_eq!(count("~/projects/shop"), 1);
    // The clone's too, but for its origin, which is the owner's repository.
    git(&world.clone, &["checkout", "--quiet", "--detach"]);
    let loose = commit(&world.clone, "loose");
    git(
        &world.clone,
        &["push", "--quiet", &away, "HEAD:refs/heads/loose"],
    );
    git(&world.clone, &["remote", "add", "away", &away]);
    git(&world.clone, &["fetch", "--quiet", "away"]);
    git(&world.clone, &["checkout", "--quiet", "main"]);
    assert!(world.loose("running").commits.contains(&loose));
    // One in the volume goes too, and may have it no more.
    let bare = world.projects().join("bare.git");
    let path = bare.display().to_string();
    git(&shop, &["init", "--quiet", "--bare", &path]);
    git(&shop, &["remote", "add", "bare", &path]);
    git(&shop, &["push", "--quiet", "bare", "main:work"]);
    git(&bare, &["update-ref", "-d", "refs/heads/work"]);
    assert_eq!(count("~/projects/shop"), 1);
    git(&shop, &["remote", "remove", "bare"]);
    // A copy of one there names what that has on no host, and no more.
    git(&shop, &["remote", "remove", "away"]);
    let copy = world.projects().join("copy");
    let (from, to) = (shop.display().to_string(), copy.display().to_string());
    git(&shop, &["clone", "--quiet", &from, &to]);
    assert_eq!((count("~/projects/shop"), count("~/projects/copy")), (1, 1));
    // And when each has the other's.
    git(&shop, &["remote", "add", "copy", "../copy"]);
    git(&shop, &["fetch", "--quiet", "copy"]);
    assert_eq!((count("~/projects/shop"), count("~/projects/copy")), (1, 1));
    std::fs::remove_dir_all(&shop).unwrap();
    assert!(count("~/projects/copy") > 0);
}

/// The owner's git reads it, on this host.
#[test]
fn a_repository_in_a_projects_folder_runs_nothing() {
    let world = World::new();
    std::fs::write(world.repo.join(".git/info/exclude"), "deps\n").unwrap();
    let library = world.repo.join("deps/lib");
    repository(&library);
    std::fs::write(library.join("a.txt"), "a\n").unwrap();
    std::fs::write(library.join(".gitattributes"), "*.txt filter=x=y\n").unwrap();
    git(&library, &["add", "-A"]);
    git(&library, &["commit", "--quiet", "-m", "files"]);
    let ran = world.repo.with_file_name("ran");
    let run = format!("touch '{}'; cat", ran.display());
    for key in ["core.fsmonitor", "filter.x=y.clean", "filter.x=y.process"] {
        git(&library, &["config", key, &run]);
    }
    git(&library, &["config", "filter.x=y.required", "true"]);
    std::fs::write(library.join("a.txt"), "b\n").unwrap();
    let beside = read_folder(&world.repo).unwrap().1.unwrap();
    let (_, loose) = beside.first_key_value().unwrap();
    assert_eq!(loose.changes.values().sum::<usize>(), 1, "{loose:?}");
    assert_eq!((loose.unread.as_ref(), ran.exists()), (None, false));
    // Nor a filter of the owner's, which may do as that repository's config says.
    let global = world.repo.with_file_name("global");
    let path = global.display().to_string();
    git(
        &world.repo,
        &["config", "--file", &path, "filter.own.clean", &run],
    );
    std::fs::write(library.join(".gitattributes"), "*.txt filter=own\n").unwrap();
    let read = |folder: &Path| {
        let mut read = folder_command(folder, BESIDE_TIME);
        read.env("GIT_CONFIG_GLOBAL", &global);
        answer_within(read, FOLDER_TIME).unwrap()
    };
    let beside = read(&world.repo).1.unwrap();
    let (_, loose) = beside.first_key_value().unwrap();
    assert_eq!(loose.changes.values().sum::<usize>(), 2, "{loose:?}");
    assert_eq!((loose.unread.as_ref(), ran.exists()), (None, false));
    // The project's own is the owner's, and keeps them.
    std::fs::write(world.repo.join(".gitattributes"), "*.txt filter=own\n").unwrap();
    std::fs::write(world.repo.join("a.txt"), "c\n").unwrap();
    read(&world.repo).0.unwrap();
    assert!(ran.exists());
    // A clone left half made there is no project's.
    std::fs::remove_file(&ran).unwrap();
    let folder = world.repo.with_file_name("cut");
    std::fs::create_dir(&folder).unwrap();
    std::fs::rename(&library, folder.join(".vendetta-clone.whole")).unwrap();
    assert!(read(&folder).0.is_err());
    assert!(!ran.exists());
}

/// Not when it says that it is the project's either.
#[test]
fn a_repository_that_says_it_is_the_projects_runs_nothing() {
    let world = World::new();
    let repo = &world.repo;
    std::fs::write(repo.join(".gitattributes"), "*.txt filter=own\n").unwrap();
    git(repo, &["config", "extensions.worktreeConfig", "true"]);
    let nested = repo.join("lib");
    repository(&nested);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "--quiet", "-m", "lib"]);
    let of = |file: &str| nested.join(".git").join(file);
    std::fs::copy(repo.join(".git/index"), of("index")).unwrap();
    std::fs::copy(repo.join(".gitattributes"), nested.join(".gitattributes")).unwrap();
    std::fs::write(of("commondir"), "../../.git\n").unwrap();
    std::fs::write(nested.join("a.txt"), "changed\n").unwrap();
    let ran = repo.with_file_name("ran");
    let run = format!("touch '{}'; cat", ran.display());
    let config = of("config.worktree").display().to_string();
    git(
        repo,
        &["config", "--file", &config, "filter.own.clean", &run],
    );
    let (itself, _) = read_folder(repo).unwrap();
    let nested = std::fs::canonicalize(&nested).unwrap();
    let changes = itself.unwrap().unwrap().loose.changes;
    assert!(changes[&nested.display().to_string()] > 0, "{changes:?}");
    assert!(!ran.exists());
}

/// A pipe in `file`'s place: what opens it waits for good.
fn pipe(file: &Path) {
    std::fs::remove_file(file).unwrap();
    let made = Command::new("mkfifo").arg(file).status().unwrap();
    assert!(made.success());
}

/// Nor does one that never answers keep the owner from removing the project.
#[test]
fn a_repository_that_never_answers_is_named() {
    let world = World::new();
    let repo = std::fs::canonicalize(&world.repo).unwrap();
    std::fs::write(repo.join(".git/info/exclude"), "deps\n").unwrap();
    for name in ["lib", "pipe"] {
        repository(&repo.join("deps").join(name));
    }
    pipe(&repo.join("deps/pipe/.git/config"));
    // The limit is the script's own, waited out sooner for the one that never answers. A Mac may
    // have no `timeout`: there it is whole seconds, and one may be none.
    let real = Command::new("/bin/sh")
        .args(["-c", "command -v timeout"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let mut read = folder_command(&repo, if real.is_empty() { "2" } else { BESIDE_TIME });
    if !real.is_empty() {
        let bin = repo.with_file_name("bin");
        std::fs::create_dir(&bin).unwrap();
        let sooner = format!(
            "#!/bin/sh\n[ \"$1\" -gt 0 ] && [ \"$1\" -le {BESIDE_TIME} ] || exit 1\n\
             case $* in */deps/pipe*) shift; set -- 0.2 \"$@\" ;; esac\nexec {} \"$@\"\n",
            real.trim()
        );
        std::fs::write(bin.join("timeout"), sooner).unwrap();
        let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(bin.join("timeout"), run).unwrap();
        let path = std::env::var("PATH").unwrap();
        read.env("PATH", format!("{}:{path}", bin.display()));
    }
    let (itself, beside) = answer_within(read, FOLDER_TIME).unwrap();
    assert!(itself.unwrap().is_some());
    let beside = beside.unwrap();
    let of = |name: &str| &beside[&repo.join("deps").join(name).display().to_string()];
    assert_eq!(
        (of("lib").unpushed_beside, of("lib").unread.as_ref()),
        (1, None)
    );
    assert_eq!(of("pipe").unread.as_deref(), Some(LATE));
}

/// The first reading is the project's own, which only the deadline here ends.
#[test]
fn a_project_that_never_answers_is_an_error() {
    let world = World::new();
    pipe(&world.repo.join(".git/config"));
    let started = std::time::Instant::now();
    let read = folder_command(&world.repo, BESIDE_TIME);
    let error = answer_within(read, Duration::from_millis(300)).unwrap_err();
    assert!(error.to_string().contains("timed out"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// The log of where they were made went with the worktree.
#[test]
fn a_tag_hides_no_commit_of_a_branch() {
    let world = World::new();
    world.make();
    let shop = cloned(&world, "shop");
    let tree = world.projects().join("tree");
    let path = tree.display().to_string();
    git(&shop, &["worktree", "add", "--quiet", "-b", "work", &path]);
    for text in ["one", "two"] {
        // Not in the second of the merge, which the log here has.
        let earlier = [("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")];
        let commit = ["commit", "--quiet", "--allow-empty", "-m", text];
        git_with(&tree, &earlier, &commit);
    }
    git(&shop, &["merge", "--quiet", "--ff-only", "work"]);
    git(&shop, &["worktree", "remove", &path]);
    git(&shop, &["branch", "--quiet", "-d", "work"]);
    git(&shop, &["tag", "v1"]);
    for what in ["running", "stopped"] {
        let beside = world.beside(what);
        assert_eq!(beside["~/projects/shop"].unpushed_beside, 2, "{what}");
    }
}

/// What only a tag of it has may be nowhere else.
#[test]
fn a_mirror_kept_as_a_copy_counts_its_tags() {
    let world = World::new();
    world.make();
    let shop = cloned(&world, "shop");
    git(&shop, &["checkout", "--quiet", "--detach"]);
    commit(&shop, "mine");
    git(&shop, &["tag", "mine"]);
    git(&shop, &["checkout", "--quiet", "main"]);
    let from = shop.display().to_string();
    let copy = world.projects().join("copy.git").display().to_string();
    git(&shop, &["clone", "--quiet", "--mirror", &from, &copy]);
    std::fs::remove_dir_all(&shop).unwrap();
    let beside = world.beside("running");
    // All of it: that it came from there says nothing now that it is gone.
    assert_eq!(beside["~/projects/copy.git"].unpushed_beside, 2);
}

/// The volume is there in the run on a stopped sandbox, and they are not.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_deleted_worktree_in_projects_is_not_asked_about() {
    let world = World::new();
    world.make();
    let shop = cloned(&world, "shop");
    let mut gone = Vec::new();
    for (repo, name) in [(&world.clone, "ours"), (&shop, "theirs")] {
        let tree = world.projects().join(name);
        let path = tree.display().to_string();
        git(repo, &["worktree", "add", "--quiet", "--detach", &path]);
        std::fs::remove_dir_all(&tree).unwrap();
        gone.push(path);
    }
    let (clone, beside) = answers(world.all("stopped", BESIDE_TIME)).unwrap();
    let ours = clone.unwrap().unwrap().loose;
    let theirs = &beside.unwrap()["~/projects/shop"];
    for (loose, gone) in [(&ours, &gone[0]), (theirs, &gone[1])] {
        assert_eq!((loose.changes[gone], loose.unseen.len()), (0, 0));
    }
}

/// Its tags came with a fetch, as its branches did.
#[test]
fn a_release_in_a_bare_repository_with_worktrees_is_no_work() {
    let world = World::new();
    world.make();
    git(&world.repo, &["checkout", "--quiet", "--detach"]);
    commit(&world.repo, "release");
    git(&world.repo, &["tag", "v1"]);
    git(&world.repo, &["checkout", "--quiet", "main"]);
    let site = world.projects().join("site");
    std::fs::create_dir_all(&site).unwrap();
    let from = world.repo.display().to_string();
    git(&site, &["clone", "--quiet", "--bare", &from, ".bare"]);
    std::fs::write(site.join(".git"), "gitdir: ./.bare\n").unwrap();
    let branches = "+refs/heads/*:refs/remotes/origin/*";
    git(&site, &["config", "remote.origin.fetch", branches]);
    git(&site, &["fetch", "--quiet", "origin"]);
    far(&site);
    git(&site, &["worktree", "add", "--quiet", "main"]);
    let unpushed = || world.beside("running")["~/projects/site/.bare"].unpushed_beside;
    assert_eq!(unpushed(), 0);
    commit(&site.join("main"), "mine");
    assert_eq!(unpushed(), 1);
}

/// Its branch stays there, and only what is not committed goes.
#[test]
fn a_worktree_in_a_projects_folder_loses_no_commit_of_a_repository_outside() {
    let world = World::new();
    let outside = world.repo.join("../outside");
    repository(&outside);
    let tree = std::fs::canonicalize(&world.repo).unwrap().join("tree");
    let path = tree.display().to_string();
    git(
        &outside,
        &["worktree", "add", "--quiet", "-b", "tree", &path],
    );
    commit(&tree, "mine");
    std::fs::write(tree.join("new"), "").unwrap();
    let beside = read_folder(&world.repo).unwrap().1.unwrap();
    let tree = &beside[&path];
    assert_eq!((tree.unpushed_beside, tree.changes[&path]), (0, 1));
}

/// They ask for nothing, so their number is no reason to.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn very_many_files_beside_the_clone_are_counted() {
    let world = World::new();
    world.make();
    let projects = world.projects();
    std::fs::create_dir_all(projects.join("large")).unwrap();
    for file in 0..10_001 {
        File::create(projects.join(format!("large/{file}"))).unwrap();
    }
    repository(&projects.join("shop"));
    let beside = world.beside("running");
    let large = &beside["~/projects/large"];
    assert_eq!((large.files, &large.unread), (10_001, &None));
    assert_eq!(beside["~/projects/shop"].unpushed_beside, 1);
}

/// Wherever it is cut, and whatever a folder is called.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn an_answer_about_what_is_beside_the_clone_is_whole_or_an_error() {
    let world = World::new();
    world.make();
    repository(&world.projects().join("shop"));
    let ran = world.all("running", BESIDE_TIME);
    let at = ran.stdout.find("\nbeside ").unwrap() + "\nbeside 0".len();
    let said = |stdout: &str| {
        answers(Ran {
            stdout: stdout.to_owned(),
            ..ran.clone()
        })
    };
    assert_eq!(said(&ran.stdout).unwrap().1.unwrap().len(), 1);
    for end in at..ran.stdout.len() {
        let (clone, beside) = said(&ran.stdout[..end]).unwrap();
        assert!(clone.is_ok() && beside.is_err(), "{:?}", &ran.stdout[..end]);
    }
    assert!(said("clone\nend\n").is_err());
    for list in ["files 1", "beside a\nfiles x", "beside a\ncount"] {
        let (_, beside) = said(&format!("none\nend\n\nbeside 0\n{list}\nend\n")).unwrap();
        assert!(beside.is_err(), "{list:?}");
    }
    // No name keeps the others from being said.
    for name in ["new\nline", "ta\tb"] {
        std::fs::create_dir(world.projects().join(name)).unwrap();
        std::fs::write(world.projects().join(name).join("file"), "").unwrap();
    }
    repository(&world.projects().join("re\npo"));
    let beside = world.beside("running");
    assert_eq!(beside["~/projects/new?line"].files, 1);
    assert_eq!(beside["~/projects/ta?b"].files, 1);
    assert!(beside["~/projects/re?po/.git"].unread.is_some());
    assert_eq!(beside["~/projects/shop"].unpushed_beside, 1);
}

/// The commits any ref of `repo` has.
fn all(repo: &Path) -> BTreeSet<String> {
    let all = git(repo, &["rev-list", "--all"]);
    all.lines().map(str::to_owned).collect()
}

/// It is larger than one argument of a program may be.
#[test]
fn a_long_log_hides_no_commit() {
    let world = World::new();
    git(&world.repo, &["checkout", "--quiet", "--detach"]);
    let mine = commit(&world.repo, "mine");
    git(&world.repo, &["tag", "backup"]);
    git(&world.repo, &["checkout", "--quiet", "main"]);
    let log = world.repo.join(".git/logs/HEAD");
    let mut long: String = (0..4000)
        .map(|n| {
            format!(
                "{n:040x} {:040x} T <t@example.com> 1 +0000\tcommit: x\n",
                n + 1
            )
        })
        .collect();
    long += &std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, long).unwrap();
    let unpushed = folder(&world.repo).unpushed;
    assert!(unpushed.contains(&mine), "{unpushed:?}");
    assert_eq!(unpushed, all(&world.repo));
}

/// In the image's UTF-8 locale a log's line that is not UTF-8 is no text.
#[test]
fn a_commit_in_another_encoding_is_read() {
    let world = World::new();
    let message = world.repo.join("../message").display().to_string();
    std::fs::write(&message, b"caf\xe9\n").unwrap();
    let mine = ["commit", "--quiet", "--allow-empty", "-F", &message];
    git(&world.repo, &mine);
    git(&world.repo, &["tag", "backup"]);
    git(&world.repo, &["reset", "--quiet", "--hard", "HEAD~1"]);
    let output = owners("/bin/sh")
        .args(["-c", READ, "sh"])
        .arg(&world.repo)
        .arg("folder")
        .env("LC_ALL", "C.UTF-8")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stdout).unwrap();
    let unpushed = holds(&said).unwrap().unwrap().loose.unpushed;
    assert_eq!(unpushed, all(&world.repo));
}

/// It has what was resolved in it, whatever git calls the step.
#[test]
fn a_merge_that_a_rebase_made_is_read() {
    let world = World::new();
    let repo = &world.repo;
    git(repo, &["checkout", "--quiet", "-b", "side"]);
    commit(repo, "side");
    git(repo, &["checkout", "--quiet", "--detach", "main"]);
    let base = commit(repo, "base");
    git(repo, &["checkout", "--quiet", "--detach", "main"]);
    commit(repo, "mine");
    git(repo, &["merge", "--quiet", "--no-edit", "side"]);
    let onto = [
        "rebase",
        "--quiet",
        "--rebase-merges",
        "--onto",
        &base,
        "main",
    ];
    git(repo, &onto);
    git(repo, &["rev-parse", "--verify", "HEAD^2"]);
    git(repo, &["tag", "rebased"]);
    git(repo, &["checkout", "--quiet", "main"]);
    assert_eq!(folder(repo).unpushed, all(repo));
}

/// A worktree outside it stays, whatever is in its place now.
#[test]
fn only_what_is_in_a_projects_folder_is_read() {
    let world = World::new();
    let outside = world.repo.join("../outside");
    let path = outside.display().to_string();
    git(
        &world.repo,
        &["worktree", "add", "--quiet", "--detach", &path],
    );
    std::fs::write(outside.join("new.txt"), "").unwrap();
    let nested = outside.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    commit(&nested, "nested");
    git(&outside, &["add", "nested"]);
    let own = git(&world.repo, &["rev-parse", "HEAD"]);
    let repo = std::fs::canonicalize(&world.repo).unwrap();
    let lost = Loose {
        changes: [(repo.display().to_string(), 0)].into(),
        unpushed: [own].into(),
        ..Loose::default()
    };
    assert_eq!(folder(&world.repo), lost);
    std::fs::remove_dir_all(&outside).unwrap();
    std::fs::create_dir(&outside).unwrap();
    assert_eq!(folder(&world.repo), lost);
}

/// A bundle of it says nothing of the commits it lacks, and no clone comes of it.
#[test]
fn a_shallow_repository_is_named_as_one() {
    let world = World::new();
    commit(&world.repo, "two");
    let from = format!("file://{}", world.repo.display());
    let shallow = world.repo.join("../shallow");
    let path = shallow.display().to_string();
    git(
        &world.repo,
        &["clone", "--quiet", "--depth", "1", &from, &path],
    );
    let into = world.repo.join("../shallow.bundle");
    let error = bundle_all(&shallow, &into).unwrap_err().to_string();
    let helps = format!("git -C {path} fetch --unshallow");
    assert!(error.contains(&helps), "{error}");
    git(&shallow, &["fetch", "--quiet", "--unshallow"]);
    bundle_all(&shallow, &into).unwrap();
}

/// The owner's repository would name a commit that nothing has.
#[test]
fn work_in_a_submodule_is_read() {
    let world = World::new();
    let library = world.repo.join("../library");
    std::fs::create_dir(&library).unwrap();
    git(&library, &["init", "--quiet", "--initial-branch=main"]);
    commit(&library, "library");
    // A release on no branch of its remote's, and a commit nothing there names.
    // One made in the second it is checked out in would pass for one made there.
    git(&library, &["checkout", "--quiet", "--detach"]);
    let release = ["commit", "--quiet", "--allow-empty", "-m", "release"];
    let earlier = [("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")];
    git_with(&library, &earlier, &release);
    git(&library, &["tag", "v1"]);
    let pinned = commit(&library, "pinned");
    git(&library, &["checkout", "--quiet", "main"]);
    git(
        &library,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let from = format!(
        "file://{}",
        std::fs::canonicalize(&library).unwrap().display()
    );
    world.make();
    git(
        &world.clone,
        &["submodule", "--quiet", "add", &from, "vendor/lib"],
    );
    git(&world.clone, &["commit", "--quiet", "-m", "library"]);
    let inside = world.clone.join("vendor/lib");
    far(&inside);
    let of = |loose: Loose| {
        let changes = loose.changes.values().sum::<usize>();
        (loose.unpushed.len(), loose.stashes, changes)
    };
    let read = || of(world.loose("running"));
    for at in ["main", "v1", &pinned] {
        git(&inside, &["fetch", "--quiet", &from, at]);
        git(&inside, &["checkout", "--quiet", "--detach", at]);
        if at == pinned {
            // What came from a path may go with it.
            assert_eq!(read(), (1, 0, 1));
            let fetched = world.clone.join(".git/modules/vendor/lib/FETCH_HEAD");
            let said = std::fs::read_to_string(&fetched).unwrap();
            std::fs::write(&fetched, said.replace(&from, "https://example.com/lib")).unwrap();
        }
        // The new pointer is the one change.
        assert_eq!(read(), (0, 0, usize::from(at != "main")), "{at}");
    }
    commit(&inside, "mine");
    git(&world.clone, &["commit", "--quiet", "-am", "pointer"]);
    assert_eq!(read(), (1, 0, 0));
    std::fs::write(inside.join("new"), "").unwrap();
    assert_eq!(read(), (1, 0, 1));
    git(&inside, &["stash", "--quiet", "--include-untracked"]);
    assert_eq!(read(), (1, 1, 0));
    // One no longer checked out keeps its own.
    git(&inside, &["branch", "mine"]);
    let without = ["submodule", "--quiet", "deinit", "vendor/lib"];
    git(&world.clone, &without);
    assert_eq!(read(), (1, 1, 0));
    // Git says nothing of what is in its folder now.
    std::fs::write(inside.join("notes"), "").unwrap();
    assert_eq!(read(), (1, 1, 1));
    std::fs::remove_file(inside.join("notes")).unwrap();
    // A repository added as it was has its git folder in it.
    embed(&world, "nested");
    assert_eq!(read(), (2, 1, 0));
    embed(&world, "bibliothèque");
    assert_eq!(read(), (3, 1, 0));
}

/// More of them than a program's arguments may be.
#[test]
fn a_fetch_of_very_many_branches_is_read() {
    let world = World::new();
    world.make();
    let nested = embed(&world, "nested");
    assert_eq!(world.loose("running").unpushed.len(), 1);
    let head = git(&nested, &["rev-parse", "HEAD"]);
    let came = format!("{head}\t\tbranch 'main' of https://example.com/nested\n");
    std::fs::write(nested.join(".git/FETCH_HEAD"), came.repeat(50_000)).unwrap();
    assert!(world.loose("running").unpushed.is_empty());
}

/// That repository has its commits, and is not where only the clone is.
#[test]
fn another_repositorys_worktree_is_read_while_the_sandbox_runs() {
    let world = World::new();
    world.make();
    let tree = format!("{}/tree", world.folder());
    let add = ["worktree", "add", "--quiet", "--detach", &tree];
    git(&world.repo, &add);
    git(&world.clone, &["add", "tree"]);
    git(&world.clone, &["commit", "--quiet", "-m", "tree"]);
    let new = Path::new(&tree).join("new");
    std::fs::write(&new, "").unwrap();
    assert_eq!(world.loose("running").changes[&tree], 1);
    std::fs::remove_file(&new).unwrap();
    let running = world.loose("running");
    assert_eq!((running.changes[&tree], running.unseen.len()), (0, 0));
    std::fs::rename(&world.repo, world.clone.join("../away")).unwrap();
    assert_eq!(world.loose("stopped").unseen, [tree]);
    world.answer("running").unwrap_err();
}

/// Git keeps its repository, which still names the folder that went.
#[test]
#[cfg_attr(target_os = "macos", ignore = "a sandbox's programs are Linux's")]
fn a_submodule_taken_out_is_no_damage() {
    let world = World::new();
    world.make();
    let from = format!("file://{}", world.repo.display());
    let add = ["submodule", "--quiet", "add", &from, "vendor/lib"];
    git(&world.clone, &add);
    far(&world.clone.join("vendor/lib"));
    let mine = commit(&world.clone.join("vendor/lib"), "mine");
    git(&world.clone, &["add", "vendor/lib"]);
    git(&world.clone, &["commit", "--quiet", "-m", "library"]);
    git(&world.clone, &["rm", "--quiet", "vendor/lib"]);
    git(&world.clone, &["commit", "--quiet", "-m", "without"]);
    assert!(!world.clone.join("vendor/lib").exists());
    for what in ["running", "stopped"] {
        let read = world.loose(what);
        assert_eq!(read.unpushed, [mine.clone()].into(), "{what}");
        assert_eq!(read.changes.values().sum::<usize>(), 0, "{what}");
        assert!(read.unseen.is_empty(), "{what}");
    }
}

/// What was not committed is only in the rebase's own folder.
#[test]
fn a_rebase_that_stopped_is_work() {
    let world = World::new();
    world.make();
    let tree = format!("{}/tree", world.folder());
    git(&world.clone, &["worktree", "add", "--quiet", &tree]);
    commit(Path::new(&tree), "one");
    commit(Path::new(&tree), "two");
    std::fs::write(Path::new(&tree).join("a.txt"), "changed\n").unwrap();
    let stopped = owner_git(Path::new(&tree))
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args([
            "rebase",
            "--quiet",
            "--autostash",
            "--exec",
            "false",
            "HEAD~1",
        ])
        .output()
        .unwrap();
    assert!(!stopped.status.success(), "{stopped:?}");
    let read = world.loose("running");
    assert_eq!((read.changes[&tree], read.stashes), (0, 0));
    assert_eq!((read.unfinished, world.loose("stopped").unfinished), (1, 1));
    git(Path::new(&tree), &["rebase", "--abort"]);
    let read = world.loose("running");
    assert_eq!((read.changes[&tree], read.unfinished), (1, 0));
}

/// A run on the clone alone has none of the sandbox's own files.
#[test]
fn the_users_git_settings_change_nothing() {
    let world = World::new();
    world.make();
    let home = world.repo.join("../home");
    std::fs::create_dir_all(home.join(".config/git")).unwrap();
    std::fs::write(home.join(".config/git/ignore"), "new.txt\n").unwrap();
    std::fs::write(home.join(".gitconfig"), "[core]\n\texcludesFile = ~/own\n").unwrap();
    std::fs::write(home.join("own"), "other.txt\n").unwrap();
    for name in ["new.txt", "other.txt"] {
        std::fs::write(world.clone.join(name), "").unwrap();
    }
    let changes = |home: &Path| {
        let clone = world.clone.display().to_string();
        let output = Command::new("/bin/sh")
            .args(["-c", &format!("{INSIDE}{READ}"), "sh", &clone, "running"])
            .env("HOME", home)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        holds(&said).unwrap().unwrap().loose.changes[&world.folder()]
    };
    assert_eq!(changes(Path::new("/nonexistent")), 2);
    assert_eq!(changes(&home), 2);
}

/// Its path takes two lines of an answer, or has what is between a branch and
/// its commit.
#[test]
fn a_worktree_whose_path_has_a_line_break_or_a_tab_is_not_nothing() {
    for name in ["new\nline", "a\ttab"] {
        let world = World::new();
        world.make();
        let tree = format!("{}/../{name}", world.folder());
        git(
            &world.clone,
            &["worktree", "add", "--quiet", "--detach", &tree],
        );
        std::fs::write(Path::new(&tree).join("new.txt"), "").unwrap();
        assert!(world.read(true).is_err(), "{name:?}");
    }
}

/// Wherever it is cut: none of its answers is the start of another.
#[test]
fn an_answer_cut_short_is_never_taken_for_a_whole_one() {
    let world = World::new();
    let mut answers = vec![world.answer("").unwrap()];
    assert_eq!(holds(&answers[0]).unwrap(), None);
    world.make();
    git(&world.clone, &["branch", "end"]);
    git(&world.clone, &["checkout", "--quiet", "--detach"]);
    git(
        &world.clone,
        &["commit", "--quiet", "--allow-empty", "-m", "loose"],
    );
    std::fs::write(world.clone.join("a.txt"), "changed\n").unwrap();
    git(&world.clone, &["stash", "--quiet"]);
    answers.extend(["", "running", "stopped"].map(|what| world.answer(what).unwrap()));
    for answer in answers {
        holds(&answer).unwrap();
        for end in 0..answer.len() {
            assert!(holds(&answer[..end]).is_err(), "{:?}", &answer[..end]);
        }
    }
    for said in [
        "clone\nwhat 1\nend\n",
        "clone\nchanges x /a\nend\n",
        "clone\ncommit abc\nend\n",
        "clone\nunpushed\nend\n",
        "clone\nunfinished x\nend\n",
        "clone\nchanges 1 /a\u{1b}[31m\nend\n",
        "clone\nchanges 1 /a\tb\nend\n",
        "clone\nabc\trefs/heads/x\nend\n",
        "none\nclone\nend\n",
        "end\n",
        "\nend\n",
    ] {
        assert!(holds(said).is_err(), "{said:?}");
    }
}

#[test]
fn only_the_clone_itself_says_it_has_no_branches() {
    let world = World::new();
    let clone = world.clone.display().to_string();
    git(&world.clone, &["init", "--quiet"]);
    let none = sh(BUNDLE, &[&clone], b"");
    assert_eq!(none.status.code(), Some(NO_BRANCHES), "{none:?}");
    assert!(none.stdout.is_empty());
    // One that is gone or broken did not say so.
    std::fs::remove_file(world.clone.join(".git/HEAD")).unwrap();
    for folder in [clone.as_str(), "/nonexistent/clone"] {
        let failed = sh(BUNDLE, &[folder], b"");
        assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    }
    let world = World::new();
    world.make();
    let bundled = sh(BUNDLE, &[&world.clone.display().to_string()], b"");
    assert!(bundled.status.success(), "{bundled:?}");
    let file = world.repo.join("../out");
    std::fs::write(&file, bundled.stdout).unwrap();
    let said = String::from_utf8(bundled.stderr).unwrap();
    assert_eq!(
        said.trim().parse(),
        Ok(std::fs::metadata(&file).unwrap().len())
    );
    let heads = git(
        &world.repo,
        &["bundle", "list-heads", &file.display().to_string()],
    );
    assert!(heads.ends_with("refs/heads/main"), "{heads}");
}

/// A process killed while it had one leaves it, and git's lock on it.
#[test]
fn a_bundle_a_killed_process_left_goes_with_the_next() {
    let folder = tempfile::tempdir().unwrap();
    let mut ended = Command::new("true").spawn().unwrap();
    ended.wait().unwrap();
    let mut running = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let own = std::process::id();
    let names = |pid: u32| {
        [
            format!(".fetch-{pid}.bundle"),
            format!(".fetch-{pid}.bundle.lock"),
        ]
    };
    let kept = [".fetch-x.bundle", ".update-1.txt", "fetch-1.bundle"].map(str::to_owned);
    let mut live = names(running.id()).to_vec();
    live.extend(kept);
    for name in names(ended.id()).iter().chain(&names(own)).chain(&live) {
        std::fs::write(folder.path().join(name), "").unwrap();
    }
    let path = bundle_file(folder.path(), "fetch");
    running.kill().unwrap();
    running.wait().unwrap();
    assert_eq!(path, folder.path().join(format!(".fetch-{own}.bundle")));
    let mut left: Vec<String> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    live.sort();
    assert_eq!(left, live);
}

#[test]
fn a_branch_whose_commit_is_not_here_is_unfetched() {
    let world = World::new();
    world.make();
    let known = git(&world.repo, &["rev-parse", "HEAD"]);
    git(&world.clone, &["checkout", "--quiet", "-b", "work"]);
    git(
        &world.clone,
        &["commit", "--quiet", "--allow-empty", "-m", "work"],
    );
    let new = git(&world.clone, &["rev-parse", "HEAD"]);
    let heads = format!("{known}\trefs/heads/main\n{new}\trefs/heads/work\n");
    assert_eq!(unknown_heads(&world.repo, &heads).unwrap(), ["work"]);
    assert!(unknown_heads(&world.repo, "").unwrap().is_empty());
    // Its object alone is not enough: git deletes one that no ref has.
    let clone = world.clone.display().to_string();
    git(
        &world.repo,
        &["fetch", "--quiet", "--no-write-fetch-head", &clone, "work"],
    );
    git(&world.repo, &["cat-file", "-e", &new]);
    assert_eq!(unknown_heads(&world.repo, &heads).unwrap(), ["work"]);
    // The owner looks at it for a while, and then at something else.
    git(&world.repo, &["checkout", "--quiet", "--detach", &new]);
    assert_eq!(unknown_heads(&world.repo, &heads).unwrap(), ["work"]);
    // Of many, those alone, one that is nowhere here too.
    let gone = "1".repeat(40);
    let lacks = || lacking(&world.repo, &[&known, &gone, &new]);
    assert_eq!(lacks(), [gone.as_str(), new.as_str()]);
    git(&world.repo, &["branch", "mine", &new]);
    assert_eq!(lacks(), [gone.as_str()]);
    assert!(unknown_heads(&world.repo, &heads).unwrap().is_empty());
    for bad in [
        "fatal: not a git repository",
        "\n",
        "abc\trefs/heads/x",
        &format!("{known}\trefs/tags/x"),
        &format!("{known}\trefs/heads/\u{1b}[31mx"),
        &format!("--all{}\trefs/heads/x", &known[5..]),
    ] {
        assert!(unknown_heads(&world.repo, bad).is_err(), "{bad:?}");
    }
}
