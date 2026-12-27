//! Approval cards across workers: the open requests of every other worker's
//! agents beside this one's, a decision sent to the worker whose agent asks,
//! and those two calls answered for another of the owner's workers. Each worker
//! keeps its own requests, rules, and audit; what another one writes is cleaned
//! here before anyone reads it.
use super::fleet::{UNLINKED, listed};
use super::one_call::send_once;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vendetta_base::link::link;
use vendetta_protocol::rpc::coordinator::{COORDINATOR_UNREACHABLE, FleetCall, WORKER_UNCERTAIN};
use vendetta_protocol::secrets::{
    Actor, DecideArgs, ErrorCode, MAX_VALUE, Passed, PassedPlugin, RequestsAnswer, SECRET_DECIDE,
    SECRET_REQUESTS, SealedAnswer, SecretRequest, SilentWorker, valid_request_id,
};
use vendetta_protocol::{prompt_worker, worker_identity};
use vendetta_protocol_rt::{deadline, uncertain};
use vendetta_secrets::{Who, coded};

/// The other workers' requests are listed within this, or theirs are unanswered:
/// a little over what the coordinator gives each of them.
const LISTED_WITHIN: Duration = Duration::from_secs(3);
/// A decision on another worker's request ends within this, all it waits on
/// included: a messaging router that waits for it stops beating for 90 s at most.
/// `VENDETTA_TEST_SECRET_DECIDE_MS` in a test.
fn decided_within() -> Duration {
    vendetta_protocol::deadline("SECRET_DECIDE", Duration::from_secs(60))
}

/// Why a terminal that came in over ssh has only this worker's own cards.
const OVER_SSH: &str = "this terminal came in over ssh, so other workers' requests are neither shown nor decided in it: use the app, or a terminal on the machine whose agent asks";

/// The workers but this one: `(id, name)`.
fn others() -> Vec<(String, String)> {
    let me = vendetta_base::enrollment::enrollment().map(|enrolled| enrolled.worker_id);
    let workers = super::coordinator::workers().workers.into_iter();
    workers
        .filter(|worker| me.as_ref() != Some(&worker.id))
        .map(|worker| (worker.id, plain(&worker.name)))
        .collect()
}

/// Whether `request` is another worker's.
pub fn elsewhere(request: &str) -> bool {
    prompt_worker(request).is_some()
}

/// The open requests of this worker, `own`, and of every other, as each gives
/// them to `who`: an agent's there, by its wrapped conversation, naming its
/// worker. A worker that did not answer is `unanswered`. With `only`, no other
/// request is listed, and one of this worker's own asks no other worker. A
/// terminal that came in `over_ssh` is given none of theirs.
pub fn requests(
    mut own: RequestsAnswer,
    who: &Who,
    only: Option<&str>,
    over_ssh: impl FnOnce() -> bool,
) -> RequestsAnswer {
    if only.is_some_and(|id| !elsewhere(id)) {
        return own;
    }
    let others = others();
    if others.is_empty() {
        return own;
    }
    if *who == Who::Owner && over_ssh() {
        own.withheld = Some(OVER_SSH.into());
        return own;
    }
    let Ok(passed) = passed(who, None) else {
        return own;
    };
    let args = json!({"passed": passed});
    let asked = link().map(|link| {
        deadline::by(Instant::now() + LISTED_WITHIN, || {
            listed(&link, SECRET_REQUESTS, &args)
        })
    });
    // Whether the coordinator itself did not answer, so no worker's link is known.
    let unheard = matches!(asked, Some(Err(_)));
    let unasked = if unheard {
        "The coordinator did not answer"
    } else {
        "Not linked to the coordinator now"
    };
    let (answered, failed) = asked.and_then(Result::ok).unwrap_or_default();
    for (id, name) in others {
        if answered.iter().any(|(answered, ..)| *answered == id) {
            continue;
        }
        let (why, asked) = match failed.iter().find(|failed| failed.id == id) {
            // One that refuses `who`, such as a platform whose approvals are off
            // there, has none for it.
            Some(failed) if failed.why.contains("owner_only: ") => continue,
            Some(failed) => (plain(&failed.why), true),
            None => (unasked.into(), unheard),
        };
        own.unanswered.push(SilentWorker {
            id,
            name,
            why,
            asked,
        });
    }
    for (id, name, result) in answered {
        own.requests.extend(theirs(&id, &plain(&name), result));
    }
    if let Some(only) = only {
        own.requests.retain(|request| request.id == only);
        let worker = prompt_worker(only).map(|(worker, _)| worker);
        own.unanswered.retain(|silent| Some(&*silent.id) == worker);
    }
    own.requests.sort_by_key(|request| request.at_ms);
    own
}

/// The requests worker `id`, named `name`, answered: its own agents' alone, by
/// ids of the form every worker gives them, and as many as one holds open. Read
/// one by one, so one this worker cannot read hides none of the others.
fn theirs(id: &str, name: &str, mut result: Value) -> impl Iterator<Item = SecretRequest> {
    let requests = (result.get_mut("requests"))
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    requests
        .into_iter()
        .filter_map(move |mut request| {
            clean(&mut request);
            let mut request: SecretRequest = serde_json::from_value(request).ok()?;
            let (worker, own) = prompt_worker(&request.id)?;
            let Actor::Agent(agent) = &mut request.requester else {
                return None;
            };
            let (runs, _) = worker_identity(&agent.conversation_key)?;
            if worker != id || runs != id || !valid_request_id(own) {
                return None;
            }
            agent.worker = Some(name.to_owned());
            Some(request)
        })
        .take(vendetta_secrets::OPEN_TOTAL)
}

/// `text` as another worker wrote it, on one line, without what a terminal obeys
/// or a reader cannot see.
pub(super) fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !vendetta_kit::secret_card::hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Every text in `value` made [`plain`].
pub(super) fn clean(value: &mut Value) {
    match value {
        Value::String(text) => *text = plain(text),
        Value::Array(items) => items.iter_mut().for_each(clean),
        Value::Object(fields) => fields.values_mut().for_each(clean),
        _ => {}
    }
}

/// `secret_decide` on another worker's open request, there, for `who`, whom this
/// worker checked and no terminal that came in `over_ssh` is. What the owner
/// typed crosses sealed to that worker, so neither the coordinator nor anything
/// on the way reads it. Refused `worker_unreachable` or `secrets_unsealed`,
/// nothing was sent; `worker_uncertain`, it may have been decided. Either way it
/// ends by one deadline ([`decided_within`]).
pub fn decide(args: DecideArgs, who: &Who, over_ssh: impl FnOnce() -> bool) -> Result<Value> {
    let within = decided_within();
    deadline::by(Instant::now() + within, || {
        decide_there(args, who, over_ssh, within)
    })
}

/// [`decide`], the worker taking the decision within `most`.
fn decide_there(
    mut args: DecideArgs,
    who: &Who,
    over_ssh: impl FnOnce() -> bool,
    most: Duration,
) -> Result<Value> {
    let (worker, request) = prompt_worker(&args.request).context("Not another worker's request")?;
    ensure!(
        *who != Who::Owner || !over_ssh(),
        "owner_only: {SECRET_DECIDE}: {OVER_SSH}"
    );
    let link = link().context(UNLINKED)?;
    let sealed = (args.value.take())
        .map(|value| {
            ensure!(value.expose().len() <= MAX_VALUE, "secrets_too_large");
            let key = super::credentials::sealing_key(worker)
                .map_err(|error| anyhow!("worker_unreachable: {error:#}"))?;
            let unsealed = |why: &str| coded(ErrorCode::Unsealed, why);
            let key = key.ok_or_else(|| {
                unsealed("the agent's worker, on a host another one made, has no key to seal what you type to; answer in a terminal there")
            })?;
            vendetta_secrets::sealed::seal_answer(&key, request, &value)
                .map_err(|error| unsealed(&format!("{error:#}")))
        })
        .transpose()?;
    let mut params = serde_json::to_value(&args)?;
    params["passed"] = json!(passed(who, sealed)?);
    let call = FleetCall {
        method: SECRET_DECIDE.to_owned(),
        params,
        worker: Some(worker.to_owned()),
        ..Default::default()
    };
    // Never asked again by itself: a second decision is the owner's second tap.
    let mut answer = send_once(&link, &call, most).map_err(|error| {
        let said = plain(&format!("{error:#}"));
        if uncertain(&error) {
            anyhow!("{WORKER_UNCERTAIN}: {said}; it may have been decided")
        } else if said.starts_with(COORDINATOR_UNREACHABLE) {
            anyhow!("worker_unreachable: {said}")
        } else {
            anyhow!(said)
        }
    })?;
    clean(&mut answer);
    Ok(answer)
}

/// What another worker is told of `who`, whom this one lets decide.
fn passed(who: &Who, sealed: Option<SealedAnswer>) -> Result<Passed> {
    let plugin = match who {
        Who::Owner => None,
        Who::Plugin {
            name,
            approves: true,
            apps,
        } => Some(PassedPlugin {
            name: name.clone(),
            apps: *apps,
        }),
        _ => bail!("owner_only: another worker's requests are the owner's to decide"),
    };
    Ok(Passed { plugin, sealed })
}

/// `secret_requests` or `secret_decide` for another of the owner's workers: on
/// this one's requests, with this one's rules for whoever asks there.
pub fn for_another(method: &str, mut params: Value, stop: &AtomicBool) -> Result<Value> {
    let passed = params
        .as_object_mut()
        .and_then(|params| params.remove("passed"))
        .context("Another worker says who asks")?;
    let Passed { plugin, sealed } = serde_json::from_value(passed)?;
    let who = plugin.map_or(Who::Owner, |plugin| Who::Plugin {
        name: plugin.name,
        approves: true,
        apps: plugin.apps,
    });
    ensure!(params.get("value").is_none(), "A value crosses sealed");
    if let Some(sealed) = sealed {
        let request = params["request"].as_str().unwrap_or_default();
        let secret = vendetta_people::identity::seal_secret()?;
        let value = vendetta_secrets::sealed::open_answer(&secret, request, &sealed)?;
        params["value"] = serde_json::to_value(value)?;
    }
    let secrets = vendetta_people::secrets::worker();
    vendetta_secrets::methods::serve_as(secrets, method, params, &who, stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKER: &str = "00112233aabbccdd";

    fn request(id: &str, conversation: &str) -> Value {
        json!({"id": id, "access": "read", "at_ms": 1, "expires_ms": 2, "scopes": ["once"],
            "requester": {"kind": "agent", "conversation_key": conversation}})
    }

    fn key(worker: &str) -> String {
        let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
        vendetta_protocol::worker_key(worker, &own).unwrap()
    }

    fn read(request: Value) -> Vec<SecretRequest> {
        theirs(WORKER, "b", json!({"requests": [request]})).collect()
    }

    #[test]
    fn another_workers_text_is_plain_wherever_it_shows() {
        let id = format!("{WORKER}/r-0011223344556677");
        let mut asked = request(&id, &key(WORKER));
        let odd = "a\u{1b}[2Jb\r\nc\u{202e}d\u{7}\u{9b}e\u{200b}";
        for field in ["title", "provider", "project", "sandbox", "person"] {
            asked["requester"][field] = json!(odd);
        }
        asked["requester"]["worker"] = json!("another");
        asked["items"] = json!([{"reference": "pass://Agents/GitHub", "provider": odd,
            "vault": odd, "title": odd, "kind": odd, "field": odd}]);
        asked["save"] = json!({"provider": odd, "scheme": odd, "title": odd, "fields": [odd],
            "vault": {"id": odd, "name": odd}, "vaults": [{"id": odd, "name": odd}]});
        asked["ask"] = json!({"label": odd, "origin": odd});
        asked["confirm"] = json!({"title": odd, "hash": odd,
            "changes": [{"title": odd, "detail": odd}]});
        asked["reason"] = json!(odd);
        asked["command"] = json!(odd);
        let read = read(asked);
        let [read] = &read[..] else {
            panic!("{read:?}");
        };
        assert_eq!(read.reason.as_deref(), Some("a [2Jb  cd  e"));
        let Actor::Agent(agent) = &read.requester else {
            panic!("{read:?}");
        };
        assert_eq!(agent.worker.as_deref(), Some("b"));
        let whole = serde_json::to_value(read).unwrap();
        let mut again = whole.clone();
        clean(&mut again);
        assert_eq!(whole, again);
    }

    #[test]
    fn a_request_is_its_own_workers_by_an_id_a_worker_gives() {
        let own = |id: &str| read(request(id, &key(WORKER))).len();
        assert_eq!(own(&format!("{WORKER}/r-0011223344556677")), 1);
        for id in [
            "r-0011223344556677".to_owned(),
            format!("{WORKER}/0011223344556677"),
            format!("{WORKER}/r-00112233445566"),
            format!("{WORKER}/r-00112233445566GG"),
            format!("{WORKER}/r-0011223344556677 --allow"),
            "ffffffffffffffff/r-0011223344556677".to_owned(),
        ] {
            assert_eq!(own(&id), 0, "{id}");
        }
        let id = format!("{WORKER}/r-0011223344556677");
        assert!(read(request(&id, &key("ffffffffffffffff"))).is_empty());
        let mut plugin = request(&id, &key(WORKER));
        plugin["requester"] = json!({"kind": "plugin", "name": "app"});
        assert!(read(plugin).is_empty());
    }
}
