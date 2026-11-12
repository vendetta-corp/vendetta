//! Managers and their teams, mutes, and kept conversations.

use super::*;

pub(super) const METHODS: &[Method] = &[
    ("teams", teams),
    ("team", team),
    ("set_team_choice", set_team_choice),
    ("assign_agents", assign_agents),
    ("release_agents", release_agents),
    ("mute_agents", mute_agents),
    ("delete_member", delete_member),
    ("keep_agents", keep_agents),
];

fn teams(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    empty(&arguments)?;
    // Listing first names each new conversation in its team.
    control.call("list_agents", json!({}))?;
    let teams = crate::teams::current();
    Ok(
        json!({"teams": teams.managers.iter().map(|(manager, team)| {
            json!({"manager": manager, "members": team.members, "choices": team.choices})
        }).collect::<Vec<_>>()}),
    )
}

fn team(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: TeamOf = serde_json::from_value(arguments)?;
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
    let provider = crate::harnesses::launchable(args.provider.as_deref())?;
    let choice = crate::harnesses::Choice {
        model: args.model,
        effort: args.effort,
    };
    crate::harnesses::arguments(provider, &choice)?;
    let choices = crate::teams::update(|teams| {
        teams.set_choice(&manager, provider.as_str(), choice)?;
        Ok(teams.managers[&manager].choices.clone())
    })?;
    Ok(json!({"manager": manager, "choices": choices}))
}

fn assign_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Assign = serde_json::from_value(arguments)?;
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
    let args: Release = serde_json::from_value(arguments)?;
    let caller = control.launcher();
    control.release(&args.agents, caller.as_deref())
}

fn mute_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Mute = serde_json::from_value(arguments)?;
    control.mute(&args.agents, args.muted)
}

fn delete_member(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: DeleteMember = serde_json::from_value(arguments)?;
    control.delete_member(&args.agent)
}

fn keep_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Keep = serde_json::from_value(arguments)?;
    control.keep(&args.agents, args.kept)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetTeamChoice {
    /// The manager's conversation; the calling agent when omitted.
    manager: Option<String>,
    /// The configured default when omitted.
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamOf {
    /// The manager's conversation; the calling agent when omitted.
    manager: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assign {
    /// The manager's conversation; the calling agent when omitted.
    manager: Option<String>,
    members: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    agents: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteMember {
    /// The member's conversation_key or process_key.
    agent: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mute {
    agents: Vec<String>,
    muted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keep {
    agents: Vec<String>,
    kept: bool,
}
