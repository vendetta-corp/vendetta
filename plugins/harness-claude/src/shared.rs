//! The `claude-shared` service: Claude sessions kept in step with the skills
//! and MCP servers the admin shares (docs/protocol.md, "Shared skills and
//! MCP servers").
//!
//! Inside a sandbox it runs the reloads ([`reloader`]) and says which of the
//! admin's names the sandbox has of its own ([`clashes`]). On a host (the
//! admin's, a person's) it hands the admin's request to every sandbox the
//! worker links, follows their notes into this worker's chats for a day, and
//! asks them for their own names. It marks a session that waits for the
//! admin's reload with the `reload_pending` annotation and writes each
//! chat's note with `agent_note`.
mod clashes;
mod reloader;

use anyhow::{Context, Result};
use reloader::{CONFIRM, REFUSALS, Reloader, SETTLED, Session};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Event, Heartbeat, Topic};

const SERVICE: &str = "claude-shared";
/// The harness whose sessions it reloads.
const PROVIDER: &str = "claude";
/// How often the pass runs; `VENDETTA_TEST_SHARED_TICK_MS` in a test.
const TICK: Duration = Duration::from_secs(2);
/// How long after a request a host follows its sandboxes' notes.
const FOLLOW: Duration = Duration::from_secs(24 * 3600);
/// Reloads one pass sends, each bounded by `SEND`: the pass stays well within
/// its heartbeat.
const PER_PASS: usize = 6;
const SEND: Duration = Duration::from_secs(20);
const HUNG: Duration = Duration::from_secs(300);

/// What this plugin holds while it runs: a sandbox's reloads, a host's view
/// of its sandboxes.
#[derive(Default)]
struct State {
    reloader: Reloader,
    /// The conversations annotated `reload_pending` now.
    annotated: BTreeSet<String>,
    /// On a host: until when it follows its sandboxes, the newest note taken
    /// from each, and their counts.
    follow_until: Option<Instant>,
    taken: BTreeMap<String, u64>,
    counts: BTreeMap<String, (u64, u64)>,
}

struct Shared {
    client: Client,
    state: Mutex<State>,
    inside: bool,
    state_dir: PathBuf,
    kept_path: PathBuf,
}

/// Starts the service beside the harness; any failure ends the plugin, for
/// its supervisor to restart.
pub fn start() {
    let spawned = std::thread::Builder::new()
        .name("claude-shared".into())
        .spawn(|| {
            if let Err(error) = run() {
                eprintln!("vendetta-harness-claude: shared tools: {error:#}");
                std::process::exit(1);
            }
        });
    if let Err(error) = spawned {
        eprintln!("vendetta-harness-claude: shared tools: {error}");
        std::process::exit(1);
    }
}

fn method(name: &str) -> Value {
    json!({"name": name, "callers": ["plugin", "any"], "remote": ["host", "admin"],
           "deadline_ms": 60_000})
}

fn run() -> Result<()> {
    let state_dir = vendetta_protocol::state_directory();
    let kept_path = state_dir.join("harness-claude/shared-reload.json");
    let mut state = State::default();
    state.reloader.kept = reloader::load(&kept_path);
    let shared = Arc::new(Shared {
        client: Client::from_env("harness-claude-shared")?,
        state: Mutex::new(state),
        inside: std::env::var_os(vendetta_protocol::SANDBOX_ENV).is_some(),
        state_dir,
        kept_path,
    });
    let heartbeat = Heartbeat::new("Claude shared tools", HUNG);
    shared.client.subscribe(&[Topic::ServiceCalls])?;
    shared.client.call(
        "set_services",
        json!({"services": [{"name": SERVICE, "methods": [method("reload"), method("status")]}]}),
    )?;
    let tick = vendetta_protocol::timer("SHARED_TICK", TICK);
    let mut passed = Instant::now();
    loop {
        heartbeat.beat();
        anyhow::ensure!(!shared.client.closed(), "Control connection closed");
        if let Some(Event::ServiceCall { call, service }) = shared.client.next_event(tick)?
            && service == SERVICE
        {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("claude-shared-call".into())
                .spawn(move || answer(&shared, call))
                .context("Start a call")?;
        }
        if passed.elapsed() >= tick {
            passed = Instant::now();
            let result = if shared.inside {
                pass(&shared)
            } else {
                follow(&shared);
                Ok(())
            };
            if let Err(error) = result {
                eprintln!("vendetta-harness-claude: shared tools: {error:#}");
            }
            hand_on(&shared);
        }
    }
}

fn answer(shared: &Shared, call: u64) {
    let Ok(taken) = shared.client.call("service_take", json!({"call": call})) else {
        return;
    };
    let args = &taken["args"];
    // In a sandbox anyone of its own may ask, as its host does; on a host only
    // its plugins and the admin's worker, never an agent there.
    let kind = taken["caller"]["kind"].as_str().unwrap_or_default();
    let result = match (taken["method"].as_str(), shared.inside) {
        _ if !shared.inside && !matches!(kind, "plugin" | "worker") => Err(anyhow::anyhow!(
            "service_refused: on a host, claude-shared serves its plugins and the admin's worker"
        )),
        (Some("reload"), inside) => match from(&taken["caller"], &args["from"], inside) {
            Ok(from) if inside => reload_here(shared, from.as_deref()),
            Ok(from) => {
                only(&args["sandboxes"]).map(|only| reload_sandboxes(shared, &json!(from), only))
            }
            Err(error) => Err(error),
        },
        (Some("status"), true) => Ok(status_here(shared, args)),
        (Some("status"), false) => Ok(status_sandboxes(shared, &args["names"])),
        _ => Err(anyhow::anyhow!("claude-shared has reload and status")),
    };
    hand_on(shared);
    let reply = match result {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    // Never resent: a lost answer is the caller's to treat as uncertain.
    let _ = shared.client.call("service_reply", reply);
}

/// The longest name a reload's notes give.
const FROM: usize = 64;

/// Whom a reload's notes name: `from` only from the worker of the sandbox's
/// host or the admin (on a host, also its own plugins: the admin's Claude
/// proxy), one line of at most [`FROM`] characters, refused otherwise. Any
/// other caller's `from` is ignored: the notes say "the admin".
fn from(caller: &Value, from: &Value, inside: bool) -> Result<Option<String>> {
    let on_behalf = caller["on_behalf"].as_str();
    let trusted = match caller["kind"].as_str() {
        Some("worker") => {
            matches!(on_behalf, Some("host" | "admin")) || (!inside && on_behalf.is_none())
        }
        Some("plugin") => !inside,
        _ => false,
    };
    if !trusted || from.is_null() {
        return Ok(None);
    }
    let text = from.as_str().unwrap_or_default();
    anyhow::ensure!(
        !text.trim().is_empty()
            && text.chars().count() <= FROM
            && !text.chars().any(char::is_control),
        "from is one line of at most {FROM} characters"
    );
    Ok(Some(text.to_owned()))
}

fn live(shared: &Shared) -> Result<Vec<Session>> {
    let listed = shared
        .client
        .call_timeout("list_agents", json!({}), Duration::from_secs(20))?;
    Ok(reloader::sessions(&listed, PROVIDER))
}

fn helper(shared: &Shared, session_or: (&str, u32, &str)) -> Option<String> {
    reloader::helper(&shared.state_dir, session_or.0, session_or.1, session_or.2)
}

/// Inside a sandbox: the admin's request (`reload {from}`), handed on by
/// its host.
fn reload_here(shared: &Shared, from: Option<&str>) -> Result<Value> {
    let Some((current, modified)) = reloader::digests(&reloader::local_dir()) else {
        return Ok(json!({"sessions": []}));
    };
    let live = live(shared)?;
    let mut state = shared.state.lock().unwrap();
    let sessions = state
        .reloader
        .ask(&current, modified, &live, from, |session| {
            helper(shared, (&session.provider, session.pid, &session.start)).is_some()
        });
    Ok(json!({"sessions": sessions}))
}

/// Inside a sandbox: `{stale, pending, notes}` after `after`, and with
/// `names` its own of them (`clashes`).
fn status_here(shared: &Shared, args: &Value) -> Value {
    let state = shared.state.lock().unwrap();
    let (stale, pending) = state.reloader.counts();
    let mut status = json!({"stale": stale, "pending": pending,
        "notes": state.reloader.notes_after(args["after"].as_u64().unwrap_or(0))});
    if !args["names"].is_null() {
        status["clashes"] = clashes::clashes(&args["names"]);
    }
    status
}

/// The most sandboxes a reload may name.
const MAX_ONLY: usize = 256;

/// The sandboxes a reload names (`sandboxes`), to ask again those an earlier
/// one did not reach; every sandbox when it names none.
fn only(names: &Value) -> Result<Option<Vec<String>>> {
    if names.is_null() {
        return Ok(None);
    }
    let names: Vec<String> = names
        .as_array()
        .filter(|names| names.len() <= MAX_ONLY)
        .and_then(|names| {
            names
                .iter()
                .map(|name| {
                    name.as_str()
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                })
                .collect()
        })
        .with_context(|| format!("sandboxes is a list of at most {MAX_ONLY} names"))?;
    Ok(Some(names))
}

/// On a host: every linked sandbox, or those `only` names, reloads for the
/// admin's request, and their notes are followed from now on. `unreachable`
/// names those the request certainly did not reach, to ask again; one it may
/// have reached is never asked again.
fn reload_sandboxes(shared: &Shared, from: &Value, only: Option<Vec<String>>) -> Value {
    shared.state.lock().unwrap().follow_until = Some(Instant::now() + FOLLOW);
    let call = &|at: Value| {
        shared.client.call_timeout(
            "service_call",
            json!({"service": SERVICE, "method": "reload", "args": {"from": from},
                   "at": at, "deadline_ms": 20_000}),
            Duration::from_secs(30),
        )
    };
    let items = match only {
        None => results(call(json!({"sandboxes": "all"}))),
        Some(names) => {
            std::thread::scope(|scope| {
                let calls: Vec<_> = names
                    .iter()
                    .map(|name| (name, scope.spawn(move || call(json!({"sandbox": name})))))
                    .collect();
                calls
                .into_iter()
                .map(|(name, call)| match call.join() {
                    Ok(Ok(result)) => json!({"sandbox": name, "result": result}),
                    Ok(Err(error)) => json!({"sandbox": name, "error": format!("{error:#}")}),
                    Err(_) => json!({"sandbox": name, "error": "service_uncertain: the call panicked"}),
                })
                .collect()
            })
        }
    };
    let mut sessions = Vec::new();
    let mut unreachable = Vec::new();
    for item in items {
        let sandbox = item["sandbox"].as_str().unwrap_or_default().to_owned();
        match item.get("result") {
            Some(result) => {
                for session in result["sessions"].as_array().into_iter().flatten() {
                    if let Some(key) = session["conversation_key"]
                        .as_str()
                        .and_then(|key| vendetta_protocol::sandbox_key(&sandbox, key))
                    {
                        sessions.push(json!({"conversation_key": key, "state": session["state"]}));
                    }
                }
            }
            None => {
                let error = item["error"].as_str().unwrap_or_default();
                eprintln!("vendetta-harness-claude: reloading {sandbox}'s sessions: {error}");
                if !error.contains("service_uncertain") {
                    unreachable.push(sandbox);
                }
            }
        }
    }
    json!({"sessions": sessions, "unreachable": unreachable})
}

/// A `sandboxes: "all"` call's answers, or none when the call failed.
fn results(said: Result<Value>) -> Vec<Value> {
    match said {
        Ok(said) => said["results"].as_array().cloned().unwrap_or_default(),
        Err(error) => {
            eprintln!("vendetta-harness-claude: shared tools: {error:#}");
            Vec::new()
        }
    }
}

/// On a host: its sandboxes' counts, as followed, and with `names` each
/// sandbox's own of them, asked of all at once within a few seconds; one
/// that does not answer in time is left out. A host's own Claude folders
/// are the admin's, never a person's own: its `clashes` are empty.
fn status_sandboxes(shared: &Shared, names: &Value) -> Value {
    let (stale, pending) = shared
        .state
        .lock()
        .unwrap()
        .counts
        .values()
        .fold((0, 0), |(s, p), (ms, mp)| (s + ms, p + mp));
    let mut sandboxes = serde_json::Map::new();
    if !names.is_null() {
        let said = shared.client.call_timeout(
            "service_call",
            json!({"service": SERVICE, "method": "status", "args": {"after": u64::MAX, "names": names},
                   "at": {"sandboxes": "all"}, "deadline_ms": 3_000}),
            Duration::from_secs(10),
        );
        for item in results(said) {
            if let (Some(sandbox), Some(clashes)) = (
                item["sandbox"].as_str(),
                item["result"]["clashes"].as_object(),
            ) {
                sandboxes.insert(sandbox.to_owned(), Value::Object(clashes.clone()));
            }
        }
    }
    json!({"stale": stale, "pending": pending, "clashes": {"skills": [], "mcp": []},
           "sandboxes": sandboxes})
}

/// On a host, while a request is recent: each sandbox's new notes, keyed as
/// this worker names its agents, and its counts.
fn follow(shared: &Shared) {
    if !shared
        .state
        .lock()
        .unwrap()
        .follow_until
        .is_some_and(|until| Instant::now() < until)
    {
        return;
    }
    let said = shared.client.call_timeout(
        "service_call",
        json!({"service": SERVICE, "method": "status", "args": {"after": 0},
               "at": {"sandboxes": "all"}, "deadline_ms": 5_000}),
        Duration::from_secs(15),
    );
    let mut state = shared.state.lock().unwrap();
    for item in results(said) {
        let (Some(sandbox), Some(result)) = (item["sandbox"].as_str(), item.get("result")) else {
            continue;
        };
        state.counts.insert(
            sandbox.to_owned(),
            (
                result["stale"].as_u64().unwrap_or(0),
                result["pending"].as_u64().unwrap_or(0),
            ),
        );
        let after = state.taken.get(sandbox).copied();
        let mut newest = after.unwrap_or(0);
        for note in result["notes"].as_array().into_iter().flatten() {
            let (Some(id), Some(key), Some(text)) = (
                note["id"].as_u64(),
                note["conversation_key"].as_str(),
                note["text"].as_str(),
            ) else {
                continue;
            };
            newest = newest.max(id);
            // The first look takes what is there as already told.
            if after.is_some_and(|after| id > after)
                && let Some(key) = vendetta_protocol::sandbox_key(sandbox, key)
            {
                state.reloader.outbox.push((key, text.to_owned()));
            }
        }
        state.taken.insert(sandbox.to_owned(), newest);
    }
}

/// One pass inside a sandbox.
fn pass(shared: &Shared) -> Result<()> {
    let Some((current, modified)) = reloader::digests(&reloader::local_dir()) else {
        return Ok(());
    };
    let live = live(shared)?;
    let mut work = Vec::new();
    {
        let mut state = shared.state.lock().unwrap();
        let reloader = &mut state.reloader;
        reloader.observe(&current, modified, &live);
        reloader.retain(&live);
        let since = reloader.kept.mcp_since_ms;
        let stale = live
            .iter()
            .filter(|session| reloader.stale(session, &current, since))
            .count();
        reloader.stale = stale;
        let settled = vendetta_protocol::timer("SHARED_SETTLED", SETTLED);
        for session in &live {
            let Some(pending) = reloader.pending.get_mut(&session.process_key) else {
                continue;
            };
            pending.id = session.id.clone();
            if !session.idle {
                pending.idle_since = None;
                continue;
            }
            let since = *pending.idle_since.get_or_insert_with(Instant::now);
            if pending.dispatched.is_none() && since.elapsed() >= settled && work.len() < PER_PASS {
                work.push((session.process_key.clone(), pending.clone()));
            }
        }
    }
    for (key, pending) in work {
        let before = helper(shared, (&pending.provider, pending.pid, &pending.start));
        // No Mod connection: nothing can reload it in place.
        if before.is_none() {
            shared
                .state
                .lock()
                .unwrap()
                .reloader
                .give_up(&key, &current.mcp);
            continue;
        }
        let text = if pending.force {
            "/reload-plugins --force"
        } else {
            "/reload-plugins"
        };
        let sent = shared.client.call_timeout(
            "send_message",
            json!({"id": pending.id, "text": text, "require_idle": true}),
            SEND,
        );
        let mut state = shared.state.lock().unwrap();
        let reloader = &mut state.reloader;
        let Some(entry) = reloader.pending.get_mut(&key) else {
            continue;
        };
        match sent {
            // Refused before it went out: waits for idle again, until it has
            // been refused too often while reading idle.
            Ok(receipt) if receipt["submitted"] != true => {
                entry.idle_since = None;
                entry.refusals += 1;
                if entry.refusals >= REFUSALS {
                    eprintln!(
                        "vendetta-harness-claude: the reload of {key} was refused {REFUSALS} times"
                    );
                    reloader.give_up(&key, &current.mcp);
                }
            }
            // Out, or uncertain: the plugin reload restarts the Mod, whose
            // reply is lost with it. Never sent again; the Mod confirms it.
            _ => entry.dispatched = Some((Instant::now(), before)),
        }
    }
    // Confirmations: the Mod registered again after the command.
    let mut state = shared.state.lock().unwrap();
    let reloader = &mut state.reloader;
    let mut done = Vec::new();
    for (key, pending) in &reloader.pending {
        let Some((at, before)) = &pending.dispatched else {
            continue;
        };
        let now = helper(shared, (&pending.provider, pending.pid, &pending.start));
        if now.is_some() && now != *before {
            done.push((key.clone(), true));
        } else if at.elapsed() >= CONFIRM {
            done.push((key.clone(), false));
        }
    }
    for (key, confirmed) in done {
        if !confirmed {
            eprintln!(
                "vendetta-harness-claude: the reload of {key} was not confirmed; it is not sent again"
            );
            reloader.give_up(&key, &current.mcp);
            continue;
        }
        let Some(pending) = reloader.pending.remove(&key) else {
            continue;
        };
        if pending.force {
            reloader
                .kept
                .loaded
                .insert(key.clone(), current.mcp.clone());
            let from = pending.from.unwrap_or_else(|| "the admin".into());
            reloader.note(
                &pending.conversation_key,
                &format!("Reloaded to pick up new tools from {from}"),
            );
        }
    }
    Ok(())
}

/// Hands the worker what changed: `reload_pending` on the sessions waiting
/// for the admin's reload, new notes, and what is kept across a restart.
fn hand_on(shared: &Shared) {
    let (marks, notes, kept) =
        {
            let mut state = shared.state.lock().unwrap();
            let forced = state.reloader.forced();
            let mut marks: Vec<Value> = forced
                .difference(&state.annotated)
                .map(|key| json!({"conversation_key": key, "key": "reload_pending", "value": true}))
                .collect();
            marks.extend(state.annotated.difference(&forced).map(
                |key| json!({"conversation_key": key, "key": "reload_pending", "value": null}),
            ));
            let notes = std::mem::take(&mut state.reloader.outbox);
            (marks, notes, state.reloader.kept.clone())
        };
    if !marks.is_empty() {
        match shared
            .client
            .call("annotate_agents", json!({"set": marks.clone()}))
        {
            Ok(_) => {
                let mut state = shared.state.lock().unwrap();
                for mark in &marks {
                    let key = mark["conversation_key"].as_str().unwrap_or_default();
                    if mark["value"].is_null() {
                        state.annotated.remove(key);
                    } else {
                        state.annotated.insert(key.to_owned());
                    }
                }
            }
            Err(error) => eprintln!("vendetta-harness-claude: reload_pending: {error:#}"),
        }
    }
    for (key, text) in notes {
        // A note is written once; one the worker refused is not retried.
        if let Err(error) = shared
            .client
            .call("agent_note", json!({"conversation_key": key, "text": text}))
        {
            eprintln!("vendetta-harness-claude: a chat's note: {error:#}");
        }
    }
    if shared.inside
        && let Err(error) = save_if_changed(shared, &kept)
    {
        eprintln!("vendetta-harness-claude: keep the reloads: {error:#}");
    }
}

fn save_if_changed(shared: &Shared, kept: &reloader::Kept) -> Result<()> {
    static SAVED: Mutex<Option<reloader::Kept>> = Mutex::new(None);
    let mut saved = SAVED.lock().unwrap();
    if saved.as_ref() == Some(kept) {
        return Ok(());
    }
    reloader::save(&shared.kept_path, kept)?;
    *saved = Some(kept.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reload_names_the_sandboxes_to_ask_again_or_none() {
        assert_eq!(only(&Value::Null).unwrap(), None);
        assert_eq!(
            only(&json!(["home", "shop"])).unwrap(),
            Some(vec!["home".to_owned(), "shop".to_owned()])
        );
        assert!(only(&json!("home")).is_err());
        assert!(only(&json!([""])).is_err());
        assert!(only(&json!([1])).is_err());
        assert!(only(&json!(vec!["s"; MAX_ONLY + 1])).is_err());
    }

    #[test]
    fn methods_take_the_host_the_admin_and_plugins() {
        let method: vendetta_protocol::services::MethodDeclaration =
            serde_json::from_value(method("reload")).unwrap();
        use vendetta_protocol::services::{CallerKind, Remote};
        assert_eq!(method.callers, [CallerKind::Plugin, CallerKind::Any]);
        assert_eq!(method.remote, [Remote::Host, Remote::Admin]);
    }

    #[test]
    fn only_the_host_or_the_admin_names_who_shared() {
        let host = json!({"kind": "worker", "on_behalf": "host"});
        let admin = json!({"kind": "worker", "on_behalf": "admin"});
        let agent = json!({"kind": "any"});
        let plugin = json!({"kind": "plugin", "plugin": "claude-proxy"});
        let name = json!("Georgi");
        assert_eq!(from(&host, &name, true).unwrap().as_deref(), Some("Georgi"));
        assert_eq!(
            from(&admin, &name, true).unwrap().as_deref(),
            Some("Georgi")
        );
        // Anyone else in the sandbox: ignored, the notes say "the admin".
        assert_eq!(from(&agent, &name, true).unwrap(), None);
        assert_eq!(from(&plugin, &name, true).unwrap(), None);
        assert_eq!(from(&agent, &json!("x".repeat(500)), true).unwrap(), None);
        // On a host, its own plugin (the admin's proxy) names the admin.
        assert_eq!(
            from(&plugin, &name, false).unwrap().as_deref(),
            Some("Georgi")
        );
        assert_eq!(from(&host, &Value::Null, true).unwrap(), None);
        for bad in [
            json!("x".repeat(65)),
            json!("two\nlines"),
            json!(""),
            json!(7),
        ] {
            assert!(from(&host, &bad, true).is_err(), "{bad}");
        }
        assert!(from(&host, &json!("x".repeat(64)), true).is_ok());
    }

    #[test]
    fn a_failed_fan_out_answers_nothing() {
        assert!(results(Err(anyhow::anyhow!("sandbox_unknown"))).is_empty());
        let said =
            json!({"results": [{"sandbox": "m", "result": {}}, {"sandbox": "n", "error": "x"}]});
        assert_eq!(results(Ok(said)).len(), 2);
    }
}
