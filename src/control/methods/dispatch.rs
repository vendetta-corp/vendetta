//! Control method dispatch, routing across fleet/peers/sandboxes, and raw reply caching.

use super::{
    Arc, CalledBy, Context, Control, HISTORY_REPLY, HistoryInputs, HistoryReply, METHODS, Result,
    agents_launched, bump_state_generation, mark_pictures, recent_read, scan::CHANGES_AGENTS,
    state_generation,
};
use serde_json::{Value, json};

pub(crate) enum Reply {
    Value(Value),
    Raw(Arc<str>),
}

impl Reply {
    pub(crate) fn into_value(self) -> Result<Value> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Raw(raw) => Ok(serde_json::from_str(&raw)?),
        }
    }
}

impl Control {
    pub(in crate::control) fn set_raw_reply(&mut self, raw: Arc<str>) -> Value {
        self.raw_reply = Some(raw);
        Value::Null
    }

    pub(crate) fn take_raw_reply(&mut self) -> Option<Arc<str>> {
        self.raw_reply.take()
    }

    /// A read of the recent scan ([`Self::read`]) whose answer goes out as
    /// it is. A whole `list_history` asked again while its scan, the events
    /// that change listings, this connection's resumes and the worker's
    /// state are as they were, within [`HISTORY_REPLY`], is the text sent
    /// last: no listing built, copied, merged or serialized again.
    pub(crate) fn read_wire(&mut self, name: &str, arguments: Value) -> Result<Value> {
        if name != "list_history"
            || arguments.get("conversation_key").is_some()
            || arguments.get("conversation_keys").is_some()
        {
            return self.read(|control| control.call_wire(name, arguments));
        }
        let inputs = HistoryInputs {
            arguments: arguments.to_string(),
            listing: crate::control::server::listing_published(),
            state: state_generation(),
            teams: vendetta_agents::agents::teams::current(),
            mutes: vendetta_agents::agents::mutes::current(),
            kept: vendetta_agents::agents::kept::current(),
            resumed: self.resumed.len(),
            master: self.master_project(),
        };
        let scan = self.recent_scan(recent_read()).map(|scan| scan.id);
        if let Some(kept) = &self.history_reply
            && scan == Some(kept.scan)
            && kept.at.elapsed() < HISTORY_REPLY
            && kept.inputs == inputs
        {
            self.raw_reply = Some(kept.raw.clone());
            return Ok(Value::Null);
        }
        self.history_reply = None;
        let listing = self.read(|control| control.call_wire(name, arguments))?;
        let raw: Arc<str> = match self.raw_reply.take() {
            Some(raw) => raw,
            None => serde_json::to_string(&listing)?.into(),
        };
        if self.recent.is_some() {
            self.history_reply = Some(HistoryReply {
                inputs,
                scan: self.recent_scan_id(),
                at: std::time::Instant::now(),
                raw: raw.clone(),
            });
        }
        self.raw_reply = Some(raw);
        Ok(Value::Null)
    }

    pub(crate) fn call_wire(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.raw_reply = None;
        match self.call_reply(name, arguments)? {
            Reply::Value(value) => Ok(value),
            Reply::Raw(raw) => {
                self.raw_reply = Some(raw);
                Ok(Value::Null)
            }
        }
    }

    pub(crate) fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.call_reply(name, arguments)?.into_value()
    }

    pub(crate) fn call_reply(&mut self, name: &str, arguments: Value) -> Result<Reply> {
        if self.depth > 0 || name != "read_agent_live" {
            return self.call_reply_as_is(name, arguments);
        }
        let id = arguments["id"].as_str().unwrap_or_default().to_owned();
        self.call_reply_as_is(name, arguments).or_else(|error| {
            use vendetta_protocol::rpc::conversation::AgentLive;
            if !AgentLive::unknown_there(&format!("{error:#}")) {
                return Err(error);
            }
            let none = AgentLive {
                id,
                ..Default::default()
            };
            Ok(Reply::Value(serde_json::to_value(none)?))
        })
    }

    fn call_reply_as_is(&mut self, name: &str, mut arguments: Value) -> Result<Reply> {
        if self.depth == 0
            && self.named_caller.is_none()
            && NAMES_CALLER.contains(&name)
            && let Some(caller) = arguments
                .as_object_mut()
                .and_then(|arguments| arguments.remove("caller"))
            && !caller.is_null()
        {
            let caller: String = serde_json::from_value(caller).context("caller")?;
            return self.called_for(&caller, |control| control.call_reply(name, arguments));
        }
        if self.depth == 0 && self.coordinator_link {
            use crate::control::load;
            load::count(load::Count::Answered(load::method(name)));
        }
        // Asked before it is routed: the agent's worker takes it as the owner's.
        if self.depth == 0
            && (OWNER_DECIDES.contains(&name)
                || vendetta_protocol::reach::OF_THE_OWNER.contains(&name)
                    && self.supervised_caller())
        {
            self.require_owner_decision(name)?;
        }
        if self.depth == 0 && name == "resume_agent" && !arguments["cwd"].is_null() {
            anyhow::ensure!(
                self.goes_on_with_a_chat()?,
                "owner_only: only the owner has a conversation go on in another folder"
            );
        }
        // A caller's own call follows a chat that moved; over a link the coordinator had it follow.
        if self.depth == 0 && !self.local_only && !self.coordinator_link {
            vendetta_protocol::rpc::homes::redirect(
                &mut arguments,
                vendetta_agents::agents::homes::present,
            );
        }
        // Only a caller's own call: one the worker makes while serving another stays here.
        if self.depth == 0 && self.own_alone {
            if let Some(mut result) = crate::worker::fleet::own_alone(self, name, &arguments)? {
                mark_pictures(name, &mut result);
                return Ok(Reply::Value(result));
            }
        } else if self.depth == 0 && self.sees_fleet() {
            match crate::worker::fleet::route(self, name, &arguments) {
                Ok(Some(mut result)) => {
                    // Other workers' entries come without pictures: this worker's own.
                    mark_pictures(name, &mut result);
                    return Ok(Reply::Value(result));
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        self.call_inner_reply(name, arguments)
    }

    /// `name` from within another call, answered as [`Self::call_inner`]
    /// answers the caller's own: this worker, with the sandboxes and people
    /// the caller may see.
    pub(super) fn call_here(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let depth = std::mem::take(&mut self.depth);
        let result = self.call_inner(name, arguments);
        self.depth = depth;
        result
    }

    /// Whether the caller's own calls reach the other workers of the fleet.
    pub(super) fn sees_fleet(&self) -> bool {
        !self.local_only && !self.coordinator_link && !self.whole_calls && !self.own_alone
    }

    /// [`Self::call`] without other workers: this worker's own answer with
    /// its people's and sandboxes', what the fleet route builds on.
    pub(crate) fn call_inner(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.call_inner_reply(name, arguments)?.into_value()
    }

    pub(crate) fn call_inner_reply(&mut self, name: &str, arguments: Value) -> Result<Reply> {
        let _within = crate::control::server::Within::enter(name);
        self.depth += 1;
        let result = if self.depth == 1 && !self.local_only && !self.without_peers {
            match vendetta_people::people::peers::route::route(self, name, &arguments) {
                Ok(Some(result)) => Ok(Reply::Value(result)),
                Ok(None) => self.call_local_reply(name, arguments),
                Err(error) => Err(error),
            }
        } else if self.depth == 1 && !self.local_only {
            let told = if self.coordinator_link && self.linked_owner {
                vendetta_people::people::peers::route::owners_worker(self, name, &arguments)
            } else {
                Ok(None)
            };
            match told {
                Ok(Some(result)) => Ok(Reply::Value(result)),
                Ok(None) => self.call_local_reply(name, arguments),
                Err(error) => Err(error),
            }
        } else {
            self.call_host_reply(name, arguments)
        };
        self.depth -= 1;
        if CHANGES_AGENTS.contains(&name) {
            agents_launched();
        }
        if !vendetta_protocol::reach::is_read_method(name) {
            bump_state_generation();
        }
        // Drawn pictures, on this worker's and its sandboxes' and people's entries alike.
        match result {
            Ok(Reply::Value(mut listing)) => {
                mark_pictures(name, &mut listing);
                Ok(Reply::Value(listing))
            }
            other => other,
        }
    }

    /// This person's own answer, sandboxes merged, without other people's:
    /// what the peers route builds on.
    pub(crate) fn call_local(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.call_local_reply(name, arguments)?.into_value()
    }

    pub(super) fn call_local_reply(&mut self, name: &str, arguments: Value) -> Result<Reply> {
        let _within = crate::control::server::Within::enter(name);
        // The log is here, wherever the agent runs.
        if name == "interrupt_agent"
            && let Some(why) = arguments["held"]
                .as_str()
                .and_then(super::conversation::unheard)
        {
            let refused = vendetta_protocol::rpc::conversation::Interrupted {
                id: arguments["id"].as_str().unwrap_or_default().to_owned(),
                interrupt_sent: false,
                rejected: true,
                reason: Some(why),
            };
            return Ok(Reply::Value(serde_json::to_value(refused)?));
        }
        if !self.local_only {
            match vendetta_people::people::admin::route(self, name, &arguments) {
                Ok(Some(result)) => return Ok(Reply::Value(result)),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            match vendetta_people::people::sharing::route(self, name, &arguments) {
                Ok(Some(result)) => return Ok(Reply::Value(result)),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            // A launch by project and place names its checkout before it is routed.
            if name == "create_agent"
                && (arguments.get("project_id").is_some() || arguments.get("place").is_some())
            {
                if vendetta_projects::projects::placing::may_make_run(&arguments)
                    && self.team_creator()?.is_none()
                {
                    self.require_owner_or_worker("create_agent")?;
                }
                if arguments["picked"] == true
                    && let Some(refused) = super::launch::picked_refuses(&arguments)?
                {
                    anyhow::bail!("{refused}");
                }
                super::projects::file_sessions(self);
                let first = arguments["save_first"]
                    .is_object()
                    .then(|| arguments.clone());
                let (arguments, extra) =
                    match vendetta_projects::projects::placing::place_launch(arguments)? {
                        vendetta_projects::projects::placing::Placed::Answer(mut answer) => {
                            // Its first message is on the disk before its checkout is cloned here.
                            if let Some(first) = first
                                && answer["checked"] == true
                                && answer["clone"].is_object()
                                && answer["place"] == vendetta_protocol::rpc::projects::HOST
                                && let Some(key) = super::launch::save_before_clone(self, first)?
                            {
                                answer["conversation_key"] = json!(key);
                            }
                            return Ok(Reply::Value(answer));
                        }
                        vendetta_projects::projects::placing::Placed::Launch { args, extra } => {
                            (args, extra)
                        }
                    };
                // Placed in a checkout or folder here: this host's, never a
                // sandbox that shares the project's name.
                let here = extra["place"] == vendetta_protocol::rpc::projects::HOST
                    && extra.get("cwd").is_some();
                let mut result = if here {
                    self.call_host(name, arguments)?
                } else {
                    self.call_local(name, arguments)?
                };
                if result["checked"] == true
                    && let (Some(result), Some(extra)) = (result.as_object_mut(), extra.as_object())
                {
                    result.extend(extra.clone());
                }
                return Ok(Reply::Value(result));
            }
            match vendetta_people::people::sandboxes::route::route(self, name, &arguments) {
                Ok(Some(result)) => {
                    // A manager's act on a sandbox member settles its reminder too.
                    if ACTS.contains(&name) && !self.relay {
                        self.acted(name, &arguments, &result);
                    }
                    return Ok(Reply::Value(result));
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        self.call_host_reply(name, arguments)
    }

    pub(super) fn call_host(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.call_host_reply(name, arguments)?.into_value()
    }

    /// A method's own answer. One that answers with text kept from before
    /// ([`Self::set_raw_reply`]) comes back as that text, which a caller
    /// building on the answer reads as a value.
    pub(super) fn call_host_reply(&mut self, name: &str, arguments: Value) -> Result<Reply> {
        let saved = self.raw_reply.take();
        let result = self.call_handler(name, arguments);
        let raw = std::mem::replace(&mut self.raw_reply, saved);
        match (result, raw) {
            (Ok(_), Some(raw)) => Ok(Reply::Raw(raw)),
            (result, _) => result.map(Reply::Value),
        }
    }

    pub(super) fn call_handler(&mut self, name: &str, arguments: Value) -> Result<Value> {
        if self.sandboxes_only
            && let Some(empty) = Self::host_listing_left_out(name)
        {
            return Ok(empty);
        }
        let (_, handler) = METHODS
            .iter()
            .flat_map(|methods| methods.iter())
            .find(|(method, _)| *method == name)
            .with_context(|| format!("Unknown tool: {name}"))?;
        if !ACTS.contains(&name) || self.relay {
            return handler(self, name, arguments);
        }
        let result = handler(self, name, arguments.clone());
        if let Ok(value) = &result {
            self.acted(name, &arguments, value);
        }
        result
    }

    /// This host's own part of a listing, empty, for a control that lists
    /// only sandboxes; `None` for any other call.
    pub(super) fn host_listing_left_out(name: &str) -> Option<Value> {
        Some(match name {
            "list_agents" => json!({"agents": []}),
            "list_history" => json!({"entries": []}),
            "overview" => {
                let mut board = json!({"as_of_ms": chrono::Utc::now().timestamp_millis()});
                for section in vendetta_people::people::remote::SECTIONS {
                    board[section] = json!([]);
                }
                board
            }
            _ => return None,
        })
    }

    /// A manager acted on members, or the owner did: their reminders, the
    /// manager's or every one's, are settled. A refused act settles nothing.
    pub(super) fn acted(&mut self, name: &str, arguments: &Value, value: &Value) {
        if value["rejected"] == true || value["submitted"] == false {
            return;
        }
        let mut members: Vec<String> = Vec::new();
        if let Some(id) = arguments["id"].as_str() {
            if let Ok((conversation, process)) = self.identity_keys(id) {
                members.extend([conversation, process]);
            } else if let Some(target) = self.sandbox_handles().get(id)
                && let Some(key) = vendetta_protocol::sandbox_key(&target.sandbox, &target.key)
            {
                members.push(key);
            }
        }
        for key in ["conversation_key", "agent"] {
            if let Some(key) = arguments[key].as_str() {
                members.push(key.to_owned());
            }
        }
        if let Some(agents) = arguments["agents"].as_array() {
            members.extend(agents.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        if members.is_empty() {
            return;
        }
        match self.called_by() {
            Ok(CalledBy::Agent(caller)) => {
                vendetta_agents::agents::relay::acted(Some(&caller), &members);
                if ["delete_agent", "release_agents"].contains(&name) {
                    vendetta_agents::agents::relay::let_go(&caller, &members);
                }
            }
            Ok(CalledBy::Owner) => vendetta_agents::agents::relay::acted(None, &members),
            _ => {}
        }
    }
}

/// What the owner alone answers, wherever the agent runs
/// ([`Control::require_owner_decision`]).
const OWNER_DECIDES: &[&str] = &["answer_agent_approval", "answer_agent_dialog"];

/// The calls that may name the agent they are made for (`caller`).
const NAMES_CALLER: &[&str] = &["create_agent", "delete_agent"];

/// What a manager does to a member that settles a reminder of its last
/// event: a prompt, an answer, an interrupt, closing, renaming, releasing,
/// or deleting it; the owner's too.
pub(super) const ACTS: &[&str] = &[
    "send_message",
    "answer_agent_question",
    "answer_agent_approval",
    "answer_agent_dialog",
    "interrupt_agent",
    "close_agent",
    "kill_agent",
    "restart_agent",
    "rename_agent",
    "release_agents",
    "delete_agent",
];
