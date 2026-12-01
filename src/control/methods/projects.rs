//! Projects as records (docs/protocol.md, "Projects"): `list_projects` and
//! `project_set` over `crate::projects::registry`'s store (this worker's, or
//! its coordinator's), each project's places as
//! `crate::projects::placing` decides them. A launch by record or place is
//! placed before it is routed (`Control::call_local`); one that comes here
//! by another way is refused.

use super::*;
use std::collections::BTreeMap;
use vendetta_protocol::rpc::projects::{
    HOST, ListProjects, ListedProject, ProjectSet, Projects, refusals,
};

pub(super) const METHODS: &[Method] = &[
    ("list_projects", list_projects),
    ("project_set", project_set),
    ("check_project_file", check_project_file),
];

/// A `vendetta.toml` as an agent just wrote it: `{error}`, null when it checks.
fn check_project_file(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let path = arguments["path"]
        .as_str()
        .context("check_project_file takes {path}")?;
    let error =
        crate::projects::file::check_written(std::path::Path::new(path), control.master_project())?;
    Ok(json!({ "path": path, "error": error }))
}

fn list_projects(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ListProjects = serde_json::from_value(arguments)?;
    // A read: the worker's newest scan serves its sessions and agent counts,
    // as it does the overview's, instead of a scan of its own.
    control.one_scan(recent_read(), listing)
}

/// How long the terminal sessions' folders, once filed, stand while the scan
/// shows no session they lacked.
const SESSIONS_FRESH: std::time::Duration = std::time::Duration::from_secs(30);

/// Files each terminal session's folder: a repository open in one is a
/// checkout of its project, agents in it or not. The session's own folder,
/// never each pane's current one, which a shell moves through. The host is
/// asked for them again only when the scan shows a session not filed yet, or
/// after [`SESSIONS_FRESH`].
fn file_sessions(control: &mut Control) {
    /// When they were filed, the host's server, and its sessions then.
    type Filed = Option<(
        std::time::Instant,
        String,
        std::collections::BTreeSet<String>,
    )>;
    static FILED: std::sync::Mutex<Filed> = std::sync::Mutex::new(None);
    let Ok((_, panes)) = control.snapshot() else {
        return;
    };
    let mut filed = FILED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, server, sessions)) = filed.as_ref()
        && at.elapsed() < SESSIONS_FRESH
        && panes
            .iter()
            .filter(|pane| pane.server == *server)
            .all(|pane| sessions.contains(&pane.session))
    {
        return;
    }
    let Ok((server, sessions)) = control.host.sessions() else {
        return;
    };
    for session in &sessions {
        crate::projects::registry::locate(&session.cwd);
    }
    let ids = sessions.into_iter().map(|session| session.id).collect();
    *filed = Some((std::time::Instant::now(), server, ids));
}

fn listing(control: &mut Control) -> Result<Value> {
    // Inside a machine, its clone is always a checkout of its project, agents
    // in it or not: what the host files as the machine's place.
    let inside = std::env::var_os(crate::people::machines::INSIDE_ENV).is_some();
    if inside && let Some(clone) = std::env::var_os("VENDETTA_PROJECT_DIR") {
        crate::projects::registry::locate(&clone.to_string_lossy());
    }
    // A machine's is its clone, filed above, and its host's read of it stays quick.
    if !inside {
        file_sessions(control);
    }
    let records = crate::projects::registry::records()?;
    // Live agents by project, as `list_agents` files them.
    let listed = control.call("list_agents", json!({}))?;
    let mut agents: BTreeMap<String, u32> = BTreeMap::new();
    for agent in listed["agents"].as_array().into_iter().flatten() {
        if let Some(id) = agent["project_id"].as_str() {
            *agents.entry(id.to_owned()).or_default() += 1;
        }
    }
    let names: Vec<String> = records.iter().map(|record| record.name.clone()).collect();
    let colors = crate::projects::colors::colors(&names, chrono::Utc::now().timestamp_millis())?;
    let color_of = |name: &str| {
        colors
            .iter()
            .find(|c| c["project"] == name && c.get("person").is_none())
            .and_then(|c| c["color"].as_u64())
            .unwrap_or(0) as u32
    };
    let known = crate::projects::placing::Known::read();
    let projects = records
        .into_iter()
        .map(|mut record| {
            record.color = color_of(&record.name);
            ListedProject {
                agents: agents.get(&record.id).copied().unwrap_or(0),
                places: crate::projects::placing::places(&record, &known),
                record,
            }
        })
        .collect();
    Ok(serde_json::to_value(Projects { projects })?)
}

fn project_set(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: ProjectSet = serde_json::from_value(arguments)?;
    let store = crate::projects::registry::store();
    store.writable()?;
    if let Some(place) = &args.default_place {
        store.check_place(place)?;
    }
    let before = crate::projects::registry::records()?
        .into_iter()
        .find(|record| record.id == args.id);
    let record = store.set(
        &args.id,
        &crate::projects::registry::Change {
            name: args.name.as_deref(),
            default_place: args.default_place.as_deref(),
        },
    )?;
    let now = chrono::Utc::now().timestamp_millis();
    // Its colour is kept by name: a renamed project keeps its own.
    if let Some(before) = before.filter(|before| before.name != record.name) {
        let kept = crate::projects::colors::colors(std::slice::from_ref(&before.name), now)?
            .into_iter()
            .find(|c| c["project"] == before.name.as_str() && c.get("person").is_none())
            .and_then(|c| c["color"].as_u64());
        if let Some(color) = kept {
            crate::projects::colors::recolor(&record.name, color as u32, now)?;
        }
    }
    if let Some(color) = args.color {
        crate::projects::colors::recolor(&record.name, color, now)?;
    }
    Ok(serde_json::to_value(record)?)
}

/// A launch by record or place, refused until launches use records.
pub(super) fn refuse_unplaced(args: &vendetta_protocol::rpc::launch::CreateAgent) -> Result<()> {
    ensure!(
        args.project_id.is_empty(),
        "A launch by project_id is not served yet: give its cwd"
    );
    if let Some(place) = args.place.as_deref().filter(|place| *place != HOST) {
        bail!("{}: no place is named {place}", refusals::PLACE_UNKNOWN);
    }
    ensure!(
        args.subdir.is_none(),
        "subdir is for a launch by project_id"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::launch::CreateAgent;

    #[test]
    fn a_launch_by_record_or_place_is_refused_until_records_exist() {
        assert!(refuse_unplaced(&CreateAgent::default()).is_ok());
        let host = CreateAgent {
            place: Some("host".into()),
            ..CreateAgent::default()
        };
        assert!(refuse_unplaced(&host).is_ok());
        for (args, code) in [
            (
                CreateAgent {
                    project_id: "git:git.example.dev/o/r".into(),
                    ..CreateAgent::default()
                },
                "A launch by project_id",
            ),
            (
                CreateAgent {
                    place: Some("lab".into()),
                    ..CreateAgent::default()
                },
                refusals::PLACE_UNKNOWN,
            ),
        ] {
            let error = refuse_unplaced(&args).unwrap_err().to_string();
            assert!(error.starts_with(code), "{error}");
        }
        let subdir = CreateAgent {
            subdir: Some("src".into()),
            ..CreateAgent::default()
        };
        assert!(refuse_unplaced(&subdir).is_err());
    }
}
