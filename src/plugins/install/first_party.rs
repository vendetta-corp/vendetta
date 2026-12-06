//! Vendetta's own plugins, in the groups `integrations/plugins.txt` lists (compiled in):
//! install.sh builds the core and the groups chosen, and keeps the choice and its
//! checkout in `install.toml` beside the config. `vendetta plugin install GROUP` and
//! `remove GROUP` change that set here: an install builds the group's packages in that
//! checkout, only while it is at the commit the core was built from, so a plugin never
//! runs against another core. Their tables stay in the config either way.

use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

const LIST: &str = include_str!("../../../integrations/plugins.txt");
const CORE: &str = "core";

/// A group of `integrations/plugins.txt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    /// `always` (the core), `on`, `off`, or `detect`.
    pub default: String,
    pub label: String,
    pub needs: Vec<String>,
    pub bins: Vec<Bin>,
    pub data: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bin {
    pub name: String,
    /// The cargo package; `None` for one installed from the repository.
    pub package: Option<String>,
    /// `layer-shell` or `hud`: built only where it holds.
    pub when: Option<String>,
}

fn parse(list: &str) -> Result<Vec<Group>> {
    let mut groups: Vec<Group> = Vec::new();
    for line in list.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(&kind) = words.first() else { continue };
        if kind.starts_with('#') {
            continue;
        }
        if kind == "group" {
            ensure!(words.len() >= 3, "plugins.txt: {line:?} names no default");
            groups.push(Group {
                name: words[1].to_owned(),
                default: words[2].to_owned(),
                label: words[3..].join(" "),
                needs: Vec::new(),
                bins: Vec::new(),
                data: Vec::new(),
            });
            continue;
        }
        let group = groups
            .last_mut()
            .with_context(|| format!("plugins.txt: {line:?} is in no group"))?;
        let entry = words
            .get(1)
            .with_context(|| format!("plugins.txt: {line:?} names nothing"))?;
        match kind {
            "needs" => group.needs.push((*entry).to_owned()),
            "data" => group.data.push((*entry).to_owned()),
            "bin" => {
                let mut bin = Bin {
                    name: (*entry).to_owned(),
                    package: Some((*entry).to_owned()),
                    when: None,
                };
                for word in &words[2..] {
                    match word.strip_prefix("when=") {
                        Some(condition) => bin.when = Some(condition.to_owned()),
                        None if *word == "-" => bin.package = None,
                        None => bin.package = Some((*word).to_owned()),
                    }
                }
                group.bins.push(bin);
            }
            _ => bail!("plugins.txt: {line:?} is not group, needs, bin, or data"),
        }
    }
    Ok(groups)
}

/// Every group, the core first.
pub fn groups() -> Vec<Group> {
    parse(LIST).expect("integrations/plugins.txt is valid")
}

/// The group named `word`, or holding plugin `word` (its binary `vendetta-WORD`, or that
/// binary's own name); never the core.
pub fn group_of(word: &str) -> Option<Group> {
    let binary = format!("vendetta-{word}");
    groups()
        .into_iter()
        .filter(|group| group.name != CORE)
        .find(|group| {
            group.name == word
                || group
                    .bins
                    .iter()
                    .any(|bin| bin.name == binary || bin.name == word)
        })
}

/// Whether `word` names the core or a plugin in it, which install and remove leave be.
pub fn in_core(word: &str) -> bool {
    let binary = format!("vendetta-{word}");
    word == CORE
        || groups()
            .into_iter()
            .filter(|group| group.name == CORE)
            .any(|group| {
                group
                    .bins
                    .iter()
                    .any(|bin| bin.name == binary || bin.name == word)
            })
}

/// The folder `vendetta` and its plugins are in.
fn bin_folder() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("Find this executable")?;
    Ok(exe.parent().context("This executable's folder")?.to_owned())
}

/// Whether `condition` holds on this host.
fn holds(condition: &str) -> bool {
    let layer_shell = || {
        cfg!(target_os = "linux")
            && std::process::Command::new("pkg-config")
                .args(["--exists", "gtk4", "gtk4-layer-shell-0"])
                .status()
                .is_ok_and(|status| status.success())
    };
    match condition {
        "layer-shell" => layer_shell(),
        "hud" => cfg!(target_os = "macos") || layer_shell(),
        _ => false,
    }
}

/// Whether `group` is installed here: any binary of it beside `vendetta`.
pub fn installed(group: &Group) -> bool {
    bin_folder().is_ok_and(|bin| {
        group
            .bins
            .iter()
            .any(|entry| bin.join(&entry.name).exists())
    })
}

/// What install.sh kept: the groups chosen, the checkout, and its commit.
#[derive(Debug, Default, PartialEq)]
pub struct InstallRecord {
    pub plugins: Vec<String>,
    pub source: Option<PathBuf>,
    pub revision: Option<String>,
}

pub fn record_path() -> PathBuf {
    let (config, _) = vendetta_protocol::config_path(None);
    config.with_file_name("install.toml")
}

fn read_record(path: &Path) -> Result<InstallRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(InstallRecord::default());
    };
    let table: toml::Table =
        toml::from_str(&text).with_context(|| format!("Read {}", path.display()))?;
    let string = |key: &str| {
        table
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    };
    Ok(InstallRecord {
        plugins: string("plugins")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        source: string("source").map(PathBuf::from),
        revision: string("revision"),
    })
}

fn write_record(path: &Path, record: &InstallRecord) -> Result<()> {
    let mut table = toml::Table::new();
    table.insert("plugins".into(), record.plugins.join(",").into());
    if let Some(source) = &record.source {
        table.insert("source".into(), source.display().to_string().into());
    }
    if let Some(revision) = &record.revision {
        table.insert("revision".into(), revision.clone().into());
    }
    let text = format!(
        "# What install.sh built, which a rerun builds again; `vendetta plugin install` and\n\
         # `remove` change `plugins`, and build from `source` while it is at `revision`.\n{}",
        toml::to_string(&table)?
    );
    let temporary = path.with_extension(format!("toml.tmp.{}", std::process::id()));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).with_context(|| format!("Write {}", path.display()))
}

/// `names` as groups, in the list's order, with every group they need: `(groups, added)`,
/// `added` naming each pulled in and what needed it.
pub fn resolve(names: &[String]) -> Result<(Vec<Group>, Vec<String>)> {
    let all = groups();
    let mut chosen: Vec<String> = Vec::new();
    for name in names {
        let group = group_of(name).with_context(|| {
            let names: Vec<_> = all
                .iter()
                .filter(|g| g.name != CORE)
                .map(|g| g.name.as_str())
                .collect();
            format!("No plugin {name}; Vendetta's own are: {}", names.join(", "))
        })?;
        if !chosen.contains(&group.name) {
            chosen.push(group.name);
        }
    }
    let mut added = Vec::new();
    let mut index = 0;
    while index < chosen.len() {
        let group = all
            .iter()
            .find(|g| g.name == chosen[index])
            .expect("a listed group");
        for needed in &group.needs {
            if !chosen.contains(needed) {
                added.push(format!("{needed}, which {} needs", group.name));
                chosen.push(needed.clone());
            }
        }
        index += 1;
    }
    let ordered = all
        .into_iter()
        .filter(|g| chosen.contains(&g.name))
        .collect();
    Ok((ordered, added))
}

/// The checkout to build from, at the core's commit; else why not, with what to do.
fn checkout(record: &InstallRecord, groups: &[Group]) -> Result<PathBuf> {
    let names: Vec<_> = record
        .plugins
        .iter()
        .cloned()
        .chain(groups.iter().map(|g| g.name.clone()))
        .collect();
    let rerun = |why: String| -> anyhow::Error {
        anyhow::anyhow!(
            "{why}. Rerun install.sh from a checkout with these plugins: bash install.sh --plugins {}",
            names.join(",")
        )
    };
    let source = record
        .source
        .clone()
        .ok_or_else(|| rerun(format!("{} names no checkout", record_path().display())))?;
    let revision = record
        .revision
        .clone()
        .ok_or_else(|| rerun("Vendetta was installed from a checkout with changes, so no commit to build plugins at was kept".into()))?;
    let head = std::process::Command::new("git")
        .args(["-C"])
        .arg(&source)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .ok_or_else(|| rerun(format!("{} is gone or not a checkout", source.display())))?;
    if head != revision {
        return Err(rerun(format!(
            "{} is at {}, and Vendetta was built at {}",
            source.display(),
            &head[..head.len().min(12)],
            &revision[..revision.len().min(12)]
        )));
    }
    let clean = std::process::Command::new("git")
        .arg("-C")
        .arg(&source)
        .args(["status", "--porcelain"])
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout.is_empty());
    if !clean {
        return Err(rerun(format!(
            "{} has changes since Vendetta was built",
            source.display()
        )));
    }
    Ok(source)
}

/// What an install would do, said before it runs.
pub fn plan(names: &[String]) -> Result<(Vec<Group>, Vec<String>, PathBuf)> {
    let (groups, added) = resolve(names)?;
    let record = read_record(&record_path())?;
    let source = checkout(&record, &groups)?;
    Ok((groups, added, source))
}

/// Builds `groups` in `source` and puts their binaries beside `vendetta`, then adds them
/// to the record. Says each step on stderr unless `quiet`; a build runs bounded.
pub fn install(groups: &[Group], source: &Path, quiet: bool) -> Result<Vec<String>> {
    let bin = bin_folder()?;
    let mut packages: Vec<String> = Vec::new();
    let mut binaries: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for group in groups {
        for entry in &group.bins {
            if entry
                .when
                .as_deref()
                .is_some_and(|condition| !holds(condition))
            {
                skipped.push(entry.name.clone());
                continue;
            }
            binaries.push(entry.name.clone());
            if let Some(package) = &entry.package
                && !packages.contains(package)
            {
                packages.push(package.clone());
            }
        }
    }
    if !packages.is_empty() {
        let mut argv = vec![
            "cargo".to_owned(),
            "build".into(),
            "--release".into(),
            "--locked".into(),
        ];
        for package in &packages {
            argv.extend(["-p".to_owned(), package.clone()]);
        }
        if !quiet {
            eprintln!("Building {}", packages.join(", "));
        }
        super::run(&argv, Some(source), super::BUILD_TIME, quiet)?;
    }
    let release = release_folder(source)?;
    for name in &binaries {
        let built = release.join(name);
        ensure!(built.is_file(), "The build made no {}", built.display());
        place(&built, &bin.join(name))?;
    }
    if groups
        .iter()
        .any(|group| group.data.iter().any(|data| data == "web"))
    {
        let script = "source ./install.sh; install_web web";
        if let Err(error) = super::run(
            &["bash".into(), "-c".into(), script.into()],
            Some(source),
            super::BUILD_TIME,
            quiet,
        ) {
            eprintln!("The web client was not built: {error:#}");
        }
    }
    let path = record_path();
    let mut record = read_record(&path)?;
    for group in groups {
        if !record.plugins.contains(&group.name) {
            record.plugins.push(group.name.clone());
        }
    }
    let order: Vec<String> = self::groups().into_iter().map(|g| g.name).collect();
    record
        .plugins
        .sort_by_key(|name| order.iter().position(|o| o == name));
    write_record(&path, &record)?;
    Ok(skipped)
}

/// Where cargo put release builds for `source`, as `cargo metadata` says.
fn release_folder(source: &Path) -> Result<PathBuf> {
    let output = std::process::Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps", "--locked"])
        .current_dir(source)
        .output()
        .context("Run cargo metadata")?;
    ensure!(
        output.status.success(),
        "cargo metadata failed in {}",
        source.display()
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let target = metadata["target_directory"]
        .as_str()
        .context("cargo metadata named no target directory")?;
    Ok(PathBuf::from(target).join("release"))
}

/// Copies `built` over `destination` by rename, so a running plugin keeps its old binary.
fn place(built: &Path, destination: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let temporary = destination.with_file_name(format!(
        ".{}.tmp.{}",
        destination
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plugin"),
        std::process::id()
    ));
    std::fs::copy(built, &temporary).with_context(|| format!("Copy {}", built.display()))?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&temporary, destination)
        .with_context(|| format!("Place {}", destination.display()))
}

/// Removes `groups`' binaries from beside `vendetta` and from the record; their tables
/// stay. Answers what it removed.
pub fn remove(groups: &[Group]) -> Result<Vec<String>> {
    let bin = bin_folder()?;
    let data = data_folder();
    let mut removed = Vec::new();
    for group in groups {
        ensure!(group.name != CORE, "The core stays");
        for entry in &group.bins {
            let path = bin.join(&entry.name);
            if path.exists() {
                std::fs::remove_file(&path)
                    .with_context(|| format!("Remove {}", path.display()))?;
                removed.push(entry.name.clone());
            }
        }
        for entry in &group.data {
            let path = data.join(entry);
            if path.exists() {
                std::fs::remove_dir_all(&path)
                    .with_context(|| format!("Remove {}", path.display()))?;
                removed.push(entry.clone());
            }
        }
    }
    let path = record_path();
    if path.exists() {
        let mut record = read_record(&path)?;
        record
            .plugins
            .retain(|name| !groups.iter().any(|group| &group.name == name));
        write_record(&path, &record)?;
    }
    Ok(removed)
}

/// The groups `names` pick, to remove: never those they need. Refused while an
/// installed group left needs one of them.
pub fn to_remove(names: &[String]) -> Result<Vec<Group>> {
    let mut chosen = Vec::new();
    for name in names {
        let group = group_of(name).with_context(|| format!("No plugin {name}"))?;
        ensure!(group.name != CORE, "The core stays");
        if !chosen.iter().any(|g: &Group| g.name == group.name) {
            chosen.push(group);
        }
    }
    for other in groups() {
        if chosen.iter().any(|g| g.name == other.name) || !installed(&other) {
            continue;
        }
        if let Some(needed) = chosen.iter().find(|g| other.needs.contains(&g.name)) {
            bail!(
                "{} needs {}: remove {} too, or keep {}",
                other.name,
                needed.name,
                other.name,
                needed.name
            );
        }
    }
    Ok(chosen)
}

/// Where install.sh puts the groups' data folders.
fn data_folder() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_default()
        .join("vendetta")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_parses_with_the_core_first() {
        let groups = groups();
        assert_eq!(groups[0].name, CORE);
        assert_eq!(groups[0].default, "always");
        let dictation = groups.iter().find(|g| g.name == "dictation").unwrap();
        assert_eq!(dictation.needs, ["speech"]);
        let frontend = dictation
            .bins
            .iter()
            .find(|b| b.name == "vendetta-dictation-hyprland")
            .unwrap();
        assert_eq!(frontend.when.as_deref(), Some("layer-shell"));
        let plugin = dictation
            .bins
            .iter()
            .find(|b| b.name == "vendetta-dictation")
            .unwrap();
        assert_eq!(plugin.package.as_deref(), Some("vendetta-dictation-plugin"));
        let core = &groups[0];
        let autostart = core
            .bins
            .iter()
            .find(|b| b.name == "vendetta-master-autostart")
            .unwrap();
        assert_eq!(autostart.package, None);
    }

    #[test]
    fn names_resolve_to_groups_with_what_they_need() {
        assert_eq!(group_of("telegram").unwrap().name, "telegram");
        assert_eq!(group_of("dictation-hyprland").unwrap().name, "dictation");
        assert_eq!(group_of("vendetta-guest").unwrap().name, "sandboxes");
        assert!(group_of("core").is_none());
        assert!(group_of("vendetta").is_none());
        let (groups, added) = resolve(&["voice-calls".into(), "telegram".into()]).unwrap();
        let names: Vec<_> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["app", "telegram", "voice-calls"]);
        assert_eq!(added, ["app, which voice-calls needs"]);
        assert!(
            resolve(&["nope".into()])
                .unwrap_err()
                .to_string()
                .contains("No plugin nope")
        );
    }

    #[test]
    fn the_record_round_trips() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("install.toml");
        assert_eq!(read_record(&path).unwrap(), InstallRecord::default());
        let record = InstallRecord {
            plugins: vec!["app".into(), "telegram".into()],
            source: Some(PathBuf::from("/src/with \"quote\"")),
            revision: Some("abc123".into()),
        };
        write_record(&path, &record).unwrap();
        assert_eq!(read_record(&path).unwrap(), record);
        // What install.sh writes reads the same.
        std::fs::write(&path, "plugins = \"app,telegram\"\nsource = \"/src\"\n").unwrap();
        let read = read_record(&path).unwrap();
        assert_eq!(read.plugins, ["app", "telegram"]);
        assert_eq!(read.revision, None);
    }

    #[test]
    fn a_checkout_elsewhere_or_unknown_is_refused_with_the_rerun() {
        let groups = resolve(&["discord".into()]).unwrap().0;
        let none = InstallRecord {
            plugins: vec!["app".into()],
            ..Default::default()
        };
        let error = checkout(&none, &groups).unwrap_err().to_string();
        assert!(
            error.contains("bash install.sh --plugins app,discord"),
            "{error}"
        );
        let gone = InstallRecord {
            plugins: vec![],
            source: Some(PathBuf::from("/nonexistent/vendetta")),
            revision: Some("abc".into()),
        };
        assert!(
            checkout(&gone, &groups)
                .unwrap_err()
                .to_string()
                .contains("is gone")
        );
    }
}
