//! Asks and confirmations (docs/protocol.md, `secret_ask` and
//! `secret_confirm`): cards in an agent's chat for a value only the owner has
//! now, typed on the card and handed to one command, and for config's secrets
//! waiting for the owner's confirmation. Only the owner's terminal and the app
//! plugin see or decide them: Telegram and Discord would keep a typed value in
//! their chat history.

use super::*;
use crate::handing::SENT;
use crate::requests::Answer;
use vendetta_protocol::secrets::{
    AskTarget, ConfirmSubject, ConfirmTarget, MAX_LABEL, MAX_VALUE, SecretRequestAnswer,
    UNTIL_DECIDED_MS, changes_hash, raised_request_id,
};
use vendetta_protocol::secrets::{PendingConfig, ProviderClaim};

/// What an ask asks: `secret_ask`, or `secret_fill` with a label.
#[derive(Clone, Debug, Default)]
pub(crate) struct AskValue {
    pub label: String,
    pub reason: Option<String>,
    pub command: Vec<String>,
    pub wait_ms: Option<u64>,
    pub request: Option<String>,
    /// A fill's page, as shown.
    pub origin: Option<String>,
}

/// A command an agent asks the owner to run: what its card names, a hash
/// that changes with anything it shows, and its lines as `(title, detail)`.
#[derive(Clone, Debug)]
pub struct Command {
    pub title: String,
    pub hash: String,
    pub changes: Vec<(String, String)>,
}

/// Whether `who` sees and decides asks and confirmations: the owner's
/// terminal and the app plugin.
pub(crate) fn sees_typed(who: &Who) -> bool {
    matches!(
        who,
        Who::Owner
            | Who::Plugin {
                approves: true,
                apps: true,
                ..
            }
    )
}

fn typed(access: Access) -> bool {
    matches!(access, Access::Ask | Access::Confirm)
}

impl Secrets {
    fn until(wait_ms: Option<u64>) -> Instant {
        Instant::now() + Duration::from_millis(wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS))
    }

    /// Opens an ask or a confirmation for `agent`, audited and alerted, or answers
    /// the open one it can wait on.
    fn open_typed(
        &self,
        agent: &AgentRef,
        access: Access,
        ask: Option<AskTarget>,
        confirm: Option<ConfirmTarget>,
        reason: Option<&str>,
        command: &[String],
    ) -> Result<Open> {
        let now = now_ms();
        let reason = reason
            .map(|reason| cut(reason, MAX_REASON))
            .filter(|reason| !reason.is_empty());
        let whole = command_hash(command);
        let command = (!command.is_empty()).then(|| cut(&command.join(" "), MAX_COMMAND));
        let label = ask.as_ref().map(|ask| ask.label.clone());
        let confirming = confirm.as_ref().map(|confirm| confirm.title.clone());
        let request = SecretRequest {
            id: new_id("r-"),
            access,
            at_ms: now,
            expires_ms: now + REQUEST_LIFETIME_MS,
            requester: Actor::Agent(agent.clone()),
            items: Vec::new(),
            save: None,
            ask,
            confirm,
            reason: reason.clone(),
            command,
            scopes: vec![Scope::Once],
        };
        let mut entry = Self::entry(AuditAction::Request, request.requester.clone(), "pending");
        entry.access = Some(access);
        entry.label = label.clone();
        entry.reason = reason;
        let open = Open {
            command: whole,
            ..Open::of(request)
        };
        let (open, new) = self.add_request(open, entry)?;
        if !new {
            return Ok(open);
        }
        let what = match (&label, &confirming) {
            (Some(label), _) => format!("asks you for “{}”: answer in its chat", cut(label, 80)),
            (None, Some(title)) => format!("asks you to confirm {title}: answer in its chat"),
            (None, None) => "asks you to confirm: answer in its chat".to_owned(),
        };
        self.alert(agent.title.as_deref().unwrap_or("An agent"), &what);
        Ok(open)
    }

    /// `secret_ask`, and a fill with a label: the value the owner typed on
    /// the card, taken once, and the use audited.
    pub(crate) fn ask_value(
        &self,
        agent: &AgentRef,
        ask: &AskValue,
        stop: &AtomicBool,
    ) -> Result<SecretValue> {
        let mut asking = self.asking(agent, ask, stop)?;
        let value = asking.value()?;
        asking.used("ok");
        Ok(value)
    }

    /// [`Self::ask_value`] up to the owner's answer, which is still on the card.
    pub(crate) fn asking(
        &self,
        agent: &AgentRef,
        ask: &AskValue,
        stop: &AtomicBool,
    ) -> Result<Asking<'_>> {
        let until = Self::until(ask.wait_ms);
        let open = match &ask.request {
            Some(id) => {
                let open = self.own_request(id, |requester| requester_is(requester, agent))?;
                if open.request.access != Access::Ask {
                    return Err(error(ErrorCode::NotFound, "no such ask"));
                }
                open
            }
            None => {
                let label = cut(&ask.label, MAX_LABEL + 1);
                ensure!(
                    !label.is_empty() && label.chars().count() <= MAX_LABEL,
                    "label is 1 to {MAX_LABEL} characters"
                );
                self.open_typed(
                    agent,
                    Access::Ask,
                    Some(AskTarget {
                        label,
                        origin: ask.origin.clone(),
                    }),
                    None,
                    ask.reason.as_deref(),
                    &ask.command,
                )?
            }
        };
        let id = open.request.id.clone();
        let label = open.request.ask.as_ref().map(|ask| ask.label.clone());
        let asked = self.await_decision(open, until, stop);
        match asked.state {
            RequestState::Granted => {}
            RequestState::Pending => {
                return Err(error(ErrorCode::Pending, &format!("request {id}")));
            }
            RequestState::Denied => return Err(error(ErrorCode::Denied, "")),
            RequestState::Expired => return Err(error(ErrorCode::Expired, "")),
        }
        let program = ask.command.first().and_then(|program| {
            std::path::Path::new(program)
                .file_name()
                .map(|name| cut(&name.to_string_lossy(), 64))
        });
        Ok(Asking {
            secrets: self,
            agent: agent.clone(),
            id,
            label,
            program,
            origin: ask.origin.clone(),
            out: false,
            tried: false,
            sent: false,
        })
    }

    /// What waits for `subject`'s confirmation now: its hash and lines.
    pub(crate) fn confirm_waiting(
        &self,
        subject: ConfirmSubject,
    ) -> Result<Option<(String, Vec<ConfigChange>)>> {
        Ok(match subject {
            ConfirmSubject::Secrets => {
                // What waits isn't known while the config can't be read.
                self.confirmable()?;
                let view = self.policy_view()?;
                view.config_pending.map(|pending| {
                    let changes = card_changes(&view.config, &pending);
                    let hash = secrets_confirm_hash(&changes, &pending.hash);
                    (hash, changes)
                })
            }
            ConfirmSubject::OwnerAgents => {
                let changes = self.owner_agents()?.waiting()?;
                (!changes.is_empty()).then(|| (changes_hash(&changes), changes))
            }
            // A command's card is one agent's own and waits on nothing.
            ConfirmSubject::Command => None,
        })
    }

    /// `secret_confirm`: a card confirming config's secrets, or `[owner]
    /// agents_may`, as they wait now.
    pub(crate) fn confirm_request(
        &self,
        agent: &AgentRef,
        subject: ConfirmSubject,
        wait_ms: Option<u64>,
        request: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<SecretRequestAnswer> {
        ensure!(
            subject != ConfirmSubject::Command,
            "A command is asked for with secret_run"
        );
        let until = Self::until(wait_ms);
        let open = match request {
            Some(id) => {
                // The worker's own card is any agent's to wait on, none's to decide.
                let open = self.own_request(id, |requester| {
                    matches!(requester, Actor::Worker { .. }) || requester_is(requester, agent)
                })?;
                if open.request.access != Access::Confirm
                    || open
                        .request
                        .confirm
                        .as_ref()
                        .is_none_or(|confirm| confirm.subject != subject)
                {
                    return Err(error(ErrorCode::NotFound, "no such confirmation"));
                }
                open
            }
            None => {
                let Some((hash, changes)) = self.confirm_waiting(subject)? else {
                    return Ok(SecretRequestAnswer {
                        state: RequestState::Granted,
                        request: None,
                        granted: None,
                    });
                };
                let title = match subject {
                    ConfirmSubject::OwnerAgents => self.owner_agents()?.title(&changes).to_owned(),
                    _ => subject.title().to_owned(),
                };
                self.open_typed(
                    agent,
                    Access::Confirm,
                    None,
                    Some(ConfirmTarget {
                        subject,
                        title,
                        hash,
                        changes,
                    }),
                    None,
                    &[],
                )?
            }
        };
        let asked = self.await_decision(open, until, stop);
        Ok(SecretRequestAnswer {
            state: asked.state,
            request: asked.request,
            granted: asked.granted,
        })
    }

    /// `secret_run`: a card showing `command` for `agent`, answered as
    /// `secret_confirm` is. `request` picks up an earlier card, which must
    /// show this same command.
    pub fn command_request(
        &self,
        agent: &AgentRef,
        command: &Command,
        wait_ms: Option<u64>,
        request: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<SecretRequestAnswer> {
        let until = Self::until(wait_ms);
        let shows = |open: &Open| {
            open.request.confirm.as_ref().is_some_and(|confirm| {
                confirm.subject == ConfirmSubject::Command && confirm.hash == command.hash
            })
        };
        let open = match request {
            Some(id) => {
                let open = self.own_request(id, |requester| requester_is(requester, agent))?;
                if !shows(&open) {
                    return Err(error(
                        ErrorCode::NotFound,
                        "no such request for this command",
                    ));
                }
                open
            }
            None => self.open_typed(
                agent,
                Access::Confirm,
                None,
                Some(ConfirmTarget {
                    subject: ConfirmSubject::Command,
                    title: command.title.clone(),
                    hash: command.hash.clone(),
                    changes: command
                        .changes
                        .iter()
                        .map(|(title, detail)| ConfigChange {
                            title: title.clone(),
                            detail: detail.clone(),
                        })
                        .collect(),
                }),
                None,
                &[],
            )?,
        };
        let asked = self.await_decision(open, until, stop);
        Ok(SecretRequestAnswer {
            state: asked.state,
            request: asked.request,
            granted: asked.granted,
        })
    }

    /// Takes the one run a granted command card allows: `false` when it was
    /// taken already.
    pub fn claim_command(&self, request: &str) -> bool {
        self.requests.use_once(request)
    }

    /// The owner's decision on an ask or a confirmation, from the owner's
    /// terminal or the app plugin; `None` when `open` is neither.
    pub(crate) fn decide_typed(
        &self,
        who: &Who,
        open: &Open,
        args: &DecideArgs,
    ) -> Option<Result<Option<String>>> {
        if !typed(open.request.access) {
            return None;
        }
        Some(self.decide_typed_now(who, open, args))
    }

    fn decide_typed_now(
        &self,
        who: &Who,
        open: &Open,
        args: &DecideArgs,
    ) -> Result<Option<String>> {
        if !sees_typed(who) {
            bail!("owner_only: an ask or a confirmation is decided in the app or a terminal");
        }
        ensure!(
            args.scope.is_none_or(|scope| scope == Scope::Once)
                && args.minutes.is_none()
                && args.vault.is_none(),
            "This request is answered once"
        );
        let access = open.request.access;
        let label = open.request.ask.as_ref().map(|ask| ask.label.clone());
        let decider = actor_of(who);
        let now = now_ms();
        let audit = |action: AuditAction, outcome: &str| {
            let _ = self.with_store(|store| {
                let mut entry = Self::entry(action, decider.clone(), outcome);
                entry.access = Some(access);
                entry.label = label.clone();
                self.audit(store, entry);
                Ok(())
            });
            self.changed(&[Changed::Requests, Changed::Audit]);
        };
        if !args.allow {
            ensure!(args.value.is_none(), "value is an answer's, not a denial's");
            let settled = self
                .requests
                .settle(&args.request, Decision::Denied, now)
                .ok_or_else(|| error(ErrorCode::Expired, ""))?;
            audit(AuditAction::Deny, "ok");
            self.notice(&settled, false);
            if let Some(confirm) = &settled.request.confirm {
                match confirm.subject {
                    ConfirmSubject::OwnerAgents => {
                        self.owner_agents()?.deny(Some(&confirm.hash));
                    }
                    ConfirmSubject::Secrets => {
                        let _ = self.with_store(|store| {
                            store.pending.denied = Some(confirm.hash.clone());
                            store.save_pending()
                        });
                    }
                    ConfirmSubject::Command => {}
                }
            }
            return Ok(None);
        }
        let settled = match access {
            Access::Ask => {
                let value = args
                    .value
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("An ask is answered with its value"))?;
                ensure!(!value.expose().is_empty(), "The value is empty");
                if value.expose().len() > MAX_VALUE {
                    return Err(error(ErrorCode::TooLarge, ""));
                }
                self.requests
                    .settle_answer(&args.request, GrantedBy::Owner, now, value)
                    .ok_or_else(|| error(ErrorCode::Expired, ""))?
            }
            _ => {
                ensure!(args.value.is_none(), "value is an ask's");
                let confirm = open
                    .request
                    .confirm
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("A confirmation names its config"))?;
                ensure!(
                    confirm.changes != [elsewhere()],
                    "A card can't show all of it: read and confirm it with `vendetta secret confirm` in a terminal on that computer"
                );
                let hash = confirm.hash.clone();
                let subject = confirm.subject;
                // Nothing waiting any more holds as confirmed; another wait ends the card.
                let confirmed = self
                    .confirm_waiting(subject)
                    .and_then(|waiting| match waiting {
                        None => Ok(()),
                        Some(_) => match subject {
                            ConfirmSubject::Secrets => self.confirm_without_settling(who, &hash),
                            ConfirmSubject::OwnerAgents => self.owner_agents()?.confirm(&hash),
                            ConfirmSubject::Command => Ok(()),
                        },
                    });
                match confirmed {
                    Ok(()) => {}
                    Err(failed) => {
                        // What the card showed is not what waits now: it ends.
                        if self
                            .requests
                            .settle(&args.request, Decision::Expired, now)
                            .is_some()
                        {
                            audit(AuditAction::Expire, ErrorCode::Expired.as_str());
                        }
                        return Err(failed);
                    }
                }
                self.requests
                    .settle(&args.request, Decision::Allowed(GrantedBy::Owner), now)
                    .ok_or_else(|| error(ErrorCode::Expired, ""))?
            }
        };
        audit(AuditAction::Allow, "ok");
        self.notice(&settled, true);
        Ok(None)
    }

    /// Ends each open confirmation of `subject` whose config no longer waits
    /// as it shows.
    pub(crate) fn end_stale_confirmations(&self, subject: ConfirmSubject, waiting: Option<&str>) {
        let now = now_ms();
        let mut ended = false;
        for open in self.requests.undecided() {
            let Some(confirm) = &open.request.confirm else {
                continue;
            };
            if confirm.subject != subject {
                continue;
            }
            if Some(confirm.hash.as_str()) == waiting {
                continue;
            }
            // Confirmed elsewhere, or nothing waits any more: what the agent
            // asked for holds. Else the config changed since the card.
            let raised = matches!(open.request.requester, Actor::Worker { .. });
            let (decision, action, outcome) = match waiting {
                // The worker's own: confirmed elsewhere, or taken back.
                None if raised => (
                    Decision::Allowed(GrantedBy::Owner),
                    AuditAction::Expire,
                    ErrorCode::Expired.as_str(),
                ),
                None => (
                    Decision::Allowed(GrantedBy::Owner),
                    AuditAction::Allow,
                    "ok",
                ),
                Some(_) => (
                    Decision::Expired,
                    AuditAction::Expire,
                    ErrorCode::Expired.as_str(),
                ),
            };
            if let Some(settled) = self.requests.settle(&open.request.id, decision, now) {
                let _ = self.with_store(|store| {
                    let mut entry = Self::entry(action, settled.request.requester.clone(), outcome);
                    entry.access = Some(Access::Confirm);
                    self.audit(store, entry);
                    Ok(())
                });
                ended = true;
            }
        }
        if ended {
            self.changed(&[Changed::Requests, Changed::Audit]);
        }
    }
}

/// The open requests `who` sees: asks and confirmations only for the owner's
/// terminal and the app plugin.
pub(crate) fn visible(who: &Who, requests: Vec<SecretRequest>) -> Vec<SecretRequest> {
    if sees_typed(who) {
        return requests;
    }
    requests
        .into_iter()
        .filter(|request| !typed(request.access))
        .collect()
}

impl Secrets {
    /// Keeps the worker's own card of `[owner] agents_may` and the shared
    /// launch settings: up while something waits that the owner did not deny,
    /// of what waits now, and ended once they decided or it was taken back.
    /// Only this raises it, from what the worker holds.
    pub fn check_owner_agents(&self) {
        // A decision under way is looked at the next time.
        let Ok(_deciding) = self.deciding.try_lock() else {
            return;
        };
        let Ok(agents) = self.owner_agents() else {
            return;
        };
        let Ok(waiting) = self.confirm_waiting(ConfirmSubject::OwnerAgents) else {
            return;
        };
        let hash = waiting.as_ref().map(|(hash, _)| hash.as_str());
        self.end_stale_confirmations(ConfirmSubject::OwnerAgents, hash);
        let denied = agents.denied();
        if denied.is_some() && denied.as_deref() != hash {
            agents.deny(None);
        } else if denied.is_some() {
            return;
        }
        let Some((hash, changes)) = waiting else {
            return;
        };
        let now = now_ms();
        let subject = ConfirmSubject::OwnerAgents;
        let title = agents.title(&changes);
        let requester = Actor::Worker {
            name: None,
            also: Vec::new(),
        };
        let raised = self.requests.raise(Open::of(SecretRequest {
            id: raised_request_id(&hash),
            access: Access::Confirm,
            at_ms: now,
            expires_ms: UNTIL_DECIDED_MS,
            requester: requester.clone(),
            items: Vec::new(),
            save: None,
            ask: None,
            confirm: Some(ConfirmTarget {
                subject,
                title: title.to_owned(),
                hash,
                changes,
            }),
            reason: None,
            command: None,
            scopes: vec![Scope::Once],
        }));
        if !raised {
            return;
        }
        let _ = self.with_store(|store| {
            let mut entry = Self::entry(AuditAction::Request, requester, "pending");
            entry.access = Some(Access::Confirm);
            self.audit(store, entry);
            Ok(())
        });
        self.changed(&[Changed::Requests, Changed::Audit]);
        // An app's card pushes itself; where none shows it, each worker says so.
        if !agents.in_an_app() {
            let tell = self.tell.lock().unwrap().clone();
            if let Some(tell) = tell {
                tell(&format!(
                    "{} asks you to confirm {title}: see it with `vendetta secret requests` in a terminal, or in the Vendetta app",
                    agents.worker()
                ));
            }
        }
    }
}

/// Hash of a `ConfirmSubject::Secrets` card, committing to both the shown
/// `changes` rows and the underlying `pending_hash` so that the card ID
/// (`raised_request_id`) and confirm decision bind both.
pub fn secrets_confirm_hash(changes: &[ConfigChange], pending_hash: &str) -> String {
    use sha2::{Digest, Sha256};
    let rows_hash = changes_hash(changes);
    let mut digest = Sha256::new();
    digest.update(b"secrets\0");
    digest.update(rows_hash.as_bytes());
    digest.update(b"\0");
    digest.update(pending_hash.as_bytes());
    format!("{:x}:{pending_hash}", digest.finalize())
}

/// Verifies that `hash` is a valid [`secrets_confirm_hash`] for `changes`
/// and a pending config's hash, which it returns.
pub fn verify_secrets_confirm_hash<'a>(changes: &[ConfigChange], hash: &'a str) -> Option<&'a str> {
    let (_, pending_hash) = hash.split_once(':')?;
    (super::policy::is_hash(pending_hash) && secrets_confirm_hash(changes, pending_hash) == hash)
        .then_some(pending_hash)
}

/// Whether the question kept as `hash` is the one whose card is `card` with
/// rows `changes`: what it lists decides, where it lists all of it.
pub(crate) fn same_question(hash: &str, card: &str, changes: &[ConfigChange]) -> bool {
    hash == card
        || (*changes != [elsewhere()] && verify_secrets_confirm_hash(changes, hash).is_some())
}

/// Whether `lines` are what [`card_changes`] makes of rows in a form
/// [`confirm_changes`] writes: each of them whole, or [`elsewhere`] alone.
pub fn worded_secrets(lines: &[ConfigChange]) -> bool {
    if *lines == [elsewhere()] {
        return true;
    }
    let long = |row: &ConfigChange| row.detail.chars().count() > LINE;
    if lines.is_empty() || lines.len() > MAX_ROWS || lines.iter().any(long) {
        return false;
    }
    // A row goes on in the ones after it only as it is split here.
    let mut whole: Vec<ConfigChange> = Vec::new();
    for row in lines {
        match whole.last_mut() {
            Some(last) if row.title.strip_suffix(CONTINUED) == Some(last.title.as_str()) => {
                last.detail.pop();
                last.detail.push_str(&row.detail);
            }
            _ => whole.push(row.clone()),
        }
    }
    split(&whole).is_some_and(|rows| rows == lines) && whole.iter().all(worded)
}

/// Whether `row` has a form [`confirm_changes`] writes.
fn worded(row: &ConfigChange) -> bool {
    // As `words` writes it: nothing a reader can't see, or a client drops.
    let clean = |text: &str| !text.chars().any(unseen) && text.split(' ').all(|w| !w.is_empty());
    if !clean(&row.title) || !clean(&row.detail) {
        return false;
    }
    match row.detail.as_str() {
        YOLO => row.title == "YOLO on",
        APPROVALS => {
            row.title.len() <= 64
                && (row.title.bytes()).all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        }
        "Agents see every vault"
        | "Agents see this vault"
        | "Agents save in every vault without asking"
        | "Agents save here without asking" => row.title.contains("://"),
        FILLER => true,
        detail => {
            detail.ends_with(" · read without asking")
                || (row.title.contains(" · ") && detail.starts_with("Reads "))
                || (row.title.contains(" serves ")
                    && row.title.ends_with("://")
                    && (detail == "Vendetta's own plugin" || detail.starts_with("Runs ")))
        }
    }
}

const YOLO: &str = "Agents get every secret they ask for in the vaults they see";
const APPROVALS: &str = "Shows agents' secret requests and takes your answers";
const FILLER: &str = "Types secrets agents may read into web pages";

/// The most characters of a detail in one of a card's rows, which every client
/// shows whole (`chat-router`'s `MAX_WORDS`); a longer one goes on in the next.
const LINE: usize = 200;

/// Ends a detail that goes on in the next row.
const MORE: char = '…';

/// Ends the title of a row that goes on from the one before.
const CONTINUED: &str = " (continued)";

/// The most rows a card has.
const MAX_ROWS: usize = 128;

/// The only row of a card whose changes don't fit one: a yes to it is refused.
pub(crate) fn elsewhere() -> ConfigChange {
    ConfigChange {
        title: "More than a card can show".into(),
        detail: "Read and confirm it in a terminal on that computer: vendetta secret confirm"
            .into(),
    }
}

/// `rows` with each detail longer than [`LINE`] over several, all but the last
/// ending in [`MORE`]. None starts with a space, which a client would trim.
/// Nothing for a title too long to repeat, or more than [`MAX_ROWS`].
pub(crate) fn split(rows: &[ConfigChange]) -> Option<Vec<ConfigChange>> {
    let mut all = Vec::new();
    for row in rows {
        if row.title.chars().count() > LINE * 2 {
            return None;
        }
        let mut title = row.title.clone();
        let detail: Vec<char> = row.detail.chars().collect();
        let mut rest = &detail[..];
        while rest.len() > LINE {
            if all.len() == MAX_ROWS {
                return None;
            }
            // `words` leaves no two spaces together.
            let end = LINE - 1 - usize::from(rest[LINE - 1] == ' ');
            let mut detail: String = rest[..end].iter().collect();
            detail.push(MORE);
            all.push(ConfigChange { title, detail });
            rest = &rest[end..];
            title = format!("{}{CONTINUED}", row.title);
        }
        all.push(ConfigChange {
            title,
            detail: rest.iter().collect(),
        });
    }
    (all.len() <= MAX_ROWS).then_some(all)
}

/// The rows of a confirmation card: all of [`confirm_changes`], none cut, or
/// [`elsewhere`] when a card can't show them.
pub(crate) fn card_changes(in_force: &Policy, pending: &PendingConfig) -> Vec<ConfigChange> {
    split(&confirm_changes(in_force, pending))
        .filter(|rows| worded_secrets(rows))
        .unwrap_or_else(|| vec![elsewhere()])
}

/// Each change config's confirmation applies to what is `in_force`, whole.
/// Every field is named here, so a new one needs its row.
pub(crate) fn confirm_changes(in_force: &Policy, pending: &PendingConfig) -> Vec<ConfigChange> {
    let PendingConfig {
        hash: _,
        policy,
        references,
        providers,
    } = pending;
    let Policy {
        yolo,
        agent_vaults,
        save_vaults,
        allow,
        approvals,
        fillers,
    } = policy::added(policy, in_force);
    let mut rows = Vec::new();
    let mut row = |title: String, detail: String| rows.push(ConfigChange { title, detail });
    if yolo {
        row("YOLO on".into(), YOLO.into());
    }
    for vault in agent_vaults {
        let detail = match vault.vault {
            None => "Agents see every vault",
            Some(_) => "Agents see this vault",
        };
        row(words(&vault.to_string()), detail.into());
    }
    for vault in save_vaults {
        let detail = match vault.vault {
            None => "Agents save in every vault without asking",
            Some(_) => "Agents save here without asking",
        };
        row(words(&vault.to_string()), detail.into());
    }
    for AllowEntry { item, projects } in allow {
        let field = item.field().map_or_else(|| "every field".to_owned(), words);
        let projects = match &projects[..] {
            [] => "every project".to_owned(),
            named => quoted(named, ", "),
        };
        row(
            words(item.item()),
            format!(
                "{} · {field} · {projects} · read without asking",
                words(&item.to_string())
            ),
        );
    }
    for platform in approvals.into_keys() {
        row(words(&platform), APPROVALS.into());
    }
    for unit in fillers {
        row(words(&unit), FILLER.into());
    }
    for reference in references {
        let ConfigReference {
            plugin,
            path,
            reference,
            command,
            new,
        } = reference;
        if !new {
            continue;
        }
        let mut detail = format!("Reads {}", words(&reference.to_string()));
        if !command.is_empty() {
            detail.push_str(&format!(" · runs {}", quoted(command, " ")));
        }
        row(
            format!("{} · {}", words(plugin), words(&path.join("."))),
            detail,
        );
    }
    for ProviderClaim {
        scheme,
        plugin,
        command,
    } in providers
    {
        let detail = if command.is_empty() {
            "Vendetta's own plugin".to_owned()
        } else {
            format!("Runs {}", quoted(command, " "))
        };
        row(
            format!("{} serves {}://", words(plugin), words(scheme)),
            detail,
        );
    }
    rows
}

/// `texts` as [`words`], in quotes where one would not read as one.
fn quoted(texts: &[String], between: &str) -> String {
    let one = |text: &String| {
        let words = words(text);
        if words.is_empty() || words.contains([' ', ',', '"', '\'']) {
            format!("\"{}\"", words.replace('"', "\\\""))
        } else {
            words
        }
    };
    texts.iter().map(one).collect::<Vec<_>>().join(between)
}

/// Whether `c` is no plain space and doesn't show as itself: a control, one that
/// hides or reorders text, a blank.
fn unseen(c: char) -> bool {
    let printed = matches!(c, ' ' | '"' | '\'' | '\\') || c.escape_debug().count() == 1;
    !printed
        || matches!(
            c,
            '\u{115F}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{FFA0}'
        )
}

/// `text` whole and on one line: what a reader would not see, or a client would
/// drop, as its code.
fn words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(c) = letters.next() {
        let edge = c == ' ' && (out.is_empty() || out.ends_with(' ') || letters.peek().is_none());
        if c == '\\' {
            out.push_str("\\\\");
        } else if edge || unseen(c) {
            out.push_str(&c.escape_unicode().to_string());
        } else {
            out.push(c);
        }
    }
    out
}

/// At most `max` characters, the last an ellipsis when cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

/// An ask the owner answered, its value on the card until a call has it.
pub(crate) struct Asking<'a> {
    secrets: &'a Secrets,
    agent: AgentRef,
    id: String,
    label: Option<String>,
    program: Option<String>,
    origin: Option<String>,
    /// The value is on its way: no other call gets it.
    out: bool,
    tried: bool,
    /// Audited as sent, its outcome not yet.
    sent: bool,
}

impl Asking<'_> {
    pub(crate) fn answer(&mut self) -> Result<serde_json::Value> {
        let value = self.value()?;
        Ok(serde_json::to_value(
            vendetta_protocol::secrets::SecretAskAnswer { value },
        )?)
    }

    fn value(&mut self) -> Result<SecretValue> {
        let answer = self.secrets.requests.hand_answer(&self.id, self.out);
        let first = !std::mem::replace(&mut self.tried, true);
        let (code, why) = match answer {
            Answer::Value(value) => {
                self.out = true;
                return Ok(value);
            }
            Answer::Handing => (ErrorCode::Pending, format!("request {}", self.id)),
            Answer::Used => (ErrorCode::Expired, "its value was used already".to_owned()),
            Answer::Gone => (
                ErrorCode::Expired,
                "its value was not picked up in time and is gone; ask again".to_owned(),
            ),
        };
        if self.sent || (first && code == ErrorCode::Expired) {
            // An earlier try may have arrived.
            let said = if self.out { ErrorCode::Failed } else { code };
            self.audit(said.as_str());
        }
        Err(error(code, &why))
    }

    /// Audited before the value leaves for a caller that may miss it, once.
    pub(crate) fn sending(&mut self) {
        if !self.sent {
            self.audit(SENT);
            self.sent = true;
        }
    }

    pub(crate) fn back(&mut self) {
        if std::mem::take(&mut self.out) {
            self.secrets.requests.handed(&self.id, false);
        }
    }

    /// The value is gone from the card, handed over as `outcome` says.
    pub(crate) fn used(&mut self, outcome: &str) {
        if std::mem::take(&mut self.out) {
            self.secrets.requests.handed(&self.id, true);
            self.audit(outcome);
        }
    }

    pub(crate) fn missed(&mut self) {
        if self.sent {
            self.audit(ErrorCode::Failed.as_str());
        }
        if self.secrets.requests.answered(&self.id) {
            self.secrets.unheard(&self.id);
        }
    }

    fn audit(&mut self, outcome: &str) {
        self.sent = false;
        let _ = self.secrets.with_store(|store| {
            let actor = Actor::Agent(self.agent.clone());
            let mut entry = Secrets::entry(AuditAction::Reveal, actor, outcome);
            entry.access = Some(Access::Ask);
            entry.label.clone_from(&self.label);
            entry.granted = Some(GrantedBy::Owner);
            entry.program.clone_from(&self.program);
            entry.origin.clone_from(&self.origin);
            self.secrets.audit(store, entry);
            Ok(())
        });
        self.secrets.changed(&[Changed::Audit]);
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.back();
    }
}
