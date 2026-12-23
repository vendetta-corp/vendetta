//! What a sandbox that mounts nothing of this host's is given instead: the
//! folders a local one mounts read-only (its instructions and the proxies'
//! gitconfigs and shared files, never a socket), copied in while its agents
//! run, each only where the sandbox does not hold it as it is here.

use super::{Sandbox, provisioner::Runtime, ssh_hosts::run};
use anyhow::{Result, ensure};
use sha2::Digest;
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// How long copying the folders in may take: the supervisor waits on it.
const TIME: Duration = Duration::from_secs(30);
/// The most one copied folder holds.
const MAX: u64 = 16 << 20;

/// What a local sandbox mounts read-only, and where: each copied to a host's.
///
/// A folder's third part is a top-level entry left out of its copy: the
/// Claude folder holds the tools folder, which is copied once, to its own mount.
fn copied(sandbox: &Sandbox) -> Vec<(PathBuf, &'static str, Option<&'static str>)> {
    let mut folders = vec![
        (sandbox.instructions_dir(), super::INSTRUCTIONS_MOUNT, None),
        (
            sandbox.directory.join("providers"),
            crate::people::connections::MOUNT,
            None,
        ),
    ];
    if let Some(dir) = &sandbox.git_dir {
        folders.push((dir.clone(), crate::git_proxy::MOUNT, None));
    }
    if let Some(dir) = &sandbox.claude_dir {
        folders.push((
            dir.clone(),
            crate::claude_proxy::MOUNT,
            Some(crate::claude_proxy::TOOLS_TOP),
        ));
        folders.push((
            dir.join(crate::claude_proxy::TOOLS_TOP),
            crate::claude_proxy::TOOLS_MOUNT,
            None,
        ));
    }
    folders
}

/// Each regular file under `folder`, relative, sorted. A link is followed
/// (a skill is a link into `store/`), so the copy holds the files it points
/// at while they stay inside `folder`; sockets, links out of it and anything
/// else stay behind.
fn files(folder: &Path, skip: Option<&str>) -> Vec<PathBuf> {
    /// Links deeper than this are not followed, so a loop ends.
    const DEPTH: usize = 12;
    fn walk(
        root: &Path,
        inside: &Path,
        at: &Path,
        skip: Option<&str>,
        depth: usize,
        found: &mut Vec<PathBuf>,
    ) {
        let Ok(entries) = std::fs::read_dir(at) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if depth == 0 && skip.is_some_and(|name| entry.file_name() == name) {
                continue;
            }
            let Ok(kind) = std::fs::metadata(&path).map(|meta| meta.file_type()) else {
                continue;
            };
            if !std::fs::canonicalize(&path).is_ok_and(|real| real.starts_with(inside)) {
                continue;
            }
            if kind.is_dir() {
                if depth < DEPTH {
                    walk(root, inside, &path, skip, depth + 1, found);
                }
            } else if kind.is_file()
                && let Ok(relative) = path.strip_prefix(root)
            {
                found.push(relative.to_path_buf());
            }
        }
    }
    let mut found = Vec::new();
    let Ok(inside) = std::fs::canonicalize(folder) else {
        return found;
    };
    walk(folder, &inside, folder, skip, 0, &mut found);
    found.sort();
    found
}

/// In a copied folder, the digest of what it holds: gone with the container
/// that got the copy, so its reporter's hello says what is there
/// (`report::Hello::copied`).
const MARK: &str = ".vendetta-copied";

/// What each copied folder holds now, by mount, as a digest: copied again
/// when it changes.
pub(super) fn fingerprint(sandbox: &Sandbox) -> BTreeMap<String, String> {
    copied(sandbox)
        .into_iter()
        .map(|(folder, mount, skip)| (mount.to_owned(), digest(&folder, skip)))
        .collect()
}

fn digest(folder: &Path, skip: Option<&str>) -> String {
    let mut digest = sha2::Sha256::new();
    for file in files(folder, skip) {
        let path = folder.join(&file);
        let held = std::fs::read(&path).unwrap_or_default();
        let runs = std::fs::metadata(&path)
            .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0);
        let name = file.as_os_str().as_encoded_bytes();
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name);
        digest.update([u8::from(runs)]);
        digest.update((held.len() as u64).to_be_bytes());
        digest.update(held);
    }
    format!("{:x}", digest.finalize())
}

/// Inside a sandbox, the folders a host copied in, each with its digest.
pub(super) fn marks() -> BTreeMap<String, String> {
    marks_in(&[
        super::INSTRUCTIONS_MOUNT,
        crate::people::connections::MOUNT,
        crate::git_proxy::MOUNT,
        crate::claude_proxy::MOUNT,
        crate::claude_proxy::TOOLS_MOUNT,
    ])
}

fn marks_in(folders: &[&str]) -> BTreeMap<String, String> {
    folders
        .iter()
        .filter_map(|folder| {
            let mark = std::fs::read_to_string(Path::new(folder).join(MARK)).ok()?;
            Some(((*folder).to_owned(), mark.trim().to_owned()))
        })
        .collect()
}

/// Copies in the folders that differ from what the sandbox `has`, unwritable
/// by agents where it may be root, and returns what it has then.
pub(super) fn sync(
    runtime: &Runtime,
    sandbox: &Sandbox,
    has: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    // One copy at a time, from here: a command's or the worker's.
    let end = Instant::now() + TIME;
    let _copying = loop {
        let lock = vendetta_protocol_rt::lock_state_file(&sandbox.directory, ".copied.lock")?;
        if let Some(lock) = lock {
            break lock;
        }
        ensure!(
            Instant::now() < end,
            "Another copy of the sandbox's files does not end"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let now = fingerprint(sandbox);
    let changed: Vec<_> = copied(sandbox)
        .into_iter()
        .filter(|(_, mount, _)| has.get(*mount) != now.get(*mount))
        .collect();
    if changed.is_empty() {
        return Ok(now);
    }
    let stage = sandbox.directory.join(".copied");
    let _ = std::fs::remove_dir_all(&stage);
    let result = (|| {
        let mounts: Vec<&str> = changed.iter().map(|(_, mount, _)| *mount).collect();
        for (folder, mount, skip) in &changed {
            put(&stage, folder, mount, *skip, &now[*mount])?;
        }
        let packed = stage.join("tar");
        run(
            pack(&stage, &mounts),
            Stdio::null(),
            File::create(&packed)?.into(),
            TIME,
            "Packing the sandbox's files",
        )?;
        let length = std::fs::metadata(&packed)?.len().to_string();
        let time = TIME.as_secs().to_string();
        let mut arguments = vec!["/bin/sh", "-c", PLACE, "sh", &time, &length];
        arguments.extend(&mounts);
        run(
            runtime.pipe_command(&sandbox.container, true, &arguments)?,
            File::open(&packed)?.into(),
            Stdio::null(),
            TIME,
            "Copying the sandbox's files",
        )
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result.map(|()| now)
}

/// In a copied folder, its new files until they are in place, and their mark.
const NEXT: &str = ".next";
const NEXT_MARK: &str = ".next.mark";

/// Copies `folder` under `stage`, as `mount`'s next files and their mark.
fn put(stage: &Path, folder: &Path, mount: &str, skip: Option<&str>, mark: &str) -> Result<()> {
    let into = stage.join(mount.trim_start_matches('/'));
    let next = into.join(NEXT);
    std::fs::create_dir_all(&next)?;
    let mut total = 0;
    for file in files(folder, skip) {
        let target = next.join(&file);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        total += std::fs::copy(folder.join(&file), &target)?;
        ensure!(total <= MAX, "{} holds too much to copy", folder.display());
    }
    std::fs::write(into.join(NEXT_MARK), mark)?;
    Ok(())
}

/// The new files of `mounts` under `stage`, and their marks: never the folders
/// themselves, which unpacking would change.
fn pack(stage: &Path, mounts: &[&str]) -> Command {
    let mut tar = vendetta_instance::command("tar");
    tar.arg("-c").arg("-C").arg(stage).arg("--");
    for mount in mounts {
        let mount = mount.trim_start_matches('/');
        tar.args([NEXT, NEXT_MARK].map(|part| format!("{mount}/{part}")));
    }
    tar
}

/// Puts what [`pack`] packed, `$2` bytes, in place in each folder named after
/// it, while agents read them: what is no longer there goes, and each new file
/// is renamed over the old one. The folder itself stays, as it may be a mount,
/// and nothing beside it is written. Files are given to root only by root.
///
/// A connection that was cut reads as the end, so fewer bytes than said change
/// nothing; one that hangs may never end, so all is read before any lock, in
/// `$1` seconds: the host waits no longer.
const PLACE: &str = r#"set -e
umask 022
time=$1
length=$2
shift 2
packed=$(mktemp)
trap 'rm -f "$packed"' EXIT
timeout "$time" head -c "$length" > "$packed"
[ "$(wc -c < "$packed")" -eq "$length" ] || { echo "the copy was cut" >&2; exit 1; }
lock=3
for d in "$@"; do
  [ -d "$d" ] || mkdir -p "$d"
  eval "exec $lock<\"\$d\""
  flock -w 20 "$lock"
  lock=$((lock + 1))
  rm -rf "$d/.next" "$d/.next.mark"
done
tar -x --no-same-owner --no-same-permissions -C / -f "$packed"
for d in "$@"; do
  cd "$d"
  chmod -R u=rwX,go=rX .next .next.mark
  if [ "$(id -u)" = 0 ]; then
    chown -R root:root .next .next.mark
    chown root:root .
    chmod u=rwX,go=rX .
  fi
  rm -f .vendetta-copied
  find . -depth -mindepth 1 ! -path ./.next ! -path './.next/*' ! -path ./.next.mark -exec sh -c '
    for f; do
      if [ -L "$f" ] || [ ! -d "$f" ]; then
        [ -f ".next/$f" ] && [ ! -d "$f" ] || rm -f "$f" || exit 1
      elif [ ! -d ".next/$f" ]; then
        rm -rf "$f" || exit 1
      fi
    done' sh {} +
  cd .next
  find . -type d -exec sh -c 'cd .. && mkdir -p "$@"' sh {} +
  find . -type f -exec sh -c 'for f; do mv -fT "$f" "../$f" || exit 1; done' sh {} +
  cd ..
  rm -rf .next
  mv -fT .next.mark .vendetta-copied
done
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_claude_folder_leaves_the_tools_folder_to_its_own_mount() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("vendetta-tools/store/h")).unwrap();
        std::fs::write(root.path().join("vendetta-tools/store/h/SKILL.md"), "z").unwrap();
        std::fs::write(root.path().join("settings.json"), "{}").unwrap();
        assert_eq!(
            files(root.path(), Some("vendetta-tools")),
            [PathBuf::from("settings.json")]
        );
        assert_eq!(files(root.path(), None).len(), 2);
    }

    #[test]
    fn copied_folders_follow_links_inside_and_leave_sockets_and_links_out_behind() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        std::fs::create_dir_all(folder.join("shared/skills/a")).unwrap();
        std::fs::write(folder.join("gitconfig"), "x").unwrap();
        std::fs::write(folder.join("shared/skills/a/SKILL.md"), "y").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", folder.join("link")).unwrap();
        std::fs::create_dir_all(folder.join("store/h")).unwrap();
        std::fs::write(folder.join("store/h/SKILL.md"), "z").unwrap();
        std::os::unix::fs::symlink("../../store/h", folder.join("shared/skills/b")).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(folder.join("git.sock")).unwrap();
        assert_eq!(
            files(folder, None),
            [
                PathBuf::from("gitconfig"),
                PathBuf::from("shared/skills/a/SKILL.md"),
                PathBuf::from("shared/skills/b/SKILL.md"),
                PathBuf::from("store/h/SKILL.md"),
            ]
        );
    }

    /// A sandbox's folder in a temporary one, its parent not writable, as a
    /// pod's mounts are to an agent's user, and the host's folder for it.
    #[cfg(target_os = "linux")]
    struct Copied {
        root: tempfile::TempDir,
        host: PathBuf,
        inside: PathBuf,
    }

    #[cfg(target_os = "linux")]
    impl Copied {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let host = root.path().join("host");
            let inside = root.path().join("sandbox/instructions");
            std::fs::create_dir_all(&host).unwrap();
            std::fs::create_dir_all(&inside).unwrap();
            let copied = Self { root, host, inside };
            copied.parent_mode(0o555);
            copied
        }

        fn parent_mode(&self, mode: u32) {
            let parent = self.inside.parent().unwrap();
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(mode)).unwrap();
        }

        /// The sandbox's temporary folder.
        fn temporary(&self) -> PathBuf {
            self.root.path().join("tmp")
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.host.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        /// The host's folder, as it is sent in.
        fn packed(&self) -> Vec<u8> {
            let stage = self.root.path().join("stage");
            let _ = std::fs::remove_dir_all(&stage);
            let mount = self.inside.to_str().unwrap();
            put(&stage, &self.host, mount, None, &digest(&self.host, None)).unwrap();
            let packed = pack(&stage, &[mount]).output().unwrap();
            assert!(packed.status.success(), "{packed:?}");
            packed.stdout
        }

        /// Puts it in place, told of `length` bytes and sent `stream`; its
        /// connection is the caller's to end.
        fn placing(
            &self,
            length: usize,
            stream: &[u8],
        ) -> (std::process::Child, std::process::ChildStdin) {
            self.placing_within(TIME, length, stream)
        }

        fn placing_within(
            &self,
            time: Duration,
            length: usize,
            stream: &[u8],
        ) -> (std::process::Child, std::process::ChildStdin) {
            use std::io::Write;
            std::fs::create_dir_all(self.temporary()).unwrap();
            let mut place = Command::new("/bin/sh")
                .args(["-c", PLACE, "sh", &time.as_secs().to_string()])
                .arg(length.to_string())
                .arg(&self.inside)
                .env("TMPDIR", self.temporary())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut connection = place.stdin.take().unwrap();
            connection.write_all(stream).unwrap();
            (place, connection)
        }

        fn placed(&self) {
            let packed = self.packed();
            let (place, connection) = self.placing(packed.len(), &packed);
            drop(connection);
            let done = place.wait_with_output().unwrap();
            assert!(done.status.success(), "{done:?}");
        }

        /// What the sandbox's folder holds, by name, and what it says it does.
        fn held(&self) -> (BTreeMap<PathBuf, String>, Option<String>) {
            let mount = self.inside.to_str().unwrap();
            let held = files(&self.inside, Some(MARK))
                .into_iter()
                .map(|file| {
                    let text = std::fs::read_to_string(self.inside.join(&file)).unwrap();
                    (file, text)
                })
                .collect();
            (held, marks_in(&[mount]).remove(mount))
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(&self.inside)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Copied {
        fn drop(&mut self) {
            self.parent_mode(0o755);
        }
    }

    /// The folder may be a mount in one its user cannot write: the copy
    /// changes what it holds, never the folder.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_copy_takes_the_place_of_the_last_one_inside_its_folder() {
        use std::os::unix::fs::MetadataExt;
        let copied = Copied::new();
        copied.write("CLAUDE.md", "one");
        copied.write("a file", "was a file");
        copied.write("shared/skills/a/SKILL.md", "a");
        copied.write("shared/skills/b/SKILL.md", "b");
        copied.write("was a folder/x", "x");
        copied.placed();
        let folder = std::fs::metadata(&copied.inside).unwrap().ino();
        assert_eq!(copied.held().1, Some(digest(&copied.host, None)));

        copied.write("CLAUDE.md", "two");
        std::fs::remove_dir_all(copied.host.join("shared/skills/b")).unwrap();
        std::fs::remove_dir_all(copied.host.join("was a folder")).unwrap();
        copied.write("was a folder", "now a file");
        std::fs::remove_file(copied.host.join("a file")).unwrap();
        copied.write("a file/y", "now a folder");
        copied.placed();
        let (held, mark) = copied.held();
        let expected = [
            ("CLAUDE.md", "two"),
            ("a file/y", "now a folder"),
            ("shared/skills/a/SKILL.md", "a"),
            ("was a folder", "now a file"),
        ];
        assert_eq!(
            held,
            BTreeMap::from(expected.map(|(name, text)| (PathBuf::from(name), text.to_owned())))
        );
        assert_eq!(mark, Some(digest(&copied.host, None)));
        assert_eq!(
            copied.names(),
            [MARK, "CLAUDE.md", "a file", "shared", "was a folder"],
            "nothing of the copy is left, nor what is gone from the host"
        );
        assert_eq!(std::fs::metadata(&copied.inside).unwrap().ino(), folder);
    }

    /// Agents run while it is copied: each file is there at every moment, the
    /// old one or the new.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_running_agent_never_misses_a_file_while_it_is_copied() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let copied = Copied::new();
        // Long enough that one written in place would be seen half written.
        let text = |round: usize| format!("{round} ").repeat(20_000);
        copied.write("shared/skills/a/SKILL.md", &text(0));
        copied.placed();
        let file = copied.inside.join("shared/skills/a/SKILL.md");
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut reads = 0;
                while !done.load(Ordering::Relaxed) {
                    let held = std::fs::read_to_string(&file).expect("the file is there");
                    let round = held.split(' ').next().unwrap().parse().unwrap();
                    assert!(held == text(round), "a file of two copies");
                    reads += 1;
                }
                reads
            });
            for round in 1..12 {
                copied.write("shared/skills/a/SKILL.md", &text(round));
                copied.placed();
            }
            done.store(true, Ordering::Relaxed);
            assert!(reader.join().unwrap() > 0);
        });
    }

    /// A stream cut anywhere leaves what was there, and says so; the next
    /// copy is whole.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_copy_that_was_cut_changes_nothing() {
        let copied = Copied::new();
        copied.write("CLAUDE.md", "one");
        copied.placed();
        let before = copied.held();
        copied.write("CLAUDE.md", "two");
        copied.write("new", &"n".repeat(4000));
        let packed = copied.packed();
        // Before and in the first header, in a file, and after the last one.
        for cut in [0, 100, 1024, 3000, packed.len() - 1] {
            let (place, connection) = copied.placing(packed.len(), &packed[..cut]);
            drop(connection);
            let done = place.wait_with_output().unwrap();
            assert!(!done.status.success(), "cut at {cut}");
            assert_eq!(copied.held().1, before.1, "cut at {cut}");
            let kept = std::fs::read_to_string(copied.inside.join("CLAUDE.md")).unwrap();
            assert_eq!(kept, "one", "cut at {cut}");
        }
        copied.placed();
        let (held, mark) = copied.held();
        assert_eq!(held.len(), 2);
        assert_eq!(mark, Some(digest(&copied.host, None)));
        assert_eq!(copied.names(), [MARK, "CLAUDE.md", "new"]);
    }

    /// One whose connection hangs, neither whole nor ended, holds up no other,
    /// and changes nothing once it ends.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_copy_that_hangs_holds_up_no_other() {
        let copied = Copied::new();
        copied.write("CLAUDE.md", "one");
        // More than a pipe holds: once it is sent, the other end reads.
        copied.write("long", &"l".repeat(1 << 20));
        let packed = copied.packed();
        let (hung, connection) = copied.placing(packed.len(), &packed[..packed.len() - 1]);
        copied.write("CLAUDE.md", "two");
        copied.placed();
        drop(connection);
        let hung = hung.wait_with_output().unwrap();
        assert!(!hung.status.success(), "{hung:?}");
        let (held, mark) = copied.held();
        assert_eq!(held[Path::new("CLAUDE.md")], "two");
        assert_eq!(mark, Some(digest(&copied.host, None)));
    }

    /// Nothing ends a connection whose host is gone: the copy ends itself,
    /// and leaves nothing.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_copy_whose_connection_never_ends_gives_up() {
        let copied = Copied::new();
        copied.write("CLAUDE.md", "one");
        let packed = copied.packed();
        let (mut place, connection) =
            copied.placing_within(Duration::from_secs(1), packed.len(), &packed[..100]);
        let deadline = Instant::now() + Duration::from_secs(20);
        let ended = loop {
            if let Some(ended) = place.try_wait().unwrap() {
                break Some(ended);
            }
            if Instant::now() > deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        drop(connection);
        let _ = place.wait();
        assert!(!ended.expect("it still waits").success());
        assert_eq!(copied.held(), (BTreeMap::new(), None));
        let left = std::fs::read_dir(copied.temporary()).unwrap().count();
        assert_eq!(left, 0, "its temporary file is left");
    }

    #[test]
    fn a_copy_is_made_again_when_a_file_changes_its_name_text_or_mode() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("run");
        std::fs::write(&file, "x").unwrap();
        let mut seen = vec![digest(root.path(), None)];
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        seen.push(digest(root.path(), None));
        std::fs::write(&file, "y").unwrap();
        seen.push(digest(root.path(), None));
        std::fs::rename(&file, root.path().join("runs")).unwrap();
        seen.push(digest(root.path(), None));
        let different: std::collections::HashSet<_> = seen.iter().collect();
        assert_eq!(different.len(), seen.len(), "{seen:?}");
        assert_eq!(digest(root.path(), None), seen[3]);
    }
}
