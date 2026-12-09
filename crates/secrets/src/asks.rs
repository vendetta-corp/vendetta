//! Asks and confirmations (docs/protocol.md, `secret_ask` and
//! `secret_confirm`): cards in an agent's chat for a value only the owner has
//! now, typed on the card and handed to one command, and for config's secrets
//! waiting for the owner's confirmation. Only the owner's terminal and the app
//! plugin see or decide them: Telegram and Discord would keep a typed value in
//! their chat history.

use super::*;
use vendetta_protocol::secrets::{
    AskTarget, ConfigChange, ConfirmSubject, ConfirmTarget, MAX_LABEL, MAX_VALUE,
    SecretRequestAnswer,
};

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

    /// Opens an ask or a confirmation for `agent`, audited and alerted.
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
        self.with_store(|store| {
            let mut entry = Self::entry(AuditAction::Request, request.requester.clone(), "pending");
            entry.access = Some(access);
            entry.label = label.clone();
            entry.reason = reason;
            self.audit(store, entry);
            Ok(())
        })?;
        let open = Open {
            request,
            items: Vec::new(),
            decision: None,
            settled_ms: None,
            held: None,
            vault: None,
            answer: None,
            waiting: 0,
            used: false,
        };
        self.requests.add(open.clone());
        self.changed(&[Changed::Requests, Changed::Audit]);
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
        let value = self.requests.take_answer(&id);
        let program = ask.command.first().and_then(|program| {
            std::path::Path::new(program)
                .file_name()
                .map(|name| cut(&name.to_string_lossy(), 64))
        });
        self.with_store(|store| {
            let outcome = if value.is_some() {
                "ok"
            } else {
                ErrorCode::Expired.as_str()
            };
            let mut entry = Self::entry(AuditAction::Reveal, Actor::Agent(agent.clone()), outcome);
            entry.access = Some(Access::Ask);
            entry.label = label;
            entry.granted = Some(GrantedBy::Owner);
            entry.program = program;
            entry.origin = ask.origin.clone();
            self.audit(store, entry);
            Ok(())
        })?;
        self.changed(&[Changed::Audit]);
        value.ok_or_else(|| error(ErrorCode::Expired, "its value was used already"))
    }

    /// What waits for `subject`'s confirmation now: its hash and lines.
    fn confirm_waiting(
        &self,
        subject: ConfirmSubject,
    ) -> Result<Option<(String, Vec<ConfigChange>)>> {
        let lines = |lines: Vec<(String, String)>| {
            lines
                .into_iter()
                .map(|(title, detail)| ConfigChange { title, detail })
                .collect()
        };
        Ok(match subject {
            ConfirmSubject::Secrets => {
                let view = self.policy_view()?;
                view.config_pending.map(|pending| {
                    let changes = lines(page::confirm_changes(&view.config, &pending));
                    (pending.hash, changes)
                })
            }
            ConfirmSubject::OwnerAgents => self
                .owner_agents()?
                .waiting()?
                .map(|(hash, changes)| (hash, lines(changes))),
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
        let until = Self::until(wait_ms);
        let open = match request {
            Some(id) => {
                let open = self.own_request(id, |requester| requester_is(requester, agent))?;
                if open.request.access != Access::Confirm {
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
                // One card per waiting config and agent: asking again waits on it.
                let mine = self.requests.undecided().into_iter().find(|open| {
                    requester_is(&open.request.requester, agent)
                        && open.request.confirm.as_ref().is_some_and(|confirm| {
                            confirm.subject == subject && confirm.hash == hash
                        })
                });
                match mine {
                    Some(open) => open,
                    None => self.open_typed(
                        agent,
                        Access::Confirm,
                        None,
                        Some(ConfirmTarget {
                            subject,
                            title: subject.title().to_owned(),
                            hash,
                            changes,
                        }),
                        None,
                        &[],
                    )?,
                }
            }
        };
        let asked = self.await_decision(open, until, stop);
        Ok(SecretRequestAnswer {
            state: asked.state,
            request: asked.request,
            granted: asked.granted,
        })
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
                let hash = confirm.hash.clone();
                let subject = confirm.subject;
                // Nothing waiting any more holds as confirmed; another wait ends the card.
                let confirmed = self
                    .confirm_waiting(subject)
                    .and_then(|waiting| match waiting {
                        None => Ok(()),
                        Some(_) => match subject {
                            ConfirmSubject::Secrets => self.confirm(who, &hash),
                            ConfirmSubject::OwnerAgents => self.owner_agents()?.confirm(&hash),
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
            let (decision, action, outcome) = match waiting {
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
    /// Ends `[owner] agents_may` cards that no longer show what waits; reads
    /// the config only while one is open.
    pub(crate) fn check_owner_agents(&self) {
        let open = self.requests.undecided().into_iter().any(|open| {
            open.request
                .confirm
                .as_ref()
                .is_some_and(|confirm| confirm.subject == ConfirmSubject::OwnerAgents)
        });
        if !open {
            return;
        }
        if let Ok(waiting) = self.confirm_waiting(ConfirmSubject::OwnerAgents) {
            let hash = waiting.map(|(hash, _)| hash);
            self.end_stale_confirmations(ConfirmSubject::OwnerAgents, hash.as_deref());
        }
    }
}
