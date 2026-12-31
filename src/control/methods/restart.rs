//! `restart_agent`: an agent's exact process stopped and its conversation
//! resumed where its launch placed it, on the harness build a launch starts
//! now; the prompts its bridge held, and after a refused login the prompt that
//! failed, sent again once it takes input.

use super::conversation::inbox;
use super::*;
use vendetta_agents::agents::handle::{BY_HAND, NO_LAUNCH, RestartBy};
use vendetta_agents::agents::launch::{Switch, Switched};
use vendetta_agents::agents::logins::{self, Taken};
use vendetta_agents::agents::{master_start, stopping};
use vendetta_harness::wire::Process;
use vendetta_protocol::rpc::agents::{EndedBy, RestartAgent, Restarted};
use vendetta_protocol::rpc::launch::LoginPick;
use vendetta_protocol::rpc::projects::{HOST, refusals};

pub(super) const METHODS: &[Method] = &[("restart_agent", restart_agent)];

fn restart_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: RestartAgent = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(control.restart(
        &args.id,
        RestartBy::Owner { force: args.force },
        Change {
            headless: args.headless,
            login: args.login,
        },
    )?)?)
}

/// What a restart changes of how the agent runs; what is absent stays.
#[derive(Clone, Copy, Default)]
pub(crate) struct Change {
    /// Without a terminal, or in one.
    pub(crate) headless: Option<bool>,
    /// The login it goes on with.
    pub(crate) login: Option<LoginPick>,
}

/// Why nothing was restarted, as a receipt: `reason` starts with a code.
fn refused(id: &str, reason: &str) -> Restarted {
    Restarted {
        id: id.to_owned(),
        restarted: false,
        rejected: true,
        reason: Some(reason.to_owned()),
        ..Restarted::default()
    }
}

/// How long the newest turn of an agent of unknown state has been over before
/// it counts as at rest; `VENDETTA_TEST_UNKNOWN_QUIET_MS` in a test.
const UNKNOWN_QUIET: Duration = Duration::from_secs(60);

pub(crate) const GONE: &str = "gone: It is no longer running; nothing was restarted.";
pub(crate) const BUSY: &str = "busy: It is in a turn, or a question or approval is open; \
     nothing was restarted. Force restarts it anyway.";
/// As [`BUSY`], of an agent whose state is unknown: the same code, so that Force
/// is offered.
const MAYBE_BUSY: &str = "busy: What it is doing is not known, so a turn, a question or an \
     approval may be open; nothing was restarted. Force restarts it anyway.";
/// As [`BUSY`], where something goes on behind it.
const GOES_ON: &str = "busy: Something it started runs in the background, or wakes it later; \
     nothing was restarted. Force restarts it anyway.";

impl Control {
    /// Restarts agent `id` for who asks ([`RestartBy`]), as it ran but for `change`.
    pub(crate) fn restart(&mut self, id: &str, by: RestartBy, change: Change) -> Result<Restarted> {
        let headless = change.headless;
        let force = by == RestartBy::Owner { force: true };
        let owners = matches!(by, RestartBy::Owner { .. });
        let repairs = matches!(by, RestartBy::Repair { .. });
        let failed_since = match by {
            RestartBy::Repair { failed_since } => failed_since,
            _ => None,
        };
        let stopped_first = || refused(id, "stopped: It is being stopped; nothing was restarted.");
        let Ok((pane, agent)) = self.controllable(id) else {
            return Ok(refused(id, GONE));
        };
        let identity = self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .clone();
        let capabilities = vendetta_agents::agents::harness::of(&agent);
        if identity.executable.as_os_str().is_empty()
            || agent.session_id.is_empty()
            || !capabilities.transcripts
        {
            return Ok(refused(
                id,
                "unsupported: Its conversation cannot be resumed; nothing was restarted.",
            ));
        }
        let master = match &pane {
            Some(pane) => master_start::is_master(
                master_start::project(self.terminals.socket())?,
                pane.project(),
                &agent.cwd,
            ),
            None => false,
        };
        if master && let Some(why) = self.master_stays(owners, change, &agent)? {
            return Ok(refused(
                id,
                &format!("master: {why}; nothing was restarted."),
            ));
        }
        if repairs
            && !agent.headless
            && !pane
                .as_ref()
                .is_some_and(|pane| pane.managed_project.is_some())
        {
            return Ok(refused(
                id,
                &format!("{BY_HAND} Someone started it in a terminal; nothing was restarted."),
            ));
        }
        if let Some(to) = headless
            && to == agent.headless
        {
            return Ok(refused(
                id,
                if to {
                    "already: It runs without a terminal already; nothing was restarted."
                } else {
                    "already: It runs in a terminal already; nothing was restarted."
                },
            ));
        }
        if !force && let Some(why) = self.at_work(id, pane.as_ref(), &agent, &identity.start) {
            return Ok(refused(id, why));
        }
        if let Some(why) = headless.and_then(|to| self.unswitchable(id, to, force, &agent, &pane)) {
            return Ok(refused(id, &why));
        }
        let login = match change.login {
            None => None,
            Some(pick) => match self.login_change(id, pick, &agent) {
                Ok(taken) => Some(taken),
                Err(why) => return Ok(refused(id, &format!("{why:#}; nothing was restarted."))),
            },
        };
        // What its resume reads: the exact conversation, durably recorded.
        let panes: Vec<Pane> = pane.iter().cloned().collect();
        let unplaced: Vec<_> = self
            .unplaced
            .iter()
            .filter(|found| pane.is_none() && found.agent.pid == agent.pid)
            .cloned()
            .collect();
        let mut entry = history::live_entries(&panes, &unplaced)
            .into_iter()
            .find(|entry| entry.pid == agent.pid)
            .context("missing exact history identity")?;
        let hint = history::session_file(
            &identity.boot,
            identity.provider.as_str(),
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let Some(file) = vendetta_agents::agents::harness::resolve_session_file(
            &agent.provider,
            &agent.session_id,
            hint.as_deref(),
        )?
        else {
            return Ok(refused(
                id,
                "unsupported: Its conversation has no transcript yet; nothing was restarted.",
            ));
        };
        entry.session_file = file.to_str().context("non-UTF8 transcript")?.into();
        vendetta_agents::agents::harness::at_home(&mut entry)?;
        if let Some(provider) = vendetta_base::harnesses::id_of(&entry.provider) {
            vendetta_agents::agents::harnesses::verify_resume(
                provider,
                &entry.session_id,
                &entry.session_file,
                &entry.cwd,
            )?;
        }
        // Either way it resumes on the program configured now: one that does
        // not start here stops nothing.
        if let Err(error) = vendetta_agents::agents::harnesses::program(
            &entry.provider,
            std::path::Path::new(&entry.cwd),
        ) {
            return Ok(refused(
                id,
                &format!(
                    "unsupported: Its program can't be started, so nothing was restarted: {error:#}"
                ),
            ));
        }
        // Vendetta's launch is kept for the resume; another resumes as its
        // harness's program resumes a conversation.
        let launch = self.terminals.validate_idle_restore(
            &entry,
            identity.pane_pid,
            &identity.pane_start,
            true,
        );
        if repairs && launch.is_err() {
            return Ok(refused(
                id,
                &format!("{NO_LAUNCH} It can't be started as it was; nothing was restarted."),
            ));
        }
        if headless == Some(true)
            && let Err(error) = vendetta_agents::agents::launch::check_headless(&entry)
        {
            return Ok(refused(
                id,
                &format!("unsupported: {error:#}. Nothing was restarted."),
            ));
        }
        history::save_before_idle_stop(&entry)?;
        let process = match AgentProcess::pin(agent.pid) {
            Ok(process) => process,
            Err(_) => return Ok(refused(id, GONE)),
        };
        let (conversation, process_key) = self.identity_keys(id)?;
        let _claim = inbox::Claim::of_restart(&conversation);
        // The pidfd pins a process: check it is still the one listed, and that no message
        // given until the claim began a turn.
        let Ok((pane, agent)) = self.controllable(id) else {
            return Ok(refused(id, GONE));
        };
        if !force && let Some(why) = self.at_work(id, pane.as_ref(), &agent, &identity.start) {
            return Ok(refused(id, why));
        }
        if !owners
            && (stopping::since(&process_key).is_some()
                || stopping::ended(&process_key) == Some(EndedBy::Stopped))
        {
            return Ok(stopped_first());
        }
        let (resend, waiting) = match self.withdraw_for_restart(id, failed_since) {
            Ok(withdrawn) => withdrawn,
            Err(error) => {
                return Ok(refused(
                    id,
                    &format!(
                        "unsupported: A message it holds can't be saved, so nothing was restarted: {error:#}"
                    ),
                ));
            }
        };
        let keys = [conversation.as_str(), process_key.as_str()];
        // A declared agent is paused while it stops, so its project file's
        // reconciler starts none beside the resume.
        let declared = vendetta_agents::agents::bindings::declared_here(keys[0], keys[1]);
        let paused = if declared {
            vendetta_agents::agents::bindings::pause(&keys)?
        } else {
            Vec::new()
        };
        let stopped = Process {
            pid: agent.pid,
            start: identity.start.clone(),
        };
        let idle = matches!(agent.state, State::Idle | State::Input | State::Limited)
            && agent.background.is_none();
        let ended = stopping::begin(keys[1], agent.provider.as_str(), &stopped, &*self.terminals);
        let continues = ended.and_then(|ended| ended.continues(idle));
        let before = stopping::ended(keys[1]);
        if owners {
            stopping::set_ended(keys[1], Some(EndedBy::Restarted));
        } else if !stopping::restarts(keys[1]) {
            return Ok(stopped_first());
        }
        let to = Switch { headless, login };
        let switched = (to.headless.is_some() || to.login.is_some())
            .then(|| vendetta_agents::agents::launch::switch(&entry, &to))
            .transpose();
        let terminated = switched.and_then(|switched| match process.terminate() {
            Ok(()) => Ok(switched),
            Err(error) => {
                if let Some(switched) = &switched {
                    let _ = switched.undo(&entry);
                }
                Err(error)
            }
        });
        let switched = match terminated {
            Ok(switched) => switched,
            Err(error) => {
                stopping::forget(keys[1]);
                stopping::set_ended(keys[1], before);
                let _ = vendetta_agents::agents::bindings::unpause(
                    &paused,
                    &[keys[0].into(), keys[1].into()],
                );
                return Err(error);
            }
        };
        // A managed pane's root (a launch wrapper) ends just after its agent.
        let mut roots = vec![(agent.pid, identity.start.clone())];
        if pane
            .as_ref()
            .is_some_and(|pane| pane.managed_project.is_some())
            && identity.pane_pid != 0
            && identity.pane_pid != agent.pid
        {
            roots.push((identity.pane_pid, identity.pane_start.clone()));
        }
        // Whatever failed, what waits for the agent waits for no new process.
        let target = self
            .resume_ended(
                &process,
                &roots,
                entry,
                declared.then_some(&keys),
                switched.as_ref(),
                || !owners && stopping::ended(keys[1]) == Some(EndedBy::Stopped),
            )
            .inspect_err(|_| stopping::set_ended(keys[1], Some(EndedBy::Unresumed)))?;
        let Some(target) = target else {
            return Ok(stopped_first());
        };
        agents_launched();
        inbox::soon(&conversation);
        let resent = resend.len() + waiting;
        if !resend.is_empty() {
            vendetta_agents::agents::restarts::resend(
                self.terminals.socket().to_owned(),
                conversation.clone(),
                agent.pid,
                resend,
            );
        }
        Ok(Restarted {
            id: id.to_owned(),
            restarted: true,
            target: Some(target),
            conversation_key: Some(conversation),
            resending: Some(resent),
            continues: continues.map(str::to_owned),
            ..Restarted::default()
        })
    }

    /// Why the Master, `agent`, is not restarted with `change`.
    fn master_stays(&self, owners: bool, change: Change, agent: &Agent) -> Result<Option<String>> {
        if !owners {
            return Ok(Some("The Master is not restarted this way".into()));
        }
        if self.require_owner_decision("restart_agent").is_err() {
            return Ok(Some("Only its owner restarts the Master".into()));
        }
        if change.headless.is_some() {
            return Ok(Some("The Master runs in a terminal".into()));
        }
        let settings = master_start::start()?;
        if !master_start::resumes(&settings, &agent.provider)? {
            return Ok(Some(format!(
                "[master.start] can't go on with a {} conversation",
                agent.provider
            )));
        }
        if change.login.is_some() && master_start::harness(&settings)?.is_none() {
            return Ok(Some(
                "master.start.command starts the Master, on the login it names itself".into(),
            ));
        }
        let guard = master_start::Guard::wait(
            self.terminals.socket(),
            vendetta_protocol::CHATS,
            master_start::START_WAIT,
        )?;
        if guard.unknown()? {
            return Ok(Some(
                "What an earlier start of the Master ran is not known, so it would not start again"
                    .into(),
            ));
        }
        // As its start checks once it is gone.
        let alone = vendetta_agents::agents::launch::check_master_alone(
            &*self.terminals,
            vendetta_protocol::CHATS,
            agent.pid,
        );
        Ok(alone
            .err()
            .map(|why| format!("It would not start again: {why:#}")))
    }

    /// The logins agent `id` goes on with once `pick` is made: the rest as they are.
    fn login_change(&self, id: &str, pick: LoginPick, agent: &Agent) -> Result<Taken> {
        let provider = agent.provider.as_str();
        ensure!(
            !vendetta_base::settings::sandboxes::inside(),
            "{}: A sandbox's agents take the logins its Sharing grants",
            refusals::LOGIN_SANDBOX
        );
        let declared = self.identity_keys(id).is_ok_and(|(conversation, process)| {
            vendetta_agents::agents::bindings::is_declared(&conversation, &process)
        });
        ensure!(
            !declared,
            "unsupported: A project file starts this agent, and can't say yet which login it takes"
        );
        ensure!(
            logins::uses(provider).contains(&pick.provider),
            "unsupported: {provider} runs on no {} login",
            pick.provider.name()
        );
        let picked = vendetta_projects::rules::resolve(HOST, provider, Some(pick))?;
        let runs = logins::of_process(provider, agent.pid);
        let mut taken = runs.clone();
        taken.login = Some(pick.provider);
        if let Some(source) = picked.logins.get(&pick.provider) {
            taken.logins.insert(pick.provider, *source);
        }
        ensure!(taken != runs, "already: It runs on this login already");
        logins::check_served(provider, &taken)?;
        vendetta_projects::rules::check(HOST, provider, &taken)?;
        Ok(taken)
    }

    /// Why agent `id` can't change to `headless`, or to a terminal, now.
    fn unswitchable(
        &mut self,
        id: &str,
        headless: bool,
        force: bool,
        agent: &Agent,
        pane: &Option<Pane>,
    ) -> Option<String> {
        if headless && vendetta_base::settings::sandboxes::inside() {
            return Some(
                "sandbox_unsupported: Agents inside a sandbox cannot run headless; nothing was restarted."
                    .into(),
            );
        }
        let provider = agent.provider.as_str();
        if !vendetta_agents::agents::harness::capabilities(provider).headless {
            return Some(format!(
                "unsupported: {provider} agents can't run without a terminal; nothing was restarted."
            ));
        }
        let declared = self.identity_keys(id).is_ok_and(|(conversation, process)| {
            vendetta_agents::agents::bindings::is_declared(&conversation, &process)
        });
        if declared {
            return Some("unsupported: A project file starts this agent, and can't say yet whether it has a terminal; nothing was restarted.".into());
        }
        if !headless && let Err(error) = self.terminals.server_key() {
            return Some(format!(
                "unsupported: No terminal is there to start it in, so nothing was restarted: {error:#}"
            ));
        }
        let typed = |pane: &Pane| self.composer_empty(agent, pane, false).is_err();
        (!force && pane.as_ref().is_some_and(typed)).then(|| {
            "busy: Its terminal has text that was not sent; nothing was restarted. Force restarts it anyway.".into()
        })
    }

    /// Why agent `id` is not restarted unless forced: it is, or may be, in a turn, or
    /// something it started goes on.
    fn at_work(
        &mut self,
        id: &str,
        pane: Option<&Pane>,
        agent: &Agent,
        start: &str,
    ) -> Option<&'static str> {
        // Unknown to its bridge, what else tells that nothing is open.
        if agent.state == State::Unknown {
            return (!self.settled_unseen(pane, agent, start)).then_some(MAYBE_BUSY);
        }
        let (state, question, _) = idle_state(agent, start);
        let rests = matches!(state, State::Idle | State::Input | State::Limited)
            && !question
            && self.shutdown_target(id, true).is_ok();
        if !rests {
            // Work in the background alone reads as running too.
            let behind = agent.background.is_some() && !question;
            return Some(if behind { GOES_ON } else { BUSY });
        }
        // Of one without a terminal only its keeper says this.
        match vendetta_agents::agents::interactive::inspect(agent, start) {
            Ok(Some(inspection)) if inspection.goes_on => Some(GOES_ON),
            Ok(Some(_)) => None,
            _ => agent.headless.then_some(MAYBE_BUSY),
        }
    }

    /// Whether an agent whose bridge no longer says what it does has nothing
    /// open: its transcript's newest turn ended a while ago, and before it all
    /// background work its bridge last named or it shows started since, no shell of it runs, and its
    /// terminal shows its prompt, empty, which a turn's question, an approval,
    /// and any other dialog cover.
    fn settled_unseen(&self, pane: Option<&Pane>, agent: &Agent, start: &str) -> bool {
        let quiet = vendetta_protocol::timer("UNKNOWN_QUIET", UNKNOWN_QUIET);
        let hint = history::session_file(
            vendetta_ui_common::process::boot_id(),
            agent.provider.as_str(),
            agent.pid,
            start,
            &agent.session_id,
        );
        let Some(work) =
            vendetta_agents::agents::native::work_named(agent.provider.as_str(), agent.pid, start)
        else {
            return false;
        };
        let ended = vendetta_agents::agents::transcripts::turn_over(
            agent.provider.as_str(),
            &agent.session_id,
            hint.as_deref(),
            work,
            vendetta_protocol_rt::process::started_ms(start),
        );
        !agent.question_pending
            && ended.ok().flatten().is_some_and(|at| {
                chrono::Utc::now().timestamp_millis().saturating_sub(at)
                    >= i64::try_from(quiet.as_millis()).unwrap_or(i64::MAX)
            })
            && pane.is_some_and(|pane| self.composer_empty(agent, pane, true).is_ok())
            && vendetta_agents::agents::harness::of(agent).restarts_unknown
    }

    /// Resumes the conversation of `entry` once its `process`, told to end, and
    /// the `roots` it ran in have: where it runs now. `declared`: the keys of a
    /// declared agent; `switched`: what it changes, and back from if it does not start so.
    /// `None` when `stopped` says meanwhile that it stays ended.
    fn resume_ended(
        &self,
        process: &AgentProcess,
        roots: &[(u32, String)],
        mut entry: history::Entry,
        declared: Option<&[&str; 2]>,
        switched: Option<&Switched>,
        stopped: impl Fn() -> bool,
    ) -> Result<Option<String>> {
        let exit = vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT);
        let ended = process.exited(exit).and_then(|exited| match exited {
            true => Ok(()),
            false => process.kill().and_then(|()| process.wait_for_exit(exit)),
        });
        if let Err(error) = ended {
            if let Some(switched) = switched {
                let _ = switched.undo(&entry);
            }
            return Err(error);
        }
        // Its exit is seen before its parent reaps it: a resume, whose fence
        // counts a process until then, waits for that and for the roots.
        let deadline = std::time::Instant::now()
            + vendetta_protocol::deadline("RESTART_REAPED", Duration::from_secs(5));
        while !roots
            .iter()
            .all(|(pid, start)| history::process_exited(*pid, start))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        if stopped() {
            return Ok(None);
        }
        let claim = match declared {
            Some(keys) => vendetta_agents::agents::bindings::claim_resume(keys)?,
            None => None,
        };
        // Its exit is confirmed: the entry is the exited conversation's.
        entry.exited = true;
        let mut receipt = self.terminals.restore(&entry);
        if let (Some(switched), Err(error)) = (switched, &receipt)
            && error.is::<vendetta_agents::agents::launch::NothingStarted>()
        {
            let why = format!("It runs as before, as it did not start the other way: {error:#}");
            switched.undo(&entry)?;
            receipt = self.terminals.restore(&entry);
            if receipt.is_ok() {
                let key = vendetta_protocol::conversation_key(
                    "",
                    &entry.provider,
                    0,
                    "",
                    &entry.session_id,
                );
                vendetta_agents::agents::annotations::worker_note(&key, &why);
            }
        }
        if let Some(claim) = &claim {
            let failed = receipt
                .as_ref()
                .err()
                .map(|error| format!("the restart's resume may have started it ({error:#})"));
            let _ = vendetta_agents::agents::bindings::settle_resume(claim, failed);
        }
        let receipt = receipt.map_err(|error| {
            error.context(
                "It stopped, but its conversation did not resume: resume it from its chat or history",
            )
        })?;
        Ok(Some(receipt.target))
    }

    /// Whether agent `id`'s native bridge says its integration on disk was
    /// replaced since it loaded, with nothing typed in its terminal; for a harness with
    /// a Mod, which reloads its own, whether its helper says it did not.
    pub(crate) fn integration_replaced(&mut self, id: &str) -> bool {
        // Decided by its listed provider first: resolving scans /proc afresh,
        // which for every idle agent of a harness with a Mod is wasted.
        let Some(identity) = self.agents.get(id) else {
            return false;
        };
        let (capabilities, start) = (identity.can(), identity.start.clone());
        if capabilities.has_mod {
            return vendetta_agents::agents::native::outdated(
                &identity.provider,
                identity.pid,
                &start,
            );
        }
        if !capabilities.native_interaction {
            return false;
        }
        let Ok((_, agent)) = self.resolve(id) else {
            return false;
        };
        vendetta_agents::agents::interactive::inspect(&agent, &start)
            .ok()
            .flatten()
            .is_some_and(|inspection| inspection.replaced)
    }

    /// The prompts a restart sends again: each its bridge still held,
    /// withdrawn so it never runs twice, after the one a refused login failed;
    /// and how many more wait in the inbox, which gives them itself. An error when
    /// one of those could not be noted: it is given again where it was.
    pub(super) fn withdraw_for_restart(
        &mut self,
        id: &str,
        failed_since: Option<i64>,
    ) -> Result<(Vec<vendetta_agents::agents::prompts::Held>, usize)> {
        let (Some(prompts), Some(target)) = (self.prompts.clone(), self.prompt_target(id)) else {
            return Ok((Vec::new(), 0));
        };
        let (held, failed) = {
            let prompts = prompts.lock().unwrap();
            (
                prompts.held(&target),
                failed_since.and_then(|since| prompts.last_read(&target, since)),
            )
        };
        let mut resend = Vec::new();
        let mut waiting = 0;
        // One the bridge no longer holds reached the agent, or is going.
        let withdrawn = |held: &vendetta_agents::agents::prompts::Held| {
            vendetta_agents::agents::prompts::withdraw(&target, &held.command).is_ok()
        };
        // First, as these can fail: nothing kept in memory alone is withdrawn yet.
        let (kept, held): (Vec<_>, Vec<_>) = held.into_iter().partition(|held| held.kept);
        // A sandbox's host has these in its log, hears that they were taken back, and gives them.
        let (hosts, held): (Vec<_>, Vec<_>) = { held.into_iter() }.partition(|held| {
            vendetta_protocol::rpc::conversation::SendMessage::is_given(&held.id)
        });
        for held in hosts {
            if withdrawn(&held) {
                let now = chrono::Utc::now().timestamp_millis();
                prompts.lock().unwrap().cancel(&held.id, now);
                waiting += 1;
            }
        }
        for held in kept {
            if withdrawn(&held) {
                waiting += usize::from(inbox::waits_for_restart(self, &held.id)?);
            }
        }
        if let Some(failed) = failed {
            prompts.lock().unwrap().forget_text(&failed.id);
            resend.push(failed);
        }
        for held in held {
            if withdrawn(&held) {
                prompts
                    .lock()
                    .unwrap()
                    .cancel(&held.id, chrono::Utc::now().timestamp_millis());
                resend.push(held);
            }
        }
        Ok((resend, waiting))
    }

    /// Sends `text` to agent `id` as `origin` sent it first, through
    /// `send_message`'s guards.
    pub(crate) fn send_as(
        &mut self,
        id: &str,
        text: &str,
        origin: vendetta_agents::agents::prompts::Origin,
    ) -> Result<Value> {
        self.sending_as = Some(origin);
        self.as_written = true;
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": false}),
        );
        self.as_written = false;
        self.sending_as = None;
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{wait, worker::Worker};

    /// A message is given as the restart, which saw its agent idle, waits for that: the turn it
    /// began is not ended.
    #[test]
    fn a_turn_that_began_as_the_restart_waited_is_not_ended() {
        let worker = Worker::start("restart-waits-turn", "");
        // The wait ends when the test says so.
        worker
            .instance
            .set_var("VENDETTA_TEST_INBOX_GIVES_MS", "60000");
        // A program to resume on.
        let command = worker.launcher(false);
        worker
            .configure(&format!("[harnesses.fixture]\ncommand = [{command:?}]\n"))
            .unwrap();
        let agent = worker.start_agent(&worker.dir, "given");
        worker.reply(&agent, "Done");
        worker.status(&agent, json!({"state": "idle"}));
        let mut listed = Value::Null;
        wait("the agent listed idle", || {
            let agents = worker.call("list_agents", json!({})).unwrap()["agents"].take();
            let found = agents.as_array().unwrap().iter();
            let found = found.clone().find(|listed| listed["pid"] == agent.pid);
            listed = found.cloned().unwrap_or_default();
            listed["state"] == "idle"
        });
        let key = listed["conversation_key"].as_str().unwrap();
        let giving = worker.run(|| inbox::Claim::of_restart(key).unwrap());
        // Written once the agent was seen idle, right before the wait.
        let checkpoint = worker.run(history::directory).join(format!(
            "idle-{}-{}-{}.json",
            listed["provider"].as_str().unwrap(),
            agent.pid,
            agent.start
        ));
        let restarted = std::thread::scope(|scope| {
            let restart = scope.spawn(|| {
                let ask = json!({"id": listed["id"], "force": false});
                worker.call("restart_agent", ask).unwrap()
            });
            wait("the restart waits", || {
                checkpoint.exists() || restart.is_finished()
            });
            worker.status(&agent, json!({"state": "running"}));
            worker.run(|| drop(giving));
            restart.join().unwrap()
        });
        assert_eq!(restarted["restarted"], false, "{restarted}");
        assert_eq!(restarted["reason"], BUSY);
        assert!(checkpoint.exists(), "it was seen idle before");
        assert!(!worker.run(|| history::process_exited(agent.pid, &agent.start)));
    }

    /// Passing `headless` equal to how the agent already runs does nothing and
    /// refuses `already:`, also when `force` is set.
    #[test]
    fn restart_with_same_headless_kind_refuses_already_even_with_force() {
        let worker = Worker::start("restart-already-kind", "");
        let command = worker.launcher(false);
        worker
            .configure(&format!("[harnesses.fixture]\ncommand = [{command:?}]\n"))
            .unwrap();
        let agent = worker.start_agent(&worker.dir, "already");
        worker.reply(&agent, "Done");
        worker.status(&agent, json!({"state": "idle"}));
        let mut listed = Value::Null;
        wait("the agent listed idle", || {
            let agents = worker.call("list_agents", json!({})).unwrap()["agents"].take();
            let found = agents
                .as_array()
                .unwrap()
                .iter()
                .find(|listed| listed["pid"] == agent.pid);
            listed = found.cloned().unwrap_or_default();
            listed["state"] == "idle"
        });
        for force in [false, true] {
            let reply = worker
                .call(
                    "restart_agent",
                    json!({"id": listed["id"], "force": force, "headless": false}),
                )
                .unwrap();
            assert_eq!(reply["restarted"], false, "force={force}: {reply}");
            assert_eq!(reply["rejected"], true, "force={force}: {reply}");
            assert_eq!(
                reply["reason"], "already: It runs in a terminal already; nothing was restarted.",
                "force={force}: {reply}"
            );
        }
        assert!(!worker.run(|| history::process_exited(agent.pid, &agent.start)));
    }
}
