//! Sandbox image resolution, tagging, pulling, refreshing, and version checks.

use super::super::{
    Sandbox, Settings,
    provisioner::{Container, Runtime, Status},
};
use super::{
    Sandboxes,
    build::{DOCKERFILE, ENTRYPOINT, build, record, verify},
    lifecycle::made_again,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(clap::Subcommand)]
pub enum ImageCommand {
    /// Pull CI's image of this install's commit, or with --local build it here
    /// with this install's vendetta and the programs the image runs beside it.
    Build {
        /// Build here instead of pulling: for an install of an unpushed commit
        /// or uncommitted changes, or a change to the image itself.
        #[arg(long)]
        local: bool,
        /// The Claude Code version to pin (a local build).
        #[arg(long, requires = "local")]
        claude: Option<String>,
    },
    /// Get the image again when this install's differs from the last one,
    /// and move stopped sandboxes onto it; running ones are named, never stopped.
    Refresh,
    /// Prints this build's image sources hash, if it has one: a worker whose
    /// binary an install replaced asks the installed one.
    #[command(hide = true)]
    Sources,
}

/// What `image build` made or pulled last: the tag new and recreated sandboxes run.
#[derive(Clone, Serialize, Deserialize)]
pub struct Built {
    pub tag: String,
    pub id: String,
    /// A pulled image's commit and sources hash; none for a local build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<String>,
    /// Built here from binaries compiled from the install's checkout, as CI
    /// builds them: current, as a pulled one is, while its sources are the install's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compiled: bool,
    /// The user it was made with, which the runtime may say another of later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<vendetta_provision::ImageUser>,
}

/// The commit this install was built from and the hash of its image's sources
/// (`integrations/sandbox/sources.sh`): `install.sh` sets them from a clean
/// checkout. None for any other build.
pub const REVISION: Option<&str> = option_env!("VENDETTA_REVISION");
pub(crate) const SOURCES: Option<&str> = option_env!("VENDETTA_IMAGE_SOURCES");

/// Where this worker's sandboxes' image is recorded: the admin's own in
/// `sandboxes/image.json`; a person's, the admin's `people/image.json`.
pub(crate) fn built_file(state: &Path) -> PathBuf {
    match vendetta_base::settings::person::current() {
        Some(person) => person
            .root
            .parent()
            .map_or_else(|| state.join("people"), Path::to_path_buf)
            .join("image.json"),
        None => state.join("sandboxes/image.json"),
    }
}

/// Where the image of `runtime`'s sandboxes is recorded: a VM runtime's,
/// the `guest` target, in `sandboxes/image-guest.json`; a container
/// runtime's as [`built_file`].
pub(crate) fn built_file_for(state: &Path, runtime: &str) -> PathBuf {
    if super::super::is_vm(runtime) && !vendetta_base::settings::person::is_person() {
        return state.join("sandboxes").join(GUEST_BUILT);
    }
    built_file(state)
}

/// A VM runtime's image record, beside the container one.
pub(in crate::people::sandboxes) const GUEST_BUILT: &str = "image-guest.json";

/// What a host VM's image adds to `[sandboxes] image` and `registry`: the
/// `host` target, `vendetta-sandbox-host`.
pub(crate) const HOST_SUFFIX: &str = "-host";

/// The image hosts of `kind` boot, got as the sandbox image is: built by
/// that kind's provisioner through the host contract, pulled and kept
/// through its sandbox calls, recorded in `hosts/image.json`: its tag.
pub(crate) fn host_image(config: &vendetta_base::config::Config, kind: &str) -> Result<String> {
    ensure!(
        !vendetta_base::settings::person::is_person(),
        "image_unavailable: only the admin makes hosts"
    );
    let state = vendetta_protocol_rt::state_directory();
    let mut settings = config.sandboxes.clone();
    settings.image = format!("{}{HOST_SUFFIX}", settings.image);
    if !settings.registry.is_empty() {
        settings.registry = format!("{}{HOST_SUFFIX}", settings.registry);
    }
    settings.projects.clear();
    let context = Sandboxes {
        runtime: Runtime {
            host_image: true,
            ..Runtime::named(&settings, kind)?
        },
        instance: super::super::instance(&state),
        built: crate::hosts::made::directory(&state)?.join("image.json"),
        settings,
        state,
    };
    if !image_current(&context)? {
        obtain(&context, None)?;
    }
    Ok(context.image()?.tag)
}

/// What a VM image's name and registry add to `[sandboxes] image` and
/// `registry`: CI publishes the `guest` target as `vendetta-sandbox-guest`.
pub(crate) const GUEST_SUFFIX: &str = "-guest";

/// The container runtime of this host's own sandboxes' images: `[sandboxes]
/// runtime` unless that is a VM's, then `[vms] images`.
pub(crate) fn container_runtime(settings: &Settings) -> String {
    if super::super::is_vm(&settings.runtime) || settings.runtime == super::super::NO_RUNTIME {
        settings.vms.images.clone()
    } else {
        settings.runtime.clone()
    }
}

/// Which of the Dockerfile's targets a build makes: a host VM's `host`, a
/// VM sandbox's `guest`, else the container sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Sandbox,
    Guest,
    Host,
}

impl Target {
    /// The binaries its context holds beside `vendetta`, from the install's bin folder.
    pub(super) fn binaries(self) -> &'static [&'static str] {
        const SANDBOX: &[&str] = &[
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
        ];
        const GUEST: &[&str] = &[
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
            "vendetta-guest",
        ];
        const HOST: &[&str] = &[
            "vendetta-terminal-tmux",
            "vendetta-diff",
            "vendetta-apps",
            "vendetta-harness-claude",
            "vendetta-harness-omp",
            "vendetta-harness-codex",
            "vendetta-harness-agy",
            "vendetta-guest",
            "vendetta-provision-podman",
        ];
        match self {
            Self::Sandbox => SANDBOX,
            Self::Guest => GUEST,
            Self::Host => HOST,
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

impl Sandboxes {
    /// The target this context's image is.
    pub(super) fn target(&self) -> Target {
        if self.runtime.host_image {
            Target::Host
        } else if super::super::is_vm(&self.runtime.driver.name) {
            Target::Guest
        } else {
            Target::Sandbox
        }
    }
}

/// The build context's files for `target`: a VM's adds the guest agent, a
/// host's also its Podman provisioner.
pub(super) fn context_files(target: Target) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let executable = installed_exe()?;
    context_files_of(&executable, target)
}

/// [`context_files`] of the install whose `vendetta` is `executable`.
pub(super) fn context_files_of(
    executable: &Path,
    target: Target,
) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let bin = executable.parent().context("No install directory")?;
    let mut files = vec![
        ("Dockerfile", DOCKERFILE.as_bytes().to_vec()),
        (
            "integrations/sandbox/entrypoint.sh",
            ENTRYPOINT.as_bytes().to_vec(),
        ),
        ("vendetta", std::fs::read(executable)?),
    ];
    for name in target.binaries() {
        files.push((
            name,
            std::fs::read(bin.join(name)).with_context(|| {
                format!(
                    "{name} is not installed beside vendetta: install Vendetta again (install.sh)"
                )
            })?,
        ));
    }
    Ok(files)
}

pub(super) fn context_hash(files: &[(&str, Vec<u8>)]) -> String {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    for (name, bytes) in files {
        hash.update(name.as_bytes());
        hash.update(bytes);
    }
    let digest = hash.finalize();
    digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The tag this install's image has, without a pinned Claude.
pub(in crate::people::sandboxes) fn tag_prefix(context: &Sandboxes, hash: &str) -> String {
    format!(
        "{}:{}-{hash}",
        context.image_name(),
        env!("CARGO_PKG_VERSION")
    )
}

/// This install's `vendetta`: once an install replaced the running binary, the
/// one at its path, whose link names the old inode with " (deleted)".
pub(crate) fn installed_exe() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    Ok(
        match executable
            .to_str()
            .and_then(|path| path.strip_suffix(" (deleted)"))
        {
            Some(path) => PathBuf::from(path),
            None => executable,
        },
    )
}

#[cfg(feature = "test-hooks")]
vendetta_instance::instance_local! {
    /// A test's install, which has no build context: its images' hash.
    static INSTALL_HASH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
}

/// Judges this instance's images by `hash`, as its install's build context's:
/// for a test, whose binary is no install.
#[cfg(feature = "test-hooks")]
pub fn install_as(hash: &str) {
    *INSTALL_HASH.lock().unwrap() = Some(hash.to_owned());
}

/// The hash of this install's build context for `target`, read again only
/// when its binaries change: a worker asks on every listing.
pub(super) fn install_hash(target: Target) -> Result<String> {
    #[cfg(feature = "test-hooks")]
    if let Some(hash) = INSTALL_HASH.lock().unwrap().clone() {
        return Ok(hash);
    }
    /// Each binary's size and modification time, and the hash they made.
    type Cached = Option<(Vec<(u64, i64, i64)>, String)>;
    vendetta_instance::instance_local! {
        static CACHE: std::sync::Mutex<[Cached; 3]> = std::sync::Mutex::new([None, None, None]);
    }
    let executable = installed_exe()?;
    let bin = executable.parent().context("No install directory")?;
    let key = std::iter::once(executable.clone())
        .chain(target.binaries().iter().map(|name| bin.join(name)))
        .map(|path| binary_key(&path))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, hash)) = cache[target.index()].as_ref()
        && *cached == key
    {
        return Ok(hash.clone());
    }
    let hash = context_hash(&context_files(target)?);
    cache[target.index()] = Some((key, hash.clone()));
    Ok(hash)
}

/// Whether the image last built is this install's, as `image build` would
/// make it now, whether or not the runtime still has it.
pub(crate) fn built_is_current(context: &Sandboxes, built: &Built) -> Result<bool> {
    let sources = installed_sources()?;
    built_matches(
        context,
        built,
        &install_hash(context.target())?,
        sources.as_deref(),
    )
}

/// The image sources hash of this install's `vendetta`: this build's own
/// until an install replaces it, then the installed one's, asked once per
/// install. A worker outlives installs; what it judges current is the
/// install, as `image refresh` and `people update` get it.
pub(crate) fn installed_sources() -> Result<Option<String>> {
    sources_of(&std::env::current_exe()?, &installed_exe()?)
}

/// [`installed_sources`] for a process running `running` whose install's
/// `vendetta` is `installed`.
pub(super) fn sources_of(running: &Path, installed: &Path) -> Result<Option<String>> {
    if running == installed {
        return Ok(SOURCES.map(str::to_owned));
    }
    let key = binary_key(installed)?;
    type Cached = Option<(PathBuf, (u64, i64, i64), Option<String>)>;
    vendetta_instance::instance_local! {
        static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
    }
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((path, cached, sources)) = cache.as_ref()
        && path == installed
        && *cached == key
    {
        return Ok(sources.clone());
    }
    let mut asked = vendetta_instance::command(installed);
    asked.args(["sandbox", "image", "sources"]);
    let ran = vendetta_provision::bounded(asked, std::time::Duration::from_secs(5))?;
    // An install that cannot say has none: no pulled image is its.
    let sources = ran
        .success()
        .then(|| ran.stdout.trim().to_owned())
        .filter(|sources| !sources.is_empty());
    *cache = Some((installed.to_owned(), key, sources.clone()));
    Ok(sources)
}

/// A binary's size and modification time: it changes with each install.
pub(crate) fn binary_key(path: &Path) -> std::io::Result<(u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| (m.len(), m.mtime(), m.mtime_nsec()))
}

/// A pulled image is current when its sources are this install's and this
/// install still pulls; a local one when its context's hash is this install's.
pub(in crate::people::sandboxes) fn built_matches(
    context: &Sandboxes,
    built: &Built,
    hash: &str,
    sources: Option<&str>,
) -> Result<bool> {
    if let Some(pulled) = &built.sources {
        let ours = Some(pulled.as_str()) == sources;
        if built.compiled {
            // Built for the proxy's mode then: the tag's last part says which.
            let token = context.settings.claude_proxy == super::super::ProxyMode::Token;
            return Ok(ours && built.tag.ends_with("-token") == token);
        }
        return Ok(ours && pulls(context, None));
    }
    let expected = tag_prefix(context, hash);
    // The proxy's mode is the tag's last part: an image of the other mode is stale.
    let token = context.settings.claude_proxy == super::super::ProxyMode::Token;
    let rest = built.tag.strip_prefix(&expected);
    let ours = rest.is_some_and(|rest| {
        let rest = rest
            .strip_suffix("-token")
            .filter(|_| token)
            .or((!token).then_some(rest));
        rest.is_some_and(|rest| {
            !rest.ends_with("-token") && (rest.is_empty() || rest.starts_with("-claude"))
        })
    });
    Ok(ours)
}

/// Whether the image last built is this install's and still there. A
/// person's sandboxes run whatever the admin built last, while it is there:
/// only the admin builds, and `people update` builds again.
pub fn image_current(context: &Sandboxes) -> Result<bool> {
    let Some(built) = context.built()? else {
        return Ok(false);
    };
    let ours = vendetta_base::settings::person::is_person() || built_is_current(context, &built)?;
    Ok(ours && context.runtime.image_id(&built.tag)?.is_some())
}

/// The Claude version a tag pins (`…-claudeVERSION[-token]`), if any.
pub(in crate::people::sandboxes) fn pinned_claude(tag: &str) -> Option<&str> {
    let (_, rest) = tag.rsplit_once(':')?;
    let (_, pinned) = rest.split_once("-claude")?;
    let pinned = pinned.strip_suffix("-token").unwrap_or(pinned);
    (!pinned.is_empty()).then_some(pinned)
}

/// After an install: the image built again when it is not this install's
/// (keeping a pinned Claude), then every stopped sandbox on another image
/// recreated onto it (one whose process is gone counts as stopped). A
/// running one is named and left alone: its agents may be working, and only
/// its owner recreates it. A person's worker moves theirs once those are done:
/// one it will not move fails the refresh, so the admin's `people update` says so.
pub(in crate::people::sandboxes) fn refresh(
    config: &Option<PathBuf>,
    context: &Sandboxes,
) -> Result<()> {
    if context.settings.projects.is_empty() {
        println!("No sandboxes");
        return Ok(());
    }
    let images = current_images(context)?;
    let mut failed = Vec::new();
    let mut old = Vec::new();
    for name in context.settings.projects.keys() {
        let runs = context.starting_over(config, |context| {
            move_stopped(context, &images, name, |_| false)
        });
        match runs {
            Ok(None) => {}
            Ok(Some(_)) => {
                println!(
                    "{name} runs on an old image: recreate it once its agents are done \
                     (vendetta sandbox recreate {name} --stop)"
                );
                old.push(name.clone());
            }
            Err(error) => {
                eprintln!("{name}: {error:#}");
                failed.push(name.clone());
            }
        }
    }
    let person = vendetta_base::settings::person::is_person();
    if person && !old.is_empty() {
        // A person's worker moves its running sandboxes itself once their
        // agents are done (`updates`): waited for, bounded.
        let within = vendetta_protocol::deadline("PERSON_IMAGE_WAIT", PERSON_IMAGE_WAIT);
        println!(
            "Waiting up to {} min for this worker to move {} onto the new image as their agents finish",
            within.as_secs().div_ceil(60),
            old.join(", ")
        );
        old = wait_moved(
            old,
            within,
            vendetta_protocol::timer("PERSON_IMAGE_POLL", PERSON_IMAGE_POLL),
            |names| {
                names
                    .iter()
                    .filter(|name| !runs_current(context, &images, name))
                    .cloned()
                    .collect()
            },
        );
    }
    super::super::updates::prune(context);
    let old = if person { old } else { Vec::new() };
    refreshed(&failed, &old, super::super::updates::moves_later)
}

/// `name`'s sandbox and its container, when that runs another image than the
/// one built last. None for a project that is gone, one attached, whose host's
/// Vendetta keeps it on its own image, one with no container, and one to `skip`.
pub(crate) fn outdated(
    context: &Sandboxes,
    images: &std::collections::BTreeMap<String, (Sandboxes, Built)>,
    name: &str,
    skip: impl Fn(&Sandbox) -> bool,
) -> Result<Option<(Sandbox, Container)>> {
    if !context.settings.projects.contains_key(name) {
        return Ok(None);
    }
    let sandbox = context.sandbox(name)?;
    if sandbox.attached {
        return Ok(None);
    }
    let Some(container) = context.owned(&sandbox)? else {
        return Ok(None);
    };
    let Some((family, built)) = images.get(&image_runtime(&context.settings, &sandbox)) else {
        return Ok(None);
    };
    if skip(&sandbox) {
        return Ok(None);
    }
    // Another may have been built since, which is the one it would get.
    let newer = family.built()?;
    let current = context.runs_built(&sandbox, &container, newer.as_ref().unwrap_or(built))?;
    Ok((!current).then_some((sandbox, container)))
}

/// Makes `name`'s sandbox again when it is [`outdated`] and stopped. One that
/// is outdated and runs is given back.
pub(crate) fn move_stopped(
    context: &Sandboxes,
    images: &std::collections::BTreeMap<String, (Sandboxes, Built)>,
    name: &str,
    skip: impl Fn(&Sandbox) -> bool,
) -> Result<Option<Sandbox>> {
    loop {
        let Some((sandbox, container)) = outdated(context, images, name, &skip)? else {
            return Ok(None);
        };
        if container.status != Status::Stopped {
            return Ok(Some(sandbox));
        }
        if made_again(context, &sandbox, false)? {
            return Ok(None);
        }
        // Another command held it, and started it or made it again itself.
    }
}

/// How long a person's refresh waits for their worker to move its running
/// sandboxes onto the new image, and how often it looks.
const PERSON_IMAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);
const PERSON_IMAGE_POLL: std::time::Duration = std::time::Duration::from_secs(5);

/// `old` once `still_old` names none of them, or as it last named them after `within`.
pub(super) fn wait_moved(
    mut old: Vec<String>,
    within: std::time::Duration,
    every: std::time::Duration,
    mut still_old: impl FnMut(&[String]) -> Vec<String>,
) -> Vec<String> {
    let deadline = std::time::Instant::now() + within;
    loop {
        old = still_old(&old);
        if old.is_empty() || std::time::Instant::now() >= deadline {
            return old;
        }
        std::thread::sleep(
            every.min(deadline.saturating_duration_since(std::time::Instant::now())),
        );
    }
}

/// Whether `name`'s container runs this install's image now; one gone or
/// unreadable is not on an old one.
fn runs_current(
    context: &Sandboxes,
    images: &std::collections::BTreeMap<String, (Sandboxes, Built)>,
    name: &str,
) -> bool {
    let Ok(sandbox) = context.sandbox(name) else {
        return true;
    };
    let Some((_, built)) = images.get(&image_runtime(&context.settings, &sandbox)) else {
        return true;
    };
    match context.owned(&sandbox) {
        Ok(Some(container)) => context
            .runs_built(&sandbox, &container, built)
            .unwrap_or(true),
        Ok(None) | Err(_) => true,
    }
}

/// How a refresh ends: failing for any sandbox not recreated, and for any of
/// a person's still on an `old` image that their worker does not move later.
pub(super) fn refreshed(
    failed: &[String],
    old: &[String],
    moves_later: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(failed.is_empty(), "Not recreated: {}", failed.join(", "));
    if old.is_empty() {
        return Ok(());
    }
    let old = old.join(", ");
    moves_later().with_context(|| {
        format!("Left on an old image: {old} (vendetta sandbox recreate NAME --stop)")
    })?;
    println!(
        "Still on an old image, their agents busy: {old}. This worker moves them once those are done"
    );
    Ok(())
}

/// The runtime whose image `sandbox` runs: its own here, or this host's
/// container runtime for an SSH host's, which gets a copy.
pub(crate) fn image_runtime(settings: &Settings, sandbox: &Sandbox) -> String {
    if sandbox.remote() {
        container_runtime(settings)
    } else {
        sandbox.runtime.clone()
    }
}

/// Each image the sandbox projects run, by the runtime that holds it, got
/// again when it is not this install's (keeping a pinned Claude): a VM
/// runtime's `guest` image beside the container one. A person's sandboxes
/// run the admin's image, which only the admin gets.
pub(crate) fn current_images(
    context: &Sandboxes,
) -> Result<std::collections::BTreeMap<String, (Sandboxes, Built)>> {
    let mut images = std::collections::BTreeMap::new();
    for name in context.settings.projects.keys() {
        let sandbox = context.sandbox(name)?;
        if sandbox.attached {
            continue;
        }
        let runtime = image_runtime(&context.settings, &sandbox);
        if images.contains_key(&runtime) {
            continue;
        }
        let family = context.for_runtime(&runtime)?;
        if !vendetta_base::settings::person::is_person() && !image_current(&family)? {
            let pinned = family
                .built()?
                .and_then(|built| pinned_claude(&built.tag).map(str::to_owned));
            obtain(&family, pinned.as_deref())?;
        }
        let built = family.image()?;
        images.insert(runtime, (family, built));
    }
    Ok(images)
}

/// Whether this install's image comes from CI's registry: CI builds it for
/// socket mode, the image's user 1000, and the default Claude.
fn pulls(context: &Sandboxes, claude: Option<&str>) -> bool {
    !context.registry().is_empty()
        && claude.is_none()
        && context.settings.claude_proxy == super::super::ProxyMode::Socket
        && context
            .runtime
            .image_user()
            .is_ok_and(|user| (user.uid, user.gid) == (1000, 1000))
}

/// This install's image: pulled from CI's registry when it is this install's
/// commit, else built here (token mode, a pinned Claude, a Docker user other
/// than 1000, or no registry).
pub(crate) fn obtain(context: &Sandboxes, claude: Option<&str>) -> Result<()> {
    if pulls(context, claude) {
        pull(context)
    } else {
        build(context, claude)
    }
}

/// People's image: CI's when it is this install's, else built here. An install
/// CI never published, such as one built from a private tree, has none to pull,
/// and `people update` would otherwise stop there.
pub(crate) fn obtain_for_people(context: &Sandboxes) -> Result<()> {
    if image_current(context)? {
        println!("People's sandbox image is this install's");
        return Ok(());
    }
    if !pulls(context, None) {
        return build(context, None);
    }
    pull(context).or_else(|error| {
        println!("{error:#}\nBuilding it here instead.");
        build(context, None)
    })
}

/// CI's image built from `sources`, in its `registry`: each has a tag of its own.
pub(crate) fn published(registry: &str, sources: &str) -> String {
    format!("{registry}:{sources}")
}

/// Why this install's image was not pulled: its commit is `installed`.
pub(super) fn not_pulled(installed: &str, local: &str) -> String {
    format!(
        "No image of this install's commit {installed} could be pulled: {not_published} (it does \
         after each push to main), or the commit is unpushed, its build failed, or it is over 14 \
         days old and no release. Run vendetta sandbox image refresh once CI is done, or build it \
         here with {local}",
        not_published = super::super::updates::NOT_PUBLISHED,
    )
}

/// Pulls the image CI published of `sources`, whatever it has published
/// since: its reference, and the commit it was built from.
pub(super) fn pull_published(
    context: &Sandboxes,
    revision: &str,
    sources: &str,
    local: &str,
) -> Result<(String, String)> {
    let published = published(&context.registry(), sources);
    let status = context.runtime.pull_command(&published)?.status()?;
    ensure!(status.success(), "{}", not_pulled(&short(revision), local));
    let found = context
        .runtime
        .image_label(&published, "org.opencontainers.image.revision")?;
    Ok((published, found))
}

fn short(hash: &str) -> String {
    hash.chars().take(12).collect()
}

/// Pulls CI's image of this install's sources: its commit's, or that of one
/// that changed none of them.
fn pull(context: &Sandboxes) -> Result<()> {
    if vendetta_base::settings::person::is_person() {
        bail!("image_unavailable: the admin gets people's sandbox image: vendetta people update");
    }
    let local = "vendetta sandbox image build --local";
    let (Some(revision), Some(sources)) = (REVISION, SOURCES) else {
        bail!(
            "This install was not built from a commit (uncommitted changes, or not by install.sh), \
             so CI has no image of it: build it here with {local}"
        );
    };
    let (published, found) = pull_published(context, revision, sources, local)?;
    let tag = format!("{}:{}", context.image_name(), short(sources));
    context.runtime.image_tag(&published, &tag)?;
    verify(context, &tag, None)?;
    record(
        context,
        &tag,
        Some((found.clone(), sources.to_owned())),
        false,
    )?;
    println!("Pulled {published} (commit {}) as {tag}", short(&found));
    Ok(())
}
