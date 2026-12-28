//! `people_overview` (docs/dev/plans/sharing.md, "`people_overview {}`"):
//! one read for People, a person, and each project screen, on the admin's
//! worker; on a person's, their own view with what the admin gives them.
//! Also `people_connect`, the one address a person connects a device at.

use super::catalog;
use super::resolve::{Resolved, Source, resolve_in};
use super::store::{self, Store, To};
use crate::people::handle::Handle;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use vendetta_protocol::rpc::people as wire;

/// What turning a person's Master off asks first.
pub(crate) const MASTER_OFF_CONFIRM: &str = "Their Master stops and goes from their chats. Their Chats sandbox stops with it; their other chats there can be resumed. Turning it on again starts a new Master.";

pub(super) fn route(control: &mut dyn Handle, name: &str, args: &Value) -> Result<Value> {
    let wire::PeopleOverviewRequest {} = serde_json::from_value(args.clone())?;
    let overview = match name {
        "people_overview" if crate::people::admin::is_admin() => {
            wire::PeopleOverview::Admin(overview(control)?)
        }
        "people_overview" => wire::PeopleOverview::Person(person_view(control)?),
        _ => bail!("Unknown sharing method {name}"),
    };
    Ok(serde_json::to_value(overview)?)
}

/// Each person's projects as their link last listed them: names and sandbox
/// states, never chats.
type Listed = Mutex<BTreeMap<String, Vec<(String, String)>>>;

fn listed() -> &'static Listed {
    vendetta_instance::instance_local! {
        static LISTED: OnceLock<Listed> = OnceLock::new();
    }
    LISTED.get_or_init(Mutex::default)
}

/// The admin's link read a person's `projects {}`: their sandbox projects
/// and states, kept for the overview. Returns whether they changed.
pub(crate) fn keep_projects(person: &str, projects: &Value) -> bool {
    let sandboxes: Vec<(String, String)> = projects["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|project| {
            let sandbox = &project["sandbox"];
            Some((
                sandbox["name"].as_str()?.to_owned(),
                sandbox["state"].as_str().unwrap_or("absent").to_owned(),
            ))
        })
        .take(64)
        .collect();
    let before = listed()
        .lock()
        .unwrap()
        .insert(person.to_owned(), sandboxes.clone());
    // A project they removed takes its sharing with it.
    if let Some(before) = &before {
        for (gone, _) in before
            .iter()
            .filter(|(name, _)| !sandboxes.iter().any(|(kept, _)| kept == name))
        {
            let forgot = store::change(&super::admin_state(), |sharing| {
                Ok(sharing.forget_project(Some(person), gone))
            });
            if let Err(error) = forgot {
                eprintln!("Sharing of {person}'s {gone} kept: {error:#}");
            }
        }
    }
    before != Some(sandboxes)
}

/// A person's projects: as their link listed them, and those their sandboxes
/// asked the proxies for before their container exists (`absent`).
fn projects_of(person: &str) -> Vec<(String, String)> {
    let mut projects = listed()
        .lock()
        .unwrap()
        .get(person)
        .cloned()
        .unwrap_or_default();
    for sandbox in crate::proxies::reported_sandboxes()
        .get(person)
        .into_iter()
        .flatten()
    {
        if !projects.iter().any(|(name, _)| name == sandbox) {
            projects.push((sandbox.clone(), "absent".to_owned()));
        }
    }
    projects
}

/// Whether each person's sandbox took the admin's Claude login when its
/// container was made, as `proxy_target` last answered: `PERSON/SANDBOX`.
fn claude_given() -> &'static Mutex<BTreeMap<String, bool>> {
    vendetta_instance::instance_local! {
        static GIVEN: OnceLock<Mutex<BTreeMap<String, bool>>> = OnceLock::new();
    }
    GIVEN.get_or_init(Mutex::default)
}

/// `proxy_target` answered `given` for a person's sandbox.
pub(crate) fn record_claude(person: &str, sandbox: &str, given: bool) {
    claude_given()
        .lock()
        .unwrap()
        .insert(format!("{person}/{sandbox}"), given);
}

/// The source a list's own switches turn on: the target's level.
fn own_source(to: &To) -> Source {
    match to {
        To::Everyone => Source::Everyone,
        To::Person(_) => Source::Person,
        To::Project { .. } | To::Host => Source::Project,
    }
}

fn login_source(login: vendetta_base::logins::Login) -> wire::LoginSource {
    match login {
        vendetta_base::logins::Login::Own => wire::LoginSource::Own,
        vendetta_base::logins::Login::Coordinator => wire::LoginSource::Coordinator,
    }
}

pub(super) fn source(source: Source) -> wire::SharingSource {
    match source {
        Source::Everyone => wire::SharingSource::Everyone,
        Source::Person => wire::SharingSource::Person,
        Source::Project => wire::SharingSource::Project,
    }
}

fn state(state: catalog::State) -> wire::SharingState {
    match state {
        catalog::State::Ok => wire::SharingState::Ok,
        catalog::State::Unavailable => wire::SharingState::Unavailable,
        catalog::State::Gone => wire::SharingState::Gone,
    }
}

/// Claude's source as a list's Claude item carries it: what it uses now,
/// the source named on this list's own entry (`here`), the worker's
/// default, and whether the apps offer the choice (joined to a
/// coordinator, or a source named).
fn login(store: &Store, to: &To) -> wire::SharingLogin {
    let default = match to {
        To::Host if crate::claude_proxy::auto_lacks(vendetta_protocol::LoginProvider::Claude) => {
            vendetta_base::logins::Login::Own
        }
        _ => crate::claude_proxy::default_login(),
    };
    let named = super::resolve::claude_source(&resolve_in(store, to));
    let here = store.on(to).find_map(|what| match what {
        super::What::Claude(source) => *source,
        _ => None,
    });
    wire::SharingLogin {
        uses: login_source(named.unwrap_or(default)),
        here: here.map(login_source),
        default: login_source(default),
        choose: vendetta_base::proxies::joined() || named.is_some(),
    }
}

/// Your own agents' or project's Claude, which they always have: an item
/// only for its source, while there is a choice to make.
fn always_claude(store: &Store, to: &To) -> Option<wire::SharingItem> {
    let login = login(store, to);
    if !login.choose {
        return None;
    }
    let uses = match login.uses {
        wire::LoginSource::Coordinator => vendetta_base::logins::Login::Coordinator,
        wire::LoginSource::Own => vendetta_base::logins::Login::Own,
    };
    let shown = catalog::shown(&super::What::Claude(Some(uses)), to);
    Some(wire::SharingItem {
        what: "claude".into(),
        kind: wire::SharingKind::Claude,
        title: shown.title,
        detail: shown.detail,
        sources: Vec::new(),
        here: false,
        state: state(shown.state),
        restart: Vec::new(),
        always: true,
        login: Some(login),
    })
}

/// One resolved entry as the apps draw it.
fn item(resolved: &Resolved, to: &To, restart: &[String], store: &Store) -> wire::SharingItem {
    let shown = catalog::shown(&resolved.what, to);
    let claude = matches!(resolved.what, super::What::Claude(_));
    wire::SharingItem {
        what: resolved.what.to_string(),
        kind: resolved.what.kind(),
        title: shown.title,
        detail: shown.detail,
        sources: resolved.sources.iter().copied().map(source).collect(),
        here: resolved.sources.contains(&own_source(to)),
        state: state(shown.state),
        restart: if claude { restart.to_vec() } else { Vec::new() },
        always: false,
        login: claude.then(|| login(store, to)),
    }
}

/// A target's list, ordered by kind, then title.
fn list(store: &Store, to: &To, restart: &[String]) -> Vec<wire::SharingItem> {
    let always = !super::resolve::takes(to, &super::What::Claude(None));
    let mut items: Vec<(u8, String, wire::SharingItem)> = resolve_in(store, to)
        .iter()
        // Your own agents' and projects' Claude is the item below.
        .filter(|resolved| !(always && matches!(resolved.what, super::What::Claude(_))))
        .map(|resolved| {
            let item = item(resolved, to, restart, store);
            (resolved.what.rank(), item.title.to_lowercase(), item)
        })
        .collect();
    items.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut items: Vec<wire::SharingItem> = items.into_iter().map(|(_, _, item)| item).collect();
    if always && let Some(claude) = always_claude(store, to) {
        items.insert(0, claude);
    }
    items
}

/// What People prints under a name: the first three titles, `N more`, then
/// `N project(s)`, joined by " · ".
pub fn line(sharing: &[wire::SharingItem], projects: usize) -> String {
    let mut parts: Vec<String> = sharing
        .iter()
        .take(3)
        .map(|item| item.title.clone())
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

/// Running sandboxes of `person` (all, or `only`) whose Claude differs from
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
    match vendetta_instance::var("HOME") {
        Ok(home) if !home.is_empty() && folder.starts_with(&home) => {
            format!("~{}", &folder[home.len()..])
        }
        _ => folder.to_owned(),
    }
}

/// A state as a person's link or a share reports it.
fn sandbox_project_state(state: &str) -> wire::SandboxProjectState {
    serde_json::from_value(json!(state)).unwrap_or(wire::SandboxProjectState::Unreachable)
}

/// This person's projects: container ones (from the sandboxes), then host
/// ones the agents and history name, never Chats.
fn my_projects(
    control: &mut dyn Handle,
    given: &[wire::GivenShare],
) -> (
    Vec<wire::MyProject>,
    BTreeMap<String, wire::SandboxProjectState>,
) {
    let chats = |name: &str| name.eq_ignore_ascii_case(vendetta_protocol::CHATS);
    let sandboxes: wire::SandboxList = control
        .call_local("list_sandboxes", json!({}))
        .ok()
        .and_then(|sandboxes| serde_json::from_value(sandboxes).ok())
        .unwrap_or_default();
    let states: BTreeMap<String, wire::SandboxProjectState> = sandboxes
        .sandboxes
        .into_iter()
        .map(|sandbox| (sandbox.name, sandbox.state))
        .collect();
    let containers = super::methods::admin_projects();
    let shared_with = |project: &str| -> Vec<wire::SharedWith> {
        given
            .iter()
            .filter(|share| share.project == project)
            .map(|share| wire::SharedWith {
                person: share.person.clone(),
                display_name: share.name.clone(),
                share: share.id.clone(),
            })
            .collect()
    };
    let mut projects = Vec::new();
    for name in &containers {
        if chats(name) {
            continue;
        }
        projects.push(wire::MyProject {
            name: name.clone(),
            sandbox: true,
            state: Some(states.get(name).copied().unwrap_or_default()),
            folder: None,
            shared_with: shared_with(name),
        });
    }
    let mut hosts: BTreeMap<String, String> = BTreeMap::new();
    let agents = control
        .call_local("list_agents", json!({}))
        .unwrap_or_default();
    for agent in agents["agents"].as_array().into_iter().flatten() {
        if !agent["sandbox"].is_null() {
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
        projects.push(wire::MyProject {
            name,
            sandbox: false,
            state: None,
            folder: Some(folder),
            shared_with: Vec::new(),
        });
    }
    (projects, states)
}

/// `me.line`: "3 projects · 1 shared with Ana".
fn me_line(projects: &[wire::MyProject]) -> String {
    let mut parts = Vec::new();
    match projects.len() {
        0 => {}
        1 => parts.push("1 project".to_owned()),
        count => parts.push(format!("{count} projects")),
    }
    let shared: Vec<&wire::MyProject> = projects
        .iter()
        .filter(|project| !project.shared_with.is_empty())
        .collect();
    if !shared.is_empty() {
        let mut names: Vec<String> = shared
            .iter()
            .flat_map(|project| project.shared_with.iter())
            .map(|with| with.display_name.clone())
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

fn address_state(state: &str) -> wire::AddressState {
    match state {
        "live" => wire::AddressState::Live,
        "fix" => wire::AddressState::Fix,
        _ => wire::AddressState::Offline,
    }
}

/// The admin's view: People, Everyone, and each project's list.
/// How long the overview waits on an unlinked person's endpoint: every
/// person's at once, well inside a stop's patience.
const PROBE_WITHIN: Duration = Duration::from_millis(300);

/// Whether each person not linked now still answers on their endpoint,
/// asked of all at once; none while the worker stops, which would wait on
/// them.
fn unlinked_up(
    instances: &[crate::people::members::registry::Instance],
    peers: Option<&std::sync::Arc<crate::people::peers::Peers>>,
) -> BTreeMap<String, bool> {
    if vendetta_agents::agents::harness_plugins::is_stopping() {
        return BTreeMap::new();
    }
    let unlinked: Vec<&crate::people::members::registry::Instance> = instances
        .iter()
        .filter(|instance| {
            !peers
                .and_then(|peers| peers.links.get(&instance.name))
                .is_some_and(|link| link.state() == crate::people::peers::link::State::Linked)
        })
        .collect();
    let ports: Vec<u16> = unlinked.iter().map(|instance| instance.port).collect();
    let up = crate::people::members::system::endpoints_up(&ports, PROBE_WITHIN);
    unlinked
        .into_iter()
        .zip(up)
        .map(|(instance, up)| (instance.name.clone(), up))
        .collect()
}

fn overview(control: &mut dyn Handle) -> Result<wire::AdminOverview> {
    let state = super::admin_state();
    let store = store::read(&state)?;
    let peers = crate::people::peers::peers();
    let directory = match &peers {
        Some(peers) => peers.directory(),
        None => crate::people::peers::identity::directory(&state, None)?,
    };
    let shares = crate::people::peers::route::list_shares();
    let jobs = crate::people::admin::jobs::list();
    let (my_projects, my_states) = my_projects(control, &shares.given);
    let registry = crate::people::members::registry::Store::peek(&state)?;
    let tailnet = crate::people::tailnet::status();
    let mine = crate::people::sharing::installed_build();
    let up = unlinked_up(&registry.instances, peers.as_ref());
    let mut people = Vec::new();
    for instance in &registry.instances {
        let name = &instance.name;
        // As everyone's lists call them: by their login name where two share a display name.
        let display = directory
            .by_name(name)
            .map(|person| person.display_name.clone())
            .or_else(|| instance.display_name.clone())
            .unwrap_or_else(|| name.clone());
        let link = peers.as_ref().and_then(|peers| peers.links.get(name));
        let linked = link
            .as_ref()
            .is_some_and(|link| link.state() == crate::people::peers::link::State::Linked);
        // Their newest add, while it has not finished.
        let setup = jobs
            .iter()
            .find(|job| job.kind == wire::JobKind::PeopleAdd && job.target == *name)
            .filter(|job| job.state != wire::JobState::Done);
        use crate::people::members::registry::State as Registered;
        let status = match instance.state {
            Registered::Removing => wire::PersonStatus::Removing,
            Registered::Adding => wire::PersonStatus::SettingUp,
            Registered::Ready if setup.is_some() => wire::PersonStatus::SettingUp,
            Registered::Ready if linked => wire::PersonStatus::Online,
            Registered::Ready => wire::PersonStatus::Offline,
        };
        let setup = (status == wire::PersonStatus::SettingUp).then(|| match setup {
            Some(job) => wire::PersonSetup {
                job: job.id.clone(),
                step: job.step.clone(),
                state: job.state,
                error: job.error.clone(),
            },
            None => wire::PersonSetup {
                job: String::new(),
                step: instance.failed_step.clone(),
                state: wire::JobState::Failed,
                error: None,
            },
        });
        let outdated = link
            .as_ref()
            .and_then(|link| link.build.lock().unwrap().clone())
            .is_some_and(|theirs| !mine.is_empty() && theirs != mine);
        let target = crate::people::tailnet::target(&tailnet, &format!("instance:{name}"));
        let up = linked || up.get(name).copied().unwrap_or(false);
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
            .filter(|(project, _)| project != crate::people::sandboxes::CHATS_SANDBOX)
            .collect();
        let mut projects = Vec::new();
        let mut project_sharing = BTreeMap::new();
        for (project, project_state) in &theirs {
            let share = shares
                .received
                .iter()
                .find(|share| share.person == *name && share.project == *project);
            projects.push(wire::PersonProject {
                name: project.clone(),
                owner: name.clone(),
                shared_with_me: Some(share.is_some()),
                share: share.map(|share| share.id.clone()),
                state: sandbox_project_state(project_state),
            });
            let to = To::Project {
                owner: Some(name.clone()),
                name: project.clone(),
            };
            let restart = claude_restart(&store, name, &theirs, Some(project));
            project_sharing.insert(project.clone(), list(&store, &to, &restart));
        }
        // A project of theirs shared with this one that their link has not listed.
        for share in shares.received.iter().filter(|share| share.person == *name) {
            if !theirs.iter().any(|(listed, _)| *listed == share.project) {
                projects.push(received_project(share));
            }
        }
        for share in shares.given.iter().filter(|share| share.person == *name) {
            projects.push(given_project(share, &my_states));
        }
        let restart = claude_restart(&store, name, &theirs, None);
        let sharing = list(&store, &To::Person(name.clone()), &restart);
        people.push(wire::OverviewPerson {
            name: name.clone(),
            display_name: display.clone(),
            status,
            setup,
            outdated: Some(outdated),
            master: Some(instance.master),
            master_off_confirm: Some(MASTER_OFF_CONFIRM.into()),
            address: Some(wire::Address {
                state: address_state(address.state),
                url: address.url.clone(),
            }),
            fix: address
                .fix
                .clone()
                .and_then(|fix| serde_json::from_value(fix).ok()),
            account: account(&providers),
            line: Some(line(&sharing, theirs.len())),
            projects,
            project_sharing: Some(project_sharing.into_iter().collect()),
            sharing: Some(sharing),
        });
    }
    let everyone = list(&store, &To::Everyone, &[]);
    let mut projects = BTreeMap::new();
    for project in &my_projects {
        if project.sandbox {
            let to = To::Project {
                owner: None,
                name: project.name.clone(),
            };
            projects.insert(project.name.clone(), list(&store, &to, &[]));
        }
    }
    let available = catalog::available();
    let me = &directory.me;
    Ok(wire::AdminOverview {
        me: wire::OverviewMe {
            name: me.name.clone(),
            display_name: me.display_name.clone(),
            admin: me.admin,
            line: me_line(&my_projects),
            projects: my_projects,
        },
        everyone: wire::EveryoneSharing {
            line: line(&everyone, 0),
            sharing: everyone,
        },
        // The agents this worker starts on its own host.
        host: wire::SharingList {
            sharing: list(&store, &To::Host, &[]),
        },
        people,
        projects,
        available: wire::SharingAvailable {
            claude: available.claude,
            git: available.git,
            voice: available.voice,
            skills: available.skills,
            passwords: available.passwords,
        },
        jobs,
    })
}

/// A project another person shares with this one.
fn received_project(share: &wire::ReceivedShare) -> wire::PersonProject {
    wire::PersonProject {
        name: share.project.clone(),
        owner: share.person.clone(),
        shared_with_me: Some(true),
        share: Some(share.id.clone()),
        state: match share.state {
            vendetta_protocol::SharedState::Linked => wire::SandboxProjectState::Running,
            vendetta_protocol::SharedState::Unreachable => wire::SandboxProjectState::Unreachable,
        },
    }
}

/// A project of this person's shared with another.
fn given_project(
    share: &wire::GivenShare,
    states: &BTreeMap<String, wire::SandboxProjectState>,
) -> wire::PersonProject {
    wire::PersonProject {
        name: share.project.clone(),
        owner: "me".into(),
        shared_with_me: None,
        share: Some(share.id.clone()),
        state: states.get(&share.project).copied().unwrap_or_default(),
    }
}

/// `sharing_for {}` on the admin's worker, for a person over their link:
/// what the admin gives them and each of their projects, titles and states
/// only, nothing `here`.
pub fn sharing_for(person: &str) -> Result<wire::SharingFor> {
    let store = store::read(&super::admin_state())?;
    let theirs = projects_of(person);
    let read_only = |items: Vec<wire::SharingItem>| -> Vec<wire::SharingItem> {
        items
            .into_iter()
            .map(|mut item| {
                item.here = false;
                if let Some(login) = &mut item.login {
                    login.choose = false;
                }
                item
            })
            .collect()
    };
    let restart = claude_restart(&store, person, &theirs, None);
    let sharing = read_only(list(&store, &To::Person(person.to_owned()), &restart));
    let mut project_sharing = BTreeMap::new();
    for (project, _) in &theirs {
        if project == crate::people::sandboxes::CHATS_SANDBOX {
            continue;
        }
        let to = To::Project {
            owner: Some(person.to_owned()),
            name: project.clone(),
        };
        let restart = claude_restart(&store, person, &theirs, Some(project));
        project_sharing.insert(project.clone(), read_only(list(&store, &to, &restart)));
    }
    Ok(wire::SharingFor {
        sharing,
        project_sharing,
    })
}

/// A person's own view: their projects, what the admin gives them (over the
/// link), and everyone else with the projects shared each way.
fn person_view(control: &mut dyn Handle) -> Result<wire::PersonOverview> {
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let directory = peers.directory();
    let shares = crate::people::peers::route::list_shares();
    let (projects, states) = my_projects(control, &shares.given);
    let admin_person = directory.people.iter().find(|person| person.admin);
    let admin = admin_person.map(|person| {
        let given: wire::SharingFor = peers
            .links
            .get(&person.name)
            .filter(|link| link.state() == crate::people::peers::link::State::Linked)
            .and_then(|link| {
                link.call(&peers, "sharing_for", json!({}), Duration::from_secs(20))
                    .ok()
            })
            .and_then(|given| serde_json::from_value(given).ok())
            .unwrap_or_default();
        wire::AdminSharing {
            name: person.name.clone(),
            display_name: person.display_name.clone(),
            sharing: given.sharing,
            project_sharing: given.project_sharing.into_iter().collect(),
        }
    });
    let people = directory
        .people
        .iter()
        .map(|person| {
            let linked = peers
                .links
                .get(&person.name)
                .is_some_and(|link| link.state() == crate::people::peers::link::State::Linked);
            let mut shared: Vec<wire::PersonProject> = shares
                .received
                .iter()
                .filter(|share| share.person == person.name)
                .map(received_project)
                .collect();
            shared.extend(
                shares
                    .given
                    .iter()
                    .filter(|share| share.person == person.name)
                    .map(|share| given_project(share, &states)),
            );
            wire::OverviewPerson {
                name: person.name.clone(),
                display_name: person.display_name.clone(),
                status: if linked {
                    wire::PersonStatus::Online
                } else {
                    wire::PersonStatus::Offline
                },
                projects: shared,
                ..Default::default()
            }
        })
        .collect();
    let me = &directory.me;
    Ok(wire::PersonOverview {
        me: wire::OverviewMe {
            name: me.name.clone(),
            display_name: me.display_name.clone(),
            admin: me.admin,
            line: me_line(&projects),
            projects,
        },
        admin,
        people,
    })
}

/// `people_connect`: a new pairing code made by their Vendetta, and the one
/// address it works at.
pub fn connect(name: &str) -> Result<wire::Connect> {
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
        let tailnet = crate::people::tailnet::status();
        let target = crate::people::tailnet::target(&tailnet, &format!("instance:{name}"))
            .filter(|_| tailnet["plugin"] == "running");
        let directory = peers.directory();
        let display = directory.by_name(name).map(|it| it.display_name.as_str());
        let address = super::address::of(
            display.or(instance.display_name.as_deref()).unwrap_or(name),
            &crate::people::members::address_in_use(instance),
            target,
            true,
        );
        answer.url = address.url;
        answer.fallback_url = address.fallback;
        (answer.qr, answer.invite) = in_the_app(&answer.url, &answer.code);
    }
    Ok(in_web_app(answer, paired["web_address"].as_str()))
}

/// Without a web app an invite is for the iPhone app: the QR's text and the words.
fn in_the_app(url: &str, code: &str) -> (String, String) {
    let host = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let socket = url.replacen("http", "ws", 1);
    (
        format!("vendetta://pair?url={socket}v1&code={code}"),
        format!("In the Vendetta app on your iPhone, enter {host} and {code}."),
    )
}

/// Their worker's pairing code as the apps hand it over.
pub(crate) fn connect_answer(paired: &Value) -> wire::Connect {
    let url = paired["web_url"].as_str().unwrap_or_default();
    let code = paired["code"].as_str().unwrap_or_default();
    let (qr, invite) = in_the_app(url, code);
    wire::Connect {
        url: url.to_owned(),
        code: code.to_owned(),
        qr,
        expires_ms: paired["expires_ms"].as_i64().unwrap_or_default(),
        invite,
        fallback_url: None,
    }
}

/// With a web app at an address of its own, one link there holds their address and the code.
fn in_web_app(mut answer: wire::Connect, web_address: Option<&str>) -> wire::Connect {
    let link = |url: &str| vendetta_protocol::WebClient::new(url, web_address)?.pair(&answer.code);
    if let Some(pair) = link(&answer.url) {
        answer.fallback_url = answer.fallback_url.as_deref().and_then(link);
        answer.invite = format!("Open {pair} and press Pair.");
        answer.qr = pair;
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_is_one_link_in_the_web_app_and_else_an_address_and_a_code_for_the_iphones() {
        let paired = json!({"code": "CODE", "web_url": "https://ana.ts.net/", "expires_ms": 7});
        let mut answer = connect_answer(&paired);
        answer.fallback_url = Some("https://host.ts.net:8744/".into());
        assert_eq!(
            answer.invite,
            "In the Vendetta app on your iPhone, enter ana.ts.net and CODE."
        );
        assert_eq!(
            answer.qr,
            "vendetta://pair?url=wss://ana.ts.net/v1&code=CODE"
        );
        assert_eq!(in_web_app(answer.clone(), None), answer);
        let web = in_web_app(answer, Some("https://web.ts.net"));
        let link = "https://web.ts.net/#/at/ana.ts.net/pair/CODE";
        assert_eq!(web.qr, link);
        assert_eq!(web.invite, format!("Open {link} and press Pair."));
        assert_eq!(web.url, "https://ana.ts.net/");
        assert_eq!(
            web.fallback_url.as_deref(),
            Some("https://web.ts.net/#/at/host.ts.net:8744/pair/CODE")
        );
    }

    fn titled(titles: &[&str]) -> Vec<wire::SharingItem> {
        titles
            .iter()
            .map(|title| wire::SharingItem {
                title: (*title).into(),
                ..Default::default()
            })
            .collect()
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
        let ana = wire::MyProject {
            shared_with: vec![wire::SharedWith {
                display_name: "Ana".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let projects = [ana, Default::default(), Default::default()];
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
