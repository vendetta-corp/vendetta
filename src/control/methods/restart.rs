//! `restart_agent`: an agent's exact process stopped and its conversation
//! resumed where its launch placed it, on the harness build a launch starts
//! now; the prompts its bridge held, and after a refused login the prompt that
//! failed, sent again once it takes input.

use super::*;
use vendetta_agents::agents::stopping;
use vendetta_harness::wire::Process;
use vendetta_protocol::rpc::agents::{EndedBy, RestartAgent, Restarted};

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

pub(crate) const GONE: &str = "gone: It is no longer running; nothing was restarted.";
pub(crate) const BUSY: &str = "busy: It is in a turn, or a question or approval is open; \
     nothing was restarted. Force restarts it anyway.";

impl Control {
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
            return Ok(refused(id, GONE));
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
            Err(_) => return Ok(refused(id, GONE)),
        };
        // The pidfd pins a process: check it is still the one listed.
        if self.controllable(id).is_err() {
            return Ok(refused(id, GONE));
        }
        let resend = self.withdraw_for_restart(id, failed_since);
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
        let stopped = Process {
            pid: agent.pid,
            start: identity.start.clone(),
        };
        let idle = matches!(agent.state, State::Idle | State::Input | State::Limited)
            && agent.background.is_none();
        let ended = stopping::begin(keys[1], agent.provider.as_str(), &stopped, &*self.terminals);
        let continues = ended.and_then(|ended| ended.continues(idle));
        vendetta_agents::agents::restarts::starts(keys[0], !resend.is_empty());
        let before = stopping::ended(keys[1]);
        stopping::set_ended(keys[1], Some(EndedBy::Restarted));
        if let Err(error) = process.terminate() {
            vendetta_agents::agents::restarts::came(keys[0]);
            stopping::forget(keys[1]);
            stopping::set_ended(keys[1], before);
            let _ = vendetta_agents::agents::bindings::unpause(
                &paused,
                &[keys[0].into(), keys[1].into()],
            );
            return Err(error);
        }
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
            .resume_ended(&process, &roots, entry, declared.then_some(&keys))
            .inspect_err(|_| {
                vendetta_agents::agents::restarts::came(keys[0]);
                stopping::set_ended(keys[1], Some(EndedBy::Unresumed));
            })?;
        agents_launched();
        let resent = resend.len();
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

    /// Resumes the conversation of `entry` once its `process`, told to end, and
    /// the `roots` it ran in have: where it runs now. `declared`: the keys of a
    /// declared agent.
    fn resume_ended(
        &self,
        process: &AgentProcess,
        roots: &[(u32, String)],
        mut entry: history::Entry,
        declared: Option<&[&str; 2]>,
    ) -> Result<String> {
        if !process.exited(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))? {
            process.kill()?;
            process.wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))?;
        }
        let claim = match declared {
            Some(keys) => vendetta_agents::agents::bindings::claim_owner_resume(keys)?,
            None => None,
        };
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
        let receipt = receipt.map_err(|error| {
            error.context(
                "It stopped, but its conversation did not resume: resume it from its chat or history",
            )
        })?;
        Ok(receipt.target)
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
    fn withdraw_for_restart(
        &mut self,
        id: &str,
        failed_since: Option<i64>,
    ) -> Vec<vendetta_agents::agents::prompts::Held> {
        let (Some(prompts), Some(target)) = (self.prompts.clone(), self.prompt_target(id)) else {
            return Vec::new();
        };
        let (held, failed) = {
            let prompts = prompts.lock().unwrap();
            (
                prompts.held(&target),
                failed_since.and_then(|since| prompts.last_read(&target, since)),
            )
        };
        let mut resend = Vec::new();
        if let Some(failed) = failed {
            prompts.lock().unwrap().forget_text(&failed.id);
            resend.push(failed);
        }
        for held in held {
            // One the bridge no longer holds reached the agent, or is going.
            if vendetta_agents::agents::prompts::withdraw(&target, &held.command).is_ok() {
                prompts
                    .lock()
                    .unwrap()
                    .cancel(&held.id, chrono::Utc::now().timestamp_millis());
                resend.push(held);
            }
        }
        resend
    }

    /// Sends `text` to agent `id` as `origin` sent it first, through
    /// `send_message`'s guards.
    pub(crate) fn send_as(
        &mut self,
        id: &str,
        text: &str,
        origin: vendetta_agents::agents::prompts::Origin,
    ) -> Result<Value> {
        if origin.kind == vendetta_agents::agents::prompts::OriginKind::Group {
            super::groups::sent_again(text)?;
        }
        self.sending_as = Some(origin);
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "require_idle": false}),
        );
        self.sending_as = None;
        sent
    }
}
