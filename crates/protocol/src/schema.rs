//! The control socket as an OpenRPC document (docs/protocol.md, "Schema"): every
//! method the worker serves; the arguments and answer of each that wire types
//! carry; and the frames and events. `vendetta api schema` prints it, and
//! `docs/schema/control.openrpc.json` is it, kept current by the binary's tests.

use crate::rpc::{self, Request};
use crate::secrets as s;
use schemars::{JsonSchema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Map, Value, json};

/// The OpenRPC version the document follows.
pub const OPENRPC: &str = "1.3.2";

/// Methods the worker serves whose arguments and answer no wire type carries
/// yet: listed by name, described in docs/protocol.md alone.
pub const UNTYPED: &[&str] = &[
    "actions",
    "add_person_note",
    "adopt_declared",
    "agent_note",
    "agent_notes",
    "agent_place",
    "alert",
    "alerts",
    "annotate_agents",
    "app_address",
    "caller_identity",
    "cancel_alert",
    "chat_people",
    "check_links",
    "check_project_file",
    "claude_login",
    "claude_push",
    "claude_sync",
    "command_mode",
    "config_reload",
    "confirm_master_start",
    "container_project_create",
    "container_project_finish",
    "container_project_remove",
    "container_project_remove_plan",
    "container_projects",
    "credential_approve",
    "credential_forget",
    "credential_list",
    "credential_sync",
    "delete_history",
    "delete_selection",
    "deliver_notifications",
    "dictation_state",
    "expose_report",
    "expose_sync",
    "expose_targets",
    "fleet_resources",
    "focus_machine_agent",
    "git_login",
    "git_report",
    "git_targets",
    "harness_call",
    "hold_alerts",
    "host_calls",
    "host_reply",
    "host_take",
    "jobs",
    "lease_fence",
    "leave_share",
    "list_machines",
    "list_schedules",
    "live",
    "live_end",
    "live_set",
    "machine_fetch",
    "machine_recreate",
    "machine_start",
    "machine_stats",
    "machine_stop",
    "machines_update_all",
    "machine_update",
    "master_feed",
    "notification_delivered",
    "notifications",
    "notify_reply",
    "people",
    "people_add",
    "people_connect",
    "people_master",
    "people_overview",
    "people_remove",
    "people_remove_plan",
    "people_rename",
    "people_update",
    "person_notes",
    "plugin_call",
    "plugin_prompt",
    "preview_schedule",
    "project_files",
    "prompts",
    "provider_inherits",
    "provider_targets",
    "proxy_report",
    "proxy_sync",
    "proxy_target",
    "proxy_targets",
    "raise_event",
    "read_agent_file_image",
    "read_agent_page",
    "remote_service_call",
    "report_dictation",
    "report_health",
    "report_shown",
    "resources_snapshot",
    "schedule_remove",
    "schedule_sync",
    "schedule_upsert",
    "send_image",
    "service_call",
    "service_reply",
    "services",
    "service_take",
    "set_actions",
    "set_declared",
    "set_harness",
    "set_providers",
    "set_services",
    "share",
    "share_clashes_report",
    "share_clash_names",
    "share_items_report",
    "shares",
    "sharing_search",
    "sharing_set",
    "sharing_sources",
    "start_master",
    "tailnet",
    "team_update",
    "test_notification",
    "tools_offered",
    "tools_report",
    "tools_status",
    "tools_targets",
    "ui_call",
    "ui_contributions",
    "ui_page",
    "ui_remove_page",
    "ui_reply",
    "ui_set_contributions",
    "ui_set_page",
    "ui_take",
    "unshare",
];

/// Methods of the coordinator's link, not the control socket, though typed in [`rpc`].
pub const LINK_ONLY: &[&str] = &[
    "lease_acquire",
    "lease_release",
    "lease_renew",
    "projects_bindings",
    "projects_set",
    "projects_sync",
    "projects_trust",
];

/// A typed method: its name, and its arguments' and answer's schemas.
type Typed = (&'static str, fn(&mut SchemaGenerator) -> (Value, Value));

/// Arguments of a method that takes none.
#[derive(schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct NoArguments {}

fn typed<T: Request + JsonSchema>() -> Typed
where
    T::Reply: JsonSchema,
{
    (T::METHOD, |generator| {
        (
            T::json_schema(generator).to_value(),
            generator.subschema_for::<T::Reply>().to_value(),
        )
    })
}

fn pair<P: JsonSchema, R: JsonSchema>(method: &'static str) -> Typed {
    (method, |generator| {
        (
            P::json_schema(generator).to_value(),
            generator.subschema_for::<R>().to_value(),
        )
    })
}

/// Every typed method of the control socket.
pub fn typed_methods() -> Vec<Typed> {
    vec![
        pair::<crate::Hello, crate::Welcome>("hello"),
        pair::<crate::Subscribe, Value>("subscribe"),
        typed::<rpc::activity::ActivityRead>(),
        typed::<rpc::agents::AgentCommands>(),
        typed::<rpc::agents::AgentInfo>(),
        typed::<rpc::agents::AgentInWindow>(),
        typed::<rpc::alerts::AgentKey>(),
        typed::<rpc::desktop::AgentLocation>(),
        typed::<rpc::conversation::AgentPlan>(),
        typed::<rpc::conversation::AnswerAgentApproval>(),
        typed::<rpc::conversation::AnswerAgentDialog>(),
        typed::<rpc::conversation::AnswerAgentQuestion>(),
        typed::<rpc::agents::ApproveProjectItem>(),
        typed::<rpc::teams::AssignAgents>(),
        typed::<rpc::deletions::AutoDeletePlan>(),
        typed::<rpc::agents::BindSessionProfile>(),
        typed::<rpc::conversation::CancelPrompt>(),
        typed::<rpc::overview::CanvasColor>(),
        typed::<rpc::desktop::ChooserFocusMaster>(),
        typed::<rpc::desktop::ChooserShown>(),
        typed::<rpc::agents::CloseAgent>(),
        typed::<rpc::agents::CloseIdleAgent>(),
        typed::<rpc::agents::CommandFeedTake>(),
        typed::<rpc::coordinator::CoordinatorInvite>(),
        typed::<rpc::coordinator::CoordinatorRemove>(),
        typed::<rpc::coordinator::CoordinatorStatus>(),
        typed::<rpc::launch::CreateAgent>(),
        typed::<rpc::schedules::CreateSchedule>(),
        typed::<rpc::teams::DeleteAgent>(),
        typed::<rpc::schedules::DeleteSchedule>(),
        typed::<rpc::deletions::DeletionsList>(),
        typed::<rpc::deletions::DeletionsRecoverPrepared>(),
        typed::<rpc::deletions::DeletionsTransition>(),
        typed::<rpc::launch::DeliverFirst>(),
        typed::<rpc::schedules::DisableSchedule>(),
        typed::<rpc::schedules::EnableSchedule>(),
        typed::<rpc::teams::EphemeralAgents>(),
        typed::<rpc::desktop::FocusAgent>(),
        typed::<rpc::desktop::FocusWindow>(),
        typed::<rpc::harnesses::ListHarnesses>(),
        typed::<rpc::harnesses::HarnessLogo>(),
        typed::<rpc::agents::IdleAgentStatus>(),
        typed::<rpc::conversation::InterruptAgent>(),
        typed::<rpc::teams::KeepAgents>(),
        typed::<rpc::agents::KillAgent>(),
        typed::<rpc::agents::LaunchOptions>(),
        typed::<rpc::agents::ListAgents>(),
        typed::<rpc::agents::ListHistory>(),
        typed::<rpc::projects::ListProjects>(),
        typed::<rpc::coordinator::ListReleases>(),
        typed::<rpc::agents::ListTmuxSessions>(),
        typed::<rpc::coordinator::ListWorkers>(),
        typed::<rpc::desktop::MasterLocation>(),
        typed::<rpc::teams::MuteAgents>(),
        typed::<rpc::desktop::OpenProject>(),
        typed::<rpc::overview::Overview>(),
        typed::<rpc::deletions::PlanHistoryDeletion>(),
        typed::<rpc::deletions::PlanSelection>(),
        typed::<rpc::conversation::PrepareAgentMessages>(),
        typed::<rpc::desktop::PreviousAgent>(),
        typed::<rpc::agents::ProcessGone>(),
        typed::<rpc::agents::ProcessReplaced>(),
        typed::<rpc::overview::ProjectColors>(),
        typed::<rpc::projects::ProjectSet>(),
        typed::<rpc::agents::ReadAgent>(),
        typed::<rpc::conversation::ReadAgentApproval>(),
        typed::<rpc::conversation::ReadAgentDialog>(),
        typed::<rpc::conversation::ReadAgentHistory>(),
        typed::<rpc::conversation::ReadAgentMessages>(),
        typed::<rpc::conversation::ReadAgentProgress>(),
        typed::<rpc::conversation::ReadAgentQuestion>(),
        typed::<rpc::conversation::ReadAgentTodos>(),
        typed::<rpc::conversation::ReadFinal>(),
        typed::<rpc::conversation::RecordPrompt>(),
        typed::<rpc::teams::ReleaseAgents>(),
        typed::<rpc::agents::RenameAgent>(),
        typed::<rpc::agents::RestartAgent>(),
        typed::<rpc::launch::ResumeAgent>(),
        typed::<rpc::coordinator::RolloutStart>(),
        typed::<rpc::coordinator::RolloutStatus>(),
        typed::<rpc::schedules::RunSchedule>(),
        typed::<rpc::schedules::ScheduleHistory>(),
        typed::<rpc::schedules::SchedulerStatus>(),
        typed::<rpc::schedules::ScheduleSnapshot>(),
        typed::<rpc::agents::Screen>(),
        typed::<rpc::conversation::SendMessage>(),
        typed::<rpc::conversation::SetAgentChoice>(),
        typed::<rpc::conversation::SetAgentPlan>(),
        typed::<rpc::agents::SetCommandMode>(),
        typed::<rpc::teams::SetManagers>(),
        typed::<rpc::teams::SetTeamChoice>(),
        typed::<rpc::agents::StartDeclared>(),
        typed::<rpc::schedules::StartScheduler>(),
        typed::<rpc::schedules::StopScheduler>(),
        typed::<rpc::teams::Team>(),
        typed::<rpc::teams::Teams>(),
        typed::<rpc::schedules::TriggerSchedule>(),
        typed::<rpc::agents::TrustProject>(),
        typed::<rpc::schedules::UpdateSchedule>(),
        typed::<rpc::agents::WaitForAgent>(),
        typed::<rpc::desktop::WindowViewports>(),
        pair::<NoArguments, s::StatusAnswer>(s::SECRET_STATUS),
        pair::<s::SecretSearchArgs, s::SecretSearchAnswer>(s::SECRET_SEARCH),
        pair::<s::SecretRequestArgs, s::SecretRequestAnswer>(s::SECRET_REQUEST),
        pair::<s::SecretRevealArgs, s::SecretRevealAnswer>(s::SECRET_REVEAL),
        pair::<s::SecretSaveArgs, s::SecretSaveAnswer>(s::SECRET_SAVE),
        pair::<NoArguments, Value>(s::SECRET_REQUESTS),
        pair::<s::DecideArgs, s::DecideAnswer>(s::SECRET_DECIDE),
        pair::<NoArguments, s::GrantsAnswer>(s::SECRET_GRANTS),
        pair::<s::RevokeArgs, Value>(s::SECRET_REVOKE),
        pair::<s::AuditArgs, s::AuditAnswer>(s::SECRET_AUDIT),
        pair::<NoArguments, s::PolicyView>(s::SECRET_POLICY),
        pair::<s::PolicySetArgs, Value>(s::SECRET_POLICY_SET),
        pair::<s::PolicyConfirmArgs, Value>(s::SECRET_POLICY_CONFIRM),
        pair::<s::ConfigSecretArgs, s::ConfigSecretAnswer>(s::SECRET_CONFIG),
        pair::<NoArguments, s::CallerAnswer>(s::SECRET_CALLER),
        pair::<s::SecretFillArgs, s::SecretFillAnswer>(s::SECRET_FILL),
    ]
}

/// Every method name the document lists, sorted.
pub fn methods() -> Vec<&'static str> {
    let mut names: Vec<&str> = typed_methods().iter().map(|(name, _)| *name).collect();
    names.extend(UNTYPED);
    names.sort_unstable();
    names
}

/// The document.
pub fn control() -> Value {
    let mut generator = SchemaSettings::draft2020_12()
        .with(|settings| settings.definitions_path = "/components/schemas".into())
        .into_generator();
    let mut methods: Vec<Value> = typed_methods()
        .into_iter()
        .map(|(name, describe)| {
            let (arguments, result) = describe(&mut generator);
            typed_method(name, arguments, result)
        })
        .collect();
    methods.extend(UNTYPED.iter().map(|name| {
        json!({
            "name": name,
            "description": "Arguments and answer: docs/protocol.md. Not typed yet.",
            "paramStructure": "by-name",
            "params": [],
            "result": {"name": "result", "schema": {}},
            "x-typed": false,
        })
    }));
    methods.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let frame = generator.subschema_for::<crate::Frame>().to_value();
    let event = generator.subschema_for::<crate::Event>().to_value();
    let schemas: Map<String, Value> = generator.take_definitions(true).into_iter().collect();
    json!({
        "openrpc": OPENRPC,
        "info": {
            "title": "Vendetta control socket",
            "version": crate::PROTOCOL.to_string(),
            "description": "The worker's control socket: one JSON frame per line on a Unix socket. A request is {type: \"request\", id, method, params}; its answer {type: \"response\", id, result | error}; events {type: \"event\", seq, event} after subscribe. The first request is hello. Who may call each method: docs/protocol.md.",
        },
        "methods": methods,
        "components": {"schemas": schemas},
        "x-frame": frame,
        "x-event": event,
    })
}

/// A method whose arguments are a type: each property one by-name parameter,
/// and the whole as `x-arguments`, to check a call's `params` with.
fn typed_method(name: &str, mut arguments: Value, result: Value) -> Value {
    let description = arguments
        .as_object_mut()
        .and_then(|object| object.remove("description"));
    let required: Vec<&str> = arguments["required"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let params: Vec<Value> = arguments["properties"]
        .as_object()
        .map(|properties| {
            properties
                .iter()
                .map(|(param, schema)| {
                    let mut schema = schema.clone();
                    let description = schema
                        .as_object_mut()
                        .and_then(|object| object.remove("description"));
                    let mut descriptor = json!({"name": param, "schema": schema});
                    if required.contains(&param.as_str()) {
                        descriptor["required"] = json!(true);
                    }
                    if let Some(description) = description {
                        descriptor["description"] = description;
                    }
                    descriptor
                })
                .collect()
        })
        .unwrap_or_default();
    let mut method = json!({
        "name": name,
        "paramStructure": "by-name",
        "params": params,
        "result": {"name": "result", "schema": result},
        "x-arguments": arguments,
    });
    if let Some(description) = description {
        method["description"] = description;
    }
    method
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Every request type in `rpc` is in the document, but the link's.
    #[test]
    fn every_typed_request_is_listed() {
        let sources = [
            include_str!("rpc/activity.rs"),
            include_str!("rpc/agents.rs"),
            include_str!("rpc/alerts.rs"),
            include_str!("rpc/conversation.rs"),
            include_str!("rpc/coordinator.rs"),
            include_str!("rpc/deletions.rs"),
            include_str!("rpc/desktop.rs"),
            include_str!("rpc/harnesses.rs"),
            include_str!("rpc/launch.rs"),
            include_str!("rpc/overview.rs"),
            include_str!("rpc/projects.rs"),
            include_str!("rpc/schedules.rs"),
            include_str!("rpc/teams.rs"),
        ];
        let mut declared = BTreeSet::new();
        for source in sources {
            for line in source.lines() {
                let line = line.trim_start().trim_start_matches("super::");
                let line = line.strip_prefix("request!(").unwrap_or(line);
                let Some((name, rest)) = line.split_once(" = \"") else {
                    continue;
                };
                if !name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    || !name.chars().all(|c| c.is_ascii_alphanumeric())
                {
                    continue;
                }
                if let Some((method, _)) = rest.split_once('"') {
                    declared.insert(method);
                }
            }
        }
        let listed: BTreeSet<&str> = typed_methods().iter().map(|(name, _)| *name).collect();
        let missing: Vec<_> = declared
            .iter()
            .filter(|method| !listed.contains(*method) && !LINK_ONLY.contains(*method))
            .collect();
        assert!(
            missing.is_empty(),
            "typed but not in schema::typed_methods: {missing:?}"
        );
        assert!(
            declared.len() > 100,
            "found only {} requests",
            declared.len()
        );
    }

    #[test]
    fn each_method_is_listed_once() {
        let names = methods();
        let unique: BTreeSet<_> = names.iter().collect();
        assert_eq!(
            unique.len(),
            names.len(),
            "a method is both typed and untyped"
        );
    }

    #[test]
    fn a_typed_method_takes_its_fields_by_name() {
        let document = control();
        let methods = document["methods"].as_array().unwrap();
        let send = methods
            .iter()
            .find(|m| m["name"] == "send_message")
            .unwrap();
        let params = send["params"].as_array().unwrap();
        let id = params.iter().find(|p| p["name"] == "id").unwrap();
        assert_eq!(id["required"], true);
        assert_eq!(send["x-arguments"]["additionalProperties"], false);
        let list = methods.iter().find(|m| m["name"] == "list_agents").unwrap();
        assert_eq!(
            list["result"]["schema"]["$ref"],
            "#/components/schemas/AgentList"
        );
        assert!(document["components"]["schemas"]["AgentList"].is_object());
    }
    /// Every method is in docs/protocol.md.
    #[test]
    fn every_method_is_documented() {
        let docs = include_str!("../../../docs/protocol.md");
        let missing: Vec<_> = methods()
            .into_iter()
            .filter(|name| {
                ![' ', '`', '\n']
                    .iter()
                    .any(|after| docs.contains(&format!("`{name}{after}")))
            })
            .collect();
        assert!(missing.is_empty(), "not in docs/protocol.md: {missing:?}");
    }

    /// docs/schema/control.openrpc.json is this document; `UPDATE_SCHEMA=1` rewrites it.
    #[test]
    fn schema_file_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/schema/control.openrpc.json");
        let expected = format!("{}\n", serde_json::to_string_pretty(&control()).unwrap());
        if std::env::var_os("UPDATE_SCHEMA").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &expected).unwrap();
        }
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            current == expected,
            "{} is stale; run UPDATE_SCHEMA=1 cargo test -p vendetta-protocol schema",
            path.display()
        );
    }
}
