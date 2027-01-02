//! The control socket as an OpenRPC document (docs/protocol.md, "Schema"): every
//! method the worker serves with its arguments and answer, from the wire types
//! the worker reads and writes; and the frames and events. `vendetta api schema`
//! prints it, and `docs/schema/control.openrpc.json` is it (`schema_file_is_current`).
//! Rules and checks: docs/dev/schema.md.

use crate::rpc::{self, Request};
use crate::secrets as s;
use schemars::{JsonSchema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Map, Value, json};

/// What its file lays out one per line ([`vendetta_app_wire::schema::text`]).
pub const EXPAND: &[&str] = &["", "info", "methods", "components", "components/schemas"];

/// The OpenRPC version the document follows.
pub const OPENRPC: &str = "1.3.2";

/// Methods of the coordinator's link, not the control socket, though typed in [`rpc`].
pub const LINK_ONLY: &[&str] = &[
    "lease_release",
    "leases_sync",
    "projects_bindings",
    "projects_set",
    "projects_sync",
    "projects_trust",
    "projects_workflows",
];

/// A typed method: its name, and its arguments' and answer's schemas.
pub(crate) type Typed = (&'static str, fn(&mut SchemaGenerator) -> (Value, Value));

/// Arguments of a method that takes none.
#[derive(schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

pub(crate) fn typed<T: Request + JsonSchema>() -> Typed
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

pub(crate) fn pair<P: JsonSchema, R: JsonSchema>(method: &'static str) -> Typed {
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
        pair::<crate::Subscribe, rpc::plugins::Done>("subscribe"),
        typed::<rpc::teams::AcknowledgeMembers>(),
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
        typed::<rpc::deletions::DeleteBoundChats>(),
        typed::<rpc::agents::BindSessionProfile>(),
        typed::<rpc::conversation::CancelPrompt>(),
        typed::<rpc::conversation::EditPrompt>(),
        typed::<rpc::conversation::HearPrompt>(),
        typed::<rpc::conversation::QueuePrompt>(),
        typed::<rpc::overview::CanvasColor>(),
        typed::<rpc::chat_log::ChatLog>(),
        typed::<rpc::chat_log::ChatLogChanges>(),
        typed::<rpc::chat_log::ChatLogChats>(),
        typed::<rpc::chat_log::ChatLogFile>(),
        typed::<rpc::chat_log::ChatLogPage>(),
        typed::<rpc::chat_log::ChatLogRow>(),
        typed::<rpc::desktop::ChooserFocusMaster>(),
        typed::<rpc::desktop::ChooserShown>(),
        typed::<rpc::agents::CloseAgent>(),
        typed::<rpc::agents::CloseIdleAgent>(),
        typed::<rpc::agents::CommandFeedTake>(),
        typed::<rpc::coordinator::CoordinatorInvite>(),
        typed::<rpc::coordinator::CoordinatorRemove>(),
        typed::<rpc::coordinator::CoordinatorLibrary>(),
        typed::<rpc::coordinator::CoordinatorStatus>(),
        typed::<rpc::launch::CreateAgent>(),
        typed::<rpc::schedules::CreateSchedule>(),
        typed::<rpc::teams::DeleteAgent>(),
        typed::<rpc::group_chats::GroupAdd>(),
        typed::<rpc::group_people::GroupAddPerson>(),
        typed::<rpc::group_people::GroupPerson>(),
        typed::<rpc::group_people::PersonGroups>(),
        typed::<rpc::group_people::PersonGroupRead>(),
        typed::<rpc::group_people::PersonGroupFile>(),
        typed::<rpc::group_people::PersonGroupSend>(),
        typed::<rpc::group_people::PersonGroupStop>(),
        typed::<rpc::group_people::PersonGroupLeave>(),
        typed::<rpc::group_chats::GroupAskAgain>(),
        typed::<rpc::group_chats::GroupAttach>(),
        typed::<rpc::group_chats::GroupCancelAsk>(),
        typed::<rpc::group_chats::GroupCreate>(),
        typed::<rpc::group_chats::GroupDelete>(),
        typed::<rpc::group_chats::GroupInterrupt>(),
        typed::<rpc::group_chats::GroupList>(),
        typed::<rpc::groups::GroupFile>(),
        typed::<rpc::groups::GroupKept>(),
        typed::<rpc::groups::GroupLeave>(),
        typed::<rpc::groups::GroupMember>(),
        typed::<rpc::groups::GroupRead>(),
        typed::<rpc::group_chats::GroupRemove>(),
        typed::<rpc::group_chats::GroupRename>(),
        typed::<rpc::group_chats::GroupMute>(),
        typed::<rpc::group_chats::GroupSend>(),
        typed::<rpc::groups::GroupStop>(),
        typed::<rpc::groups::GroupTurn>(),
        typed::<rpc::homes::ChatStands>(),
        typed::<rpc::homes::ChatTakes>(),
        typed::<rpc::homes::TakeWaiting>(),
        typed::<rpc::homes::MoveAgent>(),
        typed::<rpc::schedules::DeleteSchedule>(),
        typed::<rpc::deletions::DeletionsList>(),
        typed::<rpc::deletions::DeletionsRecoverPrepared>(),
        typed::<rpc::deletions::DeletionsTransition>(),
        typed::<rpc::deletions::ListWaitingDeletions>(),
        typed::<rpc::deletions::TakeBackDeletion>(),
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
        typed::<rpc::coordinator::PluginRuns>(),
        typed::<rpc::desktop::MasterLocation>(),
        typed::<rpc::teams::MuteAgents>(),
        typed::<rpc::teams::GetAgentOrder>(),
        typed::<rpc::teams::SetAgentOrder>(),
        typed::<rpc::teams::GetListOrder>(),
        typed::<rpc::teams::GetPins>(),
        typed::<rpc::teams::SetPin>(),
        typed::<rpc::teams::SetTeamUpdates>(),
        typed::<rpc::teams::QuietSchedule>(),
        typed::<rpc::desktop::OpenProject>(),
        typed::<rpc::overview::Overview>(),
        typed::<rpc::deletions::PlanHistoryDeletion>(),
        typed::<rpc::deletions::PlanSelection>(),
        typed::<rpc::coordinator::PluginInstallConfirm>(),
        typed::<rpc::coordinator::PluginInstallRetry>(),
        typed::<rpc::coordinator::PluginInstalls>(),
        typed::<rpc::conversation::PrepareAgentMessages>(),
        typed::<rpc::desktop::PreviousAgent>(),
        typed::<rpc::agents::ProcessGone>(),
        typed::<rpc::agents::ProcessReplaced>(),
        typed::<rpc::agents::ConversationUnsaved>(),
        typed::<rpc::overview::ProjectColors>(),
        typed::<rpc::projects::ProjectSet>(),
        typed::<rpc::agents::ReadAgent>(),
        typed::<rpc::conversation::ReadAgentApproval>(),
        typed::<rpc::conversation::ReadAgentDialog>(),
        typed::<rpc::conversation::ReadAgentHistory>(),
        typed::<rpc::conversation::ReadAgentMessages>(),
        typed::<rpc::conversation::ReadAgentLive>(),
        typed::<rpc::conversation::ReadAgentProgress>(),
        typed::<rpc::conversation::ReadAgentQuestion>(),
        typed::<rpc::conversation::ReadAgentTodos>(),
        typed::<rpc::conversation::ReadAgentJobs>(),
        typed::<rpc::conversation::ReadAgentTool>(),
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
        typed::<rpc::coordinator::WorkerSetIcon>(),
        typed::<rpc::overview::WorkerStatus>(),
        pair::<NoArguments, s::StatusAnswer>(s::SECRET_STATUS),
        pair::<s::SecretSearchArgs, s::SecretSearchAnswer>(s::SECRET_SEARCH),
        pair::<s::SecretRequestArgs, s::SecretRequestAnswer>(s::SECRET_REQUEST),
        pair::<s::SecretRevealArgs, s::SecretRevealAnswer>(s::SECRET_REVEAL),
        pair::<s::SecretSaveArgs, s::SecretSaveAnswer>(s::SECRET_SAVE),
        pair::<s::SecretSaveCheckArgs, s::SecretSaveCheckAnswer>(s::SECRET_SAVE_CHECK),
        pair::<s::RequestsArgs, s::RequestsAnswer>(s::SECRET_REQUESTS),
        pair::<s::DecideArgs, s::DecideAnswer>(s::SECRET_DECIDE),
        pair::<NoArguments, s::GrantsAnswer>(s::SECRET_GRANTS),
        pair::<s::RevokeArgs, s::DoneAnswer>(s::SECRET_REVOKE),
        pair::<s::AuditArgs, s::AuditAnswer>(s::SECRET_AUDIT),
        pair::<NoArguments, s::PolicyView>(s::SECRET_POLICY),
        pair::<s::PolicySetArgs, s::DoneAnswer>(s::SECRET_POLICY_SET),
        pair::<s::PolicyConfirmArgs, s::DoneAnswer>(s::SECRET_POLICY_CONFIRM),
        pair::<s::ConfigSecretArgs, s::ConfigSecretAnswer>(s::SECRET_CONFIG),
        pair::<s::PluginSecretSaveArgs, s::PluginSecretSaveAnswer>(s::PLUGIN_SECRET_SAVE),
        pair::<s::PluginSecretUpdateArgs, s::DoneAnswer>(s::PLUGIN_SECRET_UPDATE),
        pair::<s::PluginSecretReadArgs, s::ConfigSecretAnswer>(s::PLUGIN_SECRET_READ),
        pair::<s::PluginSecretReferencesArgs, s::DoneAnswer>(s::PLUGIN_SECRET_REFERENCES),
        pair::<s::SecretConfirmedArgs, s::SecretConfirmedAnswer>(s::SECRET_CONFIRMED),
        pair::<s::ApprovalsConfirmedArgs, s::ApprovalsConfirmedAnswer>(
            s::SECRET_APPROVALS_CONFIRMED,
        ),
        pair::<NoArguments, s::CallerAnswer>(s::SECRET_CALLER),
        pair::<s::SecretFillArgs, s::SecretFillAnswer>(s::SECRET_FILL),
        pair::<s::SecretAskArgs, s::SecretAskAnswer>(s::SECRET_ASK),
        pair::<s::SecretConfirmArgs, s::SecretRequestAnswer>(s::SECRET_CONFIRM),
        pair::<s::SecretRunArgs, s::SecretRunAnswer>(s::SECRET_RUN),
    ]
    .into_iter()
    .chain(rpc::control::schemas())
    .chain(rpc::people::schemas())
    .chain(rpc::hosts::schemas())
    .chain(rpc::plugins::schemas())
    .chain(rpc::ui::schemas())
    .chain(rpc::library::schemas())
    .chain(rpc::workflows::schemas())
    .chain(rpc::owner::schemas())
    .collect()
}

/// Every method name the document lists, sorted.
pub fn methods() -> Vec<&'static str> {
    let mut names: Vec<&str> = typed_methods().iter().map(|(name, _)| *name).collect();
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

/// What `method` answers, in one line: its fields, and the fields of the
/// objects and lists it holds, four levels down: `{agents: [{conversation_key,
/// state, …}]}`, read from `document`, which is [`control`]'s. What
/// `vendetta agent COMMAND --help` prints as its output.
pub fn reply_shape(document: &Value, method: &str) -> Option<String> {
    let schemas = &document["components"]["schemas"];
    let result = document["methods"]
        .as_array()?
        .iter()
        .find(|entry| entry["name"] == method)?["result"]["schema"]
        .clone();
    Some(shape(schemas, &result, 4))
}

fn resolved<'a>(schemas: &'a Value, mut schema: &'a Value) -> &'a Value {
    for _ in 0..16 {
        let Some(name) = schema["$ref"]
            .as_str()
            .and_then(|path| path.rsplit('/').next())
        else {
            break;
        };
        schema = &schemas[name];
    }
    // `X or null`, and a lone `allOf`, read as X.
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(choices) = schema[key].as_array() {
            let real: Vec<&Value> = choices
                .iter()
                .filter(|choice| choice["type"] != "null")
                .collect();
            if let [only] = real.as_slice() {
                return resolved(schemas, only);
            }
        }
    }
    schema
}

fn shape(schemas: &Value, schema: &Value, depth: usize) -> String {
    let schema = resolved(schemas, schema);
    if let Some(properties) = schema["properties"].as_object() {
        if depth == 0 {
            return "{…}".into();
        }
        let fields: Vec<String> = properties
            .iter()
            .map(|(name, field)| {
                let inner = shape(schemas, field, depth - 1);
                if inner.is_empty() {
                    name.clone()
                } else {
                    format!("{name}: {inner}")
                }
            })
            .collect();
        return format!("{{{}}}", fields.join(", "));
    }
    let array = schema["type"] == "array"
        || schema["type"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "array"));
    if array {
        let inner = shape(schemas, &schema["items"], depth);
        return if inner.is_empty() {
            inner
        } else {
            format!("[{inner}]")
        };
    }
    if let Some(map) = schema["additionalProperties"]
        .as_object()
        .filter(|_| schema["type"] == "object")
    {
        let inner = shape(
            schemas,
            &Value::Object(map.clone()),
            depth.saturating_sub(1),
        );
        return if inner.is_empty() {
            inner
        } else {
            format!("{{NAME: {inner}}}")
        };
    }
    String::new()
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
            include_str!("rpc/control.rs"),
            include_str!("rpc/conversation.rs"),
            include_str!("rpc/coordinator.rs"),
            include_str!("rpc/deletions.rs"),
            include_str!("rpc/desktop.rs"),
            include_str!("rpc/harnesses.rs"),
            include_str!("rpc/launch.rs"),
            include_str!("rpc/library.rs"),
            include_str!("rpc/overview.rs"),
            include_str!("rpc/people.rs"),
            include_str!("rpc/plugins.rs"),
            include_str!("rpc/projects.rs"),
            include_str!("rpc/schedules.rs"),
            include_str!("rpc/teams.rs"),
            include_str!("rpc/ui.rs"),
            include_str!("rpc/workflows.rs"),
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

    /// No method's arguments or answer is left open: each is a type, or a
    /// documented value another party defines (a plugin's or harness's answer).
    #[test]
    fn every_method_is_typed() {
        let document = control();
        let schemas = &document["components"]["schemas"];
        let resolve = |schema: &Value| -> Value {
            match schema["$ref"].as_str() {
                Some(path) => schemas[path.trim_start_matches("#/components/schemas/")].clone(),
                None => schema.clone(),
            }
        };
        let open = |schema: &Value| schema == &json!(true) || schema == &json!({});
        let mut untyped = Vec::new();
        for method in document["methods"].as_array().unwrap() {
            let name = method["name"].as_str().unwrap();
            if method
                .get("x-arguments")
                .is_none_or(|arguments| open(&resolve(arguments)))
            {
                untyped.push(format!("{name} arguments"));
            }
            if open(&resolve(&method["result"]["schema"])) {
                untyped.push(format!("{name} answer"));
            }
        }
        assert!(untyped.is_empty(), "untyped: {untyped:?}");
    }

    #[test]
    fn each_method_is_listed_once() {
        let names = methods();
        let unique: BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "a method is listed twice");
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
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../docs/schema/control.openrpc.json");
        let expected = vendetta_app_wire::schema::text(&control(), EXPAND);
        if vendetta_instance::var_os("UPDATE_SCHEMA").is_some() {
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
