//! An SSH host's sandbox: one on another host (`[hosts]`), which
//! mounts nothing of this one. What a local sandbox mounts reaches it another
//! way: the image is copied from this host's runtime (`save` into the
//! host's `load`), the clone is a volume there, made inside from a bundle of
//! the owner's repository, and the folders a local sandbox mounts read-only
//! (its instructions and the proxies' gitconfigs and shared files, never a
//! socket) are copied in as root whenever they change. Branches move in and
//! out as bundles over the same pipe. Credentials never cross: the link
//! carries the proxies' sockets.

use super::{Sandbox, provisioner::Runtime};
use anyhow::{Context, Result, bail, ensure};
use sha2::Digest;
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::LastingChild;

/// How long moving a bundle may take.
const BUNDLE_TIME: Duration = Duration::from_secs(600);
/// How long copying the folders in may take: the supervisor waits on it.
const SYNC_TIME: Duration = Duration::from_secs(30);
/// The most one copied folder holds.
const MAX_SYNC: u64 = 16 << 20;

/// Runs `command` with these ends, ending it with all it started
/// past `deadline`; an error carries the last line it said.
fn run(
    mut command: Command,
    stdin: Stdio,
    stdout: Stdio,
    deadline: Duration,
    what: &str,
) -> Result<()> {
    command
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child =
        LastingChild::spawn(&mut command).with_context(|| format!("{what}: starting"))?;
    let mut stderr = child.stderr.take().context("No stderr")?;
    let said = vendetta_instance::spawn(move || {
        let mut text = Vec::new();
        let _ = (&mut stderr).take(64 << 10).read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let Some(status) = child.wait_until(Instant::now() + deadline)? else {
        bail!("{what} timed out");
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
pub(crate) fn same_image(a: &str, b: &str) -> bool {
    let plain = |id: &str| id.trim().trim_start_matches("sha256:").to_owned();
    !a.trim().is_empty() && plain(a) == plain(b)
}

/// What each host calls the image last copied to it: runtimes name one image
/// differently, so a host's sandbox is current when it runs the host's copy.
fn images_file(state: &Path) -> PathBuf {
    state.join("sandboxes/hosts.json")
}

/// The host's id of `tag`, as recorded when it was copied.
pub fn recorded(state: &Path, on_host: &str, tag: &str) -> Option<String> {
    let text = std::fs::read(images_file(state)).ok()?;
    let images: serde_json::Value = serde_json::from_slice(&text).ok()?;
    let entry = &images[on_host];
    (entry["tag"] == tag)
        .then(|| entry["id"].as_str().map(str::to_owned))
        .flatten()
}

fn record(state: &Path, on_host: &str, tag: &str, id: &str) -> Result<()> {
    let file = images_file(state);
    let mut images: serde_json::Value = std::fs::read(&file)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    images[on_host] = serde_json::json!({"tag": tag, "id": id});
    super::projects::directory(state)?;
    vendetta_base::files::write_replacing(
        &file,
        &format!("{}\n", serde_json::to_string_pretty(&images)?),
        0o600,
    )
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
        return record(&state, on_host, tag, &id);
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
    record(&state, on_host, tag, &id)
}

/// The image's user owns its volumes: a host's sandbox runs in its runtime's
/// own user mapping, so what an earlier container wrote in another (Podman's
/// keep-id) is given back to it. Done as root in a throwaway run of `image`
/// before the sandbox's container is made: its entrypoint writes to them as
/// it starts.
pub(crate) fn own_volumes(runtime: &Runtime, sandbox: &Sandbox, image: &str) -> Result<()> {
    let volumes = super::provisioner::spec(sandbox, "", "").volumes;
    let script = "for d in \"$@\"; do [ -z \"$(find \"$d\" ! -user agent -print -quit)\" ] \
        || chown -R agent:agent \"$d\" || exit 1; done";
    let mut arguments = vec!["-c", script, "sh"];
    arguments.extend(volumes.iter().map(|volume| volume.path.as_str()));
    runtime
        .run_once_root(image, &arguments, volumes.clone(), BUNDLE_TIME)?
        .checked("Giving the sandbox's volumes to the image's user")
        .map(|_| ())
}

/// The host's clone, made inside from a bundle of the owner's branches, its
/// origin `origin` (else the owner's repository's path, as a local clone's).
/// Done once: a clone already there is left as it is.
pub(crate) fn make_clone(runtime: &Runtime, sandbox: &Sandbox, origin: Option<&str>) -> Result<()> {
    let clone = sandbox.clone.display().to_string();
    let container = &sandbox.container;
    // The volume's folder is root's when made; the clone is the image user's.
    // A VM's volume is ext4: its empty lost+found would stop `git clone`.
    runtime
        .exec_root(
            container,
            &[
                "/bin/sh",
                "-c",
                "rmdir \"$1/lost+found\" 2>/dev/null; chown agent:agent \"$1\"",
                "sh",
                &clone,
            ],
        )?
        .checked("Giving the clone's volume to the image's user")?;
    let made = runtime
        .exec(container, None, &["test", "-e", &format!("{clone}/.git")])?
        .success();
    if made {
        return Ok(());
    }
    let bundle = sandbox.directory.join(".clone.bundle");
    let mut create = owner_git(&sandbox.repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(&bundle)
        .args(["HEAD", "--branches"]);
    let result = (|| {
        super::container::run(create, "Bundling your repository")?;
        let origin = origin
            .map(str::to_owned)
            .unwrap_or_else(|| sandbox.repo.display().to_string());
        // Made aside and moved in whole, its origin already set: the sandbox's
        // worker never sees the clone naming the bundle, which would file it
        // as a local project.
        let script = "f=$(mktemp) && cat > \"$f\" && t=\"$1/.vendetta-clone\" && rm -rf \"$t\" \
            && git clone --quiet --no-tags --no-checkout \"$f\" \"$t\" \
            && git -C \"$t\" remote set-url origin \"$2\" && mv \"$t/.git\" \"$1/.git\" && rmdir \"$t\" \
            && git -C \"$1\" reset --quiet --hard; s=$?; rm -f \"$f\"; exit $s";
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
            "Cloning inside the sandbox",
        )
    })();
    let _ = std::fs::remove_file(&bundle);
    result
}

/// Git in the owner's repository: trusted, never in a clone.
fn owner_git(repo: &Path) -> Command {
    let mut command = vendetta_instance::command("git");
    command
        .arg("-C")
        .arg(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS");
    command
}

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

/// Copies the folders in, as root's, readable and unwritable by agents,
/// replacing what was there.
pub fn sync(runtime: &Runtime, sandbox: &Sandbox) -> Result<()> {
    let stage = sandbox.directory.join(".copied");
    let _ = std::fs::remove_dir_all(&stage);
    let result = (|| {
        let mut mounts = Vec::new();
        for (folder, mount, skip) in copied(sandbox) {
            let into = stage.join(mount.trim_start_matches('/'));
            std::fs::create_dir_all(&into)?;
            let mut total = 0;
            for file in files(&folder, skip) {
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
        // Only the copied folders: the folders above them, `/` itself, stay as they are.
        let mut tar = vendetta_instance::command("tar");
        tar.arg("-c").arg("-C").arg(&stage).arg("--");
        tar.args(mounts.iter().map(|mount| mount.trim_start_matches('/')));
        tar.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // As what it feeds: cut alone, that would unpack half of it.
            .process_group(0);
        let mut tar = LastingChild::spawn(&mut tar).context("Packing the sandbox's files")?;
        let stream = tar.stdout.take().context("No tar stream")?;
        let script = "for d in \"$@\"; do rm -rf \"$d\"; done && tar -x --no-same-owner \
            --no-same-permissions -C / && for d in \"$@\"; do chown -R root:root \"$d\" \
            && chmod -R u=rwX,go=rX \"$d\"; done";
        let mut arguments = vec!["/bin/sh", "-c", script, "sh"];
        arguments.extend(mounts.iter().copied());
        let command = runtime.pipe_command(&sandbox.container, true, &arguments)?;
        run(
            command,
            stream.into(),
            Stdio::null(),
            SYNC_TIME,
            "Copying the sandbox's files",
        )
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// The clone's branches as `ls-remote` prints them, read in a throwaway run
/// of `image` on the clone's volume, so a stopped sandbox answers too.
pub fn heads(runtime: &Runtime, sandbox: &Sandbox, image: &str) -> Result<String> {
    let clone = sandbox.clone.display().to_string();
    let output = runtime.run_once(super::provisioner::RunOnce {
        user: None,
        image,
        entrypoint: super::provisioner::GIT,
        args: &[
            "-C",
            &clone,
            "for-each-ref",
            "--format=%(objectname)%09%(refname)",
            "refs/heads/",
        ],
        binds: Vec::new(),
        volumes: vec![vendetta_provision::Volume {
            volume: sandbox.clone_volume.clone(),
            path: clone.clone(),
        }],
        network: false,
        deadline: Duration::from_secs(60),
    })?;
    output.checked("Listing the sandbox's branches")
}

/// A bundle of the clone's branches in `into`, made inside the running
/// sandbox; `false` when it has none.
pub(crate) fn bundle_out(runtime: &Runtime, sandbox: &Sandbox, into: &Path) -> Result<bool> {
    let clone = sandbox.clone.display().to_string();
    let script = "git -C \"$1\" for-each-ref --count=1 --format=x refs/heads/ | grep -q x || exit 3; \
        f=$(mktemp) && git -C \"$1\" bundle create --quiet \"$f\" --branches && cat \"$f\"; \
        s=$?; rm -f \"$f\"; exit $s";
    let command = runtime.pipe_command(
        &sandbox.container,
        false,
        &["/bin/sh", "-c", script, "sh", &clone],
    )?;
    let file = File::create(into)?;
    match run(
        command,
        Stdio::null(),
        file.into(),
        BUNDLE_TIME,
        "Bundling the sandbox's branches",
    ) {
        Ok(()) => Ok(true),
        Err(_) if std::fs::metadata(into).is_ok_and(|meta| meta.len() == 0) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Sends `bundle` in, where the sandbox fetches `refspec` from it itself.
pub(crate) fn bundle_in(
    runtime: &Runtime,
    sandbox: &Sandbox,
    bundle: &Path,
    refspec: &str,
) -> Result<()> {
    let clone = sandbox.clone.display().to_string();
    let script = "f=$(mktemp) && cat > \"$f\" && git -C \"$1\" fetch --quiet --no-tags \"$f\" \"$2\"; \
        s=$?; rm -f \"$f\"; exit $s";
    let command = runtime.pipe_command(
        &sandbox.container,
        false,
        &["/bin/sh", "-c", script, "sh", &clone, refspec],
    )?;
    run(
        command,
        File::open(bundle)?.into(),
        Stdio::null(),
        BUNDLE_TIME,
        "The sandbox's fetch",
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
