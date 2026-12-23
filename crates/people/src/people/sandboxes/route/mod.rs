//! Calls about sandbox agents, routed to their sandbox; listings merged with
//! the host's. Only the worker routes: it holds the links. A call the host
//! itself makes while serving another (`Control`'s depth) stays local.
//!
//! The host checks its caller's rights before forwarding, as it would for its
//! own agents; the sandbox then applies its own guards. What comes back is
//! untrusted: every key is wrapped with the link's own sandbox name.

mod attach;
mod forward;
mod lifecycle;
mod listings;
mod teams;
#[cfg(test)]
mod tests;

pub(crate) use listings::save_history;
pub use listings::{ENTRY_SERVER, last_reply, listed_as, sandbox_prompts, tags_of};
pub(super) use listings::{sandbox_listing, sandbox_tags};

use super::link::{Link, Links};
use crate::people::handle::write_words;
use crate::people::remote::{Bounds, Wrapping};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::people as wire;
use vendetta_protocol::{SandboxState, process_identity, sandbox_identity, sandbox_key};
use vendetta_protocol_rt::deadline;

/// What the sandbox route calls on a control handle, beyond people's own.
pub trait Handle: crate::people::handle::Handle {
    /// Runs `read` on one scan, taken now unless one is already in scope.
    fn one_moment(&mut self, read: &mut dyn FnMut(&mut dyn Handle));
    fn agent_caller(&mut self) -> Result<bool>;
    fn worker_caller(&self) -> bool;
    fn carry_out_deletion(&self, plan: &vendetta_agents::agents::deletion::Deletion) -> Result<()>;
    fn create_manager(&mut self, args: &Value) -> Result<Option<String>>;
    fn creator(&mut self) -> Result<Option<String>>;
    fn team_creator(&mut self) -> Result<Option<String>>;
    fn tell_new_member(&mut self, manager: &str, key: &str, caller: Option<&str>);
    fn host_panes(&mut self) -> Result<Vec<vendetta_agents::terminals::terminal::Pane>>;
    fn scanned_processes(&self) -> Option<Arc<std::collections::HashMap<u32, (u32, String)>>>;
    fn is_sandboxes_only(&self) -> bool;
    fn sandbox_handle(&mut self, target: Target) -> String;
    fn sandbox_handles(&self) -> &Handles;
    fn place_attach(&self, cwd: &str, project: &str, command: &[&str]) -> Result<()>;
    fn read_by_manager_routed(
        &mut self,
        member: &mut dyn FnMut(&[Value]) -> Option<String>,
        anchors: Vec<String>,
    );
}

/// [`Handle::one_moment`] with an answer.
pub(super) fn one_moment<T>(
    control: &mut (impl Handle + ?Sized),
    read: impl FnOnce(&mut dyn Handle) -> T,
) -> T {
    let mut read = Some(read);
    let mut answer = None;
    control.one_moment(&mut |control| answer = read.take().map(|read| read(control)));
    answer.expect("a read runs once")
}

/// What a host handle for a sandbox agent or history entry names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub sandbox: String,
    /// The sandbox's own key: a process key for a live agent, the
    /// conversation key for a history entry.
    pub key: String,
    pub history: bool,
}

impl crate::people::remote::Target for Target {
    const PREFIX: &'static str = "sandbox";
}

/// Each connection's handles for sandbox agents, alongside its own.
pub type Handles = crate::people::remote::Handles<Target>;

/// How a sandbox's answers are made safe to hand on.
const WRAPPING: Wrapping = Wrapping {
    key: sandbox_key,
    marker: "sandbox",
    removed: &["image_refs", "local_root"],
    emptied: &["cwd"],
};

/// Makes what a sandbox returned safe to hand on: every key it reported is
/// wrapped with its name, and one that cannot be (another sandbox's, or not
/// a key) is dropped, so a sandbox names only its own agents. Paths on its
/// side (`image_refs`, `local_root`, `cwd`) are removed: nothing on the host
/// may open them. Final references are marked as this sandbox's.
pub fn wrap(name: &str, value: &mut Value) {
    WRAPPING.wrap(name, value);
}

/// The sandbox's own key, for a key of this sandbox; refused for another's.
pub(super) fn unwrap_key<'a>(sandbox: &str, key: &'a str) -> Result<&'a str> {
    let (name, inner) =
        sandbox_identity(key).with_context(|| format!("Not a sandbox key: {key}"))?;
    ensure!(
        name == sandbox,
        "sandbox_unsupported: a key of sandbox {name} in a call about {sandbox}"
    );
    Ok(inner)
}

/// How long a forwarded method may take, every ask of it together: waits and
/// launches long, the rest short. The apps wait 180 s for the longest; its
/// answer, or that there is none, comes before they stop listening.
const BOUNDS: Bounds = Bounds {
    wait_max: 600,
    slow: &[
        "create_agent",
        "start_master",
        "resume_agent",
        "delete_agent",
        "close_agent",
        "kill_agent",
        "restart_agent",
        "close_idle_agent",
    ],
    long: Duration::from_secs(170),
    short: Duration::from_secs(60),
};

pub(super) fn timeout(method: &str, args: &Value) -> Duration {
    BOUNDS.timeout(method, args)
}

/// Routes one call, or `None` for the host to answer alone. What waits for a
/// sandbox takes no longer in all, the sandbox's start before it included.
pub fn route(control: &mut dyn Handle, name: &str, args: &Value) -> Result<Option<Value>> {
    let waits = name == "start_master" || super::link::WAITS.contains(&name);
    if waits && deadline::left().is_none() {
        let end = Instant::now() + timeout(name, args);
        return deadline::by(end, || route(control, name, args));
    }
    let Some(links) = super::link::links() else {
        return Ok(None);
    };
    // A launch naming a project just added is routed though no link exists
    // yet: `create` polls for it rather than wait for the supervisor's pass.
    // A sandbox's conversation named by key is never answered as unknown only
    // because its project's list cannot be read.
    if links.all().is_empty()
        && !matches!(
            name,
            "list_sandboxes" | "focus_sandbox_agent" | "create_agent" | "start_master"
        )
        && !(name == "list_history" && listings::names_a_sandbox(args))
    {
        return Ok(None);
    }
    let routed = match name {
        "list_sandboxes" => {
            let wire::ListSandboxes {} = serde_json::from_value(args.clone())?;
            Ok(serde_json::to_value(listings::list_sandboxes(&links)?)?)
        }
        "list_agents" => listings::list_agents(control, &links, args),
        "list_history" => listings::list_history(control, &links, args),
        "teams" => listings::teams(control, &links, args),
        "overview" => listings::overview(control, &links, args),
        "focus_sandbox_agent" => {
            attach::focus(control, &links, serde_json::from_value(args.clone())?)
        }
        "read_agent_file_image" => {
            let read: wire::ReadAgentFileImage = serde_json::from_value(args.clone())?;
            // The host's own agent's file is read here.
            let Some(target) = id_target(control, args)? else {
                return Ok(None);
            };
            let image = forward::forward(&links, &target, name, serde_json::to_value(read)?)?;
            Ok(serde_json::to_value(serde_json::from_value::<
                wire::AgentFileImage,
            >(image)?)?)
        }
        "read_agent_page" => {
            let read: wire::ReadAgentPage = serde_json::from_value(args.clone())?;
            let target = id_target(control, args)?
                .with_context(|| format!("{name} is for a sandbox agent"))?;
            let page = forward::forward(&links, &target, name, serde_json::to_value(read)?)?;
            Ok(serde_json::to_value(serde_json::from_value::<
                wire::AgentPage,
            >(page)?)?)
        }
        "screen" | "plan_history_deletion" | "keep_agents" => {
            if needs_sandbox(control, args) {
                control.require_owner(name)?;
            }
            match name {
                "plan_history_deletion" => return lifecycle::plan_deletion(control, &links, args),
                "keep_agents" => return teams::keys_call(control, &links, name, args, &["agents"]),
                _ => return forward::by_id(control, &links, name, args),
            }
        }
        "delete_history" => return lifecycle::delete_history(control, &links, args),
        // A call's output is the owner's to read, as a file is.
        "read_agent_tool" => {
            // The owner is asked here before anything is forwarded, and the call
            // names a conversation, never a handle.
            crate::people::handle::ask_tool(|| control.require_linked_owner(name), name, args)?;
            return forward::by_id(control, &links, name, args);
        }
        "answer_agent_approval" | "answer_agent_dialog" => {
            if needs_sandbox(control, args) {
                control.require_owner(name)?;
            }
            return forward::by_id(control, &links, name, args);
        }
        "read_agent"
        | "agent_place"
        | "read_agent_messages"
        | "prepare_agent_messages"
        | "read_agent_progress"
        | "read_agent_todos"
        | "read_agent_question"
        | "answer_agent_question"
        | "read_agent_approval"
        | "read_agent_dialog"
        | "send_message"
        | "send_image"
        | "interrupt_agent"
        | "close_agent"
        | "kill_agent"
        | "restart_agent"
        | "close_idle_agent"
        | "idle_agent_status"
        | "wait_for_agent"
        | "read_agent_history"
        | "resume_agent"
        | "agent_info"
        | "agent_commands"
        | "rename_agent" => return forward::by_id(control, &links, name, args),
        "deliver_first" => {
            let mut args = args.clone();
            if args["agent"]
                .as_str()
                .is_some_and(|key| sandbox_identity(key).is_some())
            {
                write_words(control, &mut args, "prompt")?;
            }
            return teams::keys_call(control, &links, name, &args, &["agent"]);
        }
        "mute_agents" => return teams::keys_call(control, &links, name, args, &["agents"]),
        // A sandbox manager's own setting is the sandbox's; the global one is
        // the host's, which every running sandbox follows.
        "set_team_updates" => return teams::set_team_updates(control, &links, args),
        // The sandbox's own worker keeps its agents' quiet turns.
        "quiet_schedule" => {
            let mut result = teams::keys_call(control, &links, name, args, &["agent"])?;
            // The answer names the agent as its sandbox's key.
            if let (Some(result), Some((sandbox, _))) = (
                result.as_mut(),
                args["agent"].as_str().and_then(sandbox_identity),
            ) {
                result["agent"] = result["agent"]
                    .as_str()
                    .and_then(|inner| vendetta_protocol::sandbox_key(sandbox, inner))
                    .map_or(Value::Null, Value::String);
            }
            return Ok(result);
        }
        "release_agents" => {
            return teams::keys_call(control, &links, name, args, &["agents", "manager"]);
        }
        "set_managers" => {
            return teams::keys_call(control, &links, name, args, &["agent", "managers"]);
        }
        "assign_agents" => {
            return teams::keys_call(control, &links, name, args, &["members", "manager"]);
        }
        "delete_agent" => {
            let result = teams::keys_call(control, &links, name, args, &["agent"]);
            // A container chat's notes between people stay here, with its sharer.
            if let Ok(Some(deleted)) = &result
                && deleted["deleted"] == true
                && let Some(key) = deleted["agent"].as_str()
            {
                crate::people::peers::notes::forget(key);
                // A declared agent the owner deleted is paused, and starts
                // fresh when they start it again.
                let _ = vendetta_agents::agents::bindings::forget_conversations(&[key.to_owned()]);
            }
            return result;
        }
        "team" => return teams::keys_call(control, &links, name, args, &["manager"]),
        "process_replaced" => {
            return teams::keys_call(control, &links, name, args, &["previous", "current"]);
        }
        // A project still recorded is asked in its sandbox; one removed, here.
        "process_gone" => {
            let recorded = args["process_key"]
                .as_str()
                .and_then(sandbox_identity)
                .is_some_and(|(sandbox, _)| {
                    super::projects::read(&vendetta_protocol_rt::state_directory())
                        .is_ok_and(|projects| projects.contains_key(sandbox))
                });
            if !recorded {
                return Ok(None);
            }
            return teams::keys_call(control, &links, name, args, &["process_key"]);
        }
        "read_final" => return read_final(&links, args),
        "cancel_prompt" => return cancel_prompt(control, &links, args),
        "create_agent" => return lifecycle::create(control, &links, args),
        "start_master" if vendetta_base::settings::person::is_person() => {
            let wire::StartMaster {} = serde_json::from_value(args.clone())?;
            Ok(serde_json::to_value(lifecycle::start_master(
                control, &links,
            )?)?)
        }
        "bind_session_profile" => {
            if id_target(control, args)?.is_some() {
                bail!("sandbox_unsupported: session profiles stay on the host");
            }
            return Ok(None);
        }
        "read_agent_file" => {
            if id_target(control, args)?.is_some() {
                bail!("sandbox_unsupported: A sandbox agent's files stay in the project sandbox");
            }
            return Ok(None);
        }
        _ => return Ok(None),
    };
    routed.map(Some)
}

pub(super) fn needs_sandbox(control: &dyn Handle, args: &Value) -> bool {
    id_target(control, args).ok().flatten().is_some()
        || args["agents"].as_array().is_some_and(|keys| {
            keys.iter()
                .any(|key| key.as_str().and_then(sandbox_identity).is_some())
        })
}

pub(super) fn id_target(control: &dyn Handle, args: &Value) -> Result<Option<Target>> {
    let Some(id) = args["id"].as_str() else {
        return Ok(None);
    };
    Ok(control.sandbox_handles().get(id).cloned())
}

pub(super) fn link(links: &Links, name: &str) -> Result<Arc<Link>> {
    links
        .get(name)
        .with_context(|| format!("sandbox_unavailable: sandbox {name} is not configured"))
}

/// A key of the host's own: a process or conversation here.
pub(super) fn host_key(key: &str) -> bool {
    process_identity(key).is_some() || vendetta_protocol::conversation_identity(key).is_some()
}

/// A sandbox's prompt, `NAME:<id>` as `prompts` lists it, withdrawn in its
/// sandbox; the owner's alone, as at home.
fn cancel_prompt(control: &mut dyn Handle, links: &Links, args: &Value) -> Result<Option<Value>> {
    let Some((name, id)) = args["prompt"]
        .as_str()
        .and_then(|prompt| prompt.split_once(':'))
    else {
        return Ok(None);
    };
    let Some(link) = links.get(name) else {
        return Ok(None);
    };
    control.require_owner_or_worker("cancel_prompt")?;
    let mut result = link.call(
        "cancel_prompt",
        json!({"prompt": id}),
        Duration::from_secs(60),
    )?;
    result["prompt"] = json!(format!("{name}:{id}"));
    Ok(Some(result))
}

fn read_final(links: &Links, args: &Value) -> Result<Option<Value>> {
    let Some((name, args)) = WRAPPING.final_reference(args) else {
        return Ok(None);
    };
    let mut result = link(links, &name)?.call("read_final", args, Duration::from_secs(60))?;
    wrap(&name, &mut result);
    Ok(Some(result))
}

pub(super) fn state_name(state: Option<SandboxState>) -> &'static str {
    match state {
        None => "absent",
        Some(SandboxState::Running) => "running",
        Some(SandboxState::Stopped) => "stopped",
        Some(SandboxState::Unreachable) => "unreachable",
        Some(SandboxState::Unavailable) => "unavailable",
        Some(SandboxState::Updating) => "updating",
    }
}
