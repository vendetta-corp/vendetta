//! `vendetta-voice-brain`: the brain of a voice call, supervised by the
//! worker. It serves `voice-brain` (docs/dev/plans/voice-v2.md, "Brain")
//! to the hub and the call's provider: the focused agent's context, read
//! through the worker; a harness's warm model process (`talk_command`); the
//! action tags in what it says; and what it says unprompted.

mod brain;
mod context;
mod floor;
mod link;
mod model;
mod split;
mod tags;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::{checked_table, control_socket};
use vendetta_protocol::{
    CallerKind, Event, MethodDeclaration, ServiceCall, ServiceDeclaration, Topic,
};
use vendetta_protocol_rt::{Client, Heartbeat};

/// The service the hub's config names.
const SERVICE: &str = "voice-brain";
/// What the model is told it is.
const PROMPT: &str = include_str!("prompt.md");
/// How often the call's ticker runs.
const TICK: Duration = Duration::from_millis(250);

/// A voice call's brain: the model that decides what the voice says, from the
/// agent's work.
#[derive(Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Table {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// The harness whose model holds the call: `claude`, or another that can,
    /// such as `omp`.
    // Any harness that declares `talks`. (`harness` is the worker's own key in
    // every plugin table.)
    #[schemars(extend("default" = "claude"))]
    #[schemars(extend("x-shared" = true))]
    model_harness: Option<String>,
    /// The model; with a harness other than Claude, that harness's own default
    /// when unset.
    #[schemars(extend("default" = "sonnet"))]
    #[schemars(extend("x-shared" = true))]
    model: Option<String>,
    /// How hard the model thinks; with a harness other than Claude, that
    /// harness's own default when unset.
    #[schemars(extend("default" = "low"))]
    #[schemars(extend("x-shared" = true))]
    effort: Option<String>,
    /// How often it tells you how the work goes, in seconds, 15 to 300.
    #[schemars(extend("default" = 45))]
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 15, max = 300))]
    progress_seconds: Option<u64>,
}

/// The settings, with the defaults: Claude, Sonnet, low effort, 45 s.
fn settings(table: Table) -> Result<brain::Settings> {
    let progress = table.progress_seconds.unwrap_or(45);
    ensure!(
        (15..=300).contains(&progress),
        "plugins.voice-brain.progress_seconds is 15 to 300"
    );
    let harness = table.model_harness.unwrap_or_else(|| "claude".into());
    let claude = harness == "claude";
    Ok(brain::Settings {
        model: table.model.or_else(|| claude.then(|| "sonnet".into())),
        effort: table.effort.or_else(|| claude.then(|| "low".into())),
        harness,
        progress: Duration::from_secs(progress),
    })
}

fn declaration() -> ServiceDeclaration {
    let method = |name: &str, deadline_ms: u64, session_end: bool| MethodDeclaration {
        name: name.into(),
        callers: vec![CallerKind::Plugin],
        deadline_ms: Some(deadline_ms),
        max_args: Some(64 * 1024),
        max_result: Some(4 * 1024),
        max_calls: Some(4),
        people: None,
        limits: Default::default(),
        remote: Vec::new(),
        fill: false,
        session_key: Some("call".into()),
        session_end,
    };
    ServiceDeclaration {
        name: SERVICE.into(),
        methods: vec![
            method("open", 10_000, false),
            method("turn", 1_000, false),
            method("focus", 2_000, false),
            method("close", 2_000, true),
        ],
        events: Vec::new(),
    }
}

/// Takes one call, answers it once.
fn serve(client: &Client, brain: &brain::Brain, call: u64) {
    let Ok(taken) = client.call("service_take", json!({"call": call})) else {
        return;
    };
    let reply = match serde_json::from_value::<ServiceCall>(taken) {
        Ok(taken) => {
            let caller =
                (taken.caller.kind == CallerKind::Plugin).then_some(taken.caller.plugin.as_deref());
            match brain.handle(&taken.method, &taken.args, caller.flatten()) {
                Ok(result) => json!({"call": call, "result": result}),
                Err(error) => json!({"call": call, "error": short(&error)}),
            }
        }
        Err(_) => json!({"call": call, "error": "unreadable"}),
    };
    let _ = client.call("service_reply", reply);
}

/// An error's code: its first line, short, never a call's words.
fn short(error: &anyhow::Error) -> Value {
    let text = format!("{error}");
    json!(
        text.lines()
            .next()
            .unwrap_or("failed")
            .chars()
            .take(64)
            .collect::<String>()
    )
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-voice-brain", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-voice-brain",
        env!("CARGO_PKG_VERSION"),
        "The brain of a Vendetta voice call; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let table = checked_table(explicit.as_deref(), "voice-brain", |table: &Table| {
        settings(table.clone()).map(drop)
    })?;
    let settings = settings(table.settings.unwrap_or_default())?;
    let socket = control_socket()?;
    let worker = Arc::new(link::Worker::connect(&socket)?);
    let folder = vendetta_protocol_rt::state_directory().join("voice-brain");
    let brain = brain::Brain::new(
        worker.clone(),
        settings,
        PROMPT.into(),
        Box::new(move |(argv, env), each| {
            Ok(Box::new(model::Process::start(argv, env, &folder, each)?) as Box<dyn model::Turns>)
        }),
    );
    let client = Arc::new(Client::connect(&socket, "voice-brain")?);
    // Subscribed before declaring, so no call is missed.
    client.subscribe(&[
        Topic::ServiceCalls,
        Topic::Agents,
        Topic::Transcripts,
        Topic::Activity,
    ])?;
    client.call(
        "set_services",
        json!({"services": [serde_json::to_value(declaration())?]}),
    )?;
    client.call("report_health", json!({"state": "running"}))?;
    let ticker = brain.clone();
    std::thread::Builder::new()
        .name("voice-brain-tick".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("Voice brain ticker", Duration::from_secs(120));
            loop {
                heartbeat.beat();
                ticker.tick();
                std::thread::sleep(TICK);
            }
        })?;
    let heartbeat = Heartbeat::new("Voice brain", Duration::from_secs(120));
    let mut checked = Instant::now();
    while heartbeat.running(&client)? {
        if checked.elapsed() > Duration::from_secs(5) {
            ensure!(!worker.closed(), "The worker closed a connection");
            checked = Instant::now();
        }
        match client.next_event(TICK)? {
            Some(Event::ServiceCall { call, service }) if service == SERVICE => {
                let (serving, brain) = (client.clone(), brain.clone());
                std::thread::Builder::new()
                    .name("voice-brain-call".into())
                    .spawn(move || serve(&serving, &brain, call))?;
            }
            Some(Event::Agents | Event::Resync) => brain.changed(None, false),
            Some(Event::Transcript { process_key }) => brain.changed(Some(&process_key), false),
            Some(Event::Activity { .. }) => brain.changed(None, true),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Table>("voice-brain");
    }

    #[test]
    fn settings_default_to_claude_sonnet_low_and_bound_progress() {
        let defaults = settings(Table::default()).unwrap();
        assert_eq!(defaults.harness, "claude");
        assert_eq!(defaults.model.as_deref(), Some("sonnet"));
        assert_eq!(defaults.effort.as_deref(), Some("low"));
        assert_eq!(defaults.progress, Duration::from_secs(45));
        let other = settings(Table {
            model_harness: Some("omp".into()),
            ..Table::default()
        })
        .unwrap();
        assert_eq!((other.model, other.effort), (None, None));
        for bad in [14, 301] {
            assert!(
                settings(Table {
                    progress_seconds: Some(bad),
                    ..Table::default()
                })
                .is_err()
            );
        }
    }

    #[test]
    fn its_methods_are_the_contracts_for_plugins_alone() {
        let service = declaration();
        let methods: Vec<(&str, Option<u64>)> = service
            .methods
            .iter()
            .map(|method| (method.name.as_str(), method.deadline_ms))
            .collect();
        assert_eq!(
            methods,
            [
                ("open", Some(10_000)),
                ("turn", Some(1_000)),
                ("focus", Some(2_000)),
                ("close", Some(2_000))
            ]
        );
        assert!(
            service
                .methods
                .iter()
                .all(|method| method.callers == [CallerKind::Plugin])
        );
    }
}
