//! Caller authorization, owner gates, prompt origin attribution, and process ancestry.

use super::{
    Context, Control, HashMap, Owner, Refusal, Result, bail, conversation_key, discovery, ensure,
};
use serde_json::{Value, json};

pub(crate) fn decode_image(mime_type: &str, data: &str) -> Result<vendetta_media::Image> {
    let decoded = vendetta_media::Image::from_bytes(base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        data,
    )?)?;
    ensure!(
        decoded.mime() == mime_type,
        "Image type does not match its bytes"
    );
    Ok(decoded)
}

/// Who may say they sent a prompt in the owner's place, and what they may
/// call themselves: a schedule or dictation, a short single-line name.
pub(super) fn claimed_origin(origin: &vendetta_agents::agents::prompts::Origin) -> Result<()> {
    use vendetta_agents::agents::prompts::OriginKind;
    ensure!(
        matches!(origin.kind, OriginKind::Schedule | OriginKind::Dictation)
            && origin.conversation_key.is_none()
            && origin
                .name
                .as_ref()
                .is_none_or(|name| name.len() <= 256 && !name.chars().any(char::is_control)),
        "A prompt's origin is a schedule or dictation, with a short name"
    );
    Ok(())
}

/// `pid` and its ancestors up to init, as a process table holds them, read
/// now: the few reads a walk up from a caller needs, not the whole table
/// (~2,300 opens on the owner's host). Above a server that agents' terminals
/// share stands the one whose conversation the caller runs for.
pub(crate) fn ancestors(pid: u32) -> HashMap<u32, (u32, String)> {
    let mut chain = HashMap::new();
    let mut current = pid;
    let mut below = Vec::new();
    for _ in 0..128 {
        let Some((mut parent, name)) = vendetta_protocol_rt::process::info(current) else {
            break;
        };
        if let Some(client) = discovery::above_server(current, &name, &below) {
            parent = client;
        }
        below.push(current);
        chain.insert(current, (parent, name));
        if parent == 0 || parent == current {
            break;
        }
        current = parent;
    }
    chain
}

/// Who makes a call, as every method that treats agents and the owner apart asks.
pub(crate) enum CalledBy {
    /// A listed agent, by its conversation.
    Agent(String),
    /// An agent this worker does not list.
    Unlisted(Refusal),
    Owner,
    /// No agent, and not the owner as its rules say: a script, a timer, this worker.
    Other(Refusal),
}

impl Control {
    /// Who makes this call; an error while a worker just started cannot tell, and for
    /// a process that has ended.
    pub(crate) fn called_by(&mut self) -> Result<CalledBy> {
        if let Some(named) = &self.named_caller {
            let key = named["conversation_key"].as_str().unwrap_or_default();
            return Ok(CalledBy::Agent(key.to_owned()));
        }
        self.run_by()
    }

    /// Runs `call`, a create or delete, for the agent `caller` names when no
    /// agent runs it: a script an agent started detached, whose process has
    /// left the agent's. An agent's own process is that agent's, whatever it
    /// names. A caller no listing or history has is refused, so nothing starts
    /// outside the team it was meant for.
    pub(super) fn called_for<T>(
        &mut self,
        caller: &str,
        call: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if matches!(self.run_by()?, CalledBy::Agent(_) | CalledBy::Unlisted(_)) {
            return call(self);
        }
        let find = |live: &Value, history: &Value| {
            let entries = |listing: &Value, field: &str| {
                listing[field].as_array().cloned().unwrap_or_default()
            };
            crate::worker::origin::named(
                caller,
                &entries(live, "agents"),
                &entries(history, "entries"),
                false,
            )
            .cloned()
        };
        let live = self.call_host("list_agents", json!({}))?;
        let entry = match find(&live, &Value::Null) {
            Some(entry) => entry,
            None => {
                let history = self.call_host("list_history", json!({"limit": 2000}))?;
                find(&live, &history).with_context(|| {
                    format!(
                        "Unknown caller {caller}: VENDETTA_AGENT names no agent of this worker's"
                    )
                })?
            }
        };
        self.named_caller = Some(entry);
        let result = call(self);
        self.named_caller = None;
        result
    }

    /// Who runs this call's process, whatever agent the call names.
    fn run_by(&mut self) -> Result<CalledBy> {
        let why = match self.owner_check() {
            Ok(()) => return Ok(CalledBy::Owner),
            Err(why @ (Refusal::Starting | Refusal::Gone)) => bail!("{why}"),
            Err(why) => why,
        };
        // Asked first: an agent listed after it is found below.
        let listed = crate::control::server::ensure_listed();
        let agent = self.running_agent();
        let key = agent
            .as_ref()
            .and_then(|agent| agent["conversation_key"].as_str());
        if let Some(key) = key.filter(|key| !key.is_empty()) {
            return Ok(CalledBy::Agent(key.to_owned()));
        }
        if !why.is_agent() {
            return Ok(CalledBy::Other(why));
        }
        listed?;
        Ok(CalledBy::Unlisted(why))
    }

    /// The owner, or the worker itself on an in-process control: what a
    /// change the worker also makes on its own needs from a socket peer.
    pub(crate) fn require_owner_or_worker(&self, name: &str) -> Result<()> {
        if self.peer.is_none() {
            return Ok(());
        }
        self.require_owner(name)
    }

    /// The owner, a supervised plugin, the schedule worker of this state
    /// directory (as its own record says), or this worker itself running a
    /// schedule's turn: what marks a quiet schedule's turn needs.
    pub(crate) fn require_scheduler_or_owner(&self, name: &str) -> Result<()> {
        // Another worker, over the coordinator's link, is never either: every
        // link has the owner's rights here, and this keeps a turn quiet.
        ensure!(
            !self.coordinator_link,
            "owner_only: {name} is not for another worker"
        );
        if self.schedule_runs() {
            return Ok(());
        }
        self.require_owner_or_worker(name)
    }

    /// Whether a schedule's run calls: the schedule worker, or this worker
    /// running one, a socket peer with its own PID. A link carries that PID
    /// too, but is the owner's.
    pub(crate) fn schedule_runs(&self) -> bool {
        self.scheduler_caller()
            || self.peer == Some(std::process::id()) && !self.sandbox_link && !self.coordinator_link
    }

    /// The owner, and over the coordinator's link only a worker the owner's:
    /// every link has the owner's rights here, so who is behind it is asked.
    pub(crate) fn require_linked_owner(&self, name: &str) -> Result<()> {
        if self.is_coordinator_link() {
            ensure!(
                self.is_linked_owner(),
                "owner_only: {name} is only for the owner's workers"
            );
            return Ok(());
        }
        self.require_owner(name)
    }

    /// The worker's own control, in process: no socket peer calls through it.
    pub(crate) fn worker_caller(&self) -> bool {
        self.peer.is_none()
    }

    pub(crate) fn supervised_caller(&self) -> bool {
        self.supervised.as_ref().is_some_and(|check| check())
    }

    /// Whether an agent makes this call: a socket peer no supervised plugin
    /// is, that a listed agent runs. Refused as the owner does not make one.
    pub(crate) fn agent_caller(&mut self) -> Result<bool> {
        Ok(self.peer.is_some() && self.launcher()?.is_some())
    }

    /// Let plugin processes supervised by this worker use the plugin-only
    /// methods. The control server supplies a check of the kernel-verified peer
    /// that runs on every call, so a recycled pid is never trusted.
    pub(crate) fn supervised(
        mut self,
        check: impl Fn() -> bool + std::marker::Send + Sync + 'static,
    ) -> Self {
        self.supervised = Some(std::sync::Arc::new(check));
        self
    }

    /// Which supervised callers relay the owner's own decisions, checked
    /// on every call as `supervised` is.
    pub(crate) fn relays_owner(
        mut self,
        check: impl Fn() -> bool + std::marker::Send + Sync + 'static,
    ) -> Self {
        self.relays_owner = Some(std::sync::Arc::new(check));
        self
    }

    /// Who the owner is on this control: always (a link that checked
    /// already), or as its connection's gate decides.
    pub(crate) fn owner(mut self, owner: Owner) -> Self {
        self.owner = Some(owner);
        self
    }

    /// As the owner at their terminal: what this test process writes is not its worker's own.
    #[cfg(test)]
    pub(crate) fn by_owner(mut self) -> Self {
        self.saved_owners = Some(true);
        self.owner(Owner::Always)
    }

    /// A control that acts as the owner, for what the owner approved an
    /// agent's asking to run (`owner_run.rs`).
    pub(crate) fn as_owner(&self) -> Self {
        let owner = Self::new(self.terminals.clone()).owner(Owner::Always);
        match &self.prompts {
            Some(prompts) => owner.prompts(prompts.clone()),
            None => owner,
        }
    }

    /// The worker's manager relay: its prompts leave a quiet turn quiet.
    pub(crate) fn for_relay(mut self) -> Self {
        self.relay = true;
        self
    }

    /// The schedule that sent a prompt, when the caller is one that decides
    /// origins truly: the schedule worker, this worker running a schedule, or
    /// a sandbox's host. An agent's or another worker's claim is no one's.
    pub(super) fn schedule_sent(
        &self,
        args: &vendetta_protocol::rpc::conversation::SendMessage,
    ) -> Option<String> {
        if self.saved_owners.is_some() {
            return self.saved_schedule.clone();
        }
        let origin = args.origin.as_ref()?;
        let trusted = self.scheduler_caller()
            || self.sandbox_link
            || self.peer.is_none()
            || self.peer == Some(std::process::id()) && !self.coordinator_link
            || self.runs_schedule(origin);
        (trusted && origin.kind == vendetta_agents::agents::prompts::OriginKind::Schedule)
            .then(|| origin.name.clone())
            .flatten()
    }

    /// Whether `origin` names a schedule whose run is under way here: `vendetta schedule run-now`
    /// hands its prompt over from whoever's shell it was typed in, an agent's too.
    fn runs_schedule(&self, origin: &vendetta_agents::agents::prompts::Origin) -> bool {
        origin.kind == vendetta_agents::agents::prompts::OriginKind::Schedule
            && !self.coordinator_link
            && !self.sandbox_link
            && origin
                .name
                .as_deref()
                .is_some_and(vendetta_scheduler::is_under_way)
    }

    /// Someone other than the relay prompted this agent: its turn is not
    /// quiet, unless the prompt is its quiet schedule's own (`by_schedule`).
    pub(super) fn prompted(&self, id: &str, by_schedule: Option<&str>) {
        if !self.relay
            && let Ok((_, _, conversation, _)) = self.message_target(id)
        {
            vendetta_agents::agents::relay::prompted(&conversation, by_schedule);
        }
    }

    /// The process on the other end of a socket connection.
    pub(crate) fn peer(mut self, pid: u32) -> Self {
        self.peer = Some(pid);
        self
    }

    /// Track what becomes of the prompts `send_message` accepts.
    pub(crate) fn prompts(
        mut self,
        prompts: std::sync::Arc<std::sync::Mutex<vendetta_agents::agents::prompts::Prompts>>,
    ) -> Self {
        self.prompts = Some(prompts);
        self
    }

    /// The agent an accepted prompt went to.
    pub(super) fn prompt_target(
        &self,
        id: &str,
    ) -> Option<vendetta_agents::agents::prompts::Target> {
        let identity = self.agents.get(id)?;
        Some(vendetta_agents::agents::prompts::Target {
            boot: identity.boot.clone(),
            provider: identity.provider.clone(),
            pid: identity.pid,
            start: identity.start.clone(),
            session_id: identity.session_id.clone(),
            conversation_key: conversation_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            ),
        })
    }

    /// Records an accepted prompt and who sent it; one whose delivery is
    /// followed adds its id and delivery to its receipt. A control with no
    /// prompts of its own (the scheduler's) tells the worker who sent it.
    pub(super) fn track_prompt(
        &self,
        receipt: &mut vendetta_protocol::rpc::conversation::Sent,
        sent: Option<(
            vendetta_agents::agents::prompts::Target,
            vendetta_agents::agents::prompts::Origin,
        )>,
        text: &str,
        delivery: vendetta_agents::agents::prompts::Delivery,
        watch: Option<vendetta_agents::agents::prompts::Watch>,
    ) {
        let Some((target, origin)) = sent else {
            return;
        };
        // One of the inbox is followed there, under its request.
        if self.saved_owners.is_some() {
            receipt.delivery = Some(delivery);
            return;
        }
        let Some(prompts) = &self.prompts else {
            if origin.kind != vendetta_agents::agents::prompts::OriginKind::Owner {
                vendetta_agents::agents::prompts::record_elsewhere(
                    &target.conversation_key,
                    text,
                    &origin,
                );
            }
            return;
        };
        let followed =
            delivery != vendetta_agents::agents::prompts::Delivery::Waiting || watch.is_some();
        let mut prompts = prompts.lock().unwrap();
        let mut id = prompts.track(
            target,
            followed.then_some(delivery),
            watch,
            origin,
            text,
            chrono::Utc::now().timestamp_millis(),
        );
        if let Some(given) = &self.given_as {
            prompts.goes_by(&id, given);
            id.clone_from(given);
        }
        drop(prompts);
        if followed {
            receipt.prompt = Some(id);
            receipt.delivery = Some(delivery);
        }
    }

    /// Who is sending a prompt: Vendetta in its own name, else an agent
    /// asking for itself, else the schedule or dictation the caller says it
    /// is, else the owner.
    pub(super) fn prompt_origin(
        &mut self,
        claimed: Option<vendetta_agents::agents::prompts::Origin>,
    ) -> Result<vendetta_agents::agents::prompts::Origin> {
        use vendetta_agents::agents::prompts::{Origin, OriginKind};
        if let Some(origin) = self.person.as_ref().or(self.sending_as.as_ref()) {
            return Ok(origin.clone());
        }
        // An in-process control's caller is the worker itself.
        let key = match self.peer.map(|_| self.called_by()).transpose()? {
            Some(CalledBy::Agent(_) | CalledBy::Unlisted(_))
                if claimed.as_ref().is_some_and(|by| self.runs_schedule(by)) =>
            {
                return Ok(claimed.unwrap_or_else(Origin::owner));
            }
            Some(CalledBy::Agent(key)) => Some(key),
            Some(CalledBy::Unlisted(_)) => None,
            _ => return Ok(claimed.unwrap_or_else(Origin::owner)),
        };
        let name = key.as_deref().and_then(|key| {
            let listing = self.call("list_agents", json!({})).ok()?;
            let mut agents = listing["agents"].as_array()?.iter();
            let title = agents.find(|agent| agent["conversation_key"] == key)?["title"].as_str()?;
            (!title.is_empty()).then(|| title.to_owned())
        });
        Ok(Origin {
            kind: OriginKind::Agent,
            conversation_key: key,
            name,
            via: None,
        })
    }

    /// The process asking: the socket peer, or this process when in-process.
    /// Guards against an agent controlling itself walk its ancestors.
    pub(super) fn caller(&self) -> u32 {
        self.peer.unwrap_or_else(std::process::id)
    }

    /// Supervised plugins and the owner (rules 1 and 2), or why not.
    pub(crate) fn owner_check(&self) -> Result<(), Refusal> {
        if self.supervised_caller() {
            return Ok(());
        }
        self.terminal_owner_check()
    }

    /// The owner's terminal alone (rules 1 and 2), no plugin let through:
    /// what reads every vault needs (docs/protocol.md, "Secrets").
    pub(crate) fn terminal_owner_check(&self) -> Result<(), Refusal> {
        match &self.owner {
            _ if self.for_agent => Err(Refusal::Elsewhere),
            Some(Owner::Always) => Ok(()),
            Some(Owner::Gate(gate)) => {
                // Asked first: a terminal found after it is known to the check.
                let listed = crate::control::server::ensure_listed();
                gate.owner(&self.terminals).map_err(|why| {
                    if listed.is_err() && why.is_unknown_host() {
                        gate.starting()
                    } else {
                        why
                    }
                })
            }
            None => Err(Refusal::Worker),
        }
    }

    /// Whether the owner's terminal, as [`Self::terminal_owner_check`] found it,
    /// is one that came in over ssh: an agent of another worker's may be who
    /// connected, and no ancestor of the caller here says so.
    pub(crate) fn over_ssh(&self) -> bool {
        match &self.owner {
            Some(Owner::Gate(gate)) => gate.over_ssh(&self.terminals),
            Some(Owner::Always) | None => false,
        }
    }

    /// Supervised plugins and callers no agent of this worker's runs (rule 1
    /// alone), or why not: what reads and desktop focus need.
    pub(crate) fn not_agent_check(&self) -> Result<(), Refusal> {
        if self.supervised_caller() {
            return Ok(());
        }
        match &self.owner {
            _ if self.for_agent => Err(Refusal::Elsewhere),
            Some(Owner::Always) => Ok(()),
            Some(Owner::Gate(gate)) => gate.not_agent(),
            None => Err(Refusal::Worker),
        }
    }

    /// The schedule worker of this state directory, as its own record says,
    /// run by no agent: it records who sent the prompts it submits.
    pub(crate) fn scheduler_caller(&self) -> bool {
        matches!(&self.owner, Some(Owner::Gate(gate)) if gate.not_agent().is_ok() && gate.scheduler())
    }

    /// Whether the owner calls; an error while that is not known.
    pub(crate) fn is_owner(&self) -> Result<bool> {
        match self.owner_check() {
            Err(why @ Refusal::Starting) => Err(anyhow::anyhow!("{why}")),
            checked => Ok(checked.is_ok()),
        }
    }

    /// Whether this call was refused because the worker does not know its agents yet
    /// ([`Refusal::Starting`]): its error is answered as that.
    pub(crate) fn take_starting(&self) -> bool {
        matches!(&self.owner, Some(Owner::Gate(gate)) if gate.take_starting())
    }

    /// [`Self::terminal_owner_check`], refused `owner_only:` as [`Self::require_owner`] is.
    pub(crate) fn require_terminal_owner(&self, name: &str) -> Result<()> {
        self.terminal_owner_check().map_err(|why| {
            anyhow::anyhow!("owner_only: {name} is only for the owner, at their terminal: {why}")
        })
    }

    /// The owner at their terminal, and never a supervised plugin, whatever
    /// it relays.
    pub(crate) fn require_terminal_owner_alone(&self, name: &str) -> Result<()> {
        ensure!(
            !self.supervised_caller(),
            "owner_only: {name} is only for the owner, at their terminal: not a plugin"
        );
        self.require_terminal_owner(name)
    }

    pub(crate) fn require_owner(&self, name: &str) -> Result<()> {
        self.owner_check().map_err(|why| {
            anyhow::anyhow!(
                "owner_only: {name} is only for the owner and plugins this worker supervises: {why}"
            )
        })
    }

    /// The owner deciding: at their terminal, or through a plugin that relays
    /// their decisions (the app, Telegram, Discord); any other supervised
    /// plugin is refused, so one an agent adds can't decide for them.
    pub(crate) fn require_owner_decision(&self, name: &str) -> Result<()> {
        if self.supervised_caller() {
            ensure!(
                self.relays_owner.as_ref().is_some_and(|check| check()),
                "owner_only: {name} is the owner's: decide it in the Vendetta app or at your terminal"
            );
            return Ok(());
        }
        self.require_owner(name)
    }

    /// The owner deciding, as [`Self::require_owner_decision`], or an agent
    /// of this worker's calling `name` in their place, as `[owner]
    /// agents_may` lets it once confirmed: told in the log and its chat.
    pub(crate) fn require_owner_or_delegated(&mut self, name: &str) -> Result<()> {
        let refused = match self.require_owner_decision(name) {
            Ok(()) => return Ok(()),
            Err(refused) => refused,
        };
        if self.delegated(name)? {
            return Ok(());
        }
        Err(refused)
    }

    /// Whether the caller is an agent the owner lets call `name` in their
    /// place; when it is, the call is logged and noted in its chat.
    pub(crate) fn delegated(&mut self, name: &str) -> Result<bool> {
        if !crate::control::delegated::allows(name) {
            return Ok(false);
        }
        // The worker it comes from lets its agent too, and tells its chat.
        if self.for_agent {
            eprintln!(
                "Owner: an agent of another worker called {name} in the owner's place, as [owner] agents_may lets it"
            );
            return Ok(true);
        }
        let CalledBy::Agent(key) = self.called_by()? else {
            return Ok(false);
        };
        let agent = self.calling_agent().unwrap_or_default();
        let title = agent["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or("an agent");
        eprintln!(
            "Owner: {title} ({key}) called {name} in the owner's place, as [owner] agents_may lets it"
        );
        vendetta_agents::agents::annotations::worker_note(
            &key,
            &format!("Called {name} in your place, as [owner] agents_may lets agents"),
        );
        Ok(true)
    }

    pub(crate) fn require_not_agent(&self, name: &str) -> Result<()> {
        self.not_agent_check()
            .map_err(|why| anyhow::anyhow!("{name} is not for agents: {why}"))
    }

    /// Whether an owner's call is theirs to the letter: not one a supervised
    /// plugin makes that does not relay their decisions.
    pub(crate) fn decides_for_owner(&self) -> bool {
        !self.supervised_caller() || self.relays_owner.as_ref().is_some_and(|check| check())
    }

    /// Whether a create may go on with the chat whose id it names: the owner's, this worker's own,
    /// and one another computer or a sandbox's host relays, which asked its own caller.
    pub(crate) fn goes_on_with_a_chat(&mut self) -> Result<bool> {
        let owners =
            self.prompt_origin(None)?.kind == vendetta_agents::agents::prompts::OriginKind::Owner;
        Ok(owners
            && (self.worker_caller()
                || self.relays_decided_origins()
                || self.require_owner_decision("create_agent").is_ok()))
    }

    /// A kept conversation is deleted only by the owner: at their terminal,
    /// or through a plugin that relays their decisions (the app, Telegram,
    /// Discord). Any other supervised plugin is refused, and `unless_kept` what a
    /// sandbox's host asks for one.
    pub(super) fn require_kept_deletion(
        &self,
        name: &str,
        plan: &vendetta_agents::agents::deletion::Deletion,
        unless_kept: bool,
    ) -> Result<()> {
        let owner = self.decides_for_owner();
        if owner && !unless_kept || !vendetta_agents::agents::deletion::holds_kept(plan)? {
            return Ok(());
        }
        ensure!(!owner, vendetta_agents::agents::deletion::NowKept);
        bail!(
            "owner_only: {name}: the owner keeps this conversation; only they delete it, \
             from the chooser or the Vendetta app, Telegram, or Discord"
        );
    }

    pub(crate) fn require_supervised(&self, name: &str) -> Result<()> {
        ensure!(
            self.supervised.as_ref().is_some_and(|check| check()),
            "{name} is only available to plugins supervised by this worker"
        );
        Ok(())
    }

    /// The conversation of the agent calling, as the nearest agent among
    /// the caller's ancestors: the agent whose command asks.
    /// `None` only when no agent does; one not listed is refused.
    pub(crate) fn launcher(&mut self) -> Result<Option<String>> {
        match self.called_by()? {
            CalledBy::Agent(key) => Ok(Some(key)),
            CalledBy::Unlisted(why) => bail!("Vendetta does not list the agent that calls: {why}"),
            CalledBy::Owner | CalledBy::Other(_) => Ok(None),
        }
    }

    /// The calling agent's `list_agents` entry: the one that runs the call,
    /// else the one it names ([`Self::called_for`]).
    pub(crate) fn calling_agent(&mut self) -> Option<Value> {
        self.running_agent().or_else(|| self.named_caller.clone())
    }

    /// The `list_agents` entry of the agent that runs this call.
    /// A caller newer than the scan the listing reused, such as an agent that
    /// calls as it starts, is looked for once more in a fresh scan.
    fn running_agent(&mut self) -> Option<Value> {
        let caller = self.caller();
        let chain = ancestors(caller);
        let find = |listing: &Value| {
            crate::worker::alerts::caller_entry(
                caller,
                &chain,
                listing["agents"].as_array()?,
                discovery::process_start,
            )
            .cloned()
        };
        let listing = self.call("list_agents", json!({})).ok()?;
        if let Some(entry) = find(&listing) {
            return Some(entry);
        }
        let scanned = self.scanned_processes()?;
        let parent =
            |table: &HashMap<u32, (u32, String)>| table.get(&caller).map(|(parent, _)| *parent);
        if parent(&scanned) == parent(&chain) {
            return None;
        }
        self.forget_scan();
        let listing = self.call("list_agents", json!({})).ok()?;
        find(&listing)
    }

    /// The `list_agents` entry whose conversation or process key is `key`:
    /// from the recent scan, else once more from a fresh one, as
    /// [`Self::calling_agent`] looks for an agent that calls as it starts.
    pub(crate) fn known_agent(&mut self, key: &str) -> Option<Value> {
        if key.is_empty() {
            return None;
        }
        let find = |listing: &Value| {
            listing["agents"]
                .as_array()?
                .iter()
                .find(|entry| {
                    entry["conversation_key"].as_str() == Some(key)
                        || entry["process_key"].as_str() == Some(key)
                })
                .cloned()
        };
        if let Some(entry) = self
            .call("list_agents", json!({}))
            .ok()
            .as_ref()
            .and_then(find)
        {
            return Some(entry);
        }
        self.forget_scan();
        let listing = self.call("list_agents", json!({})).ok()?;
        find(&listing)
    }
}
