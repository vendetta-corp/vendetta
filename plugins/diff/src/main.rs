//! Agents' committed work as changes the owner reads and marks in the apps
//! (docs/dev/plans/diff-plugin.md): `vendetta diff` opens and keeps them,
//! the plugin follows each branch through its own mirror of the repo, and
//! publishes the Changes page, each agent's and team's, and each change at
//! each revision, built when a device opens it.
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};

mod build;
mod cache;
mod cli;
mod commands;
mod comments;
mod deleted;
mod diff;
mod git;
mod pages;
mod plugin;
mod publish;
mod store;
mod sync;
mod turn;
mod views;
mod watch;
mod work;

use plugin::Plugin;
#[cfg(test)]
use plugin::{Caller, ChatChange, chats_git, in_turn};
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use store::Store;
#[cfg(test)]
use store::{Change, State};

pub(crate) const CALL_TIME: Duration = Duration::from_secs(30);
/// How often repos with open changes are checked for moved refs.
const POLL: Duration = Duration::from_secs(2);
/// How often every open change is read again, for its base.
const RECHECK: Duration = Duration::from_secs(60);
/// The same, while refs are watched: only for what a watch can miss.
const RECHECK_WATCHED: Duration = Duration::from_secs(15 * 60);
/// How long moved refs stay still before one fetch takes them all.
const REFS_SETTLE: Duration = Duration::from_millis(300);
/// The shortest time between two reads of agents and teams.
const SETTLE: Duration = Duration::from_millis(500);
/// Pages built on request the plugin keeps: the worker's most.
pub(crate) const HELD: usize = 32;
pub(crate) const HISTORY: usize = 60;
/// How often an open change's pull request is looked up again.
pub(crate) const PULLS: Duration = Duration::from_secs(600);
pub(crate) const PLUGIN: &str = "diff";
/// The service the app reads each chat's change totals and pull request from.
const SERVICE: &str = "diff";

/// How long after a prompt an owner's transcript is read for marks: a
/// message sent while the agent works lands in it later.
pub(crate) const MARKS_FOR: Duration = Duration::from_secs(10 * 60);
/// Reading the branches again before a close: well under the 10 s the worker
/// waits for an action's answer.
pub(crate) const LOOK: Duration = Duration::from_secs(5);
/// A pass's share of the heartbeat's 120 s: a new base checks every open
/// change against it, about a second each, so a repo's pass spans turns.
pub(crate) const PASS: Duration = Duration::from_secs(20);

/// Changes: each agent's committed work as diffs you read and comment on in the apps.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `vendetta diff …` runs `vendetta-diff cli …`.
    if args.first().map(String::as_str) == Some("cli") {
        args.remove(0);
        vendetta_protocol_rt::quiet_when_unread();
        vendetta_protocol_rt::run_main("vendetta diff", || cli::run(args));
        return;
    }
    vendetta_protocol_rt::run_main("vendetta-diff", run);
}

pub(crate) use vendetta_protocol::now_ms_i64 as now_ms;

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-diff",
        env!("CARGO_PKG_VERSION"),
        "Agents' committed changes in the Vendetta apps; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "diff")?;
    config.settings.context("Configure [plugins.diff]")?;
    let client = Client::from_env(PLUGIN)?;
    client.subscribe(&[
        Topic::Agents,
        Topic::History,
        Topic::Deletions,
        Topic::Transcripts,
        Topic::Teams,
        Topic::UiCalls,
        Topic::Resync,
        Topic::Prompts,
        Topic::ServiceCalls,
    ])?;
    client.call(
        "set_services",
        json!({"services": [{"name": SERVICE, "methods": [{"name": "chats_git",
            "callers": ["plugin"], "deadline_ms": 5_000, "max_calls": 2}]}]}),
    )?;
    let root = vendetta_protocol_rt::state_directory().join("diff");
    let store = Store::load(&root.join("changes.json"))?;
    let mut plugin = Plugin::new(client, root, store);
    turn::clear(&plugin.root);
    plugin.read_context()?;
    let owners: Vec<String> = plugin
        .store
        .changes
        .values()
        .map(|c| c.owner.clone())
        .collect();
    for key in owners.iter().collect::<HashSet<_>>() {
        let _ = plugin.read_comments(key);
    }
    plugin.recheck();
    plugin.chats_deleted();
    plugin.watch.watch(&plugin.watched());
    plugin.publish()?;
    plugin
        .client
        .call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new(PLUGIN, Duration::from_secs(120));
    let mut polled = Instant::now();
    let mut checked = Instant::now();
    let mut read = Instant::now();
    let mut context_dirty = false;
    let mut dirty = false;
    while heartbeat.running(&plugin.client)? {
        let mut events = Vec::new();
        // Idle, nothing wakes the loop but events and moved refs.
        let wait = if !plugin.unfinished.is_empty() || plugin.deleting {
            Duration::ZERO
        } else if !plugin.watch.works() {
            Duration::from_millis(250)
        } else if plugin.watch.pending() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(2)
        };
        if let Some(event) = plugin.client.next_event(wait)? {
            events.push(event);
            events.extend(plugin.client.drain_events()?);
        }
        let mut transcripts = HashSet::new();
        for event in events {
            match event {
                Event::UiWanted { plugin: name, page } if name == PLUGIN => {
                    if let Err(error) = plugin.publish_wanted(&page) {
                        eprintln!("vendetta-diff: page {page}: {error:#}");
                    }
                }
                Event::UiCall { call, plugin: name } if name == PLUGIN => {
                    dirty |= plugin.answer(call);
                }
                Event::ServiceCall { call, service } if service == SERVICE => {
                    // From memory, so it answers inside the loop; never resent.
                    if plugin
                        .client
                        .call("service_take", json!({"call": call}))
                        .is_ok()
                    {
                        let _ = plugin.client.call(
                            "service_reply",
                            json!({"call": call, "result": plugin.chats_git()}),
                        );
                    }
                }
                Event::Transcript { process_key } => {
                    transcripts.insert(process_key);
                }
                Event::Agents | Event::Teams => context_dirty = true,
                Event::History => {
                    plugin.history_stale = true;
                    context_dirty = true;
                }
                // Read with the agents: a chat still running is not gone.
                Event::Deletions => {
                    plugin.deletions_stale = true;
                    context_dirty = true;
                }
                Event::Resync => {
                    plugin.deletions_stale = true;
                    plugin.history_stale = true;
                    context_dirty = true;
                }
                // A prompt sent: each change's owner may hold the owner's marks.
                Event::Prompts => {
                    let now = Instant::now();
                    for change in plugin.store.changes.values() {
                        plugin.prompted.insert(change.owner.clone(), now);
                    }
                }
                _ => {}
            }
        }
        if context_dirty && read.elapsed() >= SETTLE {
            read = Instant::now();
            context_dirty = false;
            plugin.read_context()?;
            plugin.chats_deleted();
            dirty = true;
        }
        plugin
            .prompted
            .retain(|_, since| since.elapsed() < MARKS_FOR);
        let keys: Vec<String> = plugin
            .live
            .iter()
            .filter(|(key, live)| {
                transcripts.contains(&live.process_key) && plugin.prompted.contains_key(*key)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            match plugin.read_comments(&key) {
                Ok(added) => dirty |= added,
                Err(error) => eprintln!("vendetta-diff: comments of {key}: {error:#}"),
            }
        }
        // Moved refs, once a burst of moves settles: one fetch each.
        for common in plugin.watch.settled(REFS_SETTLE) {
            if (plugin.stopping)() {
                break;
            }
            match plugin.refresh_repo(&common) {
                Ok(moved) => dirty |= moved,
                Err(error) => eprintln!("vendetta-diff: {}: {error:#}", common.display()),
            }
            plugin.watch.watch(&plugin.watched());
        }
        if plugin.deleting && !(plugin.stopping)() {
            dirty |= plugin.chats_deleted();
        }
        // A pass that yielded goes on, one repo a turn, between beats.
        if let Some(common) = plugin.unfinished.keys().next().cloned()
            && !(plugin.stopping)()
        {
            match plugin.resume_repo(&common) {
                Ok(moved) => dirty |= moved,
                Err(error) => {
                    plugin.unfinished.remove(&common);
                    eprintln!("vendetta-diff: {}: {error:#}", common.display());
                }
            }
        }
        if !plugin.watch.works() && polled.elapsed() >= POLL {
            polled = Instant::now();
            dirty |= plugin.poll();
        }
        let recheck = if plugin.watch.works() {
            RECHECK_WATCHED
        } else {
            RECHECK
        };
        if checked.elapsed() >= recheck {
            checked = Instant::now();
            dirty |= plugin.recheck();
            dirty |= plugin.check_pulls(false, None);
        }
        if dirty {
            dirty = false;
            plugin.publish()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod turn_tests {
    use super::in_turn;

    #[test]
    fn a_commit_belongs_to_the_turn_it_was_made_in() {
        // Began at 10 s, idle at 20 s.
        assert!(in_turn(15_000, 10_000, 20_000));
        assert!(
            in_turn(9_000, 10_000, 20_000),
            "whole-second times round down"
        );
        assert!(in_turn(21_000, 10_000, 20_000));
        assert!(!in_turn(7_000, 10_000, 20_000), "before the turn");
        // Made after the agent went idle, though seen at a late turn end.
        assert!(!in_turn(23_000, 10_000, 20_000));
        // An end unknown, or older than the start: no upper bound.
        assert!(in_turn(99_000, 10_000, 0));
        assert!(in_turn(99_000, 10_000, 5_000));
    }
}
