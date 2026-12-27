//! Secrets in the chooser (docs/dev/plans/secrets.md): an agent's open
//! request shows on its overview card, whose number keys answer it with
//! `secret_decide` from the owner's terminal. The request's reason and
//! command are the agent's words, shown as text; no stored value reaches the
//! chooser. An ask's answer is typed here, masked, and goes to `secret_decide`
//! alone.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use vendetta_protocol::secrets::{
    Access, Actor, AgentRef, ConfirmSubject, DEFAULT_PROJECT_MINUTES, DecideAnswer, DecideArgs,
    RequestsAnswer, Scope, SecretRequest, SecretValue, UNTIL_DECIDED_MS, VaultName,
};

/// The open requests `secret_requests` lists, oldest first, and the workers
/// whose requests it does not.
pub(crate) fn parse(reply: Value) -> Result<RequestsAnswer, String> {
    serde_json::from_value(reply)
        .map_err(|error| format!("The secret requests did not read: {error}"))
}

/// `answer` with the requests of `shown` whose worker did not answer: open
/// still, as far as is known, until their time is up.
pub(crate) fn kept(
    mut answer: RequestsAnswer,
    shown: Vec<SecretRequest>,
    now_ms: u64,
) -> RequestsAnswer {
    let waits = |request: &SecretRequest| {
        request.expires_ms > now_ms && answer.silent(&request.id).is_some()
    };
    let shown: Vec<_> = shown.into_iter().filter(waits).collect();
    answer.requests.extend(shown);
    answer.requests.sort_by_key(|request| request.at_ms);
    answer
}

/// What the list says of the requests it cannot show.
pub(crate) fn missing(answer: &RequestsAnswer) -> Vec<String> {
    let silent = answer.unanswered.iter().map(|silent| {
        format!(
            "{} did not answer; what its agents ask for may be missing. {}",
            silent.name, silent.why
        )
    });
    silent.chain(answer.withheld.clone()).collect()
}

/// One of a card's answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Allow(Scope),
    Deny,
    /// An ask's: type the value, masked, then send it.
    Answer,
    /// A confirmation of what agents may do: read whole, then confirmed.
    Read,
    /// A save's other vaults, to pick one before allowing.
    Vault,
}

/// A request's answers in the card's order, the keys as on an approval:
/// 1 its default scope, 2 Deny, then its other scopes with Always last (it
/// asks first), then, for a save with a choice, the vault. What agents may
/// do is read whole before it is confirmed: a card's lines are cut.
pub(crate) fn choices(request: &SecretRequest) -> Vec<Choice> {
    if confirms_agents(request) {
        return vec![Choice::Read, Choice::Deny];
    }
    if request.access == Access::Ask {
        return vec![Choice::Answer, Choice::Deny];
    }
    let mut scopes = request.scopes.iter().copied();
    let mut choices: Vec<Choice> = scopes.next().map(Choice::Allow).into_iter().collect();
    choices.push(Choice::Deny);
    let rest: Vec<Scope> = scopes.collect();
    choices.extend(
        rest.iter()
            .filter(|scope| **scope != Scope::Always)
            .map(|scope| Choice::Allow(*scope)),
    );
    if rest.contains(&Scope::Always) {
        choices.push(Choice::Allow(Scope::Always));
    }
    if request
        .save
        .as_ref()
        .is_some_and(|save| save.vaults.len() > 1)
    {
        choices.push(Choice::Vault);
    }
    choices
}

/// What asking before Always says: an allow entry outlives the request.
pub(crate) fn always_question(request: &SecretRequest) -> (String, String) {
    let project = match &request.requester {
        Actor::Agent(agent) => agent.project.clone().unwrap_or_default(),
        _ => String::new(),
    };
    let project = if project.is_empty() {
        "its project".to_owned()
    } else {
        project
    };
    (
        format!("Always allow {}?", what(request, None)),
        format!(
            "Every agent of {project} reads it without asking until you remove it on the Secrets page."
        ),
    )
}

fn hours(minutes: u32) -> String {
    match minutes {
        minutes if minutes % 60 == 0 => format!("{} h", minutes / 60),
        minutes => format!("{minutes} min"),
    }
}

/// Whether `request` asks the owner to run a command an agent asked for.
fn is_command(request: &SecretRequest) -> bool {
    request
        .confirm
        .as_ref()
        .is_some_and(|confirm| confirm.subject == ConfirmSubject::Command)
}

fn confirms_agents(request: &SecretRequest) -> bool {
    request
        .confirm
        .as_ref()
        .is_some_and(|confirm| confirm.subject == ConfirmSubject::OwnerAgents)
}

/// All a confirmation applies, to read before the yes: its question, and each
/// change, a title over its detail.
pub(crate) fn reading(request: &SecretRequest) -> crate::approvals::Reading {
    let confirm = request.confirm.as_ref();
    let title = confirm.map_or("", |confirm| confirm.title.as_str());
    let place = match &request.requester {
        Actor::Agent(agent) => agent.worker.clone(),
        Actor::Worker { .. } => Some(computers(request)),
        _ => None,
    };
    let place = place.map_or(String::new(), |worker| format!(" on {worker}"));
    let changes = confirm.iter().flat_map(|confirm| &confirm.changes);
    crate::approvals::Reading::lines(
        format!("Confirm {title}{place}?"),
        changes
            .map(|change| (change.title.clone(), change.detail.clone()))
            .collect(),
    )
}

/// A choice's words on `request`'s card.
pub(crate) fn label_on(request: &SecretRequest, choice: Choice) -> String {
    match (request.access, choice) {
        (Access::Confirm, Choice::Allow(_)) if is_command(request) => "Allow".into(),
        (Access::Confirm, Choice::Allow(_)) => "Confirm".into(),
        _ => label(choice),
    }
}

pub(crate) fn label(choice: Choice) -> String {
    match choice {
        Choice::Answer => "Type it…".into(),
        Choice::Allow(Scope::Session) => "This session".into(),
        Choice::Allow(Scope::Once) => "Once".into(),
        Choice::Allow(Scope::Project) => format!("Project, {}", hours(DEFAULT_PROJECT_MINUTES)),
        Choice::Allow(Scope::Always) => "Always…".into(),
        Choice::Deny => "Deny".into(),
        Choice::Read => "Read and confirm…".into(),
        Choice::Vault => "Other vault…".into(),
    }
}

/// Whose card `request` goes on: its agent's conversation, or a card of its
/// own for what waits in the workers' own settings.
pub(crate) fn card_key(request: &SecretRequest) -> Option<String> {
    match &request.requester {
        Actor::Agent(agent) => Some(agent.conversation_key.clone()),
        Actor::Worker { .. } => Some(format!("worker:{}", request.id)),
        _ => None,
    }
}

/// The workers whose own settings wait on `request`'s card, as one name.
pub(crate) fn computers(request: &SecretRequest) -> String {
    let names: Vec<String> = match &request.requester {
        Actor::Worker { name, also } => {
            let others = also.iter().map(|other| Some(other.name.clone()));
            let all = std::iter::once(name.clone()).chain(others);
            all.flatten().filter(|name| !name.is_empty()).collect()
        }
        _ => Vec::new(),
    };
    vendetta_kit::secret_card::computers(&names)
}

/// The other workers' requests `request`'s card stands for.
fn also(request: &SecretRequest) -> Vec<String> {
    match &request.requester {
        Actor::Worker { also, .. } => also.iter().map(|other| other.request.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The vault a save goes to: the owner's pick, else the agent's.
fn save_vault<'a>(request: &'a SecretRequest, picked: Option<&String>) -> Option<&'a VaultName> {
    let save = request.save.as_ref()?;
    picked
        .and_then(|id| save.vaults.iter().find(|vault| vault.id == *id))
        .or(Some(&save.vault))
}

/// What a request asks for, in a few words: the items' titles, or the save.
fn what(request: &SecretRequest, picked: Option<&String>) -> String {
    if let Some(ask) = &request.ask {
        return format!("“{}”", ask.label);
    }
    if let Some(confirm) = &request.confirm {
        return confirm.title.clone();
    }
    match (&request.access, &request.save) {
        (Access::Save, Some(save)) => format!(
            "saving {} to {}",
            save.title,
            save_vault(request, picked).map_or("", |vault| vault.name.as_str())
        ),
        _ => {
            let titles: Vec<&str> = request
                .items
                .iter()
                .map(|item| item.title.as_str())
                .collect();
            titles.join(", ")
        }
    }
}

/// What an agent's card shows of its oldest open request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub request: String,
    /// "Asks for GitHub PAT".
    pub headline: String,
    /// "password · Agents · Proton Pass".
    pub place: String,
    pub expires_ms: u64,
    /// The agent's words.
    pub reason: Option<String>,
    pub command: Option<String>,
    /// A confirmation's changes, one line each.
    pub details: Vec<String>,
    pub answers: Vec<String>,
    /// The agent's other open requests, answered after this one.
    pub more: usize,
}

/// Each asking conversation's card, by its key: its oldest request not yet
/// answered here.
pub(crate) fn asks(
    requests: &[SecretRequest],
    picked: &HashMap<String, String>,
    answered: &HashSet<String>,
) -> HashMap<String, Ask> {
    let mut asks: HashMap<String, Ask> = HashMap::new();
    for request in requests {
        if answered.contains(&request.id) {
            continue;
        }
        let Some(key) = card_key(request) else {
            continue;
        };
        if let Some(ask) = asks.get_mut(&key) {
            ask.more += 1;
            continue;
        }
        asks.insert(key, ask(request, picked.get(&request.id)));
    }
    asks
}

fn unique<'a>(values: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = Vec::new();
    for value in values {
        if !seen.contains(&value) {
            seen.push(value);
        }
    }
    seen
}

fn ask(request: &SecretRequest, picked: Option<&String>) -> Ask {
    // Short lines, since a lane's card is narrow: what, then its fields and
    // where.
    let (headline, place) = match &request.save {
        _ if request.access == Access::Ask => (
            format!(
                "Asks you for “{}”",
                request.ask.as_ref().map_or("", |ask| ask.label.as_str())
            ),
            match request.ask.as_ref().and_then(|ask| ask.origin.as_deref()) {
                Some(origin) => format!("you type it · into {origin}"),
                None => "you type it · its command alone gets it".to_owned(),
            },
        ),
        _ if request.access == Access::Confirm => {
            let confirm = request.confirm.as_ref();
            (
                format!(
                    "{} you to confirm {}",
                    if also(request).is_empty() {
                        "Asks"
                    } else {
                        "Ask"
                    },
                    confirm.map_or("config's secrets", |confirm| confirm.title.as_str())
                ),
                match confirm.map(|confirm| confirm.subject) {
                    Some(ConfirmSubject::OwnerAgents) => {
                        "what agents do in your place, and what they launch with"
                    }
                    Some(ConfirmSubject::Command) => "owner-only command · runs once, as you",
                    _ => "config.toml · what it lets agents and plugins read",
                }
                .to_owned(),
            )
        }
        Some(save) if request.access == Access::Save => (
            format!("Asks to save {}", save.title),
            format!(
                "{} · to {} · {}",
                save.fields.join(", "),
                save_vault(request, picked).map_or("", |vault| vault.name.as_str()),
                save.provider
            ),
        ),
        _ => (
            format!(
                "Asks for {}",
                request
                    .items
                    .iter()
                    .map(|item| item.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            unique(request.items.iter().map(|item| item.field.as_str()))
                .into_iter()
                .chain(unique(request.items.iter().map(|item| item.vault.as_str())))
                .chain(unique(
                    request.items.iter().map(|item| item.provider.as_str()),
                ))
                .collect::<Vec<_>>()
                .join(" · "),
        ),
    };
    // Another worker's agent: what is allowed or typed goes there.
    let place = match &request.requester {
        Actor::Agent(AgentRef {
            worker: Some(worker),
            ..
        }) => format!("{place} · on {worker}"),
        _ => place,
    };
    Ask {
        request: request.id.clone(),
        headline,
        place,
        expires_ms: request.expires_ms,
        reason: request.reason.clone().filter(|reason| !reason.is_empty()),
        command: request
            .command
            .clone()
            .filter(|command| !command.is_empty()),
        details: request
            .confirm
            .iter()
            .flat_map(|confirm| &confirm.changes)
            .map(|change| format!("{}: {}", change.title, change.detail))
            .collect(),
        answers: choices(request)
            .into_iter()
            .map(|choice| label_on(request, choice))
            .collect(),
        more: 0,
    }
}

/// How long a request has left, in words.
pub(crate) fn left(expires_ms: u64, now_ms: i64) -> String {
    if expires_ms >= UNTIL_DECIDED_MS {
        return "waits until you decide".into();
    }
    let seconds = (i64::try_from(expires_ms).unwrap_or(i64::MAX) - now_ms).max(0) / 1000;
    match seconds {
        0 => "expiring".into(),
        1..60 => "under a minute left".into(),
        _ => format!("{} min left", (seconds + 59) / 60),
    }
}

/// Answers `request` with `choice` through `secret_decide`, a save to the
/// vault picked here; the words to show when it worked.
pub(crate) fn decide(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    request: &SecretRequest,
    choice: Choice,
    picked: Option<&String>,
) -> Result<String, String> {
    decide_with(call, request, choice, picked, None)
}

/// As [`decide`], an ask's with what the owner typed.
pub(crate) fn decide_with(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    request: &SecretRequest,
    choice: Choice,
    picked: Option<&String>,
    value: Option<SecretValue>,
) -> Result<String, String> {
    let what = what(request, picked);
    let (allow, scope) = match choice {
        Choice::Allow(scope) => (true, Some(scope)),
        Choice::Answer if value.is_some() => (true, None),
        Choice::Answer => return Err("Type the value first.".into()),
        Choice::Deny => (false, None),
        Choice::Read => return Err("Read it first.".into()),
        Choice::Vault => return Err("Pick the vault first.".into()),
    };
    let vault = match (allow, save_vault(request, picked)) {
        (true, Some(vault)) if request.access == Access::Save => Some(vault.id.clone()),
        _ => None,
    };
    let args = DecideArgs {
        request: request.id.clone(),
        allow,
        scope,
        minutes: (scope == Some(Scope::Project)).then_some(DEFAULT_PROJECT_MINUTES),
        vault,
        value,
        also: also(request),
    };
    let params = serde_json::to_value(&args).unwrap_or_else(|_| json!({}));
    drop(args);
    let answer = call("secret_decide", params).map_err(|error| refused(request, &error))?;
    let missed = missed(request, &answer);
    if !missed.is_empty() {
        let done = if allow { "Confirmed" } else { "Denied" };
        return Ok(format!("{done} {what}, but not on {missed}"));
    }
    match (request.access, allow) {
        (Access::Ask, true) => return Ok(format!("Sent {what}.")),
        (Access::Confirm, true) if is_command(request) => return Ok(format!("Allowed {what}.")),
        (Access::Confirm, true) => return Ok(format!("Confirmed {what}.")),
        _ => {}
    }
    let project = match &request.requester {
        Actor::Agent(agent) => agent.project.clone().unwrap_or_default(),
        _ => String::new(),
    };
    Ok(match scope {
        None => format!("Denied {what}."),
        Some(Scope::Session) => format!("Allowed {what} for this session."),
        Some(Scope::Once) => format!("Allowed {what} once."),
        Some(Scope::Project) => format!(
            "Allowed {what} for {} for {}.",
            if project.is_empty() {
                "its project"
            } else {
                &project
            },
            hours(DEFAULT_PROJECT_MINUTES)
        ),
        Some(Scope::Always) => format!(
            "Allowed {what} in {} without asking; remove it on the Secrets page.",
            if project.is_empty() {
                "its project"
            } else {
                &project
            }
        ),
    })
}

/// The workers of a card for several that did not take the answer, each with
/// why; each keeps a card of its own.
fn missed(request: &SecretRequest, answer: &Value) -> String {
    let Actor::Worker { also, .. } = &request.requester else {
        return String::new();
    };
    let answer: DecideAnswer = serde_json::from_value(answer.clone()).unwrap_or_default();
    let missed = answer.missed.iter().map(|missed| {
        let other = also.iter().find(|other| other.request == missed.request);
        let name = other.map_or_else(|| computers(request), |other| other.name.clone());
        format!("{name}: {}", missed.why)
    });
    missed.collect::<Vec<_>>().join("; ")
}

/// A decision that failed, in the owner's words.
fn refused(request: &SecretRequest, error: &str) -> String {
    use vendetta_protocol::{rpc::coordinator::WORKER_UNCERTAIN, secrets::ErrorCode};
    let worker = match &request.requester {
        Actor::Agent(agent) => agent.worker.clone(),
        Actor::Worker { .. } => Some(computers(request)),
        _ => None,
    };
    let worker = worker.as_deref().unwrap_or("the worker");
    let (code, why) = error.split_once(": ").unwrap_or_default();
    match ErrorCode::of(error) {
        Some(ErrorCode::Expired) => "That request expired before your answer.".into(),
        Some(ErrorCode::NotFound) => "That request is no longer open.".into(),
        Some(ErrorCode::Unsealed) => format!("Nothing was sent: {why}."),
        // The other worker's, or this one's, whose connection ended.
        _ if code == WORKER_UNCERTAIN || error.starts_with("Control request ") => {
            format!(
                "Whether {worker} took your answer is unknown. Its card stays while the request is open."
            )
        }
        _ if code == "worker_unreachable" => {
            format!("Nothing was decided: {worker} cannot be reached now.")
        }
        _ => format!("The answer was not taken: {error}"),
    }
}

#[cfg(test)]
pub(crate) mod tests;
