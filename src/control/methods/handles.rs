//! The control as each area's handle (`agents::handle`, `people::handle`,
//! `projects::handle`), and how areas open one.

use super::Control;
use anyhow::Result;
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};
use vendetta_agents::agents::handle::{self as agents, Open};
use vendetta_agents::terminals::terminal::{Pane, Terminals};
use vendetta_people::people::{handle as people, remote::PassedOn};
use vendetta_projects::projects::handle as projects;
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

    fn restart(&mut self, id: &str, force: bool, failed_since: Option<i64>) -> Result<Restarted> {
        Control::restart(self, id, force, failed_since)
    }

    fn send_as(
        &mut self,
        id: &str,
        text: &str,
        origin: vendetta_agents::agents::prompts::Origin,
    ) -> Result<Value> {
        Control::send_as(self, id, text, origin)
    }

    fn send_as_worker(&mut self, id: &str, text: &str, name: &str) -> Result<Value> {
        Control::send_as_worker(self, id, text, name)
    }

    fn stop_and_delete(
        &mut self,
        conversation: &str,
        running: &[Value],
        settled: bool,
    ) -> Result<std::result::Result<usize, &'static str>> {
        let deleted = Control::stop_and_delete(self, conversation, running, settled)?;
        Ok(deleted.map(|(topics, _)| topics))
    }

    fn tell_master(&mut self, text: &str, name: &str) -> Option<String> {
        Control::tell_master(self, text, name)
    }

    fn tell_team_update(&mut self, manager: &str, text: &str) -> Option<String> {
        Control::tell_team_update(self, manager, text)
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

    fn begin_asked(
        &mut self,
        person: Option<&str>,
        method: &str,
        params: &mut Value,
    ) -> Result<Option<Result<Value>>> {
        Control::begin_asked(self, person, method, params)
    }

    fn end_asked(&mut self, result: Result<Value>) -> Result<Value> {
        Control::end_asked(self, result)
    }

    fn pass_on(&mut self, method: &str, to: PassedOn, args: &mut Value) -> Result<()> {
        Control::pass_on(self, method, to, args)
    }

    fn passed_on(&self, method: &str) -> Option<PassedOn> {
        Control::passed_on(self, method)
    }

    fn went(&self, person: &str, method: &str, id: &str) -> Option<PassedOn> {
        crate::control::requests::went(person, method, id)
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
        Control::worker_caller(self)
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
