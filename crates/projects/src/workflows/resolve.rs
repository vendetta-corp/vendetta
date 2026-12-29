//! What applies where: the workflows the config names, read once per config
//! change (a local folder again at most every few seconds), and those each
//! trusted project file names, kept as the reconciler last applied them;
//! stacked for a project and roles, and the team settings they set with
//! their origins. Composed text lives in memory only.

use super::Configured;
use super::manifest::{self, Workflow};
use super::store::{self, Record};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vendetta_base::{settings::workflows::DEFAULT, source::Source};
use vendetta_protocol::rpc::workflows::{
    Effective, Manager, Origin, Part, Role, Section, Settings, Team, WorkflowEntry,
};

/// How long a local folder's read serves before it is read again.
const LIVE_FOR: Duration = Duration::from_secs(3);
/// The most workflows one agent's instructions stack.
pub const MAX_APPLIED: usize = 16;

/// One configured workflow as read.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub name: String,
    pub configured: Configured,
    pub workflow: Result<Workflow, String>,
    pub record: Option<Record>,
    pub read_at: Instant,
}

/// The default workflow as this build ships it.
pub fn builtin() -> Workflow {
    manifest::from_files(&[
        (
            manifest::FILE.to_owned(),
            include_str!("../../../../workflows/default/vendetta-workflow.toml").to_owned(),
        ),
        (
            "manager.md".to_owned(),
            include_str!("../../../../workflows/default/manager.md").to_owned(),
        ),
    ])
    .expect("the default workflow reads")
}

impl Loaded {
    fn read(name: &str, configured: &Configured) -> Self {
        if name == DEFAULT {
            return Self {
                name: name.to_owned(),
                configured: configured.clone(),
                workflow: Ok(builtin()),
                record: None,
                read_at: Instant::now(),
            };
        }
        let (workflow, record) = match &configured.path {
            Some(path) => {
                let folder = expand(path);
                (
                    manifest::load(&folder).and_then(|workflow| {
                        anyhow::ensure!(
                            workflow.manifest.name == name,
                            "{} names itself {}, not {name}",
                            folder.display(),
                            workflow.manifest.name
                        );
                        Ok(workflow)
                    }),
                    None,
                )
            }
            None => match store::installed(name) {
                Ok((record, workflow)) => (Ok(workflow), Some(record)),
                Err(error) => (Err(error), None),
            },
        };
        Self {
            name: name.to_owned(),
            configured: configured.clone(),
            workflow: workflow.map_err(|error| format!("{error:#}")),
            record,
            read_at: Instant::now(),
        }
    }

    /// Where it ranks in `project`, and its order there, when it applies:
    /// every project's first, then those the project's file names, in its
    /// order, then those the owner scoped to the project. The owner's off
    /// and `skip_projects` hold over a file.
    fn place(&self, project: &str, named: &[String]) -> Option<(u8, i64)> {
        let configured = &self.configured;
        if self.workflow.is_err()
            || !configured.enabled()
            || configured.skip_projects.iter().any(|skip| skip == project)
        {
            return None;
        }
        match &configured.projects {
            None => Some((0, configured.order)),
            Some(projects) if projects.iter().any(|named| named == project) => {
                Some((2, configured.order))
            }
            Some(_) => named
                .iter()
                .position(|name| *name == self.name)
                .map(|at| (1, at as i64)),
        }
    }

    /// Its heading's origin: the source at its commit, or its folder.
    fn origin(&self) -> (String, String) {
        if self.name == DEFAULT {
            return ("Vendetta's own".to_owned(), "local".to_owned());
        }
        match (&self.record, &self.configured.path) {
            (Some(record), _) => (record.source.text.clone(), record.short_commit().to_owned()),
            (None, Some(path)) => (path.clone(), "local".to_owned()),
            (None, None) => (String::new(), String::new()),
        }
    }

    /// Its params as they apply: the owner's over the workflow's own.
    pub fn params(&self) -> BTreeMap<String, vendetta_protocol::rpc::workflows::Param> {
        let mut params = self
            .workflow
            .as_ref()
            .map(|w| w.manifest.params.clone())
            .unwrap_or_default();
        for (name, value) in &self.configured.params {
            if params.contains_key(name) {
                params.insert(name.clone(), value.clone());
            }
        }
        params
    }

    pub fn entry(&self) -> WorkflowEntry {
        let workflow = self.workflow.as_ref().ok();
        let (source, _) = self.origin();
        WorkflowEntry {
            name: self.name.clone(),
            version: workflow
                .map(|w| w.manifest.version.clone())
                .unwrap_or_default(),
            description: workflow
                .map(|w| w.manifest.description.clone())
                .unwrap_or_default(),
            source: self.configured.source().map_or(source, |given| given.text),
            git_ref: self.configured.git_ref.clone(),
            commit: self.record.as_ref().map(|record| record.commit.clone()),
            local: self.configured.path.is_some(),
            builtin: self.name == DEFAULT,
            enabled: self.configured.enabled(),
            order: self.configured.order,
            scope: vendetta_protocol::rpc::workflows::Scope {
                projects: self.configured.projects.clone(),
                skip_projects: self.configured.skip_projects.clone(),
                roles: self.configured.roles.clone(),
            },
            instructions: workflow.map(|w| w.texts.clone()).unwrap_or_default(),
            added: self.configured.add.clone(),
            team: workflow
                .map(|w| w.manifest.team.clone())
                .unwrap_or_default(),
            manager: workflow
                .map(|w| w.manifest.manager.clone())
                .unwrap_or_default(),
            roles: workflow
                .map(|w| {
                    w.manifest
                        .roles
                        .iter()
                        .map(|(name, role)| {
                            let mut role = role.clone();
                            role.instructions = w.role_texts.get(name).cloned();
                            (name.clone(), role)
                        })
                        .collect()
                })
                .unwrap_or_default(),
            params: self.params(),
            error: self.workflow.as_ref().err().cloned(),
        }
    }
}

fn expand(path: &str) -> std::path::PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => vendetta_protocol_rt::dirs::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join(rest),
        None => std::path::PathBuf::from(path),
    }
}

#[derive(Default)]
struct State {
    configured: BTreeMap<String, Configured>,
    loaded: Arc<Vec<Loaded>>,
    /// The workflows each trusted project file names, by project.
    files: HashMap<String, Vec<String>>,
    /// `[team] headless` from each trusted project file, by project.
    team_headless: HashMap<String, bool>,
}

vendetta_instance::instance_local! {
    static STATE: Mutex<Option<State>> = Mutex::new(None);
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(guard.get_or_insert_with(State::default))
}

/// Takes `[workflows]` at start and on each config reload, reading each.
pub fn configure(workflows: &BTreeMap<String, Configured>) {
    let default = Configured::default();
    let loaded: Vec<Loaded> =
        std::iter::once((DEFAULT, workflows.get(DEFAULT).unwrap_or(&default)))
            .chain(
                workflows
                    .iter()
                    .filter(|(name, _)| name.as_str() != DEFAULT)
                    .map(|(name, configured)| (name.as_str(), configured)),
            )
            .map(|(name, configured)| Loaded::read(name, configured))
            .collect();
    with(|state| {
        state.configured = workflows.clone();
        state.loaded = Arc::new(loaded);
    });
}

/// Reads every workflow again, as after an install the config has not yet
/// reloaded: `configured` is what was just written.
pub fn refresh(name: &str, configured: Option<&Configured>) {
    let mut workflows = with(|state| state.configured.clone());
    match configured {
        Some(table) => {
            workflows.insert(name.to_owned(), table.clone());
        }
        None => {
            workflows.remove(name);
        }
    }
    configure(&workflows);
}

/// Takes the workflows the trusted project files name, by project, as the
/// reconciler applied them; each pass, kept only when changed.
pub(crate) fn set_project_files(files: HashMap<String, Vec<String>>) {
    with(|state| {
        if state.files != files {
            state.files = files;
        }
    });
}

/// Takes `[team] headless` from each trusted project file, by project.
pub(crate) fn set_project_team_headless(team_headless: HashMap<String, bool>) {
    with(|state| {
        if state.team_headless != team_headless {
            state.team_headless = team_headless;
        }
    });
}

/// `[team] headless` from `project`'s trusted `vendetta.toml`, if set.
fn project_team_headless(project: &str) -> Option<bool> {
    with(|state| state.team_headless.get(project).copied())
}

/// The workflows `project`'s file names.
fn named_in(project: &str) -> Vec<String> {
    with(|state| state.files.get(project).cloned().unwrap_or_default())
}

/// Whether the owner's config has a workflow `name`.
pub fn known(name: &str) -> bool {
    name == DEFAULT || with(|state| state.configured.contains_key(name))
}

/// Every configured workflow, local folders read again once stale.
pub fn loaded() -> Arc<Vec<Loaded>> {
    let current = with(|state| state.loaded.clone());
    if !current.iter().any(|loaded| {
        loaded.configured.path.is_some()
            && loaded.read_at.elapsed() > vendetta_protocol::scaled(LIVE_FOR)
    }) {
        return current;
    }
    let fresh: Vec<Loaded> = current
        .iter()
        .map(|loaded| {
            if loaded.configured.path.is_some()
                && loaded.read_at.elapsed() > vendetta_protocol::scaled(LIVE_FOR)
            {
                Loaded::read(&loaded.name, &loaded.configured)
            } else {
                loaded.clone()
            }
        })
        .collect();
    let fresh = Arc::new(fresh);
    with(|state| {
        if Arc::ptr_eq(&state.loaded, &current) {
            state.loaded = fresh.clone();
        }
    });
    fresh
}

/// The workflows that apply in `project`, whose file names `named`, in order.
fn applied<'a>(loaded: &'a [Loaded], project: &str, named: &[String]) -> Vec<&'a Loaded> {
    let mut applied: Vec<((u8, i64), &Loaded)> = loaded
        .iter()
        .filter_map(|loaded| Some((loaded.place(project, named)?, loaded)))
        .collect();
    applied.sort_by(|(a, x), (b, y)| (a, &x.name).cmp(&(b, &y.name)));
    applied.truncate(MAX_APPLIED);
    applied.into_iter().map(|(_, loaded)| loaded).collect()
}

/// What a workflow declares for a project: its agents and schedules.
pub struct Declares {
    pub name: String,
    pub agents: crate::projects::file::Tables,
    pub schedules: crate::projects::file::Tables,
}

/// The agents and schedules of the workflows that apply in a project known
/// as any of `projects`, whose file names `named`, in order.
pub fn declares(projects: &[&str], named: &[String]) -> Vec<Declares> {
    let loaded = loaded();
    let mut found: Vec<Declares> = Vec::new();
    for project in projects {
        for applied in applied(&loaded, project, named) {
            let Ok(workflow) = &applied.workflow else {
                continue;
            };
            let manifest = &workflow.manifest;
            if (manifest.agents.is_empty() && manifest.schedules.is_empty())
                || found.iter().any(|declares| declares.name == applied.name)
            {
                continue;
            }
            found.push(Declares {
                name: applied.name.clone(),
                agents: manifest.agents.clone(),
                schedules: manifest.schedules.clone(),
            });
        }
    }
    found
}

/// What every configured workflow is, as read: a change to one is a reason
/// to apply the project files again.
pub fn digests() -> Vec<(String, String)> {
    loaded()
        .iter()
        .map(|loaded| {
            let digest = loaded
                .workflow
                .as_ref()
                .map_or_else(Clone::clone, |w| w.digest.clone());
            (
                loaded.name.clone(),
                format!("{digest} {:?}", loaded.configured),
            )
        })
        .collect()
}

/// The parts `roles` read, `all` first, each once.
fn parts(roles: &[Role]) -> Vec<Part> {
    let mut parts = vec![Part::All];
    for role in Role::ALL {
        if roles.contains(&role) {
            parts.push(Part::role(role));
        }
    }
    parts
}

/// One workflow's text for `roles` and the named roles `named` it has, its
/// own then the owner's, part by part, its params filled in.
fn section_text(loaded: &Loaded, roles: &[Role], named: &[String]) -> String {
    let Ok(workflow) = &loaded.workflow else {
        return String::new();
    };
    let reaches = |part: Part| match part {
        Part::All => roles.iter().any(|role| loaded.configured.for_role(*role)),
        Part::Master => loaded.configured.for_role(Role::Master),
        Part::Manager => loaded.configured.for_role(Role::Manager),
        Part::Member => loaded.configured.for_role(Role::Member),
        Part::Agent => loaded.configured.for_role(Role::Agent),
    };
    let mut texts = Vec::new();
    for part in parts(roles).into_iter().filter(|part| reaches(*part)) {
        if let Some(text) = workflow.texts.get(&part) {
            texts.push(text.trim().to_owned());
        }
        if let Some(text) = loaded.configured.add.get(&part).map(|text| text.trim())
            && !text.is_empty()
        {
            texts.push(text.to_owned());
        }
    }
    for name in named {
        if let Some(text) = workflow.role_texts.get(name) {
            texts.push(text.clone());
        }
    }
    manifest::substitute(&texts.join("\n\n"), &loaded.params())
}

/// The team settings `applied` set, later ones over earlier, each workflow's
/// own under the owner's for it; `project_headless` is `vendetta.toml`'s
/// `[team] headless`, applied after global and file workflows and before
/// workflows scoped to the project.
fn settings(applied: &[&Loaded], project: &str, project_headless: Option<bool>) -> Settings {
    let mut settings = Settings::default();
    let mut applied_file = false;
    let apply_file = |settings: &mut Settings, applied_file: &mut bool| {
        if !*applied_file {
            *applied_file = true;
            if let Some(headless) = project_headless {
                settings.headless = Some(Origin {
                    value: headless,
                    from: "vendetta.toml".to_owned(),
                });
            }
        }
    };
    for loaded in applied {
        let project_scoped = loaded
            .configured
            .projects
            .as_ref()
            .is_some_and(|projects| projects.iter().any(|name| name == project));
        if project_scoped {
            apply_file(&mut settings, &mut applied_file);
        }
        let Ok(workflow) = &loaded.workflow else {
            continue;
        };
        let from = || loaded.name.clone();
        for (team, manager) in [
            (&workflow.manifest.team, &workflow.manifest.manager),
            (&loaded.configured.team, &loaded.configured.manager),
        ] {
            apply_team(&mut settings, team, &from());
            apply_manager(&mut settings, manager, &from());
        }
    }
    apply_file(&mut settings, &mut applied_file);
    settings
}

fn apply_team(settings: &mut Settings, team: &Team, from: &str) {
    if let Some(harness) = &team.harness {
        settings.harness = Some(Origin {
            value: harness.clone(),
            from: from.to_owned(),
        });
    }
    if let Some(headless) = team.headless {
        settings.headless = Some(Origin {
            value: headless,
            from: from.to_owned(),
        });
    }
    for (provider, choice) in &team.providers {
        if let Some(model) = &choice.model {
            settings.models.insert(
                provider.clone(),
                Origin {
                    value: model.clone(),
                    from: from.to_owned(),
                },
            );
        }
        if let Some(effort) = &choice.effort {
            settings.efforts.insert(
                provider.clone(),
                Origin {
                    value: effort.clone(),
                    from: from.to_owned(),
                },
            );
        }
    }
}

fn apply_manager(settings: &mut Settings, manager: &Manager, from: &str) {
    let origin = |value| Origin {
        value,
        from: from.to_owned(),
    };
    if let Some(remind) = &manager.remind_after {
        settings.remind_after = Some(origin(remind.clone()));
    }
    if let Some(max) = manager.max_members {
        settings.max_members = Some(Origin {
            value: max,
            from: from.to_owned(),
        });
    }
    if let Some(sub) = manager.sub_managers {
        settings.sub_managers = Some(Origin {
            value: sub,
            from: from.to_owned(),
        });
    }
}

/// What applies in `project` to an agent of `roles`: its text, its digest,
/// and the team settings.
pub fn effective(project: &str, roles: &[Role], named: &[String]) -> Effective {
    let loaded = loaded();
    let applied = applied(&loaded, project, &named_in(project));
    let sections: Vec<Section> = applied
        .iter()
        .filter_map(|loaded| {
            let text = section_text(loaded, roles, named);
            (!text.is_empty()).then(|| Section {
                workflow: loaded.name.clone(),
                commit: loaded.origin().1,
                text,
            })
        })
        .collect();
    let text = compose(&applied, &sections, roles);
    let digest = if text.is_empty() {
        String::new()
    } else {
        manifest::hex(&Sha256::digest(text.as_bytes()))
    };
    Effective {
        sections,
        text,
        digest,
        settings: settings(&applied, project, project_team_headless(project)),
    }
}

/// The text an agent reads: a lead, then each section under its heading.
fn compose(applied: &[&Loaded], sections: &[Section], roles: &[Role]) -> String {
    if sections.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "# The owner's workflows\n\nThe owner chose these workflows for your work: follow them \
         with your other instructions.",
    );
    if sections.len() > 1 {
        text.push_str(if roles.contains(&Role::Member) {
            " They come from several workflows: where two conflict, ask your managers which holds."
        } else {
            " They come from several workflows: where two conflict, ask the owner which holds."
        });
    }
    for section in sections {
        let (source, commit) = applied
            .iter()
            .find(|loaded| loaded.name == section.workflow)
            .map(|loaded| loaded.origin())
            .unwrap_or_default();
        let origin = match (source.is_empty(), commit.as_str()) {
            (true, _) => String::new(),
            (false, "local") => format!(" ({source})"),
            (false, _) => format!(" ({source} at {commit})"),
        };
        text.push_str(&format!(
            "\n\n## {}{origin}\n\n{}",
            section.workflow, section.text
        ));
    }
    text
}

/// The team settings that apply in `project`.
pub fn team_settings(project: &str) -> Settings {
    if vendetta_base::settings::sandboxes::inside() {
        return super::host::team_settings();
    }
    let loaded = loaded();
    settings(
        &applied(&loaded, project, &named_in(project)),
        project,
        project_team_headless(project),
    )
}

/// The named role `name` as the first workflow applying in `project` that
/// has it declares it, with that workflow's name.
pub fn named_role(
    project: &str,
    name: &str,
) -> Option<(String, vendetta_protocol::rpc::workflows::NamedRole)> {
    // In a sandbox, the host's workflows apply.
    if vendetta_base::settings::sandboxes::inside() {
        return super::host::named_role(name);
    }
    let loaded = loaded();
    applied(&loaded, project, &named_in(project))
        .into_iter()
        .find_map(|loaded| {
            let workflow = loaded.workflow.as_ref().ok()?;
            let role = workflow.manifest.roles.get(name)?;
            Some((loaded.name.clone(), role.clone()))
        })
}

/// The projects some enabled workflow names or skips, or whose file names
/// workflows: only theirs can differ from what every project reads.
pub fn scoped_projects() -> std::collections::BTreeSet<String> {
    let mut projects = scoped(&loaded());
    projects.extend(with(|state| {
        state
            .files
            .iter()
            .filter(|(_, named)| !named.is_empty())
            .map(|(project, _)| project.clone())
            .collect::<Vec<_>>()
    }));
    projects
}

fn scoped(loaded: &[Loaded]) -> std::collections::BTreeSet<String> {
    loaded
        .iter()
        .filter(|loaded| loaded.configured.enabled())
        .flat_map(|loaded| {
            let configured = &loaded.configured;
            configured
                .projects
                .iter()
                .flatten()
                .chain(&configured.skip_projects)
                .cloned()
        })
        .collect()
}

/// What every workflow was given with, for [`Source::signed_in`].
pub fn sources() -> Vec<(Source, i64)> {
    let known = |loaded: &Loaded| {
        let record = loaded.record.as_ref();
        let installed = record.map(|record| (record.source.clone(), record.installed_ms));
        Source::known(loaded.configured.source(), installed)
    };
    loaded().iter().flat_map(known).collect()
}

/// Every configured workflow as the apps and `vendetta workflow list` show it.
pub fn entries() -> Vec<WorkflowEntry> {
    loaded().iter().map(Loaded::entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(name: &str, configured: Configured, texts: &[(Part, &str)], team: Team) -> Loaded {
        Loaded {
            name: name.into(),
            configured,
            workflow: Ok(Workflow {
                manifest: manifest::Manifest {
                    vendetta_workflow: 1,
                    name: name.into(),
                    team,
                    ..Default::default()
                },
                texts: texts
                    .iter()
                    .map(|(part, text)| (*part, (*text).to_owned()))
                    .collect(),
                role_texts: BTreeMap::new(),
                digest: String::new(),
            }),
            record: None,
            read_at: Instant::now(),
        }
    }

    fn team(harness: Option<&str>, provider: &str, effort: &str) -> Team {
        let mut team = Team {
            harness: harness.map(str::to_owned),
            ..Team::default()
        };
        team.providers.insert(
            provider.into(),
            vendetta_protocol::rpc::launch::Choice {
                model: None,
                effort: Some(effort.into()),
            },
        );
        team
    }

    #[test]
    fn workflows_stack_global_first_then_project_ones_in_order() {
        let set = vec![
            loaded(
                "shop-rules",
                Configured {
                    projects: Some(vec!["shop".into()]),
                    ..Default::default()
                },
                &[(Part::Manager, "Shop manager.")],
                team(None, "claude", "high"),
            ),
            loaded(
                "b-global",
                Configured::default(),
                &[(Part::All, "Everyone B."), (Part::Member, "Member B.")],
                team(Some("codex"), "claude", "low"),
            ),
            loaded(
                "a-global",
                Configured {
                    order: 5,
                    add: [(Part::Manager, "Owner's own.".to_owned())].into(),
                    ..Default::default()
                },
                &[(Part::Manager, "Manager A.")],
                Team::default(),
            ),
            loaded(
                "off",
                Configured {
                    enabled: Some(false),
                    ..Default::default()
                },
                &[(Part::All, "Never.")],
                Team::default(),
            ),
        ];
        let applied = applied(&set, "shop", &[]);
        let names: Vec<&str> = applied.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["b-global", "a-global", "shop-rules"]);
        let roles = [Role::Manager, Role::Member];
        assert_eq!(
            section_text(applied[0], &roles, &[]),
            "Everyone B.\n\nMember B."
        );
        assert_eq!(
            section_text(applied[1], &roles, &[]),
            "Manager A.\n\nOwner's own."
        );
        assert_eq!(section_text(applied[0], &[Role::Agent], &[]), "Everyone B.");
        assert_eq!(section_text(applied[2], &[Role::Agent], &[]), "");
        let settings = settings(&applied, "shop", None);
        assert_eq!(settings.harness.as_ref().unwrap().value, "codex");
        assert_eq!(settings.efforts["claude"].value, "high");
        assert_eq!(settings.efforts["claude"].from, "shop-rules");
        // Elsewhere, the shop's own workflow is left out.
        let other: Vec<&str> = super::applied(&set, "other", &[])
            .iter()
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(other, ["b-global", "a-global"]);
    }

    #[test]
    fn a_project_file_turns_on_workflows_between_global_and_owner_scoped_ones() {
        let scoped = |projects: &[&str]| Configured {
            projects: Some(projects.iter().map(|p| (*p).to_owned()).collect()),
            ..Default::default()
        };
        let set = vec![
            loaded("global", Configured::default(), &[], Team::default()),
            loaded("owner-shop", scoped(&["shop"]), &[], Team::default()),
            loaded("elsewhere", scoped(&["other"]), &[], Team::default()),
            loaded("zeta", scoped(&[]), &[], Team::default()),
            loaded(
                "off",
                Configured {
                    enabled: Some(false),
                    ..Default::default()
                },
                &[],
                Team::default(),
            ),
            loaded(
                "skipped",
                Configured {
                    skip_projects: vec!["shop".into()],
                    ..scoped(&[])
                },
                &[],
                Team::default(),
            ),
        ];
        let named: Vec<String> = ["zeta", "elsewhere", "off", "skipped", "global", "missing"]
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        let names = |project: &str, named: &[String]| -> Vec<String> {
            applied(&set, project, named)
                .iter()
                .map(|l| l.name.clone())
                .collect()
        };
        // The file's own in its order, after every project's, before the
        // owner's for the project; off and skipped stay out.
        assert_eq!(
            names("shop", &named),
            ["global", "zeta", "elsewhere", "owner-shop"]
        );
        // Without the file, only the owner's scopes apply.
        assert_eq!(names("shop", &[]), ["global", "owner-shop"]);
        assert_eq!(names("other", &[]), ["global", "elsewhere"]);
    }

    #[test]
    fn project_files_are_kept_by_project_and_unknown_names_told() {
        configure(&BTreeMap::from([(
            "careful".to_owned(),
            Configured {
                path: Some("/nonexistent/careful".into()),
                ..Default::default()
            },
        )]));
        set_project_files(HashMap::from([(
            "shop".to_owned(),
            vec!["careful".to_owned()],
        )]));
        assert_eq!(named_in("shop"), ["careful"]);
        assert!(named_in("other").is_empty());
        assert!(known("careful") && known(DEFAULT) && !known("nobody"));
        set_project_files(HashMap::new());
        assert!(named_in("shop").is_empty());
    }

    #[test]
    fn a_role_filter_keeps_text_from_other_roles() {
        let one = loaded(
            "managers-only",
            Configured {
                roles: Some(vec![Role::Manager]),
                ..Default::default()
            },
            &[(Part::All, "All."), (Part::Manager, "Lead.")],
            Team::default(),
        );
        assert_eq!(section_text(&one, &[Role::Agent], &[]), "");
        assert_eq!(section_text(&one, &[Role::Manager], &[]), "All.\n\nLead.");
    }

    #[test]
    fn the_text_names_each_workflow_and_says_to_ask_on_conflicts() {
        let set = [
            loaded(
                "one",
                Configured::default(),
                &[(Part::All, "A.")],
                Team::default(),
            ),
            loaded(
                "two",
                Configured::default(),
                &[(Part::All, "B.")],
                Team::default(),
            ),
        ];
        let applied = applied(&set, "p", &[]);
        let sections: Vec<Section> = applied
            .iter()
            .map(|l| Section {
                workflow: l.name.clone(),
                commit: String::new(),
                text: section_text(l, &[Role::Member], &[]),
            })
            .collect();
        let text = compose(&applied, &sections, &[Role::Member]);
        assert!(text.contains("## one\n\nA."), "{text}");
        assert!(text.contains("## two\n\nB."), "{text}");
        assert!(text.contains("ask your managers"), "{text}");
        assert!(compose(&applied, &[], &[Role::Agent]).is_empty());
    }

    #[test]
    fn only_projects_a_workflow_names_or_skips_can_differ() {
        let set = [
            loaded(
                "shop-only",
                Configured {
                    projects: Some(vec!["shop".into()]),
                    ..Default::default()
                },
                &[],
                Team::default(),
            ),
            loaded(
                "not-web",
                Configured {
                    skip_projects: vec!["web".into()],
                    ..Default::default()
                },
                &[],
                Team::default(),
            ),
            loaded(
                "off",
                Configured {
                    enabled: Some(false),
                    projects: Some(vec!["old".into()]),
                    ..Default::default()
                },
                &[],
                Team::default(),
            ),
        ];
        assert_eq!(
            scoped(&set).into_iter().collect::<Vec<_>>(),
            ["shop", "web"]
        );
    }

    #[test]
    fn team_headless_stacks_global_then_project_file_then_project_workflow() {
        let global_team = Team {
            headless: Some(false),
            ..Team::default()
        };
        let project_team = Team {
            headless: Some(false),
            ..Team::default()
        };
        let set = [
            loaded("global", Configured::default(), &[], global_team),
            loaded(
                "shop-wf",
                Configured {
                    projects: Some(vec!["shop".into()]),
                    ..Default::default()
                },
                &[],
                project_team,
            ),
        ];
        // Project file [team] headless = true overrides global workflow headless = false.
        let global_only = applied(&set[..1], "shop", &[]);
        let s = settings(&global_only, "shop", Some(true));
        assert_eq!(
            s.headless,
            Some(Origin {
                value: true,
                from: "vendetta.toml".into()
            })
        );
        // Project-scoped workflow overrides vendetta.toml [team] headless = true.
        let with_project_wf = applied(&set, "shop", &[]);
        let s = settings(&with_project_wf, "shop", Some(true));
        assert_eq!(
            s.headless,
            Some(Origin {
                value: false,
                from: "shop-wf".into()
            })
        );
    }
}
