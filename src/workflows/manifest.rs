//! `vendetta-workflow.toml` and the files it names: a workflow folder read
//! and checked whole, nothing outside it, within its bounds.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use vendetta_protocol::rpc::workflows::{Manager, NamedRole, Param, Part, Role, Team};

pub const FILE: &str = "vendetta-workflow.toml";
/// The newest format this build reads. 2 adds `[agents]` and `[schedules]`.
pub const FORMAT: u32 = 2;
/// The most one file may hold, the manifest included.
pub const MAX_FILE: u64 = 16 * 1024;
/// The most a workflow's files hold together.
pub const MAX_TOTAL: u64 = 64 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub vendetta_workflow: u32,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Files in the folder, by part.
    #[serde(default)]
    pub instructions: BTreeMap<Part, String>,
    #[serde(default)]
    pub team: Team,
    #[serde(default)]
    pub manager: Manager,
    /// Roles beyond the built-in four, by name.
    #[serde(default)]
    pub roles: BTreeMap<String, NamedRole>,
    /// Values its text reads as `{{NAME}}`; the owner may set each.
    #[serde(default)]
    pub params: BTreeMap<String, Param>,
    /// Agents it starts in each trusted project it applies in, as a project
    /// file's `[agents]`, each also taking `role`: format 2.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: crate::projects::file::Tables,
    /// Schedules it keeps there, as a project file's: format 2.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub schedules: crate::projects::file::Tables,
}

/// The most named roles and params a workflow has.
const MAX_ROLES: usize = 16;
const MAX_PARAMS: usize = 32;

/// A param's name: lowercase letters, digits, and underscores.
pub fn valid_param(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The `{{NAME}}`s in `text`.
pub fn placeholders(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        found.push(after[..end].trim());
        rest = &after[end + 2..];
    }
    found
}

/// `text` with each `{{NAME}}` that `params` names replaced by its value.
pub fn substitute(text: &str, params: &BTreeMap<String, Param>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        out.push_str(&rest[..start]);
        match params.get(after[..end].trim()) {
            Some(value) => out.push_str(&value.to_string()),
            None => out.push_str(&rest[start..start + 2 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Params as written: names and short values.
pub fn check_params(what: &str, params: &BTreeMap<String, Param>) -> Result<()> {
    ensure!(params.len() <= MAX_PARAMS, "{what}: at most {MAX_PARAMS}");
    for (name, value) in params {
        ensure!(
            valid_param(name),
            "{what}: {name}: lowercase letters, digits, and underscores"
        );
        if let Param::Text(text) = value {
            line(&format!("{what}.{name}"), text, 256)?;
        }
    }
    Ok(())
}

/// A workflow read from its folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workflow {
    pub manifest: Manifest,
    /// Each part's text, trimmed; parts with none left out.
    pub texts: BTreeMap<Part, String>,
    /// Each named role's text, trimmed.
    pub role_texts: BTreeMap<String, String>,
    /// SHA-256 of the manifest and every file, hex.
    pub digest: String,
}

/// A name: lowercase letters, digits, and hyphens, starting with a letter.
pub fn valid_name(name: &str) -> bool {
    name.len() <= 40 && vendetta_plugins::valid_name(name)
}

/// One line of plain text, at most `max` bytes.
fn line(what: &str, text: &str, max: usize) -> Result<()> {
    ensure!(
        text.len() <= max && !text.chars().any(char::is_control),
        "{what}: one line of at most {max} bytes"
    );
    Ok(())
}

/// A path inside the folder, plain: no `..`, no absolute path.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(text).with_context(|| format!("Its {FILE}"))?;
        manifest.check()?;
        Ok(manifest)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(
            self.vendetta_workflow >= 1,
            "vendetta_workflow: the format, 1 or 2"
        );
        ensure!(
            self.vendetta_workflow <= FORMAT,
            "vendetta_workflow {} is newer than this Vendetta reads ({FORMAT}): update Vendetta",
            self.vendetta_workflow
        );
        ensure!(
            valid_name(&self.name),
            "name: lowercase letters, digits, and hyphens, up to 40, starting with a letter"
        );
        line("version", &self.version, 64)?;
        line("description", &self.description, 512)?;
        ensure!(self.tags.len() <= 16, "tags: at most 16");
        for tag in &self.tags {
            ensure!(valid_name(tag), "tags: {tag}: lowercase words");
        }
        for (part, path) in &self.instructions {
            ensure!(
                inside(path),
                "instructions.{}: {path} leaves the workflow's folder",
                part.as_str()
            );
        }
        check_team(&self.team)?;
        check_manager(&self.manager)?;
        ensure!(self.roles.len() <= MAX_ROLES, "roles: at most {MAX_ROLES}");
        for (name, role) in &self.roles {
            ensure!(
                valid_name(name) && Role::parse(name).is_none() && name != "all",
                "roles.{name}: a lowercase name other than master, manager, member, agent"
            );
            ensure!(
                role.base != Some(Role::Master),
                "roles.{name}.base: manager, member, or agent"
            );
            line(&format!("roles.{name}.description"), &role.description, 512)?;
            if let Some(path) = &role.instructions {
                ensure!(
                    inside(path),
                    "roles.{name}.instructions: {path} leaves the workflow's folder"
                );
            }
            check_team(&role.team).map_err(|error| anyhow::anyhow!("roles.{name}: {error:#}"))?;
        }
        check_params("params", &self.params)?;
        if !self.agents.is_empty() || !self.schedules.is_empty() {
            ensure!(
                self.vendetta_workflow >= 2,
                "[agents] and [schedules] need vendetta_workflow = 2"
            );
            let roles: Vec<&str> = self.roles.keys().map(String::as_str).collect();
            crate::projects::file::check_declared(&self.agents, &self.schedules, &roles)?;
        }
        Ok(())
    }

    /// One line for each agent and schedule it declares, for a review.
    pub fn declared(&self) -> Vec<String> {
        let text = |table: &toml::Table, key: &str| {
            table
                .get(key)
                .and_then(toml::Value::as_str)
                .map(str::to_owned)
        };
        let mut lines = Vec::new();
        for (id, agent) in &self.agents {
            let mut line = format!("agent {id}");
            if let Some(role) = text(agent, "role") {
                line.push_str(&format!(", role {role}"));
            }
            if let Some(provider) = text(agent, "provider") {
                line.push_str(&format!(", on {provider}"));
            }
            if agent
                .get("manager")
                .is_some_and(|m| m.as_bool() == Some(true))
            {
                line.push_str(", a manager");
            } else if let Some(of) = text(agent, "manager") {
                line.push_str(&format!(", in {of}'s team"));
            }
            lines.push(line);
        }
        for (id, schedule) in &self.schedules {
            let when = match (text(schedule, "cron"), text(schedule, "at")) {
                (Some(cron), _) => format!("cron {cron}"),
                (None, Some(at)) => format!("at {at}"),
                (None, None) => "when triggered".to_owned(),
            };
            let mut line = format!("schedule {id}, {when}");
            if let Some(agent) = text(schedule, "agent") {
                line.push_str(&format!(", to agent {agent}"));
            }
            lines.push(line);
        }
        lines
    }

    /// Every file it names, by path, each once.
    pub fn paths(&self) -> Vec<&String> {
        let mut paths: Vec<&String> = self
            .instructions
            .values()
            .chain(
                self.roles
                    .values()
                    .filter_map(|role| role.instructions.as_ref()),
            )
            .collect();
        paths.sort();
        paths.dedup();
        paths
    }
}

/// A team's settings as written: a harness and choices that are words.
pub fn check_team(team: &Team) -> Result<()> {
    let word = |what: &str, text: &str| -> Result<()> {
        ensure!(
            !text.is_empty()
                && text.len() <= 128
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/[]@".contains(&b)),
            "{what}: {text:?} is not one word"
        );
        Ok(())
    };
    if let Some(harness) = &team.harness {
        word("team.harness", harness)?;
    }
    for (provider, choice) in &team.providers {
        word("team", provider)?;
        if let Some(model) = &choice.model {
            word(&format!("team.{provider}.model"), model)?;
        }
        if let Some(effort) = &choice.effort {
            word(&format!("team.{provider}.effort"), effort)?;
        }
    }
    Ok(())
}

pub fn check_manager(manager: &Manager) -> Result<()> {
    if let Some(remind) = &manager.remind_after {
        crate::agents::relay::remind_after_ms(remind)
            .map_err(|error| anyhow::anyhow!("manager.remind_after: {error}"))?;
    }
    if let Some(max) = manager.max_members {
        ensure!((1..=256).contains(&max), "manager.max_members: 1 to 256");
    }
    Ok(())
}

/// Reads `path`, a regular file no link reaches, within `max` bytes.
fn read_file(path: &Path, max: u64) -> Result<String> {
    let meta = std::fs::symlink_metadata(path)
        .with_context(|| format!("{} is missing", path.display()))?;
    ensure!(
        meta.file_type().is_file(),
        "{} is not a regular file",
        path.display()
    );
    ensure!(meta.len() <= max, "{} is over {max} bytes", path.display());
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("{} is not UTF-8 text", path.display()))?;
    ensure!(!text.contains('\0'), "{} is not plain text", path.display());
    Ok(text)
}

/// Every file a folder's manifest names, the manifest first, read and
/// checked: what `load` reads and an install copies.
pub fn files(folder: &Path) -> Result<Vec<(String, String)>> {
    let meta = std::fs::symlink_metadata(folder)
        .with_context(|| format!("{} is missing", folder.display()))?;
    ensure!(meta.is_dir(), "{} is not a folder", folder.display());
    let manifest_text =
        read_file(&folder.join(FILE), MAX_FILE).with_context(|| format!("It has no {FILE}"))?;
    let manifest = Manifest::parse(&manifest_text)?;
    let mut files = vec![(FILE.to_owned(), manifest_text)];
    let mut total = files[0].1.len() as u64;
    for path in manifest.paths() {
        // Each component of the path must be a real folder or file, never a link.
        let mut at = folder.to_path_buf();
        for part in Path::new(path).components() {
            at.push(part);
            let meta =
                std::fs::symlink_metadata(&at).with_context(|| format!("{path} is missing"))?;
            ensure!(!meta.file_type().is_symlink(), "{path} is a link");
        }
        let text = read_file(&at, MAX_FILE)?;
        total += text.len() as u64;
        ensure!(
            total <= MAX_TOTAL,
            "Its files are over {MAX_TOTAL} bytes together"
        );
        files.push((path.clone(), text));
    }
    Ok(files)
}

/// The workflow in `folder`.
pub fn load(folder: &Path) -> Result<Workflow> {
    let files = files(folder)?;
    from_files(&files)
}

/// A workflow from its files, the manifest first.
pub fn from_files(files: &[(String, String)]) -> Result<Workflow> {
    let Some((first, manifest_text)) = files.first() else {
        bail!("It has no {FILE}");
    };
    ensure!(first == FILE, "It has no {FILE}");
    let manifest = Manifest::parse(manifest_text)?;
    let read = |path: &String| {
        files
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, text)| text.trim().to_owned())
            .with_context(|| format!("{path} is missing"))
    };
    let mut texts = BTreeMap::new();
    for (part, path) in &manifest.instructions {
        let text = read(path)?;
        if !text.is_empty() {
            texts.insert(*part, text);
        }
    }
    let mut role_texts = BTreeMap::new();
    for (name, role) in &manifest.roles {
        if let Some(path) = &role.instructions {
            let text = read(path)?;
            if !text.is_empty() {
                role_texts.insert(name.clone(), text);
            }
        }
    }
    for text in texts.values().chain(role_texts.values()) {
        for name in placeholders(text) {
            ensure!(
                manifest.params.contains_key(name),
                "{{{{{name}}}}} names no param: add it to [params]"
            );
        }
    }
    let mut hash = Sha256::new();
    for (name, text) in files {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }
    Ok(Workflow {
        manifest,
        texts,
        role_texts,
        digest: hex(&hash.finalize()),
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A new workflow's folder: a manifest and a file per role.
pub fn scaffold(folder: &Path, name: &str) -> Result<()> {
    ensure!(
        valid_name(name),
        "{name}: lowercase letters, digits, and hyphens"
    );
    std::fs::create_dir_all(folder)?;
    ensure!(
        !folder.join(FILE).exists(),
        "{} already has a {FILE}",
        folder.display()
    );
    let manifest = format!(
        "vendetta_workflow = 1\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"\"\n\n\
         [instructions]\nall = \"all.md\"\nmanager = \"manager.md\"\nmember = \"member.md\"\n\n\
         # [team]                 # what a manager's new agents run on\n\
         # harness = \"claude\"\n\
         # claude = {{ model = \"opus\", effort = \"medium\" }}\n\n\
         # [manager]\n\
         # remind_after = \"15m\"\n\
         # max_members = 6\n\
         # sub_managers = true\n"
    );
    std::fs::write(folder.join(FILE), manifest)?;
    for (file, text) in [
        ("all.md", "Rules every agent follows.\n"),
        ("manager.md", "How a manager runs its team.\n"),
        ("member.md", "How a team member works and reports.\n"),
    ] {
        let path = folder.join(file);
        if !path.exists() {
            std::fs::write(path, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(manifest: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), manifest).unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    const MANIFEST: &str = "vendetta_workflow = 1\nname = \"careful\"\nversion = \"1.0.0\"\n\
        [instructions]\nall = \"all.md\"\nmanager = \"roles/manager.md\"\n\
        [team]\nharness = \"claude\"\nclaude = { model = \"opus\", effort = \"medium\" }\n\
        [manager]\nmax_members = 4\nremind_after = \"30m\"\n";

    #[test]
    fn a_folder_reads_its_manifest_and_files() {
        let dir = folder(
            MANIFEST,
            &[("all.md", " Be careful.\n"), ("roles/manager.md", "Lead.")],
        );
        let workflow = load(dir.path()).unwrap();
        assert_eq!(workflow.manifest.name, "careful");
        assert_eq!(workflow.texts[&Part::All], "Be careful.");
        assert_eq!(workflow.texts[&Part::Manager], "Lead.");
        assert_eq!(workflow.manifest.team.harness.as_deref(), Some("claude"));
        assert_eq!(
            workflow.manifest.team.providers["claude"].effort.as_deref(),
            Some("medium")
        );
        assert_eq!(workflow.manifest.manager.max_members, Some(4));
        assert_eq!(workflow.digest.len(), 64);
        // The same files, the same digest; any change, another.
        assert_eq!(load(dir.path()).unwrap().digest, workflow.digest);
        std::fs::write(dir.path().join("all.md"), "Be bold.").unwrap();
        assert_ne!(load(dir.path()).unwrap().digest, workflow.digest);
    }

    #[test]
    fn what_leaves_the_folder_or_its_bounds_is_refused() {
        for (manifest, files, why) in [
            (
                MANIFEST.replace("roles/manager.md", "../x.md"),
                vec![("all.md", "a")],
                "leaves",
            ),
            (MANIFEST.into(), vec![("all.md", "a")], "missing"),
            (
                MANIFEST.replace("vendetta_workflow = 1", "vendetta_workflow = 9"),
                vec![],
                "update Vendetta",
            ),
            (
                MANIFEST.replace("max_members = 4", "max_members = 0"),
                vec![],
                "max_members",
            ),
            (
                MANIFEST.replace("name = \"careful\"", "name = \"Careful\""),
                vec![],
                "name",
            ),
            (format!("{MANIFEST}surprise = 1\n"), vec![], "unknown field"),
        ] {
            let dir = folder(&manifest, &files);
            let error = format!("{:#}", load(dir.path()).unwrap_err());
            assert!(error.contains(why), "{why}: {error}");
        }
        let big = "x".repeat(MAX_FILE as usize + 1);
        let dir = folder(MANIFEST, &[("all.md", &big), ("roles/manager.md", "m")]);
        assert!(format!("{:#}", load(dir.path()).unwrap_err()).contains("over"));
        let dir = folder(MANIFEST, &[("roles/manager.md", "m")]);
        std::os::unix::fs::symlink("/etc/hostname", dir.path().join("all.md")).unwrap();
        assert!(format!("{:#}", load(dir.path()).unwrap_err()).contains("link"));
    }

    #[test]
    fn named_roles_and_params_express_a_review_loop() {
        let manifest = "vendetta_workflow = 1\nname = \"reviewed\"\n\
            [instructions]\nmanager = \"manager.md\"\n\
            [params]\nreview_rounds = 10\n\
            [roles.reviewer]\ndescription = \"Reviews each change on its own\"\nbase = \"member\"\n\
            instructions = \"reviewer.md\"\nharness = \"codex\"\ncodex = { effort = \"high\" }\n";
        let dir = folder(
            manifest,
            &[
                ("manager.md", "Review at most {{ review_rounds }} rounds."),
                ("reviewer.md", "Review; say approve or list fixes."),
            ],
        );
        let workflow = load(dir.path()).unwrap();
        let reviewer = &workflow.manifest.roles["reviewer"];
        assert_eq!(reviewer.base, Some(Role::Member));
        assert_eq!(reviewer.team.harness.as_deref(), Some("codex"));
        assert_eq!(
            reviewer.team.providers["codex"].effort.as_deref(),
            Some("high")
        );
        assert_eq!(
            workflow.role_texts["reviewer"],
            "Review; say approve or list fixes."
        );
        assert_eq!(
            substitute(&workflow.texts[&Part::Manager], &workflow.manifest.params),
            "Review at most 10 rounds."
        );
        // A placeholder no param names, and a role named as a built-in, are refused.
        let dir = folder(
            &manifest.replace("review_rounds = 10", "rounds = 10"),
            &[("manager.md", "{{review_rounds}}"), ("reviewer.md", "r")],
        );
        assert!(format!("{:#}", load(dir.path()).unwrap_err()).contains("names no param"));
        let dir = folder(
            &manifest.replace("[roles.reviewer]", "[roles.member]"),
            &[("manager.md", "m"), ("reviewer.md", "r")],
        );
        assert!(load(dir.path()).is_err());
    }

    #[test]
    fn format_2_declares_agents_and_schedules_that_format_1_refuses() {
        let manifest = "vendetta_workflow = 2\nname = \"run\"\n\
            [roles.reviewer]\nbase = \"member\"\n\
            [agents.general]\nprovider = \"fixture\"\nmanager = true\n\
            [agents.critic]\nrole = \"reviewer\"\nmanager = \"general\"\n\
            [schedules.review]\nagent = \"general\"\nprompt = \"Review it.\"\n\
            [schedules.nightly]\ncron = \"0 3 * * *\"\nprompt = \"Tidy up.\"\n";
        let workflow = load(folder(manifest, &[]).path()).unwrap();
        assert_eq!(workflow.manifest.agents.len(), 2);
        assert_eq!(
            workflow.manifest.declared(),
            [
                "agent critic, role reviewer, in general's team",
                "agent general, on fixture, a manager",
                "schedule nightly, cron 0 3 * * *",
                "schedule review, when triggered, to agent general",
            ]
        );
        for (manifest, why) in [
            (
                manifest.replace("vendetta_workflow = 2", "vendetta_workflow = 1"),
                "need vendetta_workflow = 2",
            ),
            (
                manifest.replace("vendetta_workflow = 2", "vendetta_workflow = 3"),
                "update Vendetta",
            ),
            (
                manifest.replace("role = \"reviewer\"", "role = \"judge\""),
                "not one of the workflow's [roles]",
            ),
            (
                manifest.replace("agent = \"general\"", "agent = \"nobody\""),
                "not one of the workflow's agents",
            ),
        ] {
            let error = format!("{:#}", load(folder(&manifest, &[]).path()).unwrap_err());
            assert!(error.contains(why), "{why}: {error}");
        }
    }

    #[test]
    fn a_scaffold_checks() {
        let dir = tempfile::tempdir().unwrap();
        scaffold(dir.path(), "mine").unwrap();
        let workflow = load(dir.path()).unwrap();
        assert_eq!(workflow.manifest.name, "mine");
        assert!(workflow.texts.contains_key(&Part::Member));
        assert!(scaffold(dir.path(), "mine").is_err());
    }

    #[test]
    fn the_shipped_review_workflow_reads_and_names_only_its_params() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("workflows/vendetta");
        let workflow = load(&folder).unwrap();
        let manifest = &workflow.manifest;
        assert_eq!(manifest.name, "vendetta");
        for role in ["general-manager", "issue-manager", "reviewer"] {
            assert!(workflow.role_texts.contains_key(role), "{role} has no text");
        }
        assert_eq!(manifest.declared().len(), 2, "{:?}", manifest.declared());
        assert_eq!(
            manifest.params.get("review_rounds"),
            Some(&Param::Number(10))
        );
        for text in workflow.texts.values().chain(workflow.role_texts.values()) {
            for name in placeholders(text) {
                assert!(
                    manifest.params.contains_key(name),
                    "{{{{{name}}}}} is no param"
                );
            }
            assert!(
                placeholders(&substitute(text, &manifest.params)).is_empty(),
                "a placeholder is left after substitution"
            );
        }
    }

    #[test]
    fn every_shipped_workflow_reads_under_its_folder_name_and_names_only_its_params() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("workflows");
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&root).unwrap() {
            let folder = entry.unwrap().path();
            let name = folder.file_name().unwrap().to_str().unwrap().to_owned();
            let workflow = load(&folder).unwrap_or_else(|error| panic!("{name}: {error:#}"));
            assert_eq!(
                workflow.manifest.name, name,
                "a folder is named after its workflow"
            );
            for text in workflow.texts.values().chain(workflow.role_texts.values()) {
                for param in placeholders(text) {
                    assert!(
                        workflow.manifest.params.contains_key(param),
                        "{name}: {{{{{param}}}}} is no param"
                    );
                }
            }
            names.push(name);
        }
        names.sort();
        assert_eq!(
            names,
            [
                "bug-triage",
                "default",
                "docs-keeper",
                "solo-review",
                "vendetta"
            ]
        );
    }
}
