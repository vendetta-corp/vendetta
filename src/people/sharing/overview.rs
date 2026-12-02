//! `people_overview` (docs/dev/plans/sharing.md, "`people_overview {}`"):
//! one read for People, a person, and each project screen, on the admin's
//! worker; on a person's, their own view with what the admin gives them.
//! Also `people_connect`, the one address a person connects a device at.

use super::catalog;
use super::resolve::{Resolved, Source, resolve_in};
use super::store::{self, Store, To};
use crate::control::methods::Control;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};

/// What turning a person's Master off asks first.
pub(crate) const MASTER_OFF_CONFIRM: &str = "Their Master stops and goes from their chats. Their Chats container stops with it; their other chats there can be resumed. Turning it on again starts a new Master.";

pub(super) fn route(control: &mut Control, name: &str, args: &Value) -> Result<Value> {
    let _ = args;
    match name {
        "people_overview" if crate::people::admin::is_admin() => overview(control),
        "people_overview" => person_view(control),
        _ => bail!("Unknown sharing method {name}"),
    }
}

/// Each person's projects as their link last listed them: names and machine
/// states, never chats.
type Listed = Mutex<BTreeMap<String, Vec<(String, String)>>>;

fn listed() -> &'static Listed {
    static LISTED: OnceLock<Listed> = OnceLock::new();
    LISTED.get_or_init(Mutex::default)
}

/// The admin's link read a person's `projects {}`: their container projects
/// and states, kept for the overview. Returns whether they changed.
pub(crate) fn keep_projects(person: &str, projects: &Value) -> bool {
    let machines: Vec<(String, String)> = projects["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|project| {
            let machine = &project["machine"];
            Some((
                machine["name"].as_str()?.to_owned(),
                machine["state"].as_str().unwrap_or("absent").to_owned(),
            ))
        })
        .take(64)
        .collect();
    let before = listed()
        .lock()
        .unwrap()
        .insert(person.to_owned(), machines.clone());
    // A project they removed takes its sharing with it.
    if let Some(before) = &before {
        for (gone, _) in before
            .iter()
            .filter(|(name, _)| !machines.iter().any(|(kept, _)| kept == name))
        {
            let forgot = store::change(&super::admin_state(), |sharing| {
                Ok(sharing.forget_project(Some(person), gone))
            });
            if let Err(error) = forgot {
                eprintln!("Sharing of {person}'s {gone} kept: {error:#}");
            }
        }
    }
    before != Some(machines)
}

/// A person's projects: as their link listed them, and those their machines
/// asked the proxies for before their container exists (`absent`).
fn projects_of(person: &str) -> Vec<(String, String)> {
    let mut projects = listed()
        .lock()
        .unwrap()
        .get(person)
        .cloned()
        .unwrap_or_default();
    for machine in crate::proxies::reported_machines()
        .get(person)
        .into_iter()
        .flatten()
    {
        if !projects.iter().any(|(name, _)| name == machine) {
            projects.push((machine.clone(), "absent".to_owned()));
        }
    }
    projects
}

/// Whether each person's machine took the admin's Claude login when its
/// container was made, as `proxy_target` last answered: `PERSON/MACHINE`.
fn claude_given() -> &'static Mutex<BTreeMap<String, bool>> {
    static GIVEN: OnceLock<Mutex<BTreeMap<String, bool>>> = OnceLock::new();
    GIVEN.get_or_init(Mutex::default)
}

/// `proxy_target` answered `given` for a person's machine.
pub(crate) fn record_claude(person: &str, machine: &str, given: bool) {
    claude_given()
        .lock()
        .unwrap()
        .insert(format!("{person}/{machine}"), given);
}

/// The source a list's own switches turn on: the target's level.
fn own_source(to: &To) -> Source {
    match to {
        To::Everyone => Source::Everyone,
        To::Person(_) => Source::Person,
        To::Project { .. } | To::Host => Source::Project,
    }
}

/// Claude's source as a list's Claude item carries it: what it uses now,
/// the source named on this list's own entry (`here`), the worker's
/// default, and whether the apps offer the choice (joined to a
/// coordinator, or a source named).
fn login(store: &Store, to: &To) -> Value {
    let default = crate::claude_proxy::default_login();
    let named = super::resolve::claude_source(&resolve_in(store, to));
    let here = store.on(to).find_map(|what| match what {
        super::What::Claude(source) => *source,
        _ => None,
    });
    json!({
        "uses": named.unwrap_or(default),
        "here": here,
        "default": default,
        "choose": crate::worker::proxies::joined() || named.is_some(),
    })
}

/// Your own agents' or project's Claude, which they always have: an item
/// only for its source, while there is a choice to make.
fn always_claude(store: &Store, to: &To) -> Option<Value> {
    let login = login(store, to);
    if login["choose"] != true {
        return None;
    }
    let uses = if login["uses"] == "coordinator" {
        super::Login::Coordinator
    } else {
        super::Login::Own
    };
    let shown = catalog::shown(&super::What::Claude(Some(uses)), to);
    Some(json!({
        "what": "claude", "kind": "claude", "title": shown.title,
        "detail": shown.detail, "sources": [], "here": false, "always": true,
        "state": shown.state.name(), "restart": [], "login": login,
    }))
}

/// One resolved entry as the apps draw it.
fn item(resolved: &Resolved, to: &To, restart: &[String], store: &Store) -> Value {
    let shown = catalog::shown(&resolved.what, to);
    let mut item = json!({
        "what": resolved.what.to_string(),
        "kind": resolved.what.kind(),
        "title": shown.title,
        "detail": shown.detail,
        "sources": resolved.sources,
        "here": resolved.sources.contains(&own_source(to)),
        "state": shown.state.name(),
        "restart": if matches!(resolved.what, super::What::Claude(_)) { restart } else { &[] },
    });
    if matches!(resolved.what, super::What::Claude(_)) {
        item["login"] = login(store, to);
    }
    item
}

/// A target's list, ordered by kind, then title.
fn list(store: &Store, to: &To, restart: &[String]) -> Vec<Value> {
    let always = !super::resolve::takes(to, &super::What::Claude(None));
    let mut items: Vec<(u8, String, Value)> = resolve_in(store, to)
        .iter()
        // Your own agents' and projects' Claude is the item below.
        .filter(|resolved| !(always && matches!(resolved.what, super::What::Claude(_))))
        .map(|resolved| {
            let value = item(resolved, to, restart, store);
            let title = value["title"].as_str().unwrap_or_default().to_lowercase();
            (resolved.what.rank(), title, value)
        })
        .collect();
    items.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut items: Vec<Value> = items.into_iter().map(|(_, _, value)| value).collect();
    if always && let Some(claude) = always_claude(store, to) {
        items.insert(0, claude);
    }
    items
}

/// What People prints under a name: the first three titles, `N more`, then
/// `N project(s)`, joined by " · ".
pub(crate) fn line(sharing: &[Value], projects: usize) -> String {
    let mut parts: Vec<String> = sharing
        .iter()
        .take(3)
        .filter_map(|item| item["title"].as_str().map(str::to_owned))
        .collect();
    if sharing.len() > 3 {
        parts.push(format!("{} more", sharing.len() - 3));
    }
    match projects {
        0 => {}
        1 => parts.push("1 project".into()),
        count => parts.push(format!("{count} projects")),
    }
    parts.join(" · ")
}

/// Running machines of `person` (all, or `only`) whose Claude differs from
/// what they get now: they take it when next recreated.
fn claude_restart(
    store: &Store,
    person: &str,
    projects: &[(String, String)],
    only: Option<&str>,
) -> Vec<String> {
    let given = claude_given().lock().unwrap().clone();
    projects
        .iter()
        .filter(|(name, state)| state == "running" && only.is_none_or(|only| only == name))
        .filter(|(name, _)| {
            let target = To::Project {
                owner: Some(person.to_owned()),
                name: name.clone(),
            };
            let now = resolve_in(store, &target)
                .iter()
                .any(|item| matches!(item.what, super::What::Claude(_)));
            given
                .get(&format!("{person}/{name}"))
                .is_some_and(|then| *then != now)
        })
        .map(|(name, _)| name.clone())
        .collect()
}

fn home_relative(folder: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && folder.starts_with(&home) => {
            format!("~{}", &folder[home.len()..])
        }
        _ => folder.to_owned(),
    }
}

/// This person's projects: container ones (from the machines), then host
/// ones the agents and history name, never Chats.
fn my_projects(control: &mut Control, given: &[Value]) -> (Vec<Value>, BTreeMap<String, String>) {
    let chats = |name: &str| name.eq_ignore_ascii_case(vendetta_protocol::CHATS);
    let machines = control
        .call_local("list_machines", json!({}))
        .unwrap_or_default();
    let mut states = BTreeMap::new();
    for machine in machines["machines"].as_array().into_iter().flatten() {
        if let Some(name) = machine["name"].as_str() {
            states.insert(
                name.to_owned(),
                machine["state"].as_str().unwrap_or("absent").to_owned(),
            );
        }
    }
    let containers = super::methods::admin_projects();
    let shared_with = |project: &str| -> Vec<Value> {
        given
            .iter()
            .filter(|share| share["project"] == project)
            .map(|share| {
                json!({"person": share["person"], "display_name": share["name"],
                       "share": share["id"]})
            })
            .collect()
    };
    let mut projects = Vec::new();
    for name in &containers {
        if chats(name) {
            continue;
        }
        let state = states.get(name).cloned().unwrap_or_else(|| "absent".into());
        projects.push(json!({"name": name, "container": true, "state": state,
                             "shared_with": shared_with(name)}));
    }
    let mut hosts: BTreeMap<String, String> = BTreeMap::new();
    let agents = control
        .call_local("list_agents", json!({}))
        .unwrap_or_default();
    for agent in agents["agents"].as_array().into_iter().flatten() {
        if !agent["machine"].is_null() {
            continue;
        }
        if let (Some(project), Some(cwd)) = (agent["project"].as_str(), agent["cwd"].as_str())
            && !project.is_empty()
            && !containers.iter().any(|name| name == project)
            && !chats(project)
        {
            hosts
                .entry(project.to_owned())
                .or_insert_with(|| home_relative(cwd));
        }
    }
    for (name, folder) in hosts {
        projects.push(json!({"name": name, "container": false, "folder": folder,
                             "shared_with": []}));
    }
    (projects, states)
}

/// `me.line`: "3 projects · 1 shared with Ana".
fn me_line(projects: &[Value]) -> String {
    let mut parts = Vec::new();
    match projects.len() {
        0 => {}
        1 => parts.push("1 project".to_owned()),
        count => parts.push(format!("{count} projects")),
    }
    let shared: Vec<&Value> = projects
        .iter()
        .filter(|project| {
            project["shared_with"]
                .as_array()
                .is_some_and(|with| !with.is_empty())
        })
        .collect();
    if !shared.is_empty() {
        let mut names: Vec<String> = shared
            .iter()
            .flat_map(|project| {
                project["shared_with"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .filter_map(|with| with["display_name"].as_str().map(str::to_owned))
            .collect();
        names.sort();
        names.dedup();
        let with = match names.as_slice() {
            [one] => one.clone(),
            many => format!("{} people", many.len()),
        };
        parts.push(format!("{} shared with {with}", shared.len()));
    }
    parts.join(" · ")
}

/// A person's connected accounts in one line ("GitHub ana-k").
fn account(providers: &[Value]) -> Option<String> {
    let accounts: Vec<String> = providers
        .iter()
        .filter(|provider| provider["state"]["status"] == "connected")
        .filter_map(|provider| {
            let account = provider["state"]["account"].as_str()?;
            Some(format!(
                "{} {account}",
                provider["name"].as_str().unwrap_or_default()
            ))
        })
        .collect();
    (!accounts.is_empty()).then(|| accounts.join(" · "))
}

/// The admin's view: People, Everyone, and each project's list.
fn overview(control: &mut Control) -> Result<Value> {
    let state = super::admin_state();
    let store = store::read(&state)?;
    let peers = crate::people::peers::peers();
    let directory = match &peers {
        Some(peers) => peers.directory(),
        None => crate::people::peers::identity::directory(&state, None)?,
    };
    let shares = crate::people::peers::route::list_shares().unwrap_or_default();
    let given: Vec<Value> = shares["given"].as_array().cloned().unwrap_or_default();
    let received: Vec<Value> = shares["received"].as_array().cloned().unwrap_or_default();
    let jobs = control.call_local("jobs", json!({}))?["jobs"].take();
    let (my_projects, my_states) = my_projects(control, &given);
    let registry = crate::people::members::registry::Store::peek(&state)?;
    let tailnet = crate::plugins::tailnet::status();
    let mine = crate::people::sharing::build();
    let mut people = Vec::new();
    for instance in &registry.instances {
        let name = &instance.name;
        let display = instance
            .display_name
            .clone()
            .or_else(|| {
                directory
                    .by_name(name)
                    .map(|person| person.display_name.clone())
            })
            .unwrap_or_else(|| name.clone());
        let link = peers.as_ref().and_then(|peers| peers.links.get(name));
        let linked = link
            .as_ref()
            .is_some_and(|link| link.state() == crate::people::peers::link::State::Linked);
        // Their newest add, while it has not finished.
        let setup = jobs
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["kind"] == "people_add" && job["target"] == name.as_str())
            .filter(|job| job["state"] != "done");
        use crate::people::members::registry::State as Registered;
        let status = match instance.state {
            Registered::Removing => "removing",
            Registered::Adding => "setting_up",
            Registered::Ready if setup.is_some() => "setting_up",
            Registered::Ready if linked => "online",
            Registered::Ready => "offline",
        };
        let setup = (status == "setting_up").then(|| match setup {
            Some(job) => json!({"job": job["id"], "step": job["step"], "state": job["state"],
                                "error": job["error"]}),
            None => json!({"job": "", "step": instance.failed_step, "state": "failed"}),
        });
        let outdated = link
            .as_ref()
            .and_then(|link| link.build.lock().unwrap().clone())
            .is_some_and(|theirs| !mine.is_empty() && theirs != mine);
        let target = crate::plugins::tailnet::target(&tailnet, &format!("instance:{name}"));
        let up = linked || crate::people::members::system::endpoint_up(instance.port);
        let address = super::address::of(
            &display,
            &crate::people::members::address_in_use(instance),
            target.filter(|_| tailnet["plugin"] == "running"),
            up,
        );
        let providers = link
            .as_ref()
            .map(|link| link.snapshot().providers)
            .unwrap_or_default();
        let theirs: Vec<(String, String)> = projects_of(name)
            .into_iter()
            .filter(|(project, _)| project != crate::people::machines::CHATS_MACHINE)
            .collect();
        let mut projects = Vec::new();
        let mut project_sharing = serde_json::Map::new();
        for (project, project_state) in &theirs {
            let share = received.iter().find(|share| {
                share["person"] == name.as_str() && share["project"] == project.as_str()
            });
            let mut entry = json!({"name": project, "owner": name,
                                   "shared_with_me": share.is_some(), "state": project_state});
            if let Some(share) = share {
                entry["share"] = share["id"].clone();
            }
            projects.push(entry);
            let to = To::Project {
                owner: Some(name.clone()),
                name: project.clone(),
            };
            let restart = claude_restart(&store, name, &theirs, Some(project));
            project_sharing.insert(project.clone(), json!(list(&store, &to, &restart)));
        }
        // A project of theirs shared with this one that their link has not listed.
        for share in received
            .iter()
            .filter(|share| share["person"] == name.as_str())
        {
            let project = share["project"].as_str().unwrap_or_default();
            if !theirs.iter().any(|(listed, _)| listed == project) {
                projects.push(
                    json!({"name": project, "owner": name, "shared_with_me": true,
                    "share": share["id"],
                    "state": if share["state"] == "linked" { "running" } else { "unreachable" }}),
                );
            }
        }
        for share in given
            .iter()
            .filter(|share| share["person"] == name.as_str())
        {
            let project = share["project"].as_str().unwrap_or_default();
            projects.push(json!({"name": project, "owner": "me", "share": share["id"],
                "state": my_states.get(project).cloned().unwrap_or_else(|| "absent".into())}));
        }
        let restart = claude_restart(&store, name, &theirs, None);
        let sharing = list(&store, &To::Person(name.clone()), &restart);
        people.push(json!({
            "name": name,
            "display_name": display,
            "status": status,
            "setup": setup,
            "outdated": outdated,
            "master": instance.master,
            "master_off_confirm": MASTER_OFF_CONFIRM,
            "address": address.value(),
            "fix": address.fix,
            "account": account(&providers),
            "line": line(&sharing, theirs.len()),
            "projects": projects,
            "project_sharing": project_sharing,
            "sharing": sharing,
        }));
    }
    let everyone = list(&store, &To::Everyone, &[]);
    let mut projects = serde_json::Map::new();
    for project in &my_projects {
        if project["container"] == true
            && let Some(name) = project["name"].as_str()
        {
            let to = To::Project {
                owner: None,
                name: name.to_owned(),
            };
            projects.insert(name.to_owned(), json!(list(&store, &to, &[])));
        }
    }
    let available = catalog::available();
    let me = &directory.me;
    Ok(json!({
        "me": {"name": me.name, "display_name": me.display_name, "admin": me.admin,
               "line": me_line(&my_projects), "projects": my_projects},
        "everyone": {"line": line(&everyone, 0), "sharing": everyone},
        // The agents this worker starts on its own computer.
        "host": {"sharing": list(&store, &To::Host, &[])},
        "people": people,
        "projects": projects,
        "available": {"claude": available.claude, "git": available.git,
                      "voice": available.voice, "skills": available.skills,
                      "passwords": available.passwords},
        "jobs": jobs,
    }))
}

/// `sharing_for {}` on the admin's worker, for a person over their link:
/// what the admin gives them and each of their projects, titles and states
/// only, nothing `here`.
pub(crate) fn sharing_for(person: &str) -> Result<Value> {
    let store = store::read(&super::admin_state())?;
    let theirs = projects_of(person);
    let read_only = |items: Vec<Value>| -> Vec<Value> {
        items
            .into_iter()
            .map(|mut item| {
                item["here"] = json!(false);
                if item.get("login").is_some() {
                    item["login"]["choose"] = json!(false);
                }
                item
            })
            .collect()
    };
    let restart = claude_restart(&store, person, &theirs, None);
    let sharing = read_only(list(&store, &To::Person(person.to_owned()), &restart));
    let mut project_sharing = serde_json::Map::new();
    for (project, _) in &theirs {
        if project == crate::people::machines::CHATS_MACHINE {
            continue;
        }
        let to = To::Project {
            owner: Some(person.to_owned()),
            name: project.clone(),
        };
        let restart = claude_restart(&store, person, &theirs, Some(project));
        project_sharing.insert(
            project.clone(),
            json!(read_only(list(&store, &to, &restart))),
        );
    }
    Ok(json!({"sharing": sharing, "project_sharing": project_sharing}))
}

/// A person's own view: their projects, what the admin gives them (over the
/// link), and everyone else with the projects shared each way.
fn person_view(control: &mut Control) -> Result<Value> {
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let directory = peers.directory();
    let shares = crate::people::peers::route::list_shares().unwrap_or_default();
    let given: Vec<Value> = shares["given"].as_array().cloned().unwrap_or_default();
    let received: Vec<Value> = shares["received"].as_array().cloned().unwrap_or_default();
    let (projects, states) = my_projects(control, &given);
    let admin_person = directory.people.iter().find(|person| person.admin);
    let admin = admin_person.map(|person| {
        let given = peers
            .links
            .get(&person.name)
            .filter(|link| link.state() == crate::people::peers::link::State::Linked)
            .and_then(|link| {
                link.call(&peers, "sharing_for", json!({}), Duration::from_secs(20))
                    .ok()
            })
            .unwrap_or_else(|| json!({"sharing": [], "project_sharing": {}}));
        json!({"name": person.name, "display_name": person.display_name,
               "sharing": given["sharing"], "project_sharing": given["project_sharing"]})
    });
    let people: Vec<Value> = directory
        .people
        .iter()
        .map(|person| {
            let linked = peers
                .links
                .get(&person.name)
                .is_some_and(|link| link.state() == crate::people::peers::link::State::Linked);
            let mut shared = Vec::new();
            for share in received
                .iter()
                .filter(|share| share["person"] == person.name.as_str())
            {
                shared.push(json!({"name": share["project"], "owner": person.name,
                    "shared_with_me": true, "share": share["id"],
                    "state": if share["state"] == "linked" { "running" } else { "unreachable" }}));
            }
            for share in given
                .iter()
                .filter(|share| share["person"] == person.name.as_str())
            {
                let project = share["project"].as_str().unwrap_or_default();
                shared.push(json!({"name": project, "owner": "me", "share": share["id"],
                    "state": states.get(project).cloned().unwrap_or_else(|| "absent".into())}));
            }
            json!({"name": person.name, "display_name": person.display_name,
                   "status": if linked { "online" } else { "offline" }, "projects": shared})
        })
        .collect();
    let me = &directory.me;
    Ok(json!({
        "me": {"name": me.name, "display_name": me.display_name, "admin": me.admin,
               "line": me_line(&projects), "projects": projects},
        "admin": admin,
        "people": people,
    }))
}

/// `people_connect`: a new pairing code made by their Vendetta, and the one
/// address it works at.
pub(crate) fn connect(name: &str) -> Result<Value> {
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let link = peers
        .links
        .get(name)
        .with_context(|| format!("peer_unreachable: nobody called {name}"))?;
    let paired = link.call(&peers, "pair", json!({}), Duration::from_secs(120))?;
    let mut answer = connect_answer(&paired);
    // Their one address, and the port address while it needs fixing.
    let state = super::admin_state();
    let registry = crate::people::members::registry::Store::peek(&state)?;
    if let Some(instance) = registry.get(name) {
        let tailnet = crate::plugins::tailnet::status();
        let target = crate::plugins::tailnet::target(&tailnet, &format!("instance:{name}"))
            .filter(|_| tailnet["plugin"] == "running");
        let display = instance.display_name.as_deref().unwrap_or(name);
        let address = super::address::of(
            display,
            &crate::people::members::address_in_use(instance),
            target,
            true,
        );
        let code = answer["code"].as_str().unwrap_or_default().to_owned();
        answer["url"] = json!(address.url);
        answer["qr"] = json!(format!("{}#pair={code}", address.url));
        answer["invite"] = json!(format!("Open {} and enter {code}.", address.url));
        if let Some(fallback) = address.fallback {
            answer["fallback_url"] = json!(fallback);
        }
    }
    Ok(answer)
}

/// Their worker's pairing code as the apps hand it over.
pub(crate) fn connect_answer(paired: &Value) -> Value {
    let url = paired["web_url"].as_str().unwrap_or_default();
    let code = paired["code"].as_str().unwrap_or_default();
    json!({"url": url, "code": code, "qr": paired["qr"], "expires_ms": paired["expires_ms"],
           "invite": format!("Open {url} and enter {code}.")})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titled(titles: &[&str]) -> Vec<Value> {
        titles.iter().map(|title| json!({"title": title})).collect()
    }

    #[test]
    fn a_line_names_three_then_counts_the_rest_and_the_projects() {
        assert_eq!(
            line(&titled(&["Claude", "Git", "Voice", "a", "b", "c", "d"]), 2),
            "Claude · Git · Voice · 4 more · 2 projects"
        );
        assert_eq!(
            line(&titled(&["Claude", "Git", "writing-plans"]), 0),
            "Claude · Git · writing-plans"
        );
        assert_eq!(
            line(&titled(&["writing-plans"]), 1),
            "writing-plans · 1 project"
        );
        assert_eq!(line(&[], 0), "");
    }

    #[test]
    fn my_line_counts_projects_and_who_they_are_shared_with() {
        let projects = [
            json!({"shared_with": [{"display_name": "Ana"}]}),
            json!({"shared_with": []}),
            json!({"shared_with": []}),
        ];
        assert_eq!(me_line(&projects), "3 projects · 1 shared with Ana");
    }

    #[test]
    fn an_account_line_names_connected_ones_only() {
        let providers = [
            json!({"name": "GitHub", "state": {"status": "connected", "account": "ana-k"}}),
            json!({"name": "GitLab", "state": {"status": "not_connected"}}),
        ];
        assert_eq!(account(&providers).as_deref(), Some("GitHub ana-k"));
        assert_eq!(account(&providers[1..]), None);
    }
}
