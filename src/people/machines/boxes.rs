//! A box's machine: one on another computer (`[machines.boxes]`), which
//! mounts nothing of this one. What a local machine mounts reaches it another
//! way: the image is copied from this computer's runtime (`save` into the
//! box's `load`), the clone is a volume there, made inside from a bundle of
//! the owner's repository, and the folders a local machine mounts read-only
//! (its instructions and the proxies' gitconfigs and shared files, never a
//! socket) are copied in as root whenever they change. Branches move in and
//! out as bundles over the same pipe. Credentials never cross: the link
//! carries the proxies' sockets.

use super::{Machine, provisioner::Runtime};
use anyhow::{Context, Result, bail, ensure};
use sha2::Digest;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// How long moving a bundle may take.
const BUNDLE_TIME: Duration = Duration::from_secs(600);
/// How long copying the folders in may take: the supervisor waits on it.
const SYNC_TIME: Duration = Duration::from_secs(30);
/// The most one copied folder holds.
const MAX_SYNC: u64 = 16 << 20;

/// Runs `command` with these ends, killing its process group past
/// `deadline`; an error carries the last line it said.
fn run(
    mut command: Command,
    stdin: Stdio,
    stdout: Stdio,
    deadline: Duration,
    what: &str,
) -> Result<()> {
    let mut child = command
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .with_context(|| format!("{what}: starting"))?;
    let group = child.id() as libc::pid_t;
    let mut stderr = child.stderr.take().context("No stderr")?;
    let said = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = (&mut stderr).take(64 << 10).read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let end = Instant::now() + deadline;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            // SAFETY: kill reads no memory; the group is the child's own.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            let _ = child.wait();
            bail!("{what} timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let said = said.join().unwrap_or_default();
    ensure!(
        status.success(),
        "{what} failed: {}",
        said.trim().lines().last().unwrap_or("no error output")
    );
    Ok(())
}

/// The image's id, as either runtime writes it.
pub fn same_image(a: &str, b: &str) -> bool {
    let plain = |id: &str| id.trim().trim_start_matches("sha256:").to_owned();
    !a.trim().is_empty() && plain(a) == plain(b)
}

/// What each box calls the image last copied to it: runtimes name one image
/// differently, so a box's machine is current when it runs the box's copy.
fn images_file(state: &Path) -> PathBuf {
    state.join("machines/boxes.json")
}

/// The box's id of `tag`, as recorded when it was copied.
pub fn recorded(state: &Path, on_box: &str, tag: &str) -> Option<String> {
    let text = std::fs::read(images_file(state)).ok()?;
    let images: serde_json::Value = serde_json::from_slice(&text).ok()?;
    let entry = &images[on_box];
    (entry["tag"] == tag)
        .then(|| entry["id"].as_str().map(str::to_owned))
        .flatten()
}

fn record(state: &Path, on_box: &str, tag: &str, id: &str) -> Result<()> {
    let file = images_file(state);
    let mut images: serde_json::Value = std::fs::read(&file)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    images[on_box] = serde_json::json!({"tag": tag, "id": id});
    super::projects::directory(state)?;
    crate::people::members::setup::write_replacing(
        &file,
        &format!("{}\n", serde_json::to_string_pretty(&images)?),
        0o600,
    )
}

/// Each layer file of `tag`'s save and the layer it holds.
fn scan(local: &Runtime, tag: &str) -> Result<HashMap<String, String>> {
    let mut save = local
        .save_command(tag)?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Saving the image")?;
    let out = save.stdout.take().context("No image stream")?;
    let scanned = super::layers::scan(out);
    let saved = save.wait()?;
    ensure!(saved.success(), "Saving the image {tag} failed");
    scanned
}

/// `tag` saved here into the box's load, the files in `empty` emptied.
fn copy(local: &Runtime, remote: &Runtime, tag: &str, empty: &HashSet<String>) -> Result<()> {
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
        .context("Loading the image on the box")?;
    let into = load.stdin.take().context("No load stream")?;
    let empty = empty.clone();
    let filtered = std::thread::spawn(move || super::layers::filter(out, into, &empty));
    let loaded = load.wait().context("Loading the image on the box");
    let filtered = filtered.join();
    let saved = save.wait();
    ensure!(saved?.success(), "Saving the image {tag} failed");
    ensure!(
        loaded?.success(),
        "Loading the image {tag} on the box failed"
    );
    match filtered {
        Ok(result) => result.map(drop).context("Copying the image's stream"),
        Err(_) => bail!("Copying the image's stream failed"),
    }
}

/// Copies `tag` from this computer's runtime to `machine`'s box, unless it is
/// there, and records the box's id of it.
pub fn ensure_image(local: &Runtime, remote: &Runtime, machine: &Machine, tag: &str) -> Result<()> {
    let state = vendetta_protocol::state_directory();
    let on_box = machine
        .on_box
        .as_ref()
        .map(|(name, _)| name.as_str())
        .unwrap_or_default();
    if let Some(id) = remote.image_id(tag)? {
        return record(&state, on_box, tag, &id);
    }
    // Layers the box holds under any image cross as empty files: which file
    // is which layer, the save's own manifest says, read once first.
    let present: HashSet<String> = remote
        .images()?
        .iter()
        .flat_map(|image| &image.layers)
        .map(|layer| super::layers::hex(layer).to_owned())
        .collect();
    let files = if present.is_empty() {
        HashMap::new()
    } else {
        scan(local, tag).unwrap_or_else(|error| {
            println!("Copying the whole image: reading its layers failed: {error:#}");
            HashMap::new()
        })
    };
    let empty: HashSet<String> = files
        .iter()
        .filter(|(_, layer)| present.contains(*layer))
        .map(|(file, _)| file.clone())
        .collect();
    println!(
        "Copying the image {tag} to the box: {} of {} layers, the rest are there",
        files.len() - empty.len(),
        files.len()
    );
    if let Err(error) = copy(local, remote, tag, &empty) {
        ensure!(!empty.is_empty(), error);
        println!("Copying the whole image: the box refused it without its layers ({error:#})");
        copy(local, remote, tag, &HashSet::new())?;
    }
    let id = remote
        .image_id(tag)?
        .with_context(|| format!("The box has no image {tag} after loading it"))?;
    record(&state, on_box, tag, &id)
}

/// The image's user owns its volumes: a box's machine runs in its runtime's
/// own user mapping, so a volume an earlier container wrote in another
/// (Podman's keep-id) is given back to it, once.
pub fn own_volumes(runtime: &Runtime, machine: &Machine) -> Result<()> {
    let paths: Vec<String> = super::provisioner::spec(machine, "", "")
        .volumes
        .iter()
        .map(|volume| volume.path.clone())
        .collect();
    let script = "for d in \"$@\"; do [ \"$(stat -c %U \"$d\")\" = agent ] \
        || chown -R agent:agent \"$d\" || exit 1; done";
    let mut arguments = vec!["/bin/sh", "-c", script, "sh"];
    arguments.extend(paths.iter().map(String::as_str));
    let command = runtime.pipe_command(&machine.container, true, &arguments)?;
    run(
        command,
        Stdio::null(),
        Stdio::null(),
        BUNDLE_TIME,
        "Giving the machine's volumes to the image's user",
    )
}

/// The box's clone, made inside from a bundle of the owner's branches, its
/// origin `origin` (else the owner's repository's path, as a local clone's).
/// Done once: a clone already there is left as it is.
pub fn make_clone(runtime: &Runtime, machine: &Machine, origin: Option<&str>) -> Result<()> {
    let clone = machine.clone.display().to_string();
    let container = &machine.container;
    // The volume's folder is root's when made; the clone is the image user's.
    runtime
        .exec_root(container, &["chown", "agent:agent", &clone])?
        .checked("Giving the clone's volume to the image's user")?;
    let made = runtime
        .exec(container, None, &["test", "-e", &format!("{clone}/.git")])?
        .success();
    if made {
        return Ok(());
    }
    let bundle = machine.directory.join(".clone.bundle");
    let mut create = owner_git(&machine.repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(&bundle)
        .args(["HEAD", "--branches"]);
    let result = (|| {
        super::container::run(create, "Bundling your repository")?;
        let origin = origin
            .map(str::to_owned)
            .unwrap_or_else(|| machine.repo.display().to_string());
        let script = "f=$(mktemp) && cat > \"$f\" && git clone --quiet --no-tags \"$f\" \"$1\" \
            && git -C \"$1\" remote set-url origin \"$2\"; s=$?; rm -f \"$f\"; exit $s";
        let command = runtime.pipe_command(
            container,
            false,
            &["/bin/sh", "-c", script, "sh", &clone, &origin],
        )?;
        let file = File::open(&bundle)?;
        run(
            command,
            file.into(),
            Stdio::null(),
            BUNDLE_TIME,
            "Cloning inside the machine",
        )
    })();
    let _ = std::fs::remove_file(&bundle);
    result
}

/// Git in the owner's repository: trusted, never in a clone.
fn owner_git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS");
    command
}

/// What a local machine mounts read-only, and where: each copied to a box's.
fn copied(machine: &Machine) -> Vec<(PathBuf, &'static str)> {
    let mut folders = vec![
        (machine.instructions_dir(), super::INSTRUCTIONS_MOUNT),
        (
            machine.directory.join("providers"),
            crate::people::connections::MOUNT,
        ),
    ];
    if let Some(dir) = &machine.git_dir {
        folders.push((dir.clone(), crate::git_proxy::MOUNT));
    }
    if let Some(dir) = &machine.claude_dir {
        folders.push((dir.clone(), crate::claude_proxy::MOUNT));
    }
    folders
}

/// Each regular file under `folder`, relative, sorted: sockets and links
/// stay behind.
fn files(folder: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, at: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(at) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                walk(root, &path, found);
            } else if kind.is_file()
                && let Ok(relative) = path.strip_prefix(root)
            {
                found.push(relative.to_path_buf());
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, folder, &mut found);
    found.sort();
    found
}

/// What the copied folders hold now, as one digest: copied again when it changes.
pub fn fingerprint(machine: &Machine) -> String {
    let mut digest = sha2::Sha256::new();
    for (folder, mount) in copied(machine) {
        digest.update(mount.as_bytes());
        for file in files(&folder) {
            digest.update(file.as_os_str().as_encoded_bytes());
            digest.update(std::fs::read(folder.join(&file)).unwrap_or_default());
        }
    }
    format!("{:x}", digest.finalize())
}

/// Copies the folders in, as root's, readable and unwritable by agents,
/// replacing what was there.
pub fn sync(runtime: &Runtime, machine: &Machine) -> Result<()> {
    let stage = machine.directory.join(".copied");
    let _ = std::fs::remove_dir_all(&stage);
    let result = (|| {
        let mut mounts = Vec::new();
        for (folder, mount) in copied(machine) {
            let into = stage.join(mount.trim_start_matches('/'));
            std::fs::create_dir_all(&into)?;
            let mut total = 0;
            for file in files(&folder) {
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
            mounts.push(mount);
        }
        let mut tar = Command::new("tar");
        tar.arg("-c").arg("-C").arg(&stage).arg(".");
        let mut tar = tar
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Packing the machine's files")?;
        let stream = tar.stdout.take().context("No tar stream")?;
        let script = "for d in \"$@\"; do rm -rf \"$d\"; done && tar -x --no-same-owner \
            --no-same-permissions -C / && for d in \"$@\"; do chown -R root:root \"$d\" \
            && chmod -R u=rwX,go=rX \"$d\"; done";
        let mut arguments = vec!["/bin/sh", "-c", script, "sh"];
        arguments.extend(mounts.iter().copied());
        let command = runtime.pipe_command(&machine.container, true, &arguments)?;
        let copied = run(
            command,
            stream.into(),
            Stdio::null(),
            SYNC_TIME,
            "Copying the machine's files",
        );
        let _ = tar.kill();
        let _ = tar.wait();
        copied
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// The clone's branches as `ls-remote` prints them, read in a throwaway run
/// of `image` on the clone's volume, so a stopped machine answers too.
pub fn heads(runtime: &Runtime, machine: &Machine, image: &str) -> Result<String> {
    let clone = machine.clone.display().to_string();
    let output = runtime.run_once(
        image,
        super::provisioner::GIT,
        &[
            "-C",
            &clone,
            "for-each-ref",
            "--format=%(objectname)%09%(refname)",
            "refs/heads/",
        ],
        Vec::new(),
        vec![vendetta_provision::Volume {
            volume: machine.clone_volume.clone(),
            path: clone.clone(),
        }],
        false,
        Duration::from_secs(60),
    )?;
    output.checked("Listing the machine's branches")
}

/// A bundle of the clone's branches in `into`, made inside the running
/// machine; `false` when it has none.
pub fn bundle_out(runtime: &Runtime, machine: &Machine, into: &Path) -> Result<bool> {
    let clone = machine.clone.display().to_string();
    let script = "git -C \"$1\" for-each-ref --count=1 --format=x refs/heads/ | grep -q x || exit 3; \
        f=$(mktemp) && git -C \"$1\" bundle create --quiet \"$f\" --branches && cat \"$f\"; \
        s=$?; rm -f \"$f\"; exit $s";
    let command = runtime.pipe_command(
        &machine.container,
        false,
        &["/bin/sh", "-c", script, "sh", &clone],
    )?;
    let file = File::create(into)?;
    match run(
        command,
        Stdio::null(),
        file.into(),
        BUNDLE_TIME,
        "Bundling the machine's branches",
    ) {
        Ok(()) => Ok(true),
        Err(_) if std::fs::metadata(into).is_ok_and(|meta| meta.len() == 0) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Sends `bundle` in, where the machine fetches `refspec` from it itself.
pub fn bundle_in(runtime: &Runtime, machine: &Machine, bundle: &Path, refspec: &str) -> Result<()> {
    let clone = machine.clone.display().to_string();
    let script = "f=$(mktemp) && cat > \"$f\" && git -C \"$1\" fetch --quiet --no-tags \"$f\" \"$2\"; \
        s=$?; rm -f \"$f\"; exit $s";
    let command = runtime.pipe_command(
        &machine.container,
        false,
        &["/bin/sh", "-c", script, "sh", &clone, refspec],
    )?;
    run(
        command,
        File::open(bundle)?.into(),
        Stdio::null(),
        BUNDLE_TIME,
        "The machine's fetch",
    )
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
    fn copied_folders_leave_sockets_and_links_behind() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        std::fs::create_dir_all(folder.join("shared/skills/a")).unwrap();
        std::fs::write(folder.join("gitconfig"), "x").unwrap();
        std::fs::write(folder.join("shared/skills/a/SKILL.md"), "y").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", folder.join("link")).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(folder.join("git.sock")).unwrap();
        assert_eq!(
            files(folder),
            [
                PathBuf::from("gitconfig"),
                PathBuf::from("shared/skills/a/SKILL.md")
            ]
        );
    }
}
