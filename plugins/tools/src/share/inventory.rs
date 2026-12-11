//! The admin's skills and MCP servers, read as the admin: names, descriptions,
//! and states leave this module for the worker; a server's definition
//! (command, args, env, URL, headers) stays in memory here, for the bridge.
use super::scan;
use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Skills every instance installs itself, and the admin's claude.ai ones.
const NOT_LISTED: [&str; 5] = [
    "vendetta",
    "vendetta-teams",
    "vendetta-pages",
    "vendetta-alerts",
    "synced",
];
/// A skill at most this large, in bytes and files, is shared.
pub const MAX_SKILL_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_SKILL_FILES: usize = 4000;
/// Descriptions are cut to this many characters.
const DESCRIPTION: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    Refused,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Refused => "refused",
        }
    }
}

/// One file of a skill: its path inside the skill, whether it runs, and its digest.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub relative: PathBuf,
    pub executable: bool,
    pub source: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub source: String,
    pub state: State,
    pub reason: Option<String>,
    /// The content's digest: the copy's name and what tells a change.
    pub hash: String,
    pub files: Vec<File>,
    /// Folders, empty ones included, inside the skill.
    pub folders: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    Http,
    Sse,
}

impl Transport {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Server {
    pub name: String,
    pub transport: Transport,
    pub source: String,
    pub state: State,
    pub reason: Option<String>,
    /// The definition, with `${VAR}` expanded: never leaves this plugin.
    pub definition: Value,
    /// For a plugin's server, its folder (`CLAUDE_PLUGIN_ROOT`).
    pub root: Option<PathBuf>,
    pub hash: String,
}

#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub skills: BTreeMap<String, Skill>,
    pub servers: BTreeMap<String, Server>,
}

impl Inventory {
    /// What the worker gets: names, descriptions, states, and reasons.
    pub fn report(&self) -> Value {
        json!({
            "skills": self.skills.values().map(|skill| json!({
                "id": skill.name, "name": skill.name, "description": skill.description,
                "source": skill.source, "state": skill.state.name(), "reason": skill.reason,
            })).collect::<Vec<_>>(),
            "mcp": self.servers.values().map(|server| json!({
                "id": server.name, "name": server.name, "transport": server.transport.name(),
                "source": server.source, "state": server.state.name(), "reason": server.reason,
            })).collect::<Vec<_>>(),
        })
    }
}

/// Where the admin's skills and servers are read from.
#[derive(Clone, Debug)]
pub struct Paths {
    pub claude_dir: PathBuf,
    pub agents_dir: PathBuf,
    pub claude_json: PathBuf,
    /// `skill/relative/path:sha256` the admin cleared after the scan flagged it.
    pub reviewed: Vec<String>,
}

/// A skill folder's look without its contents: each entry's path, size,
/// mode, and change time. Unchanged, the last reading stands.
type Fingerprint = Vec<(PathBuf, u64, u32, i64, i64)>;

#[derive(Default)]
pub struct Reader {
    skills: HashMap<PathBuf, (Fingerprint, Skill)>,
    /// Each JSON file as it last parsed: one caught half-written (an editor's
    /// or Claude's own save) reads as it was, never as empty.
    json: HashMap<PathBuf, Value>,
}

impl Reader {
    /// A JSON file: none when it is not there; as it last parsed when it is
    /// there but does not parse now.
    fn json(&mut self, path: &Path) -> Option<Value> {
        match std::fs::read(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.json.remove(path);
                None
            }
            Err(_) => self.json.get(path).cloned(),
            Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
                Ok(value) => {
                    self.json.insert(path.to_path_buf(), value.clone());
                    Some(value)
                }
                Err(_) => self.json.get(path).cloned(),
            },
        }
    }
}

impl Reader {
    /// Reads everything again, reusing each skill whose folder looks the same.
    pub fn read(&mut self, paths: &Paths) -> Inventory {
        let mut inventory = Inventory::default();
        let mut seen = HashMap::new();
        let plugins = self.enabled_plugins(paths);
        for (folder, source) in skill_sources(paths, &plugins) {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.')
                    || NOT_LISTED.contains(&name.as_str())
                    || inventory.skills.contains_key(&name)
                    || !valid_name(&name)
                {
                    continue;
                }
                // The top-level link is followed; a dangling one is left out.
                let Ok(root) = std::fs::canonicalize(entry.path()) else {
                    continue;
                };
                if !root.join("SKILL.md").is_file() {
                    continue;
                }
                let Ok(fingerprint) = fingerprint(&root) else {
                    continue;
                };
                let skill = match self.skills.get(&root) {
                    Some((known, skill)) if *known == fingerprint && skill.name == name => Skill {
                        source: source.clone(),
                        ..skill.clone()
                    },
                    _ => read_skill(&name, &source, &root, &paths.reviewed),
                };
                seen.insert(root, (fingerprint, skill.clone()));
                inventory.skills.insert(name, skill);
            }
        }
        self.skills = seen;
        inventory.servers = self.servers(paths, &plugins);
        inventory
    }

    /// Enabled installed plugins and their folders.
    fn enabled_plugins(&mut self, paths: &Paths) -> Vec<(String, PathBuf)> {
        let enabled = self
            .json(&paths.claude_dir.join("settings.json"))
            .and_then(|settings| settings["enabledPlugins"].as_object().cloned())
            .unwrap_or_default();
        let installed = self
            .json(&paths.claude_dir.join("plugins/installed_plugins.json"))
            .and_then(|installed| installed["plugins"].as_object().cloned())
            .unwrap_or_default();
        installed
            .into_iter()
            .filter(|(key, _)| enabled.get(key) == Some(&Value::Bool(true)))
            .filter_map(|(key, installs)| {
                let root = installs
                    .as_array()?
                    .iter()
                    .find_map(|install| install["installPath"].as_str())?;
                let name = key.split('@').next()?.to_owned();
                Some((name, PathBuf::from(root)))
            })
            .collect()
    }

    /// The admin's user-scope servers, then enabled plugins' servers.
    fn servers(
        &mut self,
        paths: &Paths,
        plugins: &[(String, PathBuf)],
    ) -> BTreeMap<String, Server> {
        let mut servers = BTreeMap::new();
        let user = self
            .json(&paths.claude_json)
            .and_then(|config| config["mcpServers"].as_object().cloned())
            .unwrap_or_default();
        for (name, definition) in user {
            if let Some(server) = server(&name, &definition, "user", None) {
                servers.entry(name).or_insert(server);
            }
        }
        for (plugin, root) in plugins {
            let Some(config) = self.json(&root.join(".mcp.json")) else {
                continue;
            };
            let map = config["mcpServers"]
                .as_object()
                .or(config.as_object())
                .cloned()
                .unwrap_or_default();
            for (name, definition) in map {
                if let Some(server) =
                    server(&name, &definition, &format!("plugin {plugin}"), Some(root))
                {
                    servers.entry(name).or_insert(server);
                }
            }
        }
        servers
    }
}

/// A skill or server name as it may appear in a folder or a JSON key.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.')
}

fn skill_sources(paths: &Paths, plugins: &[(String, PathBuf)]) -> Vec<(PathBuf, String)> {
    let mut sources = vec![
        (paths.claude_dir.join("skills"), "skills".to_owned()),
        (paths.agents_dir.join("skills"), "agents".to_owned()),
    ];
    for (plugin, root) in plugins {
        sources.push((root.join("skills"), format!("plugin {plugin}")));
    }
    sources
}

fn fingerprint(root: &Path) -> Result<Fingerprint> {
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let meta = std::fs::symlink_metadata(entry.path())?;
            if entry.file_name() == ".git" {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            }
            entries.push((
                entry.path(),
                meta.len(),
                meta.mode(),
                meta.mtime(),
                meta.mtime_nsec(),
            ));
            if entries.len() > MAX_SKILL_FILES * 2 {
                break;
            }
        }
    }
    entries.sort();
    Ok(entries)
}

fn refused(name: &str, source: &str, description: String, reason: String) -> Skill {
    Skill {
        name: name.to_owned(),
        description,
        source: source.to_owned(),
        state: State::Refused,
        reason: Some(reason),
        hash: String::new(),
        files: Vec::new(),
        folders: Vec::new(),
    }
}

/// Reads one skill whole: its files, the scan, and its digest.
pub fn read_skill(name: &str, source: &str, root: &Path, reviewed: &[String]) -> Skill {
    let description = std::fs::read_to_string(root.join("SKILL.md"))
        .map(|text| description(&text))
        .unwrap_or_default();
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut bytes = 0u64;
    let mut stack = vec![PathBuf::new()];
    let mut digest = Sha256::new();
    while let Some(relative) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&relative)) else {
            return refused(
                name,
                source,
                description,
                "A folder in it cannot be read".into(),
            );
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if entry.file_name() == ".git" {
                continue;
            }
            let path = relative.join(entry.file_name());
            let shown = format!("{name}/{}", path.display());
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                return refused(name, source, description, format!("{shown} cannot be read"));
            };
            // A link inside the skill is followed only to a place inside it.
            let (target, meta) = if meta.file_type().is_symlink() {
                match std::fs::canonicalize(entry.path()) {
                    Ok(target) if target.starts_with(root) => {
                        let Ok(meta) = std::fs::metadata(&target) else {
                            return refused(
                                name,
                                source,
                                description,
                                format!("{shown} cannot be read"),
                            );
                        };
                        (target, meta)
                    }
                    _ => {
                        return refused(
                            name,
                            source,
                            description,
                            format!("{shown} links outside the skill"),
                        );
                    }
                }
            } else {
                (entry.path(), meta)
            };
            if meta.is_dir() {
                folders.push(path.clone());
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                return refused(
                    name,
                    source,
                    description,
                    format!("{shown} is not a plain file"),
                );
            }
            if let Some(reason) = scan::named(&path) {
                return refused(name, source, description, format!("{shown} {reason}"));
            }
            bytes += meta.len();
            if bytes > MAX_SKILL_BYTES || files.len() >= MAX_SKILL_FILES {
                return refused(
                    name,
                    source,
                    description,
                    "It is larger than 32 MiB or 4,000 files".into(),
                );
            }
            let Ok(content) = std::fs::read(&target) else {
                return refused(name, source, description, format!("{shown} cannot be read"));
            };
            let file_hash = hex(&Sha256::digest(&content));
            if scan::secret_shaped(&content)
                && !reviewed
                    .iter()
                    .any(|entry| *entry == format!("{shown}:{file_hash}"))
            {
                return refused(
                    name,
                    source,
                    description,
                    format!("{shown} looks like it holds a secret"),
                );
            }
            let executable = meta.permissions().mode() & 0o111 != 0;
            digest.update(path.as_os_str().as_encoded_bytes());
            digest.update([0, u8::from(executable)]);
            digest.update(file_hash.as_bytes());
            files.push(File {
                relative: path,
                executable,
                source: target,
            });
        }
    }
    folders.sort();
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Skill {
        name: name.to_owned(),
        description,
        source: source.to_owned(),
        state: State::Ok,
        reason: None,
        hash: hex(&digest.finalize())[..16].to_owned(),
        files,
        folders,
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The `description` of a SKILL.md's front matter, on one line.
pub fn description(text: &str) -> String {
    let Some(front) = text
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---"))
        .map(|(front, _)| front)
    else {
        return String::new();
    };
    let lines: Vec<&str> = front.lines().collect();
    let Some(index) = lines
        .iter()
        .position(|line| line.starts_with("description:"))
    else {
        return String::new();
    };
    let first = lines[index]["description:".len()..].trim();
    let mut text = if first.is_empty() || first.starts_with('|') || first.starts_with('>') {
        lines[index + 1..]
            .iter()
            .take_while(|line| line.starts_with(' ') || line.starts_with('\t') || line.is_empty())
            .map(|line| line.trim())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        first.to_owned()
    };
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            text = text[1..text.len() - 1].to_owned();
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(DESCRIPTION) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

pub fn server(name: &str, definition: &Value, source: &str, root: Option<&Path>) -> Option<Server> {
    if !valid_name(name) || !definition.is_object() {
        return None;
    }
    let mut definition = definition.clone();
    expand(&mut definition, root);
    let transport = match definition["type"].as_str() {
        None | Some("stdio") if definition["command"].is_string() => Transport::Stdio,
        Some("http") | Some("streamable-http") => Transport::Http,
        Some("sse") => Transport::Sse,
        None if definition["url"].is_string() => Transport::Http,
        _ => return None,
    };
    let (state, reason) = match transport {
        Transport::Sse => (
            State::Refused,
            Some("It uses the old SSE transport, which can't be shared".to_owned()),
        ),
        _ => (State::Ok, None),
    };
    let hash = hex(&Sha256::digest(definition.to_string().as_bytes()))[..16].to_owned();
    Some(Server {
        name: name.to_owned(),
        transport,
        source: source.to_owned(),
        state,
        reason,
        definition,
        root: root.map(Path::to_path_buf),
        hash,
    })
}

/// `${VAR}` and `${VAR:-default}` in every string, as Claude expands them;
/// `${CLAUDE_PLUGIN_ROOT}` is a plugin's folder. An unset `${VAR}` with no
/// default stays as written, as in Claude: the server may expand it itself
/// from its own environment (`pass-cli run`, `mcp-remote`'s headers).
fn expand(value: &mut Value, root: Option<&Path>) {
    match value {
        Value::String(text) => *text = expand_text(text, root),
        Value::Array(items) => items.iter_mut().for_each(|item| expand(item, root)),
        Value::Object(map) => map.values_mut().for_each(|item| expand(item, root)),
        _ => {}
    }
}

pub fn expand_text(text: &str, root: Option<&Path>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &rest[start + 2..start + end];
        let (variable, default) = match inner.split_once(":-") {
            Some((variable, default)) => (variable, Some(default)),
            None => (inner, None),
        };
        let value = if variable == "CLAUDE_PLUGIN_ROOT" {
            root.map(|root| root.display().to_string())
        } else {
            std::env::var(variable).ok()
        };
        match value.or(default.map(str::to_owned)) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + end + 1]),
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// A stdio server's environment, its own over the plugin's.
pub fn environment(definition: &Value) -> Map<String, Value> {
    definition["env"].as_object().cloned().unwrap_or_default()
}

/// The modification time of a file, for cheap change checks.
pub fn mtime(path: &Path) -> Option<u128> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|time| time.as_nanos())
}

pub fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&std::fs::read(path)?).with_context(|| format!("{}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &Path) -> Paths {
        Paths {
            claude_dir: root.join("claude"),
            agents_dir: root.join("agents"),
            claude_json: root.join("claude.json"),
            reviewed: Vec::new(),
        }
    }

    fn skill(folder: &Path, name: &str, description: &str) {
        std::fs::create_dir_all(folder.join(name)).unwrap();
        std::fs::write(
            folder.join(name).join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\nbody\n"),
        )
        .unwrap();
    }

    #[test]
    fn skills_are_read_by_name_with_links_followed_and_ours_left_out() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        let agents = root.path().join("agents/skills");
        let claude = root.path().join("claude/skills");
        std::fs::create_dir_all(&claude).unwrap();
        skill(&agents, "linked", "From agents");
        skill(&agents, "only-agents", "\"Quoted\"");
        skill(&claude, "vendetta", "Ours");
        skill(&claude, "plain", "Plain");
        std::os::unix::fs::symlink(agents.join("linked"), claude.join("linked")).unwrap();
        std::os::unix::fs::symlink(root.path().join("gone"), claude.join("dangling")).unwrap();
        let inventory = Reader::default().read(&paths);
        let names: Vec<&str> = inventory.skills.keys().map(String::as_str).collect();
        assert_eq!(names, ["linked", "only-agents", "plain"]);
        assert_eq!(inventory.skills["linked"].source, "skills");
        assert_eq!(inventory.skills["only-agents"].description, "Quoted");
        assert_eq!(inventory.skills["plain"].state, State::Ok);
    }

    #[test]
    fn a_secret_shaped_file_or_an_outside_link_refuses_the_skill_until_reviewed() {
        let root = tempfile::tempdir().unwrap();
        let mut paths = paths(root.path());
        let claude = root.path().join("claude/skills");
        skill(&claude, "leaky", "Leaky");
        let token = format!("ghp_{}", "a".repeat(36));
        std::fs::write(claude.join("leaky/notes.md"), format!("token: {token}\n")).unwrap();
        skill(&claude, "escape", "Escape");
        std::os::unix::fs::symlink("/etc/hostname", claude.join("escape/host")).unwrap();
        skill(&claude, "keys", "Keys");
        std::fs::write(claude.join("keys/.env"), "A=1").unwrap();
        let inventory = Reader::default().read(&paths);
        let leaky = &inventory.skills["leaky"];
        assert_eq!(leaky.state, State::Refused);
        let reason = leaky.reason.clone().unwrap();
        assert!(
            reason.contains("leaky/notes.md") && !reason.contains("ghp_"),
            "{reason}"
        );
        assert!(
            inventory.skills["escape"]
                .reason
                .as_ref()
                .unwrap()
                .contains("links outside")
        );
        assert!(
            inventory.skills["keys"]
                .reason
                .as_ref()
                .unwrap()
                .contains(".env")
        );
        let digest = hex(&Sha256::digest(format!("token: {token}\n").as_bytes()));
        paths.reviewed = vec![format!("leaky/notes.md:{digest}")];
        let inventory = Reader::default().read(&paths);
        assert_eq!(inventory.skills["leaky"].state, State::Ok);
    }

    #[test]
    fn a_changed_skill_gets_a_new_hash_and_an_unchanged_one_is_reused() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        let claude = root.path().join("claude/skills");
        skill(&claude, "a", "One");
        let mut reader = Reader::default();
        let first = reader.read(&paths).skills["a"].hash.clone();
        assert_eq!(reader.read(&paths).skills["a"].hash, first);
        let file = claude.join("a/SKILL.md");
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        skill(&claude, "a", "Two");
        // Dated past the first, whatever the file system's clock resolution.
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(before + std::time::Duration::from_secs(1))
            .unwrap();
        let second = reader.read(&paths);
        assert_ne!(second.skills["a"].hash, first);
        assert_eq!(second.skills["a"].description, "Two");
    }

    #[test]
    fn a_config_caught_half_written_reads_as_it_was_and_a_removed_one_as_gone() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        let mut reader = Reader::default();
        std::fs::write(
            &paths.claude_json,
            json!({"mcpServers": {"gate": {"command": "/bin/gate"}}}).to_string(),
        )
        .unwrap();
        assert!(reader.read(&paths).servers.contains_key("gate"));
        std::fs::write(&paths.claude_json, "{\"mcpServers\": {\"ga").unwrap();
        assert!(reader.read(&paths).servers.contains_key("gate"));
        std::fs::write(&paths.claude_json, json!({"mcpServers": {}}).to_string()).unwrap();
        assert!(reader.read(&paths).servers.is_empty());
        std::fs::write(
            &paths.claude_json,
            json!({"mcpServers": {"gate": {"command": "/bin/gate"}}}).to_string(),
        )
        .unwrap();
        assert!(reader.read(&paths).servers.contains_key("gate"));
        std::fs::remove_file(&paths.claude_json).unwrap();
        assert!(reader.read(&paths).servers.is_empty());
    }

    #[test]
    fn servers_report_names_and_transports_only() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        // SAFETY: tests in this module do not read this variable concurrently.
        unsafe { std::env::set_var("VENDETTA_SHARE_TEST_TOKEN", "S3CRET-VALUE") };
        std::fs::write(
            &paths.claude_json,
            json!({"mcpServers": {
                "gate": {"command": "/bin/gate", "args": ["--key", "${VENDETTA_SHARE_TEST_TOKEN}", "--header", "Bearer ${VENDETTA_SHARE_TEST_UNSET}", "${VENDETTA_SHARE_TEST_UNSET:-fallback}"], "env": {"TOKEN": "S3CRET-ENV"}},
                "web": {"type": "http", "url": "http://127.0.0.1:9/mcp", "headers": {"Authorization": "Bearer S3CRET-HEADER"}},
                "old": {"type": "sse", "url": "http://127.0.0.1:9/sse"},
                "bad name": {"command": "x"},
            }})
            .to_string(),
        )
        .unwrap();
        let inventory = Reader::default().read(&paths);
        assert_eq!(
            inventory.servers["gate"].definition["args"][1],
            "S3CRET-VALUE"
        );
        assert_eq!(
            inventory.servers["gate"].definition["args"][3],
            "Bearer ${VENDETTA_SHARE_TEST_UNSET}"
        );
        assert_eq!(inventory.servers["gate"].definition["args"][4], "fallback");
        let report = inventory.report().to_string();
        for secret in ["S3CRET", "/bin/gate", "127.0.0.1", "Bearer"] {
            assert!(
                !report.contains(secret),
                "{secret} reached the report: {report}"
            );
        }
        assert_eq!(inventory.servers["web"].transport, Transport::Http);
        assert_eq!(inventory.servers["old"].state, State::Refused);
        assert!(!inventory.servers.contains_key("bad name"));
    }

    #[test]
    fn descriptions_fold_block_scalars() {
        assert_eq!(
            description("---\nname: x\ndescription: >\n  One\n  two\nother: y\n---\n"),
            "One two"
        );
        assert_eq!(description("no front matter"), "");
    }
}
