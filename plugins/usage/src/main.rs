//! The Usage page (docs/usage.md): shows one card per provider login with
//! its rate-limit windows as meters (Claude, Antigravity, Codex, omp).

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};

mod collect;
mod format;
mod model;
mod page;

const ID: &str = "usage";
const CALL_TIME: Duration = Duration::from_secs(10);
const SETTLE: Duration = Duration::from_millis(500);
const AGY_RETRY_WAIT: Duration = Duration::from_secs(3);
const AGY_MAX_RETRIES: u8 = 3;

fn recheck_every() -> Duration {
    vendetta_protocol::timer("USAGE_RECHECK", Duration::from_secs(60))
}

/// The apps' Usage page: limits and quotas per login.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-usage", run);
}

struct Wake {
    pending: Mutex<collect::CollectScope>,
    signal: Condvar,
}

impl Wake {
    fn new() -> Self {
        Self {
            pending: Mutex::new(collect::CollectScope::all()),
            signal: Condvar::new(),
        }
    }

    fn trigger(&self, scope: collect::CollectScope) {
        if !scope.any() {
            return;
        }
        self.pending.lock().unwrap().merge(scope);
        self.signal.notify_one();
    }

    fn wait_or_timeout(&self, timeout: Duration) {
        let guard = self.pending.lock().unwrap();
        if !guard.any() {
            let _ = self.signal.wait_timeout(guard, timeout);
        }
    }

    fn take(&self) -> Option<collect::CollectScope> {
        let mut guard = self.pending.lock().unwrap();
        guard.any().then(|| std::mem::take(&mut *guard))
    }
}

struct SharedState {
    snapshot: Mutex<Option<model::UsageSnapshot>>,
    changed: AtomicBool,
    force_publish: AtomicBool,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            snapshot: Mutex::new(None),
            changed: AtomicBool::new(false),
            force_publish: AtomicBool::new(false),
        }
    }
}

#[derive(Default)]
struct Shown {
    page: Option<Value>,
    as_of_ms: i64,
}

#[derive(Default)]
struct Published {
    page: Shown,
    /// This computer's own app's, once another computer has something to show.
    own: Shown,
    nav: page::Nav,
}

fn collector_loop(reads: Client, wake: Arc<Wake>, shared: Arc<SharedState>) {
    let heartbeat = Heartbeat::new("usage: worker reads", Duration::from_secs(120));
    let mut state = collect::CollectorState::default();
    let recheck = recheck_every();
    let mut last_read = Instant::now() - recheck;
    let mut agy_retries: u8 = 0;
    let mut last_agy_check = Instant::now();
    loop {
        heartbeat.beat();
        if reads.closed() {
            return;
        }
        let woken = wake.take();
        let agy_retry = state.agy_awaited()
            && agy_retries < AGY_MAX_RETRIES
            && last_agy_check.elapsed() >= AGY_RETRY_WAIT;
        let scope = if let Some(scope) = woken {
            if scope.harnesses || (scope.agents && scope.people) {
                agy_retries = 0;
            }
            Some(scope)
        } else if last_read.elapsed() >= recheck {
            Some(collect::CollectScope {
                agents: true,
                agy_quota: true,
                ..Default::default()
            })
        } else if agy_retry {
            agy_retries += 1;
            Some(collect::CollectScope {
                agy_quota: true,
                ..Default::default()
            })
        } else {
            None
        };
        if let Some(scope) = scope {
            if scope.agents {
                last_read = Instant::now();
            }
            if scope.agy_quota || scope.harnesses {
                last_agy_check = Instant::now();
            }
            let snapshot =
                collect::collect(&reads, &mut state, scope, vendetta_protocol::now_ms_i64());
            if !state.agy_awaited() {
                agy_retries = 0;
            }
            *shared.snapshot.lock().unwrap() = Some(snapshot);
            shared.changed.store(true, Ordering::Release);
            // Enforce a minimum settle interval after a burst of events.
            std::thread::sleep(SETTLE);
            continue;
        }
        let mut wait = recheck
            .saturating_sub(last_read.elapsed())
            .min(Duration::from_secs(5));
        if state.agy_awaited() && agy_retries < AGY_MAX_RETRIES {
            wait = wait.min(AGY_RETRY_WAIT.saturating_sub(last_agy_check.elapsed()));
        }
        wake.wait_or_timeout(wait.max(Duration::from_millis(50)));
    }
}

fn next_page(
    snapshot: &model::UsageSnapshot,
    own: bool,
    shown: &Shown,
    force: bool,
) -> Option<Value> {
    if !force && let Some(prev) = &shown.page {
        let mut probe_snap = snapshot.clone();
        probe_snap.as_of_ms = shown.as_of_ms;
        if page::build(&probe_snap, own, shown.as_of_ms) == *prev {
            return None;
        }
    }
    let built = page::build(snapshot, own, snapshot.as_of_ms);
    (shown.page.as_ref() != Some(&built)).then_some(built)
}

fn publish(
    client: &Client,
    snapshot: &model::UsageSnapshot,
    published: &mut Published,
    force: bool,
) -> Result<()> {
    // Its own app's first: it reads the other page until this one is there.
    let apart = published.own.page.is_some() || !snapshot.agy_elsewhere.is_empty();
    let own = apart.then_some((true, &mut published.own));
    for (own, shown) in own.into_iter().chain([(false, &mut published.page)]) {
        if let Some(built) = next_page(snapshot, own, shown, force) {
            client.call_timeout("ui_set_page", built.clone(), CALL_TIME)?;
            shown.page = Some(built);
            shown.as_of_ms = snapshot.as_of_ms;
        }
    }
    if let Some(entry) = published.nav.next(snapshot, Instant::now()) {
        client.call_timeout(
            "ui_set_contributions",
            json!({"contributions": [entry]}),
            CALL_TIME,
        )?;
    }
    Ok(())
}

fn event_scope(event: &Event) -> collect::CollectScope {
    match event {
        Event::Agents | Event::Sandboxes | Event::ProxyTargets => collect::CollectScope {
            agents: true,
            ..Default::default()
        },
        // Another computer may have come or gone.
        Event::Coordinator => collect::CollectScope {
            agents: true,
            agy_quota: true,
            ..Default::default()
        },
        Event::Harnesses => collect::CollectScope {
            harnesses: true,
            agents: true,
            agy_quota: true,
            ..Default::default()
        },
        Event::People => collect::CollectScope {
            people: true,
            ..Default::default()
        },
        Event::Resync => collect::CollectScope::all(),
        _ => collect::CollectScope::default(),
    }
}

fn handle_event(client: &Client, event: Event, shared: &SharedState) -> collect::CollectScope {
    if let Event::UiCall { call, plugin } = &event
        && plugin == ID
    {
        if let Ok(taken) = client.call_timeout("ui_take", json!({"call": call}), CALL_TIME) {
            let mut scope = collect::CollectScope::default();
            let reply = match taken["action"].as_str() {
                Some("refresh") => {
                    shared.force_publish.store(true, Ordering::Release);
                    scope = collect::CollectScope::all();
                    json!({"call": call, "result": {"notice": "Refreshing"}})
                }
                _ => json!({"call": call, "error": "Unknown action"}),
            };
            let _ = client.call_timeout("ui_reply", reply, CALL_TIME);
            return scope;
        }
        return collect::CollectScope::default();
    }
    event_scope(&event)
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-usage",
        env!("CARGO_PKG_VERSION"),
        "The Vendetta apps' Usage page; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), ID)?;
    config.settings.context("Configure [plugins.usage]")?;
    let client = Client::from_env(ID)?;
    client.subscribe(&[
        Topic::Agents,
        Topic::People,
        Topic::Proxy,
        Topic::Sandboxes,
        Topic::Coordinator,
        Topic::Harnesses,
        Topic::UiCalls,
        Topic::Resync,
    ])?;

    let wake = Arc::new(Wake::new());
    let shared = Arc::new(SharedState::default());

    // Publish an initial fast snapshot from local non-secret caches right away
    // so `ui_page` is valid before the first worker scan finishes.
    let mut initial = model::UsageSnapshot {
        as_of_ms: vendetta_protocol::now_ms_i64(),
        ..model::UsageSnapshot::default()
    };
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from);
    let now_ms = initial.as_of_ms;
    collect::merge_local_caches(
        &mut initial,
        home.as_deref(),
        claude_dir.as_deref(),
        &vendetta_protocol_rt::state_directory(),
        model::AccountSource::Own,
        None,
        now_ms,
    );
    let mut published = Published::default();
    publish(&client, &initial, &mut published, false)?;
    client.call("report_health", json!({"state": "running"}))?;

    {
        let reads = Client::from_env(ID)?;
        let wake = wake.clone();
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("usage-reads".into())
            .spawn(move || collector_loop(reads, wake, shared))?;
    }

    let heartbeat = Heartbeat::new(ID, Duration::from_secs(120));
    while heartbeat.running(&client)? {
        if let Some(first) = client.next_event(Duration::from_millis(250))? {
            let mut scope = collect::CollectScope::default();
            for event in std::iter::once(first).chain(client.drain_events()?) {
                scope.merge(handle_event(&client, event, &shared));
            }
            wake.trigger(scope);
        }
        if shared.changed.swap(false, Ordering::AcqRel) {
            let snapshot = shared.snapshot.lock().unwrap().clone();
            let force = shared.force_publish.swap(false, Ordering::AcqRel);
            if let Some(snapshot) = snapshot {
                publish(&client, &snapshot, &mut published, force)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("usage");
    }

    #[test]
    fn event_scopes_ignore_transcripts_and_history_and_trigger_on_login_sources() {
        assert!(
            !event_scope(&Event::Transcript {
                process_key: "p1".into()
            })
            .any()
        );
        assert!(!event_scope(&Event::History).any());
        assert!(!event_scope(&Event::Teams).any());
        assert_eq!(
            event_scope(&Event::Agents),
            collect::CollectScope {
                agents: true,
                ..Default::default()
            }
        );
        assert_eq!(
            event_scope(&Event::People),
            collect::CollectScope {
                people: true,
                ..Default::default()
            }
        );
        assert_eq!(
            event_scope(&Event::Coordinator),
            collect::CollectScope {
                agents: true,
                agy_quota: true,
                ..Default::default()
            }
        );
        assert_eq!(event_scope(&Event::Resync), collect::CollectScope::all());
    }

    #[test]
    fn next_page_skips_unchanged_time_ticks_unless_forced_or_quota_changed() {
        let mut snap = page::tests::sample_snapshot();
        let mut published = Shown::default();
        let first = next_page(&snap, false, &published, false).expect("initial page publishes");
        published.page = Some(first);
        published.as_of_ms = snap.as_of_ms;

        // Advancing time without changing quota values does not republish.
        snap.as_of_ms += 120_000;
        assert!(next_page(&snap, false, &published, false).is_none());

        // Forced refresh republishes with the updated timestamp.
        assert!(next_page(&snap, false, &published, true).is_some());

        // Quota percentage change republishes even without force.
        snap.claude_accounts[0].limits[0].used_percent = 50.0;
        assert!(next_page(&snap, false, &published, false).is_some());
    }
}
