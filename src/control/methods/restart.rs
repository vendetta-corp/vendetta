//! `restart_agent`: an agent's exact process stopped and its conversation
//! resumed where its launch placed it, on the harness build a launch starts
//! now; the prompts its bridge held, and after a refused login the prompt that
//! failed, sent again once it takes input.

use super::*;
use vendetta_agents::agents::{restarts, stopping};
use vendetta_harness::wire::Process;
use vendetta_protocol::rpc::agents::{RestartAgent, Restarted};

pub(super) const METHODS: &[Method] = &[("restart_agent", restart_agent)];

fn restart_agent(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: RestartAgent = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    Ok(serde_json::to_value(
        control.restart(&args.id, args.force, None)?,
    )?)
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

const GONE: &str = "gone: It is no longer running; nothing was restarted.";
const UNAVAILABLE: &str = "unavailable: It can't be reached now; nothing was restarted.";
pub(crate) const BUSY: &str = "busy: It is in a turn, or a question or approval is open; \
     nothing was restarted. Force restarts it anyway.";

impl Control {
    /// Why an agent that was not reached was not restarted: gone only once
    /// its process is proven to have ended.
    fn unreached(&self, id: &str) -> Restarted {
        refused(
            id,
            if self.agent_ended(id) {
                GONE
            } else {
                UNAVAILABLE
            },
        )
    }

    /// Restarts agent `id`; with `force` mid-turn or with a question open.
    /// `failed_since`: its last turn ended on a refused login, and the
    /// newest prompt it read since then is sent again.
    pub(crate) fn restart(
        &mut self,
        id: &str,
        force: bool,
        failed_since: Option<i64>,
    ) -> Result<Restarted> {
        let Ok((pane, agent)) = self.controllable(id) else {
            return Ok(self.unreached(id));
        };
        let identity = self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .clone();
        let capabilities = vendetta_agents::agents::harness::capabilities(agent.provider.as_str());
        if identity.executable.as_os_str().is_empty()
            || agent.session_id.is_empty()
            || !capabilities.transcripts
        {
            return Ok(refused(
                id,
                "unsupported: Its conversation cannot be resumed; nothing was restarted.",
            ));
        }
        if let Some(pane) = &pane
            && vendetta_agents::agents::master_start::is_master(
                vendetta_agents::agents::master_start::project(self.terminals.socket())?,
                pane.project(),
                &agent.cwd,
            )
        {
            return Ok(refused(
                id,
                "master: The Master is not restarted this way; nothing was restarted.",
            ));
        }
        if !force {
            let (state, question, _) = idle_state(&agent, &identity.start);
            if !matches!(state, State::Idle | State::Input | State::Limited)
                || question
                || self.shutdown_target(id, true).is_err()
            {
                return Ok(refused(id, BUSY));
            }
        }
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
        let _ = self.terminals.validate_idle_restore(
            &entry,
            identity.pane_pid,
            &identity.pane_start,
            true,
        );
        history::save_before_idle_stop(&entry)?;
        let process = match AgentProcess::pin(agent.pid) {
            Ok(process) => process,
            Err(_) => return Ok(self.unreached(id)),
        };
        // The pidfd pins a process: check it is still the one listed.
        if self.controllable(id).is_err() {
            return Ok(self.unreached(id));
        }
        let (conversation, process_key) = self.identity_keys(id)?;
        let keys = [conversation.as_str(), process_key.as_str()];
        // A declared agent is paused while it stops, so its project file's
        // reconciler starts none beside the resume.
        let declared = vendetta_agents::agents::bindings::is_declared(keys[0], keys[1]);
        let paused = if declared {
            vendetta_agents::agents::bindings::pause(&keys)?
        } else {
            Vec::new()
        };
        // Last before the stop: what is withdrawn is sent again only after it,
        // and told of when it is not.
        let (resend, unsure) = self.withdraw_for_restart(id, failed_since);
        let held = resend.len();
        restarts::untold(&conversation, "Its restart", unsure);
        let stopped = Process {
            pid: agent.pid,
            start: identity.start.clone(),
        };
        let idle = matches!(agent.state, State::Idle | State::Input | State::Limited)
            && agent.background.is_none();
        let ended = stopping::begin(keys[1], agent.provider.as_str(), &stopped, &*self.terminals);
        let continues = ended.and_then(|ended| ended.continues(idle));
        if let Err(error) = process.terminate() {
            stopping::forget(keys[1]);
            let _ = vendetta_agents::agents::bindings::unpause(
                &paused,
                &[keys[0].into(), keys[1].into()],
            );
            restarts::unsent(&conversation, "It did not restart", held);
            return Err(error);
        }
        // It was told to stop: nothing past here is a refusal.
        let restarted = vendetta_protocol::acting(|| {
            if !process.exited(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))? {
                process.kill()?;
                process.wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))?;
            }
            let claim = if declared {
                vendetta_agents::agents::bindings::claim_owner_resume(&keys)?
            } else {
                None
            };
            // Its exit is seen before its parent reaps it, and a managed pane's root
            // (a launch wrapper) ends just after it: a resume, whose fence counts a
            // process until then, waits for both.
            let deadline = std::time::Instant::now()
                + vendetta_protocol::deadline("RESTART_REAPED", Duration::from_secs(5));
            let mut roots = vec![(agent.pid, identity.start.clone())];
            if pane
                .as_ref()
                .is_some_and(|pane| pane.managed_project.is_some())
                && identity.pane_pid != 0
                && identity.pane_pid != agent.pid
            {
                roots.push((identity.pane_pid, identity.pane_start.clone()));
            }
            while !roots
                .iter()
                .all(|(pid, start)| history::process_exited(*pid, start))
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            // Its exit is confirmed: the entry is the exited conversation's.
            entry.exited = true;
            let receipt = self.terminals.restore(&entry);
            if let Some(claim) = &claim {
                let failed = receipt
                    .as_ref()
                    .err()
                    .map(|error| format!("the restart's resume may have started it ({error:#})"));
                let _ = vendetta_agents::agents::bindings::settle_owner_resume(claim, failed);
            }
            let receipt = receipt.context(
                "Its restart did not finish: check it, then resume it from its chat or history if it stopped",
            )?;
            agents_launched();
            Ok(Restarted {
                id: id.to_owned(),
                restarted: true,
                target: Some(receipt.target),
                conversation_key: Some(conversation.clone()),
                resending: Some(held),
                continues: continues.map(str::to_owned),
                ..Restarted::default()
            })
        });
        if restarted.is_err() {
            restarts::unsent(&conversation, "Its restart did not finish", held);
        } else if held > 0 {
            restarts::resend(
                self.terminals.socket().to_owned(),
                conversation,
                agent.pid,
                resend,
            );
        }
        restarted
    }

    /// Whether agent `id`'s native bridge says its integration on disk was
    /// replaced since it loaded, with nothing typed in its terminal; never for a
    /// harness with a Mod, which reloads its own.
    pub(crate) fn integration_replaced(&mut self, id: &str) -> bool {
        // Decided by its listed provider first: resolving scans /proc afresh,
        // which for every idle agent of a harness with a Mod is wasted.
        let Some((provider, start)) = self
            .agents
            .get(id)
            .map(|identity| (identity.provider.clone(), identity.start.clone()))
        else {
            return false;
        };
        let capabilities = vendetta_agents::agents::harness::capabilities(provider.as_str());
        if capabilities.has_mod || !capabilities.native_interaction {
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
    /// withdrawn so it never runs twice, after the one a refused login failed.
    /// And how many its bridge may still have held: those are not sent again.
    fn withdraw_for_restart(
        &mut self,
        id: &str,
        failed_since: Option<i64>,
    ) -> (Vec<vendetta_agents::agents::prompts::Held>, usize) {
        let (Some(prompts), Some(target)) = (self.prompts.clone(), self.prompt_target(id)) else {
            return (Vec::new(), 0);
        };
        let (held, failed) = {
            let prompts = prompts.lock().unwrap();
            (
                prompts.held(&target),
                failed_since.and_then(|since| prompts.last_read(&target, since)),
            )
        };
        let (mut resend, mut unsure) = (Vec::new(), 0);
        if let Some(failed) = failed {
            prompts.lock().unwrap().forget_text(&failed.id);
            resend.push(failed);
        }
        for held in held {
            // One the bridge says it no longer holds reached the agent, or is going.
            match vendetta_agents::agents::prompts::withdraw(&target, &held.command) {
                Ok(()) => {
                    prompts
                        .lock()
                        .unwrap()
                        .cancel(&held.id, chrono::Utc::now().timestamp_millis());
                    resend.push(held);
                }
                Err(error) if error.is::<vendetta_agents::agents::interactive::Taken>() => {}
                // Withdrawn, still held, or not known: it ends with the agent.
                Err(_) => unsure += 1,
            }
        }
        (resend, unsure)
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
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": false}),
        );
        self.sending_as = None;
        sent
    }
}
