//! Managers and their teams, mutes, and kept and ephemeral conversations.

use super::*;
use vendetta_protocol::rpc::control::{TeamUpdate, Told};
use vendetta_protocol::rpc::teams::{
    AssignAgents, Choices, DeleteAgent, EphemeralAgents, KeepAgents, MuteAgents, ReleaseAgents,
    SetManagers, SetTeamChoice, Team, TeamChoiceSet, TeamEntry, Teams, TeamsView,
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
    ensure!(
        control.is_coordinator_link(),
        "team_update is the coordinator's link's"
    );
    let told: TeamUpdate = serde_json::from_value(arguments)?;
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
    Ok(serde_json::to_value(Told { refused })?)
}

fn teams(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: Teams = serde_json::from_value(arguments)?;
    // Listing first names each new conversation in its team, and forgets an
    // ended process: both only of a process key, so with none in a team the
    // listing, a full scan, would change nothing. A control that lists only
    // sandboxes has none of this host's to name.
    let unnamed = |teams: &vendetta_agents::agents::teams::Teams| {
        teams
            .managers
            .iter()
            .flat_map(|(manager, team)| std::iter::once(manager).chain(&team.members))
            .any(|key| vendetta_protocol::process_identity(key).is_some())
    };
    if !control.is_sandboxes_only() && unnamed(&vendetta_agents::agents::teams::current()) {
        control.call("list_agents", json!({}))?;
    }
    let teams = vendetta_agents::agents::teams::current();
    let mut managers = std::collections::BTreeMap::new();
    for team in teams.managers.values() {
        for member in &team.members {
            if !managers.contains_key(member) {
                managers.insert(
                    member.clone(),
                    teams
                        .managers_of(member)
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                );
            }
        }
    }
    Ok(serde_json::to_value(TeamsView {
        teams: teams
            .managers
            .iter()
            .map(|(manager, team)| TeamEntry {
                manager: manager.clone(),
                members: team.members.clone(),
                choices: choices(&team.choices),
            })
            .collect(),
        managers,
    })?)
}

fn team(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Team = serde_json::from_value(arguments)?;
    let manager = match args.manager {
        Some(key) => key,
        None => control
            .launcher()
            .context("Name a manager; the caller is not an agent")?,
    };
    Ok(serde_json::to_value(control.team(&manager)?)?)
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
    let provider = vendetta_agents::agents::harnesses::launchable(args.provider.as_deref())?;
    let choice = vendetta_agents::agents::harnesses::Choice {
        model: args.model,
        effort: args.effort,
    };
    vendetta_agents::agents::harnesses::arguments(&provider, &choice)?;
    let choices = vendetta_agents::agents::teams::update(|teams| {
        teams.set_choice(&manager, provider.as_str(), choice.clone())?;
        Ok(teams.managers[&manager].choices.clone())
    })?;
    Ok(serde_json::to_value(TeamChoiceSet {
        choices: self::choices(&choices),
        manager,
    })?)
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
    Ok(serde_json::to_value(control.delete_agent(&args.agent)?)?)
}

fn keep_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: KeepAgents = serde_json::from_value(arguments)?;
    control.keep(&args.agents, args.kept)
}

fn ephemeral_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: EphemeralAgents = serde_json::from_value(arguments)?;
    control.ephemeral(&args.agents, args.ephemeral)
}

/// A team's choices as the wire carries them.
pub(super) fn choices(
    choices: &std::collections::BTreeMap<String, vendetta_agents::agents::harnesses::Choice>,
) -> Choices {
    choices
        .iter()
        .map(|(provider, choice)| {
            (
                provider.clone(),
                vendetta_app_wire::LaunchChoice {
                    model: choice.model.clone(),
                    effort: choice.effort.clone(),
                },
            )
        })
        .collect()
}
