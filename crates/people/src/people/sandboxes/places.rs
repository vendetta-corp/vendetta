//! A sandbox as a place projects' agents run (#40, docs/dev/projects.md):
//! what its own worker says of its projects and agents, made the host's.
//! The sandbox's worker keys its records and checkouts by its own view, where
//! it is `host`; here each becomes this sandbox's place, by its name. A
//! sandbox names only its own checkouts: a record or entry that names
//! another place, or an id the sandbox could not have made, is dropped.

use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::projects::{CHATS_ID, HOST, ProjectRecord};

/// The most records one sandbox reports.
pub const MAX_RECORDS: usize = 256;
/// The most checkouts one of its records keeps, as the host's does.
const MAX_CHECKOUTS: usize = 64;
const MAX_ID: usize = 512;
const MAX_PATH: usize = 4096;

/// The sandbox's id as the host keys it: a `local:` id names its place, so a
/// sandbox's `local:host:` is `local:NAME:`; a `git:` id is the same anywhere.
pub fn project_id(sandbox: &str, id: &str) -> Option<String> {
    if id.is_empty() || id.len() > MAX_ID || id.chars().any(char::is_control) {
        return None;
    }
    if id == CHATS_ID || id.starts_with("git:") {
        return Some(id.to_owned());
    }
    let digest = id
        .strip_prefix("local:")?
        .strip_prefix(HOST)?
        .strip_prefix(':')?;
    (!digest.is_empty() && digest.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("local:{sandbox}:{digest}"))
}

fn path_ok(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH && !path.chars().any(char::is_control)
}

/// A sandbox as its reports are read: its name, its clone, and the id of
/// the project its clone is. A sandbox is its own project (owner,
/// 2026-12-04): its clone's id is the sandbox's, whatever its origin, so a
/// checkout of the same repository here stays another project.
pub struct Own {
    pub name: String,
    pub clone: PathBuf,
    pub own_id: Option<String>,
}

/// The id of sandbox `sandbox`'s project: `local:NAME:DIGEST`, by its
/// clone's folder, which stays on its sandbox and is never cloned elsewhere.
/// An attached sandbox's ids are its host's own, and a person's Chats
/// sandbox lists as Chats: neither has one.
pub fn own_id(sandbox: &super::Sandbox) -> Option<String> {
    if sandbox.attached || super::is_chats(&sandbox.name) {
        return None;
    }
    let clone = sandbox
        .clone
        .canonicalize()
        .unwrap_or(sandbox.clone.clone());
    Some(vendetta_base::project_identity::local(
        &clone.join(".git"),
        &sandbox.name,
    ))
}

/// The own project of the sandbox whose repository here, the folder it was
/// made from, is the repository at `main` (its main checkout): that folder
/// and its worktrees are the sandbox project's, not a checkout apart.
pub fn own_id_of_repository(main: &Path) -> Option<String> {
    let main = main.canonicalize().unwrap_or(main.to_path_buf());
    // The worker's links; elsewhere, as a scan's process, the configured ones.
    let sandboxes: Vec<super::Sandbox> = match super::link::links() {
        Some(links) => links
            .all()
            .into_iter()
            .map(|link| link.sandbox.clone())
            .collect(),
        None => super::settings(vendetta_base::config::running().map(ToOwned::to_owned))
            .map(|settings| super::configured(&settings, &vendetta_protocol::state_directory()))
            .unwrap_or_default(),
    };
    sandboxes
        .iter()
        .find(|sandbox| sandbox.repo.canonicalize().is_ok_and(|repo| repo == main))
        .and_then(own_id)
}

impl Own {
    pub fn of(sandbox: &super::Sandbox) -> Self {
        Self {
            name: sandbox.name.clone(),
            clone: sandbox.clone.clone(),
            own_id: own_id(sandbox),
        }
    }

    /// The id the host keys `id` by, for something in checkout `path`.
    fn id(&self, id: &str, path: Option<&str>) -> Option<String> {
        let id = project_id(&self.name, id)?;
        match (&self.own_id, path) {
            (Some(own), Some(path))
                if id != CHATS_ID && Path::new(path).starts_with(&self.clone) =>
            {
                Some(own.clone())
            }
            _ => Some(id),
        }
    }
}

/// The sandbox's records, as checkouts on this sandbox: each record's id
/// keyed as the host keys it, its checkouts its own (`host` there) only.
pub fn records(own: &Own, listed: &Value) -> Vec<ProjectRecord> {
    let sandbox = own.name.as_str();
    let mut records = Vec::new();
    for item in listed["projects"].as_array().into_iter().flatten() {
        if records.len() >= MAX_RECORDS {
            break;
        }
        let Ok(mut record) = serde_json::from_value::<ProjectRecord>(item.clone()) else {
            continue;
        };
        record
            .checkouts
            .retain(|checkout| checkout.place == HOST && path_ok(&checkout.path));
        let clone = record
            .checkouts
            .iter()
            .find(|checkout| Path::new(&checkout.path).starts_with(&own.clone))
            .map(|checkout| checkout.path.clone());
        let Some(id) = own.id(&record.id, clone.as_deref()) else {
            continue;
        };
        // Its own project goes by the sandbox's name, and keeps its origin,
        // from which a launch makes the sandbox again once it is gone.
        if own.own_id.as_deref() == Some(id.as_str()) {
            record.name = sandbox.to_owned();
            record.origin = record
                .id
                .strip_prefix("git:")
                .map(|normalized| format!("https://{normalized}"));
        } else {
            record.origin = None;
        }
        record.id = id;
        record.checkouts.truncate(MAX_CHECKOUTS);
        for checkout in &mut record.checkouts {
            checkout.place = sandbox.to_owned();
        }
        // Where it runs by default there is the sandbox's business: here,
        // this sandbox.
        record.default_place = sandbox.to_owned();
        // Its file is the host's to read and trust (#40 T4).
        record.file = None;
        records.push(record);
    }
    records
}

/// A wrapped agent or history entry of `sandbox`: its `project_id` as the
/// host keys it, and its `checkout` this sandbox's; either dropped when the
/// sandbox's could not be its own.
pub(crate) fn place_entry(own: &Own, entry: &mut Value) {
    let sandbox = own.name.as_str();
    let Some(map) = entry.as_object_mut() else {
        return;
    };
    let path = map
        .get("checkout")
        .and_then(|checkout| checkout["path"].as_str())
        .map(str::to_owned);
    match map
        .get("project_id")
        .and_then(Value::as_str)
        .and_then(|id| own.id(id, path.as_deref()))
    {
        Some(id) => {
            // Shown by its record's name, once the host files it.
            if let Some(name) = vendetta_agents::agents::above::above().project_name(&id) {
                map.insert("project".into(), Value::String(name.clone()));
                map.insert("project_name".into(), Value::String(name));
            }
            map.insert("project_id".into(), Value::String(id));
        }
        None => {
            map.remove("project_id");
            map.remove("project_name");
        }
    }
    let checkout = map.get("checkout").and_then(|checkout| {
        let path = checkout["path"].as_str()?;
        (checkout["place"] == HOST && path_ok(path)).then(|| path.to_owned())
    });
    match checkout {
        Some(path) => {
            map.insert(
                "checkout".into(),
                serde_json::json!({"place": sandbox, "path": path}),
            );
        }
        None => {
            map.remove("checkout");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vendetta_protocol::rpc::projects::Checkout;

    fn lab(own_id: Option<&str>) -> Own {
        Own {
            name: "lab".into(),
            clone: "/s/m/lab".into(),
            own_id: own_id.map(str::to_owned),
        }
    }

    #[test]
    fn a_sandboxes_clone_is_its_own_project_whatever_its_origin_says() {
        vendetta_agents::agents::above::stand_in();
        let listed = json!({"projects": [
            {"id": "git:h.dev/o/lab", "name": "lab-repo", "checkouts": [{"place": "host", "path": "/s/m/lab"}]},
            {"id": "local:host:cd", "name": "other", "checkouts": [{"place": "host", "path": "/s/m/x"}]}]});
        let own = "local:lab:00ff";
        let records = records(&lab(Some(own)), &listed);
        assert_eq!(records[0].id, own);
        assert_eq!(records[0].name, "lab");
        assert_eq!(records[0].origin.as_deref(), Some("https://h.dev/o/lab"));
        // Another repository the sandbox holds stays its own project.
        assert_eq!(records[1].id, "local:lab:cd");
        assert_eq!(records[1].name, "other");
        let mut entry = json!({"project_id": "git:h.dev/o/lab",
                               "checkout": {"place": "host", "path": "/s/m/lab/sub"}});
        place_entry(&lab(Some(own)), &mut entry);
        assert_eq!(entry["project_id"], own);
        let mut elsewhere = json!({"project_id": "git:h.dev/o/api",
                                   "checkout": {"place": "host", "path": "/s/m/api"}});
        place_entry(&lab(Some(own)), &mut elsewhere);
        assert_eq!(elsewhere["project_id"], "git:h.dev/o/api");
    }

    #[test]
    fn a_sandboxes_ids_are_keyed_as_the_host_keys_them() {
        let git = "git:https://git.example.dev/o/r";
        assert_eq!(project_id("lab", git).as_deref(), Some(git));
        assert_eq!(project_id("lab", "chats").as_deref(), Some("chats"));
        assert_eq!(
            project_id("lab", "local:host:ab12").as_deref(),
            Some("local:lab:ab12")
        );
        for bad in [
            "",
            "local:other:ab12",
            "local:host:",
            "local:host:zz",
            "name",
            "git:\n",
        ] {
            assert_eq!(project_id("lab", bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_sandbox_reports_only_its_own_checkouts() {
        let listed = json!({"projects": [
            {"id": "git:https://h/o/r", "name": "r", "default_place": "host",
             "checkouts": [{"place": "host", "path": "/s/m/r"}, {"place": "other", "path": "/x"},
                           {"place": "host", "path": "relative"}],
             "file": {"branch": "main", "commit": "c", "blob": "b", "state": "trusted"}},
            {"id": "local:elsewhere:ab", "name": "bad"},
            {"id": "chats", "name": "Chats", "chats": true}]});
        let records = records(&lab(None), &listed);
        assert_eq!(records.len(), 2);
        assert_eq!(
            records[0].checkouts,
            [Checkout {
                place: "lab".into(),
                path: "/s/m/r".into(),
                ..Checkout::default()
            }]
        );
        assert_eq!(records[0].default_place, "lab");
        assert!(records[0].file.is_none());
        assert!(records[1].chats);
    }

    #[test]
    fn an_entry_carries_its_project_and_checkout_on_this_sandbox() {
        vendetta_agents::agents::above::stand_in();
        let mut entry = json!({"project_id": "local:host:ab",
                               "checkout": {"place": "host", "path": "/s/m/r"}});
        place_entry(&lab(None), &mut entry);
        assert_eq!(entry["project_id"], "local:lab:ab");
        assert_eq!(entry["checkout"], json!({"place": "lab", "path": "/s/m/r"}));
        let mut foreign =
            json!({"project_id": "x", "checkout": {"place": "elsewhere", "path": "/x"}});
        place_entry(&lab(None), &mut foreign);
        assert!(foreign.get("project_id").is_none() && foreign.get("checkout").is_none());
    }
}
