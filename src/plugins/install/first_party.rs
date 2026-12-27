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
    /// The programs it runs (`runs`), checked by `programs_unusable`.
    pub runs: Vec<String>,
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
                runs: Vec::new(),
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
            "runs" => group.runs.push((*entry).to_owned()),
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
            _ => bail!("plugins.txt: {line:?} is not group, needs, bin, data, or runs"),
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
        if !cfg!(target_os = "linux") {
            return false;
        }
        if read_record(&record_path()).is_ok_and(|record| record.release.is_some()) {
            return release_layer_shell();
        }
        vendetta_instance::command("pkg-config")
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

/// Whether this Linux runs a release's HUD, built on Fedora 43: GTK 4.20, gtk4-layer-shell
/// 1.3, and glibc 2.42, or newer. Keep in step with install.sh's `release_layer_shell`.
fn release_layer_shell() -> bool {
    let libc = vendetta_instance::command("getconf")
        .arg("GNU_LIBC_VERSION")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| text.trim().strip_prefix("glibc ").map(str::to_owned));
    // libgtk-4.so.1.2000.4 is GTK 4.20.4.
    library_version("libgtk-4.so.1")
        .and_then(|version| version.strip_prefix("1.").map(str::to_owned))
        .is_some_and(|gtk| at_least(&gtk, "2000"))
        && library_version("libgtk4-layer-shell.so.0").is_some_and(|shell| at_least(&shell, "1.3"))
        && libc.is_some_and(|libc| at_least(&libc, "2.42"))
}

/// The version a shared library's file names: libgtk4-layer-shell.so.0, a link to
/// libgtk4-layer-shell.so.1.3.0, gives 1.3.0.
fn library_version(library: &str) -> Option<String> {
    let arch = std::env::consts::ARCH;
    [
        "/usr/lib64".to_owned(),
        format!("/usr/lib/{arch}-linux-gnu"),
        "/usr/lib".to_owned(),
        "/lib64".to_owned(),
        format!("/lib/{arch}-linux-gnu"),
    ]
    .iter()
    .map(|folder| Path::new(folder).join(library))
    .find(|path| path.exists())
    .and_then(|path| std::fs::canonicalize(path).ok())
    .and_then(|path| {
        let name = path.file_name()?.to_str()?.to_owned();
        Some(name.split_once(".so.")?.1.to_owned())
    })
}

/// Whether dotted `version` is `least` or newer.
fn at_least(version: &str, least: &str) -> bool {
    let parts = |text: &str| -> Option<Vec<u64>> {
        text.split('.').map(|part| part.parse().ok()).collect()
    };
    match (parts(version), parts(least)) {
        (Some(version), Some(least)) => version >= least,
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

use vendetta_base::install::record::write_record;
use vendetta_base::install::record::{InstallRecord, read_record, record_path};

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
    if record.release.is_some() {
        ensure!(
            source.join("install.sh").is_file(),
            "{} is gone: install Vendetta again with curl -fsSL https://vendetta.sh/install.sh | bash",
            source.display()
        );
        return Ok(source);
    }
    // What a deploy leaves is no checkout (scripts/deploy/host.sh).
    if record.revision.is_some()
        && source.join("install.sh").is_file()
        && !source.join(".git").exists()
    {
        bail!(
            "This Vendetta came with a deploy, and so do its plugins. Set plugins = \"{}\" in {}, and the next deploy installs them",
            names.join(","),
            record_path().display()
        );
    }
    let revision = record
        .revision
        .clone()
        .ok_or_else(|| rerun("Vendetta was installed from a checkout with changes, so no commit to build plugins at was kept".into()))?;
    let head = vendetta_instance::command("git")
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
    let clean = vendetta_instance::command("git")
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

/// What the core and GROUPS run that is not usable here, each said with how to install
/// it, once.
pub fn programs_unusable(groups: &[Group]) -> Vec<String> {
    let core = self::groups()
        .into_iter()
        .filter(|group| group.name == CORE);
    let mut seen: Vec<String> = Vec::new();
    let mut said = Vec::new();
    for group in core.chain(groups.iter().cloned()) {
        for program in group.runs {
            if seen.contains(&program) {
                continue;
            }
            if let Some(problem) = vendetta_protocol_rt::programs::problem(&program) {
                said.push(vendetta_protocol_rt::programs::advice(&program, &problem));
            }
            seen.push(program);
        }
    }
    said
}

/// What the core and the groups installed here run that is not usable, as
/// `programs_unusable` says it.
pub fn installed_programs_unusable() -> Vec<String> {
    let installed: Vec<Group> = groups()
        .into_iter()
        .filter(|group| group.name != CORE && installed(group))
        .collect();
    programs_unusable(&installed)
}

/// Says once on stderr, from a thread of its own, each program the installed plugins run
/// that is not usable here: the log of WHO (the worker, the coordinator).
pub fn warn_unusable_programs(who: &'static str) {
    let _ = std::thread::Builder::new()
        .name("programs-check".into())
        .spawn(move || {
            for line in installed_programs_unusable() {
                eprintln!(
                    "warning: {who} on {}: {line}",
                    vendetta_protocol_rt::programs::host_name()
                );
            }
        });
}

/// Fails naming each of UNUSABLE (`programs_unusable`'s) and this host.
pub fn require_usable(unusable: Vec<String>) -> Result<()> {
    if unusable.is_empty() {
        return Ok(());
    }
    bail!(
        "Install these on {} first, then try again:\n{}",
        vendetta_protocol_rt::programs::host_name(),
        unusable
            .iter()
            .map(|line| format!("  - {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// What an install would do, said before it runs. Fails naming each program it would
/// run that is missing here, and how to install it.
pub fn plan(names: &[String]) -> Result<(Vec<Group>, Vec<String>, PathBuf)> {
    let (groups, added) = resolve(names)?;
    let record = read_record(&record_path())?;
    let source = checkout(&record, &groups)?;
    require_usable(programs_unusable(&groups))?;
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
    let release_tag = read_record(&record_path())?.release;
    let downloaded = match &release_tag {
        Some(tag) => Some(download(source, tag, groups, quiet)?),
        None => None,
    };
    if downloaded.is_none() && !packages.is_empty() {
        let mut argv = Vec::new();
        if packages.iter().any(|package| package == "vendetta-web") {
            // It holds the web client, built first.
            let script = "source ./install.sh; web_to_pack vendetta-web && \"$@\"";
            argv.extend(["bash".to_owned(), "-c".into(), script.into(), "bash".into()]);
        }
        argv.extend([
            "cargo".to_owned(),
            "build".into(),
            "--release".into(),
            "--locked".into(),
        ]);
        for package in &packages {
            argv.extend(["-p".to_owned(), package.clone()]);
        }
        if !quiet {
            eprintln!("Building {}", packages.join(", "));
        }
        super::run(&argv, Some(source), super::BUILD_TIME, quiet)?;
    }
    let release = match &downloaded {
        Some(folder) => folder.clone(),
        None => release_folder(source)?,
    };
    for name in &binaries {
        let built = release.join(name);
        // A binary listed `from=` comes from the checkout or kit, not the build.
        let built = if built.is_file() {
            built
        } else {
            from_repository(source, name).unwrap_or(built)
        };
        ensure!(built.is_file(), "The build made no {}", built.display());
        place(&built, &bin.join(name))?;
    }
    if let Some(folder) = &downloaded {
        let _ = std::fs::remove_dir_all(folder);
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

/// Downloads the binaries of `groups` in release `tag` for this host with the kit's
/// install.sh (`download_binaries`), checked against the release's SHA256SUMS: the folder
/// they are unpacked in.
fn download(kit: &Path, tag: &str, groups: &[Group], quiet: bool) -> Result<PathBuf> {
    if !quiet {
        eprintln!(
            "Downloading {} from release {tag}",
            groups
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let output = vendetta_instance::command("bash")
        .arg("-c")
        .arg(r#"source ./install.sh; download_binaries "$@""#)
        .arg("download")
        .arg(tag)
        .args(groups.iter().map(|g| g.name.as_str()))
        .env("VENDETTA_RELEASE", tag)
        .current_dir(kit)
        .stderr(if quiet {
            std::process::Stdio::null()
        } else {
            std::process::Stdio::inherit()
        })
        .output()
        .context("Run install.sh's download_binaries")?;
    ensure!(output.status.success(), "Downloading release {tag} failed");
    let folder = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    ensure!(
        !folder.is_empty(),
        "Downloading release {tag} named no folder"
    );
    Ok(PathBuf::from(folder))
}

/// The file binaries.txt installs `name` from (`from=PATH`) in `source`, if it names one.
fn from_repository(source: &Path, name: &str) -> Option<PathBuf> {
    let list = std::fs::read_to_string(source.join("integrations/binaries.txt")).ok()?;
    list.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("bin") && words.next() == Some(name))
            .then(|| words.find_map(|word| word.strip_prefix("from=")))
            .flatten()
            .map(|path| source.join(path))
    })
}

/// Where cargo put release builds for `source`, as `cargo metadata` says.
fn release_folder(source: &Path) -> Result<PathBuf> {
    let output = vendetta_instance::command("cargo")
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
    vendetta_instance::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            vendetta_instance::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })
        .unwrap_or_default()
        .join("vendetta")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_hud_needs_these_library_versions_or_newer() {
        // GTK from libgtk-4.so.1.MMNN.P, less its leading `1.`.
        assert!(at_least("2000.4", "2000"));
        assert!(at_least("2400.1", "2000"));
        assert!(!at_least("1806.0", "2000"));
        assert!(at_least("1.3.0", "1.3"));
        assert!(!at_least("1.0.4", "1.3"));
        assert!(at_least("2.42", "2.42"));
        assert!(!at_least("2.41", "2.42"));
        assert!(!at_least("", "2.42"));
        assert!(!at_least("2.x", "2.42"));
    }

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
    fn missing_programs_are_named_with_how_to_install_them() {
        use std::os::unix::fs::PermissionsExt;
        let app = group_of("app").unwrap();
        assert!(app.runs.contains(&"ffmpeg".to_owned()));
        assert_eq!(groups()[0].runs, ["git", "curl", "tar"]);
        let folder = tempfile::tempdir().unwrap();
        let stub = |name: &str, body: &str| {
            let path = folder.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        for program in ["git", "curl", "tar", "dnf"] {
            stub(program, "");
        }
        // nextest runs each test in its own process: PATH is this test's alone.
        unsafe { std::env::set_var("PATH", folder.path()) };
        assert_eq!(
            programs_unusable(std::slice::from_ref(&app)),
            ["ffmpeg is not installed: sudo dnf install -y ffmpeg-free"]
        );
        assert!(programs_unusable(&[]).is_empty());
        stub(
            "ffmpeg",
            "printf 'Supported file protocols:\\nInput:\\n  file\\n  pipe\\nOutput:\\n  fd\\n'",
        );
        assert_eq!(
            programs_unusable(std::slice::from_ref(&app)),
            [
                "ffmpeg lacks the fd protocol (ffmpeg 6.0 or newer has it): sudo dnf install -y ffmpeg-free"
            ]
        );
        stub("ffmpeg", "printf 'Input:\\n  fd\\nOutput:\\n'");
        assert!(programs_unusable(std::slice::from_ref(&app)).is_empty());
        let refused = require_usable(vec!["git is not installed: x".into()]).unwrap_err();
        assert!(
            refused.to_string().contains("  - git is not installed: x"),
            "{refused}"
        );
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
            release: None,
        };
        write_record(&path, &record).unwrap();
        assert_eq!(read_record(&path).unwrap(), record);
        // What install.sh writes reads the same, a release's too.
        std::fs::write(
            &path,
            "plugins = \"app,telegram\"\nsource = \"/kit\"\nrelease = \"v1.2.0\"\n",
        )
        .unwrap();
        let read = read_record(&path).unwrap();
        assert_eq!(read.plugins, ["app", "telegram"]);
        assert_eq!(read.revision, None);
        assert_eq!(read.release.as_deref(), Some("v1.2.0"));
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
            release: None,
        };
        assert!(
            checkout(&gone, &groups)
                .unwrap_err()
                .to_string()
                .contains("is gone")
        );
        let left = tempfile::tempdir().unwrap();
        std::fs::write(left.path().join("install.sh"), "").unwrap();
        let deployed = InstallRecord {
            plugins: vec!["app".into()],
            source: Some(left.path().into()),
            revision: Some("abc".into()),
            release: None,
        };
        let error = checkout(&deployed, &groups).unwrap_err().to_string();
        assert!(
            error.contains("came with a deploy") && error.contains("plugins = \"app,discord\""),
            "{error}"
        );
        // A release's kit that is gone says how to install again.
        let kit = InstallRecord {
            release: Some("v1.2.0".into()),
            revision: None,
            ..gone
        };
        assert!(
            checkout(&kit, &groups)
                .unwrap_err()
                .to_string()
                .contains("vendetta.sh/install.sh")
        );
    }
}
