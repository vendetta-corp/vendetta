//! Calls about sandbox agents, routed to their sandbox; listings merged with
//! the host's. Only the worker routes: it holds the links. A call the host
//! itself makes while serving another (`Control`'s depth) stays local.
//!
//! The host checks its caller's rights before forwarding, as it would for its
//! own agents; the sandbox then applies its own guards. What comes back is
//! untrusted: every key is wrapped with the link's own sandbox name.

mod attach;
mod forward;
pub mod groups;
mod lifecycle;
mod listings;
pub mod saved;
mod teams;
#[cfg(test)]
mod tests;

pub(crate) use listings::save_history;
pub use listings::{
    ENTRY_SERVER, last_reply, listed_as, prompts_by_id, sandbox_prompts, tags_of,
    working_sandbox_agents,
};
pub(super) use listings::{sandbox_listing, sandbox_tags};
#[cfg(test)]
pub(super) use {lifecycle::takes_chat, listings::prompts_of};

use super::link::{Link, Links};
use crate::people::handle::write_words;
use crate::people::page_names;
use crate::people::remote::{Bounds, Wrapping};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use vendetta_protocol::reach::{Asker, NAMES, Reach, reach};
use vendetta_protocol::rpc::{coordinator::WORKER_UNCERTAIN, people as wire};
use vendetta_protocol::{
    PageOwner, SandboxState, process_identity, prompt_sandbox, sandbox_identity, sandbox_key,
    sandbox_prompt,
};

/// What the sandbox route calls on a control handle, beyond people's own.
pub trait Handle: crate::people::handle::Handle {
    /// Runs `read` on one scan, taken now unless one is already in scope.
    fn one_moment(&mut self, read: &mut dyn FnMut(&mut dyn Handle));
    fn agent_caller(&mut self) -> Result<bool>;
    /// Whether an owner's call is theirs to the letter, or a plugin's of its own accord.
    fn decides_for_owner(&self) -> bool;
    fn worker_caller(&self) -> bool;
    /// Whether a create of the caller's may go on with the chat whose id it names.
    fn goes_on_with_a_chat(&mut self) -> Result<bool>;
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
    /// `send_message` for a sandbox's chat whose messages this host saves; none for one that goes
    /// as it always did, unless it was saved before.
    fn save_for_sandbox(
        &mut self,
        chat: Option<saved::Chat>,
        args: &Value,
    ) -> Result<Option<Value>>;
    /// A stop of the chat's agent begins: nothing is given to it meanwhile. The messages that wait.
    fn stop_begins(&mut self, chat: &saved::Chat) -> Vec<String>;
    /// That stop is over. When the agent `ends`, it takes back those that waited as it began.
    fn stop_over(&mut self, chat: &saved::Chat, waited: &[String], ends: bool);
    /// Saves the first message of the conversation a create begins: whether it is saved.
    fn save_first_for_sandbox(
        &mut self,
        provider: &str,
        chat: &str,
        conversation: &str,
        args: &Value,
        waits: bool,
    ) -> Result<bool>;
    /// The launch of `chat` in a sandbox, whose first message is saved: told that its agent runs,
    /// else the message ends with it.
    fn launching_in_sandbox(&self, chat: &str) -> Box<dyn FnOnce()>;
    /// Waits a while for that message to go, and says in the launch's `receipt` what became of it.
    fn first_went_in_sandbox(&mut self, chat: &str, manager: bool, receipt: &mut Value);
    /// `deliver_first` of one saved so; none for any other.
    fn first_for_sandbox(&mut self, args: &Value) -> Result<Option<Value>>;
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
    prompt: sandbox_prompt,
    prompt_of: prompt_sandbox,
    marker: "sandbox",
    removed: &["image_refs", "local_root", "takes_given"],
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

/// How long a forwarded method may take: waits and launches long, the rest short.
const BOUNDS: Bounds = Bounds {
    wait_max: 600,
    slow: &[
        "create_agent",
        "resume_agent",
        "delete_agent",
        "close_agent",
        "kill_agent",
        "restart_agent",
        "close_idle_agent",
    ],
    long: Duration::from_secs(180),
    short: Duration::from_secs(60),
};

pub(super) fn timeout(method: &str, args: &Value) -> Duration {
    BOUNDS.timeout(method, args)
}

/// The page the host names `named`, read in its sandbox; the copy a reply left
/// here, said to be one, while the sandbox cannot say how the page is.
pub(super) fn read_page(
    link: &Link,
    named: String,
    read: wire::ReadPage,
) -> Result<wire::PageFile> {
    let within = timeout("read_page", &Value::Null);
    match link.call("read_page", serde_json::to_value(read)?, within) {
        Ok(page) => Ok(wire::PageFile {
            page: named,
            sandbox: Some(link.sandbox.name.clone()),
            ..serde_json::from_value(page)?
        }),
        Err(error) if vendetta_protocol_rt::unanswered(&error) => match super::inside::page(&named)
        {
            Ok(data) => Ok(wire::PageFile {
                page: named,
                data,
                copy: true,
                person: None,
                sandbox: Some(link.sandbox.name.clone()),
            }),
            Err(_) if vendetta_protocol_rt::uncertain(&error) => {
                bail!("sandbox_unreachable: {} did not answer", link.sandbox.name)
            }
            Err(_) => Err(error),
        },
        Err(answer) => Err(answer),
    }
}

/// Asks a page's sandbox for its state, or to replace it. That the sandbox did
/// not answer is told as a code, which another worker or the app reads as that.
pub(super) fn page_state<R: vendetta_protocol::rpc::Request>(
    link: &Link,
    asked: &R,
) -> Result<R::Reply> {
    let within = timeout(R::METHOD, &Value::Null);
    match link.call(R::METHOD, asked.params()?, within) {
        Ok(state) => Ok(serde_json::from_value(state)?),
        Err(error) if vendetta_protocol_rt::uncertain(&error) => {
            bail!("{WORKER_UNCERTAIN}: {} did not answer", link.sandbox.name)
        }
        Err(answer) => Err(answer),
    }
}

/// Routes one call, or `None` for the host to answer alone.
pub fn route(control: &mut dyn Handle, name: &str, args: &Value) -> Result<Option<Value>> {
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
            control.require_owner(name)?;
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
            control.require_owner(name)?;
            let read: wire::ReadAgentPage = serde_json::from_value(args.clone())?;
            let target = id_target(control, args)?
                .with_context(|| format!("{name} is for a sandbox agent"))?;
            let asked = PageOwner {
                person: None,
                sandbox: target.sandbox.clone(),
            };
            page_names::check_own(page_names::known(), asked, &read.page)?;
            let page = forward::forward(&links, &target, name, serde_json::to_value(read)?)?;
            Ok(serde_json::to_value(serde_json::from_value::<
                wire::AgentPage,
            >(page)?)?)
        }
        "read_page" => {
            control.require_owner(name)?;
            let mut read: wire::ReadPage = serde_json::from_value(args.clone())?;
            let Some((link, page)) = links.page(&page_names::known(), &read.page) else {
                return Ok(None);
            };
            let named = std::mem::replace(&mut read.page, page);
            read.at = None;
            Ok(serde_json::to_value(read_page(&link, named, read)?)?)
        }
        "page_state" => {
            let mut read: wire::ReadPageState = serde_json::from_value(args.clone())?;
            let Some((link, page)) = links.page(&page_names::known(), &read.page) else {
                return Ok(None);
            };
            control.require_owner(name)?;
            let named = std::mem::replace(&mut read.page, page);
            read.at = None;
            let mut state = page_state(&link, &read)?;
            state.page = named;
            state.sandbox = Some(link.sandbox.name.clone());
            Ok(serde_json::to_value(state)?)
        }
        // Never kept here instead: the page's agent would not see it.
        "save_page_state" => {
            let mut save: wire::SavePageState = serde_json::from_value(args.clone())?;
            let Some((link, page)) = links.page(&page_names::known(), &save.page) else {
                return Ok(None);
            };
            control.require_owner(name)?;
            let named = std::mem::replace(&mut save.page, page);
            save.at = None;
            page_state(&link, &save)?;
            Ok(serde_json::to_value(wire::SavedPageState {
                page: named,
                sandbox: Some(link.sandbox.name.clone()),
            })?)
        }
        "plan_history_deletion" => {
            if needs_sandbox(control, args) {
                control.require_owner(name)?;
            }
            return lifecycle::plan_deletion(control, &links, args);
        }
        "delete_history" => return lifecycle::delete_history(control, &links, args),
        // A call's output is the owner's to read, as a file is.
        "read_agent_tool" | "read_agent_jobs" => {
            // The owner is asked here before anything is forwarded, and the call
            // names a conversation, never a handle.
            crate::people::handle::ask_tool(|| control.require_linked_owner(name), name, args)?;
            return forward::by_id(control, &links, name, args);
        }
        "deliver_first" => {
            let mut args = args.clone();
            if args["agent"]
                .as_str()
                .is_some_and(|key| sandbox_identity(key).is_some())
            {
                if let Some(delivered) = control.first_for_sandbox(&args)? {
                    return Ok(Some(delivered));
                }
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
            named_here(&mut result, args, "agent");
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
            // The sandbox hears the host's owner ask, whoever asked here.
            if args["exited"] == true {
                control.require_linked_owner(name)?;
            }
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
        // This host's inbox and log have the sandbox's chats.
        _ if vendetta_protocol::rpc::groups::CALLS.contains(&name)
            || vendetta_protocol::rpc::group_chats::OWNERS.contains(&name) =>
        {
            return Ok(None);
        }
        // The sandbox knows its agent's role, and asks this host for the text.
        "agent_instructions" => {
            let mut result = by_reach(control, &links, name, args)?;
            named_here(&mut result, args, "key");
            return Ok(result);
        }
        "read_agent_file" | "stage_agent_file" => {
            if id_target(control, args)?.is_some() {
                bail!("sandbox_unsupported: A sandbox agent's files stay in the project sandbox");
            }
            return Ok(None);
        }
        _ => return by_reach(control, &links, name, args),
    };
    routed.map(Some)
}

/// The agent `args` name in `field`, which its sandbox's answer names there by
/// its own key, as this host names it.
fn named_here(answer: &mut Option<Value>, args: &Value, field: &str) {
    if let (Some(answer), Some((sandbox, _))) =
        (answer, args[field].as_str().and_then(sandbox_identity))
    {
        answer[field] = answer[field]
            .as_str()
            .and_then(|inner| sandbox_key(sandbox, inner))
            .map_or(Value::Null, Value::String);
    }
}

/// A call with no rule of its own here, by what the table of every method says
/// of it: an agent's goes to the sandbox that runs it, and any other that names
/// a sandbox's agent is refused with why.
fn by_reach(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    name: &str,
    args: &Value,
) -> Result<Option<Value>> {
    let named = needs_sandbox(control, args);
    match reach(name) {
        Some(Reach::Agent(names, asker)) => {
            if named && asker == Asker::Owner {
                control.require_owner(name)?;
            }
            if names.contains(&"id") {
                forward::by_id(control, links, name, args)
            } else if let ["agents"] = names {
                teams::list_call(control, links, name, args, "agents")
            } else {
                teams::keys_call(control, links, name, args, names)
            }
        }
        Some(Reach::Here(why)) if named => {
            bail!("sandbox_unsupported: {name} is for this host's own agents: {why}")
        }
        _ => Ok(None),
    }
}

pub(super) fn needs_sandbox(control: &dyn Handle, args: &Value) -> bool {
    id_target(control, args).ok().flatten().is_some()
        || crate::people::remote::keys_in(args, NAMES)
            .into_iter()
            .any(|key| sandbox_identity(key).is_some())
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
    let Some((name, _)) = args["prompt"].as_str().and_then(prompt_sandbox) else {
        return Ok(None);
    };
    let Some(link) = links.get(name) else {
        return Ok(None);
    };
    control.require_owner_or_worker("cancel_prompt")?;
    let mut own = args.clone();
    WRAPPING.unwrap_prompts(name, "cancel_prompt", &mut own);
    let mut result = link.call("cancel_prompt", own, Duration::from_secs(60))?;
    WRAPPING.wrap_answer(name, "cancel_prompt", &mut result);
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
