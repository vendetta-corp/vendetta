//! Making an app: `vendetta apps new` scaffolds one, `check` reports what
//! keeps it from being added, and `add` copies a checked one into the
//! owner's own.

use crate::instances::{assembled, preview_state, starting_state};
use crate::manifest::{self, Folder};
use crate::store::{Files, write_file};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::path::Path;

const STARTER: &str = include_str!("starter/index.html");
const SCRIPT: &str = include_str!("starter/app.js");
const AGENT: &str = include_str!("starter/AGENT.md");
const STATE: &str = include_str!("starter/state.json");
const PREVIEW: &str = include_str!("starter/preview.json");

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
        "preview_state": "preview.json",
    });
    std::fs::write(
        dir.join("app.json"),
        serde_json::to_string_pretty(&app)? + "\n",
    )?;
    std::fs::write(dir.join("index.html"), STARTER)?;
    std::fs::write(dir.join("app.js"), SCRIPT)?;
    std::fs::write(dir.join("AGENT.md"), AGENT)?;
    std::fs::write(dir.join("state.json"), STATE)?;
    std::fs::write(dir.join("preview.json"), PREVIEW)?;
    Ok(id)
}

/// The first line of the agent notes `add --from-page` writes, which `check`
/// refuses until the notes are written.
pub const STUB: &str = "<!-- vendetta apps: replace this stub with the app's notes -->";
/// The summary `add --from-page` writes, refused the same way.
const STUB_SUMMARY: &str = "Write one line on what this app does";

/// An app id from a page's name: lowercase, a leading date dropped, other
/// characters as `-`.
pub fn id_from(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let dated = bytes.len() > 11
        && bytes[..10].iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
        && bytes[10] == b'-';
    let rest = if dated { &lower[11..] } else { &lower[..] };
    let mut id = String::new();
    for ch in rest.chars() {
        let ch = if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            ch
        } else {
            '-'
        };
        if !(ch == '-' && (id.is_empty() || id.ends_with('-'))) {
            id.push(ch);
        }
    }
    let id: String = id.trim_end_matches('-').chars().take(40).collect();
    let id = id.trim_end_matches('-').to_owned();
    if id.is_empty() { "page".into() } else { id }
}

/// Writes an app into `dir` from a pages-folder page: the page as
/// `index.html`, its state as `state.json`, and stub notes and summary that
/// `check` refuses until written.
pub fn from_page(page: &Path, dir: &Path) -> Result<String> {
    let html =
        std::fs::read_to_string(page).with_context(|| format!("Cannot read {}", page.display()))?;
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
    let name = page.file_name().unwrap_or_default().to_string_lossy();
    let state_path = page.with_file_name(format!(
        "{}.state.json",
        name.strip_suffix(".html").unwrap_or(&name)
    ));
    let state = std::fs::read(&state_path).ok();
    std::fs::create_dir_all(dir)?;
    let title = crate::instances::title_of(&html).unwrap_or_else(|| id.clone());
    let mut app = serde_json::json!({
        "id": id, "name": title.chars().take(60).collect::<String>(), "version": "0.1.0",
        "summary": STUB_SUMMARY, "icon": "list", "tags": [], "entry": "index.html", "agent": "AGENT.md",
    });
    if state.is_some() {
        app["state"] = serde_json::json!("state.json");
    }
    std::fs::write(
        dir.join("app.json"),
        serde_json::to_string_pretty(&app)? + "\n",
    )?;
    std::fs::write(dir.join("index.html"), html)?;
    if let Some(state) = state {
        std::fs::write(dir.join("state.json"), state)?;
    }
    std::fs::write(
        dir.join("AGENT.md"),
        format!(
            "{STUB}\n# {title}\n\nWhat the app is for, and when to use it.\n\nState (`state.json`): its keys, which \
             you write and which the page writes.\n\nWhat the page sends, and what to do with it.\n"
        ),
    )?;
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
    if folder.app.preview_state.is_some()
        && let Err(error) = preview_state(&files)
    {
        problems.push(format!("{error:#}"));
    }
    if folder.app.summary == STUB_SUMMARY {
        problems.push(
            "app.json's summary is still the stub: write one line on what the app does".into(),
        );
    }
    if files
        .text(folder.app.agent.as_deref())
        .is_some_and(|notes| notes.contains(STUB))
    {
        problems.push(format!(
            "{} is still the stub: write what the app is for, its state's keys (yours and the \
             page's), what the page sends, and what to do with it; then remove the stub's first line",
            folder.app.agent.as_deref().unwrap_or_default()
        ));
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
    fn a_page_becomes_an_app_once_its_notes_are_written() {
        assert_eq!(id_from("2026-10-29-Arms delts"), "arms-delts");
        assert_eq!(id_from("Meal plan!"), "meal-plan");
        assert_eq!(id_from("..."), "page");
        let root = tempfile::tempdir().unwrap();
        let pages = root.path().join("pages");
        std::fs::create_dir(&pages).unwrap();
        let page = pages.join("2026-10-29-meals.html");
        std::fs::write(
            &page,
            STARTER.replace("<script src=\"app.js\"></script>", ""),
        )
        .unwrap();
        std::fs::write(pages.join("2026-10-29-meals.state.json"), "{\"version\":1}").unwrap();
        let dir = root.path().join("meals");
        assert_eq!(from_page(&page, &dir).unwrap(), "meals");
        assert_eq!(
            std::fs::read_to_string(dir.join("state.json")).unwrap(),
            "{\"version\":1}"
        );
        let problems = check(&dir).unwrap().problems;
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems
                .iter()
                .any(|p| p.starts_with("AGENT.md is still the stub"))
        );
        std::fs::write(dir.join("AGENT.md"), "# Meals\n\nNotes.").unwrap();
        let manifest = std::fs::read_to_string(dir.join("app.json"))
            .unwrap()
            .replace(STUB_SUMMARY, "Plan meals.");
        std::fs::write(dir.join("app.json"), manifest).unwrap();
        assert_eq!(check(&dir).unwrap().problems, Vec::<String>::new());
    }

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

        assert_eq!(copied.app.preview_state.as_deref(), Some("preview.json"));
        std::fs::write(dir.join("preview.json"), "[").unwrap();
        let problems = check(&dir).unwrap().problems;
        assert!(
            problems
                .iter()
                .any(|p| p.contains("preview.json is not JSON")),
            "{problems:?}"
        );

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
