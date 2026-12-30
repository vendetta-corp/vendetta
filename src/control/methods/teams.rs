//! Managers and their teams, mutes, and kept and ephemeral conversations.

use super::*;
use vendetta_protocol::prompt_lines::Own;
use vendetta_protocol::rpc::control::{TeamUpdate, Told};
use vendetta_protocol::rpc::deletions::{ListWaitingDeletions, TakeBackDeletion, WaitingDeletions};
use vendetta_protocol::rpc::teams::{
    AgentOrder, AssignAgents, Choices, DeleteAgent, EphemeralAgents, GetAgentOrder, GetPins,
    KeepAgents, MuteAgents, QuietSchedule, ReleaseAgents, SetAgentOrder, SetManagers, SetPin,
    SetTeamChoice, SetTeamUpdates, Team, TeamChoiceSet, TeamEntry, Teams, TeamsView,
};

pub(super) const METHODS: &[Method] = &[
    ("teams", teams),
    ("team", team),
    ("set_team_choice", set_team_choice),
    ("assign_agents", assign_agents),
    ("release_agents", release_agents),
    ("set_managers", set_managers),
    ("mute_agents", mute_agents),
    ("agent_order", agent_order),
    ("set_agent_order", set_agent_order),
    ("pins", pins),
    ("set_pin", set_pin),
    ("set_team_updates", set_team_updates),
    ("quiet_schedule", quiet_schedule),
    ("list_order", list_order),
    ("delete_agent", delete_agent),
    ("move_agent", super::moves::move_agent),
    ("chat_stands", super::moves::chat_stands),
    ("chat_takes", super::moves::chat_takes),
    ("take_waiting", super::moves::take_waiting),
    ("waiting_deletions", waiting_deletions),
    ("take_back_deletion", take_back_deletion),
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
    // A made host's words are not this worker's: a team update alone, quoted.
    if !control.is_linked_owner() {
        let host = told.host.context("team_update names the host it is from")?;
        let text = vendetta_agents::agents::relay::from_host(&host, &told.manager, &told.text);
        let refused = control.tell_team_update(&told.manager, &text, &[]);
        return answered(refused, true);
    }
    let own = Own::named(&told.name)
        .with_context(|| format!("Not a prompt of the worker's: {}", told.name))?;
    let refused = control.tell(
        &told.manager,
        &told.text,
        told.update,
        own,
        told.request.as_deref(),
        &[],
    );
    answered(refused, told.update)
}

/// What a manager's telling came to. One not running on a worker just started
/// may still come up, so the asker of an update keeps it and asks again.
fn answered(refused: Option<String>, update: bool) -> Result<Value> {
    ensure!(
        !update
            || refused.as_deref() != Some(super::handoff::MANAGER_NOT_RUNNING)
            || !crate::control::server::agents_may_start(),
        "{}: the manager is not running yet",
        vendetta_protocol::WORKER_STARTING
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
                team_updates: teams.alerts(manager),
            })
            .collect(),
        managers,
        team_updates: teams.team_updates,
    })?)
}

fn team(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Team = serde_json::from_value(arguments)?;
    let manager = match args.manager {
        Some(key) => key,
        None => control
            .launcher()?
            .context("Name a manager; the caller is not an agent")?,
    };
    Ok(serde_json::to_value(control.team(&manager)?)?)
}

/// What a manager's agents run with: the owner's for any manager,
/// an agent's for its own team only.
fn set_team_choice(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetTeamChoice = serde_json::from_value(arguments)?;
    let caller = control.launcher()?;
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
    let caller = control.launcher()?;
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
    let caller = control.launcher()?;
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

fn agent_order(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: GetAgentOrder = serde_json::from_value(arguments)?;
    let _ = control;
    let order = (*vendetta_agents::agents::order::current()).clone();
    Ok(serde_json::to_value(AgentOrder { order })?)
}

fn set_agent_order(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetAgentOrder = serde_json::from_value(arguments)?;
    control.set_agent_order(&args.agents)
}

fn pins(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: GetPins = serde_json::from_value(arguments)?;
    let _ = control;
    Ok(serde_json::to_value(super::pins_view(
        &vendetta_agents::agents::pins::current(),
    ))?)
}

fn set_pin(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetPin = serde_json::from_value(arguments)?;
    control.set_pin(&args)
}

fn quiet_schedule(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: QuietSchedule = serde_json::from_value(arguments)?;
    control.quiet_schedule(&args)
}

fn set_team_updates(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetTeamUpdates = serde_json::from_value(arguments)?;
    control.set_team_updates(&args)
}

fn list_order(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: vendetta_protocol::rpc::teams::GetListOrder = serde_json::from_value(arguments)?;
    let (agents, history) = control.one_moment(|control| -> Result<_> {
        Ok((
            control.list_reading(ListReading::Agents)?,
            control.list_reading(ListReading::History)?,
        ))
    })?;
    Ok(serde_json::to_value(list_order_of(&agents, &history))?)
}

/// What the list order reads.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ListReading {
    Agents,
    History,
}

/// Whose entries of a listing: this worker's own, or the other workers'
/// through the coordinator.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ListPart {
    Own,
    Fleet,
}

impl ListReading {
    fn method(self) -> (&'static str, Value, &'static str) {
        match self {
            Self::Agents => ("list_agents", json!({}), "agents"),
            Self::History => ("list_history", json!({"limit": 2000}), "entries"),
        }
    }
}

impl Control {
    /// One listing the list order reads, as `list_order` and its event both
    /// read it: on a coordinator with every worker's entries.
    pub(crate) fn list_reading(&mut self, reading: ListReading) -> Result<Vec<Value>> {
        let (method, args, field) = reading.method();
        let mut listing = self.listed_with_fleet(method, args)?;
        Ok(serde_json::from_value(listing[field].take()).unwrap_or_default())
    }

    /// One part of a listing [`Self::list_reading`] reads whole: the list
    /// order's event reads again only the part that changed.
    pub(crate) fn list_part(&mut self, reading: ListReading, part: ListPart) -> Result<Vec<Value>> {
        let (method, args, field) = reading.method();
        Ok(match part {
            ListPart::Own => {
                let mut listing = self.read(|control| control.call_inner(method, args))?;
                serde_json::from_value(listing[field].take()).unwrap_or_default()
            }
            ListPart::Fleet => crate::worker::fleet::others(
                self,
                method,
                &args,
                field,
                matches!(reading, ListReading::History),
            ),
        })
    }
}

/// The list order (docs/protocol.md, `list_order`) of `agents`, as
/// `list_agents` lists them, and the conversations of `history`, as
/// `list_history` does, that none of them holds, with the owner's saved
/// order and pins.
pub(crate) fn list_order_of(
    agents: &[Value],
    history: &[Value],
) -> vendetta_protocol::rpc::teams::ListOrder {
    use vendetta_list_order as order;
    use vendetta_protocol::rpc::teams::{ListOrder, ListOrderRow, ListOrderSection};
    let key = |entry: &Value| -> Option<String> {
        ["conversation_key", "process_key"]
            .iter()
            .filter_map(|field| entry[*field].as_str())
            .find(|key| !key.is_empty())
            .map(str::to_owned)
    };
    let live: HashSet<String> = agents.iter().filter_map(key).collect();
    let mut seen = HashSet::new();
    let entries: Vec<(String, &Value, bool)> = agents
        .iter()
        .map(|agent| (agent, false))
        .chain(history.iter().map(|entry| (entry, true)))
        .filter_map(|(entry, exited)| {
            let key = key(entry)?;
            (!(exited && live.contains(&key)) && seen.insert(key.clone()))
                .then_some((key, entry, exited))
        })
        .collect();
    let text = |entry: &Value, field: &str| entry[field].as_str().unwrap_or_default().to_owned();
    let projects: Vec<String> = entries
        .iter()
        .map(|(_, entry, _)| match text(entry, "project") {
            name if name.is_empty() => name,
            name => vendetta_app_wire::project_title(&name, entry["shared"]["by"].as_str()),
        })
        .collect();
    let managers: Vec<Vec<String>> = entries
        .iter()
        .map(|(_, entry, _)| serde_json::from_value(entry["managers"].clone()).unwrap_or_default())
        .collect();
    let chats: Vec<order::Chat> = entries
        .iter()
        .enumerate()
        .map(|(at, (key, entry, exited))| order::Chat {
            id: key,
            group: Some(projects[at].as_str()).filter(|project| !project.is_empty()),
            master: entry["master"] == true,
            managers: managers[at].iter().map(String::as_str).collect(),
            created_ms: entry["created_ms"].as_i64().unwrap_or_default(),
            declared: entry
                .get("declared")
                .is_some_and(|declared| !declared.is_null()),
            exited: *exited,
        })
        .collect();
    let mut names: Vec<&str> = projects
        .iter()
        .map(String::as_str)
        .filter(|project| !project.is_empty())
        .collect();
    names.sort_unstable();
    names.dedup();
    let groups: Vec<(&str, &str)> = names.iter().map(|name| (*name, *name)).collect();
    let saved = vendetta_agents::agents::order::current();
    let pins = vendetta_agents::agents::pins::current();
    fn strs(list: &[String]) -> Vec<&str> {
        list.iter().map(String::as_str).collect()
    }
    let built = order::list(
        &chats,
        &order::Inputs {
            groups: &groups,
            order: &strs(&saved),
            pinned: &strs(&pins.agents),
            projects: &strs(&pins.projects),
            empty: &[],
            // Sections are by project title: Chats's is its name.
            chats: vendetta_protocol::CHATS,
        },
    );
    let band = |band: order::Band| match band {
        order::Band::Pinned => vendetta_app_wire::ListBand::Pinned,
        order::Band::Declared => vendetta_app_wire::ListBand::Declared,
        order::Band::Live => vendetta_app_wire::ListBand::Live,
        order::Band::Exited => vendetta_app_wire::ListBand::Exited,
    };
    ListOrder {
        master: built.master.map(|master| chats[master].id.to_owned()),
        sections: built
            .sections
            .iter()
            .filter(|section| !section.rows.is_empty())
            .map(|section| ListOrderSection {
                project: if section.id == order::UNGROUPED {
                    String::new()
                } else {
                    section.id.clone()
                },
                rows: section
                    .rows
                    .iter()
                    .map(|row| ListOrderRow {
                        key: chats[row.chat].id.to_owned(),
                        depth: row.depth,
                        band: band(row.band),
                        managed_by: row.managed_by.map(|manager| chats[manager].id.to_owned()),
                        elsewhere: row.elsewhere,
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn delete_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: DeleteAgent = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(control.delete_agent(&args)?)?)
}

fn waiting_deletions(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ListWaitingDeletions = serde_json::from_value(arguments)?;
    let deletions = vendetta_agents::agents::waiting_deletions::current();
    Ok(serde_json::to_value(WaitingDeletions {
        deletions: (*deletions).clone(),
    })?)
}

fn take_back_deletion(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: TakeBackDeletion = serde_json::from_value(arguments)?;
    control.take_back_deletion(&args.agent)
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
