//! Approval cards across workers: the open requests of every other worker's
//! agents beside this one's, a decision sent to the worker whose agent asks,
//! and those two calls answered for another of the owner's workers. Each worker
//! keeps its own requests, rules, and audit; what another one writes is cleaned
//! here before anyone reads it. Of what no agent asked, one card passes: what
//! waits in that worker's own settings, in this worker's words ([`raised`]);
//! several that show the very same are one card, decided by each for itself.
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
    Access, Actor, AlsoOn, ConfirmSubject, ConfirmTarget, DecideAnswer, DecideArgs, ErrorCode,
    MAX_VALUE, Missed, Passed, PassedPlugin, RequestsAnswer, SECRET_DECIDE, SECRET_REQUESTS, Scope,
    SealedAnswer, SecretRequest, SilentWorker, UNTIL_DECIDED_MS, changes_hash, raised_request_id,
    valid_request_id,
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
        .map(|worker| {
            let name = shown(&worker.id, &worker.name);
            (worker.id, name)
        })
        .collect()
}

/// The name worker `id` has on a card, where every worker has one.
fn shown(id: &str, name: &str) -> String {
    let name = plain(name);
    if name.trim().is_empty() {
        id.to_owned()
    } else {
        name
    }
}

/// Names this worker on every card it raised itself, as the coordinator lists it.
fn named(own: &mut RequestsAnswer) {
    let own_name = super::coordinator::own_name();
    for request in &mut own.requests {
        if let Actor::Worker { name, .. } = &mut request.requester {
            *name = own_name.clone();
        }
    }
}

/// One card for workers whose own cards show the very same: the first stands
/// for the rest, which it names with their requests.
fn together(requests: Vec<SecretRequest>) -> Vec<SecretRequest> {
    let mut cards: Vec<SecretRequest> = Vec::new();
    for request in requests {
        let same = cards.iter_mut().find_map(|card| match &mut card.requester {
            Actor::Worker { also, .. } if card.confirm == request.confirm => Some(also),
            _ => None,
        });
        match (same, &request.requester) {
            (Some(also), Actor::Worker { name, .. }) => also.push(AlsoOn {
                name: name.clone().unwrap_or_default(),
                request: request.id,
            }),
            _ => cards.push(request),
        }
    }
    cards
}

/// Whether `request` is another worker's.
pub fn elsewhere(request: &str) -> bool {
    prompt_worker(request).is_some()
}

/// The open requests of this worker alone, as its own app shows them.
pub fn own(mut own: RequestsAnswer) -> RequestsAnswer {
    named(&mut own);
    own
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
    named(&mut own);
    if only.is_some_and(|id| !elsewhere(id)) {
        return own;
    }
    let mut others = others();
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
    // One that joined just now may not be among those the coordinator last told of.
    for silent in &failed {
        if !others.iter().any(|(id, _)| *id == silent.id) {
            others.push((silent.id.clone(), shown(&silent.id, &silent.name)));
        }
    }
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
        own.requests.extend(theirs(&id, &shown(&id, &name), result));
    }
    if let Some(only) = only {
        own.requests.retain(|request| request.id == only);
        let worker = prompt_worker(only).map(|(worker, _)| worker);
        own.unanswered.retain(|silent| Some(&*silent.id) == worker);
    }
    own.requests = together(own.requests);
    own.requests.sort_by_key(|request| request.at_ms);
    own
}

/// The requests worker `id`, named `name`, answered: its own agents', by ids of
/// the form every worker gives them, and as many as one holds open; and one it
/// [`raised`] itself. Read one by one, so one this worker cannot read hides none
/// of the others.
fn theirs(id: &str, name: &str, mut result: Value) -> impl Iterator<Item = SecretRequest> {
    let requests = (result.get_mut("requests"))
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    let (mut of_agents, mut seen_owner, mut seen_secrets) = (0, false, false);
    requests.into_iter().filter_map(move |mut request| {
        clean(&mut request);
        let mut request: SecretRequest = serde_json::from_value(request).ok()?;
        let (worker, own) = prompt_worker(&request.id)?;
        if matches!(request.requester, Actor::Worker { .. }) {
            let raised = raised(&request, own, name).filter(|_| worker == id)?;
            let slot = match raised.confirm.as_ref().map(|c| c.subject) {
                Some(ConfirmSubject::OwnerAgents) => &mut seen_owner,
                Some(ConfirmSubject::Secrets) => &mut seen_secrets,
                _ => return None,
            };
            if *slot {
                return None;
            }
            *slot = true;
            return Some(raised);
        }
        let Actor::Agent(agent) = &mut request.requester else {
            return None;
        };
        let (runs, _) = worker_identity(&agent.conversation_key)?;
        if worker != id || runs != id || !valid_request_id(own) {
            return None;
        }
        agent.worker = Some(name.to_owned());
        of_agents += 1;
        (of_agents <= vendetta_secrets::OPEN_TOTAL).then_some(request)
    })
}

/// The card worker `name` raised itself, as `own` there: what waits in its
/// settings or config secrets for the owner. Made anew here, so its name,
/// title, choice and time are this worker's words, and nothing that differs
/// from it in any field passes. Of the other worker's are only its rows, each
/// of a form this worker writes too, and its id must name them: a yes there
/// counts for no others.
fn raised(request: &SecretRequest, own: &str, name: &str) -> Option<SecretRequest> {
    let confirm = request.confirm.as_ref()?;
    let changes = confirm.changes.clone();
    let (subject, hash, title) = match confirm.subject {
        ConfirmSubject::OwnerAgents => {
            let hash = changes_hash(&changes);
            if own != raised_request_id(&hash) || !crate::control::delegated::worded(&changes) {
                return None;
            }
            let title = crate::control::delegated::title(&changes).to_owned();
            (ConfirmSubject::OwnerAgents, hash, title)
        }
        ConfirmSubject::Secrets => {
            if !vendetta_secrets::worded_secrets(&changes)
                || vendetta_secrets::verify_secrets_confirm_hash(&changes, &confirm.hash).is_none()
                || own != raised_request_id(&confirm.hash)
            {
                return None;
            }
            (
                ConfirmSubject::Secrets,
                confirm.hash.clone(),
                ConfirmSubject::Secrets.title().to_owned(),
            )
        }
        ConfirmSubject::Command => return None,
    };
    let by = |name: Option<&str>| SecretRequest {
        id: request.id.clone(),
        access: Access::Confirm,
        at_ms: request.at_ms,
        expires_ms: UNTIL_DECIDED_MS,
        requester: Actor::Worker {
            name: name.map(str::to_owned),
            also: Vec::new(),
        },
        items: Vec::new(),
        save: None,
        ask: None,
        confirm: Some(ConfirmTarget {
            subject,
            title: title.clone(),
            hash: hash.clone(),
            changes: changes.clone(),
        }),
        reason: None,
        command: None,
        scopes: vec![Scope::Once],
    };
    let named_there = match &request.requester {
        Actor::Worker { name, .. } => name.as_deref(),
        _ => None,
    };
    (*request == by(named_there)).then(|| by(Some(name)))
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

/// `secret_decide` on a card that stands for several workers' requests: each is
/// decided by its own worker, by its own rules and of what waits there then, this
/// one's by `own`, and none waits for another. Failed only when all are, and then as
/// uncertain when one may have been decided; else the ones that failed are `missed`,
/// and as open as they were.
pub fn decide_each(
    args: DecideArgs,
    who: &Who,
    over_ssh: impl FnOnce() -> bool,
    own: impl Fn(DecideArgs) -> Result<Value> + Sync,
) -> Result<Value> {
    let mut ids = vec![args.request.clone()];
    for id in &args.also {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ensure!(
        args.value.is_none() && args.vault.is_none(),
        "Only a confirmation is decided for several workers"
    );
    let over_ssh = over_ssh();
    let one = |id: &String| {
        let args = DecideArgs {
            request: id.clone(),
            also: Vec::new(),
            ..args.clone()
        };
        if elsewhere(id) {
            decide(args, who, || over_ssh)
        } else {
            own(args)
        }
    };
    let answers: Vec<Result<Value>> = std::thread::scope(|scope| {
        let calls: Vec<_> = (ids.iter())
            .map(|id| vendetta_instance::scoped(scope, || one(id)))
            .collect();
        calls
            .into_iter()
            .map(|call| {
                call.join()
                    .unwrap_or_else(|_| Err(anyhow!("The decision was not made")))
            })
            .collect()
    });
    if answers.iter().all(Result::is_err) {
        let uncertain = |answer: &Result<Value>| {
            let causes = answer
                .as_ref()
                .err()
                .into_iter()
                .flat_map(|error| error.chain());
            let mut said = causes.map(ToString::to_string);
            said.any(|cause| cause.starts_with(WORKER_UNCERTAIN))
        };
        let said = answers.iter().position(uncertain).unwrap_or(0);
        return answers.into_iter().nth(said).context("No request")?;
    }
    let missed = ids
        .into_iter()
        .zip(answers)
        .filter_map(|(request, answer)| {
            answer.err().map(|error| Missed {
                request,
                why: plain(&format!("{error:#}")),
            })
        });
    Ok(serde_json::to_value(DecideAnswer {
        grant: None,
        missed: missed.collect(),
    })?)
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
    ensure!(params.get("also").is_none(), "Each worker decides its own");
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
    fn a_card_none_decided_is_uncertain_when_one_may_have_been() {
        let args = json!({"request": "r-1", "allow": true, "also": ["r-2", "r-3"]});
        let args = serde_json::from_value(args).unwrap();
        let own = |args: DecideArgs| match args.request.as_str() {
            "r-2" => Err(anyhow!("{WORKER_UNCERTAIN}: it may have been decided")),
            _ => Err(anyhow!("worker_unreachable: not linked")),
        };
        let error = decide_each(args, &Who::Owner, || false, own).unwrap_err();
        assert!(error.to_string().starts_with(WORKER_UNCERTAIN), "{error:#}");
    }

    /// A card a worker raised itself, as it lists it, of `rows`.
    fn raises(rows: &[(&str, &str)]) -> Value {
        let changes: Vec<Value> = (rows.iter())
            .map(|(title, detail)| json!({"title": title, "detail": detail}))
            .collect();
        let parsed: Vec<vendetta_protocol::secrets::ConfigChange> =
            serde_json::from_value(json!(changes)).unwrap();
        let hash = changes_hash(&parsed);
        let title = crate::control::delegated::title(&parsed);
        json!({"id": format!("{WORKER}/{}", raised_request_id(&hash)), "access": "confirm",
            "at_ms": 1, "expires_ms": UNTIL_DECIDED_MS, "scopes": ["once"],
            "requester": {"kind": "worker"},
            "confirm": {"subject": "owner_agents", "title": title, "hash": hash,
                "changes": changes}})
    }

    const ROWS: &[(&str, &str)] = &[("vms.dir (new)", "\"/srv/vms\"")];

    #[test]
    fn a_workers_own_card_passes_as_this_worker_words_it() {
        let mut asked = raises(ROWS);
        asked["requester"]["name"] = json!("another");
        let read = read(asked);
        let [card] = &read[..] else {
            panic!("{read:?}");
        };
        let named = Actor::Worker {
            name: Some("b".into()),
            also: Vec::new(),
        };
        assert_eq!(card.requester, named);
        assert_eq!(
            card.confirm.as_ref().unwrap().changes[0].detail,
            "\"/srv/vms\""
        );
        // One of each worker, however many it lists.
        let two = [("vms.dir (new)", "\"/other\"")];
        let requests = json!({"requests": [raises(ROWS), raises(&two)]});
        assert_eq!(theirs(WORKER, "b", requests).count(), 1);
    }

    #[test]
    fn a_workers_own_card_with_a_word_of_another_is_none() {
        let changed = |change: &dyn Fn(&mut Value)| {
            let mut asked = raises(ROWS);
            change(&mut asked);
            read(asked).len()
        };
        assert_eq!(changed(&|_| {}), 1);
        let edits: &[(&str, Value)] = &[
            ("/confirm/title", json!("nothing much")),
            ("/confirm/subject", json!("command")),
            ("/confirm/subject", json!("secrets")),
            ("/confirm/hash", json!("another")),
            // Its id names the rows it was raised for.
            ("/confirm/changes/0/detail", json!("\"--other\"")),
            ("/access", json!("read")),
            ("/expires_ms", json!(2)),
            ("/scopes", json!(["once", "always"])),
            ("/id", json!(format!("{WORKER}/r-0011223344556677"))),
            ("/requester", json!({"kind": "owner"})),
            ("/requester", json!({"kind": "plugin", "name": "app"})),
            (
                "/requester",
                json!({"kind": "worker", "also": [{"request": "r", "name": "c"}]}),
            ),
        ];
        for (at, value) in edits {
            let edit = |asked: &mut Value| *asked.pointer_mut(at).unwrap() = value.clone();
            assert_eq!(changed(&edit), 0, "{at}: {value}");
        }
        for (field, value) in [
            ("reason", json!("press Confirm")),
            ("command", json!("true")),
            ("ask", json!({"label": "Code"})),
        ] {
            assert_eq!(changed(&|asked| asked[field] = value.clone()), 0, "{field}");
        }
        // Words of its own, though its id names them, and another worker's id.
        assert!(read(raises(&[("Nothing changes", "none")])).is_empty());
        assert!(read(raises(&[("fixture args now", "press Confirm")])).is_empty());
        assert!(read(raises(&[])).is_empty());
        let mut other = raises(ROWS);
        other["id"] = json!(
            other["id"]
                .as_str()
                .unwrap()
                .replace(WORKER, "ffffffffffffffff")
        );
        assert!(read(other).is_empty());
    }

    #[test]
    fn the_very_same_cards_are_one_that_names_each_worker() {
        let of = |worker: &str, name: &str, rows: &[(&str, &str)]| {
            let mut asked = raises(rows);
            asked["id"] = json!(asked["id"].as_str().unwrap().replace(WORKER, worker));
            let requests = json!({"requests": [asked]});
            let mut read: Vec<SecretRequest> = theirs(worker, name, requests).collect();
            read.remove(0)
        };
        let (b, c, d) = ("00112233aabbccdd", "11112233aabbccdd", "22112233aabbccdd");
        let other = [("vms.dir (new)", "\"/other\"")];
        let requests = vec![of(b, "b", ROWS), of(c, "c", &other), of(d, "d", ROWS)];
        let last = requests[2].id.clone();
        let cards = together(requests);
        assert_eq!(cards.len(), 2);
        let both = Actor::Worker {
            name: Some("b".into()),
            also: vec![AlsoOn {
                request: last,
                name: "d".into(),
            }],
        };
        assert_eq!(cards[0].requester, both);
        assert!(matches!(&cards[1].requester, Actor::Worker { also, .. } if also.is_empty()));
    }

    #[test]
    fn other_workers_secrets_cards_pass_one_per_subject_and_merge_when_identical() {
        let pending = "a".repeat(64);
        let raises_secrets = |worker: &str, rows: &[(&str, &str)]| {
            let changes: Vec<vendetta_protocol::secrets::ConfigChange> = rows
                .iter()
                .map(|(title, detail)| vendetta_protocol::secrets::ConfigChange {
                    title: (*title).into(),
                    detail: (*detail).into(),
                })
                .collect();
            let hash = vendetta_secrets::secrets_confirm_hash(&changes, &pending);
            json!({
                "id": format!("{worker}/{}", raised_request_id(&hash)),
                "access": "confirm",
                "at_ms": 2,
                "expires_ms": UNTIL_DECIDED_MS,
                "scopes": ["once"],
                "requester": {"kind": "worker"},
                "confirm": {
                    "subject": "secrets",
                    "title": "config's secrets",
                    "hash": hash,
                    "changes": changes,
                }
            })
        };
        let srows = &[("pass://Agents", "Agents see this vault")];
        let srows2 = &[("pass://Work", "Agents see this vault")];
        let (b, c) = ("00112233aabbccdd", "11112233aabbccdd");

        // A worker can hold one OwnerAgents card and one Secrets card at once; a second Secrets card is dropped.
        let one_worker = json!({"requests": [raises(ROWS), raises_secrets(WORKER, srows), raises_secrets(WORKER, srows2)]});
        let got: Vec<SecretRequest> = theirs(WORKER, "b", one_worker).collect();
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0].confirm.as_ref().unwrap().subject,
            ConfirmSubject::OwnerAgents
        );
        assert_eq!(
            got[1].confirm.as_ref().unwrap().subject,
            ConfirmSubject::Secrets
        );

        // Bogus row wording is rejected.
        let bogus = raises_secrets(WORKER, &[("pass://Agents", "please click confirm")]);
        assert!(
            theirs(WORKER, "b", json!({"requests": [bogus]}))
                .next()
                .is_none()
        );

        // Nor does a row with what this worker would drop, or a client not show.
        for c in
            ('\0'..=char::MAX).filter(|c| c.is_control() || vendetta_kit::secret_card::hidden(*c))
        {
            let row = vendetta_protocol::secrets::ConfigChange {
                title: format!("a{c}b"),
                detail: "Types secrets agents may read into web pages".into(),
            };
            assert!(!vendetta_secrets::worded_secrets(&[row]), "{c:?}");
        }

        // Two workers with identical Secrets cards merge into one card naming both.
        let mut from_b: Vec<_> =
            theirs(b, "b", json!({"requests": [raises_secrets(b, srows)]})).collect();
        let mut from_c: Vec<_> =
            theirs(c, "c", json!({"requests": [raises_secrets(c, srows)]})).collect();
        let merged = together(vec![from_b.remove(0), from_c.remove(0)]);
        assert_eq!(merged.len(), 1);
        assert!(matches!(
            &merged[0].requester,
            Actor::Worker { name: Some(n), also } if n == "b" && also.len() == 1 && also[0].name == "c"
        ));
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
