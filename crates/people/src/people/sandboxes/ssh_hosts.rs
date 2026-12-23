//! An SSH host's sandbox: one on another host (`[hosts]`), which
//! mounts nothing of this one. What a local sandbox mounts reaches it another
//! way: the image is copied from this host's runtime (`save` into the
//! host's `load`), the clone is a volume there (`clone`), and the folders a
//! local sandbox mounts read-only (its instructions and the proxies'
//! gitconfigs and shared files, never a socket) are copied in as root whenever
//! they change (`copies`). Credentials never cross: the link carries the
//! proxies' sockets.

use super::{Sandbox, provisioner::Runtime};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::LastingChild;

/// How long moving a bundle may take.
pub(super) const BUNDLE_TIME: Duration = Duration::from_secs(600);

/// How a command ended: its exit code (-1 for a signal) and what it said last.
pub(super) struct Ended {
    pub code: i32,
    said: String,
}

impl Ended {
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

/// Runs `command` with these ends, ending it with all it started past
/// `deadline`.
pub(super) fn run(
    mut command: Command,
    stdin: Stdio,
    stdout: Stdio,
    deadline: Duration,
    what: &str,
) -> Result<Ended> {
    command
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child =
        LastingChild::spawn(&mut command).with_context(|| format!("{what}: starting"))?;
    let mut stderr = child.stderr.take().context("No stderr")?;
    let said = vendetta_instance::spawn(move || {
        String::from_utf8_lossy(&vendetta_provision::tail(&mut stderr, 64 << 10)).into_owned()
    });
    let Some(status) = child.wait_until(Instant::now() + deadline)? else {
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
/// One that hangs may never end: it is read before the script takes a lock,
/// for `$2` seconds, as the host waits no longer.
pub(super) const TAKE: &str = r#"n=$1; t=$2; shift 2
f=$(mktemp) || exit 1
trap "rm -f $f" EXIT
timeout "$t" head -c "$n" > "$f" || exit 1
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
    let time = sent.deadline.as_secs().to_string();
    let script = format!("{TAKE}{}", sent.script);
    let mut command = vec!["/bin/sh", "-c", &script, "sh", &length, &time];
    command.extend(sent.args);
    let command = runtime.pipe_command(&sandbox.container, sent.root, &command)?;
    checked(command, input.into(), sent.deadline, sent.what)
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
    let script = "for d in \"$@\"; do other=$(find \"$d\" ! -user agent -print -quit) || exit 1; \
        [ -z \"$other\" ] || chown -R agent:agent \"$d\" || exit 1; done";
    let mut arguments = vec!["-c", script, "sh"];
    arguments.extend(volumes.iter().map(|volume| volume.path.as_str()));
    runtime
        .run_once_root(image, &arguments, volumes.clone(), BUNDLE_TIME)?
        .checked("Giving the sandbox's volumes to the image's user")
        .map(|_| ())
}

/// Copies in what a local sandbox mounts read-only, every folder of it, as a
/// container just made has none (`copies.rs`).
pub fn sync(runtime: &Runtime, sandbox: &Sandbox) -> Result<()> {
    super::copies::sync(runtime, sandbox, &BTreeMap::new()).map(drop)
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
}
