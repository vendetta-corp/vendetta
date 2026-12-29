//! Workflows: list, review, install, update, remove, and the owner's
//! settings (`crates/projects/src/workflows/`), and what an agent's instructions are.

use super::*;
use vendetta_base::source::Source;
use vendetta_projects::workflows::{resolve, store};
use vendetta_protocol::rpc::plugins::Done;
use vendetta_protocol::rpc::workflows::{
    AgentInstructions, Instructions, Reviewed, Role, WorkflowEffective, WorkflowEntry,
    WorkflowInstall, WorkflowRemove, WorkflowReview, WorkflowSet, WorkflowUpdate, Workflows,
    WorkflowsView,
};

pub(super) const METHODS: &[Method] = &[
    ("workflows", workflows),
    ("workflow_review", workflow_review),
    ("workflow_install", workflow_install),
    ("workflow_update", workflow_update),
    ("workflow_remove", workflow_remove),
    ("workflow_set", workflow_set),
    ("workflow_effective", workflow_effective),
    ("agent_instructions", agent_instructions),
    ("owner_agents", owner_agents),
    ("owner_agents_confirm", owner_agents_confirm),
];

fn config_path() -> std::path::PathBuf {
    vendetta_people::secrets::config_path()
}

fn workflows(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: Workflows = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(WorkflowsView {
        workflows: resolve::entries(),
    })?)
}

/// The entry of `name` as the worker reads it now.
fn entry(name: &str) -> Result<WorkflowEntry> {
    resolve::entries()
        .into_iter()
        .find(|entry| entry.name == name)
        .with_context(|| format!("No workflow {name}"))
}

/// `source`. One given without a login, as a listing shows it, has that of the
/// workflow it names.
fn given(source: &str, git_ref: Option<&str>) -> Result<Source> {
    Ok(Source::parse(source, git_ref)?.signed_in(resolve::sources()))
}

/// A fetched workflow, whole: anyone may read one before the owner decides.
pub(crate) fn review(source: &str, git_ref: Option<&str>) -> Result<Reviewed> {
    let source = given(source, git_ref)?;
    let review = store::review(&source)?;
    let workflow = &review.workflow;
    let name = workflow.manifest.name.clone();
    let installed = store::record(&name)?.filter(|record| record.source.url == source.url);
    let changes = match &installed {
        Some(_) => store::installed_files(&name)
            .map(|before| store::changes(&before, &review.files))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(Reviewed {
        name,
        version: workflow.manifest.version.clone(),
        description: workflow.manifest.description.clone(),
        source: source.text,
        git_ref: source.git_ref.clone(),
        commit: review.staged.commit.clone(),
        instructions: workflow.texts.clone(),
        team: workflow.manifest.team.clone(),
        manager: workflow.manifest.manager.clone(),
        roles: workflow
            .manifest
            .roles
            .iter()
            .map(|(name, role)| {
                let mut role = role.clone();
                role.instructions = workflow.role_texts.get(name).cloned();
                (name.clone(), role)
            })
            .collect(),
        params: workflow.manifest.params.clone(),
        declared: workflow.manifest.declared(),
        installed: installed.map(|record| record.commit),
        changes,
    })
}

fn workflow_review(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: WorkflowReview = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(review(
        &args.source,
        args.git_ref.as_deref(),
    )?)?)
}

/// Installs a workflow at the commit the owner saw, or a local folder live.
pub(crate) fn install(args: &WorkflowInstall) -> Result<WorkflowEntry> {
    let path = config_path();
    if args.live {
        let folder = std::path::PathBuf::from(&args.source);
        ensure!(
            folder.is_absolute() && folder.is_dir(),
            "A live workflow is a local folder, named by its absolute path"
        );
        let workflow = store::install_live(&folder, args.projects.clone(), &path)?;
        let name = workflow.manifest.name;
        refresh(&name, &path);
        return entry(&name);
    }
    let commit = args
        .commit
        .as_deref()
        .context("Name the commit you reviewed (`commit`)")?;
    let source = given(&args.source, args.git_ref.as_deref())?;
    let review = store::review(&source)?;
    let record = store::install(&review, Some(commit), args.projects.clone(), &path)?;
    refresh(&record.name, &path);
    entry(&record.name)
}

/// Moves an installed workflow to the commit the owner saw.
pub(crate) fn update(name: &str, commit: &str) -> Result<WorkflowEntry> {
    let path = config_path();
    let record = store::record(name)?
        .with_context(|| format!("{name} is not installed from a repository: nothing to update"))?;
    let mut source = record.source.clone();
    if let Some(table) = vendetta_base::install::config::table_in(store::SECTION, &path, name)?
        && let Some(given) = table.get("source").and_then(toml::Value::as_str)
    {
        // The one a listing shows and a review fetched.
        source = Source::parse(given, table.get("ref").and_then(toml::Value::as_str))?;
    }
    let review = store::review(&source)?;
    ensure!(
        review.workflow.manifest.name == name,
        "{} names itself {} now, not {name}",
        source.text,
        review.workflow.manifest.name
    );
    store::install(&review, Some(commit), None, &path)?;
    refresh(name, &path);
    entry(name)
}

pub(crate) fn remove(name: &str) -> Result<()> {
    let path = config_path();
    store::remove(name, &path)?;
    resolve::refresh(name, None);
    Ok(())
}

/// Applies the owner's change of settings.
pub(crate) fn set(args: WorkflowSet) -> Result<WorkflowEntry> {
    let path = config_path();
    let name = args.name.clone();
    store::change(&name, &path, |table| {
        if let Some(enabled) = args.enabled {
            table.enabled = (!enabled).then_some(false);
        }
        if let Some(order) = args.order {
            table.order = order;
        }
        if let Some(scope) = args.scope {
            table.projects = scope.projects;
            table.skip_projects = scope.skip_projects;
            table.roles = scope.roles;
        }
        for (part, text) in args.add {
            if text.trim().is_empty() {
                table.add.remove(&part);
            } else {
                table.add.insert(part, text);
            }
        }
        if let Some(team) = args.team {
            table.team = team;
        }
        if let Some(manager) = args.manager {
            table.manager = manager;
        }
        if let Some(params) = args.params {
            table.params = params;
        }
        Ok(())
    })?;
    refresh(&name, &path);
    entry(&name)
}

fn refresh(name: &str, path: &std::path::Path) {
    store::reload(name, path);
}

fn workflow_install(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_delegated(name)?;
    let args: WorkflowInstall = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(install(&args)?)?)
}

fn workflow_update(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_delegated(name)?;
    let args: WorkflowUpdate = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(update(&args.name, &args.commit)?)?)
}

fn workflow_remove(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_delegated(name)?;
    let args: WorkflowRemove = serde_json::from_value(arguments)?;
    remove(&args.name)?;
    Ok(serde_json::to_value(Done {})?)
}

fn workflow_set(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_delegated(name)?;
    let args: WorkflowSet = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(set(args)?)?)
}

fn workflow_effective(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: WorkflowEffective = serde_json::from_value(arguments)?;
    ensure!(
        !args.project.chars().any(char::is_control) && args.project.len() <= 256,
        "Invalid project"
    );
    Ok(serde_json::to_value(resolve::effective(
        &args.project,
        &args.roles,
        &[],
    ))?)
}

/// Who `entry`, a listed agent, is to Vendetta: the Master; a manager, a
/// member, or both; else a plain agent.
pub(crate) fn roles(master_project: Option<&str>, entry: &Value) -> Vec<Role> {
    let project = entry["project"].as_str().unwrap_or_default();
    let cwd = entry["cwd"].as_str().unwrap_or_default();
    if vendetta_agents::agents::master_start::is_master(master_project, project, cwd) {
        return vec![Role::Master];
    }
    let teams = vendetta_agents::agents::teams::current();
    let keys: Vec<&str> = ["conversation_key", "process_key"]
        .iter()
        .filter_map(|field| entry[*field].as_str())
        .filter(|key| !key.is_empty())
        .collect();
    let mut roles = Vec::new();
    if keys.iter().any(|key| teams.is_manager(key)) {
        roles.push(Role::Manager);
    }
    if keys.iter().any(|key| !teams.managers_of(key).is_empty()) {
        roles.push(Role::Member);
    }
    if roles.is_empty() {
        roles.push(Role::Agent);
    }
    roles
}

fn agent_instructions(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: AgentInstructions = serde_json::from_value(arguments)?;
    let caller = control.launcher()?.and_then(|_| control.calling_agent());
    let entry = match &args.key {
        None => caller.context("Name an agent (`key`): the caller is not one")?,
        Some(key) => {
            let own = caller.is_some_and(|own| {
                own["conversation_key"] == key.as_str() || own["process_key"] == key.as_str()
            });
            if !own && !control.supervised_caller() {
                control.require_owner(name)?;
            }
            let listing = control.call("list_agents", json!({}))?;
            listing["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| {
                    entry["conversation_key"] == key.as_str()
                        || entry["process_key"] == key.as_str()
                })
                .cloned()
                .with_context(|| format!("No listed agent {key}"))?
        }
    };
    let key = entry["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .or_else(|| entry["process_key"].as_str())
        .unwrap_or_default()
        .to_owned();
    // In a sandbox, the host's workflows apply, as it composes them.
    if vendetta_base::settings::sandboxes::inside() {
        let role = vendetta_projects::workflows::assigned::of(
            entry["conversation_key"].as_str().unwrap_or_default(),
            entry["process_key"].as_str().unwrap_or_default(),
        );
        return Ok(serde_json::to_value(
            vendetta_projects::workflows::host::instructions(&key, role.as_deref()),
        )?);
    }
    let (roles, named, effective) = compose(control, &entry);
    let project = entry["project"].as_str().unwrap_or_default().to_owned();
    Ok(serde_json::to_value(Instructions {
        key,
        project,
        roles,
        role: named,
        sections: effective.sections,
        text: effective.text,
        digest: effective.digest,
    })?)
}

/// What the listed agent `entry` reads: its roles, its named role, if it
/// took one at its create, adding that role's base, and their text.
fn compose(
    control: &Control,
    entry: &Value,
) -> (
    Vec<Role>,
    Option<String>,
    vendetta_protocol::rpc::workflows::Effective,
) {
    let roles = roles(control.master_project(), entry);
    let project = entry["project"].as_str().unwrap_or_default();
    let named = vendetta_projects::workflows::assigned::of(
        entry["conversation_key"].as_str().unwrap_or_default(),
        entry["process_key"].as_str().unwrap_or_default(),
    )
    .filter(|_| roles != [Role::Master]);
    let roles = vendetta_projects::workflows::launch::with_base(project, roles, named.as_deref());
    let effective = resolve::effective(project, &roles, named.as_slice());
    (roles, named, effective)
}

/// Refuses an agent's create its workflows' limits forbid: a sub-manager
/// where they allow none, a member past the team's most.
pub(crate) fn check_create(
    control: &mut Control,
    settings: &vendetta_protocol::rpc::workflows::Settings,
    manager: bool,
) -> Result<()> {
    if manager
        && let Some(sub) = &settings.sub_managers
        && !sub.value
    {
        bail!(
            "workflow: {} starts no sub-managers here; create a member, or ask the owner",
            sub.from
        );
    }
    if let Some(max) = &settings.max_members
        && let Some(creator) = control.team_creator()?
    {
        let members = vendetta_agents::agents::teams::current()
            .members(&creator)
            .len();
        ensure!(
            members < max.value as usize,
            "workflow: {} keeps a team to {} members and yours has {members}; delete one you no \
             longer need first",
            max.from,
            max.value
        );
    }
    Ok(())
}

vendetta_instance::instance_local! {
    /// The digests of workflow text already sent at the head of a message, by
    /// process: a manager's brief after its first prompt repeats none of it.
    static SENT: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
}

/// The owner's workflows for the listed agent `id` (its listing id, process,
/// or conversation key), to go ahead of a message the worker sends it, where
/// its harness has no system channel for them. Once per process and text.
pub(crate) fn preamble(control: &mut Control, id: &str) -> Option<String> {
    let listing = control.call("list_agents", json!({})).ok()?;
    let entry = listing["agents"]
        .as_array()?
        .iter()
        .find(|entry| {
            entry["id"] == id || entry["process_key"] == id || entry["conversation_key"] == id
        })?
        .clone();
    let provider = entry["provider"]
        .as_str()
        .and_then(vendetta_base::harnesses::id_of)?;
    let system_instructions =
        vendetta_agents::agents::harness::capabilities(provider).system_instructions;
    preamble_for_entry(control, id, &entry, system_instructions)
}

fn preamble_for_entry(
    control: &Control,
    id: &str,
    entry: &Value,
    system_instructions: bool,
) -> Option<String> {
    if system_instructions && entry["headless"] != true {
        return None;
    }
    let (text, digest) = if vendetta_base::settings::sandboxes::inside() {
        let key = entry["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .or_else(|| entry["process_key"].as_str())?;
        let role = vendetta_projects::workflows::assigned::of(
            entry["conversation_key"].as_str().unwrap_or_default(),
            entry["process_key"].as_str().unwrap_or_default(),
        );
        let instructions = vendetta_projects::workflows::host::instructions(key, role.as_deref());
        (instructions.text, instructions.digest)
    } else {
        let (_, _, effective) = compose(control, &entry);
        (effective.text, effective.digest)
    };
    if text.is_empty() {
        return None;
    }
    let process = entry["process_key"].as_str().unwrap_or(id).to_owned();
    let conversation = entry["conversation_key"].as_str().unwrap_or_default();
    // Its launch carried them.
    if vendetta_projects::workflows::launch::has(&[&process, conversation], &digest) {
        return None;
    }
    let mut sent = SENT.lock().unwrap_or_else(|poison| poison.into_inner());
    if sent
        .iter()
        .any(|(key, sent)| *key == process && *sent == digest)
    {
        return None;
    }
    if sent.len() >= 512 {
        sent.remove(0);
    }
    sent.push((process, digest));
    Some(text)
}

/// `text` with the agent's workflows ahead of it, where they go that way.
pub(crate) fn with_preamble(control: &mut Control, id: &str, text: &str) -> String {
    match preamble(control, id) {
        Some(head) => format!("{head}\n\n---\n\n{text}"),
        None => text.to_owned(),
    }
}

/// What agents may call in the owner's place (`[owner] agents_may`).
fn owner_agents(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: vendetta_protocol::rpc::owner::OwnerAgents = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::control::delegated::current()?)?)
}

/// The owner confirms `[owner] agents_may`: never an agent, whatever it says.
fn owner_agents_confirm(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: vendetta_protocol::rpc::owner::OwnerAgentsConfirm =
        serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::control::delegated::confirm(
        &args.agents_may,
        args.launch.as_deref(),
    )?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_skips_carried_preamble_and_sends_once_after_role_change() {
        let dir = tempfile::tempdir().unwrap();
        let wf = dir.path().join("rules");
        std::fs::create_dir_all(&wf).unwrap();
        std::fs::write(
            wf.join("vendetta-workflow.toml"),
            "vendetta_workflow = 1\nname = \"rules\"\nversion = \"1.0.0\"\n\n[instructions]\nagent = \"agent.md\"\nmanager = \"manager.md\"\n",
        )
        .unwrap();
        std::fs::write(wf.join("agent.md"), "AGENT RULES\n").unwrap();
        std::fs::write(wf.join("manager.md"), "MANAGER RULES\n").unwrap();
        let instance = vendetta_instance::Instance::new("headless-preamble");
        instance.set_var("XDG_STATE_HOME", dir.path().join("state"));
        let _entered = instance.enter();
        let workflows: std::collections::BTreeMap<
            String,
            vendetta_base::settings::workflows::Configured,
        > = toml::from_str(&format!("[rules]\npath = {wf:?}\n")).unwrap();
        vendetta_projects::workflows::configure(&workflows);

        let control = Control::new(
            vendetta_agents::terminals::terminal::open(Some(dir.path().join("tmux.sock"))).unwrap(),
        );
        let entry = json!({
            "id": "h1",
            "process_key": "proc-h1",
            "conversation_key": "conv-h1",
            "project": "work",
            "headless": true,
        });

        // Non-headless with system_instructions gets no preamble.
        let mut regular = entry.clone();
        regular["headless"] = json!(false);
        assert!(preamble_for_entry(&control, "h1", &regular, true).is_none());

        // Headless launch carried the agent workflow digest -> no preamble.
        let (text, digest) =
            vendetta_projects::workflows::launch::text("work", &[Role::Agent], None).unwrap();
        assert!(text.contains("AGENT RULES"), "{text}");
        vendetta_projects::workflows::launch::carried("proc-h1", &digest);
        assert!(preamble_for_entry(&control, "h1", &entry, true).is_none());

        // Role changes to manager -> new preamble sent once, then not repeated.
        vendetta_agents::agents::teams::update(|teams| {
            teams.assign("conv-h1", &["conv-sub".to_owned()])
        })
        .unwrap();
        let next = preamble_for_entry(&control, "h1", &entry, true).unwrap();
        assert!(next.contains("MANAGER RULES"), "{next}");
        assert!(preamble_for_entry(&control, "h1", &entry, true).is_none());
    }
}
