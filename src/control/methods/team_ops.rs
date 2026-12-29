//! Team membership, muting, pins, agent ordering, and manager update helpers on `Control`.

use super::{Context, Control, HashMap, HashSet, Result, bail, ensure, history, teams};
use serde_json::{Value, json};
use vendetta_protocol::worker_identity;

/// The most agents one team call names.
pub(super) const MAX_TEAM_CALL: usize = 64;

/// Every live agent and history entry in `list_agents` and `list_history` results.
pub(super) fn listings<'a>(live: &'a Value, history: &'a Value) -> Vec<&'a Value> {
    live["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(history["entries"].as_array().into_iter().flatten())
        .collect()
}

/// The entry of conversation `key`, else of the one that had `key` as its
/// process key before its provider named it.
fn entry_of<'a>(key: &str, listed: &[&'a Value]) -> Option<&'a Value> {
    let early = |value: &&&Value| {
        let mut keys = value["early_keys"].as_array().into_iter().flatten();
        keys.any(|early| early == key)
    };
    let named = listed.iter().find(|value| value["conversation_key"] == key);
    named.or_else(|| listed.iter().find(early)).copied()
}

/// The conversations `keys` name now; refuses one neither the live agents nor
/// the history has. One they have whose state reads `unknown` (its process
/// restarted, its status not yet heard) is known by its conversation all the same.
pub(super) fn conversations(keys: &[String], live: &Value, history: &Value) -> Result<Vec<String>> {
    let listed = listings(live, history);
    keys.iter()
        .map(|key| {
            entry_of(key, &listed)
                .and_then(|entry| entry["conversation_key"].as_str())
                .map(str::to_owned)
                .with_context(|| format!("Unknown agent conversation {key}"))
        })
        .collect()
}

/// Each conversation as a manager's brief lists it, from `list_agents` and
/// `list_history` results; `unknown` when neither has it.
pub(super) fn known(
    keys: &[String],
    live: &Value,
    history: &Value,
) -> Vec<vendetta_agents::agents::teams::Listed> {
    let known = listings(live, history);
    keys.iter()
        .map(|key| {
            let found = entry_of(key, &known);
            let text = |name: &str| {
                found
                    .and_then(|found| found[name].as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            vendetta_agents::agents::teams::Listed {
                key: key.clone(),
                title: text("title"),
                project: text("project"),
                provider: text("provider"),
                state: match found {
                    None => "unknown".into(),
                    Some(found) if found["exited"] == true => "exited".into(),
                    Some(_) => text("state"),
                },
                muted: found.is_some_and(|found| found["muted"] == true),
            }
        })
        .collect()
}

/// The owner's pins as `pins` and `set_pin` answer them.
pub(super) fn pins_view(
    pins: &vendetta_agents::agents::pins::Pins,
) -> vendetta_protocol::rpc::teams::Pins {
    vendetta_protocol::rpc::teams::Pins {
        agents: pins.agents.clone(),
        projects: pins.projects.clone(),
    }
}

/// The conversation an agent key to pin names: a live agent's, else a
/// recorded conversation's; none when neither listing has it.
pub(super) fn pinned_conversation(
    key: &str,
    live: Option<&Value>,
    history: Option<&Value>,
) -> Result<Option<String>> {
    live.and_then(|live| conversation_of(key, &live["agents"]))
        .or_else(|| history.and_then(|history| conversation_of(key, &history["entries"])))
        .transpose()
}

/// The conversation key of the one entry whose conversation or process key
/// is `key`: `None` when none is, an error when several conversations are.
pub(super) fn conversation_of(key: &str, entries: &Value) -> Option<Result<String>> {
    let mut found: Vec<&str> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["conversation_key"] == key || entry["process_key"] == key)
        .filter_map(|entry| entry["conversation_key"].as_str())
        .filter(|conversation| !conversation.is_empty())
        .collect();
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [] => None,
        [one] => Some(Ok((*one).to_owned())),
        _ => Some(Err(anyhow::anyhow!(
            "{key} names {} conversations; name one by its conversation_key",
            found.len()
        ))),
    }
}

/// An agent's or a history entry's place in a team, by its conversation,
/// and whether it is muted or kept.
pub(super) fn place(
    teams: &vendetta_agents::agents::teams::Teams,
    mutes: &vendetta_agents::agents::mutes::Mutes,
    kept: &vendetta_agents::agents::kept::Kept,
    value: &mut Value,
) {
    let keys = vendetta_agents::agents::joining::keys(
        value["conversation_key"].as_str().unwrap_or_default(),
        value["process_key"].as_str().unwrap_or_default(),
    );
    let manages = keys.iter().find(|key| teams.is_manager(key));
    value["manager"] = json!(manages.is_some());
    value["managers"] = json!(teams.managers_of_any(&keys));
    if let Some(key) = manages {
        value["team_updates"] = json!(teams.alerts(key));
    }
    value["muted"] = json!(keys.iter().any(|key| mutes.contains(key)));
    value["kept"] = json!(keys.iter().any(|key| kept.contains(key)));
}

/// The key of each.
pub(super) fn keys_of(listed: &[vendetta_agents::agents::teams::Listed]) -> Vec<String> {
    listed.iter().map(|agent| agent.key.clone()).collect()
}

/// Why several were not told, as one line.
fn joined_reasons(errors: &[String]) -> Value {
    let errors: Vec<&str> = errors
        .iter()
        .map(|error| super::handoff::unended(error))
        .collect();
    json!(errors.join("; "))
}

impl Control {
    /// The project that holds the Master on this tmux server, if one does.
    pub(crate) fn master_project(&self) -> Option<&'static str> {
        vendetta_agents::agents::master_start::project(self.terminals.socket())
            .ok()
            .flatten()
    }

    /// Whether a conversation key names the Master or one of its past
    /// conversations.
    pub(super) fn master_conversation(&mut self, key: &str) -> Result<bool> {
        let Some(project) = self.master_project() else {
            return Ok(false);
        };
        let (_, panes) = self.snapshot()?;
        let master = Some(project);
        let live = panes
            .iter()
            .filter(|pane| pane.project() == project)
            .flat_map(|pane| &pane.agents)
            .any(|agent| {
                vendetta_protocol_rt::is_master_directory(&agent.cwd)
                    && vendetta_agents::agents::names::key(
                        &agent.provider,
                        agent.pid,
                        &agent.session_id,
                    ) == key
            });
        let of_master = |entry: &history::Entry| {
            vendetta_agents::agents::master_start::is_master(master, &entry.project, &entry.cwd)
        };
        Ok(live
            || history::refresh(&panes, &self.unplaced, 2000)
                .iter()
                .any(|entry| {
                    of_master(entry)
                        && vendetta_agents::agents::lifecycle::conversation(entry) == key
                })
            || history::recorded(key).iter().any(of_master))
    }

    /// Each conversation as a manager's brief lists it, from the live agents
    /// and the history, by its key now; refuses one Vendetta does not know.
    pub(super) fn listed(
        &mut self,
        keys: &[String],
    ) -> Result<Vec<vendetta_agents::agents::teams::Listed>> {
        // The live agents and the history of one moment: one scan for both.
        let (live, history) = self.one_moment(|control| -> Result<_> {
            Ok((
                control.listed_with_fleet("list_agents", json!({}))?,
                control.listed_with_fleet("list_history", json!({"limit": 2000}))?,
            ))
        })?;
        let keys = conversations(keys, &live, &history)?;
        Ok(known(&keys, &live, &history))
    }

    /// [`Self::check_team_call`] then [`Self::listed`], on one scan. The
    /// caller goes on with the keys it gives.
    pub(super) fn checked_listed(
        &mut self,
        keys: &[String],
    ) -> Result<Vec<vendetta_agents::agents::teams::Listed>> {
        self.one_moment(|control| {
            control.check_team_call(keys)?;
            let listed = control.listed(keys)?;
            let now = keys_of(&listed);
            if now != keys {
                control.check_team_call(&now)?;
            }
            Ok(listed)
        })
    }

    /// Each conversation as a manager's brief lists it; `unknown` when
    /// neither the live agents nor the history has it, or they cannot be read.
    pub(super) fn known(&mut self, keys: &[String]) -> Vec<vendetta_agents::agents::teams::Listed> {
        let (live, history) = self.one_moment(|control| {
            (
                control
                    .listed_with_fleet("list_agents", json!({}))
                    .unwrap_or_default(),
                control
                    .listed_with_fleet("list_history", json!({"limit": 2000}))
                    .unwrap_or_default(),
            )
        });
        known(keys, &live, &history)
    }

    /// The managers whose teams `key` is in, as a brief names them, and
    /// whether `key` is muted: then its replies reach them, not the owner.
    pub(super) fn above(
        &mut self,
        key: &str,
    ) -> Option<(Vec<vendetta_agents::agents::teams::Listed>, bool)> {
        let managers: Vec<String> = vendetta_agents::agents::teams::current()
            .managers_of(key)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if managers.is_empty() {
            return None;
        }
        let muted = vendetta_agents::agents::mutes::current().contains(key);
        Some((self.known(&managers), muted))
    }

    /// Refuses a team call that names too many agents, the same one twice,
    /// or the Master.
    pub(super) fn check_team_call(&mut self, keys: &[String]) -> Result<()> {
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let mut seen = HashSet::new();
        // Every key against one scan, not one each.
        self.one_moment(|control| {
            for key in keys {
                ensure!(seen.insert(key), "An agent is named twice");
                ensure!(
                    !control.master_conversation(key)?,
                    "The Master leads every agent already; it neither manages a team nor joins one"
                );
            }
            Ok(())
        })
    }

    /// A manager's team as `vendetta agent team` shows it.
    pub(super) fn team(
        &mut self,
        manager: &str,
    ) -> Result<vendetta_protocol::rpc::teams::TeamView> {
        let mut teams = vendetta_agents::agents::teams::current();
        // A process key its team moved on from, once the provider named the
        // conversation, still names the same manager. This connection may
        // have listed the agent only before it was named: a listing now
        // names it, and renames a team still under its process key.
        let mut current = None;
        if !teams.is_manager(manager) && vendetta_protocol::process_identity(manager).is_some() {
            current = self.conversation_of_process(manager, |key| teams.is_manager(key));
            if current.is_none() && !self.is_sandboxes_only() {
                self.call("list_agents", json!({}))?;
                teams = vendetta_agents::agents::teams::current();
                current = (!teams.is_manager(manager))
                    .then(|| self.conversation_of_process(manager, |key| teams.is_manager(key)))
                    .flatten();
            }
        }
        let manager = current.as_deref().unwrap_or(manager);
        ensure!(teams.is_manager(manager), "That agent manages no team");
        let members = teams.members(manager).to_vec();
        // Members on other workers are in the fleet's listings.
        let live = self.listed_with_fleet("list_agents", json!({}))?;
        let history = self.listed_with_fleet("list_history", json!({"limit": 2000}))?;
        let find = |key: &str| {
            live["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["conversation_key"] == key)
                .or_else(|| {
                    history["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|entry| entry["conversation_key"] == key)
                })
                .cloned()
                .unwrap_or_else(|| {
                    json!({"conversation_key": key, "state": "unknown",
                        "manager": teams.is_manager(key),
                        "managers": teams.managers_of(key),
                        "muted": vendetta_agents::agents::mutes::current().contains(key),
                        "kept": vendetta_agents::agents::kept::current().contains(key),
                        "ephemeral": vendetta_agents::agents::kept::EPHEMERAL.current().contains(key)})
                })
        };
        Ok(vendetta_protocol::rpc::teams::TeamView {
            manager: find(manager),
            members: members.iter().map(|key| find(key)).collect(),
            choices: teams::choices(&teams.managers[manager].choices),
        })
    }

    /// Adds `manager` to each of `members`' managers, making it a manager if
    /// it is not one, and tells it unless it asked itself.
    pub(super) fn assign(
        &mut self,
        manager: &str,
        members: &[String],
        caller: Option<&str>,
    ) -> Result<Value> {
        ensure!(!members.is_empty(), "Name at least one agent to manage");
        ensure!(
            !members.iter().any(|member| member == manager),
            "An agent cannot manage itself"
        );
        let mut everyone = vec![manager.to_owned()];
        everyone.extend(members.iter().cloned());
        let listed = self.checked_listed(&everyone)?;
        let everyone = keys_of(&listed);
        let (manager, members) = (everyone[0].as_str(), &everyone[1..]);
        let change =
            vendetta_agents::agents::teams::update(|teams| teams.assign(manager, members))?;
        self.joined(manager, listed, &change, caller)
    }

    /// Tells of `change`, `manager`'s team gaining members: each briefed
    /// member that joined, and the manager, unless it asked itself.
    /// `listed` is the manager then the members, as `listed` lists them.
    pub(super) fn joined(
        &mut self,
        manager: &str,
        mut listed: Vec<vendetta_agents::agents::teams::Listed>,
        change: &vendetta_agents::agents::teams::Change,
        caller: Option<&str>,
    ) -> Result<Value> {
        let lead = listed.remove(0);
        let joined: Vec<vendetta_agents::agents::teams::Listed> = listed
            .into_iter()
            .filter(|member| change.joined.contains(&member.key))
            .collect();
        let mut result = json!({
            "manager": manager,
            "members": joined.iter().map(|member| &member.key).collect::<Vec<_>>(),
            "notified": false,
        });
        // A briefed manager that joined is told who leads it now.
        let keys: Vec<String> = joined.iter().map(|member| member.key.clone()).collect();
        let teams = vendetta_agents::agents::teams::current();
        self.tell_members(&mut result, &keys, caller, |key, muted| {
            vendetta_agents::agents::teams::joined(&lead, muted, teams.managers_of(key).len() > 1)
        });
        if caller == Some(manager) || joined.is_empty() {
            return Ok(result);
        }
        // A manager that never took its brief gets it now, with its whole team; a brief that still
        // waits is written anew, and one on its way is followed by the change.
        let saved = !change.briefed && super::conversation::inbox::brief_saved(manager);
        let whole = |control: &mut Self, request: Option<&str>| {
            let team = vendetta_agents::agents::teams::current()
                .members(manager)
                .to_vec();
            let project = control.known(&[manager.to_owned()]).remove(0).project;
            let above = control.above(manager);
            vendetta_agents::agents::teams::brief(
                &project,
                &control.known(&team),
                request,
                above
                    .as_ref()
                    .map(|(listed, muted)| (listed.as_slice(), *muted)),
            )
        };
        if saved && super::conversation::inbox::brief_again(manager, |request| whole(self, request))
        {
            result["notified"] = json!(true);
            return Ok(result);
        }
        let briefed = change.briefed || saved;
        let text = if briefed {
            vendetta_agents::agents::teams::notice(&joined, &[])?
        } else {
            whole(self, None)
        };
        let told = if briefed {
            self.tell_manager(manager, &text)
        } else {
            self.brief(manager, &text, None, &[])
        };
        match told {
            None => {
                result["notified"] = json!(true);
                if !briefed {
                    let _ = vendetta_agents::agents::teams::update(|teams| {
                        teams.mark_briefed(manager);
                        Ok(())
                    });
                }
            }
            Some(reason) => result["notice_error"] = json!(reason),
        }
        Ok(result)
    }

    /// Tells each of `keys` that manages a team and has its brief, or gets it, but the
    /// caller, of its own team change: `text` given its key and whether it
    /// is muted. Once each, through `send_message`'s guards; a refusal is
    /// reported in `result`, never retried, and never undoes the change.
    pub(super) fn tell_members(
        &mut self,
        result: &mut Value,
        keys: &[String],
        caller: Option<&str>,
        text: impl Fn(&str, bool) -> String,
    ) {
        let teams = vendetta_agents::agents::teams::current();
        let mutes = vendetta_agents::agents::mutes::current();
        let mut told = Vec::new();
        let mut errors = Vec::new();
        for key in keys {
            if !has_brief(&teams, key) || caller == Some(key.as_str()) {
                continue;
            }
            match self.tell_manager(key, &text(key, mutes.contains(key))) {
                None => told.push(key.clone()),
                Some(reason) => errors.push(format!("{key}: {reason}")),
            }
        }
        result["members_notified"] = json!(told);
        if !errors.is_empty() {
            result["member_notice_error"] = joined_reasons(&errors);
        }
    }

    /// Takes agents out of `manager`'s team: an agent's own, unless the
    /// owner names one. The owner naming none takes them out of every team
    /// and dismisses managers among them in none. Tells each manager that
    /// did not ask itself.
    pub(super) fn release(
        &mut self,
        keys: &[String],
        manager: Option<&str>,
        caller: Option<&str>,
    ) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let owner = caller.is_none();
        if owner {
            self.require_owner_or_worker("release_agents")?;
        }
        let manager = match (manager, caller) {
            (Some(manager), Some(caller)) if !owner => {
                ensure!(
                    manager == caller,
                    "An agent releases agents only from its own team"
                );
                Some(manager)
            }
            (None, Some(caller)) if !owner => Some(caller),
            (manager, _) => manager,
        };
        let own_alone = self.own_alone();
        let change = vendetta_agents::agents::teams::update(|teams| {
            if !owner && let Some(manager) = manager {
                for key in keys {
                    ensure!(
                        teams.manages(manager, key),
                        "An agent releases only members of its own team"
                    );
                }
            }
            if manager.is_none() && own_alone {
                return Ok(teams.release_from(keys, |manager| worker_identity(manager).is_none()));
            }
            Ok(teams.release(keys, manager))
        })?;
        let mut released: Vec<&String> = Vec::new();
        for (key, _) in &change.left {
            if !released.contains(&key) {
                released.push(key);
            }
        }
        let mut result = json!({
            "released": released,
            "dismissed": change.dismissed,
            "notified": false,
        });
        self.left(&mut result, &change, caller)?;
        Ok(result)
    }

    /// Tells of `change`, members leaving teams: each briefed member that
    /// left, and each manager that did not ask itself, into `result`.
    pub(super) fn left(
        &mut self,
        result: &mut Value,
        change: &vendetta_agents::agents::teams::Change,
        caller: Option<&str>,
    ) -> Result<()> {
        // A briefed manager that left a team is told where it reports now.
        let teams = vendetta_agents::agents::teams::current();
        let mut formers: HashMap<String, vendetta_agents::agents::teams::Listed> = HashMap::new();
        for (key, former) in &change.left {
            if !has_brief(&teams, key) {
                continue;
            }
            if !formers.contains_key(former) {
                let listed = self.known(std::slice::from_ref(former)).remove(0);
                formers.insert(former.clone(), listed);
            }
            let former = formers[former].clone();
            let others = !teams.managers_of(key).is_empty();
            let mut told = json!({});
            self.tell_members(&mut told, std::slice::from_ref(key), caller, |_, muted| {
                vendetta_agents::agents::teams::left(&former, muted, others)
            });
            for field in ["members_notified", "member_notice_error"] {
                match (&mut result[field], told[field].take()) {
                    (_, Value::Null) => {}
                    (Value::Array(all), Value::Array(more)) => all.extend(more),
                    (Value::String(all), Value::String(more)) => {
                        all.push_str("; ");
                        all.push_str(&more);
                    }
                    (slot, value) => *slot = value,
                }
            }
        }
        if result["members_notified"].is_null() {
            result["members_notified"] = json!([]);
        }
        let mut managers: Vec<&str> = Vec::new();
        for (_, manager) in &change.left {
            if !change.dismissed.contains(manager)
                && caller != Some(manager.as_str())
                && !managers.contains(&manager.as_str())
            {
                managers.push(manager);
            }
        }
        let mut errors = Vec::new();
        let mut told = false;
        for manager in managers {
            let left: Vec<String> = change
                .left
                .iter()
                .filter(|(_, of)| of == manager)
                .map(|(key, _)| key.clone())
                .collect();
            let left = self.known(&left);
            match self.tell_manager(
                manager,
                &vendetta_agents::agents::teams::notice(&[], &left)?,
            ) {
                None => told = true,
                Some(reason) => errors.push(reason),
            }
        }
        result["notified"] = json!(told && errors.is_empty());
        if !errors.is_empty() {
            result["notice_error"] = joined_reasons(&errors);
        }
        Ok(())
    }

    /// The owner sets `agent`'s managers to exactly `managers`: those added
    /// join in this order, those gone leave, and each is told as
    /// `assign_agents` and `release_agents` tell them. All or nothing. This
    /// worker's own app shows none on another worker: those stay.
    pub(super) fn set_managers(&mut self, agent: &str, managers: &[String]) -> Result<Value> {
        ensure!(
            self.launcher()?.is_none(),
            "Only the owner sets an agent's managers; a manager adopts or releases"
        );
        self.require_owner_or_worker("set_managers")?;
        ensure!(
            !managers.iter().any(|manager| manager == agent),
            "An agent cannot manage itself"
        );
        let mut everyone = vec![agent.to_owned()];
        everyone.extend(managers.iter().cloned());
        let mut listed = self.checked_listed(&everyone)?;
        let member = listed.remove(0);
        let agent = vec![member.key.clone()];
        let managers = keys_of(&listed);
        let own_alone = self.own_alone();
        let (added, removed, changes) = vendetta_agents::agents::teams::update(|teams| {
            let had: Vec<String> = teams
                .managers_of(&agent[0])
                .into_iter()
                .map(str::to_owned)
                .collect();
            let removed: Vec<String> = had
                .iter()
                .filter(|manager| !managers.contains(manager))
                .filter(|manager| !own_alone || worker_identity(manager).is_none())
                .cloned()
                .collect();
            let added: Vec<String> = managers
                .iter()
                .filter(|manager| !had.contains(manager))
                .cloned()
                .collect();
            let mut left = vendetta_agents::agents::teams::Change::default();
            for manager in &removed {
                left.left.extend(teams.release(&agent, Some(manager)).left);
            }
            let mut changes = Vec::new();
            for manager in &added {
                changes.push((manager.clone(), teams.assign(manager, &agent)?));
            }
            Ok((added, removed, (left, changes)))
        })?;
        let (left, joined) = changes;
        let mut result = json!({
            "agent": agent[0],
            "managers": vendetta_agents::agents::teams::current().managers_of(&agent[0]),
            "added": added,
            "removed": removed,
            "notified": true,
            "members_notified": [],
        });
        let mut errors = Vec::new();
        let mut collect = |result: &mut Value, told: &Value| {
            if told["notified"] == false && !told["notice_error"].is_null() {
                result["notified"] = json!(false);
                errors.push(told["notice_error"].as_str().unwrap_or_default().to_owned());
            }
            if let (Some(all), Some(more)) = (
                result["members_notified"].as_array_mut(),
                told["members_notified"].as_array(),
            ) {
                all.extend(more.iter().cloned());
            }
        };
        if !left.left.is_empty() {
            let mut told = json!({});
            self.left(&mut told, &left, None)?;
            collect(&mut result, &told);
        }
        for (manager, change) in &joined {
            let lead = listed
                .iter()
                .find(|listed| &listed.key == manager)
                .cloned()
                .context("A manager went missing")?;
            let told = self.joined(manager, vec![lead, member.clone()], change, None)?;
            collect(&mut result, &told);
        }
        if !errors.is_empty() {
            result["notice_error"] = joined_reasons(&errors);
        }
        Ok(result)
    }

    /// Mutes or unmutes agents named by conversation or process key. The
    /// owner and plugins, may name any
    /// agent; an agent only members of its own team. Refuses, changing
    /// nothing, a key no live agent or recorded conversation has.
    pub(super) fn mute(&mut self, keys: &[String], muted: bool) -> Result<Value> {
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(
            keys.len() <= MAX_TEAM_CALL,
            "At most {MAX_TEAM_CALL} agents at once"
        );
        let live = self.listed_with_fleet("list_agents", json!({}))?;
        let history = self.listed_with_fleet("list_history", json!({"limit": 2000}))?;
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut conversations: Vec<String> = Vec::new();
        let mut unmute_extra: Vec<String> = Vec::new();
        for key in keys {
            let conversation = conversation_of(key, &live["agents"])
                .or_else(|| conversation_of(key, &history["entries"]))
                .transpose()?
                .with_context(|| format!("Unknown agent {key}"))?;
            pairs.push((key.clone(), conversation.clone()));
            if !conversations.contains(&conversation) {
                conversations.push(conversation.clone());
            }
            if !muted {
                for extra in Self::unmute_keys_for(key, &conversation, &live["agents"]) {
                    if !unmute_extra.contains(&extra) {
                        unmute_extra.push(extra);
                    }
                }
            }
        }
        if let Some(caller) = self.launcher()? {
            let teams = vendetta_agents::agents::teams::current();
            Self::ensure_manages_all(&teams, &caller, &pairs)?;
        } else {
            self.require_owner_or_worker("mute_agents")?;
        }
        vendetta_agents::agents::mutes::update(|mutes| {
            let mut to_set = conversations.clone();
            if !muted {
                for key in &unmute_extra {
                    if !to_set.contains(key) {
                        to_set.push(key.clone());
                    }
                }
            }
            vendetta_agents::agents::mutes::set(mutes, &to_set, muted)
        })?;
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::Muted {
                agents: conversations,
                muted,
            },
        )?)
    }

    /// Verifies `caller` manages every `(raw_key, conversation)` pair without
    /// misaligning raw keys when multiple process keys resolve to one conversation.
    pub(super) fn ensure_manages_all(
        teams: &vendetta_agents::agents::teams::Teams,
        caller: &str,
        pairs: &[(String, String)],
    ) -> Result<()> {
        for (raw, conversation) in pairs {
            ensure!(
                teams.manages(caller, conversation) || teams.manages(caller, raw),
                "An agent may mute or unmute only members of its own team"
            );
        }
        Ok(())
    }

    /// Keys to clear when unmuting `key` (resolved to `conversation`): both the
    /// conversation key and any matching process key still held in `mutes`.
    pub(super) fn unmute_keys_for(
        key: &str,
        conversation: &str,
        live_agents: &Value,
    ) -> Vec<String> {
        let mut out = vec![conversation.to_owned()];
        if !out.iter().any(|existing| existing == key) {
            out.push(key.to_owned());
        }
        if let Some(agents) = live_agents.as_array() {
            for agent in agents {
                if (agent["conversation_key"].as_str() == Some(conversation)
                    || agent["process_key"].as_str() == Some(key))
                    && let Some(process) = agent["process_key"].as_str()
                    && !out.iter().any(|existing| existing == process)
                {
                    out.push(process.to_owned());
                }
            }
        }
        out
    }

    /// Sets the relative manual order of sibling agents (conversation or
    /// process keys), persisted in the shared order store (coordinator when
    /// joined, worker when standalone).
    pub(super) fn set_agent_order(&mut self, keys: &[String]) -> Result<Value> {
        self.require_owner_or_worker("set_agent_order")?;
        ensure!(!keys.is_empty(), "Name at least one agent");
        ensure!(keys.len() <= 1024, "Too many agents in one reorder");
        let live = self.listed_with_fleet("list_agents", json!({})).ok();
        let history = self
            .listed_with_fleet("list_history", json!({"limit": 2000}))
            .ok();
        let mut conversations: Vec<String> = Vec::with_capacity(keys.len());
        for key in keys {
            ensure!(!key.is_empty(), "An agent to order needs a key");
            let resolved = live
                .as_ref()
                .and_then(|v| conversation_of(key, &v["agents"]))
                .or_else(|| {
                    history
                        .as_ref()
                        .and_then(|v| conversation_of(key, &v["entries"]))
                })
                .transpose()?
                .unwrap_or_else(|| key.clone());
            if !conversations.contains(&resolved) {
                conversations.push(resolved);
            }
        }
        // Other saved keys stay: a worker that does not answer now, or a chat
        // past the history window, keeps its place. Deletion forgets the gone.
        vendetta_agents::agents::order::update(|order| {
            vendetta_agents::agents::order::set(order, &conversations)
        })?;
        let order = (*vendetta_agents::agents::order::current()).clone();
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::AgentOrder { order },
        )?)
    }

    /// Pins or unpins one agent or one project for the owner
    /// (docs/protocol.md, `set_pin`): the owner's and supervised plugins'
    /// alone. An agent is pinned by its conversation, found among the live
    /// agents and recorded conversations of every worker this one reaches.
    pub(super) fn set_pin(
        &mut self,
        args: &vendetta_protocol::rpc::teams::SetPin,
    ) -> Result<Value> {
        self.require_owner_or_worker("set_pin")?;
        match (&args.agent, &args.project) {
            (Some(key), None) => {
                ensure!(!key.is_empty(), "An agent to pin needs a key");
                let stored = vendetta_agents::agents::pins::current();
                let conversation = if !args.pinned && stored.agents.contains(key) {
                    key.clone()
                } else {
                    let live = self.listed_with_fleet("list_agents", json!({})).ok();
                    let history = self
                        .listed_with_fleet("list_history", json!({"limit": 2000}))
                        .ok();
                    match pinned_conversation(key, live.as_ref(), history.as_ref())? {
                        Some(conversation) => conversation,
                        None if !args.pinned => {
                            return Ok(serde_json::to_value(pins_view(&stored))?);
                        }
                        None => bail!("Unknown agent {key}"),
                    }
                };
                vendetta_agents::agents::pins::update(|pins| {
                    pins.agent(&conversation, args.pinned)
                })?;
            }
            (None, Some(project)) => {
                vendetta_agents::agents::pins::update(|pins| {
                    pins.project(project, args.pinned, args.before.as_deref())
                })?;
            }
            _ => bail!("Name one agent or one project to pin"),
        }
        Ok(serde_json::to_value(pins_view(
            &vendetta_agents::agents::pins::current(),
        ))?)
    }

    /// Whether a manager's replies to team updates alert the owner: one
    /// manager's own setting, or with none the global one. The owner's and
    /// supervised plugins' alone.
    pub(super) fn set_team_updates(
        &mut self,
        args: &vendetta_protocol::rpc::teams::SetTeamUpdates,
    ) -> Result<Value> {
        if self.coordinator_link {
            // Every link has the owner's rights here: who is behind it decides.
            self.require_linked_owner("set_team_updates")?;
        } else {
            self.require_owner_or_worker("set_team_updates")?;
        }
        let manager = match &args.agent {
            None => None,
            Some(key) => {
                ensure!(!key.is_empty(), "An agent needs a key");
                let live = self.listed_with_fleet("list_agents", json!({}))?;
                let history = self.listed_with_fleet("list_history", json!({"limit": 2000}))?;
                let conversation = conversation_of(key, &live["agents"])
                    .or_else(|| conversation_of(key, &history["entries"]))
                    .transpose()?;
                let teams = vendetta_agents::agents::teams::current();
                let named = [conversation.as_deref(), Some(key.as_str())]
                    .into_iter()
                    .flatten()
                    .find(|candidate| teams.is_manager(candidate))
                    .map(str::to_owned);
                match (named, conversation) {
                    (Some(manager), _) => Some(manager),
                    (None, Some(_)) => bail!("That agent manages no team"),
                    (None, None) => bail!("Unknown agent {key}"),
                }
            }
        };
        let on = args.on;
        let (agent, on) = vendetta_agents::agents::teams::update(|teams| {
            teams.set_team_updates(manager.as_deref(), on)?;
            Ok((
                manager.clone(),
                manager
                    .as_deref()
                    .map_or(teams.team_updates, |manager| teams.alerts(manager)),
            ))
        })?;
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::TeamUpdatesSet { agent, on },
        )?)
    }

    /// Marks the turn a quiet schedule's prompt starts in `agent`, or undoes
    /// the mark when the prompt did not go out. The scheduler is a process of
    /// its own, so the worker, which lists the turns, keeps the mark.
    pub(super) fn quiet_schedule(
        &mut self,
        args: &vendetta_protocol::rpc::teams::QuietSchedule,
    ) -> Result<Value> {
        self.require_scheduler_or_owner("quiet_schedule")?;
        ensure!(!args.agent.is_empty(), "An agent needs a key");
        ensure!(!args.schedule.is_empty(), "A schedule needs its ID");
        if args.on {
            vendetta_agents::agents::relay::begin_scheduled_quiet(
                &args.agent,
                chrono::Utc::now().timestamp_millis(),
                &args.schedule,
            );
        } else {
            vendetta_agents::agents::relay::end_scheduled_quiet(&args.agent);
        }
        Ok(serde_json::to_value(
            vendetta_protocol::rpc::teams::QuietScheduled {
                agent: args.agent.clone(),
                on: args.on,
            },
        )?)
    }
}

/// Whether `key` manages a team and took its brief, or has it saved for it.
fn has_brief(teams: &vendetta_agents::agents::teams::Teams, key: &str) -> bool {
    let team = teams.managers.get(key);
    team.is_some_and(|team| team.briefed || super::conversation::inbox::brief_saved(key))
}
