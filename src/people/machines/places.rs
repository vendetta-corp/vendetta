//! A machine as a place projects' agents run (#40, docs/dev/projects.md):
//! what its own worker says of its projects and agents, made the host's.
//! The machine's worker keys its records and checkouts by its own view, where
//! it is `host`; here each becomes this machine's place, by its name. A
//! machine names only its own checkouts: a record or entry that names
//! another place, or an id the machine could not have made, is dropped.

use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::projects::{CHATS_ID, HOST, ProjectRecord};

/// The most records one machine reports.
pub const MAX_RECORDS: usize = 256;
/// The most checkouts one of its records keeps, as the host's does.
const MAX_CHECKOUTS: usize = 64;
const MAX_ID: usize = 512;
const MAX_PATH: usize = 4096;

/// The machine's id as the host keys it: a `local:` id names its place, so a
/// machine's `local:host:` is `local:NAME:`; a `git:` id is the same anywhere.
pub fn project_id(machine: &str, id: &str) -> Option<String> {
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
        .then(|| format!("local:{machine}:{digest}"))
}

fn path_ok(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH && !path.chars().any(char::is_control)
}

/// A machine as its reports are read: its name, its clone, and the id of the
/// repository it is a clone of, as this computer reads it. The clone is that
/// repository's checkout, whatever its own origin says (a clone made from the
/// repository's folder names that folder, which reads as a `local:` id there).
pub struct Own {
    pub name: String,
    pub clone: PathBuf,
    pub repo_id: Option<String>,
}

impl Own {
    pub fn of(machine: &super::Machine) -> Self {
        // An attached machine's repository is its box's: its own worker's ids stand.
        if machine.attached {
            return Self {
                name: machine.name.clone(),
                clone: machine.clone.clone(),
                repo_id: None,
            };
        }
        // Its repository's here; with that folder no repository any more,
        // the id it had as one, never one named after the machine.
        let repo_id = Some(match crate::projects::identity::root(&machine.repo) {
            Some(root) => crate::projects::identity::id(&root, HOST),
            None => {
                let repo = machine.repo.canonicalize().unwrap_or(machine.repo.clone());
                crate::projects::identity::local(&repo.join(".git"), HOST)
            }
        });
        Self {
            name: machine.name.clone(),
            clone: machine.clone.clone(),
            repo_id,
        }
    }

    /// The id the host keys `id` by, for something in checkout `path`.
    fn id(&self, id: &str, path: Option<&str>) -> Option<String> {
        let id = project_id(&self.name, id)?;
        match (&self.repo_id, path) {
            (Some(repo), Some(path))
                if id != CHATS_ID && Path::new(path).starts_with(&self.clone) =>
            {
                Some(repo.clone())
            }
            _ => Some(id),
        }
    }
}

/// The machine's records, as checkouts on this machine: each record's id
/// keyed as the host keys it, its checkouts its own (`host` there) only.
pub fn records(own: &Own, listed: &Value) -> Vec<ProjectRecord> {
    let machine = own.name.as_str();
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
        record.id = id;
        record.checkouts.truncate(MAX_CHECKOUTS);
        for checkout in &mut record.checkouts {
            checkout.place = machine.to_owned();
        }
        // Where it runs by default there is the machine's business: here,
        // this machine.
        record.default_place = machine.to_owned();
        // Its file is the host's to read and trust (#40 T4).
        record.file = None;
        records.push(record);
    }
    records
}

/// A wrapped agent or history entry of `machine`: its `project_id` as the
/// host keys it, and its `checkout` this machine's; either dropped when the
/// machine's could not be its own.
pub fn place_entry(own: &Own, entry: &mut Value) {
    let machine = own.name.as_str();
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
            if let Some(name) = crate::projects::registry::name_of(&id) {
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
                serde_json::json!({"place": machine, "path": path}),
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

    fn lab(repo_id: Option<&str>) -> Own {
        Own {
            name: "lab".into(),
            clone: "/s/m/lab".into(),
            repo_id: repo_id.map(str::to_owned),
        }
    }

    #[test]
    fn a_machines_clone_is_its_repositorys_checkout_whatever_its_origin_says() {
        let listed = json!({"projects": [
            {"id": "local:host:ab", "name": "lab", "checkouts": [{"place": "host", "path": "/s/m/lab"}]},
            {"id": "local:host:cd", "name": "other", "checkouts": [{"place": "host", "path": "/s/m/x"}]}]});
        let repo = "git:h.dev/o/lab";
        let records = records(&lab(Some(repo)), &listed);
        assert_eq!(records[0].id, repo);
        assert_eq!(records[1].id, "local:lab:cd");
        let mut entry = json!({"project_id": "local:host:ab",
                               "checkout": {"place": "host", "path": "/s/m/lab"}});
        place_entry(&lab(Some(repo)), &mut entry);
        assert_eq!(entry["project_id"], repo);
    }

    #[test]
    fn a_machines_ids_are_keyed_as_the_host_keys_them() {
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
    fn a_machine_reports_only_its_own_checkouts() {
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
    fn an_entry_carries_its_project_and_checkout_on_this_machine() {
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
