//! Where a project's agent starts (#40, docs/dev/projects.md): a launch by
//! record and place becomes a launch in that place's checkout, or a clone
//! there first, or a refusal before anything starts. A place is `host` or a
//! project sandbox. A sandbox holds its own project's clone: a project with
//! none yet gets a container of its own, named after it, made from its
//! origin. A run (`vendetta_people::hosts::runs`) is a new host, made for the
//! launch: `KIND`, or `KIND-NAME` for the one of that name. Clones and runs are
//! made as jobs the apps follow; the launch is asked again once one is done.

use super::identity;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_people::hosts::runs;
use vendetta_protocol::rpc::{
    hosts::RunKind,
    projects::{AUTO, Checkout, CheckoutState, HOST, PlaceChoice, ProjectRecord, refusals},
};

/// How long a remote has to answer `ls-remote` before a clone.
const REACH: Duration = Duration::from_secs(10);
/// How long a host clone may take.
const CLONE: Duration = Duration::from_secs(600);
/// How long a new sandbox project may take: its image, clone, and container.
const CONTAINER: Duration = Duration::from_secs(1800);
const MAX_SUBDIR: usize = 512;

/// What a launch of a project on a place does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Starts in this checkout: on the host under the project's name, in a
    /// sandbox under the sandbox's.
    Run {
        place: String,
        label: String,
        path: String,
    },
    /// Clones the origin into this folder on the host first.
    CloneHost { url: String, into: PathBuf },
    /// Makes the project's own container, cloned from its origin, first.
    CreateContainer { url: String, name: String },
    /// Makes a run of the project's repository first: the one named, else one
    /// named after the agent's `--name`, else after the project.
    CreateRun {
        kind: RunKind,
        name: Option<String>,
        repository: String,
    },
}

/// What placing reads, once for a listing of every project or a launch:
/// `[sandboxes]` with its sandbox projects, this worker's tags, the
/// sandboxes' links, and, when asked, the git hosts
/// sandboxes reach and each record's clone URL.
pub struct Known {
    settings: Result<vendetta_base::settings::sandboxes::Settings, String>,
    sandboxes: Vec<String>,
    worker_tags: Vec<String>,
    links: Vec<std::sync::Arc<vendetta_people::people::sandboxes::link::Link>>,
    /// Each linked sandbox's clone, by its name.
    clones: std::collections::HashMap<String, String>,
    served: std::cell::OnceCell<Vec<String>>,
    urls: std::cell::RefCell<std::collections::HashMap<String, Option<String>>>,
    /// The kinds of run this worker makes.
    runs: Vec<RunKind>,
}

impl Known {
    pub fn read() -> Self {
        let settings = vendetta_people::people::sandboxes::settings(
            vendetta_base::config::running().map(ToOwned::to_owned),
        )
        .map_err(|error| format!("{error:#}"));
        let links = vendetta_people::people::sandboxes::link::links()
            .map(|links| links.all())
            .unwrap_or_default();
        Self {
            // Those configured now, as the records' sweep reads them,
            // whether or not linked yet.
            sandboxes: settings
                .as_ref()
                .map(|settings| settings.projects.keys().cloned().collect())
                .unwrap_or_default(),
            settings,
            worker_tags: vendetta_base::config::load_current()
                .map(|config| config.worker.tags)
                .unwrap_or_default(),
            clones: links
                .iter()
                .filter_map(|link| {
                    let clone = link.sandbox.clone.to_str()?.to_owned();
                    Some((link.sandbox.name.clone(), clone))
                })
                .collect(),
            links,
            served: std::cell::OnceCell::new(),
            urls: std::cell::RefCell::default(),
            runs: runs::kinds(),
        }
    }

    /// What a test knows: these sandboxes, nothing configured or served.
    #[cfg(test)]
    fn of(sandboxes: &[&str]) -> Self {
        Self {
            settings: Err("no config in a unit test".into()),
            sandboxes: sandboxes.iter().map(|name| (*name).to_owned()).collect(),
            worker_tags: Vec::new(),
            links: Vec::new(),
            clones: std::collections::HashMap::new(),
            served: std::cell::OnceCell::from(Vec::new()),
            urls: std::cell::RefCell::default(),
            runs: Vec::new(),
        }
    }

    /// The hosts of `[hosts]`, and the host each sandbox project is on.
    fn hosts(
        &self,
    ) -> (
        Vec<String>,
        std::collections::BTreeMap<String, Option<String>>,
    ) {
        self.settings
            .as_ref()
            .map(|settings| {
                let on = settings
                    .projects
                    .iter()
                    .map(|(name, project)| (name.clone(), project.on_host.clone()))
                    .collect();
                (vendetta_people::people::sandboxes::box_names(settings), on)
            })
            .unwrap_or_default()
    }

    fn served_hosts(&self) -> &[String] {
        self.served.get_or_init(served_hosts)
    }

    /// The kinds of run this worker makes, as clients show them.
    pub fn run_kinds(&self) -> Vec<vendetta_app_wire::RunKind> {
        self.runs.clone()
    }

    /// The repository a run of `record` is of: its clone URL, no login in it.
    /// None for one with no remote, or a sandbox's own project.
    fn repository(&self, record: &ProjectRecord) -> Option<String> {
        let url = record
            .id
            .starts_with("git:")
            .then(|| self.clone_url(record));
        Some(identity::split_login(&url??).0)
    }

    fn clone_url(&self, record: &ProjectRecord) -> Option<String> {
        self.urls
            .borrow_mut()
            .entry(record.id.clone())
            .or_insert_with(|| clone_url(record))
            .clone()
    }
}

/// Refuses the place `auto` where something from before has that name.
pub fn taken(what: &str) -> Result<()> {
    bail!(
        "{}: a {what} is called {AUTO}, which stands for any computer; rename it",
        refusals::PLACE_UNKNOWN
    )
}

/// Refuses the place `auto` while a computer or a sandbox here has that name:
/// an agent meant for it never starts on another.
pub fn auto_is_free() -> Result<()> {
    let computers = super::registry::fleet_places();
    if computers.iter().any(|place| place.place == AUTO) || super::registry::me() == AUTO {
        return taken("computer");
    }
    if Known::read().sandboxes.iter().any(|name| name == AUTO) {
        return taken("sandbox");
    }
    Ok(())
}

/// The place a project's own container would be: its name, folded as a
/// sandbox project's is.
fn own_container(record: &ProjectRecord) -> Option<String> {
    // `auto` is no place's name.
    vendetta_protocol::sandbox_name(&record.name).filter(|name| name != AUTO)
}

/// The checkouts of `record` there are on `place`, the one a start takes
/// first: the main checkouts in the order they were filed, so a second clone
/// never takes over from the first, then the linked worktrees, the one seen
/// last first.
fn present_all<'a>(record: &'a ProjectRecord, place: &str) -> Vec<&'a Checkout> {
    let mut there: Vec<&Checkout> = record
        .checkouts
        .iter()
        // This worker's own: another's checkout names its worker, though a
        // worker may be named like a place here.
        .filter(|checkout| {
            checkout.worker.is_empty()
                && checkout.place == place
                && checkout.state == CheckoutState::Present
        })
        .collect();
    there.sort_by_key(|checkout| checkout.worktree.then_some(Reverse(checkout.seen_ms)));
    there
}

fn present<'a>(record: &'a ProjectRecord, place: &str) -> Option<&'a str> {
    let first = present_all(record, place).into_iter().next()?;
    Some(&first.path)
}

/// The URL a clone of the project comes from: a host checkout's origin as it
/// is written, its login too, else the id's, over https.
pub fn clone_url(record: &ProjectRecord) -> Option<String> {
    let Some(normalized) = record.id.strip_prefix("git:") else {
        // A sandbox project's, which its sandbox is made from.
        return record.origin.clone();
    };
    let written = record
        .checkouts
        .iter()
        .filter(|checkout| checkout.own_host() && checkout.state == CheckoutState::Present)
        .find_map(|checkout| {
            let root = identity::root(Path::new(&checkout.path))?;
            let url = identity::remote_url(&root.common)?;
            (identity::normalize(&url).as_deref() == Some(normalized)).then_some(url)
        });
    Some(written.unwrap_or_else(|| format!("https://{normalized}")))
}

fn host_of(url: &str) -> Option<String> {
    identity::normalize(url)
        .and_then(|normalized| normalized.split_once('/').map(|(host, _)| host.to_owned()))
}

/// The git hosts a sandbox reaches: the admin's git proxy's and the
/// providers' (GitHub and the like).
fn served_hosts() -> Vec<String> {
    let mut hosts: Vec<String> = vendetta_people::git_proxy::status()["source"]["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|host| host.as_str().map(str::to_ascii_lowercase))
        .collect();
    hosts.extend(
        vendetta_people::people::connections::git_hosts()
            .into_iter()
            .flat_map(|(_, hosts)| hosts)
            .map(|host| host.to_ascii_lowercase()),
    );
    hosts
}

fn refused(code: &str, why: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("{code}: {why}")
}

/// Why no run was begun, by a code of a start's refusal in place of its own:
/// no agent started, so a launch may be asked again.
fn unmade(error: anyhow::Error) -> anyhow::Error {
    let said = format!("{error:#}");
    match said.split_once(": ") {
        Some((refusals::PLACE_UNKNOWN, _)) => error,
        Some((code, why)) if code.contains('_') && !code.contains(' ') => {
            refused(refusals::UNREACHABLE, why)
        }
        _ => refused(refusals::UNREACHABLE, said),
    }
}

/// What launching `record` on `place` does, from what is known now: nothing
/// is run, so it serves listings as well as launches.
pub fn decide(record: &ProjectRecord, place: &str, known: &Known) -> Result<Decision> {
    ensure!(
        !record.chats,
        "Chats has no checkouts: start a chat without a project"
    );
    if let Some(path) = present(record, place) {
        let label = if place == HOST {
            record.name.clone()
        } else {
            place.to_owned()
        };
        return Ok(Decision::Run {
            place: place.into(),
            label,
            path: path.into(),
        });
    }
    let sandbox = known.sandboxes.iter().any(|name| name == place);
    let own = own_container(record).is_some_and(|name| name == place);
    if place != HOST
        && !sandbox
        && !own
        && let Some((kind, name)) = runs::parse_in(&known.runs, place)
    {
        if let Some(name) = &name {
            runs::check_name(&kind, name)?;
        }
        let repository = known.repository(record).ok_or_else(|| {
            let why = format!("{} has no remote a run could check out", record.name);
            refused(refusals::NO_CHECKOUT, why)
        })?;
        return Ok(Decision::CreateRun {
            kind,
            name,
            repository,
        });
    }
    if place != HOST && !sandbox && !own {
        return Err(refused(
            refusals::PLACE_UNKNOWN,
            format!("no place is named {place}"),
        ));
    }
    // A sandbox's own project, its clone not filed yet, starts in it.
    if sandbox
        && vendetta_base::project_identity::sandbox_own(&record.id, place)
        && let Some(clone) = known.clones.get(place)
    {
        return Ok(Decision::Run {
            place: place.into(),
            label: place.into(),
            path: clone.clone(),
        });
    }
    let Some(url) = known.clone_url(record) else {
        return Err(refused(
            refusals::NO_CHECKOUT,
            format!(
                "{} has no remote to clone, and no checkout on {place}",
                record.name
            ),
        ));
    };
    if place == HOST {
        // A sandbox project runs in its sandbox, made again from its origin.
        if !record.id.starts_with("git:") {
            return Err(refused(
                refusals::NO_CHECKOUT,
                format!(
                    "{} is a sandbox project: it runs in its sandbox",
                    record.name
                ),
            ));
        }
        let checkouts = known
            .settings
            .as_ref()
            .map(vendetta_people::people::sandboxes::checkouts_folder)
            .map_err(|error| anyhow::anyhow!("{error}"))
            .context("Reading [sandboxes] checkouts")?;
        return Ok(Decision::CloneHost {
            url,
            into: checkouts.join(&record.name),
        });
    }
    if sandbox {
        // A sandbox holds its own project's clone, never another's. Its own
        // container, once made, is a project of its own (owner, 2026-12-04):
        // a launch there goes through that project.
        let why = if own {
            format!("{place} is a project of its own: start its agents from it")
        } else {
            format!(
                "{place} runs another project; {} gets a container of its own",
                record.name
            )
        };
        return Err(refused(refusals::NO_CHECKOUT, why));
    }
    let host = host_of(&url).unwrap_or_default();
    if !known.served_hosts().contains(&host) {
        return Err(refused(
            refusals::UNREACHABLE,
            format!("no git proxy or provider serves {host} for a container"),
        ));
    }
    Ok(Decision::CreateContainer {
        url,
        name: place.into(),
    })
}

/// Where a launch of `record` with no place runs: its `default_place`, or
/// `host` when that is a sandbox here that runs another project, which
/// would refuse it (a default left from before a sandbox's clone was a
/// project of its own).
pub fn default_place(record: &ProjectRecord, known: &Known) -> String {
    let place = record.default_place.as_str();
    let refuses = place != HOST
        && known.sandboxes.iter().any(|name| name == place)
        && present(record, place).is_none()
        && !vendetta_base::project_identity::sandbox_own(&record.id, place);
    if refuses { HOST } else { place }.to_owned()
}

/// Where Auto starts `record` without a coordinator to pick: on this computer,
/// a project that lives in a sandbox alone in its own.
fn auto_here(record: &ProjectRecord, known: &Known) -> String {
    if record.id.starts_with("git:") || present(record, HOST).is_some() {
        return HOST.to_owned();
    }
    default_place(record, known)
}

/// Every place `record` could start on, as `list_projects` offers them.
pub fn places(record: &ProjectRecord, known: &Known) -> Vec<PlaceChoice> {
    let sandboxes = &known.sandboxes;
    let (worker_tags, listed) = (&known.worker_tags, &known.links);
    let mut names: Vec<String> = vec![HOST.into()];
    // A sandbox runs only its own project: one with no checkout of this one
    // runs another, and is never a place of it.
    names.extend(
        sandboxes
            .iter()
            .filter(|sandbox| {
                present(record, sandbox).is_some()
                    || vendetta_base::project_identity::sandbox_own(&record.id, sandbox)
            })
            .cloned(),
    );
    // Its own container until it is made: then it is a project of its own.
    if !record.chats
        && let Some(own) =
            own_container(record).filter(|own| !names.contains(own) && !sandboxes.contains(own))
        && (record.id.starts_with("git:") || record.origin.is_some())
    {
        names.push(own);
    }
    let runs: Vec<PlaceChoice> = known
        .runs
        .iter()
        .filter(|kind| !names.contains(&kind.kind))
        .filter_map(|kind| {
            let support = runs::offer(kind, &known.repository(record)?)?;
            Some(PlaceChoice {
                place: kind.kind.clone(),
                kind: vendetta_protocol::rpc::projects::PlaceKind::Run,
                clonable: support.available,
                reason: support.reason.filter(|_| !support.available),
                ..PlaceChoice::default()
            })
        })
        .collect();
    names
        .into_iter()
        .map(|place| {
            let (os, tags) = if place == HOST {
                (std::env::consts::OS.to_owned(), worker_tags.clone())
            } else {
                let link = listed.iter().find(|link| link.sandbox.name == place);
                (
                    link.and_then(|link| link.platform())
                        .map_or_else(|| "linux".to_owned(), |platform| platform.os),
                    link.map(|link| {
                        vendetta_people::people::sandboxes::route::tags_of(&link.sandbox)
                    })
                    .unwrap_or_default(),
                )
            };
            let mut choice = PlaceChoice {
                kind: if place == HOST {
                    vendetta_protocol::rpc::projects::PlaceKind::Host
                } else {
                    vendetta_protocol::rpc::projects::PlaceKind::Sandbox
                },
                place: place.clone(),
                os,
                tags,
                ..PlaceChoice::default()
            };
            if record.chats {
                choice.clonable = false;
                if place != HOST {
                    choice.reason = Some(format!("{}: Chats runs here", refusals::NO_CHECKOUT));
                }
                return choice;
            }
            match decide(record, &place, known) {
                Ok(Decision::Run { path, .. }) => choice.checkout = Some(path),
                Ok(Decision::CloneHost { .. }) => choice.clonable = true,
                Ok(Decision::CreateContainer { .. }) => {
                    choice.clonable = true;
                    choice.hosts = known.hosts().0;
                }
                Ok(Decision::CreateRun { .. }) => {}
                Err(error) => choice.reason = Some(format!("{error:#}")),
            }
            choice
        })
        .chain(runs)
        .collect()
}

/// A relative folder inside a checkout: no `..`, no root, plain text.
fn subdir(given: Option<&str>) -> Result<Option<&str>> {
    let Some(subdir) = given
        .map(|subdir| subdir.trim_matches('/'))
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    ensure!(
        subdir.len() <= MAX_SUBDIR
            && !subdir.chars().any(char::is_control)
            && Path::new(subdir)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_))),
        "subdir must be a folder inside the checkout"
    );
    Ok(Some(subdir))
}

/// Whether the remote answers from here, with the owner's own git.
fn reachable(url: &str) -> Result<()> {
    let mut command = vendetta_instance::command("git");
    command
        .args(["ls-remote", "--heads", "--", url])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    let unreachable = |why: &str| {
        refused(
            refusals::UNREACHABLE,
            identity::split_login(url).0 + ": " + &identity::without_login(why),
        )
    };
    let ran = vendetta_people::people::sandboxes::provisioner::bounded(command, REACH)
        .map_err(|error| unreachable(&format!("{error:#}")))?;
    if !ran.success() {
        let last = ran.stderr.trim().lines().last();
        return Err(unreachable(last.unwrap_or("it did not answer")));
    }
    Ok(())
}

/// Whether a launch by `args` may make a run: one named by its kind, which
/// costs its account and so is asked for by the owner or a manager alone.
pub fn may_make_run(args: &Value) -> bool {
    let place = args["place"].as_str().filter(|place| *place != HOST);
    place.is_some_and(|place| runs::parse(place).is_some())
}

/// What a launch by record became.
pub enum Placed {
    /// The launch, now naming its checkout: `cwd`, and `project` as its
    /// session; `extra` goes into a check's answer.
    Launch { args: Value, extra: Value },
    /// The answer: a check's, or the job making the place, nothing launched.
    Answer(Value),
}

/// A `create_agent` with `project_id` or `place`, made a launch in a
/// checkout, a clone job, or a refusal. One with neither is left as it is.
pub fn place_launch(mut args: Value) -> Result<Placed> {
    let id = args["project_id"].as_str().unwrap_or_default().to_owned();
    let place = args["place"].as_str().map(str::to_owned);
    let sub = subdir(args["subdir"].as_str())?.map(str::to_owned);
    let on_host = args["host"].as_str().map(str::to_owned);
    let check = args["check_only"] == true;
    let picked = args["picked"] == true;
    if place.as_deref() == Some(AUTO) {
        auto_is_free()?;
    }
    let place = match place.as_deref() {
        // This computer, which a chat or a folder names by itself.
        Some(AUTO) if id.is_empty() => Some(HOST.to_owned()),
        _ => place,
    };
    if let Some(map) = args.as_object_mut() {
        for field in ["project_id", "place", "subdir", "host"] {
            map.remove(field);
        }
    }
    if id.is_empty() {
        ensure!(
            sub.is_none() && on_host.is_none(),
            "subdir and host are for a launch by project_id"
        );
        match place.as_deref() {
            // A folder on this host; a person's agents run only in sandboxes.
            Some(HOST)
                if args["cwd"].as_str().is_some_and(|cwd| !cwd.is_empty())
                    && !vendetta_base::settings::person::is_person() =>
            {
                let extra = json!({"place": HOST, "cwd": args["cwd"]});
                return Ok(Placed::Launch { args, extra });
            }
            None | Some(HOST) => {
                return Ok(Placed::Launch {
                    args,
                    extra: json!({}),
                });
            }
            Some(other) => bail!(
                "{}: a launch on {other} names its project_id",
                refusals::PLACE_UNKNOWN
            ),
        }
    }
    let record = super::registry::records()?
        .into_iter()
        .find(|record| record.id == id)
        .ok_or_else(|| refused(refusals::UNKNOWN, format!("no project has the id {id}")))?;
    if record.chats {
        ensure!(
            place
                .as_deref()
                .is_none_or(|place| [HOST, AUTO].contains(&place)),
            "{}: Chats runs on this worker",
            refusals::PLACE_UNKNOWN
        );
        ensure!(
            sub.is_none() && on_host.is_none(),
            "A chat has no checkout for subdir or host"
        );
        return Ok(Placed::Launch {
            args,
            extra: json!({"place": HOST}),
        });
    }
    let known = Known::read();
    let place = match place {
        Some(place) if place == AUTO => auto_here(&record, &known),
        Some(place) => place,
        None => default_place(&record, &known),
    };
    let decision = decide(&record, &place, &known).and_then(|decision| {
        let Some(on_host) = &on_host else {
            return Ok(decision);
        };
        let (named, on) = known.hosts();
        ensure!(
            named.contains(on_host),
            "{}: no host {on_host} in [hosts]",
            refusals::PLACE_UNKNOWN
        );
        match &decision {
            Decision::CreateContainer { .. } => {}
            Decision::Run { place, .. }
                if on.get(place).is_some_and(|on| on.as_ref() == Some(on_host)) => {}
            _ => bail!(
                "{}: {place} is not the project's own sandbox on {on_host}",
                refusals::PLACE_UNKNOWN
            ),
        }
        Ok(decision)
    });
    // Listings show what its provisioner last said; a launch asks it.
    let decision = decision.and_then(|decision| {
        if let Decision::CreateRun {
            kind,
            name,
            repository,
        } = &decision
            && name.as_deref().and_then(runs::making).is_none()
        {
            runs::check(kind, repository).map_err(unmade)?;
        }
        Ok(decision)
    });
    // Nothing is cloned nor made for an agent that could not start there.
    let decision = decision.and_then(|decision| {
        if matches!(
            decision,
            Decision::CloneHost { .. } | Decision::CreateContainer { .. }
        ) && let Some(why) = crate::rules::none_starts(&place)?
        {
            bail!(
                "{}: No agent may run on {place}: {why}",
                refusals::HARNESS_DENIED
            );
        }
        Ok(decision)
    });
    let decision = match decision {
        Ok(decision) => decision,
        Err(error) if check => {
            return Ok(Placed::Answer(
                json!({"checked": true, "place": place, "refused": format!("{error:#}")}),
            ));
        }
        Err(error) => return Err(error),
    };
    match decision {
        Decision::Run { place, label, path } => {
            // Of several checkouts here, one that has the folder asked for.
            let path = match &sub {
                Some(sub) if place == HOST => present_all(&record, HOST)
                    .into_iter()
                    .map(|c| c.path.clone())
                    .find(|path| Path::new(path).join(sub).is_dir())
                    .unwrap_or(path),
                _ => path,
            };
            let cwd = match &sub {
                Some(sub) => Path::new(&path).join(sub).display().to_string(),
                None => path.clone(),
            };
            args["cwd"] = json!(cwd);
            args["project"] = json!(label);
            Ok(Placed::Launch {
                args,
                extra: json!({"place": place, "checkout": path, "cwd": cwd, "project": label}),
            })
        }
        Decision::CloneHost { url, into } => {
            let clone = shown_clone(&url, json!({"into": into}));
            ensure!(
                !into.exists(),
                "{}: {} is already there and is no checkout of {}",
                refusals::NO_CHECKOUT,
                into.display(),
                record.name
            );
            // Auto asks the next computer before anything is saved here.
            if check && picked {
                reachable(&url)?;
            }
            if check {
                return Ok(Placed::Answer(
                    json!({"checked": true, "place": place, "clone": clone}),
                ));
            }
            reachable(&url)?;
            let job = clone_on_host(&record, &url, &into)?;
            Ok(Placed::Answer(
                json!({"job": job, "place": place, "clone": clone}),
            ))
        }
        Decision::CreateRun {
            kind,
            name,
            repository,
        } => {
            if check {
                return Ok(Placed::Answer(
                    json!({"checked": true, "place": place, "run": kind}),
                ));
            }
            let agent = args["name"].as_str().filter(|name| !name.trim().is_empty());
            let job = runs::make(runs::New {
                kind: &kind,
                name,
                words: agent.unwrap_or(&record.name),
                repository,
                project: Some(record.id.clone()),
            })
            .map_err(unmade)?;
            Ok(Placed::Answer(
                json!({"place": job.target, "job": job, "run": kind}),
            ))
        }
        Decision::CreateContainer { url, name } => {
            let clone = match &on_host {
                Some(on_host) => shown_clone(&url, json!({"host": on_host})),
                None => shown_clone(&url, json!({})),
            };
            if check {
                return Ok(Placed::Answer(
                    json!({"checked": true, "place": place, "clone": clone}),
                ));
            }
            reachable(&url)?;
            let job =
                vendetta_people::people::admin::clone_container(&url, &name, on_host, CONTAINER)?;
            Ok(Placed::Answer(
                json!({"job": job, "place": place, "clone": clone}),
            ))
        }
    }
}

/// An answer's `clone`: `at` with the URL cloned, never the login in it.
fn shown_clone(url: &str, mut at: Value) -> Value {
    at["url"] = json!(identity::split_login(url).0);
    at
}

vendetta_instance::instance_local! {
    /// The job that clones into each folder, by the folder: the last one begun.
    static CLONES: std::sync::Mutex<std::collections::BTreeMap<PathBuf, String>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
}

/// `git clone URL INTO` with the owner's own credentials, as a job; the
/// folder filed as the project's checkout once it is there, and nothing left
/// of a clone that failed. It clones beside the folder, so that one cut off
/// halfway doesn't pass for a checkout. Asked again meanwhile, it is one job.
fn clone_on_host(record: &ProjectRecord, url: &str, into: &Path) -> Result<Value> {
    use vendetta_people::people::admin::jobs;
    let mut clones = CLONES.lock().unwrap();
    if let Some(job) = clones
        .get(into)
        .and_then(|id| jobs::list().into_iter().find(|job| job.id == *id))
        && job.state == vendetta_protocol::rpc::people::JobState::Running
    {
        return Ok(serde_json::to_value(job)?);
    }
    let parent = into.parent().context("A clone lies in a folder")?;
    std::fs::create_dir_all(parent).with_context(|| format!("Making {}", parent.display()))?;
    let name = into.file_name().context("A clone has a name")?;
    let part = parent.join(format!(".{}.cloning", name.to_string_lossy()));
    match std::fs::remove_dir_all(&part) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(error).with_context(|| format!("Removing {}", part.display()));
        }
        _ => {}
    }
    let argv: Vec<OsString> = vec![
        "git".into(),
        "clone".into(),
        "--quiet".into(),
        "--".into(),
        url.into(),
        part.clone().into(),
    ];
    let job = jobs::begin(jobs::Kind::ProjectClone, None, &record.name, &["clone"])?;
    clones.insert(into.to_path_buf(), job.id.clone());
    let folder = into.to_path_buf();
    let expected = record.id.clone();
    jobs::run(&job.id, argv, CLONE, move |ok| {
        if !ok || folder.exists() || std::fs::rename(&part, &folder).is_err() {
            let _ = std::fs::remove_dir_all(&part);
            return None;
        }
        let located = super::registry::locate(&folder.display().to_string());
        (located.id == expected).then(|| jobs::JobResult::Cloned {
            checkout: folder.to_string_lossy().into_owned(),
        })
    })?;
    Ok(serde_json::to_value(job)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, checkouts: &[(&str, &str)]) -> ProjectRecord {
        ProjectRecord {
            id: id.into(),
            name: "api".into(),
            default_place: HOST.into(),
            checkouts: checkouts
                .iter()
                .map(|(place, path)| Checkout {
                    worker: String::new(),
                    place: (*place).into(),
                    path: (*path).into(),
                    seen_ms: 1,
                    state: CheckoutState::Present,
                    worktree: false,
                })
                .collect(),
            ..ProjectRecord::default()
        }
    }

    #[test]
    fn a_run_not_begun_is_refused_by_one_code() {
        for (said, refused) in [
            (
                "No workflow on main",
                "project_unreachable: No workflow on main",
            ),
            (
                "host_busy: svc-x could not be ended yet",
                "project_unreachable: svc-x could not be ended yet",
            ),
            (
                "place_unknown: a new svc is named svc-NAME",
                "place_unknown: a new svc is named svc-NAME",
            ),
            (
                "No route to desk: timed out",
                "project_unreachable: No route to desk: timed out",
            ),
        ] {
            assert_eq!(unmade(anyhow::anyhow!(said)).to_string(), refused);
        }
    }

    #[test]
    fn a_checkout_there_runs_there_under_its_name() {
        let api = record(
            "git:h.dev/o/api",
            &[("host", "/h/api"), ("lab", "/s/lab/lab")],
        );
        let sandboxes = Known::of(&["lab"]);
        assert_eq!(
            decide(&api, HOST, &sandboxes).unwrap(),
            Decision::Run {
                place: HOST.into(),
                label: "api".into(),
                path: "/h/api".into()
            }
        );
        assert_eq!(
            decide(&api, "lab", &sandboxes).unwrap(),
            Decision::Run {
                place: "lab".into(),
                label: "lab".into(),
                path: "/s/lab/lab".into()
            }
        );
    }

    /// A provisioner of runs that can start none of `api` now.
    struct Service;

    impl vendetta_provision::Provisioner for Service {
        fn call(&self, _: vendetta_provision::Call) -> Result<Value> {
            bail!("It makes no sandboxes")
        }

        fn host(&self, call: vendetta_provision::host::HostCall) -> Result<Value> {
            let vendetta_provision::host::HostRequest::Check { repositories } = call.request else {
                bail!("Only asked to check")
            };
            assert_eq!(repositories, ["https://h.dev/o/api"], "with no login in it");
            Ok(json!({"https://h.dev/o/api": {"available": false, "reason": "No workflow"}}))
        }
    }

    impl vendetta_provision::InProcess for Service {
        fn stream(&self, _: vendetta_provision::Request) -> Result<std::os::unix::net::UnixStream> {
            bail!("It runs no command")
        }
    }

    #[test]
    fn a_kind_of_run_is_a_place_of_the_repositories_it_can_start() {
        vendetta_provision::install("svc", std::sync::Arc::new(Service));
        let api = record("git:h.dev/o/api", &[]);
        let mut known = Known::of(&["svc-box"]);
        known.runs = vec![RunKind {
            kind: "svc".into(),
            name: "Service run".into(),
            ..RunKind::default()
        }];
        let url = "https://me:hunter2@h.dev/o/api".to_owned();
        known.urls.borrow_mut().insert(api.id.clone(), Some(url));
        let run = |name: Option<&str>| Decision::CreateRun {
            kind: known.runs[0].clone(),
            name: name.map(str::to_owned),
            repository: "https://h.dev/o/api".into(),
        };
        assert_eq!(decide(&api, "svc", &known).unwrap(), run(None));
        assert_eq!(decide(&api, "svc-x", &known).unwrap(), run(Some("svc-x")));
        let refused = |record: &ProjectRecord, place: &str| {
            decide(record, place, &known).unwrap_err().to_string()
        };
        // A sandbox called so is that sandbox, and a name no host has is none.
        assert!(refused(&api, "svc-box").starts_with(refusals::NO_CHECKOUT));
        let odd = refused(&api, "svc-Fix_Login");
        assert!(odd.contains("a-z, 0-9 and '-'"), "{odd}");
        assert!(refused(&api, "svcs").starts_with(refusals::PLACE_UNKNOWN));
        let local = record("local:box:1", &[]);
        assert!(refused(&local, "svc").starts_with(refusals::NO_CHECKOUT));

        // Listed once its provisioner answered, and only for a repository.
        let listed = |record: &ProjectRecord| {
            let places = places(record, &known);
            places.into_iter().find(|place| place.place == "svc")
        };
        assert_eq!(listed(&api), None);
        runs::refresh();
        let end = std::time::Instant::now() + Duration::from_secs(10);
        let place = loop {
            if let Some(place) = listed(&api) {
                break place;
            }
            assert!(std::time::Instant::now() < end, "never listed");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(place.kind, vendetta_protocol::rpc::projects::PlaceKind::Run);
        assert!(!place.clonable && place.reason.is_some(), "{place:?}");
        assert_eq!(listed(&local), None);
    }

    #[test]
    fn the_main_checkout_runs_though_a_worktree_was_seen_later() {
        for place in [HOST, "lab"] {
            let mut api = record(
                "git:h.dev/o/api",
                &[(place, "/h/api"), (place, "/h/api-wt")],
            );
            api.checkouts[1].worktree = true;
            api.checkouts[1].seen_ms = 2;
            assert_eq!(present(&api, place), Some("/h/api"));
            // With no main checkout there, the worktree seen last.
            api.checkouts[0].state = CheckoutState::Gone;
            assert_eq!(present(&api, place), Some("/h/api-wt"));
        }
    }

    #[test]
    fn a_second_clone_never_takes_over_from_the_first() {
        for place in [HOST, "lab"] {
            let mut api = record("git:h.dev/o/api", &[(place, "/h/api"), (place, "/h/two")]);
            api.checkouts[1].seen_ms = 2;
            assert_eq!(present(&api, place), Some("/h/api"));
            // While the first is gone, the second; back again, the first.
            api.checkouts[0].state = CheckoutState::Gone;
            assert_eq!(present(&api, place), Some("/h/two"));
            api.checkouts[0].state = CheckoutState::Present;
            assert_eq!(present(&api, place), Some("/h/api"));
        }
    }

    #[test]
    fn another_workers_checkout_is_never_one_here_though_it_is_named_host() {
        let mut api = record("git:h.dev/o/api", &[("host", "/h/api")]);
        api.checkouts[0].worker = "aaaa".into();
        assert_eq!(present(&api, HOST), None);
        assert_eq!(clone_url(&api).as_deref(), Some("https://h.dev/o/api"));
    }

    #[test]
    fn with_no_checkout_it_clones_or_is_refused_before_anything_runs() {
        let sandboxes = Known::of(&["lab"]);
        let local = record("local:host:ab", &[]);
        let error = decide(&local, HOST, &sandboxes).unwrap_err().to_string();
        assert!(error.starts_with(refusals::NO_CHECKOUT), "{error}");
        let api = record("git:h.dev/o/api", &[]);
        let error = decide(&api, "nowhere", &sandboxes).unwrap_err().to_string();
        assert!(error.starts_with(refusals::PLACE_UNKNOWN), "{error}");
        // Another project's sandbox never takes it.
        let error = decide(&api, "lab", &sandboxes).unwrap_err().to_string();
        assert!(error.starts_with(refusals::NO_CHECKOUT), "{error}");
        // Its own container, when no proxy serves its host, is unreachable.
        let error = decide(&api, "api", &sandboxes).unwrap_err().to_string();
        assert!(error.starts_with(refusals::UNREACHABLE), "{error}");
        assert_eq!(clone_url(&api).as_deref(), Some("https://h.dev/o/api"));
    }

    #[test]
    fn an_answer_and_a_refusal_name_the_url_without_its_user_info() {
        let url = "https://me:pw@127.0.0.1:1/o/api";
        assert_eq!(
            shown_clone(url, json!({"host": "lab"})),
            json!({"url": "https://127.0.0.1:1/o/api", "host": "lab"})
        );
        // Nothing listens there.
        let error = reachable(url).unwrap_err().to_string();
        assert!(error.starts_with(refusals::UNREACHABLE), "{error}");
        assert!(error.contains("https://127.0.0.1:1/o/api: "), "{error}");
        assert!(!error.contains("me:pw"), "{error}");
        // White space in its password, which git refuses: shown without it too.
        assert_eq!(
            shown_clone("https://me:p w@h.dev/o/api", json!({})),
            json!({"url": "https://h.dev/o/api"})
        );
    }

    #[test]
    fn another_projects_sandbox_is_never_listed_and_each_place_says_its_kind() {
        use vendetta_protocol::rpc::projects::PlaceKind;
        let known = Known::of(&["lab", "home", "api"]);
        let api = record(
            "git:h.dev/o/api",
            &[("host", "/h/api"), ("lab", "/s/lab/lab")],
        );
        let listed: Vec<(String, PlaceKind)> = places(&api, &known)
            .into_iter()
            .map(|choice| (choice.place, choice.kind))
            .collect();
        // home runs another project; api, its own container made, is a project
        // of its own, though its clone is not filed yet.
        assert_eq!(
            listed,
            [
                (HOST.to_owned(), PlaceKind::Host),
                ("lab".to_owned(), PlaceKind::Sandbox),
            ]
        );
    }

    #[test]
    fn its_own_container_made_is_a_project_of_its_own_and_no_place_of_it() {
        let mut known = Known::of(&["api", "lab"]);
        known.clones.insert("api".into(), "/s/api/api".into());
        let api = record("git:h.dev/o/api", &[("host", "/h/api")]);
        // The sandbox's own project, its clone not filed yet, starts there.
        let own = record("local:api:00ff", &[]);
        assert_eq!(
            decide(&own, "api", &known).unwrap(),
            Decision::Run {
                place: "api".into(),
                label: "api".into(),
                path: "/s/api/api".into()
            }
        );
        let listed: Vec<String> = places(&own, &known).into_iter().map(|c| c.place).collect();
        assert_eq!(listed, [HOST, "api"]);
        // A launch there goes through the sandbox's project.
        let error = decide(&api, "api", &known).unwrap_err().to_string();
        assert!(error.starts_with(refusals::NO_CHECKOUT), "{error}");
        let listed: Vec<String> = places(&api, &known).into_iter().map(|c| c.place).collect();
        assert_eq!(listed, [HOST]);
        // Another project's sandbox never takes it.
        let error = decide(&api, "lab", &known).unwrap_err().to_string();
        assert!(error.starts_with(refusals::NO_CHECKOUT), "{error}");
    }

    #[test]
    fn a_sandbox_project_gone_is_made_again_from_its_origin_never_on_the_host() {
        let mut lab = record("local:lab:00ff", &[]);
        lab.name = "lab".into();
        lab.default_place = "lab".into();
        lab.origin = Some("https://h.dev/o/lab".into());
        let mut known = Known::of(&[]);
        known.served = std::cell::OnceCell::from(vec!["h.dev".to_owned()]);
        assert_eq!(
            decide(&lab, "lab", &known).unwrap(),
            Decision::CreateContainer {
                url: "https://h.dev/o/lab".into(),
                name: "lab".into()
            }
        );
        let error = decide(&lab, HOST, &known).unwrap_err().to_string();
        assert!(error.starts_with(refusals::NO_CHECKOUT), "{error}");
        let listed: Vec<String> = places(&lab, &known).into_iter().map(|c| c.place).collect();
        assert_eq!(listed, [HOST, "lab"]);
    }

    /// Owner, 2026-12-13: a default left on the sandbox that
    /// now runs its clone as a project of its own starts on the host, where
    /// its checkout is; the sandbox's own project and a project the sandbox
    /// holds keep theirs.
    #[test]
    fn a_default_on_a_sandbox_running_another_project_starts_on_the_host() {
        let known = Known::of(&["lab"]);
        let mut company = record("git:h.dev/o/company", &[(HOST, "/p/company")]);
        company.default_place = "lab".into();
        let place = default_place(&company, &known);
        assert_eq!(place, HOST);
        assert!(matches!(
            decide(&company, &place, &known).unwrap(),
            Decision::Run { path, .. } if path == "/p/company"
        ));
        let mut own = record("local:lab:00ff", &[("lab", "/s/lab/lab")]);
        own.default_place = "lab".into();
        assert_eq!(default_place(&own, &known), "lab");
        let mut held = record("git:h.dev/o/offers", &[("lab", "/s/lab/offers")]);
        held.default_place = "lab".into();
        assert_eq!(default_place(&held, &known), "lab");
    }

    #[test]
    fn a_subdir_stays_inside_its_checkout() {
        assert_eq!(subdir(Some("src/ui/")).unwrap(), Some("src/ui"));
        assert_eq!(subdir(Some("")).unwrap(), None);
        for bad in ["../x", "a/../../b", "a\nb", "./a"] {
            assert!(subdir(Some(bad)).is_err(), "{bad}");
        }
    }
}
