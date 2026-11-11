//! The person's side of an instance, run as them from their own copy of
//! `muxscope`: `place` moves the owner's copied files into place, `setup`
//! writes everything else from files embedded in the binary. Every path comes
//! from `--home`, never from the environment.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

const MASTER_PROMPT: &str = include_str!("../../integrations/master-prompt.md");
const MANAGER_PROMPT: &str = include_str!("../../integrations/manager-prompt.md");
const CLAUDE_MASTER: &str = include_str!("../../integrations/claude-master");
const UNITS: &[(&str, &str)] = &[
    (
        "muxscope-schedule.service",
        include_str!("../../integrations/muxscope-schedule.service"),
    ),
    (
        "muxscope-notify.service",
        include_str!("../../integrations/muxscope-notify.service"),
    ),
];
const SKILLS: &[(&str, &str)] = &[
    (
        "muxscope",
        include_str!("../../integrations/skills/muxscope/SKILL.md"),
    ),
    (
        "muxscope-pages",
        include_str!("../../integrations/skills/muxscope-pages/SKILL.md"),
    ),
    (
        "muxscope-alerts",
        include_str!("../../integrations/skills/muxscope-alerts/SKILL.md"),
    ),
];

/// Where the owner's tar stream lands before `place` moves it.
pub(crate) const INCOMING: &str = ".local/.muxscope-incoming";
/// What Muxscope installed and wrote for this instance.
pub(crate) const STAMP: &str = ".local/share/muxscope/instance.json";

/// The instance's own record, in its home.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    /// Hashes of the copied artifacts, and the Claude version placed.
    #[serde(default)]
    pub(crate) installed: BTreeMap<String, String>,
    /// Config sections Muxscope has written once; never written again, so
    /// a section the person removed stays removed.
    #[serde(default)]
    pub(crate) sections: Vec<String>,
    /// This instance's person name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// The admin, whose worker this one links to; the rest of the directory
    /// comes over that link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) admin: Option<StampAdmin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StampAdmin {
    pub(crate) uid: u32,
    pub(crate) name: String,
}

/// Who this instance is and who its admin is, as `setup` records them.
pub(crate) struct Admin {
    pub(crate) name: String,
    pub(crate) uid: u32,
    pub(crate) admin_name: String,
    /// The admin's GitHub OAuth App client ID, which their own GitHub uses.
    pub(crate) github_client_id: Option<String>,
}

/// A GitHub OAuth App client ID: public, letters, digits, and dots.
pub(crate) fn valid_client_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
}

impl Stamp {
    pub(crate) fn read(home: &Path) -> Result<Stamp> {
        match fs::read(home.join(STAMP)) {
            Ok(raw) => Ok(serde_json::from_slice(&raw).context("Read instance.json")?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Stamp::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, home: &Path) -> Result<()> {
        write_replacing(
            &home.join(STAMP),
            &format!("{}\n", serde_json::to_string_pretty(self)?),
            0o600,
        )
    }
}

/// One config section: its id, the table whose presence means it is there,
/// and its text.
pub(crate) struct Section {
    pub(crate) id: &'static str,
    pub(crate) table: &'static [&'static str],
    pub(crate) text: String,
}

pub(crate) fn sections(
    home: &Path,
    port: u16,
    public_url: &str,
    github_client_id: Option<&str>,
) -> Vec<Section> {
    let home = home.display();
    let mut sections = vec![
        Section {
            id: "master",
            table: &["master"],
            text: format!(
                "[master]\nproject = \"muxscope-master\"\n\n[master.start]\n\
                 cwd = \"{home}/.local/share/muxscope/master\"\n\
                 command = [\"{home}/.local/bin/claude-master\", \"--dangerously-skip-permissions\"]\n"
            ),
        },
        Section {
            id: "app",
            table: &["plugins", "messaging", "app"],
            text: format!(
                "[plugins.messaging.app]\nlisten = \"127.0.0.1:{port}\"\npublic_url = \"{public_url}\"\n"
            ),
        },
        Section {
            id: "host-tmux",
            table: &["plugins", "host-tmux"],
            text: "[plugins.host-tmux]\n".to_owned(),
        },
        // Their machines are rootless Podman's: they are never in `docker`.
        Section {
            id: "machines",
            table: &["machines"],
            text: "[machines]\nruntime = \"podman\"\n".to_owned(),
        },
    ];
    // Their own GitHub, through the admin's OAuth App (its client ID is public).
    if let Some(id) = github_client_id.filter(|id| valid_client_id(id)) {
        sections.push(Section {
            id: "github",
            table: &["plugins", "github"],
            text: format!("[plugins.github]\nclient_id = \"{id}\"\n"),
        });
    }
    sections
}

/// The config with every section not yet written appended, and the ids
/// appended. A section already present (written by hand) counts as written.
/// Appending a table at the end is always valid TOML, so the rest of the file
/// is kept byte for byte.
pub(crate) fn config_with(
    current: Option<&str>,
    sections: &[Section],
    written: &[String],
) -> Result<(String, Vec<String>)> {
    let parsed: toml::Table = match current {
        Some(raw) => toml::from_str(raw).context("The instance's config.toml must parse")?,
        None => toml::Table::new(),
    };
    let mut text = current.unwrap_or_default().to_owned();
    let mut added = Vec::new();
    for section in sections {
        if written.iter().any(|id| id == section.id) {
            continue;
        }
        let present = section
            .table
            .iter()
            .try_fold(&parsed, |table, key| table.get(*key)?.as_table())
            .is_some();
        if !present {
            if !text.is_empty() {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push('\n');
            }
            text.push_str(&section.text);
        }
        added.push(section.id.to_owned());
    }
    Ok((text, added))
}

/// The workers' units with the instance's PATH in place of each template's
/// note. They keep `KillMode=process`, so a restart leaves agents running.
pub(crate) fn units(home: &Path) -> Vec<(&'static str, String)> {
    UNITS
        .iter()
        .map(|(name, template)| (*name, unit(template, home)))
        .collect()
}

fn unit(template: &str, home: &Path) -> String {
    let path = format!(
        "Environment=\"PATH={}/.local/bin:/usr/local/bin:/usr/bin:/bin\"",
        home.display()
    );
    let mut out = String::new();
    let mut skipping = false;
    for line in template.lines() {
        if line.starts_with("# Provider executables") {
            out.push_str(&path);
            out.push('\n');
            skipping = true;
            continue;
        }
        if skipping && line.starts_with('#') {
            continue;
        }
        skipping = false;
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub(crate) fn setup(home: &Path, port: u16, public_url: &str, admin: &Admin) -> Result<()> {
    ensure!(home.is_absolute(), "--home must be absolute");
    ensure!(
        muxscope_protocol::valid_person_name(&admin.name)
            && muxscope_protocol::valid_person_name(&admin.admin_name),
        "Invalid instance or admin name"
    );
    let config_dir = home.join(".config/muxscope");
    fs::create_dir_all(&config_dir)?;
    let mut stamp = Stamp::read(home)?;
    let config_path = config_dir.join("config.toml");
    let current = match fs::read_to_string(&config_path) {
        Ok(raw) => Some(raw),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let (text, added) = config_with(
        current.as_deref(),
        &sections(home, port, public_url, admin.github_client_id.as_deref()),
        &stamp.sections,
    )?;
    if current.as_deref() != Some(text.as_str()) {
        write_replacing(&config_path, &text, 0o644)?;
    }
    if let Some(current) = &current {
        let parsed: toml::Table = toml::from_str(current)?;
        let listen = parsed
            .get("plugins")
            .and_then(|value| value.get("messaging"))
            .and_then(|value| value.get("app"))
            .and_then(|value| value.get("listen"))
            .and_then(toml::Value::as_str);
        if let Some(listen) = listen
            && listen != format!("127.0.0.1:{port}")
        {
            eprintln!("Note: config.toml listens on {listen}, not the instance's port {port}.");
        }
    }
    for prompt in [
        ("master-prompt.md", MASTER_PROMPT),
        ("manager-prompt.md", MANAGER_PROMPT),
    ] {
        let path = config_dir.join(prompt.0);
        if !path.exists() {
            write_replacing(&path, prompt.1, 0o644)?;
        }
    }
    write_replacing(&home.join(".local/bin/claude-master"), CLAUDE_MASTER, 0o755)?;
    let master = home.join(".local/share/muxscope/master");
    fs::create_dir_all(&master)?;
    fs::set_permissions(&master, fs::Permissions::from_mode(0o700))?;
    for (name, text) in units(home) {
        write_replacing(&home.join(".config/systemd/user").join(name), &text, 0o644)?;
    }
    native_install(&home.join(".claude.json"))?;
    bypass_warning(home, profile_skips_permissions(&text))?;
    // The Mod first: it makes ~/.claude/skills, where the other skills link.
    crate::claude_install::install_into(
        &home.join(".local/bin/claude"),
        &home.join(".claude"),
        &home.join(".local/bin/muxscope"),
    )?;
    for (name, text) in SKILLS {
        install_skill(home, name, text)?;
    }
    shared_tools(home)?;
    stamp.sections.extend(added);
    stamp.name = Some(admin.name.clone());
    stamp.admin = Some(StampAdmin {
        uid: admin.uid,
        name: admin.admin_name.clone(),
    });
    stamp.write(home)?;
    println!("Set up Muxscope in {}", home.display());
    Ok(())
}

/// Where the instance's Claude finds the plugin of what the admin shares
/// with them, which the admin's proxy keeps in their folder (a missing one
/// is harmless: nothing is shared until the admin picks it).
pub(crate) const SHARED_ENVIRONMENT: &str = ".config/environment.d/61-muxscope-shared.conf";

/// Points their Claude at the shared plugin, through their user manager's
/// environment, as the Claude proxy's variables are.
pub(crate) fn shared_tools(home: &Path) -> Result<()> {
    let name = home
        .file_name()
        .and_then(|name| name.to_str())
        .context("The home has no name")?;
    let plugin = crate::claude_proxy::instance_host_dir(name).join("shared/plugin");
    let environment = home.join(SHARED_ENVIRONMENT);
    fs::create_dir_all(environment.parent().context("No parent")?)?;
    write_replacing(
        &environment,
        &format!("CLAUDE_CODE_PLUGIN_DIRS={}\n", plugin.display()),
        0o644,
    )
}

/// Where the instance's systemd user manager, and so its worker, tmux, and
/// every Claude they start, gets the Claude proxy's variables. Claude reads
/// its socket mode from its process environment only, not from settings.
pub(crate) const CLAUDE_ENVIRONMENT: &str = ".config/environment.d/60-muxscope-claude.conf";

/// The instance's Claude login: with the admin's proxy, the socket mode's
/// variables and no credentials file (Claude would adopt one on a 401); with
/// its own account, neither variable file.
pub(crate) fn claude_login(home: &Path, claude: super::registry::Claude) -> Result<()> {
    let environment = home.join(CLAUDE_ENVIRONMENT);
    match claude {
        super::registry::Claude::Proxy => {
            let name = home
                .file_name()
                .and_then(|name| name.to_str())
                .context("The home has no name")?;
            let socket =
                crate::claude_proxy::instance_host_dir(name).join(crate::claude_proxy::SOCKET);
            let text: String = crate::claude_proxy::environment(&socket)
                .iter()
                .map(|(key, value)| format!("{key}={value}\n"))
                .collect();
            fs::create_dir_all(environment.parent().context("No parent")?)?;
            write_replacing(
                &environment,
                &format!("# Muxscope: Claude through the admin's Claude proxy.\n{text}"),
                0o644,
            )?;
            match fs::remove_file(home.join(".claude/.credentials.json")) {
                Ok(()) => println!("Removed this instance's own Claude login: it uses the admin's"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        super::registry::Claude::Own => match fs::remove_file(&environment) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        },
    }
    Ok(())
}

/// The person's global git config: `~/.config/git/config` when only that
/// one exists, as git itself would write, else `~/.gitconfig`.
fn global_git_config(home: &Path) -> PathBuf {
    let dotfile = home.join(".gitconfig");
    let xdg = home.join(".config/git/config");
    if !dotfile.exists() && xdg.exists() {
        xdg
    } else {
        dotfile
    }
}

fn git_config(home: &Path, file: &Path, args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new("git")
        .arg("config")
        .arg("--file")
        .arg(file)
        .args(args)
        .env("HOME", home)
        // sudo keeps the admin's folder, which they cannot read; git stats it.
        .current_dir(home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .stdin(std::process::Stdio::null())
        .output()
        .context("Run git config")
}

/// Where a person's worker reads what it takes from the admin: in its state
/// folder, `~/.local/state/muxscope`.
pub(crate) const SHARED: &str = "shared.json";

/// What a person takes from the admin, as their worker reads it: absent for
/// the admin and anyone else, so nothing is taken.
pub(crate) fn shared(state: &Path) -> Option<super::registry::Modes> {
    let bytes = fs::read(state.join(SHARED)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Sets up on the person's side what they take from the admin: their
/// Claude's variables, their git's include, and the marker their worker
/// reads for voice. Each is idempotent.
pub(crate) fn share(home: &Path, modes: super::registry::Modes) -> Result<()> {
    claude_login(home, modes.claude)?;
    git_login(home, modes.git)?;
    let state = home.join(".local/state/muxscope");
    fs::create_dir_all(&state)?;
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700))?;
    write_replacing(&state.join(SHARED), &serde_json::to_string(&modes)?, 0o600)
}

/// The person's git with the admin's git proxy: their git config includes
/// the `gitconfig` the proxy keeps in their folder, once, which sends the
/// admin's git hosts through it (git skips an include whose file is
/// missing); with their own login, the include goes.
pub(crate) fn git_login(home: &Path, git: super::registry::Git) -> Result<()> {
    let name = home
        .file_name()
        .and_then(|name| name.to_str())
        .context("The home has no name")?;
    let include = crate::claude_proxy::instance_host_dir(name).join("gitconfig");
    let include = include.to_str().context("The include path is not UTF-8")?;
    let file = global_git_config(home);
    let listed = git_config(home, &file, &["--get-all", "include.path"])?;
    let present = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .any(|line| line == include);
    let change: &[&str] = match git {
        super::registry::Git::Proxy if !present => &["--add", "include.path", include],
        super::registry::Git::Own if present => {
            &["--fixed-value", "--unset-all", "include.path", include]
        }
        _ => return Ok(()),
    };
    let output = git_config(home, &file, change)?;
    ensure!(
        output.status.success(),
        "git config failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Tell Claude its copied binary is its native install, as its installer
/// would, and that its first run's onboarding (the theme picker) is done, as
/// a machine's is: each key only when missing.
fn native_install(path: &Path) -> Result<()> {
    with_claude_lock(path, || {
        json_defaults(
            path,
            &[
                ("installMethod", "\"native\""),
                ("hasCompletedOnboarding", "true"),
                ("theme", "\"dark\""),
            ],
        )
    })
}

/// Their Claude's `settings.json`: where their profile launches Claude with
/// `--dangerously-skip-permissions`, the warning that flag shows first (its
/// default answer exits) is accepted, as on a machine; only when missing.
fn bypass_warning(home: &Path, profile_skips: bool) -> Result<()> {
    if !profile_skips {
        return Ok(());
    }
    json_defaults(
        &home.join(".claude/settings.json"),
        &[("skipDangerousModePermissionPrompt", "true")],
    )
}

/// Whether their config launches Claude with `--dangerously-skip-permissions`:
/// its harness's arguments (the default's included) or the Master's command.
fn profile_skips_permissions(config: &str) -> bool {
    const FLAG: &str = "--dangerously-skip-permissions";
    let Ok(config) = toml::from_str::<crate::config::Config>(config) else {
        return false;
    };
    let harness = config
        .harnesses
        .policy(muxscope_protocol::Provider::Claude)
        .is_ok_and(|policy| policy.arguments.iter().any(|arg| arg == FLAG));
    let master = config
        .master
        .start
        .is_some_and(|start| start.command.iter().any(|arg| arg == FLAG));
    harness || master
}

/// Under Claude's own `<file>.lock` folder, as Claude writes `.claude.json`.
fn with_claude_lock(path: &Path, write: impl FnOnce() -> Result<()>) -> Result<()> {
    let lock = path.with_extension("json.lock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    while let Err(error) = fs::create_dir(&lock) {
        ensure!(
            error.kind() == std::io::ErrorKind::AlreadyExists
                && std::time::Instant::now() < deadline,
            "{} is locked",
            path.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let result = write();
    let _ = fs::remove_dir(&lock);
    result
}

/// Each `(key, JSON value)` missing from the file's object, inserted as text
/// so the rest of the file stays byte for byte; a key already set, to
/// anything, stays, and a file that is not a JSON object is left alone.
fn json_defaults(path: &Path, entries: &[(&str, &str)]) -> Result<()> {
    let current = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let entries: Vec<_> = entries
                .iter()
                .map(|(key, value)| format!("\"{key}\": {value}"))
                .collect();
            return write_replacing(
                path,
                &format!("{{\n  {}\n}}\n", entries.join(",\n  ")),
                0o600,
            );
        }
        Err(error) => return Err(error.into()),
    };
    let Ok(serde_json::Value::Object(object)) = serde_json::from_str(&current) else {
        eprintln!("Note: {} is not a JSON object; left as is.", path.display());
        return Ok(());
    };
    let missing: Vec<_> = entries
        .iter()
        .filter(|(key, _)| !object.contains_key(*key))
        .map(|(key, value)| format!("\"{key}\": {value}"))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let brace = current.find('{').context("No object")?;
    let separator = if object.is_empty() { "" } else { "," };
    let text = format!(
        "{}{{\n  {}{separator}{}",
        &current[..brace],
        missing.join(",\n  "),
        &current[brace + 1..]
    );
    let mode = fs::metadata(path)?.permissions().mode() & 0o777;
    write_replacing(path, &text, mode)
}

/// As `install.sh`'s `install_skill`: the shared copy, linked for agents that
/// read their own folder. Claude's muxscope skill is its Mod's folder.
fn install_skill(home: &Path, name: &str, text: &str) -> Result<()> {
    let shared = home.join(".agents/skills").join(name);
    write_replacing(&shared.join("SKILL.md"), text, 0o644)?;
    for folder in [".claude/skills", ".codex/skills"] {
        let folder = home.join(folder);
        if !folder.is_dir() || (name == "muxscope" && folder.ends_with(".claude/skills")) {
            continue;
        }
        let link = folder.join(name);
        if fs::symlink_metadata(&link).is_err() {
            symlink(&shared, &link)?;
        }
    }
    Ok(())
}

/// Move the owner's copied files from the incoming folder into place:
/// binaries by rename (a running worker keeps its file), the web folder
/// swapped whole, a Claude version beside the others with `claude` linked
/// to it. Then record `stamp`, the owner's hashes, and drop the folder.
pub(crate) fn place(home: &Path, stamp: &str) -> Result<()> {
    ensure!(home.is_absolute(), "--home must be absolute");
    let given: BTreeMap<String, String> =
        serde_json::from_str(stamp).context("--stamp must be a JSON object of strings")?;
    let incoming = home.join(INCOMING);
    ensure!(
        incoming.is_dir(),
        "Nothing to place in {}",
        incoming.display()
    );
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin)?;
    if let Ok(entries) = fs::read_dir(incoming.join("bin")) {
        for entry in entries {
            let entry = entry?;
            fs::rename(entry.path(), bin.join(entry.file_name()))?;
        }
    }
    let web = incoming.join("share/muxscope/web");
    if web.is_dir() {
        swap_directory(&web, &home.join(".local/share/muxscope/web"))?;
    }
    let mut installed = Stamp::read(home)?.installed;
    let versions = incoming.join("share/claude/versions");
    if let Ok(entries) = fs::read_dir(&versions) {
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let destination = home.join(".local/share/claude/versions").join(&name);
            fs::create_dir_all(destination.parent().unwrap())?;
            fs::rename(entry.path(), &destination)?;
            let temporary = bin.join(".claude.link");
            let _ = fs::remove_file(&temporary);
            symlink(&destination, &temporary)?;
            fs::rename(&temporary, bin.join("claude"))?;
            installed.insert("claude".into(), name.to_string_lossy().into_owned());
        }
    }
    for (key, value) in given {
        if key != "claude" {
            installed.insert(key, value);
        }
    }
    fs::remove_dir_all(&incoming)?;
    let mut stamp = Stamp::read(home)?;
    stamp.installed = installed;
    stamp.write(home)?;
    Ok(())
}

fn swap_directory(source: &Path, destination: &Path) -> Result<()> {
    let old = destination.with_extension("old");
    fs::create_dir_all(destination.parent().context("No parent")?)?;
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    if destination.is_dir() {
        fs::rename(destination, &old)?;
    } else if destination.exists() {
        bail!("{} is not a directory", destination.display());
    }
    fs::rename(source, destination)?;
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    Ok(())
}

/// Write a file through a temporary beside it, so readers see old or new.
/// `text` with `[plugins.messaging.app]`'s `public_url` line set to `url`,
/// every other byte kept; `None` when that table has no such line.
pub(crate) fn with_public_url(text: &str, url: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len() + url.len());
    let mut inside = false;
    let mut done = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[plugins.messaging.app]";
        } else if inside
            && !done
            && trimmed
                .strip_prefix("public_url")
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        {
            let ending = if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(&format!("public_url = \"{url}\"{ending}"));
            done = true;
            continue;
        }
        out.push_str(line);
    }
    let parsed: toml::Table = toml::from_str(&out).ok()?;
    let set = parsed
        .get("plugins")
        .and_then(|v| v.get("messaging"))
        .and_then(|v| v.get("app"))
        .and_then(|v| v.get("public_url"))
        .and_then(toml::Value::as_str)
        == Some(url);
    (done && set).then_some(out)
}

/// `instance set-url`, as the person: their app endpoint's address, which
/// their `app pair` and page links read.
pub(crate) fn set_url(home: &Path, url: &str) -> Result<()> {
    ensure!(home.is_absolute(), "--home must be absolute");
    ensure!(
        url.starts_with("wss://") && !url.contains(['"', '\\', '\n']),
        "--public-url is a wss:// address"
    );
    let path = home.join(".config/muxscope/config.toml");
    let text = fs::read_to_string(&path).context("Read their config.toml")?;
    let changed = with_public_url(&text, url)
        .context("Their config has no [plugins.messaging.app] public_url line")?;
    if changed != text {
        write_replacing(&path, &changed, 0o644)?;
    }
    Ok(())
}

pub(crate) fn write_replacing(path: &Path, text: &str, mode: u32) -> Result<()> {
    let directory = path.parent().context("No parent")?;
    fs::create_dir_all(directory)?;
    let temporary: PathBuf = directory.join(format!(
        ".{}.tmp",
        path.file_name().unwrap().to_string_lossy()
    ));
    fs::write(&temporary, text)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_url_line_changes_and_nothing_else() {
        let text = "# mine\n[plugins.messaging.app]\nlisten = \"127.0.0.1:8744\"\npublic_url = \"wss://a:8744/v1\"  # x\n\n[other]\npublic_url = \"keep\"\n";
        let changed = with_public_url(text, "wss://n.t.ts.net/v1").unwrap();
        assert_eq!(
            changed,
            "# mine\n[plugins.messaging.app]\nlisten = \"127.0.0.1:8744\"\npublic_url = \"wss://n.t.ts.net/v1\"\n\n[other]\npublic_url = \"keep\"\n"
        );
        assert_eq!(
            with_public_url("[plugins.messaging.app]\nlisten = \"x\"\n", "wss://n/v1"),
            None
        );
        assert_eq!(
            with_public_url("public_url = \"top\"\n", "wss://n/v1"),
            None
        );
    }

    fn admin() -> Admin {
        Admin {
            name: "ana".into(),
            uid: 1000,
            admin_name: "georgi".into(),
            github_client_id: None,
        }
    }

    #[test]
    fn people_get_the_admins_github_client_id_and_nothing_else_of_it() {
        let home = Path::new("/home/ana");
        let none = sections(home, 8744, "wss://h.ts.net:8744/v1", None);
        assert!(none.iter().all(|section| section.id != "github"));
        let with = sections(home, 8744, "wss://h.ts.net:8744/v1", Some("Ov23liAbc.12"));
        let github = with.iter().find(|section| section.id == "github").unwrap();
        assert_eq!(
            github.text,
            "[plugins.github]\nclient_id = \"Ov23liAbc.12\"\n"
        );
        let injected = sections(home, 8744, "x", Some("a\"\n[evil]"));
        assert!(injected.iter().all(|section| section.id != "github"));
    }

    #[test]
    fn units_keep_agents_across_restarts_and_name_the_instance_path() {
        let units = units(Path::new("/home/ana"));
        let names: Vec<_> = units.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            ["muxscope-schedule.service", "muxscope-notify.service"]
        );
        for (name, unit) in &units {
            assert!(unit.contains("KillMode=process\n"), "{name}");
            assert!(unit.contains("Restart=always\n"), "{name}");
            assert!(
                unit.contains(
                    "Environment=\"PATH=/home/ana/.local/bin:/usr/local/bin:/usr/bin:/bin\"\n"
                ),
                "{name}"
            );
            assert!(!unit.contains("# Provider executables"), "{name}");
            assert!(!unit.contains("systemctl --user edit"), "{name}");
        }
        assert!(
            units[0]
                .1
                .contains("ExecStart=%h/.local/bin/muxscope schedule run\n")
        );
        assert!(
            units[1]
                .1
                .contains("ExecStart=%h/.local/bin/muxscope notify run\n")
        );
        assert!(
            units[1]
                .1
                .contains("ExecStop=%h/.local/bin/muxscope notify stop\n")
        );
    }

    #[test]
    fn config_appends_only_sections_never_written() {
        let home = Path::new("/home/ana");
        let all = sections(home, 8744, "wss://h.ts.net:8744/v1", None);
        let (fresh, added) = config_with(None, &all, &[]).unwrap();
        assert_eq!(added, ["master", "app", "host-tmux", "machines"]);
        let parsed: toml::Table = toml::from_str(&fresh).unwrap();
        assert_eq!(
            parsed["plugins"]["messaging"]["app"]["listen"].as_str(),
            Some("127.0.0.1:8744")
        );
        assert_eq!(
            parsed["master"]["start"]["command"][0].as_str(),
            Some("/home/ana/.local/bin/claude-master")
        );
        assert_eq!(parsed["machines"]["runtime"].as_str(), Some("podman"));
        // Written once: an edit, even removing a section, stays.
        let edited = "# mine\n[plugins.host-tmux]\nsocket = \"/tmp/x\"\n";
        let (same, none) = config_with(Some(edited), &all, &added).unwrap();
        assert_eq!(same, edited);
        assert!(none.is_empty());
        // A later section is appended without touching the rest.
        let mut later = sections(home, 8744, "wss://h.ts.net:8744/v1", None);
        later.push(Section {
            id: "later",
            table: &["later"],
            text: "[later]\n".into(),
        });
        let (grown, new) = config_with(Some(edited), &later, &added).unwrap();
        assert_eq!(new, ["later"]);
        assert_eq!(grown, format!("{edited}\n[later]\n"));
        // A hand-written config's present tables count as written.
        let (kept, ids) = config_with(Some(edited), &all, &[]).unwrap();
        assert!(kept.starts_with(edited) && kept.contains("[plugins.messaging.app]"));
        assert_eq!(kept.matches("[plugins.host-tmux]").count(), 1);
        assert_eq!(ids, ["master", "app", "host-tmux", "machines"]);
    }

    #[test]
    fn setup_writes_the_instance_and_keeps_edits() {
        let directory = crate::test_support::tempdir().unwrap();
        let home = directory.path();
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        write_replacing(
            &bin.join("claude"),
            "#!/bin/sh\necho '2.1.318 (Claude Code)'\n",
            0o755,
        )
        .unwrap();
        setup(home, 8744, "wss://h.ts.net:8744/v1", &admin()).unwrap();
        let config = home.join(".config/muxscope/config.toml");
        assert!(
            fs::read_to_string(&config)
                .unwrap()
                .contains("listen = \"127.0.0.1:8744\"")
        );
        for file in [
            ".config/muxscope/master-prompt.md",
            ".config/muxscope/manager-prompt.md",
            ".claude/skills/muxscope/.claude-plugin/plugin.json",
            ".agents/skills/muxscope-alerts/SKILL.md",
            ".config/systemd/user/muxscope-schedule.service",
            ".config/systemd/user/muxscope-notify.service",
            ".claude.json",
        ] {
            assert!(home.join(file).is_file(), "{file}");
        }
        assert!(
            fs::symlink_metadata(home.join(".claude/skills/muxscope-pages"))
                .unwrap()
                .is_symlink()
        );
        let master = fs::metadata(home.join(".local/bin/claude-master")).unwrap();
        assert_eq!(master.permissions().mode() & 0o777, 0o755);
        fs::write(&config, "[master]\nproject = \"mine\"\n").unwrap();
        fs::write(home.join(".config/muxscope/master-prompt.md"), "mine").unwrap();
        setup(home, 8744, "wss://h.ts.net:8744/v1", &admin()).unwrap();
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "[master]\nproject = \"mine\"\n"
        );
        assert_eq!(
            fs::read_to_string(home.join(".config/muxscope/master-prompt.md")).unwrap(),
            "mine"
        );
        let stamp = Stamp::read(home).unwrap();
        assert_eq!(stamp.name.as_deref(), Some("ana"));
        assert_eq!(
            stamp.admin,
            Some(StampAdmin {
                uid: 1000,
                name: "georgi".into()
            })
        );
        assert_eq!(
            Stamp::read(home).unwrap().sections,
            ["master", "app", "host-tmux", "machines"]
        );
    }

    #[test]
    fn native_install_and_onboarding_are_set_only_when_missing_and_nothing_else_changes() {
        let directory = crate::test_support::tempdir().unwrap();
        let path = directory.path().join(".claude.json");
        native_install(&path).unwrap();
        let fresh: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            fresh,
            serde_json::json!({
                "installMethod": "native",
                "hasCompletedOnboarding": true,
                "theme": "dark",
            })
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!path.with_extension("json.lock").exists());
        // Theirs: keys, order, and spacing stay; missing keys go first.
        let theirs = "{\"zeta\": 1,\n  \"theme\": \"light\", \"projects\": {\"/a\": {}}}\n";
        fs::write(&path, theirs).unwrap();
        native_install(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            format!(
                "{{\n  \"installMethod\": \"native\",\n  \"hasCompletedOnboarding\": true,{}",
                &theirs[1..]
            )
        );
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["zeta"], 1);
        assert_eq!(parsed["theme"], "light");
        // Already set, to anything: untouched.
        for kept in [
            "{\"installMethod\": \"global\", \"hasCompletedOnboarding\": false, \"theme\": \"x\"}",
            "not json",
        ] {
            fs::write(&path, kept).unwrap();
            native_install(&path).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), kept);
        }
        fs::write(&path, " {}\n").unwrap();
        native_install(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            " {\n  \"installMethod\": \"native\",\n  \"hasCompletedOnboarding\": true,\n  \"theme\": \"dark\"}\n"
        );
    }

    #[test]
    fn the_bypass_warning_is_accepted_only_where_the_profile_skips_permissions() {
        assert!(profile_skips_permissions(""));
        assert!(!profile_skips_permissions(
            "[harnesses.claude]\nargs = []\n"
        ));
        assert!(profile_skips_permissions(
            "[harnesses.claude]\nargs = []\n\n[master]\nproject = \"m\"\n\n[master.start]\n\
             cwd = \"/\"\ncommand = [\"claude\", \"--dangerously-skip-permissions\"]\n"
        ));
        assert!(!profile_skips_permissions("not toml ["));
        let directory = crate::test_support::tempdir().unwrap();
        let home = directory.path();
        let settings = home.join(".claude/settings.json");
        bypass_warning(home, false).unwrap();
        assert!(!settings.exists());
        bypass_warning(home, true).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({"skipDangerousModePermissionPrompt": true})
        );
        let theirs = "{\"skipDangerousModePermissionPrompt\": false, \"env\": {}}";
        fs::write(&settings, theirs).unwrap();
        bypass_warning(home, true).unwrap();
        assert_eq!(fs::read_to_string(&settings).unwrap(), theirs);
    }

    #[test]
    fn place_moves_binaries_web_and_claude() {
        let directory = crate::test_support::tempdir().unwrap();
        let home = directory.path();
        let incoming = home.join(INCOMING);
        for (file, text) in [
            ("bin/muxscope", "new"),
            ("share/muxscope/web/index.html", "web"),
            ("share/claude/versions/2.1.318", "claude"),
        ] {
            fs::create_dir_all(incoming.join(file).parent().unwrap()).unwrap();
            fs::write(incoming.join(file), text).unwrap();
        }
        fs::create_dir_all(home.join(".local/share/muxscope/web/old")).unwrap();
        place(home, r#"{"muxscope":"sha256:1","web":"sha256:2"}"#).unwrap();
        assert_eq!(
            fs::read_to_string(home.join(".local/bin/muxscope")).unwrap(),
            "new"
        );
        assert!(home.join(".local/share/muxscope/web/index.html").is_file());
        assert!(!home.join(".local/share/muxscope/web/old").exists());
        assert_eq!(
            fs::read_link(home.join(".local/bin/claude")).unwrap(),
            home.join(".local/share/claude/versions/2.1.318")
        );
        assert!(!incoming.exists());
        let stamp = Stamp::read(home).unwrap();
        assert_eq!(stamp.installed["claude"], "2.1.318");
        assert_eq!(stamp.installed["muxscope"], "sha256:1");
    }

    #[test]
    fn git_login_adds_the_include_once_and_removes_only_it() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("ana");
        fs::create_dir(&home).unwrap();
        fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = Ana\n[include]\n\tpath = ~/mine.inc\n",
        )
        .unwrap();
        let include = "/var/lib/muxscope-claude/ana/host/gitconfig";
        let includes = || {
            let out = git_config(
                &home,
                &home.join(".gitconfig"),
                &["--get-all", "include.path"],
            )
            .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        git_login(&home, super::super::registry::Git::Proxy).unwrap();
        git_login(&home, super::super::registry::Git::Proxy).unwrap();
        assert_eq!(includes(), format!("~/mine.inc\n{include}\n"));
        git_login(&home, super::super::registry::Git::Own).unwrap();
        git_login(&home, super::super::registry::Git::Own).unwrap();
        assert_eq!(includes(), "~/mine.inc\n");
        assert!(
            fs::read_to_string(home.join(".gitconfig"))
                .unwrap()
                .contains("name = Ana")
        );
        // Only the XDG file: that one is changed.
        let other = directory.path().join("bo");
        fs::create_dir_all(other.join(".config/git")).unwrap();
        fs::write(other.join(".config/git/config"), "").unwrap();
        git_login(&other, super::super::registry::Git::Proxy).unwrap();
        assert!(!other.join(".gitconfig").exists());
        assert!(
            fs::read_to_string(other.join(".config/git/config"))
                .unwrap()
                .contains("/var/lib/muxscope-claude/bo/host/gitconfig")
        );
    }

    #[test]
    fn share_sets_up_each_capability_and_the_marker_the_worker_reads() {
        use super::super::registry::{Mode, Modes};
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("ana");
        fs::create_dir(&home).unwrap();
        let state = home.join(".local/state/muxscope");
        assert!(shared(&state).is_none());
        share(&home, Modes::default()).unwrap();
        assert_eq!(shared(&state), Some(Modes::default()));
        assert!(home.join(CLAUDE_ENVIRONMENT).exists());
        assert!(
            fs::read_to_string(home.join(".gitconfig"))
                .unwrap()
                .contains("/var/lib/muxscope-claude/ana/host/gitconfig")
        );
        let own_voice = Modes {
            voice: Mode::Own,
            ..Modes::default()
        };
        share(&home, own_voice).unwrap();
        share(&home, own_voice).unwrap();
        assert_eq!(shared(&state), Some(own_voice));
        let mode = fs::metadata(state.join(SHARED))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}
