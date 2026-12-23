//! Installed workflows: each pinned commit's files under
//! `<data>/workflows/NAME/COMMIT/` with `install.json` beside them, and the
//! owner's `[workflows.NAME]` table. Fetching and config edits are the
//! plugin installer's (`vendetta_base::install`).

use super::Configured;
use super::manifest::{self, Workflow};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use vendetta_base::install::{
    config::{self as edits, Section},
    fetch,
};
use vendetta_base::source::Source;

pub const SECTION: Section = Section {
    name: "workflows",
    mark: "# Installed by `vendetta workflow install`",
};
const RECORD: &str = "install.json";
const STAGING: &str = ".staging";

/// Installed workflows' folders.
pub fn root() -> PathBuf {
    vendetta_protocol_rt::data_directory().join("workflows")
}

/// What an install keeps of a workflow.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Record {
    pub name: String,
    pub version: String,
    pub description: String,
    pub source: Source,
    pub commit: String,
    pub digest: String,
    pub installed_ms: i64,
}

impl Record {
    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }

    pub fn folder(&self) -> PathBuf {
        root().join(&self.name).join(self.short_commit())
    }
}

/// A fetched workflow the owner has not confirmed: its files, read whole.
pub struct Review {
    pub staged: fetch::Staged,
    pub files: Vec<(String, String)>,
    pub workflow: Workflow,
}

/// Fetches `source` and reads the workflow in it, writing nothing else.
pub fn review(source: &Source) -> Result<Review> {
    fetch::sweep(&root().join(STAGING));
    let staged = fetch::stage(source, &root().join(STAGING), true)?;
    let files = manifest::files(&staged.folder())?;
    let workflow = manifest::from_files(&files)?;
    Ok(Review {
        staged,
        files,
        workflow,
    })
}

pub fn record(name: &str) -> Result<Option<Record>> {
    ensure!(
        vendetta_base::settings::workflows::valid_name(name),
        "{name}: not a workflow name"
    );
    let path = root().join(name).join(RECORD);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).with_context(|| path.display().to_string())?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// The installed workflow `name` reads now: its record's files.
pub fn installed(name: &str) -> Result<(Record, Workflow)> {
    let record = record(name)?.with_context(|| format!("{name} is not installed"))?;
    let workflow = manifest::load(&record.folder())?;
    ensure!(
        workflow.digest == record.digest,
        "{name}'s installed files changed since its install: install it again"
    );
    Ok((record, workflow))
}

/// Writes `files` to `folder`, made fresh through a folder beside it.
fn write_files(folder: &Path, files: &[(String, String)]) -> Result<()> {
    let parent = folder.parent().context("A workflow folder has no parent")?;
    std::fs::create_dir_all(parent)?;
    let partial = vendetta_base::install::tempfile_in(&root().join(STAGING), "files")?;
    std::fs::create_dir_all(&partial)?;
    for (path, text) in files {
        let at = partial.join(path);
        if let Some(dir) = at.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&at, text)?;
    }
    if folder.exists() {
        std::fs::remove_dir_all(folder)?;
    }
    std::fs::rename(&partial, folder)?;
    Ok(())
}

fn write_record(record: &Record) -> Result<()> {
    let path = root().join(&record.name).join(RECORD);
    let temporary = path.with_extension("json.partial");
    let mut kept = serde_json::to_value(record)?;
    kept["source"]["text"] = record.source.given().into();
    std::fs::write(&temporary, serde_json::to_vec_pretty(&kept)?)?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

fn configured(config_path: &Path, name: &str) -> Result<Option<Configured>> {
    edits::table_in(SECTION, config_path, name)?
        .map(|table| {
            toml::Value::Table(table)
                .try_into::<Configured>()
                .with_context(|| format!("[workflows.{name}]"))
        })
        .transpose()
}

fn write_table(config_path: &Path, name: &str, table: &Configured) -> Result<()> {
    let value = toml::Value::try_from(table)?;
    let table = value
        .as_table()
        .context("A workflow's settings are a table")?
        .clone();
    edits::edit(config_path, |text| {
        edits::set_in(SECTION, text, name, &table)
    })
}

/// Installs `review` at the commit the owner saw, or moves an installed one
/// to it: its files, its record, and its table, the owner's settings kept.
/// `projects` scopes a new install (`None`: every project).
pub fn install(
    review: &Review,
    expected: Option<&str>,
    projects: Option<Vec<String>>,
    config_path: &Path,
) -> Result<Record> {
    let workflow = &review.workflow;
    let name = workflow.manifest.name.clone();
    if let Some(expected) = expected {
        ensure!(
            review.staged.commit.starts_with(expected) && expected.len() >= 7,
            "changed: {} is at {} now, not the {expected} you saw: review it again",
            review.staged.source.text,
            review.staged.short_commit()
        );
    }
    ensure!(
        name != vendetta_base::settings::workflows::DEFAULT,
        "default is Vendetta's own workflow: name yours another way"
    );
    let before = record(&name)?;
    let existing = configured(config_path, &name)?;
    if let Some(existing) = &existing {
        if before.is_none() && existing.path.is_none() {
            bail!(
                "Your config already has [workflows.{name}]: remove it, or pick another workflow"
            );
        }
        if existing.path.is_some() {
            bail!("{name} is a local folder in your config: remove it first");
        }
    }
    if let Some(before) = &before
        && before.source.url != review.staged.source.url
    {
        bail!(
            "{name} is installed from {}: remove it first to install it from {}",
            before.source.text,
            review.staged.source.text
        );
    }
    let record = Record {
        name: name.clone(),
        version: workflow.manifest.version.clone(),
        description: workflow.manifest.description.clone(),
        source: review.staged.source.clone(),
        commit: review.staged.commit.clone(),
        digest: workflow.digest.clone(),
        installed_ms: vendetta_protocol::now_ms_i64(),
    };
    write_files(&record.folder(), &review.files)?;
    write_record(&record)?;
    let mut table = existing.unwrap_or_else(|| Configured {
        projects,
        ..Configured::default()
    });
    table.source = Some(review.staged.source.given());
    table.git_ref = review.staged.source.git_ref.clone();
    table.path = None;
    write_table(config_path, &name, &table)?;
    // The commit it left goes; a reader holding it has its text already.
    if let Some(before) = before
        && before.commit != record.commit
    {
        let _ = std::fs::remove_dir_all(before.folder());
    }
    Ok(record)
}

/// Adds the local folder `folder` as a workflow read live.
pub fn install_live(
    folder: &Path,
    projects: Option<Vec<String>>,
    config_path: &Path,
) -> Result<Workflow> {
    let folder = std::path::absolute(folder)?;
    let workflow = manifest::load(&folder)?;
    let name = workflow.manifest.name.clone();
    ensure!(
        name != vendetta_base::settings::workflows::DEFAULT,
        "default is Vendetta's own workflow: name yours another way"
    );
    ensure!(
        record(&name)?.is_none(),
        "{name} is installed from a repository: remove it first"
    );
    let mut table = configured(config_path, &name)?.unwrap_or_else(|| Configured {
        projects,
        ..Configured::default()
    });
    table.source = None;
    table.git_ref = None;
    table.path = Some(folder.display().to_string());
    write_table(config_path, &name, &table)?;
    Ok(workflow)
}

/// Removes a workflow: its files and its table.
pub fn remove(name: &str, config_path: &Path) -> Result<()> {
    ensure!(
        vendetta_base::settings::workflows::valid_name(name),
        "{name}: not a workflow name"
    );
    ensure!(
        name != vendetta_base::settings::workflows::DEFAULT,
        "default ships with Vendetta: turn it off with `vendetta workflow disable default`"
    );
    let had_table = edits::table_in(SECTION, config_path, name)?.is_some();
    let had_record = record(name)?.is_some();
    ensure!(had_table || had_record, "No workflow {name}");
    if had_table {
        edits::edit(config_path, |text| edits::remove_in(SECTION, text, name))?;
    }
    let folder = root().join(name);
    if folder.exists() {
        std::fs::remove_dir_all(folder)?;
    }
    Ok(())
}

/// Changes the owner's settings of `name` with `change`, the rest kept.
pub fn change(
    name: &str,
    config_path: &Path,
    change: impl FnOnce(&mut Configured) -> Result<()>,
) -> Result<Configured> {
    let mut table = match configured(config_path, name)? {
        Some(table) => table,
        // Vendetta's own has a table once the owner sets something of it.
        None if name == vendetta_base::settings::workflows::DEFAULT => Configured::default(),
        None => bail!("No [workflows.{name}]"),
    };
    change(&mut table)?;
    super::check(name, &table)?;
    write_table(config_path, name, &table)?;
    Ok(table)
}

/// Copies a pinned workflow's files to `folder` and reads it from there,
/// live, from now on: the whole of it the owner's to edit.
pub fn fork(name: &str, folder: &Path, config_path: &Path) -> Result<()> {
    ensure!(
        name != vendetta_base::settings::workflows::DEFAULT,
        "default ships with Vendetta: add your text to it (`vendetta workflow add default`), or \
         turn it off and install a workflow of yours"
    );
    let (record, _) = installed(name)?;
    ensure!(
        !folder.exists()
            || std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none()),
        "{} is not empty",
        folder.display()
    );
    let files = manifest::files(&record.folder())?;
    std::fs::create_dir_all(folder)?;
    for (path, text) in &files {
        let at = folder.join(path);
        if let Some(dir) = at.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(at, text)?;
    }
    change(name, config_path, |table| {
        table.source = None;
        table.git_ref = None;
        table.path = Some(std::path::absolute(folder)?.display().to_string());
        Ok(())
    })?;
    std::fs::remove_dir_all(root().join(name))?;
    Ok(())
}

/// A unified diff per file between two workflows' files, the changed ones.
pub fn changes(before: &[(String, String)], after: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<&String> = before.iter().chain(after).map(|(name, _)| name).collect();
    names.sort();
    names.dedup();
    let find = |files: &[(String, String)], name: &str| {
        files
            .iter()
            .find(|(path, _)| path == name)
            .map(|(_, text)| text.clone())
            .unwrap_or_default()
    };
    names
        .into_iter()
        .filter_map(|name| {
            let (old, new) = (find(before, name), find(after, name));
            (old != new).then(|| diff(name, &old, &new))
        })
        .collect()
}

/// Lines removed and added, by a longest common subsequence: workflow files
/// are small (`MAX_FILE`).
fn diff(name: &str, old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut lcs = vec![vec![0u16; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut out = format!("--- {name}\n+++ {name}\n");
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push_str(&format!(" {}\n", a[i]));
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] > lcs[i + 1][j]) {
            out.push_str(&format!("+{}\n", b[j]));
            j += 1;
        } else {
            out.push_str(&format!("-{}\n", a[i]));
            i += 1;
        }
    }
    out
}

/// The installed files of `name`, for an update's diff.
pub fn installed_files(name: &str) -> Option<Vec<(String, String)>> {
    let record = record(name).ok()??;
    manifest::files(&record.folder()).ok()
}

/// Reads `name`'s table as written, so a change shows before the config
/// reload follows.
pub fn reload(name: &str, config_path: &Path) {
    let table = vendetta_base::install::config::table_in(SECTION, config_path, name)
        .ok()
        .flatten()
        .and_then(|table| toml::Value::Table(table).try_into().ok());
    super::resolve::refresh(name, table.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_marks_lines_removed_and_added() {
        let changes = changes(
            &[("a.md".into(), "one\ntwo\nthree\n".into())],
            &[
                ("a.md".into(), "one\n2\nthree\n".into()),
                ("b.md".into(), "new\n".into()),
            ],
        );
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0], "--- a.md\n+++ a.md\n one\n-two\n+2\n three\n");
        assert!(changes[1].contains("+new"));
    }

    #[test]
    fn a_refused_install_names_its_sources_without_user_info() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(
            repo.join("vendetta-workflow.toml"),
            "vendetta_workflow = 1\nname = \"plain\"\nversion = \"0.1.0\"\n\n[instructions]\nagent = \"agent.md\"\n",
        )
        .unwrap();
        std::fs::write(repo.join("agent.md"), "Say what you changed.\n").unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "."],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "one",
            ],
        ] {
            let mut git = vendetta_instance::command("git");
            assert!(
                git.arg("-C")
                    .arg(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let url = |login: &str, name: &str| format!("https://{login}git.example.test/o/{name}.git");
        let (one, renewed) = (url("me:invented-pw@", "one"), url("me:renewed-pw@", "one"));
        let two = url("me:invented-pw@", "two");
        let gitconfig = temp.path().join("gitconfig");
        std::fs::write(
            &gitconfig,
            format!(
                "[url \"file://{}\"]\n\tinsteadOf = {one}\n\tinsteadOf = {renewed}\n\tinsteadOf = {two}\n",
                repo.display()
            ),
        )
        .unwrap();
        let instance = vendetta_instance::Instance::new("workflow-source");
        instance.set_var("XDG_DATA_HOME", temp.path().join("data"));
        instance.set_var("GIT_CONFIG_GLOBAL", &gitconfig);
        let config = temp.path().join("config.toml");
        instance.run(|| {
            let review = |url: &str| review(&Source::parse(url, None).unwrap()).unwrap();
            let refused = |url: &str, commit: Option<&str>| {
                let error = install(&review(url), commit, None, &config).unwrap_err();
                let error = error.to_string();
                assert!(!error.contains("invented-pw"), "{error}");
                error
            };
            let moved = refused(&one, Some(&"0".repeat(40)));
            assert!(
                moved.contains(&format!("changed: {} is at", url("", "one"))),
                "{moved}"
            );
            install(&review(&one), None, None, &config).unwrap();
            let other = refused(&two, None);
            assert!(
                other.contains(&url("", "one")) && other.contains(&url("", "two")),
                "{other}"
            );
            // Another login to the same repository is no other source.
            install(&review(&renewed), None, None, &config).unwrap();
            assert_eq!(record("plain").unwrap().unwrap().source.given(), renewed);
            let config = std::fs::read_to_string(&config).unwrap();
            assert!(config.contains(&renewed), "{config}");
        });
    }
}
