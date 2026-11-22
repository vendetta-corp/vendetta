//! Each project's colour, 0 to 11, which every client draws its agents in:
//! given once when a project is first listed, the most unlike those of the
//! projects listed with it, and kept until the owner picks another; and its
//! folder, once the worker has seen one, so a new agent can start there after
//! its last agent and terminal session are gone.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const FILE: &str = "canvas.json";
/// The most projects kept.
const LIMIT: usize = 500;
/// The longest project name `recolor` keeps, in bytes.
const MAX_PROJECT: usize = 256;
const MAX_BYTES: u64 = 1024 * 1024;
/// The colours, each the most unlike those before it.
const COLORS: [u32; 12] = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Project {
    color: u32,
    /// When it was given or last changed.
    #[serde(default)]
    at_ms: i64,
    /// The folder its agents last ran in, as a session, history, or its
    /// project file names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    projects: BTreeMap<String, Project>,
}

/// The name a project another person shares is kept under: apart from a
/// same-named project of the owner's, and from anyone else's. A NUL is in no
/// project name.
pub(crate) fn shared_project(person: &str, project: &str) -> String {
    format!("{project}\0{person}")
}

fn split_shared(project: &str) -> (&str, Option<&str>) {
    match project.split_once('\0') {
        Some((name, person)) => (name, Some(person)),
        None => (project, None),
    }
}

/// Gives each of `projects` without one a colour, kept from then on: the
/// first that none of the others has, or else the least used.
fn color(saved: &mut Saved, projects: &[String], now_ms: i64) -> bool {
    let mut changed = false;
    for project in projects {
        if saved.projects.contains_key(project) {
            continue;
        }
        let used: Vec<u32> = projects
            .iter()
            .filter_map(|other| saved.projects.get(other))
            .map(|other| other.color)
            .collect();
        let color = COLORS
            .into_iter()
            .min_by_key(|color| used.iter().filter(|used| *used == color).count())
            .unwrap_or_default();
        saved.projects.insert(
            project.clone(),
            Project {
                color,
                at_ms: now_ms,
                folder: None,
            },
        );
        changed = true;
    }
    changed | prune(saved, projects)
}

/// Keeps at most `LIMIT`: those not in `live` go first, the oldest first.
fn prune(saved: &mut Saved, live: &[String]) -> bool {
    let excess = saved.projects.len().saturating_sub(LIMIT);
    if excess == 0 {
        return false;
    }
    let mut gone: Vec<(i64, String)> = saved
        .projects
        .iter()
        .filter(|(key, _)| !live.contains(key))
        .map(|(key, project)| (project.at_ms, key.clone()))
        .collect();
    gone.sort();
    for (_, key) in gone.into_iter().take(excess) {
        saved.projects.remove(&key);
    }
    true
}

/// Gives any project another of the colours, kept from then on, whether or
/// not it is listed now.
pub(crate) fn recolor(project: &str, color: u32, now_ms: i64) -> Result<()> {
    ensure!(
        COLORS.contains(&color),
        "A project color is 0 to {}",
        COLORS.len() - 1
    );
    let (name, _) = split_shared(project);
    ensure!(
        !name.is_empty() && name.len() <= MAX_PROJECT && !name.chars().any(char::is_control),
        "Invalid project name"
    );
    update(|saved| set_color(saved, project, color, now_ms) | prune(saved, &[project.to_owned()]))?;
    Ok(())
}

fn set_color(saved: &mut Saved, project: &str, color: u32, now_ms: i64) -> bool {
    match saved.projects.get_mut(project) {
        Some(entry) if entry.color == color => false,
        Some(entry) => {
            entry.color = color;
            entry.at_ms = now_ms;
            true
        }
        None => {
            saved.projects.insert(
                project.to_owned(),
                Project {
                    color,
                    at_ms: now_ms,
                    folder: None,
                },
            );
            true
        }
    }
}

/// Every kept project colour, after giving each of `projects` without one
/// its own: `{project, person?, color}`.
pub(crate) fn colors(projects: &[String], now_ms: i64) -> Result<Vec<Value>> {
    let saved = update(|saved| color(saved, projects, now_ms))?;
    Ok(saved
        .projects
        .iter()
        .map(|(project, saved)| {
            let (name, person) = split_shared(project);
            let mut value = json!({"project": name, "color": saved.color});
            if let Some(person) = person {
                value["person"] = json!(person);
            }
            value
        })
        .collect())
}

/// Keeps the folder each of `found`'s projects, by name, was last seen in:
/// one new to the list gets its colour too. A shared project, or a folder
/// that is not an absolute path, is not kept.
pub(crate) fn remember(found: &[(String, String)], now_ms: i64) -> Result<()> {
    update(|saved| learn(saved, found, now_ms))?;
    Ok(())
}

fn learn(saved: &mut Saved, found: &[(String, String)], now_ms: i64) -> bool {
    let found: Vec<&(String, String)> = found
        .iter()
        .filter(|(name, folder)| {
            !name.is_empty()
                && name.len() <= MAX_PROJECT
                && !name.chars().any(char::is_control)
                && Path::new(folder).is_absolute()
                && !folder.chars().any(char::is_control)
        })
        .collect();
    let names: Vec<String> = found.iter().map(|(name, _)| name.clone()).collect();
    let mut changed = color(saved, &names, now_ms);
    for (name, folder) in found {
        if let Some(project) = saved.projects.get_mut(name)
            && project.folder.as_deref() != Some(folder.as_str())
        {
            project.folder = Some(folder.clone());
            changed = true;
        }
    }
    changed
}

/// Every kept project's folder, by name: the owner's own projects only.
pub(crate) fn folders() -> Result<Vec<(String, String)>> {
    Ok(known(&update(|_| false)?))
}

fn known(saved: &Saved) -> Vec<(String, String)> {
    saved
        .projects
        .iter()
        .filter(|(name, _)| split_shared(name).1.is_none())
        .filter_map(|(name, project)| Some((name.clone(), project.folder.clone()?)))
        .collect()
}

/// Reads the saved colours under their lock, lets `change` edit them, and
/// saves them when `change` says they changed.
fn update(change: impl FnOnce(&mut Saved) -> bool) -> Result<Saved> {
    update_in(&vendetta_protocol::state_directory(), change)
}

fn update_in(dir: &Path, change: impl FnOnce(&mut Saved) -> bool) -> Result<Saved> {
    vendetta_protocol::private_state_directory(dir)?;
    let lock = vendetta_protocol::open_state_file(dir, "canvas.lock", true)?;
    lock.lock()?;
    let mut saved = read(dir)?;
    if change(&mut saved) {
        write(dir, &saved)?;
    }
    Ok(saved)
}

fn read(dir: &Path) -> Result<Saved> {
    let file = match vendetta_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Saved::default());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "The saved project colors exceed their size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved project colors")
}

fn write(dir: &Path, saved: &Saved) -> Result<()> {
    let raw = serde_json::to_vec(saved)?;
    let temporary = dir.join(format!(
        "{}.canvas.tmp",
        vendetta_protocol::process::uuid()?
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, dir.join(FILE))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_project_is_named_apart() {
        let shared = shared_project("georgi", "groceries");
        assert_ne!(shared, "groceries");
        assert_eq!(split_shared(&shared), ("groceries", Some("georgi")));
        assert_eq!(split_shared("groceries"), ("groceries", None));
    }

    #[test]
    fn projects_keep_distinct_colors_and_reuse_the_least_used() {
        let mut saved = Saved::default();
        let names: Vec<String> = (0..14).map(|index| format!("p{index:02}")).collect();
        assert!(color(&mut saved, &names[..3], 1));
        let colors = |saved: &Saved, names: &[String]| -> Vec<u32> {
            names
                .iter()
                .map(|name| saved.projects[name].color)
                .collect()
        };
        assert_eq!(colors(&saved, &names[..3]), [0, 6, 3]);
        assert!(!color(&mut saved, &names[..3], 2), "colors stay");
        // A project that comes back keeps its color; a new one takes the next free.
        assert!(color(&mut saved, &[names[1].clone(), names[3].clone()], 3));
        assert_eq!(saved.projects[&names[1]].color, 6);
        assert_eq!(saved.projects[&names[3]].color, 0);
        let mut saved = Saved::default();
        color(&mut saved, &names, 4);
        let all = colors(&saved, &names);
        assert_eq!(&all[..12], COLORS);
        assert_eq!(&all[12..], [0, 6]);
    }

    #[test]
    fn a_project_takes_the_color_it_is_given_and_keeps_it() {
        let mut saved = Saved::default();
        color(&mut saved, &["alpha".to_owned()], 1);
        assert_eq!(saved.projects["alpha"].color, 0);
        assert!(set_color(&mut saved, "alpha", 7, 2));
        assert!(!set_color(&mut saved, "alpha", 7, 3));
        assert!(
            !color(&mut saved, &["alpha".to_owned()], 4),
            "a chosen color stays"
        );
        assert!(set_color(
            &mut saved,
            &shared_project("ana", "theirs"),
            3,
            1
        ));
        color(&mut saved, &["alpha".to_owned()], 5);
        assert_eq!(saved.projects["alpha"].color, 7);
        assert_eq!(saved.projects[&shared_project("ana", "theirs")].color, 3);
    }

    #[test]
    fn the_newest_and_those_listed_are_kept() {
        let mut saved = Saved::default();
        for index in 0..LIMIT + 3 {
            saved.projects.insert(
                format!("p{index}"),
                Project {
                    color: 0,
                    at_ms: index as i64,
                    folder: None,
                },
            );
        }
        assert!(prune(&mut saved, &["p0".to_owned()]));
        assert_eq!(saved.projects.len(), LIMIT);
        assert!(saved.projects.contains_key("p0"));
        assert!(!saved.projects.contains_key("p3") && saved.projects.contains_key("p4"));
    }

    #[test]
    fn a_projects_folder_is_kept_with_its_color_and_follows_it() {
        let mut saved = Saved::default();
        let found = |name: &str, folder: &str| (name.to_owned(), folder.to_owned());
        assert!(learn(
            &mut saved,
            &[
                found("shkolo-calendar", "/home/me/projects/shkolo-calendar"),
                found("relative", "projects/relative"),
                found(&shared_project("ana", "recipes"), "/home/ana/recipes"),
            ],
            1
        ));
        assert_eq!(
            known(&saved),
            [(
                "shkolo-calendar".to_owned(),
                "/home/me/projects/shkolo-calendar".to_owned()
            )]
        );
        let color = saved.projects["shkolo-calendar"].color;
        assert!(!learn(
            &mut saved,
            &[found(
                "shkolo-calendar",
                "/home/me/projects/shkolo-calendar"
            )],
            2
        ));
        assert!(learn(
            &mut saved,
            &[found("shkolo-calendar", "/srv/shkolo-calendar")],
            3
        ));
        assert_eq!(saved.projects["shkolo-calendar"].color, color);
        assert_eq!(known(&saved)[0].1, "/srv/shkolo-calendar");
    }

    #[test]
    fn the_saved_colors_are_private_and_survive_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        update_in(&state, |saved| set_color(saved, "p", 9, 6)).unwrap();
        let saved = update_in(&state, |_| false).unwrap();
        assert_eq!(
            saved.projects["p"],
            Project {
                color: 9,
                at_ms: 6,
                folder: None
            }
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(state.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn recolor_refuses_a_color_or_name_it_cannot_keep() {
        for (project, color) in [
            ("p", 12),
            ("", 1),
            ("a\nb", 1),
            (&"p".repeat(MAX_PROJECT + 1) as &str, 1),
        ] {
            assert!(recolor(project, color, 0).is_err(), "{project:?} {color}");
        }
    }
}
