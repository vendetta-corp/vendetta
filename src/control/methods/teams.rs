//! Managers and their teams, mutes, and kept and ephemeral conversations.

use super::*;
use vendetta_protocol::rpc::teams::{
    AssignAgents, DeleteAgent, EphemeralAgents, KeepAgents, MuteAgents, ReleaseAgents, SetManagers,
    SetTeamChoice, Team,
};

pub(super) const METHODS: &[Method] = &[
    ("teams", teams),
    ("team", team),
    ("set_team_choice", set_team_choice),
    ("assign_agents", assign_agents),
    ("release_agents", release_agents),
    ("set_managers", set_managers),
    ("mute_agents", mute_agents),
    ("delete_agent", delete_agent),
    ("keep_agents", keep_agents),
    ("ephemeral_agents", ephemeral_agents),
    ("team_update", team_update),
];

/// What another worker tells a manager of this one's, as a team update or a
/// manager's notice: only through the coordinator's link, its relay's or its
/// assigning call's. This worker's own sending: quiet as its relay's is.
/// `{refused?}`.
fn team_update(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Update {
        manager: String,
        text: String,
        update: bool,
        name: String,
        #[serde(default)]
        request: Option<String>,
    }
    ensure!(
        control.is_coordinator_link(),
        "team_update is the coordinator's link's"
    );
    let told: Update = serde_json::from_value(arguments)?;
    ensure!(
        vendetta_protocol::text_ok(&told.text, 64 * 1024),
        "A team update is 1 to 64 KiB of text"
    );
    let refused = control.tell(
        &told.manager,
        &told.text,
        told.update,
        &told.name,
        told.request.as_deref(),
    );
    Ok(json!({"refused": refused}))
}

fn teams(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    empty(&arguments)?;
    // Listing first names each new conversation in its team, and forgets an
    // ended process: both only of a process key, so with none in a team the
    // listing, a full scan, would change nothing. A control that lists only
    // machines has none of this host's to name.
    let unnamed = |teams: &crate::agents::teams::Teams| {
        teams
            .managers
            .iter()
            .flat_map(|(manager, team)| std::iter::once(manager).chain(&team.members))
            .any(|key| vendetta_protocol::process_identity(key).is_some())
    };
    if !control.is_machines_only() && unnamed(&crate::agents::teams::current()) {
        control.call("list_agents", json!({}))?;
    }
    let teams = crate::agents::teams::current();
    let mut managers = serde_json::Map::new();
    for team in teams.managers.values() {
        for member in &team.members {
            if !managers.contains_key(member) {
                managers.insert(member.clone(), json!(teams.managers_of(member)));
            }
        }
    }
    Ok(json!({
        "teams": teams.managers.iter().map(|(manager, team)| {
            json!({"manager": manager, "members": team.members, "choices": team.choices})
        }).collect::<Vec<_>>(),
        "managers": managers,
    }))
}

fn team(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Team = serde_json::from_value(arguments)?;
    let manager = match args.manager {
        Some(key) => key,
        None => control
            .launcher()
            .context("Name a manager; the caller is not an agent")?,
    };
    control.team(&manager)
}

/// What a manager's agents run with: the owner's for any manager,
/// an agent's for its own team only.
fn set_team_choice(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetTeamChoice = serde_json::from_value(arguments)?;
    let caller = control.launcher();
    let manager = match (args.manager, caller) {
        (Some(manager), Some(caller)) => {
            ensure!(
                manager == caller,
                "An agent sets only its own team's model and effort"
            );
            manager
        }
        (Some(manager), None) => manager,
        (None, caller) => caller.context("Name a manager; the caller is not an agent")?,
    };
    let provider = crate::agents::harnesses::launchable(args.provider.as_deref())?;
    let choice = crate::agents::harnesses::Choice {
        model: args.model,
        effort: args.effort,
    };
    crate::agents::harnesses::arguments(&provider, &choice)?;
    let choices = crate::agents::teams::update(|teams| {
        teams.set_choice(&manager, provider.as_str(), choice.clone())?;
        Ok(teams.managers[&manager].choices.clone())
    })?;
    Ok(json!({"manager": manager, "choices": choices}))
}

fn assign_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: AssignAgents = serde_json::from_value(arguments)?;
    let caller = control.launcher();
    let manager = match args.manager {
        Some(key) => key,
        None => caller
            .clone()
            .context("Name a manager; the caller is not an agent")?,
    };
    control.assign(&manager, &args.members, caller.as_deref())
}

fn release_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReleaseAgents = serde_json::from_value(arguments)?;
    let caller = control.launcher();
    control.release(&args.agents, args.manager.as_deref(), caller.as_deref())
}

fn set_managers(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetManagers = serde_json::from_value(arguments)?;
    control.set_managers(&args.agent, &args.managers)
}

fn mute_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: MuteAgents = serde_json::from_value(arguments)?;
    control.mute(&args.agents, args.muted)
}

fn delete_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: DeleteAgent = serde_json::from_value(arguments)?;
    control.delete_agent(&args.agent)
}

fn keep_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: KeepAgents = serde_json::from_value(arguments)?;
    control.keep(&args.agents, args.kept)
}

fn ephemeral_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: EphemeralAgents = serde_json::from_value(arguments)?;
    control.ephemeral(&args.agents, args.ephemeral)
}
