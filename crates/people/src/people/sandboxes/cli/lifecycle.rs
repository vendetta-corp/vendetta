//! Sandbox container creation, startup, recreation, removal, git branch
//! fetch/update sync, and status reporting.

use super::super::{
    Sandbox,
    clone::{self, owner_git as git},
    container::{plural, run as checked},
    provisioner::{Container, Status},
};
use super::{
    Sandboxes,
    build::private_directory,
    image::built_is_current,
    left::{Left, holds, left, unfetched},
    running,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command as Process,
    time::{Duration, Instant},
};
use vendetta_base::project_identity as identity;

/// Holds `sandbox` for one command that makes, changes, or removes it, others
/// waiting: two at once would each find the other's half and make it again.
pub(super) struct Held {
    path: PathBuf,
    _lock: File,
}

/// How long a command waits for another on the same sandbox: a start's time,
/// as a worker starting one for a launch waits too.
const HELD_FOR: Duration = Duration::from_secs(30);

impl Held {
    pub(super) fn take(state: &Path, sandbox: &str) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let folder = super::super::projects::directory(state)?;
        let name = format!(".{sandbox}.lock");
        let path = folder.join(&name);
        let end = Instant::now() + HELD_FOR;
        loop {
            // One a removal deleted while this waited is nobody's any more.
            if let Some(lock) = vendetta_protocol_rt::lock_state_file(&folder, &name)?
                && std::fs::metadata(&path)
                    .is_ok_and(|now| lock.metadata().is_ok_and(|held| held.ino() == now.ino()))
            {
                return Ok(Self { path, _lock: lock });
            }
            ensure!(
                Instant::now() < end,
                "Another command is still making or changing {sandbox}: try again once it has ended"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The sandbox is gone, and its lock with it.
    pub(super) fn forget(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The sandbox's clone of the owner's repository, its origin set: made aside
/// and moved in whole, so a clone cut off is never taken for one.
pub(super) fn clone(sandbox: &Sandbox) -> Result<()> {
    set_aside(&sandbox.repo)?;
    let aside = sandbox.directory.join(".clone.part");
    if aside.exists() {
        vendetta_library::store::remove_tree(&aside)?;
    }
    // --no-hardlinks: the container is the owner's uid and must not share
    // object files with the owner's repository.
    let mut clone = Process::new("git");
    clone
        .args(["clone", "--quiet", "--no-hardlinks", "--no-tags", "--"])
        .arg(&sandbox.repo)
        .arg(&aside)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    checked(clone, "Cloning the project")?;
    set_origin(sandbox, &aside)?;
    std::fs::rename(&aside, &sandbox.clone)
        .with_context(|| format!("Moving the clone to {}", sandbox.clone.display()))
}

/// Whether the clone of `sandbox`, whose container is `container`, was ever
/// finished: a create cut off after the container leaves none, and the same
/// `project add` again makes it. One that cannot be read is an error.
pub(crate) fn finished(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: &Container,
) -> Result<bool> {
    if sandbox.mounts() {
        return Ok(sandbox.clone.join(".git").try_exists()?);
    }
    holds(context, sandbox, Some(container), false)
        .and_then(|(clone, _)| Ok(clone?.is_some()))
        .with_context(|| format!("Whether {}'s clone was made is not known", sandbox.name))
}

/// What a sandbox that mounts nothing needs once it runs: its clone, made
/// inside the first time, and the folders a local one mounts, copied in.
pub(in crate::people::sandboxes) fn finish_box(
    context: &Sandboxes,
    sandbox: &Sandbox,
) -> Result<()> {
    let runtime = context.on(sandbox)?;
    if !clone::made(&runtime, sandbox)? {
        set_aside(&sandbox.repo)?;
        clone::make(&runtime, sandbox, origin_url(sandbox).as_deref())?;
    }
    super::super::ssh_hosts::sync(&runtime, sandbox)
}

/// Whether `volume` is there; one this Vendetta did not make for `sandbox`
/// is an error.
pub(super) fn owns_volume(context: &Sandboxes, sandbox: &Sandbox, volume: &str) -> Result<bool> {
    let Some((instance, owner)) = context.on(sandbox)?.volume_owner(volume)? else {
        return Ok(false);
    };
    ensure!(
        instance == context.instance && owner == sandbox.name,
        "The volume {volume} was not made by this Vendetta for sandbox {}; leaving everything alone",
        sandbox.name
    );
    Ok(true)
}

/// Each of its volumes there and its own, made when missing.
pub(super) fn volumes_ready(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    for volume in sandbox.volumes() {
        if !owns_volume(context, sandbox, volume)? {
            context
                .on(sandbox)?
                .volume_create(volume, &sandbox.name, &context.instance)?;
        }
    }
    Ok(())
}

/// Whether nothing of `sandbox` was ever made where it is to run.
pub(crate) fn untouched(context: &Sandboxes, sandbox: &Sandbox) -> Result<bool> {
    if context.owned(sandbox)?.is_some() || (sandbox.mounts() && sandbox.clone.try_exists()?) {
        return Ok(false);
    }
    for volume in sandbox.volumes() {
        if owns_volume(context, sandbox, volume)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Makes a listed project's sandbox, or what a create or recreate that failed
/// left out of it.
pub(in crate::people::sandboxes) fn create(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    let _held = Held::take(&context.state, &sandbox.name)?;
    if let Some(container) = context.owned(sandbox)? {
        ensure!(
            !finished(context, sandbox, &container)?,
            "{} already exists",
            sandbox.container
        );
    }
    let own_claude = finish(context, sandbox)?;
    if sandbox.claude_dir.is_some() && !own_claude {
        println!(
            "Created {}: its Claude uses your login through the Claude proxy",
            sandbox.name
        );
    } else {
        println!(
            "Created {}: vendetta sandbox login {} to sign Claude in",
            sandbox.name, sandbox.name
        );
    }
    Ok(())
}

/// The remote prefixes a target's `gitconfig` sends through the admin's git
/// proxy: its `insteadOf` values.
pub(super) fn proxied_prefixes(gitconfig: &str) -> Vec<&str> {
    gitconfig
        .lines()
        .filter_map(|line| line.trim().strip_prefix("insteadOf = "))
        .collect()
}

/// A fresh clone's `origin`: the owner's repo's own remote ([`origin_url`])
/// when the admin's git proxy serves its host in this sandbox, so agents
/// inside fetch and push there; otherwise the repo's path stays, which the sandbox cannot reach.
/// Run only on a clone just made, before the sandbox ever ran in it.
fn set_origin(sandbox: &Sandbox, clone: &Path) -> Result<()> {
    let Some(url) = origin_url(sandbox) else {
        return Ok(());
    };
    let mut set = git(clone);
    set.args(["remote", "set-url", "origin", &url]);
    checked(set, "Setting the clone's origin")?;
    Ok(())
}

/// The owner's repo's own remote without a login in it, when the sandbox's
/// git reaches its host through a proxy, which holds the login.
pub(super) fn origin_url(sandbox: &Sandbox) -> Option<String> {
    // The admin's git proxy's, and each of the person's own providers'.
    let mut config = sandbox
        .git_dir
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join("gitconfig")).ok())
        .unwrap_or_default();
    for entry in std::fs::read_dir(sandbox.directory.join("providers"))
        .into_iter()
        .flatten()
        .flatten()
    {
        config
            .push_str(&std::fs::read_to_string(entry.path().join("gitconfig")).unwrap_or_default());
    }
    let served = || {
        let served = vendetta_protocol_rt::socket_path()
            .and_then(|socket| {
                vendetta_protocol_rt::Client::connect(&socket, "sandboxes")?
                    .call("git_login", serde_json::json!({}))
            })
            .ok()?;
        served["source"]["hosts"]
            .as_array()?
            .iter()
            .map(|host| host.as_str().map(str::to_owned))
            .collect()
    };
    // The URL git fetches from, where it has several: the first after the last
    // empty one, which clears those before it.
    let origin = |args: &[&str]| {
        let mut get = git(&sandbox.repo);
        let output = get.args(args).output().ok()?;
        let urls = String::from_utf8_lossy(&output.stdout).into_owned();
        let url = urls.lines().rev().take_while(|url| !url.is_empty()).last();
        proxied_origin(url?, &config, served)
    };
    // As written, else as the owner's own `insteadOf` rewrites it. Not that
    // first: an agent's git may rewrite it to a proxy's own address.
    origin(&["config", "--get-all", "remote.origin.url"])
        .or_else(|| origin(&["remote", "get-url", "origin"]))
}

/// The remote `written` as a sandbox whose git has `gitconfig` reaches it
/// ([`identity::proxied`]), if it does. `served`: the hosts the admin's git
/// proxy serves, asked when no prefix matches, as before the target's
/// gitconfig is written.
pub(super) fn proxied_origin(
    written: &str,
    gitconfig: &str,
    served: impl FnOnce() -> Option<Vec<String>>,
) -> Option<String> {
    let (host, url) = identity::proxied(written)?;
    let rewritten = proxied_prefixes(gitconfig)
        .iter()
        .any(|prefix| url.starts_with(prefix));
    (rewritten || served()?.contains(&host)).then_some(url)
}

/// After a sandbox starts: waits briefly for the worker's link to it, which
/// serves its proxy sockets inside, so git and Claude there work once this
/// returns. Without a worker, or for a sandbox left stopped, at once.
pub(in crate::people::sandboxes) fn linked(context: &Sandboxes, sandbox: &Sandbox) {
    let running = context
        .owned(sandbox)
        .is_ok_and(|container| container.is_some_and(|c| c.status == Status::Running));
    if !running {
        return;
    }
    let name = sandbox.name.as_str();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let state = || -> Option<String> {
        let socket = vendetta_protocol_rt::socket_path().ok()?;
        let listed = vendetta_protocol_rt::Client::connect(&socket, "sandboxes")
            .ok()?
            .call("list_sandboxes", serde_json::json!({}))
            .ok()?;
        // Not listed yet: the worker reads the projects again within seconds.
        Some(
            listed["sandboxes"]
                .as_array()?
                .iter()
                .find(|sandbox| sandbox["name"] == name)
                .and_then(|sandbox| sandbox["state"].as_str())
                .unwrap_or("absent")
                .to_owned(),
        )
    };
    loop {
        match state().as_deref() {
            None | Some("running") => return,
            Some(_) if std::time::Instant::now() > deadline => {
                eprintln!(
                    "{name}'s link to your worker is not up yet; its Claude and git wait for it. \
                     See vendetta sandbox status {name}."
                );
                return;
            }
            Some(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
}

/// The sandbox's providers folder exists before it runs (Docker would make a
/// missing bind source as root), with the worker's includes in it.
fn providers_ready(sandbox: &Sandbox) -> Result<()> {
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.directory.join("providers"))?;
    // Best effort: without a worker, git there simply has no providers.
    let _ = vendetta_protocol_rt::socket_path().and_then(|socket| {
        vendetta_protocol_rt::Client::connect(&socket, "sandboxes")?
            .call("proxy_sync", serde_json::json!({}))
    });
    Ok(())
}

/// Before a sandbox runs: its proxies' folders, each made before the
/// container mounts it (Docker would make a missing bind source as root),
/// and their sockets waited for briefly. Each proxy on its own: a socket
/// that has not come is said, not fatal (Claude retries; git reads its
/// gitconfig at each run). Returns whether its Claude is its own login: a
/// person's sandbox takes the admin's only while the admin's resolver gives
/// it Claude, asked each time.
pub(crate) fn proxies_ready(sandbox: &Sandbox) -> Result<bool> {
    providers_ready(sandbox)?;
    if sandbox.claude_dir.is_none() && sandbox.git_dir.is_none() {
        return Ok(sandbox.own_claude);
    }
    let mut own_claude = sandbox.own_claude;
    // Its parent, the sandbox's own folder, is private before anything is made in it.
    private_directory(&sandbox.directory)?;
    let admin = !vendetta_base::settings::person::is_person();
    let wait = std::time::Duration::from_secs(if admin { 5 } else { 10 });
    let missing = |dir: &Option<PathBuf>| dir.as_ref().is_some_and(|dir| !dir.is_dir());
    let mut git_wanted;
    let mut claude_coming = true;
    if admin {
        let status = |method: &str| {
            vendetta_protocol_rt::socket_path().and_then(|socket| {
                vendetta_protocol_rt::Client::connect(&socket, "sandboxes")?
                    .call(method, serde_json::json!({}))
            })
        };
        // The git proxy's socket is waited for only while it serves a host,
        // the Claude proxy's only while it runs: no socket comes otherwise.
        git_wanted = status("git_login").is_ok_and(|status| crate::git_proxy::serving(&status));
        claude_coming = status("claude_login").is_ok_and(|status| status["plugin"] == "running");
    } else {
        // The admin's proxies make a person's sandbox folders: ask them,
        // through their worker and its link to the admin, each time, for
        // whether the admin's git proxy serves. While the folders are still
        // to come, their link to the admin may be coming up, as right after
        // they were added: asked again for a while.
        let needed = missing(&sandbox.claude_dir) || missing(&sandbox.git_dir);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let asked = loop {
            let asked = vendetta_protocol_rt::socket_path().and_then(|socket| {
                vendetta_protocol_rt::Client::connect(&socket, "sandboxes")?.call(
                    "proxy_target",
                    serde_json::json!({ "sandbox": sandbox.name }),
                )
            });
            match asked {
                Err(error)
                    if needed
                        && format!("{error:#}").contains("peer_unreachable")
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                asked => break asked,
            }
        };
        // No git folder or socket comes while the admin's git proxy serves none.
        // Folders made before, with the admin out of reach now: waited for as
        // though it served.
        let git_coming = match asked {
            Ok(asked) => {
                own_claude = asked["claude_login"] != true;
                asked["git_served"] == true
            }
            Err(error) if needed => anyhow::bail!(
                "proxy_unavailable: the admin's proxies cannot serve {}: {error:#}",
                sandbox.name
            ),
            Err(_) => true,
        };
        git_wanted = git_coming;
        let deadline = std::time::Instant::now() + wait;
        while (missing(&sandbox.claude_dir) || (git_coming && missing(&sandbox.git_dir)))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Their git folder without the admin's git proxy running, or their
        // Claude folder with their own Claude and nothing shared: made empty,
        // so the sandbox runs, and served once the admin's proxy has it.
        if let Some(dir) = sandbox.git_dir.as_ref().filter(|dir| !dir.is_dir()) {
            git_wanted = false;
            private_directory(dir)?;
        }
        if let Some(dir) = sandbox.claude_dir.as_ref().filter(|dir| !dir.is_dir())
            && own_claude
        {
            private_directory(dir)?;
        }
    }
    let mut wanted = Vec::new();
    if let Some(dir) = &sandbox.claude_dir {
        crate::claude_proxy::prepare_sandbox(dir, admin)?;
        if !own_claude {
            wanted.push((dir.join(crate::claude_proxy::SOCKET), "claude"));
        }
    }
    if let Some(dir) = &sandbox.git_dir {
        if admin {
            private_directory(dir)?;
        }
        // Its gitconfig comes after its socket: the clone's origin reads it.
        if git_wanted {
            wanted.push((dir.join(crate::git_proxy::CONFIG), "git"));
        }
    }
    let deadline = std::time::Instant::now() + wait;
    while wanted
        .iter()
        .any(|(socket, proxy)| !socket.exists() && (*proxy != "claude" || claude_coming))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for (socket, proxy) in wanted {
        if socket.exists() {
            continue;
        }
        if proxy == "claude" {
            eprintln!(
                "The Claude proxy has no socket for {} yet; its Claude waits for it. \
                 Is [plugins.claude-proxy] on? See vendetta claude-proxy status.",
                sandbox.name
            );
        } else {
            eprintln!(
                "The git proxy has no socket for {} yet; git to the admin's hosts waits for it. \
                 Is [plugins.git-proxy] on? See vendetta git-proxy status.",
                sandbox.name
            );
        }
    }
    Ok(own_claude)
}

/// [`create`] for `project add`, which may find its sandbox made already.
pub(crate) fn ensure_created(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    if sandbox.attached {
        return start(context, sandbox);
    }
    let _held = Held::take(&context.state, &sandbox.name)?;
    finish(context, sandbox).map(|_| ())
}

/// Finishes what an earlier run left: the clone, volumes, and container each
/// made only when missing, the container started. A container whose clone was
/// never finished has no work in it: it is made again, with the settings as
/// they are now. Returns whether its Claude is its own login.
fn finish(context: &Sandboxes, sandbox: &Sandbox) -> Result<bool> {
    let old = context.owned(sandbox)?;
    if let Some(container) = &old
        && finished(context, sandbox, container)?
    {
        run_again(context, sandbox, container)?;
        return Ok(sandbox.own_claude);
    }
    super::super::projects::directory(&context.state)?;
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.inbox)?;
    if sandbox.mounts() && !sandbox.clone.join(".git").try_exists()? {
        ensure!(
            !sandbox.clone.try_exists()?,
            "{} exists and is not a clone",
            sandbox.clone.display()
        );
        // Its target first: the clone's origin comes from the target's gitconfig.
        proxies_ready(sandbox)?;
        clone(sandbox)?;
    }
    let ready = context.ready(sandbox)?;
    if let Some(container) = &old {
        println!(
            "{} has no clone yet: making its container again",
            sandbox.name
        );
        take_down_box(context, sandbox, container)?;
    }
    context.run(ready)
}

/// Starts its container when it does not run, with what it needs inside.
fn run_again(context: &Sandboxes, sandbox: &Sandbox, container: &Container) -> Result<()> {
    not_stopped(sandbox)?;
    if container.status != Status::Running {
        proxies_ready(sandbox)?;
        context.on(sandbox)?.start(&sandbox.container)?;
    }
    if !sandbox.mounts() {
        finish_box(context, sandbox)?;
    }
    Ok(())
}

/// The binds whose mount point lies in one of the container's volumes: a
/// clone or inbox bound at its path here, under the image's home when this
/// host's is the same (`/home/agent`, a host VM's).
pub(super) fn mount_points_in_volumes(spec: &vendetta_provision::Spec) -> Vec<String> {
    spec.binds
        .iter()
        .filter(|bind| {
            spec.volumes
                .iter()
                .any(|volume| bind.path.starts_with(&volume.path))
        })
        .map(|bind| bind.path.display().to_string())
        .collect()
}

/// Those mount points made in their volumes as the image's user before the
/// container is: the runtime would make the missing folders as root, and the
/// image's user could then not write in its own `~/.local/state/vendetta`.
pub(super) fn make_mount_points(context: &Sandboxes, sandbox: &Sandbox, image: &str) -> Result<()> {
    let spec = super::super::provisioner::spec(sandbox, "", "");
    let points = mount_points_in_volumes(&spec);
    if points.is_empty() {
        return Ok(());
    }
    let mut arguments = vec!["-c", "umask 077 && mkdir -p \"$@\"", "sh"];
    arguments.extend(points.iter().map(String::as_str));
    context
        .on(sandbox)?
        .run_once(super::super::provisioner::RunOnce {
            user: None,
            image,
            entrypoint: "/bin/sh",
            args: &arguments,
            binds: Vec::new(),
            volumes: spec.volumes,
            network: false,
            deadline: Duration::from_secs(300),
        })?
        .checked("Making the sandbox's mount points in its volumes")
        .map(|_| ())
}

pub fn start(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    // Its host's Vendetta starts it, as it would its own.
    if sandbox.attached {
        if context
            .owned(sandbox)?
            .is_none_or(|container| container.status != Status::Running)
        {
            context.on(sandbox)?.start(&sandbox.container)?;
        }
        return Ok(());
    }
    let _held = Held::take(&context.state, &sandbox.name)?;
    let container = there(context, sandbox)?;
    run_again(context, sandbox, &container)
}

/// The file saying when its owner asked that a sandbox stop, until something starts it.
fn stopped_file(directory: &Path) -> PathBuf {
    directory.join(".stopped")
}

/// When its owner stopped the sandbox `name`, which nothing started since.
pub fn stopped_ms(name: &str) -> Option<i64> {
    let directory = vendetta_protocol_rt::state_directory()
        .join("sandboxes")
        .join(name);
    let text = std::fs::read_to_string(stopped_file(&directory)).ok()?;
    text.trim().parse().ok()
}

/// Forgets that its owner stopped it: it is started, or removed.
pub(super) fn not_stopped(sandbox: &Sandbox) -> Result<()> {
    match std::fs::remove_file(stopped_file(&sandbox.directory)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("Forgetting that {} was stopped", sandbox.name))
        }
        _ => Ok(()),
    }
}

/// Stops it for its owner. That is noted first: its agents end before it does, and a message that
/// waits for one must not start it again.
pub(super) fn stop(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    // An attached sandbox's host says whether there is one, and notes it.
    if sandbox.attached {
        return context.on(sandbox)?.stop(&sandbox.container);
    }
    context.owned(sandbox)?.context("No such sandbox")?;
    private_directory(&sandbox.directory)?;
    let now = vendetta_protocol::now_ms_i64().to_string();
    vendetta_safe_fs::write_private(&stopped_file(&sandbox.directory), now.as_bytes())?;
    halt(context, sandbox).inspect_err(|_| {
        let _ = not_stopped(sandbox);
    })
}

/// Its container; without one, the command that makes it.
fn there(context: &Sandboxes, sandbox: &Sandbox) -> Result<Container> {
    context.owned(sandbox)?.with_context(|| {
        format!(
            "No sandbox {}: vendetta sandbox create {}",
            sandbox.name, sandbox.name
        )
    })
}

/// The file naming the process that makes a sandbox's container again: while
/// that process lives, the sandbox reads `updating` everywhere.
fn updating_file(sandbox: &Sandbox) -> PathBuf {
    sandbox.directory.join(".updating")
}

/// Whether a process is making `sandbox`'s container again now.
pub fn updating(sandbox: &Sandbox) -> bool {
    let Ok(text) = std::fs::read_to_string(updating_file(sandbox)) else {
        return false;
    };
    let Some((pid, start)) = text.trim().split_once(' ') else {
        return false;
    };
    pid.parse::<u32>().is_ok_and(|pid| {
        let now = vendetta_protocol_rt::process::process_start(pid);
        !now.is_empty() && now == start
    })
}

/// Holds a sandbox's `updating` mark until dropped.
struct Updating(PathBuf);

impl Updating {
    fn begin(sandbox: &Sandbox) -> Result<Self> {
        let pid = std::process::id();
        let start = vendetta_protocol_rt::process::process_start(pid);
        let path = updating_file(sandbox);
        private_directory(path.parent().context("No parent")?)?;
        vendetta_safe_fs::write_private(&path, format!("{pid} {start}\n").as_bytes())?;
        Ok(Self(path))
    }
}

impl Drop for Updating {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(in crate::people::sandboxes) fn recreate(
    context: &Sandboxes,
    sandbox: &Sandbox,
    stop: bool,
) -> Result<()> {
    let _held = Held::take(&context.state, &sandbox.name)?;
    let container = there(context, sandbox)?;
    ensure!(
        container.status != Status::Running || stop,
        "{} runs: stop it first, or pass --stop",
        sandbox.name
    );
    let _updating = Updating::begin(sandbox)?;
    // Before anything goes: what a create could fail for want of would leave
    // no container at all.
    let ready = context.ready(sandbox)?;
    take_down_box(context, sandbox, &container)?;
    context.run(ready)?;
    println!("Recreated {}", sandbox.name);
    Ok(())
}

/// [`take_down`] of `container`, `sandbox`'s.
fn take_down_box(context: &Sandboxes, sandbox: &Sandbox, container: &Container) -> Result<()> {
    let runtime = context.on(sandbox)?;
    take_down(
        container.status == Status::Running,
        container.lost,
        || halt(context, sandbox),
        || runtime.remove(&sandbox.container, false),
    )
}

/// Stops its container. The stop of one whose process is gone while its
/// runtime still calls it running (its conmon killed) fails ("conmon exited
/// prematurely") yet leaves it stopped, which is all that was asked.
fn halt(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    let Err(error) = context.on(sandbox)?.stop(&sandbox.container) else {
        return Ok(());
    };
    let stopped = context
        .owned(sandbox)
        .is_ok_and(|now| now.is_none_or(|now| now.status == Status::Stopped));
    ensure!(stopped, error);
    Ok(())
}

/// A container gone for a recreate, in one go. Its runtime may still call it
/// running though this host proved its process gone (`lost`): only after a
/// stop does the runtime remove it. Nothing else is stopped unless `running`
/// (the owner's `--stop`): a runtime refusing to remove one read stopped may
/// run it where this host cannot see.
pub(super) fn take_down(
    running: bool,
    lost: bool,
    stop: impl Fn() -> Result<()>,
    remove: impl Fn() -> Result<()>,
) -> Result<()> {
    if running {
        stop()?;
    }
    let Err(refused) = remove() else {
        return Ok(());
    };
    if running || !lost {
        return Err(refused);
    }
    // Its process proven gone, running as its runtime sees it: a stop
    // settles the runtime's record, whatever it answers.
    let _ = stop();
    remove().map_err(|_| refused)
}

/// What a fetch brought and kept.
pub struct Fetched {
    /// How many branches the sandbox has.
    pub branches: usize,
    /// Those brought by earlier fetches that it no longer has, and whose
    /// commits nothing else has.
    pub kept: Vec<String>,
    /// Those it has at other commits now, each with the one it was at, which
    /// nothing else has.
    pub rewritten: Vec<(String, String)>,
}

impl Fetched {
    pub(super) fn said(&self) -> String {
        let fetched = plural(self.branches, "branch", "branches");
        let mut said = format!("Fetched {fetched} into {SANDBOX_REFS}");
        if !self.kept.is_empty() {
            let kept: Vec<String> = self
                .kept
                .iter()
                .map(|branch| format!("sandbox/{branch}"))
                .collect();
            said.push_str(&format!(
                "\nKept {}, which the sandbox no longer has: nothing else has the commits",
                kept.join(", ")
            ));
        }
        for (branch, commit) in &self.rewritten {
            said.push_str(&format!(
                "\nsandbox/{branch} was rewritten there, and nothing else has the commits it had: \
                 git branch NAME {} keeps them",
                &commit[..12]
            ));
        }
        said
    }
}

/// Where a sandbox's branches come in the owner's repository.
const SANDBOX_REFS: &str = "refs/remotes/sandbox/";
/// Where [`set_aside`] keeps those of an earlier clone.
const KEPT_REFS: &str = "refs/remotes/sandbox-kept/";

/// The branches earlier fetches brought into `repo`: each its commit, its ref,
/// and its name.
fn fetched(repo: &Path) -> Result<Vec<(String, String, String)>> {
    let mut list = git(repo);
    list.args([
        "for-each-ref",
        "--format=%(objectname) %(refname)",
        SANDBOX_REFS,
    ]);
    Ok(checked(list, "Listing what was fetched")?
        .lines()
        .filter_map(|line| {
            let (commit, reference) = line.split_once(' ')?;
            let name = reference.strip_prefix(SANDBOX_REFS)?;
            Some((commit.to_owned(), reference.to_owned(), name.to_owned()))
        })
        .collect())
}

/// Takes what was fetched of an earlier clone out of the way of a new one,
/// which uses the same names again: each branch whose commits nothing else has
/// gets a name of its own.
pub(super) fn set_aside(repo: &Path) -> Result<()> {
    let mut kept = Vec::new();
    for (commit, reference, name) in fetched(repo)? {
        if clone::held(repo, &commit, &[&format!("{SANDBOX_REFS}*")], &[]) {
            continue;
        }
        let own = format!("{name}-{}", &commit[..12]);
        for words in [
            ["update-ref", &format!("{KEPT_REFS}{own}"), &commit].as_slice(),
            &["update-ref", "-d", &reference, &commit],
        ] {
            let mut change = git(repo);
            change.args(words);
            checked(change, "Keeping what was fetched")?;
        }
        kept.push(format!("sandbox-kept/{own}"));
    }
    if !kept.is_empty() {
        println!(
            "Kept {}, fetched from the clone before this one: nothing else has the commits",
            kept.join(", ")
        );
    }
    Ok(())
}

/// Fetches every branch of the clone. Upload-pack runs in the clone, which
/// git treats as safe: it ignores the clone's hooks and fsmonitor.
/// On a host the running sandbox bundles its branches and the owner's repo
/// fetches from the bundle, which git reads as safely.
pub fn fetch(context: &Sandboxes, sandbox: &Sandbox) -> Result<Fetched> {
    if sandbox.mounts() {
        ensure!(sandbox.clone.try_exists()?, "{} has no clone", sandbox.name);
        let clone = format!("file://{}", sandbox.clone.display());
        return fetch_from(&sandbox.repo, Some(&clone));
    }
    running(context, &sandbox.name)?;
    private_directory(&sandbox.directory)?;
    let bundle = clone::bundle_file(&sandbox.directory, "fetch");
    let from = bundle.display().to_string();
    let fetched = clone::bundle_out(&context.on(sandbox)?, sandbox, &bundle)
        .and_then(|any| fetch_from(&sandbox.repo, any.then_some(from.as_str())));
    let _ = std::fs::remove_file(&bundle);
    fetched
}

/// Brings the branches of `from`, none when it has none. One an earlier fetch
/// brought that is not among them goes only while its commits are in them or
/// in another ref of `repo`, and one that moves off such commits is told: a
/// purge and a new clone lose no fetched work.
pub(super) fn fetch_from(repo: &Path, from: Option<&str>) -> Result<Fetched> {
    let reading = |words: &[&str]| {
        let mut command = git(repo);
        command
            .args(["-c", "protocol.file.allow=always"])
            .args(words);
        checked(command, "Fetching")
    };
    // Whatever the owner's git is set to: what goes is chosen here, and a
    // submodule's commits are not where the owner's git would look for them.
    let objects = [
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-prune",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
    ];
    let heads = match from {
        Some(from) => reading(&["ls-remote", "--heads", from])?,
        None => String::new(),
    };
    let heads = clone::branches(&heads)?;
    let (commits, names): (Vec<&str>, Vec<&str>) = heads.iter().copied().unzip();
    let before = fetched(repo)?;
    let (moved, gone): (Vec<_>, Vec<_>) = before
        .iter()
        .map(|(commit, reference, name)| (commit.as_str(), reference.as_str(), name.as_str()))
        .filter(|(commit, _, name)| !heads.contains(&(*commit, *name)))
        .partition(|(_, _, name)| names.contains(name));
    // Its new commits first, and no refs yet: they may have the old ones, and a
    // branch renamed there is in the way of its new name.
    if let Some(from) = from
        && !names.is_empty()
        && !(moved.is_empty() && gone.is_empty())
    {
        let wanted: Vec<String> = names
            .iter()
            .map(|name| format!("refs/heads/{name}"))
            .collect();
        let mut words = [&objects[..], &[from]].concat();
        words.extend(wanted.iter().map(String::as_str));
        reading(&words)?;
    }
    let mut kept = Vec::new();
    let moving: Vec<&str> = moved.iter().map(|(_, reference, _)| *reference).collect();
    for (commit, reference, name) in gone {
        let others = [&moving[..], &[reference]].concat();
        if clone::held(repo, commit, &others, &commits) {
            reading(&["update-ref", "-d", reference, commit])?;
        } else {
            kept.push(name.to_owned());
        }
    }
    let rewritten = moved
        .into_iter()
        .filter(|(commit, ..)| !clone::held(repo, commit, &moving, &commits))
        .map(|(commit, _, name)| (name.to_owned(), commit.to_owned()))
        .collect();
    for (old, new) in kept
        .iter()
        .flat_map(|old| names.iter().map(move |new| (old, new)))
    {
        // Git keeps a ref in a file: `work` and `work/two` cannot both be.
        let under = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'));
        ensure!(
            !under(old, new) && !under(new, old),
            "sandbox/{old} is in the way of the sandbox's branch {new}. The sandbox no longer has \
             it and nothing else has its commits: keep them with git branch {old} sandbox/{old}, \
             or delete it with git branch -rd sandbox/{old}, then fetch again"
        );
    }
    if let Some(from) = from {
        let into = format!("+refs/heads/*:{SANDBOX_REFS}*");
        reading(&[&objects[..], &[from, &into]].concat())?;
    }
    Ok(Fetched {
        branches: names.len(),
        kept,
        rewritten,
    })
}

pub(super) fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '.', '/'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("..")
        && !branch.contains("//")
        && branch
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_.-".contains(&byte))
}

/// Bundles the owner's branch into the inbox, or sends it in, and the sandbox
/// fetches it itself; the host never pushes into the clone, whose hooks would run.
pub(super) fn update(
    context: &Sandboxes,
    sandbox: &Sandbox,
    reference: Option<&str>,
) -> Result<String> {
    let branch = match reference {
        Some(branch) => branch.to_owned(),
        None => {
            let mut head = git(&sandbox.repo);
            head.args(["symbolic-ref", "--short", "HEAD"]);
            checked(head, "Reading your current branch")?
                .trim()
                .to_owned()
        }
    };
    ensure!(valid_branch(&branch), "Not a plain branch name: {branch}");
    let folder = if sandbox.mounts() {
        &sandbox.inbox
    } else {
        &sandbox.directory
    };
    let bundle = clone::bundle_file(folder, "update");
    let mut create = git(&sandbox.repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(&bundle)
        .arg(format!("refs/heads/{branch}"));
    checked(create, "Bundling your branch")?;
    let bundle_path = bundle.display().to_string();
    let inside = sandbox.clone.display().to_string();
    let refspec = format!("+refs/heads/{branch}:refs/remotes/owner/{branch}");
    if !sandbox.mounts() {
        let result = clone::bundle_in(&context.on(sandbox)?, sandbox, &bundle, &refspec);
        let _ = std::fs::remove_file(&bundle);
        result?;
        return Ok(branch);
    }
    let result = context
        .on(sandbox)?
        .exec(
            &sandbox.container,
            Some(&sandbox.clone),
            &[
                super::super::provisioner::GIT,
                "-C",
                &inside,
                "fetch",
                "--quiet",
                "--no-tags",
                &bundle_path,
                &refspec,
            ],
        )
        .and_then(|output| output.checked("The sandbox's fetch"));
    let _ = std::fs::remove_file(&bundle);
    result?;
    Ok(branch)
}

/// Removes its container; with `purge` its volumes and clone too, once what
/// they hold is somewhere else, or `force`.
pub(super) fn remove(
    context: &Sandboxes,
    sandbox: &Sandbox,
    purge: bool,
    force: bool,
) -> Result<()> {
    if purge {
        let agreed = |left: &Left| left.nothing(&sandbox.name);
        let agreed: Option<&Agreed> = if force { None } else { Some(&agreed) };
        let purge = Purge::begin(context, sandbox, agreed)?;
        for loss in purge.left.losses(&sandbox.name) {
            println!("{}", loss.said);
        }
        purge.finish()?;
    } else {
        let _held = Held::take(&context.state, &sandbox.name)?;
        if context.owned(sandbox)?.is_some() {
            context.on(sandbox)?.remove(&sandbox.container, true)?;
        }
        not_stopped(sandbox)?;
    }
    println!(
        "Removed {}{}",
        sandbox.name,
        if purge {
            " with its volumes and clone"
        } else {
            ""
        }
    );
    println!("What the history already has of its chats stays until you delete each chat");
    Ok(())
}

/// Whether what a clone holds may go: an error says why not.
pub(crate) type Agreed<'a> = dyn Fn(&Left) -> Result<()> + 'a;

/// A sandbox stopped for its purge, what goes with it agreed to.
pub(crate) struct Purge<'a> {
    context: &'a Sandboxes,
    sandbox: &'a Sandbox,
    held: Held,
    container: bool,
    volumes: Vec<&'a String>,
    /// What goes with it, once it was asked about.
    left: Left,
}

impl<'a> Purge<'a> {
    /// Stops `sandbox` once `agreed` takes what its clone holds: asked before,
    /// so one refused goes on running, and again after, so nothing is added
    /// unseen in between. Without `agreed` anything goes, unread.
    pub(crate) fn begin(
        context: &'a Sandboxes,
        sandbox: &'a Sandbox,
        agreed: Option<&Agreed>,
    ) -> Result<Self> {
        let held = Held::take(&context.state, &sandbox.name)?;
        let container = context.owned(sandbox)?;
        let mut volumes = Vec::new();
        for volume in sandbox.volumes() {
            if owns_volume(context, sandbox, volume)? {
                volumes.push(volume);
            }
        }
        let mut goes = Left::default();
        if let Some(agreed) = agreed {
            goes = left(context, sandbox, container.as_ref());
            agreed(&goes)?;
        }
        // One whose process is gone too, as its runtime still calls it running.
        if container
            .as_ref()
            .is_some_and(|container| container.status != Status::Stopped || container.lost)
        {
            halt(context, sandbox)?;
            if let Some(agreed) = agreed {
                goes = left(context, sandbox, context.owned(sandbox)?.as_ref()).since(&goes);
                agreed(&goes).with_context(|| format!("{} is stopped now", sandbox.name))?;
            }
        }
        Ok(Self {
            context,
            sandbox,
            held,
            container: container.is_some(),
            volumes,
            left: goes,
        })
    }

    /// Deletes it.
    pub(crate) fn finish(self) -> Result<()> {
        let runtime = self.context.on(self.sandbox)?;
        if self.container {
            runtime.remove(&self.sandbox.container, true)?;
        }
        for volume in self.volumes {
            runtime.volume_remove(volume)?;
        }
        // Its chats were in what is gone now: no later sandbox's are theirs.
        super::super::projects::unmade(&self.sandbox.directory)?;
        remove_folder(&self.sandbox.directory)?;
        self.held.forget();
        Ok(())
    }
}

/// Deletes a sandbox's folder, moved aside first in one step: what names it
/// by its path (a proxy serving its socket again, a link restarting) can no
/// longer add to it while it goes, which left it not empty. What an earlier
/// removal left aside goes too.
pub(super) fn remove_folder(directory: &Path) -> Result<()> {
    let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) else {
        bail!("{} is not a sandbox's folder", directory.display());
    };
    let prefix = format!(".removing-{}-", name.to_string_lossy());
    let aside = parent.join(format!(
        "{prefix}{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    match std::fs::rename(directory, &aside) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Moving {} aside", directory.display()));
        }
    }
    for entry in std::fs::read_dir(parent)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            remove_aside(&entry.path())
                .with_context(|| format!("Deleting {}", directory.display()))?;
        }
    }
    Ok(())
}

/// Deletes what [`remove_folder`] moved aside. What had already found the folder by its
/// old path may still add to it once, so one not empty is tried again.
fn remove_aside(aside: &Path) -> Result<()> {
    let refilled = |error: &anyhow::Error| {
        error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::DirectoryNotEmpty)
    };
    for _ in 0..10 {
        match vendetta_library::store::remove_tree(aside) {
            Err(error) if refilled(&error) => {}
            done => return done,
        }
    }
    vendetta_library::store::remove_tree(aside)
}

pub(super) fn status(context: &Sandboxes, name: Option<&str>, json_output: bool) -> Result<()> {
    let entries = status_entries(context, name, true)?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"sandboxes": entries}))?
        );
        return Ok(());
    }
    status_print(&entries);
    Ok(())
}

/// Each sandbox's state, with `branches` its unfetched ones too, which asks
/// each sandbox.
pub(in crate::people::sandboxes) fn status_entries(
    context: &Sandboxes,
    name: Option<&str>,
    branches: bool,
) -> Result<Vec<serde_json::Value>> {
    // An image built by an earlier install is not current, whatever runs it.
    let current_built = |sandbox: &Sandbox| {
        context.images_for(sandbox).ok().and_then(|images| {
            images
                .built()
                .ok()
                .flatten()
                .filter(|built| built_is_current(&images, built).unwrap_or(false))
        })
    };
    let names: Vec<String> = match name {
        Some(name) => vec![name.to_owned()],
        None => context.settings.projects.keys().cloned().collect(),
    };
    let listed = worker_sandboxes();
    let mut entries = Vec::new();
    for name in names {
        let sandbox = context.sandbox(&name)?;
        let owned = context.owned(&sandbox);
        let (state, current, error) = match &owned {
            Ok(None) => ("absent", Some(false), None),
            Ok(Some(container)) => (
                match container.status {
                    Status::Running => "running",
                    Status::Stopped => "stopped",
                    Status::Busy => "busy",
                },
                match current_built(&sandbox) {
                    Some(built) => context.runs_built(&sandbox, container, &built).ok(),
                    None => Some(false),
                },
                None,
            ),
            Err(error) => ("unavailable", None, Some(format!("{error:#}"))),
        };
        // The worker's state, while it runs, as the apps show it: a container
        // the runtime reads running may have no link (crash-looping), and the
        // worker says why. A runtime that cannot be reached (its host down)
        // says why itself, more exactly.
        let worker = listed
            .as_ref()
            .and_then(|listed| listed.get(&name))
            .filter(|_| state != "unavailable");
        let (state, current, error) = match worker {
            Some(entry) => (
                entry["state"].as_str().unwrap_or(state).to_owned(),
                Some(entry["image_current"] == true),
                entry["error"].as_str().map(str::to_owned),
            ),
            None => (state.to_owned(), current, error),
        };
        // An attached one's are its host's to read.
        let read = (branches && !sandbox.attached)
            .then(|| owned.and_then(|container| unfetched(context, &sandbox, container.as_ref())));
        let (left, unread) = match read {
            None => (None, None),
            Some(Ok(left)) => (Some(left), None),
            Some(Err(error)) => (None, Some(format!("{error:#}"))),
        };
        entries.push(json!({
            "name": name, "state": state, "image_current": current,
            "memory": sandbox.memory, "runtime": sandbox.runtime, "repo": sandbox.repo, "clone": sandbox.clone,
            // Null when they were not read: never an empty list.
            "unfetched": left, "unfetched_error": unread, "error": error,
        }));
    }
    Ok(entries)
}

/// This worker's own sandboxes as it lists them, by name; `None` without a worker.
fn worker_sandboxes() -> Option<std::collections::HashMap<String, serde_json::Value>> {
    let socket = vendetta_protocol_rt::socket_path().ok()?;
    let listed = vendetta_protocol_rt::Client::connect(&socket, "sandboxes")
        .ok()?
        .call("list_sandboxes", json!({}))
        .ok()?;
    Some(
        listed["sandboxes"]
            .as_array()?
            .iter()
            // Another worker's, through the coordinator, are its own to tell.
            .filter(|entry| entry.get("worker").is_none())
            .filter_map(|entry| Some((entry["name"].as_str()?.to_owned(), entry.clone())))
            .collect(),
    )
}

fn status_print(entries: &[serde_json::Value]) {
    if entries.is_empty() {
        println!("No sandbox projects. {}", super::ADD_PROJECT);
        return;
    }
    for entry in entries {
        println!(
            "{}\t{}\t{}\tmemory {}{}",
            entry["name"].as_str().unwrap_or_default(),
            entry["state"].as_str().unwrap_or_default(),
            // Only a container there has an image to tell.
            match (entry["state"].as_str(), entry["image_current"].as_bool()) {
                (Some("absent" | "unavailable"), _) | (_, None) => "image unknown",
                (_, Some(true)) => "image current",
                (_, Some(false)) => "image stale",
            },
            entry["memory"].as_str().unwrap_or_default(),
            match entry["unfetched"].as_array() {
                None if entry["unfetched_error"].is_null() => String::new(),
                None => "\tbranches not read".to_owned(),
                Some(left) if left.is_empty() => String::new(),
                Some(left) => format!(
                    "\tunfetched: {}",
                    left.iter()
                        .filter_map(|b| b.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            },
        );
        let error = entry["error"].as_str();
        if let Some(error) = error {
            println!("\t{error}");
        }
        if let Some(unread) = entry["unfetched_error"]
            .as_str()
            .filter(|unread| error != Some(unread))
        {
            println!("\tits branches could not be read: {unread}");
        }
    }
    println!("Never cd into a clone on the host: its git config belongs to the sandbox.");
}
