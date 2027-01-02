//! `vendetta-plugin.toml`, a published plugin's manifest (docs/plugins.md,
//! "Publishing a plugin"): what it is, how to run, build, or download it,
//! what it asks for, and the config table it starts with.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FILE: &str = "vendetta-plugin.toml";
/// The most a manifest may hold.
const MAX: u64 = 64 * 1024;

/// The roles a published plugin may take (docs/plugins.md, "Roles").
pub const ROLES: [(&str, &str); 6] = [
    ("exposes", "exposes your app and people beyond this host"),
    ("proxies", "lends your Claude login to sandboxes and people"),
    (
        "proxies_git",
        "lends your git login to sandboxes and people",
    ),
    ("shares_tools", "shares your skills and MCP servers"),
    ("serves_apps", "serves the apps in place of Vendetta's"),
    ("draws_pictures", "draws your conversations' pictures"),
];
/// The apps' slots it may add to (docs/dev/plugin-ui.md, "Slots").
const SLOTS: [&str; 5] = ["nav", "chat_menu", "connections", "new_project", "people"];
/// Table keys the core reads: a manifest's `config` never sets them.
use vendetta_protocol::shared_keys::PLUGIN_CORE_KEYS as RESERVED;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    /// Argv; an argument starting `./` is a path in the plugin's folder.
    pub command: Vec<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub host_only: bool,
    #[serde(default)]
    pub delivers_alerts: bool,
    #[serde(default)]
    pub live_keys: bool,
    #[serde(default)]
    pub harness: bool,
    /// Where it runs in a fleet: `once`, `every`, or `local`.
    #[serde(default)]
    pub runs: vendetta_plugins::Runs,
    /// With `runs = "once"`: the files that go along when it moves.
    #[serde(default)]
    pub state: Vec<String>,
    /// Services it serves (`set_services`).
    #[serde(default)]
    pub services: Vec<String>,
    /// Slots in the apps it adds to.
    #[serde(default)]
    pub slots: Vec<String>,
    /// Secrets it asks for, in words.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Its table's keys a coordinator may share with every joined worker,
    /// dotted below `[plugins.NAME]`; never one naming a program, path, file,
    /// folder, device, monitor, socket, or vault.
    #[serde(default)]
    pub shared: Vec<String>,
    #[serde(default)]
    pub commands: Vec<Command>,
    /// The table's settings it starts with.
    #[serde(default)]
    pub config: toml::Table,
    #[serde(default)]
    pub build: Option<Build>,
    /// Prebuilt files by platform (`linux-x86_64`, `macos-aarch64`).
    #[serde(default)]
    pub download: BTreeMap<String, Download>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Build {
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub linux: Option<OsBuild>,
    #[serde(default)]
    pub macos: Option<OsBuild>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OsBuild {
    pub command: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    /// Where it goes in the plugin's folder, as `command` names it.
    pub path: String,
}

/// This host's platform, as `download` names it.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

use vendetta_base::source::inside;

fn word_list(what: &str, items: &[String]) -> Result<()> {
    ensure!(items.len() <= 32, "{what}: at most 32");
    for item in items {
        ensure!(
            !item.trim().is_empty() && item.len() <= 200 && !item.contains(['\n', '\r']),
            "{what}: one line each, at most 200 characters"
        );
    }
    Ok(())
}

impl Manifest {
    pub fn read(folder: &std::path::Path) -> Result<Self> {
        let path = folder.join(FILE);
        let size = std::fs::metadata(&path)
            .with_context(|| format!("It has no {FILE}"))?
            .len();
        ensure!(size <= MAX, "Its {FILE} is over {MAX} bytes");
        Self::parse(&std::fs::read_to_string(&path)?)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(text).with_context(|| format!("Its {FILE}"))?;
        manifest.check()?;
        Ok(manifest)
    }

    fn check(&self) -> Result<()> {
        ensure!(
            vendetta_plugins::valid_name(&self.name),
            "name: lowercase letters, digits, and hyphens, up to 64"
        );
        ensure!(
            vendetta_plugins::shipped_manifest(&self.name).is_none(),
            "name: {} is a plugin Vendetta ships",
            self.name
        );
        word_list("version", std::slice::from_ref(&self.version))?;
        word_list("description", std::slice::from_ref(&self.description))?;
        ensure!(
            !self.command.is_empty() && !self.command[0].is_empty(),
            "command: a nonempty argv"
        );
        for arg in &self.command {
            ensure!(!arg.contains('\0'), "command: no NUL bytes");
            if arg.starts_with("./") {
                ensure!(inside(arg), "command: {arg} leaves the plugin's folder");
            }
        }
        for role in &self.roles {
            ensure!(
                ROLES.iter().any(|(name, _)| name == role),
                "roles: {role} is none of {}",
                ROLES.map(|(name, _)| name).join(", ")
            );
        }
        for slot in &self.slots {
            ensure!(
                SLOTS.contains(&slot.as_str()),
                "slots: {slot} is none of {}",
                SLOTS.join(", ")
            );
        }
        for service in &self.services {
            ensure!(
                vendetta_plugins::valid_name(service),
                "services: {service}: lowercase letters, digits, and hyphens"
            );
        }
        word_list("secrets", &self.secrets)?;
        ensure!(
            self.state.is_empty() || self.runs == vendetta_plugins::Runs::Once,
            "state: only with runs = \"once\""
        );
        ensure!(
            self.state.len() <= vendetta_plugins::MAX_STATE_FILES
                && self
                    .state
                    .iter()
                    .all(|file| vendetta_plugins::plain_name(file)),
            "state: at most {} file names, without paths or a leading dot",
            vendetta_plugins::MAX_STATE_FILES
        );
        ensure!(self.shared.len() <= 64, "shared: at most 64");
        for key in &self.shared {
            if let Some(why) = vendetta_protocol::shared_keys::undeclarable(key) {
                bail!("shared: {why}");
            }
        }
        for command in &self.commands {
            ensure!(
                vendetta_plugins::commands::valid_name(&command.name),
                "commands: {:?}: lowercase letters, digits, and hyphens",
                command.name
            );
            word_list("commands", std::slice::from_ref(&command.description))?;
        }
        for key in self.config.keys() {
            ensure!(
                !RESERVED.contains(&key.as_str()),
                "config: {key} is the core's, not the plugin's"
            );
        }
        if let Some(build) = &self.build {
            for argv in [
                build.command.as_ref(),
                build.linux.as_ref().map(|os| &os.command),
                build.macos.as_ref().map(|os| &os.command),
            ]
            .into_iter()
            .flatten()
            {
                ensure!(
                    !argv.is_empty() && argv.iter().all(|arg| !arg.contains('\0')),
                    "build: a nonempty argv"
                );
            }
        }
        for (platform, download) in &self.download {
            ensure!(
                platform
                    .split_once('-')
                    .is_some_and(|(os, arch)| !os.is_empty()
                        && !arch.is_empty()
                        && platform
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')),
                "download: {platform} is no OS-ARCH, such as linux-x86_64"
            );
            ensure!(
                download.url.starts_with("https://") && download.url.len() <= 2000,
                "download.{platform}.url: an https URL"
            );
            ensure!(
                download.sha256.len() == 64
                    && download.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "download.{platform}.sha256: 64 hex digits"
            );
            ensure!(
                inside(&download.path),
                "download.{platform}.path: a path in the plugin's folder"
            );
        }
        Ok(())
    }

    /// The build to run here: this OS's, else the common one.
    pub fn build_command(&self) -> Option<&Vec<String>> {
        let build = self.build.as_ref()?;
        let os = match std::env::consts::OS {
            "linux" => build.linux.as_ref(),
            "macos" => build.macos.as_ref(),
            _ => None,
        };
        os.map(|os| &os.command).or(build.command.as_ref())
    }

    /// The prebuilt file for this host, if it names one.
    pub fn download_here(&self) -> Option<&Download> {
        self.download.get(&platform())
    }

    /// What installing it asks for, one line each, as the owner confirms it.
    pub fn asks(&self) -> Vec<String> {
        let mut asks = vec![format!("Runs `{}` as you", shell_words(&self.command))];
        if let Some(download) = self.download_here() {
            asks.push(format!(
                "Downloads {} (sha256 {})",
                download.url,
                &download.sha256[..12]
            ));
        } else if let Some(build) = self.build_command() {
            asks.push(format!("Builds with `{}` as you", shell_words(build)));
        }
        for role in &self.roles {
            let what = ROLES
                .iter()
                .find(|(name, _)| name == role)
                .map_or("", |(_, what)| what);
            asks.push(format!("Role {role}: {what}"));
        }
        if self.harness {
            asks.push("Serves a harness: runs agents".into());
        }
        if self.delivers_alerts {
            asks.push("Delivers your alerts".into());
        }
        if self.host_only {
            asks.push("Works on this host's terminals or desktop".into());
        }
        if self.runs == vendetta_plugins::Runs::Once {
            asks.push("Runs on one computer for all of them".into());
        }
        if !self.state.is_empty() {
            asks.push(format!(
                "Takes along when it moves: {}",
                self.state.join(", ")
            ));
        }
        if !self.services.is_empty() {
            asks.push(format!("Serves: {}", self.services.join(", ")));
        }
        if !self.slots.is_empty() {
            asks.push(format!("Adds to the apps: {}", self.slots.join(", ")));
        }
        for secret in &self.secrets {
            asks.push(format!("Asks for a secret: {secret}"));
        }
        for command in &self.commands {
            asks.push(format!(
                "Adds `vendetta {}`: {}",
                command.name, command.description
            ));
        }
        asks
    }

    /// Its `[plugins.NAME]` table: off, its command in `folder`, its manifest
    /// keys, and its settings.
    pub fn table(&self, folder: &std::path::Path) -> Result<toml::Table> {
        let mut table = self.config.clone();
        table.insert("enabled".into(), false.into());
        let command: Vec<toml::Value> = self
            .command
            .iter()
            .map(|arg| match arg.strip_prefix("./") {
                Some(path) => folder.join(path).to_string_lossy().into_owned().into(),
                None => arg.clone().into(),
            })
            .collect();
        table.insert("command".into(), command.into());
        if self.runs != vendetta_plugins::Runs::Local {
            table.insert("runs".into(), toml::Value::try_from(self.runs)?);
        }
        for (key, on) in [
            ("host_only", self.host_only),
            ("delivers_alerts", self.delivers_alerts),
            ("live_keys", self.live_keys),
            ("harness", self.harness),
        ] {
            if on {
                table.insert(key.into(), true.into());
            }
        }
        for role in &self.roles {
            table.insert(role.clone(), true.into());
        }
        if !self.state.is_empty() {
            table.insert("state".into(), self.state.clone().into());
        }
        if !self.commands.is_empty() {
            let commands = toml::Value::try_from(&self.commands)?;
            table.insert("commands".into(), commands);
        }
        Ok(table)
    }
}

/// The keys of a table that the manifest writes, which an update replaces;
/// every other key is a setting the owner keeps.
pub fn manifest_key(key: &str) -> bool {
    RESERVED.contains(&key) && !["enabled", "source", "commit"].contains(&key)
}

use vendetta_base::install::shell_words;

/// Fails unless `sha256` is `bytes`'s.
pub fn check_digest(bytes: &[u8], sha256: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    let got: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !got.eq_ignore_ascii_case(sha256) {
        bail!("Its sha256 is {got}, not the {sha256} its manifest names");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
name = "notes"
version = "1.2.0"
description = "Your notes"
command = ["./target/release/notes", "--quiet"]
roles = ["exposes"]
services = ["notes"]
slots = ["nav"]
secrets = ["A Forgejo token"]
shared = ["theme", "sync.every"]
[[commands]]
name = "notes"
description = "Your notes"
args = ["cli"]
[config]
path = "~/notes"
[build]
command = ["cargo", "build", "--release"]
[download.linux-x86_64]
url = "https://example.com/notes"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
path = "target/release/notes"
"#;

    #[test]
    fn a_manifest_says_what_it_asks_for_and_writes_its_table() {
        let manifest = Manifest::parse(FULL).unwrap();
        let asks = manifest.asks();
        assert!(asks[0].contains("./target/release/notes --quiet"));
        assert!(asks.iter().any(|ask| ask.starts_with("Role exposes")));
        assert!(asks.iter().any(|ask| ask == "Serves: notes"));
        assert!(
            asks.iter()
                .any(|ask| ask == "Asks for a secret: A Forgejo token")
        );
        assert!(
            asks.iter()
                .any(|ask| ask.starts_with("Adds `vendetta notes`"))
        );
        let table = manifest
            .table(std::path::Path::new("/data/notes/abc"))
            .unwrap();
        assert_eq!(table["enabled"], false.into());
        assert_eq!(
            table["command"],
            toml::Value::from(vec!["/data/notes/abc/target/release/notes", "--quiet"])
        );
        assert_eq!(table["exposes"], true.into());
        assert_eq!(table["path"], "~/notes".into());
        assert_eq!(table["commands"][0]["args"][0], "cli".into());
        assert_eq!(manifest.shared, ["theme", "sync.every"]);
        assert!(!table.contains_key("shared"));
    }

    #[test]
    fn a_manifest_shows_what_moves_with_it() {
        let text = format!("runs = \"once\"\nstate = [\"seen.json\"]\n{FULL}");
        let manifest = Manifest::parse(&text).unwrap();
        assert!(
            manifest
                .asks()
                .iter()
                .any(|ask| ask == "Takes along when it moves: seen.json")
        );
        let table = manifest.table(std::path::Path::new("/data")).unwrap();
        assert_eq!(table["state"][0], "seen.json".into());
    }

    #[test]
    fn a_manifest_is_refused_for_what_it_must_not_do() {
        let refused = [
            ("name = \"Notes\"", "name"),
            ("name = \"app\"", "ships"),
            ("roles = [\"approves_secrets\"]", "roles"),
            ("command = [\"./../evil\"]", "leaves"),
            ("[config]\ncommand = [\"x\"]", "core's"),
            ("slots = [\"anywhere\"]", "slots"),
            ("state = [\"a.json\"]", "runs"),
            ("runs = \"once\"\nstate = [\"../a\"]", "file names"),
            ("unknown = 1", "unknown"),
            // The never-list: whatever it declares, these stay each worker's.
            ("shared = [\"command\"]", "core's"),
            ("shared = [\"host_only\"]", "core's"),
            ("shared = [\"notes_path\"]", "never shared"),
            ("shared = [\"sync.cache_dir\"]", "never shared"),
            ("shared = [\"input_device\"]", "never shared"),
            ("shared = [\"monitor\"]", "never shared"),
            ("shared = [\"socket\"]", "never shared"),
            ("shared = [\"log_file\"]", "never shared"),
            ("shared = [\"executable\"]", "never shared"),
            ("shared = [\"binary\"]", "never shared"),
            ("shared = [\"vault\"]", "never shared"),
            ("shared = [\"a..b\"]", "dotted key"),
            ("shared = [\"*\"]", "dotted key"),
        ];
        let base = "version = \"1\"\ndescription = \"d\"\n";
        for (extra, why) in refused {
            let mut text = String::new();
            if !extra.starts_with("name") {
                text.push_str("name = \"ok\"\n");
            }
            if !extra.starts_with("command") {
                text.push_str("command = [\"x\"]\n");
            }
            // Tables last.
            let (head, tail) = if extra.starts_with('[') {
                (String::new(), extra.to_owned())
            } else {
                (format!("{extra}\n"), String::new())
            };
            text = format!("{text}{head}{base}{tail}");
            let error = format!("{:#}", Manifest::parse(&text).unwrap_err());
            assert!(error.contains(why), "{extra}: {error}");
        }
        assert!(!inside("a/../b"));
        assert!(inside("./bin/x"));
    }

    #[test]
    fn a_download_is_checked_by_its_digest() {
        let digest = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(check_digest(b"hello", digest).is_ok());
        assert!(check_digest(b"hullo", digest).is_err());
    }
}
