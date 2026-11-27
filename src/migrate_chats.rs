//! `vendetta migrate-chats`: the one-shot move of the "conversations" project and
//! the Master's past conversations into Chats. Delete this module after deploy.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use vendetta_protocol::CHATS;

const OLD_PROJECTS: [&str; 2] = ["conversations", "vendetta-master"];
const OLD_PROMPT: [&str; 2] = [
    "Conversations is the default project",
    "Each new conversation gets its own directory",
];
const NEW_PROMPT: [&str; 2] = [
    "Chats is Vendetta's own project for anything that is not a specific project task: generic questions, weather, advice, quick lookups, chat.",
    "Start each one with `vendetta agent create --name \"Short title\" --prompt -` (the prompt on stdin) and no --project or --cwd: Vendetta starts it in Chats, in a folder of its own.",
];

/// What `--repo` does with the conversations repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum RepoMode {
    /// Move the whole repository, `.git` included, to become the chats folder.
    Move,
    /// Move only its dated chat folders into the chats folder.
    Folders,
    /// Move nothing; only relabel the projects.
    Keep,
}

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Print what it would do and change nothing.
    #[arg(long)]
    dry_run: bool,
    #[arg(long, value_enum, default_value = "move")]
    repo: RepoMode,
}

/// Every location the migration reads or writes.
pub(crate) struct Paths {
    pub state: PathBuf,
    pub chats: PathBuf,
    pub master: PathBuf,
    pub conversations: PathBuf,
    pub claude: PathBuf,
    pub config: PathBuf,
    pub prompt: PathBuf,
}

impl Paths {
    fn from_env(config: Option<PathBuf>) -> Self {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let (config, _) = vendetta_protocol::config_path(config);
        let prompt = config
            .parent()
            .map_or_else(|| home.join(".config/vendetta"), Path::to_path_buf)
            .join("master-prompt.md");
        Self {
            state: vendetta_protocol::state_directory(),
            chats: vendetta_protocol::chats_directory(),
            master: vendetta_protocol::master_directory(),
            conversations: home.join("projects/conversations"),
            claude: home.join(".claude/projects"),
            config,
            prompt,
        }
    }
}

/// What must hold before anything is written.
pub(crate) trait Checks {
    /// Whether the worker's control socket answers.
    fn worker_answers(&self) -> bool;
    /// Live processes whose cwd is in one of `folders`, described.
    fn live_in(&self, folders: &[&Path]) -> Vec<String>;
}

struct System;

impl Checks for System {
    fn worker_answers(&self) -> bool {
        vendetta_protocol::socket_path()
            .is_ok_and(|path| std::os::unix::net::UnixStream::connect(path).is_ok())
    }

    fn live_in(&self, folders: &[&Path]) -> Vec<String> {
        let own = std::process::id().to_string();
        let mut found = Vec::new();
        let Ok(entries) = fs::read_dir("/proc") else {
            return found;
        };
        for entry in entries.flatten() {
            let pid = entry.file_name().to_string_lossy().into_owned();
            if pid == own || !pid.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            let Ok(cwd) = fs::read_link(entry.path().join("cwd")) else {
                continue;
            };
            if folders.iter().any(|folder| cwd.starts_with(folder)) {
                let name = fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
                found.push(format!("{pid} {} in {}", name.trim(), cwd.display()));
            }
        }
        found
    }
}

pub(crate) fn command(config: Option<PathBuf>, args: Args) -> Result<()> {
    let paths = Paths::from_env(config);
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    run(
        &paths,
        args.repo,
        args.dry_run,
        &stamp,
        &System,
        &mut std::io::stdout(),
    )
    .map(|_| ())
}

/// A directory moved whole.
#[derive(Debug)]
struct Move {
    from: PathBuf,
    to: PathBuf,
}

/// A file rewritten in place: `path` is where it is now, `to` where it ends up
/// once its folder moved.
struct Edit {
    path: PathBuf,
    to: PathBuf,
    contents: Vec<u8>,
    changes: usize,
}

/// Old folder to new folder, longest first, for every cwd under a moved folder.
struct PathMap(Vec<(PathBuf, PathBuf)>);

impl PathMap {
    fn map(&self, path: &str) -> Option<String> {
        let path = Path::new(path);
        self.0.iter().find_map(|(old, new)| {
            let rest = path.strip_prefix(old).ok()?;
            let mapped = if rest.as_os_str().is_empty() {
                new.clone()
            } else {
                new.join(rest)
            };
            Some(mapped.to_string_lossy().into_owned())
        })
    }

    /// Transcript paths follow their Claude folder's rename.
    fn map_transcript(&self, claude: &Path, path: &str) -> Option<String> {
        let rest = Path::new(path).strip_prefix(claude).ok()?;
        let mut parts = rest.components();
        let folder = parts.next()?.as_os_str().to_str()?;
        let renamed = self.0.iter().find_map(|(old, new)| {
            let old = escape(old);
            let tail = folder.strip_prefix(&old)?;
            (tail.is_empty() || tail.starts_with('-')).then(|| format!("{}{tail}", escape(new)))
        })?;
        Some(
            claude
                .join(renamed)
                .join(parts.as_path())
                .to_string_lossy()
                .into_owned(),
        )
    }

    /// A stored path's new value: a cwd under a moved folder, or a transcript
    /// in a renamed Claude folder.
    fn rewrite(&self, claude: &Path, path: &str) -> Option<String> {
        self.map(path)
            .or_else(|| self.map_transcript(claude, path))
            .filter(|new| new != path)
    }
}

/// How Claude names a cwd's transcript folder: every character but ASCII
/// letters and digits becomes `-`.
fn escape(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn dated(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 11
        && bytes[..10]
            .iter()
            .enumerate()
            .all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            })
        && bytes[10] == b'-'
}

fn dated_folders(root: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    if !root.is_dir() {
        return Ok(names);
    }
    for entry in fs::read_dir(root).with_context(|| format!("Read {}", root.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if dated(&name) && entry.file_type()?.is_dir() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn non_empty(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

/// The repository step: which folders move, and the cwd map they imply.
/// Moves already made still map, so a rerun finishes what one started.
fn repo_step(paths: &Paths, mode: RepoMode) -> Result<(Vec<Move>, PathMap)> {
    let mut moves = Vec::new();
    let mut map = Vec::new();
    match mode {
        RepoMode::Keep => {}
        RepoMode::Move => {
            map.push((paths.conversations.clone(), paths.chats.clone()));
            if paths.conversations.is_dir() {
                ensure!(
                    !non_empty(&paths.chats),
                    "{} exists and is not empty: use --repo folders or keep",
                    paths.chats.display()
                );
                moves.push(Move {
                    from: paths.conversations.clone(),
                    to: paths.chats.clone(),
                });
            }
        }
        RepoMode::Folders => {
            let pending = dated_folders(&paths.conversations)?;
            let names: BTreeSet<String> = pending
                .iter()
                .cloned()
                .chain(dated_folders(&paths.chats)?)
                .collect();
            for name in &names {
                map.push((paths.conversations.join(name), paths.chats.join(name)));
            }
            for name in pending {
                let to = paths.chats.join(&name);
                ensure!(!to.exists(), "{} already exists", to.display());
                moves.push(Move {
                    from: paths.conversations.join(name),
                    to,
                });
            }
        }
    }
    map.sort_by_key(|(old, _)| std::cmp::Reverse(old.as_os_str().len()));
    Ok((moves, PathMap(map)))
}

/// Claude's transcript folders to rename: those whose cwd moves. A folder's
/// cwd is the one among its records' cwds (or their moved form, after a
/// partial run) that Claude's escape turns into its name.
fn claude_renames(paths: &Paths, map: &PathMap) -> Result<Vec<Move>> {
    let mut renames = Vec::new();
    if map.0.is_empty() || !paths.claude.is_dir() {
        return Ok(renames);
    }
    for entry in fs::read_dir(&paths.claude)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_dir()
            || !map.0.iter().any(|(old, _)| name.starts_with(&escape(old)))
        {
            continue;
        }
        let mut cwds = BTreeSet::new();
        for file in jsonl_files(&entry.path())? {
            collect_cwds(&file, &mut cwds)?;
        }
        let Some(cwd) = cwds.iter().find(|cwd| escape(Path::new(cwd)) == name) else {
            continue;
        };
        if let Some(new) = map.map(cwd) {
            let to = paths.claude.join(escape(Path::new(&new)));
            ensure!(
                !to.exists(),
                "Both {} and {} exist",
                entry.path().display(),
                to.display()
            );
            renames.push(Move {
                from: entry.path(),
                to,
            });
        }
    }
    renames.sort_by(|a, b| a.from.cmp(&b.from));
    Ok(renames)
}

fn jsonl_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("Read {}", dir.display()))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "jsonl") {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

fn collect_cwds(file: &Path, cwds: &mut BTreeSet<String>) -> Result<()> {
    let raw = fs::read(file).with_context(|| format!("Read {}", file.display()))?;
    for line in raw.split(|byte| *byte == b'\n') {
        if let Ok(Value::Object(record)) = serde_json::from_slice::<Value>(line)
            && let Some(Value::String(cwd)) = record.get("cwd")
        {
            cwds.insert(cwd.clone());
        }
    }
    Ok(())
}

/// Each `"cwd":"…"` in `line` that maps, replaced in place, leaving the rest of
/// the record byte for byte.
fn rewrite_cwds(line: &str, map: &PathMap) -> (String, usize) {
    const KEY: &str = "\"cwd\":";
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut changes = 0;
    while let Some(at) = rest.find(KEY) {
        let (head, tail) = rest.split_at(at + KEY.len());
        out.push_str(head);
        rest = tail;
        let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let Some(Ok(cwd)) = stream.next() else {
            continue;
        };
        let used = stream.byte_offset();
        match map.map(&cwd).filter(|new| *new != cwd) {
            Some(new) => {
                out.push_str(&serde_json::to_string(&new).expect("a string serializes"));
                changes += 1;
            }
            None => out.push_str(&rest[..used]),
        }
        rest = &rest[used..];
    }
    out.push_str(rest);
    (out, changes)
}

/// Every transcript under a Claude folder whose name starts like a moved
/// folder's, with its records' cwds moved.
fn transcript_edits(paths: &Paths, map: &PathMap, renames: &[Move]) -> Result<Vec<Edit>> {
    let mut edits = Vec::new();
    if map.0.is_empty() || !paths.claude.is_dir() {
        return Ok(edits);
    }
    let prefixes: Vec<String> = map
        .0
        .iter()
        .flat_map(|(old, new)| [escape(old), escape(new)])
        .collect();
    let mut folders: Vec<PathBuf> = fs::read_dir(&paths.claude)?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && prefixes.iter().any(|prefix| name.starts_with(prefix))
        })
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    for folder in folders {
        let moved = renames.iter().find(|rename| rename.from == folder);
        for file in jsonl_files(&folder)? {
            let raw =
                fs::read_to_string(&file).with_context(|| format!("Read {}", file.display()))?;
            let mut contents = String::with_capacity(raw.len());
            let mut changes = 0;
            for line in raw.split_inclusive('\n') {
                let (line, count) = rewrite_cwds(line, map);
                contents.push_str(&line);
                changes += count;
            }
            if changes > 0 {
                let to = match moved {
                    Some(rename) => rename.to.join(file.strip_prefix(&folder)?),
                    None => file.clone(),
                };
                edits.push(Edit {
                    path: file,
                    to,
                    contents: contents.into_bytes(),
                    changes,
                });
            }
        }
    }
    Ok(edits)
}

/// The config without `[master] project`/`kept` and `[master.start] cwd`,
/// comments and order kept, and the number of settings removed.
fn edit_config(raw: &str) -> (String, usize) {
    let mut out = String::with_capacity(raw.len());
    let mut table = String::new();
    let mut skipping = false;
    let mut removed = 0;
    for line in raw.split_inclusive('\n') {
        let trimmed = line.trim();
        if skipping {
            if trimmed.starts_with(']') || trimmed.ends_with(']') {
                skipping = false;
            }
            continue;
        }
        if trimmed.starts_with('[') {
            table = trimmed
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or_default()
                .replace(' ', "");
        }
        let key = trimmed.split('=').next().unwrap_or_default().trim();
        let remove = trimmed.contains('=')
            && !trimmed.starts_with('#')
            && match table.as_str() {
                "master" => key == "project" || key == "kept",
                "master.start" => key == "cwd",
                _ => false,
            };
        if remove {
            removed += 1;
            let value = trimmed
                .split_once('=')
                .map_or("", |(_, value)| value)
                .trim();
            let value = value.split(" #").next().unwrap_or(value).trim();
            skipping = value.starts_with('[') && !value.ends_with(']');
            continue;
        }
        out.push_str(line);
    }
    (out, removed)
}

enum Prompt {
    Edited(String),
    Done,
    Missing,
}

fn edit_prompt(raw: &str) -> Prompt {
    if NEW_PROMPT
        .iter()
        .all(|line| raw.lines().any(|have| have == *line))
        && !raw
            .lines()
            .any(|line| OLD_PROMPT.iter().any(|old| line.starts_with(old)))
    {
        return Prompt::Done;
    }
    let found = |prefix: &str| raw.lines().filter(|line| line.starts_with(prefix)).count();
    if OLD_PROMPT.iter().any(|prefix| found(prefix) != 1) {
        return Prompt::Missing;
    }
    let mut out = String::with_capacity(raw.len());
    for line in raw.split_inclusive('\n') {
        let ending = &line[line.trim_end_matches(['\n', '\r']).len()..];
        if line.starts_with(OLD_PROMPT[0]) {
            out.push_str(NEW_PROMPT[0]);
            out.push_str(ending);
        } else if line.starts_with(OLD_PROMPT[1]) {
            out.push_str(NEW_PROMPT[1]);
            out.push_str(ending);
        } else {
            out.push_str(line);
        }
    }
    Prompt::Edited(out)
}

/// The prompt files: the owner's beside the config, and any Markdown file the
/// Master's start arguments name.
fn prompt_files(paths: &Paths, config: &crate::config::Config) -> Vec<PathBuf> {
    let mut files = vec![paths.prompt.clone()];
    if let Some(start) = &config.master.start {
        for arg in start.arguments.iter().chain(&start.command) {
            let value = arg.split_once('=').map_or(arg.as_str(), |(_, value)| value);
            let path = PathBuf::from(value);
            if path.is_absolute()
                && value.ends_with(".md")
                && path.is_file()
                && !files.contains(&path)
            {
                files.push(path);
            }
        }
    }
    files.into_iter().filter(|path| path.is_file()).collect()
}

/// Run the migration, printing the plan, then (without `dry_run`) the backup
/// and what changed. Returns the number of changes it made or would make.
pub(crate) fn run(
    paths: &Paths,
    mode: RepoMode,
    dry_run: bool,
    stamp: &str,
    checks: &dyn Checks,
    out: &mut dyn Write,
) -> Result<usize> {
    ensure!(
        !checks.worker_answers(),
        "The worker is running: stop it first (its control socket answers)"
    );
    let live = checks.live_in(&[&paths.conversations, &paths.master]);
    if !live.is_empty() {
        bail!(
            "Processes still run in the Chats folders; stop them first:\n  {}",
            live.join("\n  ")
        );
    }

    let (moves, map) = repo_step(paths, mode)?;
    let renames = claude_renames(paths, &map)?;
    let mut edits = transcript_edits(paths, &map, &renames)?;
    let mut notes = Vec::new();

    // The config, checked as the worker reads it before anything is written.
    let config = if paths.config.is_file() {
        let raw = fs::read_to_string(&paths.config)
            .with_context(|| format!("Read {}", paths.config.display()))?;
        let (edited, removed) = edit_config(&raw);
        let parsed = crate::config::Config::parse(&edited, &paths.config)
            .context("The edited config does not parse; nothing was changed")?;
        if removed > 0 {
            edits.push(Edit {
                path: paths.config.clone(),
                to: paths.config.clone(),
                contents: edited.into_bytes(),
                changes: removed,
            });
        }
        parsed
    } else {
        crate::config::Config::default()
    };
    for file in prompt_files(paths, &config) {
        let raw = fs::read_to_string(&file).with_context(|| format!("Read {}", file.display()))?;
        match edit_prompt(&raw) {
            Prompt::Edited(contents) => edits.push(Edit {
                path: file.clone(),
                to: file,
                contents: contents.into_bytes(),
                changes: 2,
            }),
            Prompt::Done => {}
            Prompt::Missing => notes.push(format!(
                "{}: the two Conversations lines were not found; left as it is",
                file.display()
            )),
        }
    }
    edits.extend(state::edits(paths, &map)?);

    let changes =
        moves.len() + renames.len() + edits.iter().map(|edit| edit.changes).sum::<usize>();
    let verb = if dry_run { "Would" } else { "Will" };
    let flag = clap::ValueEnum::to_possible_value(&mode).expect("every mode is listed");
    writeln!(out, "Chats migration (--repo {})", flag.get_name())?;
    for note in &notes {
        writeln!(out, "Note: {note}")?;
    }
    if changes == 0 {
        writeln!(out, "Nothing to change: already migrated.")?;
        return Ok(0);
    }
    for item in &moves {
        writeln!(
            out,
            "{verb} move {} -> {}",
            item.from.display(),
            item.to.display()
        )?;
    }
    for item in &renames {
        writeln!(
            out,
            "{verb} rename {} -> {}",
            item.from.display(),
            item.to.display()
        )?;
    }
    for edit in &edits {
        writeln!(
            out,
            "{verb} rewrite {} ({} changes)",
            edit.path.display(),
            edit.changes
        )?;
    }
    if dry_run {
        writeln!(out, "Dry run: nothing written.")?;
        return Ok(changes);
    }

    let backup = paths
        .state
        .join("recovery")
        .join(format!("chats-migration-{stamp}"));
    ensure!(!backup.exists(), "{} already exists", backup.display());
    for edit in &edits {
        let copy = backup.join(edit.path.strip_prefix("/").unwrap_or(&edit.path));
        fs::create_dir_all(copy.parent().expect("a file has a parent"))?;
        fs::copy(&edit.path, &copy).with_context(|| format!("Back up {}", edit.path.display()))?;
    }
    fs::create_dir_all(&backup)?;
    let mut log = String::new();
    for item in moves.iter().chain(&renames) {
        log.push_str(&format!("{}\t{}\n", item.from.display(), item.to.display()));
    }
    fs::write(backup.join("moves.tsv"), log)?;
    writeln!(out, "Backup: {}", backup.display())?;

    for item in &moves {
        if item.to.is_dir() {
            // An empty chats folder gives way to the repository.
            fs::remove_dir(&item.to)?;
        }
        fs::create_dir_all(item.to.parent().expect("a folder has a parent"))?;
        fs::rename(&item.from, &item.to)
            .with_context(|| format!("Move {} to {}", item.from.display(), item.to.display()))?;
    }
    for item in &renames {
        fs::rename(&item.from, &item.to)
            .with_context(|| format!("Rename {}", item.from.display()))?;
    }
    for edit in &edits {
        write_atomic(&edit.to, &edit.contents)?;
    }

    writeln!(out, "Changed:")?;
    for item in moves.iter().chain(&renames) {
        writeln!(out, "  {} (moved)", item.to.display())?;
    }
    let mut summary = BTreeMap::new();
    for edit in &edits {
        *summary.entry(edit.to.clone()).or_insert(0) += edit.changes;
    }
    for (path, count) in summary {
        writeln!(out, "  {}: {count}", path.display())?;
    }
    writeln!(out, "Backup kept in {}", backup.display())?;
    Ok(changes)
}

/// Replace `path` with `contents` through a temporary file and a rename,
/// keeping its mtime and permissions.
fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let metadata = fs::metadata(path).with_context(|| format!("Read {}", path.display()))?;
    let name = path.file_name().context("A file has a name")?;
    let temp = path.with_file_name(format!(".{}.migrate-chats", name.to_string_lossy()));
    {
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
                .with_context(|| format!("Create {}", temp.display()))?
        };
        file.write_all(contents)?;
        file.set_permissions(metadata.permissions())?;
        file.set_modified(metadata.modified()?)?;
        file.sync_all()?;
    }
    fs::rename(&temp, path).with_context(|| format!("Replace {}", path.display()))?;
    Ok(())
}

mod state;

#[cfg(test)]
mod tests;
