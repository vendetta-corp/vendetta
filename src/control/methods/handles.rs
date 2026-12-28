//! The control as each area's handle (`agents::handle`, `people::handle`,
//! `projects::handle`), and how areas open one.

use super::{Control, conversation};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};
use vendetta_agents::agents::handle::{self as agents, Open};
use vendetta_agents::terminals::terminal::{Pane, Terminals};
use vendetta_people::people::handle as people;
use vendetta_projects::projects::handle as projects;
use vendetta_protocol::prompt_lines::Own;
use vendetta_protocol::rpc::agents::{ClosedIdle, Restarted};

impl Control {
    /// A control on `terminals` with `open`'s limits.
    pub(crate) fn opened(terminals: Arc<Terminals>, open: Open) -> Self {
        let mut control = Control::new(terminals);
        if open.local_only {
            control = control.local_only();
        }
        if open.without_peers {
            control = control.without_peers();
        }
        if open.sandboxes_only {
            control = control.sandboxes_only();
        }
        if open.for_relay {
            control = control.for_relay();
        }
        if let Some(owner) = open.owner {
            control = control.owner(owner);
        }
        if let Some(prompts) = open.prompts {
            control = control.prompts(prompts);
        }
        if let Some(scans) = open.scans {
            control = control.sharing_scans(scans);
        }
        control
    }
}

/// Lets every area open handles: once, before any opens one.
pub(crate) fn install_handles() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(install_once);
}

fn install_once() {
    agents::install(Box::new(|terminals, open| {
        Box::new(Control::opened(terminals, open))
    }));
    people::install(Box::new(|terminals, open| {
        Box::new(Control::opened(terminals, open))
    }));
    projects::install(Box::new(|terminals, open| {
        Box::new(Control::opened(terminals, open))
    }));
}

impl agents::Handle for Control {
    fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        Control::call(self, name, arguments)
    }

    fn read(&mut self, read: &mut dyn FnMut(&mut dyn agents::Handle)) {
        Control::read(self, |control| read(control));
    }

    fn terminals(&self) -> &Terminals {
        Control::terminals(self)
    }

    fn auto_delete_view(
        &mut self,
    ) -> Result<(
        Vec<vendetta_agents::agents::history::Entry>,
        Option<&'static str>,
        String,
    )> {
        Control::auto_delete_view(self)
    }

    fn integration_replaced(&mut self, id: &str) -> bool {
        Control::integration_replaced(self, id)
    }

    fn restart(&mut self, id: &str, by: agents::RestartBy) -> Result<Restarted> {
        Control::restart(self, id, by)
    }

    fn send_as(
        &mut self,
        id: &str,
        text: &str,
        origin: vendetta_agents::agents::prompts::Origin,
    ) -> Result<Value> {
        Control::send_as(self, id, text, origin)
    }

    fn send_as_worker(&mut self, id: &str, text: &str, own: Own) -> Result<Value> {
        Control::send_as_worker(self, id, text, own)
    }

    fn stop_and_delete(
        &mut self,
        conversation: &str,
        running: &[Value],
        settled: bool,
    ) -> Result<std::result::Result<usize, &'static str>> {
        let deleted = Control::stop_and_delete(self, conversation, running, settled, true)?;
        Ok(deleted.map(|(topics, _)| topics))
    }

    fn tell_master(&mut self, text: &str, own: Own) -> Option<String> {
        Control::tell_master(self, text, own)
    }

    fn tell_team_update(
        &mut self,
        manager: &str,
        text: &str,
        about: &[vendetta_agents::agents::relay::About],
    ) -> Option<String> {
        Control::tell_team_update(self, manager, text, about)
    }

    fn tell_elsewhere(
        &mut self,
        manager: &str,
        text: &str,
        id: &str,
    ) -> vendetta_agents::agents::relay::Told {
        crate::worker::fleet::tell_manager(manager, text, id)
    }
}

impl people::Handle for Control {
    fn call_local(&mut self, name: &str, arguments: Value) -> Result<Value> {
        Control::call_local(self, name, arguments)
    }

    fn origin_for_sandbox(&mut self, claimed: Option<Value>) -> Result<Value> {
        Control::origin_for_sandbox(self, claimed)
    }

    fn speak_for(&mut self, person: Option<vendetta_agents::agents::prompts::Origin>) {
        Control::speak_for(self, person);
    }

    fn require_not_agent(&self, name: &str) -> Result<()> {
        Control::require_not_agent(self, name)
    }

    fn is_owner(&self) -> Result<bool> {
        Control::is_owner(self)
    }

    fn require_owner(&self, name: &str) -> Result<()> {
        Control::require_owner(self, name)
    }

    fn require_owner_or_worker(&self, name: &str) -> Result<()> {
        Control::require_owner_or_worker(self, name)
    }

    fn require_scheduler_or_owner(&self, name: &str) -> Result<()> {
        Control::require_scheduler_or_owner(self, name)
    }

    fn require_linked_owner(&self, name: &str) -> Result<()> {
        Control::require_linked_owner(self, name)
    }

    fn server_key(&self) -> Result<String> {
        Control::server_key(self)
    }
}

impl vendetta_people::people::peers::route::Handle for Control {
    fn supervised_caller(&self) -> bool {
        Control::supervised_caller(self)
    }

    fn peer_handle(&mut self, target: vendetta_people::people::peers::route::Target) -> String {
        Control::peer_handle(self, target)
    }

    fn peer_handles(&self) -> &vendetta_people::people::peers::route::Handles {
        Control::peer_handles(self)
    }
}

impl vendetta_people::people::sandboxes::route::Handle for Control {
    fn decides_for_owner(&self) -> bool {
        Control::decides_for_owner(self)
    }

    fn one_moment(
        &mut self,
        read: &mut dyn FnMut(&mut dyn vendetta_people::people::sandboxes::route::Handle),
    ) {
        Control::one_moment(self, |control| read(control));
    }

    fn agent_caller(&mut self) -> Result<bool> {
        Control::agent_caller(self)
    }

    fn worker_caller(&self) -> bool {
        // An owner's message that starts its agent ends a pause of it, as they do.
        Control::worker_caller(self) && self.saved_owners != Some(true)
    }

    fn goes_on_with_a_chat(&mut self) -> Result<bool> {
        Control::goes_on_with_a_chat(self)
    }

    fn carry_out_deletion(&self, plan: &vendetta_agents::agents::deletion::Deletion) -> Result<()> {
        Control::carry_out_deletion(self, plan)
    }

    fn create_manager(&mut self, args: &Value) -> Result<Option<String>> {
        Control::create_manager(self, args)
    }

    fn creator(&mut self) -> Result<Option<String>> {
        Control::creator(self)
    }

    fn team_creator(&mut self) -> Result<Option<String>> {
        Control::team_creator(self)
    }

    fn tell_new_member(&mut self, manager: &str, key: &str, caller: Option<&str>) {
        Control::tell_new_member(self, manager, key, caller);
    }

    fn host_panes(&mut self) -> Result<Vec<Pane>> {
        Control::host_panes(self).map(Arc::unwrap_or_clone)
    }

    fn scanned_processes(&self) -> Option<Arc<HashMap<u32, (u32, String)>>> {
        Control::scanned_processes(self)
    }

    fn is_sandboxes_only(&self) -> bool {
        Control::is_sandboxes_only(self)
    }

    fn sandbox_handle(
        &mut self,
        target: vendetta_people::people::sandboxes::route::Target,
    ) -> String {
        Control::sandbox_handle(self, target)
    }

    fn sandbox_handles(&self) -> &vendetta_people::people::sandboxes::route::Handles {
        Control::sandbox_handles(self)
    }

    fn save_for_sandbox(
        &mut self,
        chat: Option<vendetta_people::people::sandboxes::route::saved::Chat>,
        args: &Value,
    ) -> Result<Option<Value>> {
        let args: vendetta_protocol::rpc::conversation::SendMessage =
            serde_json::from_value(args.clone())?;
        let sent = conversation::inbox::take_for_sandbox(self, chat, &args)?;
        ensure!(
            sent.is_some() || args.recordings.is_empty(),
            conversation::prompts::NOT_HEARD
        );
        Ok(sent.map(serde_json::to_value).transpose()?)
    }

    fn stop_begins(
        &mut self,
        chat: &vendetta_people::people::sandboxes::route::saved::Chat,
    ) -> Vec<String> {
        conversation::inbox::stop_begins(chat)
    }

    fn stop_over(
        &mut self,
        chat: &vendetta_people::people::sandboxes::route::saved::Chat,
        waited: &[String],
        ends: bool,
    ) {
        conversation::inbox::stop_over(self, chat, waited, ends);
    }

    fn save_first_for_sandbox(
        &mut self,
        provider: &str,
        chat: &str,
        conversation: &str,
        args: &Value,
        waits: bool,
    ) -> Result<bool> {
        let words = |field: &str| args[field].as_str();
        let save = |control: &mut Control, text: &str| {
            let names = (chat, conversation);
            conversation::inbox::save_first(control, provider, names, (text, &[], &[]), waits)
        };
        if args["manager"] != true {
            return save(self, words("prompt").unwrap_or_default());
        }
        // As its sandbox names the agents, whose own manager may lead it there.
        let listed = |control: &mut Control, keys: Vec<String>| {
            let mut listed = control.known(&keys);
            for agent in &mut listed {
                if let Some((_, inner)) = vendetta_protocol::sandbox_identity(&agent.key) {
                    agent.key = inner.to_owned();
                }
            }
            listed
        };
        let members = args["members"].as_array().into_iter().flatten();
        let members = members.filter_map(|key| key.as_str().map(str::to_owned));
        let members = listed(self, members.collect());
        let above = self
            .create_manager(args)?
            .filter(|_| args["managed_by"].is_string())
            .filter(|above| vendetta_protocol::sandbox_identity(above).is_some());
        let above = above.map(|above| (listed(self, vec![above]), true));
        let project = words("project").unwrap_or_default();
        self.as_brief(project, &members, words("task"), false, above, save)
    }

    fn launching_in_sandbox(&self, chat: &str) -> Box<dyn FnOnce()> {
        let mut launching = conversation::inbox::Launching::of(chat, true);
        Box::new(move || launching.began())
    }

    fn first_went_in_sandbox(&mut self, chat: &str, manager: bool, receipt: &mut Value) {
        let text = |field: &str| receipt[field].as_str().unwrap_or_default();
        conversation::inbox::soon(text("conversation_key"));
        let wait = vendetta_protocol::deadline("FIRST_PROMPT", super::handoff::FIRST_PROMPT_WAIT);
        let went = conversation::inbox::first_went(chat, text("process_key"), wait);
        let (done, held, error) = match manager {
            true => ("briefed", "brief_held", "brief_error"),
            false => ("prompted", "prompt_held", "prompt_error"),
        };
        match went {
            super::handoff::Handoff::Sent => receipt[done] = true.into(),
            super::handoff::Handoff::Held => receipt[held] = true.into(),
            super::handoff::Handoff::NotSent(why) => {
                receipt[done] = false.into();
                receipt[error] = why.into();
            }
        }
    }

    fn first_for_sandbox(&mut self, args: &Value) -> Result<Option<Value>> {
        if args["request"].is_null() {
            return Ok(None);
        }
        let args = serde_json::from_value(args.clone())?;
        let delivered = conversation::inbox::first_for_sandbox(&args);
        Ok(delivered.map(serde_json::to_value).transpose()?)
    }

    fn place_attach(&self, cwd: &str, project: &str, command: &[&str]) -> Result<()> {
        Control::place_attach(self, cwd, project, command)
    }

    fn read_by_manager_routed(
        &mut self,
        member: &mut dyn FnMut(&[Value]) -> Option<String>,
        anchors: Vec<String>,
    ) {
        Control::read_by_manager_routed(self, member, anchors);
    }
}

impl projects::Handle for Control {
    fn close_idle_declared(&mut self, id: &str, activity_key: &str) -> Result<ClosedIdle> {
        Control::close_idle_declared(self, id, activity_key)
    }

    fn create_for(&mut self, manager: &str, arguments: Value) -> Result<Value> {
        Control::create_for(self, manager, arguments)
    }

    fn schedule_agents(&mut self) -> Result<Value> {
        Control::schedule_agents(self)
    }

    fn schedule_agents_launching(&mut self, launched: Option<(&str, &str)>) -> Result<Value> {
        Control::schedule_agents_launching(self, launched)
    }
}
