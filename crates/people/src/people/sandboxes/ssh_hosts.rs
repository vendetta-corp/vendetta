//! An SSH host's sandbox: one on another host (`[hosts]`), which
//! mounts nothing of this one. What a local sandbox mounts reaches it another
//! way: the image is copied from this host's runtime (`save` into the
//! host's `load`), the clone is a volume there (`clone`), and the folders a
//! local sandbox mounts read-only (its instructions and the proxies'
//! gitconfigs and shared files, never a socket) are copied in as root whenever
//! they change. Credentials never cross: the link carries the proxies' sockets.

use super::{Sandbox, provisioner::Runtime};
use anyhow::{Context, Result, bail, ensure};
use sha2::Digest;
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::{LastingChild, OwnedChild};

/// How long moving a bundle may take.
pub(super) const BUNDLE_TIME: Duration = Duration::from_secs(600);
/// How long copying the folders in may take: the supervisor waits on it.
const SYNC_TIME: Duration = Duration::from_secs(30);
/// The most one copied folder holds.
const MAX_SYNC: u64 = 16 << 20;

/// How a command ended: its exit code (-1 for a signal) and what it said last.
pub(super) struct Ended {
    pub code: i32,
    said: String,
}

impl Ended {
    /// All it said, or its end.
    pub(super) fn said(&self) -> &str {
        &self.said
    }

    pub(super) fn last(&self) -> &str {
        self.said.trim().lines().last().unwrap_or_default().trim()
    }

    pub(super) fn checked(self, what: &str) -> Result<()> {
        ensure!(self.code == 0, "{what} failed: {}", self.why());
        Ok(())
    }

    /// Why it failed: git's last errors, which its advice and what failed for
    /// want of them come after, else its last line.
    fn why(&self) -> String {
        const ERRORS: usize = 4;
        let errors: Vec<&str> = self
            .said
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("error:") || line.starts_with("fatal:"))
            .collect();
        match (&errors[errors.len().saturating_sub(ERRORS)..], self.last()) {
            ([], "") => "no error output".to_owned(),
            ([], last) => last.to_owned(),
            (errors, _) => errors.join("; "),
        }
    }
}

/// What a command prints, passed on to this one's stderr when `told`, its
/// URLs without their queries.
struct Said<R> {
    from: R,
    told: bool,
    queries: vendetta_provision::Queries,
}

impl<R: Read> Read for Said<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let read = self.from.read(into)?;
            let kept = self.queries.cut(&mut into[..read]);
            // All of it a query's: nothing is not the end.
            if kept == 0 && read > 0 {
                continue;
            }
            if self.told {
                // One nobody reads any more ends no command.
                let _ = std::io::stderr().write_all(&into[..kept]);
            }
            return Ok(kept);
        }
    }
}

/// Runs `command` with these ends, ending it with all it started past
/// `deadline`. Cut off with this process, a copy would leave half of what it
/// makes: it goes on.
pub(super) fn run(
    mut command: Command,
    stdin: Stdio,
    stdout: Stdio,
    deadline: Duration,
    what: &str,
) -> Result<Ended> {
    command.stdin(stdin).stdout(stdout);
    let said = listen(&mut command, false)?;
    let child = LastingChild::spawn(&mut command);
    // It keeps the pipe's other end, and with it the end of what is read.
    drop(command);
    let mut child = child.with_context(|| format!("{what}: starting"))?;
    let ended = child.wait_until(Instant::now() + deadline)?;
    drop(child);
    ended_as(ended, said, what)
}

/// Runs `command`, passing on all it prints as it comes, its progress: of use
/// only to this process, it ends with it however that ends, and past
/// `deadline`.
pub(super) fn run_told(mut command: Command, deadline: Duration, what: &str) -> Result<Ended> {
    command.stdin(Stdio::null());
    let said = listen(&mut command, true)?;
    let child = OwnedChild::spawn(&mut command);
    drop(command);
    let mut child = child.with_context(|| format!("{what}: starting"))?;
    let ended = child.wait_until(Instant::now() + deadline)?;
    drop(child);
    ended_as(ended, said, what)
}

/// The end of what `command` says to its stderr, read as it comes; with
/// `told`, of its stdout too, and passed on.
fn listen(command: &mut Command, told: bool) -> Result<std::thread::JoinHandle<String>> {
    let (from, to) = std::io::pipe()?;
    if told {
        command.stdout(to.try_clone()?);
    }
    command.stderr(to);
    Ok(vendetta_instance::spawn(move || {
        let mut said = Said {
            from,
            told,
            queries: Default::default(),
        };
        String::from_utf8_lossy(&vendetta_provision::tail(&mut said, 64 << 10)).into_owned()
    }))
}

fn ended_as(
    ended: Option<std::process::ExitStatus>,
    said: std::thread::JoinHandle<String>,
    what: &str,
) -> Result<Ended> {
    let Some(status) = ended else {
        bail!("{what} timed out");
    };
    Ok(Ended {
        code: status.code().unwrap_or(-1),
        said: said.join().unwrap_or_default(),
    })
}

/// [`run`], an error unless it ended well.
fn checked(command: Command, stdin: Stdio, deadline: Duration, what: &str) -> Result<()> {
    run(command, stdin, Stdio::null(), deadline, what)?.checked(what)
}

/// Goes before each script that is sent something: puts its input, `$1` bytes,
/// in the file `$f`. Inside, a lost connection reads as the input's end, so
/// one shorter than was said ends here, whatever the script would make of it.
/// It is read before the script takes a lock, as a run whose connection is
/// gone may wait for its input for good.
pub(super) const TAKE: &str = r#"n=$1; shift
f=$(mktemp) || exit 1
trap "rm -f $f" EXIT
head -c "$n" > "$f" || exit 1
got=$(wc -c < "$f")
[ "$got" -eq "$n" ] || { echo "what was sent came cut short: $got of $n bytes" >&2; exit 1; }
"#;

/// A script run inside on a file sent there.
pub(super) struct Sent<'a> {
    /// The file, whole in the script's `$f`.
    pub input: &'a Path,
    pub script: &'a str,
    pub args: &'a [&'a str],
    pub root: bool,
    pub deadline: Duration,
    pub what: &'a str,
}

/// Runs `sent` in the running sandbox.
pub(super) fn send(runtime: &Runtime, sandbox: &Sandbox, sent: Sent<'_>) -> Result<()> {
    let input = File::open(sent.input)?;
    let length = input.metadata()?.len().to_string();
    let script = format!("{TAKE}{}", sent.script);
    let mut command = vec!["/bin/sh", "-c", &script, "sh", &length];
    command.extend(sent.args);
    let command = runtime.pipe_command(&sandbox.container, sent.root, &command)?;
    checked(command, input.into(), sent.deadline, sent.what)
}

/// The image's id, as either runtime writes it.
pub(crate) fn same_image(a: &str, b: &str) -> bool {
    let plain = |id: &str| id.trim().trim_start_matches("sha256:").to_owned();
    !a.trim().is_empty() && plain(a) == plain(b)
}

/// What each host calls the image it last got: runtimes name one image
/// differently, so a host's sandbox is current when it runs the host's copy,
/// and one that pulls has only what was pushed for it.
fn images_file(state: &Path) -> PathBuf {
    state.join("sandboxes/hosts.json")
}

/// What is recorded for the host `on`.
fn image_on(state: &Path, on: &str) -> Option<serde_json::Value> {
    let text = std::fs::read(images_file(state)).ok()?;
    let mut images: serde_json::Value = serde_json::from_slice(&text).ok()?;
    Some(images.get_mut(on)?.take())
}

/// The host's id of `tag`, as recorded when it was copied.
pub fn recorded(state: &Path, on: &str, tag: &str) -> Option<String> {
    let image = image_on(state, on)?;
    (image["tag"] == tag)
        .then(|| image["id"].as_str().map(str::to_owned))
        .flatten()
}

/// The image the host last pulled, as [`record_pulled`] kept it.
pub(super) fn pulled(state: &Path, on: &str) -> Option<String> {
    image_on(state, on)?["pulled"].as_str().map(str::to_owned)
}

/// Keeps that the host pulled `reference`: what reads a clone there once its
/// sandbox has no container, whatever is built here since.
pub(super) fn record_pulled(state: &Path, on: &str, reference: &str) -> Result<()> {
    if pulled(state, on).as_deref() == Some(reference) {
        return Ok(());
    }
    record(state, on, serde_json::json!({"pulled": reference}))
}

fn record(state: &Path, on: &str, image: serde_json::Value) -> Result<()> {
    let folder = super::projects::directory(state)?;
    // Another command's record for another host is in the same file.
    let end = Instant::now() + Duration::from_secs(10);
    let _recording = loop {
        // No sandbox's lock has this name.
        if let Some(lock) = vendetta_protocol_rt::lock_state_file(&folder, ".hosts.recording")? {
            break lock;
        }
        ensure!(
            Instant::now() < end,
            "Another record of a host's image did not end"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let file = images_file(state);
    let mut images: serde_json::Value = std::fs::read(&file)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    images[on] = image;
    vendetta_base::files::write_replacing(
        &file,
        &format!("{}\n", serde_json::to_string_pretty(&images)?),
        0o600,
    )
}

/// Keeps the host's id of `tag`, copied there.
fn record_copy(state: &Path, on: &str, tag: &str, id: &str) -> Result<()> {
    record(state, on, serde_json::json!({"tag": tag, "id": id}))
}

/// `tag`'s layers here (hex), bottom first, as its runtime lists them.
fn image_layers(local: &Runtime, tag: &str) -> Result<Vec<String>> {
    let id = local
        .image_id(tag)?
        .with_context(|| format!("No image {tag} here"))?;
    let image = local
        .images()?
        .into_iter()
        .find(|image| same_image(&image.id, &id))
        .with_context(|| format!("No image {tag} here"))?;
    Ok(image
        .layers
        .iter()
        .map(|layer| super::layers::hex(layer).to_owned())
        .collect())
}

/// `tag` saved here into the host's load, the layers in `present` emptied.
fn copy(local: &Runtime, remote: &Runtime, tag: &str, present: &HashSet<String>) -> Result<()> {
    let mut save = local
        .save_command(tag)?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Saving the image")?;
    let out = save.stdout.take().context("No image stream")?;
    let mut load = remote
        .load_command()?
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Loading the image on the host")?;
    let into = load.stdin.take().context("No load stream")?;
    let present = present.clone();
    let filtered = vendetta_instance::spawn(move || super::layers::filter(out, into, &present));
    let loaded = load.wait().context("Loading the image on the host");
    let filtered = filtered.join();
    let saved = save.wait();
    ensure!(saved?.success(), "Saving the image {tag} failed");
    ensure!(
        loaded?.success(),
        "Loading the image {tag} on the host failed"
    );
    match filtered {
        Ok(result) => result.map(drop).context("Copying the image's stream"),
        Err(_) => bail!("Copying the image's stream failed"),
    }
}

/// Copies `tag` from this host's runtime to `sandbox`'s host, unless it is
/// there, and records the host's id of it.
pub(crate) fn ensure_image(
    local: &Runtime,
    remote: &Runtime,
    sandbox: &Sandbox,
    tag: &str,
) -> Result<()> {
    let state = vendetta_protocol_rt::state_directory();
    let on_host = sandbox
        .on_host
        .as_ref()
        .map(|(name, _)| name.as_str())
        .unwrap_or_default();
    if let Some(id) = remote.image_id(tag)? {
        return record_copy(&state, on_host, tag, &id);
    }
    // Layers the host holds under any image cross as empty files, found by
    // their files' names as the save streams by: one save, no reading first.
    let present: HashSet<String> = remote
        .images()?
        .iter()
        .flat_map(|image| &image.layers)
        .map(|layer| super::layers::hex(layer).to_owned())
        .collect();
    // Whether any file may be emptied: unknown layers here may be.
    let shared = match image_layers(local, tag) {
        Ok(layers) => {
            let lacking = layers.iter().filter(|layer| !present.contains(*layer));
            println!(
                "Copying the image {tag} to the host: {} of {} layers, the rest are there",
                lacking.count(),
                layers.len()
            );
            layers.iter().any(|layer| present.contains(layer))
        }
        Err(error) => {
            println!("Copying the image {tag} to the host, its layers unlisted: {error:#}");
            !present.is_empty()
        }
    };
    if let Err(error) = copy(local, remote, tag, &present) {
        ensure!(shared, error);
        println!("Copying the whole image: the host refused it without its layers ({error:#})");
        copy(local, remote, tag, &HashSet::new())?;
    }
    let id = remote
        .image_id(tag)?
        .with_context(|| format!("The host has no image {tag} after loading it"))?;
    record_copy(&state, on_host, tag, &id)
}

/// Every folder one may get, with or without files for it now: its container
/// is made with them all.
pub(super) const COPIED: [&str; 5] = [
    super::INSTRUCTIONS_MOUNT,
    crate::people::connections::MOUNT,
    crate::git_proxy::MOUNT,
    crate::claude_proxy::MOUNT,
    crate::claude_proxy::TOOLS_MOUNT,
];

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

/// What the copied folders hold now, as one digest: copied again when it changes.
pub fn fingerprint(sandbox: &Sandbox) -> String {
    let mut digest = sha2::Sha256::new();
    for (folder, mount, skip) in copied(sandbox) {
        digest.update(mount.as_bytes());
        for file in files(&folder, skip) {
            digest.update(file.as_os_str().as_encoded_bytes());
            digest.update(std::fs::read(folder.join(&file)).unwrap_or_default());
        }
    }
    format!("{:x}", digest.finalize())
}

/// Unpacks each copied folder `$2`…, `0/`, `1/`… of the archive `$f`, inside
/// itself, as it may be a mount and all there is to write; then puts what is
/// in it in its place, and `$1`, what was copied, in its mark, last. So a copy
/// cut off while it is sent or unpacked changes nothing, and one cut off later
/// is no copy yet. Where every folder has that mark nothing is written: the
/// sandbox itself knows, as one that started again may have lost the copy,
/// whatever its runtime calls it. A lock inside holds against an earlier one that runs on
/// with its connection gone. Root's copies are root's, whoever unpacked.
const COPY_IN: &str = r#"PATH=/usr/bin:/bin
umask 022
exec 9</etc && flock 9 || exit 1
m=$1 i=0 there=1; shift
for d; do [ "$(cat "$d/.vendetta-copied" 2>/dev/null)" = "$m" ] || there=; done
[ -z "$there" ] || exit 0
for d; do
  n=$d/.vendetta-copied.new o=$d/.vendetta-copied.old
  mkdir -p "$d" && rm -rf "$n" "$o" && mkdir "$n" "$o" \
    && tar -x --no-same-owner --no-same-permissions --strip-components=1 -C "$n" -f "$f" "$i" \
    && chmod -R u=rwX,go=rX "$n" || exit 1
  [ "$(id -u)" != 0 ] || { chown -hR root:root "$n" && chown root:root "$d" && chmod 755 "$d"; } || exit 1
  i=$((i + 1))
done
for d; do
  cd "$d" && rm -f .vendetta-copied || exit 1
  n=.vendetta-copied.new o=.vendetta-copied.old
  for e in * .[!.]* ..?*; do
    [ "$e" != "$n" ] && [ "$e" != "$o" ] && { [ -e "$e" ] || [ -L "$e" ]; } || continue
    [ -e "$n/$e" ] || rm -rf "./$e" || exit 1
  done
  for e in "$n"/* "$n"/.[!.]* "$n"/..?*; do
    [ -e "$e" ] || continue
    t=./${e##*/}
    if [ -d "$t" ] || [ -d "$e" ] && [ -e "$t" ]; then mv -T "$t" "$o/${e##*/}" || exit 1; fi
    mv -fT "$e" "$t" || exit 1
  done
  rm -rf "$n" "$o" && echo "$m" > .vendetta-copied || exit 1
done"#;

/// One copy of a sandbox's folders at a time: its worker's link and a command
/// starting it both copy.
fn copying(sandbox: &Sandbox) -> Result<File> {
    vendetta_protocol_rt::private_state_directory(&sandbox.directory)?;
    let end = Instant::now() + SYNC_TIME;
    loop {
        if let Some(lock) =
            vendetta_protocol_rt::lock_state_file(&sandbox.directory, ".copied.lock")?
        {
            return Ok(lock);
        }
        ensure!(
            Instant::now() < end,
            "Another copy of the sandbox's files did not end"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Copies the folders in, readable and unwritable by agents, replacing what
/// was there, unless their copy `now` is ([`COPY_IN`]).
pub fn sync(runtime: &Runtime, sandbox: &Sandbox, now: &str) -> Result<()> {
    let _copying = copying(sandbox)?;
    let folders = copied(sandbox);
    let stage = sandbox.directory.join(".copied");
    let _ = std::fs::remove_dir_all(&stage);
    let result = (|| {
        let mut args = vec![now];
        let mut members = Vec::new();
        for (at, (folder, mount, skip)) in folders.iter().enumerate() {
            let member = at.to_string();
            let into = stage.join(&member);
            std::fs::create_dir_all(&into)?;
            let mut total = 0;
            for file in files(folder, *skip) {
                let target = into.join(&file);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                total += std::fs::copy(folder.join(&file), &target)?;
                ensure!(
                    total <= MAX_SYNC,
                    "{} holds too much to copy",
                    folder.display()
                );
            }
            args.push(mount);
            members.push(member);
        }
        let packed = stage.join("tar");
        let mut tar = vendetta_instance::command("tar");
        tar.arg("-c").arg("-f").arg(&packed);
        tar.arg("-C").arg(&stage).arg("--");
        tar.args(members);
        checked(tar, Stdio::null(), SYNC_TIME, "Packing the sandbox's files")?;
        send(
            runtime,
            sandbox,
            Sent {
                input: &packed,
                script: COPY_IN,
                args: &args,
                root: true,
                deadline: SYNC_TIME,
                what: "Copying the sandbox's files",
            },
        )
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_ids_compare_as_either_runtime_writes_them() {
        assert!(same_image("sha256:abc", "abc"));
        assert!(same_image("abc", "abc\n"));
        assert!(!same_image("", ""));
        assert!(!same_image("sha256:abc", "sha256:abd"));
    }

    #[test]
    fn a_failure_says_what_git_failed_on_not_its_advice() {
        let why = |said: &str| {
            Ended {
                code: 1,
                said: said.into(),
            }
            .checked("Cloning")
            .unwrap_err()
            .to_string()
        };
        // A clone on a full disk, as git says it: its checkout, and before that.
        let checkout = "error: unable to write file src/a.rs\n\
            error: unable to write file src/b.rs\n\
            fatal: unable to checkout working tree\n\
            warning: Clone succeeded, but checkout failed.\n\
            You can inspect what was checked out with 'git status'\n\
            and retry with 'git restore --source=HEAD :/'\n\n";
        assert_eq!(
            why(checkout),
            "Cloning failed: error: unable to write file src/a.rs; \
             error: unable to write file src/b.rs; fatal: unable to checkout working tree"
        );
        let objects = "fatal: write error: No space left on device\n\
            error: index-pack died\n\
            fatal: remote transport reported error\n";
        assert!(
            why(objects).contains("No space left on device"),
            "{}",
            why(objects)
        );
        // One line for each file it could not write is too much.
        let many = "error: x\n".repeat(1000);
        assert_eq!(
            why(&many),
            "Cloning failed: error: x; error: x; error: x; error: x"
        );
        assert_eq!(why("one\ntwo\n"), "Cloning failed: two");
        assert_eq!(why("\n"), "Cloning failed: no error output");
    }

    /// Runs `script` as [`send`] does, `sent` bytes of `input` reaching it.
    fn inside(script: &str, args: &[&str], input: &[u8], sent: usize) -> (bool, String) {
        let mut child = Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // One that reads nothing ends the write.
        let _ = child.stdin.take().unwrap().write_all(&input[..sent]);
        let ran = child.wait_with_output().unwrap();
        (
            ran.status.success(),
            String::from_utf8(ran.stdout).unwrap().trim().to_owned(),
        )
    }

    /// What `folder` holds, as `PATH=TEXT`, sorted.
    fn holds(folder: &Path) -> Vec<String> {
        fn walk(root: &Path, at: &Path, into: &mut Vec<String>) {
            for entry in std::fs::read_dir(at).unwrap().flatten() {
                let path = entry.path();
                let name = path.strip_prefix(root).unwrap().display().to_string();
                if path.is_dir() {
                    walk(root, &path, into);
                } else {
                    into.push(format!(
                        "{name}={}",
                        std::fs::read_to_string(&path).unwrap()
                    ));
                }
            }
        }
        let mut found = Vec::new();
        walk(folder, folder, &mut found);
        found.sort();
        found
    }

    /// A copy replaces what each folder holds and marks it last; one cut off
    /// on its way changes nothing, and one that ended in between is made over.
    #[test]
    fn a_copy_replaces_what_is_in_a_folder_and_never_the_folder() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let world = tempfile::tempdir().unwrap();
        let (stage, one, two) = (
            world.path().join("stage"),
            world.path().join("one"),
            world.path().join("deep/two"),
        );
        let put = |file: &str, text: &str| {
            let path = stage.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let pack = || {
            let mut tar = Command::new("tar");
            tar.args(["-c", "-C"]).arg(&stage).args(["--", "0", "1"]);
            tar.output().unwrap().stdout
        };
        let folders = [&one, &two].map(|folder| folder.display().to_string());
        let copy = |mark: &str, tar: &[u8], sent: usize| {
            let script = format!("{TAKE}{COPY_IN}");
            let length = tar.len().to_string();
            inside(
                &script,
                &[&length, mark, &folders[0], &folders[1]],
                tar,
                sent,
            )
            .0
        };
        std::fs::create_dir(&one).unwrap();
        let folder = std::fs::metadata(&one).unwrap().ino();
        put("0/file", "a");
        put("0/dir/in", "b");
        put("0/.hidden", "c");
        put("0/-a b", "d");
        put("1/run.sh", "e");
        let run = stage.join("1/run.sh");
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let first = pack();
        assert!(copy("m1", &first, first.len()));
        let whole = [
            "-a b=d",
            ".hidden=c",
            ".vendetta-copied=m1\n",
            "dir/in=b",
            "file=a",
        ];
        assert_eq!(holds(&one), whole);
        assert_eq!(holds(&two), [".vendetta-copied=m1\n", "run.sh=e"]);
        let mode = std::fs::metadata(two.join("run.sh")).unwrap().mode();
        assert_eq!(mode & 0o777, 0o755);
        // The copy that is there is left as it is, until a folder lost it.
        std::fs::write(one.join("file"), "kept").unwrap();
        assert!(copy("m1", &first, first.len()));
        assert_eq!(std::fs::read(one.join("file")).unwrap(), b"kept");
        std::fs::remove_file(two.join(".vendetta-copied")).unwrap();
        assert!(copy("m1", &first, first.len()));
        assert_eq!(holds(&one), whole);
        // A file for a folder, a folder for a file, and files that go.
        std::fs::remove_dir_all(&stage).unwrap();
        put("0/file/in", "f");
        put("0/dir", "g");
        std::fs::create_dir(stage.join("1")).unwrap();
        let second = pack();
        assert!(!copy("m2", &second, second.len() / 2));
        assert_eq!(holds(&one), whole, "one cut short changed something");
        // What an earlier one left when it ended while it moved.
        std::fs::create_dir_all(one.join(".vendetta-copied.new/half")).unwrap();
        std::fs::create_dir_all(one.join(".vendetta-copied.old/dir")).unwrap();
        std::fs::remove_file(one.join(".vendetta-copied")).unwrap();
        assert!(copy("m2", &second, second.len()));
        assert_eq!(holds(&one), [".vendetta-copied=m2\n", "dir=g", "file/in=f"]);
        assert_eq!(holds(&two), [".vendetta-copied=m2\n"]);
        assert_eq!(std::fs::metadata(&one).unwrap().ino(), folder);
        assert!(!one.join(".vendetta-copied.new").exists());
    }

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
}
