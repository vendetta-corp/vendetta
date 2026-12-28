//! Projects as records (docs/protocol.md, "Projects"): `list_projects` and
//! `project_set` over `vendetta_projects::projects::registry`'s store (this worker's, or
//! its coordinator's), each project's places as
//! `vendetta_projects::projects::placing` decides them. A launch by record or place is
//! placed before it is routed (`Control::call_local`); one that comes here
//! by another way is refused.

use super::*;
use std::collections::BTreeMap;
use vendetta_protocol::rpc::control::{CheckProjectFile, CheckedProjectFile};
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
    let CheckProjectFile { path } = serde_json::from_value(arguments)?;
    let error = vendetta_projects::projects::file::check_written(
        std::path::Path::new(&path),
        control.master_project(),
    )?;
    Ok(serde_json::to_value(CheckedProjectFile { path, error })?)
}

fn list_projects(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ListProjects = serde_json::from_value(arguments)?;
    vendetta_instance::instance_local! {
        static LAST: std::sync::Mutex<Option<(u64, u64, u64, std::time::Instant, Arc<str>)>> =
            std::sync::Mutex::new(None);
    }
    let scan_gen = scan_generation();
    let pub_gen = crate::control::server::listing_published();
    let state_gen = state_generation();
    if let Some((g, p, sg, when, projects)) = LAST
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        && *g == scan_gen
        && *p == pub_gen
        && *sg == state_gen
        && when.elapsed() < std::time::Duration::from_secs(2)
    {
        return Ok(control.set_raw_reply(Arc::clone(projects)));
    }
    // A read: the worker's newest scan serves its sessions and agent counts,
    // as it does the overview's, instead of a scan of its own.
    let result = control.one_scan(recent_read(), listing)?;
    let raw: Arc<str> = serde_json::to_string(&result)?.into();
    if scan_gen == scan_generation()
        && pub_gen == crate::control::server::listing_published()
        && state_gen == state_generation()
    {
        *LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
            scan_gen,
            pub_gen,
            state_gen,
            std::time::Instant::now(),
            Arc::clone(&raw),
        ));
    }
    Ok(control.set_raw_reply(raw))
}

/// How long the terminal sessions' folders, once filed, stand while the scan
/// shows no session they lacked.
const SESSIONS_FRESH: std::time::Duration = std::time::Duration::from_secs(30);

/// Files each terminal session's folder: a repository open in one is a
/// checkout of its project, agents in it or not. The session's own folder,
/// never each pane's current one, which a shell moves through. The host is
/// asked for them again only when the scan shows a session not filed yet, or
/// after [`SESSIONS_FRESH`]. Never inside a sandbox, whose place is its clone.
pub(super) fn file_sessions(control: &mut Control) {
    /// When they were filed, and the sessions then, each with its own
    /// server: a host's sessions name their lifetimes as its panes do.
    type Filed = Option<(
        std::time::Instant,
        std::collections::BTreeSet<(String, String)>,
    )>;
    vendetta_instance::instance_local! {
        static FILED: std::sync::Mutex<Filed> = std::sync::Mutex::new(None);
    }
    if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_some() {
        return;
    }
    let Ok((_, panes)) = control.snapshot() else {
        return;
    };
    let mut filed = FILED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, sessions)) = filed.as_ref()
        && at.elapsed() < SESSIONS_FRESH
        && panes
            .iter()
            .all(|pane| sessions.contains(&(pane.server.clone(), pane.session.clone())))
    {
        return;
    }
    let Ok((server, sessions)) = control.terminals.sessions() else {
        return;
    };
    for session in &sessions {
        vendetta_projects::projects::registry::locate(&session.cwd);
    }
    let ids = sessions
        .into_iter()
        .map(|session| {
            let of = if session.server.is_empty() {
                server.clone()
            } else {
                session.server
            };
            (of, session.id)
        })
        .collect();
    *filed = Some((std::time::Instant::now(), ids));
}

fn listing(control: &mut Control) -> Result<Value> {
    // Inside a sandbox, its clone is always a checkout of its project, agents
    // in it or not: what the host files as the sandbox's place.
    let inside =
        vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_some();
    if inside && let Some(clone) = vendetta_instance::var_os("VENDETTA_PROJECT_DIR") {
        vendetta_projects::projects::registry::locate(&clone.to_string_lossy());
    }
    file_sessions(control);
    let records = vendetta_projects::projects::registry::records()?;
    // Live agents by project, as `list_agents` files them.
    let listed = control.call("list_agents", json!({}))?;
    let mut agents: BTreeMap<String, u32> = BTreeMap::new();
    for agent in listed["agents"].as_array().into_iter().flatten() {
        if let Some(id) = agent["project_id"].as_str() {
            *agents.entry(id.to_owned()).or_default() += 1;
        }
    }
    let names: Vec<String> = records.iter().map(|record| record.name.clone()).collect();
    let colors =
        vendetta_projects::projects::colors::colors(&names, chrono::Utc::now().timestamp_millis())?;
    let color_of = |name: &str| {
        colors
            .iter()
            .find(|c| c.project == name && c.person.is_none())
            .map_or(0, |c| c.color)
    };
    let known = vendetta_projects::projects::placing::Known::read();
    let projects = records
        .into_iter()
        .map(|mut record| {
            record.color = color_of(&record.name);
            record.default_place =
                vendetta_projects::projects::placing::default_place(&record, &known);
            ListedProject {
                agents: agents.get(&record.id).copied().unwrap_or(0),
                // Once every computer's places are in (`fleet.rs`).
                auto: false,
                auto_here: false,
                places: vendetta_projects::projects::placing::places(&record, &known),
                record,
            }
        })
        .collect();
    vendetta_people::hosts::runs::refresh();
    let runs = known.run_kinds();
    Ok(serde_json::to_value(Projects { projects, runs })?)
}

fn project_set(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: ProjectSet = serde_json::from_value(arguments)?;
    let store = vendetta_projects::projects::registry::store();
    store.writable()?;
    if let Some(place) = args
        .default_place
        .as_ref()
        .filter(|place| *place != vendetta_protocol::rpc::projects::AUTO)
    {
        store.check_place(place)?;
    }
    let before = vendetta_projects::projects::registry::records()?
        .into_iter()
        .find(|record| record.id == args.id);
    let record = store.set(
        &args.id,
        &vendetta_projects::projects::registry::Change {
            name: args.name.as_deref(),
            default_place: args.default_place.as_deref(),
        },
    )?;
    let now = chrono::Utc::now().timestamp_millis();
    // Its colour is kept by name: a renamed project keeps its own.
    if let Some(before) = before.filter(|before| before.name != record.name) {
        let kept =
            vendetta_projects::projects::colors::colors(std::slice::from_ref(&before.name), now)?
                .into_iter()
                .find(|c| c.project == before.name && c.person.is_none())
                .map(|c| c.color);
        if let Some(color) = kept {
            vendetta_projects::projects::colors::recolor(&record.name, color, now)?;
        }
        // Its pin moves with it.
        if vendetta_agents::agents::pins::current()
            .projects
            .contains(&before.name)
            && let Err(error) = vendetta_agents::agents::pins::update(|pins| {
                Ok(pins.rename_project(&before.name, &record.name))
            })
        {
            eprintln!(
                "Projects: {} keeps its pin under its old name {}: {error:#}",
                record.name, before.name
            );
        }
    }
    if let Some(color) = args.color {
        vendetta_projects::projects::colors::recolor(&record.name, color, now)?;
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
