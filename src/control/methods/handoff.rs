//! Manager briefs, team updates, first-prompt delivery, and launch naming handoffs.

use super::conversation::inbox::First as Stands;
use super::{
    CalledBy, Control, Duration, InputBlockReason, Instant, Result, ancestors, bail, discovery,
    ensure, may_take_input, process_gone, thread, workflows,
};
use serde_json::{Value, json};
use vendetta_agents::agents::{bindings, message_log::inbox};
use vendetta_protocol::prompt_lines::Own;
use vendetta_protocol::rpc::conversation::GivenRow;

/// How one prompt names the conversation it goes to.
pub(super) struct Named {
    pub(super) conversation: String,
    pub(super) naming: vendetta_harness::native::Naming,
    /// The manager waited for this prompt to name it.
    pub(super) waited: bool,
}

/// Why a manager was not told: no such agent is listed.
pub(super) const MANAGER_NOT_RUNNING: &str = "The manager is not running";
/// How long a new manager has to take its brief.
pub(super) const BRIEF_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `create_agent` waits for a new agent to take its first message
/// before it holds it (`VENDETTA_TEST_FIRST_PROMPT_MS`).
pub(super) const FIRST_PROMPT_WAIT: Duration = Duration::from_secs(30);
/// How often a held first message's or brief's agent is looked at.
pub(super) const HELD_CHECK: Duration = Duration::from_secs(1);

/// A new agent's first message.
#[derive(Clone, Copy)]
pub(in crate::control) struct First<'a> {
    pub(super) text: &'a str,
    pub(super) images: &'a [vendetta_media::Image],
    /// Its sender's own id of it.
    pub(super) request: Option<&'a str>,
}

/// What became of a new agent's first message, or a new manager's brief,
/// at its launch.
pub(super) enum Handoff {
    Sent,
    /// Still starting: held, and sent once it takes input.
    Held,
    NotSent(String),
}

/// A hold in `held.json`, which ends when whoever has it does, however that ends.
pub(super) struct Ended(u64);

impl Ended {
    fn begin(kind: vendetta_agents::agents::held::Kind, key: &str) -> Self {
        Self(vendetta_agents::agents::held::begin(kind, key))
    }

    /// Its conversation, once known. A method, so that a thread's closure takes
    /// the hold itself, not its number alone.
    fn rekey(&self, key: &str) {
        vendetta_agents::agents::held::rekey(self.0, key);
    }
}

impl Drop for Ended {
    fn drop(&mut self) {
        vendetta_agents::agents::held::end(self.0);
    }
}

/// Notes in the chat of `key` what became of `what`: whoever asked for the agent may be gone.
fn note(key: &str, what: &str, outcome: &str) {
    eprintln!("A new agent's {what} {outcome}");
    vendetta_agents::agents::annotations::worker_note(key, &format!("Its {what} {outcome}"));
}

/// Nothing was sent: the agent exited first.
fn not_sent(key: &str, what: &str, why: &str) {
    note(key, what, &format!("was not sent: {}", unended(why)));
}

/// Sending it failed: an answer that was cut off says that too, and the agent has it.
fn may_not_have_arrived(key: &str, what: &str, why: &str) {
    let why = unended(why);
    note(
        key,
        what,
        &format!("may not have arrived: {why}. Look at the agent before sending it again."),
    );
}

/// A new manager's brief, held until it takes input.
pub(super) struct HeldBrief {
    /// Its process key, which tells whether it still runs.
    started: String,
    /// Its team's key: the process key, then the conversation's.
    key: String,
    /// Its server key and pane.
    at: (String, String),
    project: String,
    members: Vec<String>,
    task: Option<String>,
}

/// What of a team update `manager` was not told yet, as far as its messages are saved.
fn told_before(
    manager: &str,
    text: &str,
    about: &[vendetta_agents::agents::relay::About],
) -> vendetta_agents::agents::relay::Left {
    use vendetta_protocol::{conversation_identity, sandbox_identity};
    let key = match sandbox_identity(manager) {
        Some((_, inner)) => conversation_identity(inner).map(|(provider, _)| (provider, manager)),
        None => conversation_identity(manager),
    };
    key.filter(|(provider, session)| {
        inbox::saves(vendetta_agents::agents::harness::of_conversation(
            provider, session,
        ))
    })
    .and_then(|(provider, session)| {
        inbox::untold(&(provider.to_owned(), session.to_owned()), text, about).ok()
    })
    .unwrap_or(vendetta_agents::agents::relay::Left::All)
}

/// What a new manager's brief says was asked: photos alone are the request.
fn request_of(task: Option<&str>, photos: bool) -> Option<&str> {
    task.filter(|task| !task.trim().is_empty())
        .or(photos.then_some("See the photos sent with this."))
}

/// What Vendetta sends a manager names it only from the `request` in its brief.
pub(super) fn naming_of(request: Option<&str>) -> vendetta_harness::native::Naming {
    use vendetta_harness::native::Naming;
    let request = request.map(str::trim).filter(|request| !request.is_empty());
    request.map_or(Naming::None, |request| Naming::From(request.to_owned()))
}

/// `reason` without its full stop, to go on after it.
pub(super) fn unended(reason: &str) -> &str {
    reason.trim_end_matches('.')
}

/// That `who` takes no input yet, and why `blocked`, its reason's code, says so.
fn not_ready(who: &str, blocked: &Value) -> String {
    let why = blocked
        .as_str()
        .map_or("It is starting.", InputBlockReason::words);
    format!("The {who} is not taking input yet. {why}")
}

/// The launched agent among `agents`: the one listed under one of `keys`.
/// A harness may list another process in the launch's pane, so without one,
/// the agent of the keys' harness there, while it is the only one.
pub(super) fn launched<'a>(
    agents: &'a [Value],
    keys: &[&str],
    pane: Option<(&str, &str)>,
) -> Option<&'a Value> {
    let keyed = agents.iter().find(|agent| {
        keys.iter()
            .any(|key| agent["process_key"] == *key || agent["conversation_key"] == *key)
    });
    keyed.or_else(|| {
        let (server, pane) = pane.filter(|(_, pane)| !pane.is_empty())?;
        let provider = keys
            .iter()
            .find_map(|key| vendetta_protocol::key_provider(key));
        let mut here = agents.iter().filter(|agent| {
            agent["server_key"] == server
                && agent["pane"] == pane
                && provider.is_none_or(|provider| agent["provider"] == provider)
        });
        here.next().filter(|_| here.next().is_none())
    })
}

/// A launch's server key and pane, where its agent is listed.
pub(super) fn launch_pane(
    receipt: &vendetta_agents::terminals::terminal::LaunchReceipt,
) -> (String, String) {
    let location = receipt.location();
    let pane = location
        .target
        .rsplit_once('.')
        .map(|(_, pane)| pane.to_owned())
        .unwrap_or_default();
    (location.server.clone(), pane)
}

/// The longest display name `create_agent` passes to a harness at launch.
pub(super) const MAX_AGENT_NAME: usize = 80;

/// Launch arguments that give a new conversation its display name up front,
/// from a harness that takes one at launch; one that takes none is named in
/// the names store once it starts (`create_agent`).
pub(super) fn name_arguments(provider: &str, name: Option<&str>) -> Result<Vec<String>> {
    let Some(name) = name else {
        return Ok(Vec::new());
    };
    ensure!(
        !name.trim().is_empty()
            && name.trim() == name
            && name.chars().count() <= MAX_AGENT_NAME
            && !name.chars().any(char::is_control),
        "name must be 1 to {MAX_AGENT_NAME} characters on one line"
    );
    if !vendetta_agents::agents::harness::capabilities(provider).names_at_launch {
        return Ok(Vec::new());
    }
    vendetta_agents::agents::harnesses::name_arguments(provider, name)
}

impl Control {
    pub(in crate::control) fn tell_manager(&mut self, manager: &str, text: &str) -> Option<String> {
        self.tell(manager, text, false, Own::TeamChange, None, &[])
    }

    /// [`tell_manager`] with a new manager's brief, which names the manager
    /// only from the owner's request, if it came with one.
    pub(super) fn brief(
        &mut self,
        manager: &str,
        text: &str,
        request: Option<&str>,
        images: &[vendetta_media::Image],
    ) -> Option<String> {
        let text = &workflows::with_preamble(self, manager, text);
        self.tell(manager, text, false, Own::ManagerBrief, request, images)
    }

    /// Who a `create_agent` starts the agent for: the manager the worker's own
    /// reconciler names, else the calling agent.
    pub(crate) fn creator(&mut self) -> Result<Option<String>> {
        match &self.creating_for {
            Some(manager) => Ok(Some(manager.clone())),
            None => match self.called_by()? {
                CalledBy::Agent(key) => Ok(Some(key)),
                _ => Ok(None),
            },
        }
    }

    /// `method`'s listing with the other workers' entries while linked to a
    /// coordinator, as a client's own call has them, from within another call.
    pub(super) fn listed_with_fleet(&mut self, method: &str, args: Value) -> Result<Value> {
        match crate::worker::fleet::route(self, method, &args)? {
            Some(listing) => Ok(listing),
            None => self.call(method, args),
        }
    }

    /// The manager this call creates an agent for: the worker's own creation
    /// for it, else the calling agent, which becomes a manager if it was not
    /// one; never the Master, which neither manages nor joins a team.
    pub(crate) fn team_creator(&mut self) -> Result<Option<String>> {
        let creator = self.creator()?;
        Ok(self.team_creator_of(creator))
    }

    /// [`Self::team_creator`] of a creator already found.
    pub(crate) fn team_creator_of(&mut self, creator: Option<String>) -> Option<String> {
        let creator = creator?;
        (!self.master_conversation(&creator).unwrap_or(true)).then_some(creator)
    }

    /// The manager `create_agent`'s `managed_by` names, checked: an agent
    /// that may lead a team, which becomes a manager if it was not one, and
    /// a launch shown in its project's Agents tab. Another worker's key
    /// comes from its own route, already checked there.
    pub(crate) fn named_manager(
        &mut self,
        manager: &str,
        placement: vendetta_protocol::rpc::launch::Placement,
    ) -> Result<String> {
        ensure!(
            !manager.is_empty() && !manager.chars().any(char::is_control),
            "managed_by names an agent"
        );
        ensure!(
            placement != vendetta_protocol::rpc::launch::Placement::Terminal,
            "An agent of a team starts in its project's Agents tab, not a terminal window"
        );
        let named = [manager.to_owned()];
        if self.is_coordinator_link() {
            self.check_team_call(&named)?;
            let [manager] = named;
            return Ok(manager);
        }
        Ok(self.checked_listed(&named)?.remove(0).key)
    }

    /// The manager a `create_agent`'s raw `args` starts its agent for: the
    /// one `managed_by` names, checked, else the calling agent's team.
    pub(crate) fn create_manager(&mut self, args: &Value) -> Result<Option<String>> {
        match args.get("managed_by") {
            None | Some(Value::Null) => self.team_creator(),
            Some(Value::String(named)) => {
                let placement =
                    serde_json::from_value(args["placement"].clone()).unwrap_or_default();
                self.named_manager(named, placement).map(Some)
            }
            Some(_) => bail!("managed_by names an agent"),
        }
    }

    /// Tells `manager`, unless it is `caller`, that `key` joined its team
    /// at its start, on a worker or in a sandbox whose create held the team
    /// change.
    pub(crate) fn tell_new_member(&mut self, manager: &str, key: &str, caller: Option<&str>) {
        if caller == Some(manager) {
            return;
        }
        let change = vendetta_agents::agents::teams::Change::started(manager, key);
        let listed = self.known(&[manager.to_owned(), key.to_owned()]);
        let _ = self.joined(manager, listed, &change, caller);
    }

    /// The worker's own `create_agent` for an agent of `manager`'s team: it
    /// joins that team, muted, as an agent the manager starts does, and a new
    /// manager's brief names it. Only the worker's code reaches this.
    pub(crate) fn create_for(&mut self, manager: &str, arguments: Value) -> Result<Value> {
        self.creating_for = Some(manager.to_owned());
        let result = self.call("create_agent", arguments);
        self.creating_for = None;
        result
    }

    /// Sends `text` to the listed agent `id` as the worker, as its prompt
    /// `own`, through `send_message`'s guards: a project file agent's brief.
    pub(crate) fn send_as_worker(&mut self, id: &str, text: &str, own: Own) -> Result<Value> {
        self.as_own(own, |control| {
            control.call(
                "send_message",
                json!({"id": id, "text": text, "require_idle": false}),
            )
        })
    }

    /// Sends `text` to the listed agent `id` as the supervised plugin whose
    /// label is `label`, through `send_message`'s guards (`plugin_prompt`).
    pub(in crate::control) fn send_as_plugin(
        &mut self,
        id: &str,
        text: &str,
        label: &str,
        require_idle: bool,
    ) -> Result<Value> {
        self.sending_as = Some(vendetta_agents::agents::prompts::Origin::of(
            vendetta_agents::agents::prompts::OriginKind::Plugin,
            Some(label.to_owned()),
        ));
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": require_idle}),
        );
        self.sending_as = None;
        sent
    }

    /// Looks for pictures of conversations that are gone when that is due, on
    /// a thread of its own: another worker or a sandbox may be slow to answer.
    pub(crate) fn sweep_pictures(&self) {
        let Some(sweep) = vendetta_agents::agents::pictures::due_sweep() else {
            return;
        };
        let terminals = self.terminals.clone();
        let spawned = vendetta_instance::Builder::new()
            .name("picture-sweep".into())
            .spawn(move || {
                crate::worker::fleet::sweep_pictures(&mut Control::new(terminals), sweep);
            });
        if let Err(error) = spawned {
            eprintln!(
                "Pictures: those of conversations that are gone were not looked for: {error}"
            );
        }
    }

    /// Sends the running Master `text` as the worker, as its prompt `own`, through
    /// `send_message`'s guards: the reason it was not taken, or `None`.
    pub(crate) fn tell_master(&mut self, text: &str, own: Own) -> Option<String> {
        // Another worker runs the Master: the prompt goes there.
        if let vendetta_base::enrollment::MasterPlace::Elsewhere(_) =
            vendetta_base::enrollment::master_place()
        {
            return match crate::worker::fleet::master_call(
                "master_feed",
                json!({"text": text, "name": own.name()}),
            ) {
                Ok(answer) => answer["refused"].as_str().map(str::to_owned),
                Err(error) => Some(format!("{error:#}")),
            };
        }
        let result = (|| -> Result<Option<String>> {
            let Some(project) = self.master_project() else {
                return Ok(Some("There is no Master: [master.start] is not set".into()));
            };
            let Some(id) = self.master_handle(project)? else {
                return Ok(Some("The Master is not running".into()));
            };
            let sent = self.send_as_worker(&id, text, own)?;
            Ok((sent["submitted"] != true).then(|| {
                InputBlockReason::told(&sent)
                    .unwrap_or("The Master did not take the prompt")
                    .to_owned()
            }))
        })();
        result.unwrap_or_else(|error| Some(format!("{error:#}")))
    }

    /// [`tell_manager`] with a team update: a turn it starts, the manager
    /// not running, is quiet.
    pub(crate) fn tell_team_update(
        &mut self,
        manager: &str,
        text: &str,
        about: &[vendetta_agents::agents::relay::About],
    ) -> Option<String> {
        use vendetta_agents::agents::relay::Left;
        let (text, about) = match told_before(manager, text, about) {
            Left::All => (text.to_owned(), about.to_vec()),
            Left::Some(text, about) => (text, about),
            Left::Nothing => return None,
        };
        self.about = about;
        let refused = self.tell(manager, &text, true, Own::TeamUpdate, None, &[]);
        self.about.clear();
        refused
    }

    /// Marks the turn an update is about to start in `keyed`, which is not running: whether it is
    /// quiet. Marked before the update goes, so the turn cannot outrun it.
    pub(super) fn begin_update(keyed: &str, process: &str) -> bool {
        use vendetta_agents::agents::relay;
        let quiet = !relay::update_alerts(keyed, process);
        if quiet {
            relay::begin_quiet(keyed, chrono::Utc::now().timestamp_millis());
        }
        quiet
    }

    /// What Vendetta sends a manager never names it, but for the owner's
    /// request in its brief.
    pub(super) fn tell(
        &mut self,
        manager: &str,
        text: &str,
        update: bool,
        own: Own,
        request: Option<&str>,
        images: &[vendetta_media::Image],
    ) -> Option<String> {
        // A manager on another worker: that worker tells it, as its own.
        if vendetta_protocol::worker_identity(manager).is_some() {
            return match crate::worker::fleet::agent_call(
                manager,
                "team_update",
                json!({"manager": manager, "text": text, "update": update,
                       "name": own.name(), "request": request}),
            ) {
                Ok(answer) => answer["refused"].as_str().map(str::to_owned),
                Err(error) => Some(format!("{error:#}")),
            };
        }
        let mut quiet = false;
        self.naming = Some(naming_of(request));
        // The key quiet turns are kept under: the listed conversation's.
        let mut keyed = manager.to_owned();
        let result = self.as_own(own, |control| -> Result<Option<String>> {
            // A manager in another conversation (`/clear`) has a new handle:
            // refused before anything was typed, it is found again.
            for _ in 0..3 {
                let listing = control.call("list_agents", json!({}))?;
                let Some(agent) = listing["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    // Found by the process it was listed as, too.
                    .find(|agent| {
                        agent["conversation_key"] == manager || agent["process_key"] == manager
                    })
                else {
                    // An idle-stopped declared manager starts again for its
                    // team's update, and gets it once it takes input.
                    let stopped = match update {
                        true => bindings::stopped_while_idle(manager)?,
                        false => None,
                    };
                    let Some(stopped) = stopped else {
                        return Ok(Some(MANAGER_NOT_RUNNING.into()));
                    };
                    // On the disk first: from then on whoever finds it there wakes the manager.
                    let held = match super::conversation::inbox::save_for(control, &stopped, text)?
                    {
                        true => {
                            // It gets the row either way: nobody else is to be told.
                            if let Err(error) = bindings::wake(manager) {
                                eprintln!("A manager was not woken for a saved update: {error:#}");
                            }
                            true
                        }
                        false => bindings::hold_for_wake(manager, text)?,
                    };
                    return Ok((!held).then(|| MANAGER_NOT_RUNNING.into()));
                };
                let id = agent["id"].as_str().unwrap_or_default().to_owned();
                keyed = agent["conversation_key"]
                    .as_str()
                    .unwrap_or(manager)
                    .to_owned();
                let mut loud = false;
                if update && !quiet && agent["state"] != "running" {
                    let process = agent["process_key"].as_str().unwrap_or_default();
                    quiet = Self::begin_update(&keyed, process);
                    loud = !quiet;
                }
                let sent = if images.is_empty() {
                    control.call(
                        "send_message",
                        json!({"id": id, "text": text, "require_idle": false}),
                    )?
                } else {
                    control.send_image(&id, images, text, None)?
                };
                if sent["submitted"] == true {
                    if loud {
                        // The turn it starts is no quiet one, whatever the last
                        // was; the last one's reply is left as it was until then.
                        vendetta_agents::agents::relay::end_quiet(&keyed);
                    }
                    if quiet
                        && sent["prompt"].as_str().is_some_and(|request| {
                            matches!(inbox::find(request), Ok(Some(message))
                                if message.state == inbox::State::Waiting)
                        })
                    {
                        // Not given yet: the next turn is another's, whose reply is heard.
                        vendetta_agents::agents::relay::end_update_quiet(&keyed);
                    }
                    return Ok(None);
                }
                let reason = sent["reason"].as_str().unwrap_or_default();
                let moved = (json!(reason) == json!(InputBlockReason::Unavailable)
                    || reason == vendetta_agents::agents::listed::Stale.to_string())
                    && control.resolve(&id).is_err();
                if !moved {
                    return Ok(Some(
                        InputBlockReason::told(&sent)
                            .unwrap_or("The manager did not take the prompt")
                            .to_owned(),
                    ));
                }
            }
            Ok(Some(
                "The manager moved to a new handle while it was told".into(),
            ))
        });
        self.naming = None;
        let refused = result.unwrap_or_else(|error| Some(format!("{error:#}")));
        if quiet && refused.is_some() {
            vendetta_agents::agents::relay::end_update_quiet(&keyed);
        }
        refused
    }

    /// How a prompt to `id` names its session: as Vendetta's own send says,
    /// or, for a manager that started with no request, from this first
    /// prompt anyone else sends it. Never over the owner's name.
    pub(super) fn naming_for(&self, id: &str, text: &str) -> Option<Named> {
        use vendetta_harness::native::Naming;
        let conversation = self.message_target(id).ok()?.2;
        let waited = self.naming.is_none();
        if waited && !vendetta_agents::agents::teams::current().is_unnamed(&conversation) {
            return None;
        }
        let naming = match self.naming.clone() {
            _ if vendetta_agents::agents::names::owner().contains_key(&conversation) => {
                Naming::None
            }
            Some(naming) => naming,
            None => Naming::From(text.to_owned()),
        };
        // By the words, not the files sent with them; with neither words nor
        // files' names, a waiting one waits on.
        let naming = match naming {
            Naming::From(text) => match vendetta_media::said(&text) {
                said if !said.trim().is_empty() => Naming::From(said.into_owned()),
                _ if waited => return None,
                _ => Naming::None,
            },
            other => other,
        };
        Some(Named {
            conversation,
            naming,
            waited,
        })
    }

    /// After a prompt was taken: a waiting manager is named, by its Mod for a
    /// harness with one, else by Vendetta from the request.
    pub(super) fn named(&mut self, named: Option<Named>, provider: &str) {
        let Some(named) = named else {
            return;
        };
        if named.waited {
            let _ = vendetta_agents::agents::teams::update(|teams| {
                teams.set_unnamed(&named.conversation, false);
                Ok(())
            });
        }
        if !vendetta_agents::agents::harness::capabilities(provider).has_mod
            && let vendetta_harness::native::Naming::From(text) = &named.naming
        {
            let text = vendetta_protocol::sharing::without_sender(text);
            let _ = vendetta_agents::agents::names::request(
                &named.conversation,
                &vendetta_agents::agents::names::from_request(text),
            );
        }
    }

    /// Notes final replies of a muted member one of its managers read, so
    /// the relay does not tell that manager of them again.
    pub(super) fn read_by_manager(&mut self, member: &str, anchors: impl Iterator<Item = String>) {
        if !vendetta_agents::agents::mutes::current().contains(member) {
            return;
        }
        let Ok(Some(caller)) = self.launcher() else {
            return;
        };
        if vendetta_agents::agents::teams::current().manages(&caller, member) {
            vendetta_agents::agents::relay::read(&caller, member, anchors);
        }
    }

    /// [`Self::read_by_manager`] for a sandbox agent's replies read through its
    /// link: `member` finds its wrapped conversation key in the host's listing,
    /// the one the caller is found in.
    pub(crate) fn read_by_manager_routed(
        &mut self,
        member: impl FnOnce(&[Value]) -> Option<String>,
        anchors: Vec<String>,
    ) {
        let caller = self.caller();
        let Ok(listing) = self.call("list_agents", json!({})) else {
            return;
        };
        let Some(agents) = listing["agents"].as_array() else {
            return;
        };
        let Some(member) = member(agents) else {
            return;
        };
        if !vendetta_agents::agents::mutes::current().contains(&member) {
            return;
        }
        let Some(launcher) = crate::worker::alerts::caller(
            caller,
            &ancestors(caller),
            agents,
            discovery::process_start,
        ) else {
            return;
        };
        if vendetta_agents::agents::teams::current().manages(&launcher, &member) {
            vendetta_agents::agents::relay::read(&launcher, &member, anchors);
        }
    }

    /// Waits for an agent it just launched to take input. Its listed id and
    /// conversation key once it does, the key following the agent the pane
    /// shows (a team kept by the started key follows it, renamed); else the
    /// last key and why not, after `wait`. `who` names it in reasons.
    pub(super) fn await_input(
        &mut self,
        (server, pane): (&str, &str),
        started: &str,
        who: &str,
        wait: Duration,
    ) -> (String, std::result::Result<String, String>) {
        let deadline = Instant::now() + wait;
        let mut key = started.to_owned();
        let mut reason = format!("The {who} did not start in time");
        loop {
            let found = self
                .call("list_agents", json!({}))
                .ok()
                .and_then(|listing| {
                    let agents = listing["agents"].as_array()?;
                    launched(agents, &[&key, started], Some((server, pane))).cloned()
                });
            if let Some(agent) = found {
                let conversation = agent["conversation_key"].as_str().unwrap_or_default();
                if !conversation.is_empty() && conversation != key {
                    let pair = [(key.clone(), conversation.to_owned())];
                    if vendetta_agents::agents::teams::update(|teams| Ok(teams.rename(&pair)))
                        .is_ok()
                    {
                        key = conversation.to_owned();
                    }
                }
                let id = agent["id"].as_str().unwrap_or_default().to_owned();
                let ready = may_take_input(&agent)
                    && !id.is_empty()
                    && self
                        .call(
                            "read_agent",
                            json!({"id": id, "lines": 1, "check_input": true}),
                        )
                        .is_ok_and(|status| {
                            if status["input_ready"] != true {
                                reason = not_ready(who, &status["input_blocked_reason"]);
                            }
                            status["input_ready"] == true
                        });
                if ready {
                    return (key, Ok(id));
                }
            } else if process_gone(started).is_ok_and(|(gone, _)| gone) {
                return (key, Err(format!("The {who} exited before it took input")));
            }
            // A stop ends the wait as its deadline does: the held path takes it.
            if Instant::now() >= deadline || crate::control::server::stopping() {
                return (key, Err(reason));
            }
            thread::sleep(vendetta_protocol::scaled(Duration::from_millis(200)));
        }
    }

    /// Waits for a manager it just launched to take input, then sends its
    /// brief once. One still starting when the wait ends, its process
    /// running, has it held and sent once it takes input (`hold_brief`).
    /// Its conversation key, and what became of the brief, noted in its chat
    /// when it was not sent; the team follows the agent the pane shows.
    pub(super) fn brief_manager(
        &mut self,
        receipt: &vendetta_agents::terminals::terminal::LaunchReceipt,
        started: &str,
        project: &str,
        members: &[String],
        task: Option<&str>,
    ) -> (String, Handoff) {
        let (server, pane) = launch_pane(receipt);
        let hold = Ended::begin(vendetta_agents::agents::held::Kind::Brief, started);
        let wait = vendetta_protocol::deadline("BRIEF", BRIEF_TIMEOUT);
        let (key, ready) = self.await_input((&server, &pane), started, "manager", wait);
        hold.rekey(&key);
        if let Err(reason) = ready {
            if process_gone(started).is_ok_and(|(gone, _)| !gone) {
                let brief = HeldBrief {
                    started: started.to_owned(),
                    key: key.clone(),
                    at: (server, pane),
                    project: project.to_owned(),
                    members: members.to_vec(),
                    task: task.map(str::to_owned),
                };
                self.hold_brief(brief, hold);
                return (key, Handoff::Held);
            }
            not_sent(&key, "brief", &reason);
            return (
                key,
                Handoff::NotSent(format!("{}; no brief was sent", unended(&reason))),
            );
        }
        match self.send_brief(&key, project, members, task, &[]) {
            Ok(()) => (key, Handoff::Sent),
            Err(why) => {
                may_not_have_arrived(&key, "brief", &why);
                (key, Handoff::NotSent(why))
            }
        }
    }

    /// Has `save` save a new manager's brief, as its team is to be, before the manager starts.
    /// `above` is the manager whose team it joins, and whether it is muted there.
    pub(super) fn as_brief(
        &mut self,
        project: &str,
        members: &[vendetta_agents::agents::teams::Listed],
        task: Option<&str>,
        photos: bool,
        above: Option<(Vec<vendetta_agents::agents::teams::Listed>, bool)>,
        save: impl FnOnce(&mut Self, &str) -> Result<bool>,
    ) -> Result<bool> {
        let above = above
            .as_ref()
            .map(|(listed, muted)| (listed.as_slice(), *muted));
        let request = request_of(task, photos);
        let brief = vendetta_agents::agents::teams::brief(project, members, request, above);
        let before = self.naming.replace(naming_of(task));
        let saved = self.as_own(Own::ManagerBrief, |control| save(control, &brief));
        self.naming = before;
        saved
    }

    /// Notes that the agent `id` was given `text`, when that is a new manager's brief.
    pub(super) fn note_briefed(
        &mut self,
        id: &str,
        origin: &vendetta_agents::agents::prompts::Origin,
        text: &str,
    ) {
        if *origin != Own::ManagerBrief.origin() {
            return;
        }
        let Ok((conversation, process)) = self.identity_keys(id) else {
            return;
        };
        let unnamed = vendetta_agents::agents::teams::request_in(text).is_none();
        let pair = [(process, conversation.clone())];
        let _ = vendetta_agents::agents::teams::update(|teams| {
            // Its team is kept under its process until its conversation shows.
            teams.rename(&pair);
            teams.mark_briefed(&conversation);
            teams.set_unnamed(&conversation, unnamed);
            Ok(())
        });
    }

    /// A new manager's brief as its team stands now, sent once; marked
    /// briefed once it went.
    pub(super) fn send_brief(
        &mut self,
        key: &str,
        project: &str,
        members: &[String],
        task: Option<&str>,
        images: &[vendetta_media::Image],
    ) -> std::result::Result<(), String> {
        let above = self.above(key);
        let request = request_of(task, !images.is_empty());
        let brief = self.listed(members).map(|listed| {
            vendetta_agents::agents::teams::brief(
                project,
                &listed,
                request,
                above
                    .as_ref()
                    .map(|(listed, muted)| (listed.as_slice(), *muted)),
            )
        });
        let told = brief
            .map_err(|error| format!("{error:#}"))
            .and_then(|brief| self.brief(key, &brief, task, images).map_or(Ok(()), Err));
        if told.is_ok() {
            // With no words, the owner's first prompt names it.
            let unnamed = task.is_none_or(|task| vendetta_media::said(task).trim().is_empty());
            let _ = vendetta_agents::agents::teams::update(|teams| {
                teams.mark_briefed(key);
                teams.set_unnamed(key, unnamed);
                Ok(())
            });
        }
        told
    }

    /// Sends a new manager its brief once it takes input, on a thread of its
    /// own, as `create_agent` returns: held in memory while its process
    /// runs, the team followed to the conversation the pane shows, the brief
    /// written as the team stands when it goes. One that exits first, or
    /// refuses it, gets a note saying it was not sent.
    fn hold_brief(&mut self, mut brief: HeldBrief, hold: Ended) {
        let terminals = self.terminals.clone();
        let spawned = vendetta_instance::Builder::new()
            .name("held-brief".into())
            .spawn(move || {
                let mut control = Control::new(terminals);
                let why = loop {
                    if process_gone(&brief.started).is_ok_and(|(gone, _)| gone) {
                        let why = "The manager exited before it took input";
                        return not_sent(&brief.key, "brief", why);
                    }
                    let at = (brief.at.0.as_str(), brief.at.1.as_str());
                    let (key, ready) =
                        control.await_input(at, &brief.key, "manager", Duration::ZERO);
                    hold.rekey(&key);
                    brief.key = key;
                    if ready.is_err() {
                        thread::sleep(HELD_CHECK);
                        continue;
                    }
                    match control.send_brief(
                        &brief.key,
                        &brief.project,
                        &brief.members,
                        brief.task.as_deref(),
                        &[],
                    ) {
                        Ok(()) => return,
                        Err(why) => break why,
                    }
                };
                may_not_have_arrived(&brief.key, "brief", &why);
            });
        if let Err(error) = spawned {
            eprintln!("A new manager's brief was not held: {error}");
        }
    }

    /// A control of the worker's own that sends as this caller does. Asked for
    /// before an agent is launched: the caller may be gone, its origin no longer
    /// known, by the time the agent takes its first message.
    pub(super) fn sending_first(&mut self) -> Result<Self> {
        let mut control = Control::new(self.terminals.clone()).local_only();
        control.sending_as = Some(self.prompt_origin(None)?);
        control.as_written = self.already_written();
        control.prompts = self.prompts.clone();
        // The owner's command that opens a panel ran: it is closed for them, and told as sent.
        // Only for what the owner wrote themselves, as for any other message.
        if super::conversation::prompts::owners_own(self, "send_message", None)? {
            control = control.owner(vendetta_agents::agents::owner::Owner::Always);
        }
        Ok(control)
    }

    /// [`Self::first_prompt`] for one saved under `chat`, its conversation's id: the inbox gives it,
    /// and has it still when this ends its wait.
    pub(super) fn saved_first(
        &mut self,
        receipt: &vendetta_agents::terminals::terminal::LaunchReceipt,
        started: &str,
        provider: &str,
        chat: &str,
    ) -> (String, Handoff) {
        let conversation = vendetta_protocol::conversation_key("", provider, 0, "", chat);
        super::conversation::inbox::soon(&conversation);
        let wait = vendetta_protocol::deadline("FIRST_PROMPT", FIRST_PROMPT_WAIT);
        let went = super::conversation::inbox::first_went(chat, started, wait);
        let (server, pane) = launch_pane(receipt);
        // Its team follows it to its conversation.
        let (key, _) = self.await_input((&server, &pane), started, "agent", Duration::ZERO);
        (key, went)
    }

    /// Waits for an agent just launched to take input, then sends it its
    /// first prompt once, through `send_message`'s guards, from its creator's
    /// [`Self::sending_first`]. One still starting when the wait ends, its process
    /// running, has it held and sent once it takes input (`hold_first`).
    /// Its conversation key, and what became of the prompt, noted in its chat
    /// when it was not sent. Never sent twice.
    pub(super) fn first_prompt(
        mut self,
        receipt: &vendetta_agents::terminals::terminal::LaunchReceipt,
        started: &str,
        prompt: &str,
        provider: &str,
        images: Vec<vendetta_media::Image>,
    ) -> (String, Handoff) {
        let hold = Ended::begin(vendetta_agents::agents::held::Kind::Prompt, started);
        let wait = vendetta_protocol::deadline("FIRST_PROMPT", FIRST_PROMPT_WAIT);
        let (server, pane) = launch_pane(receipt);
        let (key, ready) = self.await_input((&server, &pane), started, "agent", wait);
        hold.rekey(&key);
        let id = match ready {
            Ok(id) => id,
            Err(reason) => {
                if process_gone(started).is_ok_and(|(gone, _)| !gone) {
                    let at = (server, pane);
                    self.hold_first(started, key.clone(), at, prompt, images, hold);
                    return (key, Handoff::Held);
                }
                not_sent(&key, "first message", &reason);
                return (
                    key,
                    Handoff::NotSent(format!(
                        "{}; the first message was not sent",
                        unended(&reason)
                    )),
                );
            }
        };
        let first = First {
            text: prompt,
            images: &images,
            request: None,
        };
        match self.send_first(&id, provider, &first) {
            Ok(_) => (key, Handoff::Sent),
            Err(reason) => {
                may_not_have_arrived(&key, "first message", &reason);
                (key, Handoff::NotSent(reason))
            }
        }
    }

    /// Sends a new agent's first message, as this control does, once the
    /// agent takes input, on a thread of its own, as `create_agent` returns:
    /// held in memory while its process runs, through dialogs the owner
    /// answers in its terminal, never sent twice. One that exits first, or
    /// refuses it, gets a note saying so, under the last `conversation` it had.
    fn hold_first(
        mut self,
        started: &str,
        mut conversation: String,
        pane: (String, String),
        prompt: &str,
        images: Vec<vendetta_media::Image>,
        hold: Ended,
    ) {
        use vendetta_protocol::rpc::launch::FirstOutcome;
        let key = started.to_owned();
        let prompt = prompt.to_owned();
        let spawned = vendetta_instance::Builder::new()
            .name("first-prompt".into())
            .spawn(move || {
                let pane = Some((pane.0.as_str(), pane.1.as_str()));
                loop {
                    let first = First {
                        text: &prompt,
                        images: &images,
                        request: None,
                    };
                    let delivered = self.deliver_first(&key, pane, &first, false, Duration::ZERO);
                    if let Some(listed) = delivered.conversation_key {
                        hold.rekey(&listed);
                        conversation = listed;
                    }
                    let why = delivered.reason.as_deref().unwrap_or("It did not take it");
                    match delivered.outcome {
                        FirstOutcome::Sent | FirstOutcome::Ready => {}
                        FirstOutcome::Waiting | FirstOutcome::NeedsYou => {
                            thread::sleep(HELD_CHECK);
                            continue;
                        }
                        FirstOutcome::Gone => not_sent(&conversation, "first message", why),
                        FirstOutcome::Refused => {
                            may_not_have_arrived(&conversation, "first message", why);
                        }
                    }
                    return;
                }
            });
        if let Err(error) = spawned {
            eprintln!("A new agent's first message was not held: {error}");
        }
    }

    /// Sends a new agent its first message once, through `send_message`'s
    /// guards: photos natively where the provider takes images, else as
    /// private files the prompt names. A wrapper that runs its harness in its
    /// own place meanwhile moves the process to a new handle: refused as
    /// unavailable or stale, nothing typed, the message goes to that one.
    pub(super) fn send_first(
        &mut self,
        id: &str,
        provider: &str,
        first: &First<'_>,
    ) -> std::result::Result<Option<GivenRow>, String> {
        let text = workflows::with_preamble(self, id, first.text);
        let first = &First {
            text: &text,
            ..*first
        };
        let mut id = id.to_owned();
        for _ in 0..3 {
            match self.send_first_once(&id, provider, first) {
                // Refused before anything was typed: unavailable, or its handle stale.
                Err((reason, why))
                    if (json!(reason) == json!(InputBlockReason::Unavailable)
                        || reason == vendetta_agents::agents::listed::Stale.to_string())
                        && self.resolve(&id).is_err() =>
                {
                    match self.rehandled(&id) {
                        Some(next) => id = next,
                        None => return Err(why),
                    }
                }
                sent => return sent.map_err(|(_, why)| why),
            }
        }
        self.send_first_once(&id, provider, first)
            .map_err(|(_, why)| why)
    }

    /// The listed handle of the process `id` named, once its handle went
    /// stale (it runs another program).
    pub(super) fn rehandled(&mut self, id: &str) -> Option<String> {
        let (_, process) = self.identity_keys(id).ok()?;
        let listing = self.call("list_agents", json!({})).ok()?;
        listing["agents"]
            .as_array()?
            .iter()
            .find(|agent| agent["process_key"] == process.as_str())?["id"]
            .as_str()
            .filter(|next| *next != id)
            .map(str::to_owned)
    }

    /// One try; refused, the reason's code and what to say of it.
    pub(super) fn send_first_once(
        &mut self,
        id: &str,
        provider: &str,
        first: &First<'_>,
    ) -> std::result::Result<Option<GivenRow>, (String, String)> {
        let First {
            text: prompt,
            images,
            request,
        } = *first;
        let shows = || match self.agents.get(id) {
            Some(agent) => agent.can().native_images,
            None => vendetta_agents::agents::harness::capabilities(provider).native_images,
        };
        let sent = if images.is_empty() || shows() {
            if images.is_empty() {
                self.call(
                    "send_message",
                    json!({"id": id, "text": prompt, "require_idle": false, "request": request}),
                )
            } else {
                self.send_image(id, images, prompt, request)
            }
        } else {
            vendetta_people::people::sandboxes::inside::photo_prompt(images, prompt).and_then(
                |(prompt, files)| {
                    self.call(
                        "send_message",
                        json!({"id": id, "text": prompt, "files": files, "request": request}),
                    )
                },
            )
        };
        match sent {
            // Or saved: it goes from there.
            Ok(sent) if sent["submitted"] == true || sent["delivery"] == "waiting" => {
                Ok(serde_json::from_value(sent["row"].clone()).unwrap_or_default())
            }
            Ok(sent) => Err((
                sent["reason"].as_str().unwrap_or_default().to_owned(),
                InputBlockReason::told(&sent)
                    .unwrap_or("The agent did not take the first message")
                    .to_owned(),
            )),
            Err(error) => {
                let why = format!("{error:#}");
                Err((why.clone(), why))
            }
        }
    }

    /// The brief of a listed manager `create_agent {defer_prompt}` started,
    /// with its request; none for one briefed already, or no manager.
    fn brief_deferred(
        &mut self,
        agent: &Value,
        request: Option<&str>,
        images: &[vendetta_media::Image],
    ) -> Option<std::result::Result<(), String>> {
        let text = |field: &str| agent[field].as_str().unwrap_or_default().to_owned();
        let (process, conversation) = (text("process_key"), text("conversation_key"));
        let key = if conversation.is_empty() {
            process
        } else {
            // Its team is kept under its process until its conversation shows.
            let pair = [(process, conversation.clone())];
            let _ = vendetta_agents::agents::teams::update(|teams| Ok(teams.rename(&pair)));
            conversation
        };
        let teams = vendetta_agents::agents::teams::current();
        let team = teams.managers.get(&key).filter(|team| !team.briefed)?;
        Some(self.send_brief(&key, &text("project"), &team.members, request, images))
    }

    /// One bounded wait for an agent `create_agent {defer_prompt}` started
    /// to take input, found by its process or conversation key, or by its
    /// pane, then its first message sent once. A provider dialog waiting on
    /// the owner ends the wait at once; nothing is sent then. With `brief`,
    /// a manager not briefed yet gets its brief, the message its request.
    pub(in crate::control) fn deliver_first(
        &mut self,
        key: &str,
        pane: Option<(&str, &str)>,
        first: &First<'_>,
        brief: bool,
        wait: Duration,
    ) -> vendetta_protocol::rpc::launch::Delivered {
        use vendetta_protocol::rpc::launch::{Delivered, FirstOutcome};
        let deadline = Instant::now() + wait;
        let mut conversation = None;
        let mut reason = "The agent has not started yet".to_owned();
        let done = |outcome, reason: Option<String>, conversation: Option<String>| Delivered {
            outcome,
            reason,
            conversation_key: conversation,
            row: None,
        };
        // One saved under its conversation's id goes from the inbox: only its end is told here.
        let mut saved = first.request.filter(|request| {
            let stands = super::conversation::inbox::first(request);
            !matches!(stands, Stands::Unknown)
        });
        if let Some(chat) = saved
            && let Ok(Some(message)) = inbox::find(chat)
        {
            super::conversation::inbox::soon(&message.conversation_key());
        }
        // Of one this sent into the inbox: its words are not sent again without its row.
        let mut gone: Option<&str> = None;
        loop {
            let found = self
                .call("list_agents", json!({}))
                .ok()
                .and_then(|listing| {
                    let agents = listing["agents"].as_array()?;
                    launched(agents, &[key], pane).cloned()
                });
            let stands = saved.map(super::conversation::inbox::first);
            let waits = matches!(stands, Some(Stands::Waits | Stands::Given(_)));
            match stands {
                Some(Stands::Unknown) if gone.is_some() => {
                    return done(FirstOutcome::Refused, gone.map(str::to_owned), conversation);
                }
                Some(Stands::Not(why)) => {
                    return done(FirstOutcome::Refused, Some(why), conversation);
                }
                Some(Stands::Went(row)) => {
                    return Delivered {
                        row: Some(row),
                        ..done(FirstOutcome::Sent, None, conversation)
                    };
                }
                Some(Stands::Given(row)) if Instant::now() >= deadline => {
                    return Delivered {
                        row: Some(row),
                        ..done(FirstOutcome::Sent, None, conversation)
                    };
                }
                _ => {}
            }
            match found {
                None => {
                    if process_gone(key).is_ok_and(|(gone, _)| gone) {
                        return done(
                            FirstOutcome::Gone,
                            Some("The agent exited before it took input".into()),
                            conversation,
                        );
                    }
                }
                Some(agent) => {
                    if let Some(key) = agent["conversation_key"]
                        .as_str()
                        .filter(|key| !key.is_empty())
                    {
                        conversation = Some(key.to_owned());
                    }
                    let id = agent["id"].as_str().unwrap_or_default().to_owned();
                    let named = may_take_input(&agent);
                    let status = (named && !id.is_empty())
                        .then(|| {
                            self.call(
                                "read_agent",
                                json!({"id": id, "lines": 1, "check_input": true}),
                            )
                            .ok()
                        })
                        .flatten();
                    if let Some(status) = status {
                        if status["input_ready"] == true && !waits {
                            let asked = Some(first.text).filter(|text| !text.is_empty());
                            if brief
                                && let Some(sent) = self.brief_deferred(&agent, asked, first.images)
                            {
                                return match sent {
                                    Ok(()) => done(FirstOutcome::Sent, None, conversation),
                                    Err(why) => {
                                        done(FirstOutcome::Refused, Some(why), conversation)
                                    }
                                };
                            }
                            let default;
                            let provider = match agent["provider"]
                                .as_str()
                                .and_then(vendetta_base::harnesses::id_of)
                            {
                                Some(provider) => provider,
                                None => {
                                    match vendetta_agents::agents::harnesses::default_provider() {
                                        Ok(provider) => {
                                            default = provider;
                                            &default
                                        }
                                        Err(why) => {
                                            let why = format!("{why:#}");
                                            return done(
                                                FirstOutcome::Refused,
                                                Some(why),
                                                conversation,
                                            );
                                        }
                                    }
                                }
                            };
                            if first.text.is_empty() && first.images.is_empty() {
                                return done(FirstOutcome::Ready, None, conversation);
                            }
                            let sent = self.send_first(&id, provider, first);
                            // Saved by that: it goes from there.
                            if let (Ok(_), Some(request)) = (&sent, first.request)
                                && self
                                    .agents
                                    .get(&id)
                                    .is_some_and(|agent| inbox::saves(agent.can()))
                                && matches!(
                                    super::conversation::inbox::first(request),
                                    Stands::Waits
                                )
                            {
                                saved = Some(request);
                                gone = Some("It was deleted before it went");
                                continue;
                            }
                            return match sent {
                                Ok(row) => Delivered {
                                    row,
                                    ..done(FirstOutcome::Sent, None, conversation)
                                },
                                Err(why) => {
                                    if let Some(request) = first.request {
                                        vendetta_agents::agents::message_log::give_up(request);
                                    }
                                    done(FirstOutcome::Refused, Some(why), conversation)
                                }
                            };
                        }
                        match status["input_blocked_reason"].as_str() {
                            Some("approval") => {
                                return done(
                                    FirstOutcome::NeedsYou,
                                    Some(
                                        "A dialog in its terminal waits for you, such as trusting this folder."
                                            .into(),
                                    ),
                                    conversation,
                                );
                            }
                            Some("question_pending") => {
                                return done(
                                    FirstOutcome::NeedsYou,
                                    Some(
                                        "A question in its terminal waits for your answer.".into(),
                                    ),
                                    conversation,
                                );
                            }
                            other => {
                                reason = not_ready("agent", &json!(other));
                            }
                        }
                    }
                }
            }
            // A stop ends the wait as its deadline does.
            if Instant::now() >= deadline || crate::control::server::stopping() {
                return done(FirstOutcome::Waiting, Some(reason), conversation);
            }
            thread::sleep(vendetta_protocol::scaled(Duration::from_millis(200)));
        }
    }
}
