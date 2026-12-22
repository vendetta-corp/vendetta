//! Sandbox container creation, startup, recreation, removal, git branch
//! fetch/update sync, and status reporting.

use super::super::{Sandbox, container::run as checked, provisioner::Status};
use super::{Sandboxes, build::private_directory, image::built_is_current, running};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Command as Process,
    time::Duration,
};
/// Git in the owner's repository: trusted, never inside a clone.
fn git(repo: &Path) -> Process {
    let mut command = Process::new("git");
    command
        .arg("-C")
        .arg(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS");
    command
}

/// The sandbox's clone of the owner's repository, its origin set.
fn clone(sandbox: &Sandbox) -> Result<()> {
    // --no-hardlinks: the container is the owner's uid and must not share
    // object files with the owner's repository.
    let mut clone = Process::new("git");
    clone
        .args(["clone", "--quiet", "--no-hardlinks", "--no-tags", "--"])
        .arg(&sandbox.repo)
        .arg(&sandbox.clone)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    checked(clone, "Cloning the project")?;
    set_origin(sandbox)
}

fn create_volume(context: &Sandboxes, sandbox: &Sandbox, volume: &str) -> Result<()> {
    context
        .on(sandbox)?
        .volume_create(volume, &sandbox.name, &context.instance)
}

/// What a host's sandbox needs once it runs: its clone, made inside the
/// first time, and the folders a local one mounts, copied in.
/// Whether the sandbox's clone was made: a create cut off after the
/// container leaves none, and the same `project add` again finishes it.
pub fn finished(context: &Sandboxes, sandbox: &Sandbox) -> bool {
    if sandbox.mounts() {
        return sandbox.clone.join(".git").exists();
    }
    let git = format!("{}/.git", sandbox.clone.display());
    context
        .on(sandbox)
        .and_then(|runtime| runtime.exec(&sandbox.container, None, &["test", "-e", &git]))
        .is_ok_and(|output| output.success())
}

pub(in crate::people::sandboxes) fn finish_box(
    context: &Sandboxes,
    sandbox: &Sandbox,
) -> Result<()> {
    let runtime = context.on(sandbox)?;
    super::super::ssh_hosts::make_clone(&runtime, sandbox, origin_url(sandbox).as_deref())?;
    super::super::ssh_hosts::sync(&runtime, sandbox)
}

pub(in crate::people::sandboxes) fn create(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    ensure!(
        context.owned(sandbox)?.is_none()
            && context.on(sandbox)?.inspect(&sandbox.container)?.is_none(),
        "{} already exists",
        sandbox.container
    );
    let runtime = context.on(sandbox)?;
    for volume in sandbox.volumes() {
        ensure!(
            !runtime.volume_exists(volume)?,
            "The volume {volume} already exists"
        );
    }
    ensure!(
        !sandbox.mounts() || !sandbox.clone.exists(),
        "{} already exists",
        sandbox.clone.display()
    );
    ensure!(
        context.images_for(sandbox)?.built()?.is_some(),
        "No sandbox image yet: run vendetta sandbox image build"
    );
    super::super::projects::directory(&context.state)?;
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.inbox)?;
    // Its target first: the clone's origin comes from the target's gitconfig.
    proxies_ready(sandbox)?;
    if sandbox.mounts() {
        clone(sandbox)?;
    }
    for volume in sandbox.volumes() {
        create_volume(context, sandbox, volume)?;
    }
    let own_claude = context.run(sandbox)?;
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

/// A fresh clone's `origin`: the owner's repo's own remote when the admin's
/// git proxy serves its host in this sandbox, so agents inside fetch and push
/// there; otherwise the repo's path stays, which the sandbox cannot reach.
/// Run only on a clone just made, before the sandbox ever ran in it.
fn set_origin(sandbox: &Sandbox) -> Result<()> {
    let Some(url) = origin_url(sandbox) else {
        return Ok(());
    };
    let mut set = git(&sandbox.clone);
    set.args(["remote", "set-url", "origin", &url]);
    checked(set, "Setting the clone's origin")?;
    Ok(())
}

/// The owner's repo's own remote, when the sandbox's git reaches its host
/// through a proxy.
fn origin_url(sandbox: &Sandbox) -> Option<String> {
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
    let mut get = git(&sandbox.repo);
    get.args(["config", "--get", "remote.origin.url"]);
    let output = get.output().ok()?;
    let url = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if url.is_empty() {
        return None;
    }
    if proxied_prefixes(&config)
        .iter()
        .any(|prefix| url.starts_with(prefix))
    {
        return Some(url);
    }
    // The target's gitconfig may not be written yet: the hosts the admin's
    // git proxy serves say the same.
    let host = vendetta_base::project_identity::normalize(&url)?
        .split_once('/')
        .map(|(host, _)| host.to_owned())?;
    let served = vendetta_protocol_rt::socket_path()
        .and_then(|socket| {
            vendetta_protocol_rt::Client::connect(&socket, "sandboxes")?
                .call("git_login", serde_json::json!({}))
        })
        .ok()?;
    served["source"]["hosts"]
        .as_array()?
        .iter()
        .any(|served| {
            served
                .as_str()
                .is_some_and(|served| served.eq_ignore_ascii_case(&host))
        })
        .then_some(url)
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

/// `create`, finishing what an earlier run left: the clone, volumes, and
/// container each made only when missing, the container started.
pub(crate) fn ensure_created(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    if sandbox.attached {
        return start(context, sandbox);
    }
    let runtime = context.on(sandbox)?;
    if let Some(container) = context.owned(sandbox)? {
        if container.status != Status::Running {
            proxies_ready(sandbox)?;
            runtime.start(&sandbox.container)?;
        }
        if !sandbox.mounts() {
            finish_box(context, sandbox)?;
        }
        return Ok(());
    }
    ensure!(
        runtime.inspect(&sandbox.container)?.is_none(),
        "{} already exists and is not this Vendetta's",
        sandbox.container
    );
    context.images_for(sandbox)?.image()?;
    super::super::projects::directory(&context.state)?;
    private_directory(&sandbox.directory)?;
    private_directory(&sandbox.inbox)?;
    if sandbox.mounts() && !sandbox.clone.join(".git").exists() {
        ensure!(
            !sandbox.clone.exists(),
            "{} exists and is not a clone",
            sandbox.clone.display()
        );
        proxies_ready(sandbox)?;
        clone(sandbox)?;
    }
    for volume in sandbox.volumes() {
        match runtime.volume_owner(volume)? {
            Some((instance, owner)) => ensure!(
                instance == context.instance && owner == sandbox.name,
                "The volume {volume} was not made by this Vendetta for sandbox {}",
                sandbox.name
            ),
            None => {
                ensure!(
                    !runtime.volume_exists(volume)?,
                    "The volume {volume} already exists"
                );
                create_volume(context, sandbox, volume)?;
            }
        }
    }
    proxies_ready(sandbox)?;
    make_mount_points(context, sandbox)?;
    context.run(sandbox).map(|_| ())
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
fn make_mount_points(context: &Sandboxes, sandbox: &Sandbox) -> Result<()> {
    let spec = super::super::provisioner::spec(sandbox, "", "");
    let points = mount_points_in_volumes(&spec);
    if points.is_empty() {
        return Ok(());
    }
    let image = context.images_for(sandbox)?.image()?.tag;
    let mut arguments = vec!["-c", "umask 077 && mkdir -p \"$@\"", "sh"];
    arguments.extend(points.iter().map(String::as_str));
    context
        .on(sandbox)?
        .run_once(super::super::provisioner::RunOnce {
            user: None,
            image: &image,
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
    let container = context.owned(sandbox)?.with_context(|| {
        format!(
            "No sandbox {}: vendetta sandbox create {}",
            sandbox.name, sandbox.name
        )
    })?;
    if container.status != Status::Running {
        proxies_ready(sandbox)?;
        context.on(sandbox)?.start(&sandbox.container)?;
        if !sandbox.mounts() {
            finish_box(context, sandbox)?;
        }
    }
    Ok(())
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
    let container = context.owned(sandbox)?.context("No such sandbox")?;
    // Before anything goes: a missing image would leave no container at all.
    context.images_for(sandbox)?.image()?;
    let _updating = Updating::begin(sandbox)?;
    let running = container.status == Status::Running;
    ensure!(
        !running || stop,
        "{} runs: stop it first, or pass --stop",
        sandbox.name
    );
    let runtime = context.on(sandbox)?;
    take_down(
        running,
        container.lost,
        || runtime.stop(&sandbox.container),
        || {
            context
                .owned(sandbox)
                .is_ok_and(|now| now.is_none_or(|now| now.status == Status::Stopped))
        },
        || runtime.remove(&sandbox.container, false),
    )?;
    context.run(sandbox)?;
    println!("Recreated {}", sandbox.name);
    Ok(())
}

/// A container gone for a recreate, in one go. Its runtime may still call it
/// running though this host proved its process gone (`lost`, its conmon
/// killed): then its stop fails ("conmon exited prematurely") yet leaves it
/// stopped, and only after a stop does the runtime remove it. Nothing else
/// is stopped unless `running` (the owner's `--stop`): a runtime refusing to
/// remove one read stopped may run it where this host cannot see.
pub(super) fn take_down(
    running: bool,
    lost: bool,
    stop: impl Fn() -> Result<()>,
    stopped: impl Fn() -> bool,
    remove: impl Fn() -> Result<()>,
) -> Result<()> {
    if running && let Err(error) = stop() {
        ensure!(stopped(), error);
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

/// Branches in the clone whose commits the owner's repo does not have:
/// work that removing the clone would lose.
/// On a host nothing is read here: see `unfetched_in`.
pub fn unfetched(sandbox: &Sandbox) -> Result<Vec<String>> {
    if !sandbox.mounts() || !sandbox.clone.exists() {
        return Ok(Vec::new());
    }
    let clone = format!("file://{}", sandbox.clone.display());
    let mut remote = git(&sandbox.repo);
    remote.args([
        "-c",
        "protocol.file.allow=always",
        "ls-remote",
        "--heads",
        &clone,
    ]);
    let heads = checked(remote, "Listing the sandbox's branches")?;
    unknown_heads(sandbox, &heads)
}

/// `unfetched`, on a host too: its clone's branches read in a throwaway run of
/// its container's image, with no network.
pub(crate) fn unfetched_in(
    context: &Sandboxes,
    sandbox: &Sandbox,
    container: Option<&super::super::provisioner::Container>,
) -> Result<Vec<String>> {
    if sandbox.mounts() {
        return unfetched(sandbox);
    }
    let Some(container) = container.filter(|_| !sandbox.attached) else {
        return Ok(Vec::new());
    };
    // Read in a throwaway run on the clone's volume, so a stopped sandbox
    // answers too: on an SSH host, or in a VM of its own.
    let heads = super::super::ssh_hosts::heads(&context.on(sandbox)?, sandbox, &container.image)?;
    unknown_heads(sandbox, &heads)
}

/// The branches of `heads` (`SHA\trefs/heads/NAME` lines) whose commits the
/// owner's repo lacks.
fn unknown_heads(sandbox: &Sandbox, heads: &str) -> Result<Vec<String>> {
    let mut left = Vec::new();
    for line in heads.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/heads/") else {
            continue;
        };
        if !sha.len().eq(&40) && !sha.len().eq(&64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let mut known = git(&sandbox.repo);
        known.args(["cat-file", "-e", &format!("{sha}^{{commit}}")]);
        if !known.output().is_ok_and(|output| output.status.success()) {
            left.push(name.to_owned());
        }
    }
    Ok(left)
}

/// Fetches every branch of the clone. Upload-pack runs in the clone, which
/// git treats as safe: it ignores the clone's hooks and fsmonitor.
/// On a host the running sandbox bundles its branches and the owner's repo
/// fetches from the bundle, which git reads as safely.
pub fn fetch(context: &Sandboxes, sandbox: &Sandbox) -> Result<usize> {
    let bundle = sandbox.directory.join(".fetch.bundle");
    let clone = if !sandbox.mounts() {
        running(context, &sandbox.name)?;
        private_directory(&sandbox.directory)?;
        let any = super::super::ssh_hosts::bundle_out(&context.on(sandbox)?, sandbox, &bundle);
        match any {
            Ok(true) => bundle.display().to_string(),
            Ok(false) => {
                let _ = std::fs::remove_file(&bundle);
                return Ok(0);
            }
            Err(error) => {
                let _ = std::fs::remove_file(&bundle);
                return Err(error);
            }
        }
    } else {
        ensure!(sandbox.clone.exists(), "{} has no clone", sandbox.name);
        format!("file://{}", sandbox.clone.display())
    };
    let fetched = fetch_from(sandbox, &clone);
    let _ = std::fs::remove_file(&bundle);
    fetched
}

fn fetch_from(sandbox: &Sandbox, clone: &str) -> Result<usize> {
    let mut command = git(&sandbox.repo);
    command.args([
        "-c",
        "protocol.file.allow=always",
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--prune",
        clone,
        "+refs/heads/*:refs/remotes/sandbox/*",
    ]);
    checked(command, "Fetching")?;
    let mut count = git(&sandbox.repo);
    count.args(["for-each-ref", "--format=x", "refs/remotes/sandbox/"]);
    Ok(checked(count, "Counting")?.lines().count())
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

/// Bundles the owner's branch into the inbox, where the sandbox fetches it
/// itself; the host never pushes into the clone, whose hooks would run.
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
    let bundle = sandbox
        .inbox
        .join(format!("{}.bundle", branch.replace('/', "--")));
    let mut create = git(&sandbox.repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(&bundle)
        .arg(format!("refs/heads/{branch}"));
    checked(create, "Bundling your branch")?;
    let bundle_path = bundle.display().to_string();
    let clone = sandbox.clone.display().to_string();
    let refspec = format!("+refs/heads/{branch}:refs/remotes/owner/{branch}");
    if !sandbox.mounts() {
        let result =
            super::super::ssh_hosts::bundle_in(&context.on(sandbox)?, sandbox, &bundle, &refspec);
        let _ = std::fs::remove_file(&bundle);
        result?;
        return Ok(branch);
    }
    let result = context
        .runtime
        .exec(
            &sandbox.container,
            Some(&sandbox.clone),
            &[
                super::super::provisioner::GIT,
                "-C",
                &clone,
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

pub fn remove(context: &Sandboxes, sandbox: &Sandbox, purge: bool, force: bool) -> Result<()> {
    let container = context.owned(sandbox)?;
    if purge {
        // Stopped first, so nothing commits after the check: one whose
        // process is gone too, as its runtime still calls it running.
        if container
            .as_ref()
            .is_some_and(|container| container.status != Status::Stopped || container.lost)
        {
            context.on(sandbox)?.stop(&sandbox.container)?;
        }
        match unfetched_in(context, sandbox, container.as_ref()) {
            Ok(left) => ensure!(
                left.is_empty() || force,
                "Not fetched yet: {}. Run vendetta sandbox fetch {}, or pass --force",
                left.join(", "),
                sandbox.name
            ),
            Err(error) => ensure!(
                force,
                "Cannot tell which branches were fetched ({error:#}); pass --force to purge anyway"
            ),
        }
        for volume in sandbox.volumes() {
            if let Some((instance, owner)) = context.on(sandbox)?.volume_owner(volume)? {
                ensure!(
                    instance == context.instance && owner == sandbox.name,
                    "The volume {volume} was not made by this Vendetta for sandbox {}; leaving everything alone",
                    sandbox.name
                );
            }
        }
    }
    if container.is_some() {
        context.on(sandbox)?.remove(&sandbox.container, true)?;
    }
    if purge {
        for volume in sandbox.volumes() {
            if context.on(sandbox)?.volume_owner(volume)?.is_some() {
                context.on(sandbox)?.volume_remove(volume)?;
            }
        }
        remove_folder(&sandbox.directory)?;
        // Made again, it is another sandbox: nothing of this one is in it, so
        // no group goes on there.
        super::super::projects::update(&vendetta_protocol_rt::state_directory(), |list| {
            if let Some(entry) = list.get_mut(&sandbox.name) {
                entry.created_ms = chrono::Utc::now()
                    .timestamp_millis()
                    .max(entry.created_ms + 1);
            }
            Ok(())
        })?;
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
    Ok(())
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
    let entries = status_entries(context, name)?;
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

pub(in crate::people::sandboxes) fn status_entries(
    context: &Sandboxes,
    name: Option<&str>,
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
        let (state, current, error) = match context.owned(&sandbox) {
            Ok(None) => ("absent", false, None),
            Ok(Some(container)) => (
                match container.status {
                    Status::Running => "running",
                    Status::Stopped => "stopped",
                    Status::Busy => "busy",
                },
                current_built(&sandbox)
                    .is_some_and(|built| context.runs_built(&sandbox, &container, &built)),
                None,
            ),
            Err(error) => ("unavailable", false, Some(format!("{error:#}"))),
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
                entry["image_current"] == true,
                entry["error"].as_str().map(str::to_owned),
            ),
            None => (state.to_owned(), current, error),
        };
        let container = context.owned(&sandbox).ok().flatten();
        let unfetched = unfetched_in(context, &sandbox, container.as_ref()).unwrap_or_default();
        entries.push(json!({
            "name": name, "state": state, "image_current": current,
            "memory": sandbox.memory, "runtime": sandbox.runtime, "repo": sandbox.repo, "clone": sandbox.clone,
            "unfetched": unfetched, "error": error,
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
            match (entry["state"].as_str(), entry["image_current"] == true) {
                (Some("absent" | "unavailable"), _) => "image unknown",
                (_, true) => "image current",
                (_, false) => "image stale",
            },
            entry["memory"].as_str().unwrap_or_default(),
            entry["unfetched"]
                .as_array()
                .filter(|left| !left.is_empty())
                .map(|left| format!(
                    "\tunfetched: {}",
                    left.iter()
                        .filter_map(|b| b.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .unwrap_or_default(),
        );
        if let Some(error) = entry["error"].as_str() {
            println!("\t{error}");
        }
    }
    println!("Never cd into a clone on the host: its git config belongs to the sandbox.");
}
