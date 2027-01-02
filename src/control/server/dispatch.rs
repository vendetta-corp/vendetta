//! Supervised plugin, UI, service, secret, proxy, tools, picture,
//! annotation, and tailnet RPC handlers.

use super::auth::{
    Peer, caller_agent, expose_role, filler_process, git_proxy_role, pictures_role, proxy_role,
    secrets_caller, secrets_plugin, service_caller, tools_caller, tools_role,
};
use super::connection::Writer;
use super::hub::{Hub, actions, deliver_notifications, notification_delivered, test_notification};
use super::session::{answer, arguments, done};
use crate::control::methods::Control;

use super::session::Registrations;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    ops::ControlFlow,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};
use vendetta_base::peer::while_connected;
use vendetta_plugins::Supervision;
use vendetta_protocol::{Event, rpc::plugins as rpc_plugins};

pub(super) struct DispatchContext<'a> {
    pub(super) control: &'a mut Control,
    pub(super) peer: &'a Peer,
    pub(super) connection: u64,
    pub(super) reporter: bool,
    pub(super) as_proxy: Option<&'a str>,
    pub(super) fleet_caller: Option<Value>,
    pub(super) hub: &'a Arc<Mutex<Hub>>,
    pub(super) supervision: &'a Supervision,
    pub(super) stop: &'a AtomicBool,
    pub(super) writer: &'a Writer,
}

pub(super) fn try_handle(
    method: &str,
    params: Value,
    ctx: DispatchContext<'_>,
    reg: &mut Registrations,
) -> ControlFlow<Result<Value>, Value> {
    let DispatchContext {
        control,
        peer,
        connection,
        reporter,
        as_proxy,
        fleet_caller,
        hub,
        supervision,
        stop,
        writer,
    } = ctx;
    let Registrations {
        proxy_reported,
        git_reported,
        shares_reported,
        tools_reported,
        declared_providers,
        published_ui,
        declared_services,
        declared_harness,
        tailnet_reported,
        exposed_public,
        annotated,
    } = reg;
    let supervised = |method: &str| {
        peer.plugin()
            .with_context(|| format!("{method} is only available to supervised plugins"))
    };
    let ui_plugin = |method: &str| {
        let plugin = supervised(method)?;
        ensure!(
            plugin != vendetta_plugins::ui::WORKER,
            "{method}: the name {plugin} is the worker's own"
        );
        Ok::<_, anyhow::Error>(plugin)
    };
    let result = match method {
        "actions" => actions(hub, params),
        "set_harness" => (|| -> Result<Value> {
            let (plugin, start) = peer.harness_plugin().context(
                "set_harness is only available to the supervised plugin that serves a harness",
            )?;
            vendetta_agents::agents::harness_plugins::bounded(&params["declaration"])?;
            let args: rpc_plugins::SetHarness = arguments(params).context("Invalid declaration")?;
            vendetta_agents::agents::harness_plugins::set(
                &plugin,
                peer.pid,
                &start,
                connection,
                args.declaration,
            )?;
            *declared_harness = true;
            // An accepted declaration is the harness plugin's health.
            supervision.report(&plugin, "running")?;
            done()
        })(),
        "set_providers" => (|| -> Result<Value> {
            let plugin = supervised("set_providers")?;
            let args: rpc_plugins::SetProviders = arguments(params)?;
            vendetta_people::people::connections::set(
                connection,
                &plugin,
                &serde_json::to_value(args.providers)?,
            )?;
            *declared_providers = true;
            vendetta_people::people::connections::plumb(
                &vendetta_protocol_rt::state_directory(),
                &vendetta_people::people::connections::sandboxes(),
            );
            done()
        })(),
        "ui_set_contributions" => (|| -> Result<Value> {
            let plugin = ui_plugin("ui_set_contributions")?;
            let args: vendetta_protocol::rpc::ui::UiSetContributions =
                serde_json::from_value(params)?;
            *published_ui = true;
            if vendetta_plugins::ui::set_contributions(
                connection,
                &plugin,
                &serde_json::to_value(&args.contributions)?,
                &serde_json::to_value(&args.on_demand)?,
                &serde_json::to_value(&args.fresh)?,
            )? {
                hub.lock().unwrap().publish(&Event::Ui { plugin });
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "ui_set_page" => (|| -> Result<Value> {
            let plugin = ui_plugin("ui_set_page")?;
            let args: vendetta_protocol::rpc::ui::UiSetPage = serde_json::from_value(params)?;
            *published_ui = true;
            if vendetta_plugins::ui::set_page(connection, &plugin, &serde_json::to_value(&args)?)? {
                hub.lock().unwrap().publish(&Event::Ui {
                    plugin: plugin.clone(),
                });
            }
            let read = vendetta_plugins::ui::last_read(&plugin, &args.page);
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::PageSet {
                read_ms: read.map(|ago| ago.as_millis() as u64),
            })?)
        })(),
        "ui_remove_page" => (|| -> Result<Value> {
            let plugin = ui_plugin("ui_remove_page")?;
            let args: vendetta_protocol::rpc::ui::UiRemovePage = serde_json::from_value(params)?;
            if vendetta_plugins::ui::remove_page(connection, &plugin, &args.page) {
                hub.lock().unwrap().publish(&Event::Ui { plugin });
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "ui_page_keys" => (|| -> Result<Value> {
            ui_plugin("ui_page_keys")?;
            let args: vendetta_protocol::rpc::ui::UiPageKeys = serde_json::from_value(params)?;
            if crate::plugins::page_letters::set_taken(args.taken.into_iter().collect())? {
                hub.lock().unwrap().publish(&Event::Ui {
                    plugin: vendetta_plugins::ui::WORKER.to_owned(),
                });
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "ui_contributions" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::UiContributions = serde_json::from_value(params)?;
            let mut list = if use_fleet(control)
                && let Some(workers) = crate::worker::fleet::plugin_offers()
            {
                let mut merged = vendetta_base::link::offers::merge_contributions(&workers);
                let remote: std::collections::HashSet<String> = merged
                    .contributions
                    .iter()
                    .map(|c| c.plugin.clone())
                    .collect();
                let local = vendetta_plugins::ui::contributions();
                for c in local.contributions {
                    if !remote.contains(&c.plugin) {
                        merged.contributions.push(c);
                    }
                }
                merged.contributions.sort_by(|a, b| {
                    a.contribution
                        .slot
                        .cmp(&b.contribution.slot)
                        .then(a.contribution.order.cmp(&b.contribution.order))
                        .then(a.plugin.cmp(&b.plugin))
                        .then(a.contribution.id.cmp(&b.contribution.id))
                });
                merged
            } else {
                vendetta_plugins::ui::contributions()
            };
            crate::plugins::page_letters::give(&mut list);
            Ok(serde_json::to_value(list)?)
        })(),
        // A refusal answers the call; the connection keeps serving.
        "ui_page" => (|| -> Result<Value> {
            let mut args: vendetta_protocol::rpc::ui::UiPage = serde_json::from_value(params)?;
            let marked = vendetta_base::link::offers::page_worker(&args.page)
                .map(|(w, inner)| (w.to_owned(), inner.to_owned()));
            if control.own_alone() {
                args.page = vendetta_plugins::ui::own_page(&args.plugin, args.page);
            } else if use_fleet(control)
                && (marked.is_some() || !vendetta_plugins::ui::runs(&args.plugin))
                && let Some(workers) = crate::worker::fleet::plugin_offers()
            {
                let picked = if let Some((ref target_id, ref inner)) = marked {
                    args.page = inner.clone();
                    vendetta_base::link::offers::pick_ui_plugin_at(
                        &workers,
                        &args.plugin,
                        target_id,
                    )
                } else {
                    vendetta_base::link::offers::pick_ui_plugin(&workers, &args.plugin)
                };
                match picked {
                    vendetta_base::link::offers::UiPick::Linked { worker_id, .. }
                        if !worker_id.is_empty() =>
                    {
                        let mut answer = crate::worker::fleet::call_worker(
                            &worker_id,
                            "ui_page",
                            serde_json::to_value(&args)?,
                            None,
                        )?;
                        if marked.is_some() {
                            vendetta_base::link::offers::mark_page_links(
                                &mut answer,
                                &args.plugin,
                                &worker_id,
                            );
                        }
                        return Ok(answer);
                    }
                    vendetta_base::link::offers::UiPick::Away { message, .. } => {
                        bail!("worker_unreachable: {message}");
                    }
                    vendetta_base::link::offers::UiPick::None if marked.is_some() => {
                        bail!("ui_page_unknown: {} has no page {}", args.plugin, args.page);
                    }
                    _ => {}
                }
            }
            let (plugin, page) = (args.plugin.as_str(), args.page.as_str());
            // A page built again on each whole read: ask, and wait for
            // the plugin to set it once more.
            if args.since.is_none()
                && let Some(sets) = vendetta_plugins::ui::fresh(plugin, page)
            {
                want_page(hub, plugin, page, || {
                    vendetta_plugins::ui::fresh(plugin, page).is_some_and(|now| now == sets)
                });
            }
            // A page its plugin builds on request: ask, and wait for it.
            if vendetta_plugins::ui::wanted(plugin, page) {
                want_page(hub, plugin, page, || {
                    vendetta_plugins::ui::wanted(plugin, page)
                });
            }
            vendetta_plugins::ui::reading(plugin, page);
            Ok(serde_json::to_value(vendetta_plugins::ui::read_page(
                plugin, page, args.since,
            )?)?)
        })(),
        // Any caller of this user's, agents included: the apps act
        // through the plugin serving them, which checks the device's context.
        "ui_call" => (|| -> Result<Value> {
            let mut asked: vendetta_protocol::rpc::ui::UiCall = serde_json::from_value(params)?;
            let marked = asked
                .page
                .as_deref()
                .and_then(vendetta_base::link::offers::page_worker)
                .map(|(w, inner)| (w.to_owned(), inner.to_owned()));
            if let Some((_, ref inner)) = marked {
                asked.page = Some(inner.clone());
            }
            let params = serde_json::to_value(&asked)?;
            let chat_worker = vendetta_base::link::offers::context_worker(&params);
            if use_fleet(control)
                && (marked.is_some()
                    || chat_worker.is_some()
                    || !vendetta_plugins::ui::runs(&asked.plugin))
                && let Some(workers) = crate::worker::fleet::plugin_offers()
            {
                let picked = if let Some((ref target_id, _)) = marked {
                    vendetta_base::link::offers::pick_ui_plugin_at(
                        &workers,
                        &asked.plugin,
                        target_id,
                    )
                } else {
                    vendetta_base::link::offers::pick_ui_plugin_for_chat(
                        &workers,
                        &asked.plugin,
                        chat_worker,
                    )
                };
                match picked {
                    vendetta_base::link::offers::UiPick::Linked { worker_id, .. }
                        if !worker_id.is_empty() =>
                    {
                        let caller = control.call("caller_identity", json!({}))?;
                        let mut answer = crate::worker::fleet::call_worker(
                            &worker_id,
                            "ui_call",
                            params,
                            Some(caller),
                        )?;
                        let default_id = match vendetta_base::link::offers::pick_ui_plugin(
                            &workers,
                            &asked.plugin,
                        ) {
                            vendetta_base::link::offers::UiPick::Linked { worker_id, .. } => {
                                Some(worker_id)
                            }
                            _ => None,
                        };
                        if marked.is_some() || default_id.as_deref() != Some(worker_id.as_str()) {
                            vendetta_base::link::offers::mark_page_links(
                                &mut answer,
                                &asked.plugin,
                                &worker_id,
                            );
                        }
                        return Ok(answer);
                    }
                    vendetta_base::link::offers::UiPick::Away { message, .. } => {
                        bail!("worker_unreachable: {message}");
                    }
                    vendetta_base::link::offers::UiPick::None if marked.is_some() => {
                        bail!("ui_unknown: no plugin {} publishes UI", asked.plugin);
                    }
                    _ => {}
                }
            }
            let caller = if control.is_coordinator_link() && control.is_linked_owner() {
                fleet_caller.ok_or_else(|| anyhow::anyhow!("ui_call over link requires caller"))?
            } else {
                control.call("caller_identity", json!({}))?
            };
            let (call, plugin, answer, time) = vendetta_plugins::ui::begin(&params, caller)?;
            hub.lock().unwrap().publish(&Event::UiCall { call, plugin });
            let answer = vendetta_plugins::ui::wait(call, &answer, time)?;
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Passed(
                answer,
            ))?)
        })(),
        // A supervised plugin prompts an agent in its own name: the
        // chat shows the prompt as its, never as the owner's.
        "plugin_prompt" => (|| -> Result<Value> {
            let plugin = supervised("plugin_prompt")?;
            let args: rpc_plugins::PluginPrompt = arguments(params)?;
            let label = match args.label.as_deref() {
                Some(label) => {
                    let label = label.trim();
                    ensure!(
                        !label.is_empty()
                            && label.chars().count() <= 40
                            && !label.chars().any(char::is_control),
                        "plugin_prompt's label is 1 to 40 characters, one line"
                    );
                    label.to_owned()
                }
                None => plugin,
            };
            control.send_as_plugin(&args.id, &args.text, &label, args.require_idle)
        })(),
        // Any caller of this user's, agents included: a plugin's own
        // command, with who asks as the socket's peer shows it.
        "plugin_call" => (|| -> Result<Value> {
            let args: rpc_plugins::PluginCall = arguments(params)?;
            let caller = control.call("caller_identity", json!({}))?;
            // Inside a sandbox, a plugin that runs on the host: its host answers.
            if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_some()
                && !vendetta_plugins::ui::runs(&args.plugin)
            {
                let payload = json!({"plugin": args.plugin, "action": args.action,
                        "args": args.args, "caller": vendetta_people::people::sandboxes::inside::with_place(caller)});
                ensure!(
                    payload.to_string().len() <= 80 * 1024,
                    "plugin_call args: at most 64 KiB"
                );
                let (call, answer) =
                    vendetta_people::people::sandboxes::host_calls::begin(payload)?;
                hub.lock().unwrap().publish(&Event::HostCall { call });
                return vendetta_people::people::sandboxes::host_calls::wait(call, &answer);
            }
            let (call, plugin, answer) =
                vendetta_plugins::ui::begin_command(&serde_json::to_value(&args)?, caller)?;
            hub.lock().unwrap().publish(&Event::UiCall { call, plugin });
            vendetta_plugins::ui::wait(call, &answer, rpc_plugins::COMMAND_TIME)
        })(),
        // In a sandbox, its host's link calls the services that take it.
        vendetta_people::people::remote_services::METHOD => (|| -> Result<Value> {
            ensure!(reporter, "{method} is only for this sandbox's host");
            let peer = writer.peer()?;
            while_connected(&peer, stop, |stop| {
                vendetta_people::people::remote_services::serve(
                    vendetta_protocol::Remote::Host,
                    params,
                    stop,
                )
                .map(vendetta_protocol::rpc::ui::Passed)
                .and_then(|answer| Ok(serde_json::to_value(answer)?))
            })
        })(),
        // In a sandbox, its host's link reads and answers plugin commands.
        "host_take" | "host_reply" | "host_calls" => (|| -> Result<Value> {
            ensure!(reporter, "{method} is only for this sandbox's host");
            if method == "host_calls" {
                let _: vendetta_protocol::rpc::ui::HostCalls = serde_json::from_value(params)?;
                return Ok(serde_json::to_value(
                    vendetta_people::people::sandboxes::host_calls::held(),
                )?);
            }
            if method == "host_take" {
                let args: vendetta_protocol::rpc::ui::HostTake = serde_json::from_value(params)?;
                let taken = vendetta_people::people::sandboxes::host_calls::take(args.call)?;
                let taken: vendetta_protocol::rpc::ui::HostCall = serde_json::from_value(taken)?;
                return Ok(serde_json::to_value(taken)?);
            }
            let args: vendetta_protocol::rpc::ui::HostReply = serde_json::from_value(params)?;
            let result = replied(args.result, args.error);
            vendetta_people::people::sandboxes::host_calls::reply(args.call, result)?;
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // In a sandbox, its host's link asks after a caller its copy of the
        // agents does not name yet: looked for again in a fresh scan.
        "agent_known" => (|| -> Result<Value> {
            ensure!(reporter, "agent_known is only for this sandbox's host");
            let args: vendetta_protocol::rpc::ui::AgentKnown = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::ui::KnownAgent {
                    agent: control.known_agent(&args.key),
                },
            )?)
        })(),
        "transcript_part" => (|| -> Result<Value> {
            ensure!(reporter, "{method} is only for this sandbox's host");
            let args: vendetta_protocol::rpc::ui::TranscriptPart = serde_json::from_value(params)?;
            answer(vendetta_agents::agents::message_log::sandboxes::part(
                &args,
            )?)
        })(),
        "ui_take" => (|| -> Result<Value> {
            supervised("ui_take")?;
            let args: vendetta_protocol::rpc::ui::UiTake = serde_json::from_value(params)?;
            let taken = vendetta_plugins::ui::take(connection, args.call)?;
            let taken: vendetta_protocol::rpc::ui::Taken = serde_json::from_value(taken)?;
            Ok(serde_json::to_value(taken)?)
        })(),
        "ui_reply" => (|| -> Result<Value> {
            supervised("ui_reply")?;
            let args: vendetta_protocol::rpc::ui::UiReply = serde_json::from_value(params)?;
            let result = replied(args.result, args.error);
            vendetta_plugins::ui::reply(connection, args.call, result)?;
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "provider_inherits" => (|| -> Result<Value> {
            let _: rpc_plugins::ProviderInherits = arguments(params)?;
            answer(vendetta_people::people::connections::inherits())
        })(),
        "set_services" => (|| -> Result<Value> {
            let plugin = supervised("set_services")?;
            let args: rpc_plugins::SetServices = arguments(params)?;
            // The coordinator's plugin serves the coordinator, never this
            // worker's plugins: only which of its chats are bound to a
            // conversation, under its own name, so a deletion here
            // deletes its chats too (docs/dev/coordinator-apps.md, "Calls").
            if plugin.starts_with("coordinator-")
                && !args.services.iter().all(|service| {
                    service.name == plugin
                        && service.events.is_empty()
                        && service
                            .methods
                            .iter()
                            .all(|method| method.name == vendetta_protocol::services::BOUND_TOPICS)
                })
            {
                return done();
            }
            vendetta_plugins::services::set(connection, &plugin, &args.services)?;
            *declared_services = true;
            hub.lock().unwrap().publish(&Event::Services);
            done()
        })(),
        "services" => (|| -> Result<Value> {
            let _: rpc_plugins::ListServices = arguments(params)?;
            let mut list = vendetta_plugins::services::listing();
            if use_fleet(control)
                && let Some(workers) = crate::worker::fleet::plugin_offers()
            {
                let remote = vendetta_base::link::offers::merge_services(&workers);
                crate::worker::fleet::merge_into_local_services(&mut list, remote);
            }
            answer(list)
        })(),
        "plugin_offers" => (|| -> Result<Value> {
            let _: rpc_plugins::PluginOffers = arguments(params)?;
            answer(local_plugin_offers())
        })(),
        // Another of the owner's workers, which `refuse_linked` let through.
        method if super::auth::cards(method) && control.is_coordinator_link() => {
            crate::worker::cards::for_another(method, params, stop)
        }
        vendetta_protocol::secrets::SECRET_CALLER => (|| -> Result<Value> {
            let listed = super::ensure_listed();
            let agent = (!reporter && secrets_plugin(peer).is_none())
                .then(|| control.calling_agent())
                .flatten();
            if agent.is_none() {
                listed?;
            }
            let agent = agent.ok_or_else(|| {
                anyhow::anyhow!("owner_only: secret_caller is for agents of this worker")
            })?;
            let process_key = agent["process_key"].as_str().unwrap_or_default();
            vendetta_secrets::methods::serve_caller(
                vendetta_people::secrets::worker(),
                &params,
                process_key,
            )
        })(),
        vendetta_protocol::secrets::SECRET_FILL => (|| -> Result<Value> {
            let secrets = vendetta_people::secrets::worker();
            let filler = !reporter
                && secrets_plugin(peer).is_none()
                && control.not_agent_check().is_ok()
                && filler_process(secrets, peer.pid);
            if !filler {
                anyhow::bail!(
                    "owner_only: secret_fill is for the systemd units (macOS: launchd jobs) [secrets] fillers names, run by no agent"
                );
            }
            let args = vendetta_secrets::methods::fill_args(params)?;
            let agent = secrets
                .caller_process(&args.caller)
                .and_then(|key| caller_agent(&mut *control, &key))
                .map(|(_, agent)| agent)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "secrets_denied: the caller token names no running agent of this worker"
                    )
                })?;
            let peer = writer.peer()?;
            while_connected(&peer, stop, |stop| {
                vendetta_secrets::methods::serve_fill(secrets, &agent, args, stop)
            })
        })(),
        vendetta_protocol::secrets::SECRET_RUN => (|| -> Result<Value> {
            let who = secrets_caller(&mut *control, peer, reporter)?;
            let peer = writer.peer()?;
            while_connected(&peer, stop, |stop| match who {
                Ok(vendetta_secrets::Who::Agent(agent)) => crate::control::owner_run::serve(
                    &mut *control,
                    vendetta_people::secrets::worker(),
                    &agent,
                    params,
                    stop,
                ),
                Ok(vendetta_secrets::Who::Owner) => {
                    Err(anyhow::anyhow!("owner_only: secret_run is for agents"))
                }
                Ok(_) => Err(anyhow::anyhow!(
                    "owner_only: secret_run: a plugin does not ask the owner to run commands"
                )),
                Err(why) => Err(anyhow::anyhow!("owner_only: secret_run: {why}")),
            })
        })(),
        method if vendetta_secrets::methods::serves(method) => (|| -> Result<Value> {
            use crate::worker::cards;
            use vendetta_protocol::secrets::{self as wire, SECRET_DECIDE, SECRET_REQUESTS};
            use vendetta_secrets::methods;
            let named = params["also"].as_array().into_iter().flatten();
            ensure!(
                !control.own_alone()
                    || !named
                        .filter_map(Value::as_str)
                        .chain(params["request"].as_str())
                        .any(cards::elsewhere),
                "{}",
                crate::worker::fleet::OWN_ALONE
            );
            let who = secrets_caller(&mut *control, peer, reporter)?;
            let secrets = vendetta_people::secrets::worker();
            let request = params["request"].as_str().map(str::to_owned);
            let several = params["also"]
                .as_array()
                .is_some_and(|also| !also.is_empty());
            if method == SECRET_DECIDE && several {
                let who = methods::decider(secrets, method, &who)?;
                let over_ssh = || control.over_ssh();
                return cards::decide_each(arguments(params)?, &who, over_ssh, |args| {
                    methods::serve_as(secrets, SECRET_DECIDE, json!(args), &who, stop)
                });
            }
            if method == SECRET_DECIDE && request.as_deref().is_some_and(cards::elsewhere) {
                let who = methods::decider(secrets, method, &who)?;
                return cards::decide(arguments(params)?, &who, || control.over_ssh());
            }
            // Every other worker's cards beside this one's.
            let decider = (method == SECRET_REQUESTS)
                .then(|| methods::decider(secrets, method, &who).ok())
                .flatten();
            let own = match &decider {
                Some(decider) if !methods::has_own(secrets, decider) => {
                    let _: wire::RequestsArgs = arguments(params)?;
                    json!(wire::RequestsAnswer::default())
                }
                _ => while_connected(&writer.peer()?, stop, |stop| {
                    methods::serve(secrets, method, params, who, stop)
                })?,
            };
            let Some(decider) = decider else {
                return Ok(own);
            };
            if control.own_alone() {
                return answer(cards::own(serde_json::from_value(own)?));
            }
            answer(cards::requests(
                serde_json::from_value(own)?,
                &decider,
                request.as_deref(),
                || control.over_ssh(),
            ))
        })(),
        // Whoever the method names: checked here, from the kernel's peer.
        "service_call" => (|| -> Result<Value> {
            if control.is_coordinator_link() && !control.is_linked_owner() {
                anyhow::bail!("owner_only: service_call is only for the owner's workers");
            }
            if let Some(at) = params.get("at").filter(|at| !at.is_null()) {
                serde_json::from_value::<vendetta_protocol::At>(at.clone())
                    .context("at is {sandbox: NAME}, {sandboxes: \"all\"}, or {person: NAME}")?;
            }
            let args: rpc_plugins::CallService = arguments(params)?;
            let (service, method) = (args.service.as_str(), args.method.as_str());
            let deadline = args.deadline_ms.map(Duration::from_millis);
            // Another worker's copy: a sandbox's, every sandbox's, or a person's.
            if let Some(at) = &args.at {
                control.owner_check().map_err(|why| {
                        anyhow::anyhow!(
                            "service_refused: only supervised plugins and the owner call another worker's services: {why}"
                        )
                    })?;
                return vendetta_people::people::remote_services::call(
                    at,
                    service,
                    method,
                    args.args.clone(),
                    deadline,
                );
            }
            // A person's plugins may use the admin's copy.
            if let Some(plugin) = peer.plugin()
                && let Some(route) =
                    vendetta_people::people::shared_services::route(service, method)
            {
                let publish = |event: &Event| hub.lock().unwrap().publish(event);
                let peer = writer.peer()?;
                let caller = vendetta_protocol::Caller {
                    kind: vendetta_protocol::CallerKind::Plugin,
                    plugin: Some(plugin),
                    on_behalf: None,
                };
                return while_connected(&peer, stop, |stop| {
                    vendetta_people::people::shared_services::call(
                        route,
                        service,
                        method,
                        args.args.clone(),
                        deadline,
                        stop,
                        |args, stop| {
                            vendetta_plugins::services::call(
                                &publish, service, method, args, caller, deadline, stop,
                            )
                        },
                    )
                });
            }
            let plugin = as_proxy.map(str::to_owned).or_else(|| peer.plugin());
            // Skip querying fleet offers when the method is served locally, is not
            // `fill`, and has no active session pin.
            let local_fast = vendetta_plugins::services::local_method_flags(service, method)
                .is_some_and(|(fill, session_key)| {
                    !fill
                        && session_key.as_deref().is_none_or(|key| {
                            args.args.get(key).and_then(Value::as_str).is_none_or(|id| {
                                crate::worker::fleet::sessions().get(service, id).is_none()
                            })
                        })
                });
            // Route across the fleet by the one rule when linked (not coordinator_link,
            // own_alone, whole_calls, or contained).
            if !local_fast
                && use_fleet(control)
                && let Some(workers) = crate::worker::fleet::plugin_offers()
            {
                use vendetta_base::link::offers::{self, ServicePick, SessionPick};
                let call_args = if args.args.is_null() {
                    json!({})
                } else {
                    args.args.clone()
                };
                let forward_params = || {
                    let mut p = json!({"service": service, "method": method, "args": call_args});
                    if let Some(ms) = args.deadline_ms {
                        p["deadline_ms"] = json!(ms);
                    }
                    p
                };
                let check_remote_caller =
                    |control: &mut Control, callers: &[vendetta_protocol::CallerKind]| {
                        service_caller(control, plugin.clone(), callers).map_err(|why| {
                            anyhow::anyhow!(
                                "service_refused: {service} {method} is not for this caller{why}"
                            )
                        })
                    };
                match offers::pick_service_with_session(
                    &workers,
                    crate::worker::fleet::sessions(),
                    service,
                    method,
                    &call_args,
                ) {
                    SessionPick::Pinned(target) if !target.worker_id.is_empty() => {
                        let caller = check_remote_caller(&mut *control, &target.method.callers)?;
                        return crate::worker::fleet::call_worker(
                            &target.worker_id,
                            "service_call",
                            forward_params(),
                            Some(serde_json::to_value(&caller)?),
                        );
                    }
                    SessionPick::Away { message, .. } => {
                        bail!("worker_unreachable: {message}");
                    }
                    SessionPick::Gone => {
                        bail!("service_gone: its plugin stopped");
                    }
                    SessionPick::Normal(ServicePick::Linked(targets))
                        if !targets[0].worker_id.is_empty()
                            || (targets[0].method.fill && targets.len() > 1) =>
                    {
                        let publish = |event: &Event| hub.lock().unwrap().publish(event);
                        let mut invoke = |target: &offers::ServiceTarget| -> Result<Value> {
                            let caller =
                                check_remote_caller(&mut *control, &target.method.callers)?;
                            if target.worker_id.is_empty() {
                                let peer = writer.peer()?;
                                while_connected(&peer, stop, |stop| {
                                    vendetta_plugins::services::call(
                                        &publish,
                                        service,
                                        method,
                                        args.args.clone(),
                                        caller,
                                        deadline,
                                        stop,
                                    )
                                })
                            } else {
                                crate::worker::fleet::call_worker(
                                    &target.worker_id,
                                    "service_call",
                                    forward_params(),
                                    Some(serde_json::to_value(&caller)?),
                                )
                            }
                        };
                        if targets[0].method.fill && targets.len() > 1 {
                            let mut merged: Option<Value> = None;
                            let mut first_err = None;
                            for target in &targets {
                                match invoke(target) {
                                    Ok(answer) => {
                                        merged = Some(match merged {
                                            Some(acc) => offers::fill(acc, answer),
                                            None => answer,
                                        });
                                    }
                                    Err(err) if first_err.is_none() => first_err = Some(err),
                                    Err(_) => {}
                                }
                            }
                            return match merged {
                                Some(value) => Ok(value),
                                None => Err(first_err.unwrap_or_else(|| {
                                    anyhow::anyhow!("service_unknown: no service {service}")
                                })),
                            };
                        }
                        let target = &targets[0];
                        let answer = invoke(target)?;
                        if let Some(id) = offers::session_id(&target.method, &call_args, &answer) {
                            crate::worker::fleet::sessions().pin(service, id, &target.worker_id);
                        }
                        return Ok(answer);
                    }
                    SessionPick::Normal(ServicePick::Away { message, .. }) => {
                        bail!("worker_unreachable: {message}");
                    }
                    _ => {}
                }
            }
            let allowed =
                vendetta_plugins::services::callers(service, method).map_err(|error| {
                    let config = vendetta_base::config::load_current().ok();
                    starting(service, error, config.as_ref().map(|c| &c.plugins))
                })?;
            let caller =
                if control.is_coordinator_link() && control.is_linked_owner() && plugin.is_none() {
                    let raw = fleet_caller.ok_or_else(|| {
                        anyhow::anyhow!("service_refused: {service} {method} requires caller")
                    })?;
                    let remote: vendetta_protocol::Caller =
                        serde_json::from_value(raw).map_err(|_| {
                            anyhow::anyhow!("service_refused: {service} {method} invalid caller")
                        })?;
                    if remote.kind != vendetta_protocol::CallerKind::Worker
                        && !allowed.contains(&remote.kind)
                    {
                        bail!("service_refused: {service} {method} is not for this caller");
                    }
                    remote
                } else {
                    service_caller(&mut *control, plugin, &allowed).map_err(|why| {
                        anyhow::anyhow!(
                            "service_refused: {service} {method} is not for this caller{why}"
                        )
                    })?
                };
            let publish = |event: &Event| hub.lock().unwrap().publish(event);
            let peer = writer.peer()?;
            let answer = while_connected(&peer, stop, |stop| {
                vendetta_plugins::services::call(
                    &publish,
                    service,
                    method,
                    args.args.clone(),
                    caller,
                    deadline,
                    stop,
                )
            })?;
            if use_fleet(control)
                && let Some(decl) = vendetta_plugins::services::listing()
                    .services
                    .into_iter()
                    .find(|s| s.name == service)
                    .and_then(|s| s.methods.into_iter().find(|m| m.name == method))
                && let Some(id) =
                    vendetta_base::link::offers::session_id(&decl, &args.args, &answer)
            {
                crate::worker::fleet::sessions().pin(service, id, "");
            }
            Ok(answer)
        })(),
        "service_take" => (|| -> Result<Value> {
            supervised("service_take")?;
            let args: rpc_plugins::TakeServiceCall = arguments(params)?;
            answer(vendetta_plugins::services::take(connection, args.call)?)
        })(),
        "service_reply" => (|| -> Result<Value> {
            supervised("service_reply")?;
            let args: rpc_plugins::ReplyServiceCall = arguments(params)?;
            let result = match args.error {
                Some(error) => Err(error.chars().take(400).collect()),
                None => Ok(args.result),
            };
            vendetta_plugins::services::reply(connection, args.call, result)?;
            done()
        })(),
        // A change in what a plugin's service serves, for the events
        // its declaration names.
        "raise_event" => (|| -> Result<Value> {
            supervised("raise_event")?;
            let args: rpc_plugins::RaiseEvent = arguments(params)?;
            let kind = args.kind.as_str();
            ensure!(
                vendetta_plugins::services::raises(connection, kind),
                "raise_event: no service of this plugin's raises {kind:?}"
            );
            let event = match kind {
                "tasks" => Event::Tasks,
                _ => bail!("raise_event: {kind:?} is not a plugin's to raise"),
            };
            hub.lock().unwrap().publish(&event);
            done()
        })(),
        // A plugin's own schedules, by its name as the id's prefix.
        "schedule_upsert" | "schedule_remove" => (|| -> Result<Value> {
            let plugin = supervised(method)?;
            if method == "schedule_upsert" {
                let args: rpc_plugins::UpsertSchedule = arguments(params)?;
                answer(vendetta_scheduler::plugin_upsert(
                    &vendetta_projects::scheduling::Worker,
                    &plugin,
                    args.schedule,
                )?)
            } else {
                let args: rpc_plugins::RemoveSchedule = arguments(params)?;
                answer(rpc_plugins::Removed {
                    removed: vendetta_scheduler::plugin_remove(
                        &vendetta_projects::scheduling::Worker,
                        &plugin,
                        &args.id,
                    )?,
                })
            }
        })(),
        // A leased plugin asks before a write its lease guards.
        "lease_fence" => (|| -> Result<Value> {
            let plugin = supervised("lease_fence")?;
            let _: vendetta_protocol::rpc::ui::LeaseFence = serde_json::from_value(params)?;
            let job = vendetta_base::config::load_current()
                .ok()
                .and_then(|config| {
                    config
                        .plugins
                        .get(&plugin)
                        .and_then(|p| p.lease_job(&plugin))
                });
            if let Some(job) = job {
                crate::worker::leases::fence(&job)?;
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "provider_targets" => (|| -> Result<Value> {
            supervised("provider_targets")?;
            let args: rpc_plugins::ProviderTargets = arguments(params)?;
            let provider = args.provider.as_str();
            ensure!(
                vendetta_people::people::connections::git_hosts()
                    .iter()
                    .any(|(id, _)| id == provider),
                "provider_targets: {provider} serves no git host"
            );
            answer(vendetta_people::people::connections::targets(
                provider,
                &vendetta_protocol_rt::state_directory(),
                &vendetta_people::people::connections::sandboxes(),
            ))
        })(),
        // The Claude login synced through the coordinator (#39): the proxy's only.
        "claude_sync" => (|| -> Result<Value> {
            proxy_role(peer, as_proxy, "claude_sync")?;
            let args = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                crate::worker::credentials::claude_sync(&args)?,
            )?)
        })(),
        "claude_push" => (|| -> Result<Value> {
            proxy_role(peer, as_proxy, "claude_push")?;
            let args = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                crate::worker::credentials::claude_push(&args)?,
            )?)
        })(),
        "proxy_targets" => (|| -> Result<Value> {
            proxy_role(peer, as_proxy, "proxy_targets")?;
            let _: vendetta_protocol::rpc::ui::ProxyTargets = serde_json::from_value(params)?;
            let mut targets = serde_json::to_value(vendetta_people::claude_proxy::targets_value(
                if as_proxy.is_some() {
                    vendetta_base::logins::Login::Coordinator
                } else {
                    vendetta_base::logins::Login::Own
                },
            ))?;
            // This computer's own proxy serves the fleet's too, while it holds that role.
            if as_proxy.is_none()
                && let Some(served) = targets["targets"].as_array_mut()
            {
                served.extend(crate::worker::proxies::holder::targets(
                    vendetta_base::proxies::CLAUDE_PLUGIN,
                ));
            }
            Ok(targets)
        })(),
        "proxy_report" => (|| -> Result<Value> {
            proxy_role(peer, as_proxy, "proxy_report")?;
            let (params, fleets) = own_and_fleets(as_proxy, params);
            if let Some(fleets) = fleets {
                crate::worker::proxies::holder::report(
                    vendetta_base::proxies::CLAUDE_PLUGIN,
                    fleets,
                )
                .unwrap_or_else(|error| eprintln!("Coordinator proxies: report: {error:#}"));
            }
            let args: vendetta_protocol::rpc::ui::ProxyReport =
                serde_json::from_value(params).context("proxy_report takes {source, targets}")?;
            if !crate::worker::proxies::counts(as_proxy, vendetta_base::proxies::CLAUDE_PLUGIN) {
                return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?);
            }
            vendetta_people::claude_proxy::report(&args, as_proxy.is_none().then_some(connection))?;
            *proxy_reported = as_proxy.is_none();
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // Names, descriptions, and states of the admin's skills and
        // MCP servers; never a definition.
        "tools_targets" => (|| -> Result<Value> {
            tools_role(peer, "tools_targets")?;
            let _: vendetta_protocol::rpc::ui::ToolsTargets = serde_json::from_value(params)?;
            Ok(serde_json::to_value(crate::tools::targets_value()?)?)
        })(),
        // A gateway session's caller: only a live agent of that
        // very target, so a sandbox can't name another's agent.
        "tools_caller" => (|| -> Result<Value> {
            tools_role(peer, "tools_caller")?;
            let args: vendetta_protocol::rpc::ui::ToolsCaller =
                serde_json::from_value(params).context("tools_caller takes {target, token}")?;
            tools_caller(&mut *control, &args.token, &args.target)?;
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "tools_report" => (|| -> Result<Value> {
            let args: vendetta_protocol::rpc::ui::ToolsReport =
                serde_json::from_value(params).context("tools_report takes {targets}")?;
            // In a container, its host's link reports its target's folder
            // (rule 49): its own harnesses register exactly that.
            if control.is_sandbox_link() && vendetta_base::settings::sandboxes::inside() {
                crate::tools::report(&args)?;
                crate::tools::register_reported();
                return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?);
            }
            tools_role(peer, "tools_report")?;
            let in_use = crate::tools::in_use_all();
            let changed = crate::tools::report(&args)?;
            *tools_reported = true;
            // The plugin's folders are in place: the harnesses register them.
            crate::tools::register_reported();
            if changed && crate::tools::in_use_all() != in_use {
                hub.lock().unwrap().publish(&Event::Sharing);
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // Names, states, and counts only; never a definition.
        "tools_status" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::ToolsStatus = serde_json::from_value(params)?;
            Ok(serde_json::to_value(crate::tools::status())?)
        })(),
        "share_items_report" => (|| -> Result<Value> {
            tools_role(peer, "share_items_report")?;
            let args: vendetta_protocol::rpc::ui::ShareItemsReport = serde_json::from_value(params)
                .context("share_items_report takes {skills, mcp, fleet?}")?;
            let changed =
                vendetta_people::people::sharing::reported::report(serde_json::to_value(&args)?)?;
            *shares_reported = true;
            if changed {
                let mut hub = hub.lock().unwrap();
                hub.publish(&Event::People);
                hub.publish(&Event::ProxyTargets);
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // Names, states, and counts only; never a token.
        "claude_login" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::ClaudeLogin = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_people::claude_proxy::status_answer(),
            )?)
        })(),
        "git_targets" => (|| -> Result<Value> {
            git_proxy_role(peer, as_proxy, "git_targets")?;
            let _: vendetta_protocol::rpc::ui::GitTargets = serde_json::from_value(params)?;
            // A joined computer's git proxy serves the fleet alone, its own
            // agents as everybody's, through the sockets mirrored here.
            if as_proxy.is_none() && vendetta_base::proxies::joined() {
                let targets =
                    crate::worker::proxies::holder::targets(vendetta_base::proxies::GIT_PLUGIN);
                return Ok(serde_json::json!({ "targets": targets }));
            }
            Ok(serde_json::to_value(
                vendetta_people::git_proxy::targets_value(),
            )?)
        })(),
        "git_report" => (|| -> Result<Value> {
            git_proxy_role(peer, as_proxy, "git_report")?;
            let (params, fleets) = own_and_fleets(as_proxy, params);
            if let Some(fleets) = fleets {
                crate::worker::proxies::holder::report(vendetta_base::proxies::GIT_PLUGIN, fleets)
                    .unwrap_or_else(|error| eprintln!("Coordinator proxies: report: {error:#}"));
            }
            let args: vendetta_protocol::rpc::ui::GitReport =
                serde_json::from_value(params).context("git_report takes {source, targets}")?;
            if !crate::worker::proxies::counts(as_proxy, vendetta_base::proxies::GIT_PLUGIN) {
                return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?);
            }
            vendetta_people::git_proxy::report(&args)?;
            *git_reported = as_proxy.is_none();
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "picture_targets" => (|| -> Result<Value> {
            pictures_role(peer, "picture_targets")?;
            let args: vendetta_protocol::rpc::ui::PictureTargets =
                serde_json::from_value(params).context("picture_targets takes {style, since?}")?;
            use vendetta_agents::agents::pictures;
            // Targets come from what listings showed; until one did, list once.
            if pictures::generation() == 0 {
                control.call("list_agents", json!({}))?;
                control.call("list_history", json!({}))?;
            }
            control.sweep_pictures();
            let generation = pictures::generation();
            if args.since == Some(generation) {
                return Ok(serde_json::to_value(
                    vendetta_protocol::rpc::ui::PictureTargetList {
                        targets: Vec::new(),
                        generation,
                        unchanged: true,
                    },
                )?);
            }
            let (targets, generation) = pictures::targets(&args.style)?;
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::ui::PictureTargetList {
                    targets,
                    generation,
                    unchanged: false,
                },
            )?)
        })(),
        // A pass's pictures at once: one `agents` and `history` for all of them.
        "picture_report" => (|| -> Result<Value> {
            pictures_role(peer, "picture_report")?;
            let args: vendetta_protocol::rpc::ui::PictureReport =
                serde_json::from_value(params).context("picture_report takes {style, pictures}")?;
            ensure!(
                args.pictures.len() <= 64,
                "picture_report takes at most 64 pictures"
            );
            use base64::Engine as _;
            let mut changed = false;
            let pictures = args
                .pictures
                .iter()
                .map(|drawn| {
                    let kept = base64::engine::general_purpose::STANDARD
                        .decode(&drawn.png)
                        .context("png is base64")
                        .and_then(|png| {
                            vendetta_agents::agents::pictures::report(
                                &drawn.conversation_key,
                                &args.style,
                                &png,
                            )
                        });
                    let (id, error) = match kept {
                        Ok((id, new)) => {
                            changed |= new;
                            (Some(id), None)
                        }
                        Err(error) => (None, Some(format!("{error:#}"))),
                    };
                    vendetta_protocol::rpc::ui::PictureKept {
                        conversation_key: drawn.conversation_key.clone(),
                        id,
                        error,
                    }
                })
                .collect();
            if changed && vendetta_agents::agents::pictures::drawing() {
                let mut hub = hub.lock().unwrap();
                hub.publish(&Event::Agents);
                hub.publish(&Event::History);
            }
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::ui::PicturesKept { pictures },
            )?)
        })(),
        "pictures" => (|| -> Result<Value> {
            use vendetta_protocol::rpc::ui::{ListPictures, PictureOf, Pictures};
            let _: ListPictures = serde_json::from_value(params)?;
            let pictures = vendetta_agents::agents::pictures::all().into_iter();
            let pictures = pictures.map(|(conversation_key, picture)| PictureOf {
                conversation_key,
                picture,
            });
            Ok(serde_json::to_value(Pictures {
                pictures: pictures.collect(),
            })?)
        })(),
        "picture_read" => (|| -> Result<Value> {
            supervised("picture_read")?;
            let args: vendetta_protocol::rpc::ui::PictureRead =
                serde_json::from_value(params).context("picture_read takes {id}")?;
            use base64::Engine as _;
            let png = vendetta_agents::agents::pictures::read(&args.id)?;
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::ui::PicturePng {
                    png: base64::engine::general_purpose::STANDARD.encode(png),
                },
            )?)
        })(),
        // Terminals, states, and counts only; never a token.
        "git_login" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::GitLogin = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_people::git_proxy::status_answer(),
            )?)
        })(),
        // One-line notes for agents' chats, such as a reload for new tools.
        "agent_notes" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::AgentNotes = serde_json::from_value(params)?;
            // The fleet is answered with this worker's own; it asks the others itself.
            // So is this worker's own app, with nobody asked.
            let linked = control.is_coordinator_link() || control.own_alone();
            if !linked {
                crate::worker::fleet::take_notes();
            }
            let mut listed = vendetta_agents::agents::annotations::notes();
            if linked {
                listed.notes.retain(|note| {
                    vendetta_protocol::worker_identity(&note.conversation_key).is_none()
                });
            }
            Ok(serde_json::to_value(listed)?)
        })(),
        "agent_note" => (|| -> Result<Value> {
            let plugin = supervised("agent_note")?;
            let args: vendetta_protocol::rpc::ui::AgentNote = serde_json::from_value(params)?;
            vendetta_agents::agents::annotations::plugin_note(&plugin, &args)?;
            hub.lock().unwrap().publish(&Event::Notes);
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // Held while this connection lasts.
        "annotate_agents" => (|| -> Result<Value> {
            let plugin = supervised("annotate_agents")?;
            let args: vendetta_protocol::rpc::ui::AnnotateAgents = serde_json::from_value(params)?;
            if vendetta_agents::agents::annotations::set(
                connection,
                &plugin,
                &serde_json::to_value(&args)?,
            )? {
                *annotated = true;
                let mut hub = hub.lock().unwrap();
                hub.publish(&Event::Agents);
                hub.publish(&Event::History);
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // A sandbox about to start: the proxies read their targets now,
        // not at their next pass, so the sockets and gitconfig are there.
        "proxy_sync" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::ProxySync = serde_json::from_value(params)?;
            vendetta_people::people::connections::plumb(
                &vendetta_protocol_rt::state_directory(),
                &vendetta_people::people::connections::sandboxes(),
            );
            hub.lock().unwrap().publish(&Event::ProxyTargets);
            hub.lock().unwrap().publish(&Event::Sandboxes);
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "expose_targets" => (|| -> Result<Value> {
            expose_role(peer, "expose_targets")?;
            let _: vendetta_protocol::rpc::ui::ExposeTargets = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_people::people::tailnet::targets_value()?,
            )?)
        })(),
        "expose_report" => (|| -> Result<Value> {
            expose_role(peer, "expose_report")?;
            let args: vendetta_protocol::rpc::ui::ExposeReport =
                serde_json::from_value(params).context("expose_report takes {node, targets}")?;
            vendetta_people::people::tailnet::report(&args)?;
            *tailnet_reported = true;
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        // A plugin's public path, served while this connection lives.
        "expose_public" => (|| -> Result<Value> {
            let plugin = supervised("expose_public")?;
            ensure!(
                !plugin.starts_with("coordinator-"),
                "expose_public: the coordinator's plugins are served where it runs"
            );
            let args: vendetta_protocol::rpc::ui::ExposePublic =
                serde_json::from_value(params).context("expose_public takes {name, port, path}")?;
            *exposed_public = true;
            if vendetta_people::people::tailnet::expose_public(connection, &plugin, &args)? {
                hub.lock().unwrap().publish(&Event::ExposeTargets);
            }
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "public_address" => (|| -> Result<Value> {
            let plugin = supervised("public_address")?;
            let args: vendetta_protocol::rpc::ui::PublicAddress = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_people::people::tailnet::public_address(&plugin, &args.name),
            )?)
        })(),
        // Addresses and states only.
        "tailnet" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::Tailnet = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_people::people::tailnet::status_answer(),
            )?)
        })(),
        // The app endpoint's address in use, for its plugin, pages, and instances.
        "app_address" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::AppAddress = serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_people::people::tailnet::app_address(),
            )?)
        })(),
        // A person added or removed: the plugin reads its targets now.
        "expose_sync" => (|| -> Result<Value> {
            let _: vendetta_protocol::rpc::ui::ExposeSync = serde_json::from_value(params)?;
            hub.lock().unwrap().publish(&Event::ExposeTargets);
            Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
        })(),
        "test_notification" => (|| -> Result<Value> {
            let _: rpc_plugins::TestNotification = arguments(params)?;
            answer(test_notification(hub, stop))
        })(),
        // Read and apply config.toml now, as when it changes.
        "config_reload" => (|| -> Result<Value> {
            let _: rpc_plugins::ConfigReload = arguments(params)?;
            answer(crate::worker::config_reload::ask()?)
        })(),
        "deliver_notifications" => deliver_notifications(hub, peer.plugin(), connection, params),
        "notification_delivered" => notification_delivered(hub, peer.plugin(), params),
        // Held while this connection lasts; the plugin sets it again on its next.
        "set_command_mode" => (|| -> Result<Value> {
            supervised("set_command_mode")?;
            let args: vendetta_protocol::rpc::agents::SetCommandMode =
                serde_json::from_value(params)?;
            ensure!(
                !args.device.is_empty() && args.device.len() <= 128,
                "Name the device"
            );
            let devices =
                vendetta_agents::agents::command_feed::set(connection, &args.device, args.on);
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::agents::CommandMode {
                    on: args.on,
                    devices,
                },
            )?)
        })(),
        // How many devices are in command mode now.
        "command_mode" => (|| -> Result<Value> {
            let _: rpc_plugins::CommandModeDevices = arguments(params)?;
            answer(rpc_plugins::DeviceCount {
                devices: vendetta_agents::agents::command_feed::devices(),
            })
        })(),
        // The owner speaks to the Master: what the feed holds goes with their words.
        "command_feed_take" => (|| -> Result<Value> {
            supervised("command_feed_take")?;
            let _: vendetta_protocol::rpc::agents::CommandFeedTake =
                serde_json::from_value(params)?;
            Ok(serde_json::to_value(
                vendetta_protocol::rpc::agents::CommandFeedNotice {
                    notice: vendetta_agents::agents::command_feed::take(),
                },
            )?)
        })(),
        _ => return ControlFlow::Continue(params),
    };
    ControlFlow::Break(result)
}

/// A service no plugin serves yet whose plugin, by its name, is enabled: it
/// is starting, or starting again, and will serve it; callers may wait for
/// it rather than take it for one that is not set up.
fn starting(
    service: &str,
    unknown: anyhow::Error,
    plugins: Option<&vendetta_plugins::Plugins>,
) -> anyhow::Error {
    starting_where(service, unknown, plugins, |binary| binary.exists())
}

/// [`starting`], with `exists` saying whether a plugin's binary is installed.
pub(super) fn starting_where(
    service: &str,
    unknown: anyhow::Error,
    plugins: Option<&vendetta_plugins::Plugins>,
    exists: impl Fn(&std::path::Path) -> bool,
) -> anyhow::Error {
    let starting = unknown
        .to_string()
        .starts_with("service_unknown: no service")
        && plugins.is_some_and(|plugins| {
            vendetta_plugins::enabled_plugins_where(plugins, &exists)
                .any(|(name, _)| name == service)
        });
    if starting {
        anyhow::anyhow!("service_starting: {service}'s plugin is starting")
    } else {
        unknown
    }
}

/// A typed `ui_reply`'s or `host_reply`'s answer: its error, cut to 400
/// characters, or its result.
fn replied(result: Option<Value>, error: Option<String>) -> std::result::Result<Value, String> {
    match error {
        Some(error) => Err(error.chars().take(400).collect()),
        None => Ok(result.unwrap_or_default()),
    }
}

/// Whether this connection routes plugin UI and services across the fleet.
fn use_fleet(control: &Control) -> bool {
    control.sees_fleet()
        && !vendetta_projects::projects::registry::contained()
        && vendetta_base::link::linked()
}

/// Cached `runs` mode for custom (non-shipped) plugins, refreshed only when
/// the config file's mtime or size changes.
fn custom_plugin_runs(name: &str) -> vendetta_plugins::Runs {
    type Stamp = Option<(std::time::SystemTime, u64)>;
    vendetta_instance::instance_local! {
        static CACHE: Mutex<(Stamp, std::collections::BTreeMap<String, vendetta_plugins::Runs>)> =
            Mutex::new((None, std::collections::BTreeMap::new()));
    }
    let config_path = vendetta_base::config::running()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(vendetta_base::config::default_path);
    let stamp = std::fs::metadata(&config_path)
        .ok()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
    let mut cache = CACHE.lock().unwrap();
    if cache.0 != stamp || cache.0.is_none() {
        let mut map = std::collections::BTreeMap::new();
        if let Ok(config) = vendetta_base::config::load_current() {
            for (plugin, table) in &config.plugins {
                map.insert(plugin.clone(), table.manifest(plugin).runs);
            }
        }
        *cache = (stamp, map);
    }
    cache.1.get(name).copied().unwrap_or_default()
}

fn plugin_runs(name: &str) -> vendetta_plugins::Runs {
    if let Some(manifest) = vendetta_plugins::shipped_manifest(name) {
        return manifest.runs;
    }
    custom_plugin_runs(name)
}

/// Whether `plugin`'s `Event::Ui` stays local and is never forwarded across the fleet.
pub(crate) fn is_local_ui_plugin(plugin: &str) -> bool {
    plugin == vendetta_plugins::ui::WORKER
        || plugin.starts_with("coordinator-")
        || plugin_runs(plugin) == vendetta_plugins::Runs::Local
}

/// What this worker's running non-local plugins offer to the fleet: services,
/// contributions, and page names (never page content).
pub(crate) fn local_plugin_offers() -> rpc_plugins::PluginOffersReply {
    let label_of = |name: &str| {
        vendetta_plugins::shipped_manifest(name)
            .and_then(|manifest| manifest.label)
            .map(str::to_owned)
    };
    let mut by_plugin: std::collections::BTreeMap<String, rpc_plugins::PluginOffer> =
        std::collections::BTreeMap::new();
    for service in vendetta_plugins::services::listing().services {
        if service.plugin.starts_with("coordinator-") {
            continue;
        }
        let runs = plugin_runs(&service.plugin);
        if runs == vendetta_plugins::Runs::Local {
            continue;
        }
        let entry =
            by_plugin
                .entry(service.plugin.clone())
                .or_insert_with(|| rpc_plugins::PluginOffer {
                    plugin: service.plugin.clone(),
                    runs: runs.as_str().to_owned(),
                    label: label_of(&service.plugin),
                    ..Default::default()
                });
        entry.services.push(service);
    }
    for (plugin, offer) in vendetta_plugins::ui::plugin_offers() {
        if plugin == vendetta_plugins::ui::WORKER || plugin.starts_with("coordinator-") {
            continue;
        }
        let runs = plugin_runs(&plugin);
        if runs == vendetta_plugins::Runs::Local {
            continue;
        }
        let entry = by_plugin
            .entry(plugin.clone())
            .or_insert_with(|| rpc_plugins::PluginOffer {
                label: label_of(&plugin),
                plugin,
                runs: runs.as_str().to_owned(),
                ..Default::default()
            });
        entry.contributions = offer.contributions;
        entry.pages = offer.pages;
        entry.on_demand = offer.on_demand;
    }
    rpc_plugins::PluginOffersReply {
        plugins: by_plugin.into_values().collect(),
    }
}

/// Asks `plugin` for `page` and waits, at most the UI's wanted time, while
/// `waiting` holds.
fn want_page(hub: &Arc<Mutex<Hub>>, plugin: &str, page: &str, waiting: impl Fn() -> bool) {
    hub.lock().unwrap().publish(&Event::UiWanted {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
    });
    let start = std::time::Instant::now();
    while waiting() && start.elapsed() < vendetta_plugins::ui::WANTED_TIME {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// A proxy plugin's report, split into this computer's own targets and, for
/// the coordinator, those of the fleet it serves. One the coordinator passes
/// on is whole.
fn own_and_fleets(as_proxy: Option<&str>, report: Value) -> (Value, Option<Value>) {
    if as_proxy.is_some() {
        return (report, None);
    }
    let (own, fleets) = crate::worker::proxies::holder::split(report);
    (own, Some(fleets))
}
