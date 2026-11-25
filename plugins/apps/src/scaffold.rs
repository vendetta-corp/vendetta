//! Making an app: `vendetta apps new` scaffolds one, `check` reports what
//! keeps it from installing, and `add` copies a checked one into the
//! owner's own.

use crate::instances::{assembled, starting_state};
use crate::manifest::{self, Folder};
use crate::store::{Files, write_file};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::path::Path;

const STARTER: &str = include_str!("starter/index.html");
const SCRIPT: &str = include_str!("starter/app.js");
const AGENT: &str = include_str!("starter/AGENT.md");
const STATE: &str = include_str!("starter/state.json");

/// Writes a new app into `dir`, named by its last part.
pub fn new(dir: &Path) -> Result<String> {
    let id = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .context("Name the app's folder")?;
    ensure!(
        manifest::valid_id(&id),
        "The folder's name is the app's id: 1 to 40 of a-z, 0-9, and -"
    );
    ensure!(
        std::fs::read_dir(dir).map_or(true, |mut d| d.next().is_none()),
        "{} is not empty",
        dir.display()
    );
    std::fs::create_dir_all(dir)?;
    let app = serde_json::json!({
        "id": id, "name": "Tracker", "version": "0.1.0",
        "summary": "Tick off items and send what you did to your agent.",
        "icon": "list", "tags": [], "entry": "index.html", "agent": "AGENT.md", "state": "state.json",
    });
    std::fs::write(
        dir.join("app.json"),
        serde_json::to_string_pretty(&app)? + "\n",
    )?;
    std::fs::write(dir.join("index.html"), STARTER)?;
    std::fs::write(dir.join("app.js"), SCRIPT)?;
    std::fs::write(dir.join("AGENT.md"), AGENT)?;
    std::fs::write(dir.join("state.json"), STATE)?;
    Ok(id)
}

/// What `check` found: the folder when it read, and every problem.
pub struct Checked {
    pub folder: Option<Folder>,
    pub problems: Vec<String>,
    pub assembled: usize,
}

pub fn check(dir: &Path) -> Result<Checked> {
    let folder = match Folder::read(dir) {
        Ok(folder) => folder,
        Err(error) => {
            return Ok(Checked {
                folder: None,
                problems: vec![format!("{error:#}")],
                assembled: 0,
            });
        }
    };
    let mut problems = Vec::new();
    let files = Files {
        app: folder.app.clone(),
        bytes: folder
            .app
            .files
            .iter()
            .zip(&folder.bytes)
            .map(|(f, b)| (f.path.clone(), b.clone()))
            .collect::<HashMap<_, _>>(),
    };
    let mut size = 0;
    match assembled(&files) {
        Ok(html) => size = html.len(),
        Err(error) => problems.extend(format!("{error:#}").lines().map(str::to_owned)),
    }
    if let Err(error) = starting_state(&files) {
        problems.push(format!("{error:#}"));
    }
    if folder.app.agent.is_none() {
        problems.push("app.json names no agent notes: add \"agent\": \"AGENT.md\"".into());
    }
    Ok(Checked {
        folder: Some(folder),
        problems,
        assembled: size,
    })
}

/// Copies a read app to `target`, replacing what was there.
pub fn copy(folder: &Folder, target: &Path) -> Result<()> {
    let parent = target.parent().context("No folder")?;
    std::fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".{}.new", folder.app.id));
    let _ = std::fs::remove_dir_all(&staging);
    let mut manifest = folder.app.clone();
    manifest.files.clear();
    write_file(
        &staging.join("app.json"),
        (serde_json::to_string_pretty(&manifest)? + "\n").as_bytes(),
    )?;
    for (file, bytes) in folder.app.files.iter().zip(&folder.bytes) {
        write_file(&staging.join(&file.path), bytes)?;
    }
    let old = parent.join(format!(".{}.old", folder.app.id));
    let _ = std::fs::remove_dir_all(&old);
    if target.exists() {
        std::fs::rename(target, &old)?;
    }
    std::fs::rename(&staging, target)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_app_passes_its_check_and_copies_whole() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("my-tracker");
        assert_eq!(new(&dir).unwrap(), "my-tracker");
        assert!(new(&dir).is_err(), "not over an app");
        let checked = check(&dir).unwrap();
        assert_eq!(checked.problems, Vec::<String>::new());
        assert!(checked.assembled > 0);
        let target = root.path().join("local/my-tracker");
        copy(checked.folder.as_ref().unwrap(), &target).unwrap();
        let copied = Folder::read(&target).unwrap();
        assert_eq!(copied.app, checked.folder.unwrap().app);

        std::fs::write(dir.join("state.json"), "not json").unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<title>x</title><script>fetch('/x')</script>",
        )
        .unwrap();
        let problems = check(&dir).unwrap().problems;
        assert!(
            problems.iter().any(|p| p.contains("calls fetch")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("not JSON")),
            "{problems:?}"
        );
        assert!(new(&root.path().join("Bad Name")).is_err());
    }
}
