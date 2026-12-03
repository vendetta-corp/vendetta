//! `vendetta tools migrate [--dry-run]`: moves an install onto the tools
//! plugin (owner, 2026-12-01, for this change only). Run once on upgrade by
//! the worker and the coordinator at start, and by the deploy:
//!
//! - each config that ran the Claude proxy (this worker's, each person's,
//!   and `coordinator.toml`) gets `[plugins.tools]`, with the proxy's
//!   `credentials` (the admin's sign-ins to HTTP servers are read there) and
//!   whatever `[plugins.claude-proxy.share]` held, which goes; every other
//!   byte stays;
//! - each target folder's bridge sockets of the old per-server layout go
//!   (the tools plugin serves one gateway socket), and on a coordinator its
//!   old `shared/` deliveries, which the Claude proxy no longer serves;
//! - the sharing store's entries keep their forms (`mcp:NAME` is every tool
//!   of that server), so they are only checked.
//!
//! Running sessions reload once each, when idle, onto the one `vendetta`
//! server: the tools plugin's first delivery sees the per-server entries
//! on disk and asks for the reload. Running it again changes nothing.
use anyhow::{Context, Result, bail};
use std::{
    io::Write,
    os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// Kept once done, so a worker's or coordinator's start runs it once.
const MARKER: &str = "tools/migrated-v1";
const LOG: &str = "tools/migrate.log";

/// What a run did, or would do.
#[derive(Default)]
pub struct Report {
    pub lines: Vec<String>,
}

impl Report {
    fn say(&mut self, line: String) {
        self.lines.push(line);
    }
}

/// Whether `line` opens a table, `[NAME]` or `[[NAME]]`.
fn is_header(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with('[')
        && !trimmed.starts_with("[]")
        && trimmed
            .split('#')
            .next()
            .is_some_and(|part| part.trim_end().ends_with(']'))
}

/// The table a header line names, its dotted parts unquoted.
fn header_name(line: &str) -> Option<String> {
    let body = line.trim().split('#').next()?.trim();
    let inner = body.strip_prefix('[')?.strip_suffix(']')?;
    if inner.starts_with('[') {
        return None;
    }
    Some(
        inner
            .split('.')
            .map(|part| part.trim().trim_matches('"'))
            .collect::<Vec<_>>()
            .join("."),
    )
}

/// One config's text, moved onto the tools plugin; `None` when it needs
/// nothing. The rest of the text stays byte for byte.
pub fn migrate_text(text: &str) -> Result<Option<(String, Vec<String>)>> {
    let table: toml::Table = toml::from_str(text).context("It does not parse")?;
    let plugins = table.get("plugins").and_then(toml::Value::as_table);
    let proxy = plugins
        .and_then(|plugins| plugins.get("claude-proxy"))
        .and_then(toml::Value::as_table);
    let has_tools = plugins.is_some_and(|plugins| plugins.contains_key("tools"));
    let share = proxy.and_then(|proxy| proxy.get("share"));
    let proxy_on = proxy
        .is_some_and(|proxy| proxy.get("enabled").and_then(toml::Value::as_bool) != Some(false));
    if share.is_none() && (has_tools || !proxy_on) {
        return Ok(None);
    }
    let mut notes = Vec::new();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut kept = String::new();
    let mut moved = Vec::new();
    if share.is_some() {
        let start = lines
            .iter()
            .position(|line| {
                is_header(line)
                    && header_name(line).as_deref() == Some("plugins.claude-proxy.share")
            })
            .context(
                "Its [plugins.claude-proxy] has `share` inline: move it to [plugins.tools] by hand",
            )?;
        let end = lines[start + 1..]
            .iter()
            .position(|line| is_header(line))
            .map_or(lines.len(), |at| start + 1 + at);
        for line in &lines[start + 1..end] {
            moved.push(line.trim_end_matches('\n').to_owned());
        }
        while moved.last().is_some_and(|line| line.trim().is_empty()) {
            moved.pop();
        }
        for (at, line) in lines.iter().enumerate() {
            if !(start..end).contains(&at) {
                kept.push_str(line);
            }
        }
        notes.push(format!(
            "moved [plugins.claude-proxy.share] ({} lines) to [plugins.tools]",
            moved.len()
        ));
    } else {
        kept = text.to_owned();
    }
    if has_tools {
        bail!("It has [plugins.tools] and [plugins.claude-proxy.share]: merge them by hand");
    }
    if !kept.is_empty() && !kept.ends_with('\n') {
        kept.push('\n');
    }
    kept.push_str("\n[plugins.tools]\n");
    // The admin's sign-ins to HTTP servers are in Claude's credentials file.
    if let Some(credentials) = proxy
        .and_then(|proxy| proxy.get("credentials"))
        .and_then(toml::Value::as_str)
    {
        kept.push_str(&format!(
            "credentials = {}\n",
            toml::Value::String(credentials.to_owned())
        ));
        notes.push("took the Claude proxy's credentials path for sign-ins".into());
    }
    for line in &moved {
        kept.push_str(line);
        kept.push('\n');
    }
    notes.push("added [plugins.tools]".into());
    // What it wrote must parse, with the rest as it was.
    let after: toml::Table = toml::from_str(&kept).context("The result does not parse")?;
    let mut before = table.clone();
    if let Some(toml::Value::Table(plugins)) = before.get_mut("plugins")
        && let Some(toml::Value::Table(proxy)) = plugins.get_mut("claude-proxy")
    {
        proxy.remove("share");
    }
    let mut compared = after.clone();
    if let Some(toml::Value::Table(plugins)) = compared.get_mut("plugins") {
        plugins.remove("tools");
    }
    if before != compared {
        bail!("The rest of it would change: migrate it by hand");
    }
    Ok(Some((kept, notes)))
}

/// Writes `path` whole through a temporary file beside it, its mode kept,
/// after a copy of what it held (`PATH.before-tools`, once).
fn write_config(path: &Path, text: &str) -> Result<()> {
    let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
    let backup = PathBuf::from(format!("{}.before-tools", path.display()));
    if !backup.exists() {
        std::fs::copy(path, &backup)?;
        std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600))?;
    }
    let temporary = PathBuf::from(format!("{}.tools-tmp", path.display()));
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    file.write_all(text.as_bytes())?;
    drop(file);
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn config(path: &Path, what: &str, dry_run: bool, report: &mut Report) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    match migrate_text(&text) {
        Ok(None) => report.say(format!("{what} ({}): nothing to change", path.display())),
        Ok(Some((after, notes))) => {
            let verb = if dry_run { "would change" } else { "changed" };
            report.say(format!(
                "{what} ({}): {verb}: {}",
                path.display(),
                notes.join("; ")
            ));
            if dry_run {
                return;
            }
            if let Err(error) = write_config(path, &after) {
                report.say(format!("{what} ({}): FAILED: {error:#}", path.display()));
            }
        }
        Err(error) => report.say(format!(
            "{what} ({}): LEFT AS IS: {error:#}",
            path.display()
        )),
    }
}

/// The old per-server bridge sockets in `dir`'s `shared/mcp`: everything
/// but the gateway's.
fn stale_sockets(dir: &Path) -> Vec<PathBuf> {
    let gateway = dir.join(vendetta_tools::share::deliver::socket(
        vendetta_tools::gateway::SERVER,
    ));
    std::fs::read_dir(dir.join("shared/mcp"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_socket()))
        .map(|entry| entry.path())
        .filter(|path| *path != gateway)
        .collect()
}

/// Every target folder on this worker: its sandboxes', its people's
/// sandboxes', and its own agents'.
fn target_folders(state: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for sandbox in std::fs::read_dir(state.join("sandboxes"))
        .into_iter()
        .flatten()
        .flatten()
    {
        folders.push(sandbox.path().join("claude"));
    }
    for person in std::fs::read_dir(state.join("people"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for sandbox in std::fs::read_dir(person.path().join("targets/sandboxes"))
            .into_iter()
            .flatten()
            .flatten()
        {
            folders.push(sandbox.path());
        }
    }
    folders.push(state.join("coordinator/proxies"));
    folders
}

fn sockets(state: &Path, dry_run: bool, report: &mut Report) {
    let mut stale = Vec::new();
    for folder in target_folders(state) {
        stale.extend(stale_sockets(&folder));
    }
    if stale.is_empty() {
        report.say("target folders: no old bridge sockets".into());
        return;
    }
    let verb = if dry_run { "would remove" } else { "removed" };
    report.say(format!(
        "target folders: {verb} {} old bridge sockets",
        stale.len()
    ));
    if !dry_run {
        for path in stale {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn store(state: &Path, report: &mut Report) {
    match crate::people::sharing::store::read(state) {
        Ok(store) => {
            let tools = store
                .entries
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.what,
                        crate::people::sharing::What::Skill(_)
                            | crate::people::sharing::What::Mcp(_)
                    )
                })
                .count();
            report.say(format!(
                "sharing store: {} entries, {tools} skills and servers; their forms stay (mcp:NAME is every tool of NAME)",
                store.entries.len()
            ));
        }
        Err(error) => report.say(format!("sharing store: LEFT AS IS: {error:#}")),
    }
}

/// A worker's run: its config, each person's, its target folders, and a
/// look at its sharing store.
pub fn worker(config_path: Option<&Path>, dry_run: bool) -> Report {
    let mut report = Report::default();
    let state = vendetta_protocol::state_directory();
    let own = config_path
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::config::default_path);
    config(&own, "this worker's config", dry_run, &mut report);
    if !crate::people::person::is_person() {
        for person in std::fs::read_dir(state.join("people"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = person.file_name().to_string_lossy().into_owned();
            config(
                &crate::people::person::config_file(&person.path()),
                &format!("{name}'s config"),
                dry_run,
                &mut report,
            );
        }
        sockets(&state, dry_run, &mut report);
        store(&state, &mut report);
    }
    report
}

/// A coordinator's run: `coordinator.toml`, and its old shared deliveries.
pub fn coordinator(dry_run: bool) -> Report {
    let mut report = Report::default();
    config(
        &crate::coordinator::config_path(),
        "coordinator.toml",
        dry_run,
        &mut report,
    );
    let root = crate::coordinator::state_directory().join("p");
    let old: Vec<PathBuf> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join("shared"))
        .filter(|path| path.is_dir())
        .collect();
    if old.is_empty() {
        report.say("coordinator targets: no old shared folders".into());
    } else {
        let verb = if dry_run { "would remove" } else { "removed" };
        report.say(format!(
            "coordinator targets: {verb} {} old shared folders",
            old.len()
        ));
        if !dry_run {
            for path in old {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
    report
}

/// Keeps a run's lines in `<state>/tools/migrate.log`, and marks it done.
fn keep(state: &Path, report: &Report) -> Result<()> {
    let log = state.join(LOG);
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&log)?;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    for line in &report.lines {
        writeln!(file, "{now} {line}")?;
    }
    std::fs::write(state.join(MARKER), now.to_string())?;
    Ok(())
}

/// `vendetta tools migrate [--dry-run] [--coordinator]`.
pub fn command(config_path: Option<&Path>, dry_run: bool, coordinator_only: bool) -> Result<()> {
    let (report, state) = if coordinator_only {
        (coordinator(dry_run), crate::coordinator::state_directory())
    } else {
        (
            worker(config_path, dry_run),
            vendetta_protocol::state_directory(),
        )
    };
    for line in &report.lines {
        println!("{line}");
    }
    if dry_run {
        println!("Dry run: nothing changed.");
    } else {
        keep(&state, &report)?;
        println!("Kept in {}", state.join(LOG).display());
    }
    Ok(())
}

/// Whether the run is done for the install whose state is `state`.
pub(crate) fn done(state: &Path) -> bool {
    state.join(MARKER).exists()
}

/// Before a config is read (`crate::migrate::before_config`): the run, once.
pub(crate) fn on_start(config_path: Option<&Path>, coordinator_only: bool) {
    let state = if coordinator_only {
        crate::coordinator::state_directory()
    } else {
        vendetta_protocol::state_directory()
    };
    if state.join(MARKER).exists() {
        return;
    }
    // Only an install from before: a fresh one has nothing to move, and
    // a proxy added later is the owner's to set up.
    let earlier = if coordinator_only {
        state.join("p").is_dir()
    } else {
        state.join("claude-proxy.json").exists() || state.join("claude-proxy").is_dir()
    };
    if !earlier {
        let _ = keep(&state, &Report::default());
        return;
    }
    let report = if coordinator_only {
        coordinator(false)
    } else {
        worker(config_path, false)
    };
    for line in &report.lines {
        eprintln!("Tools migration: {line}");
    }
    if let Err(error) = keep(&state, &report) {
        eprintln!("Tools migration: keeping its log: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER_SHAPED: &str = r#"# The owner's worker
[tmux]
socket = "default"

[plugins.claude-proxy]

[plugins.git-proxy.hosts."git.example.dev"]
username = "you"
token = { command = ["pass-cli-agent", "item", "view"] }  # kept as is
"#;

    #[test]
    fn a_config_that_ran_the_proxy_gains_the_tools_table_and_keeps_every_other_byte() {
        let (after, notes) = migrate_text(OWNER_SHAPED).unwrap().unwrap();
        assert!(after.starts_with(OWNER_SHAPED), "{after}");
        assert_eq!(&after[OWNER_SHAPED.len()..], "\n[plugins.tools]\n");
        assert_eq!(notes, ["added [plugins.tools]"]);
        // Again: nothing.
        assert!(migrate_text(&after).unwrap().is_none());
    }

    #[test]
    fn the_share_table_moves_with_the_credentials_path() {
        let text = "[plugins.claude-proxy]\ncredentials = \"/x/creds.json\"\nclaude = \"/bin/false\"\n\n[plugins.claude-proxy.share]\nclaude_dir = \"/a\"\nreviewed = [\n  \"s/f.md:abc\",\n]\n\n[people]\nmaster = false\n";
        let (after, _) = migrate_text(text).unwrap().unwrap();
        assert_eq!(
            after,
            "[plugins.claude-proxy]\ncredentials = \"/x/creds.json\"\nclaude = \"/bin/false\"\n\n[people]\nmaster = false\n\n[plugins.tools]\ncredentials = \"/x/creds.json\"\nclaude_dir = \"/a\"\nreviewed = [\n  \"s/f.md:abc\",\n]\n"
        );
        assert!(migrate_text(&after).unwrap().is_none());
    }

    #[test]
    fn what_it_cannot_move_safely_is_left_for_the_owner() {
        for text in [
            "[plugins.claude-proxy]\nshare = { claude_dir = \"/a\" }\n",
            "[plugins.tools]\n[plugins.claude-proxy]\n[plugins.claude-proxy.share]\nclaude_dir = \"/a\"\n",
        ] {
            assert!(migrate_text(text).is_err(), "{text}");
        }
        // No proxy, or one turned off: nothing to do.
        assert!(migrate_text("[tmux]\nsocket = \"x\"\n").unwrap().is_none());
        assert!(
            migrate_text("[plugins.claude-proxy]\nenabled = false\n")
                .unwrap()
                .is_none()
        );
    }
}
