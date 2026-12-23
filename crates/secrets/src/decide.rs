//! Request decisions (`decide`), owner notifications, grants listing/revocation, and audit pagination.

use crate::requests::{Decision, Open};
use crate::{
    SESSION_MS, Secrets, Who, actor_of, asks, audit_items, cut, error, grant_items, new_id,
    project_minute_ms, save_item, subject_is,
};
use anyhow::{Result, bail, ensure};
use vendetta_protocol::{
    now_ms,
    prompt_lines::{SECRETS, one_line},
    secrets::{
        Access, Actor, AgentRef, AllowEntry, AuditAction, AuditEntry, AuditItem, Changed,
        ConfirmSubject, DEFAULT_PROJECT_MINUTES, DecideArgs, ErrorCode, Grant, GrantItem,
        GrantedBy, MAX_PROJECT_MINUTES, REQUEST_LIFETIME_MS, Scope, SecretRef, SecretRequest,
        Subject,
    },
};

impl Secrets {
    /// The open requests `who` sees.
    pub(crate) fn requests(&self, who: &Who) -> Vec<SecretRequest> {
        asks::visible(
            who,
            self.requests
                .undecided()
                .into_iter()
                .map(|open| open.request)
                .collect(),
        )
    }

    /// `secret_decide`: the owner's decision on an open request.
    pub(crate) fn decide(&self, who: &Who, args: &DecideArgs) -> Result<Option<String>> {
        // One decision at a time: two surfaces deciding one card never both
        // write a grant; the second finds it decided.
        let _deciding = self.deciding.lock().unwrap();
        let open = self
            .requests
            .get(&args.request)
            .filter(|open| open.decision.is_none())
            .ok_or_else(|| error(ErrorCode::Expired, "no open request with that id"))?;
        if let Some(decided) = self.decide_typed(who, &open, args) {
            return decided;
        }
        ensure!(args.value.is_none(), "value is an ask's");
        if open.request.requester == Actor::Owner {
            return self.decide_owners(who, &open, args);
        }
        let Actor::Agent(agent) = &open.request.requester else {
            bail!("Only an agent's or the owner's request is decided");
        };
        let decider = match who {
            Who::Plugin { name, .. } => Actor::Plugin {
                name: name.clone(),
                path: Vec::new(),
            },
            _ => Actor::Owner,
        };
        let now = now_ms();
        if !args.allow {
            let settled = self
                .requests
                .settle(&args.request, Decision::Denied, now)
                .ok_or_else(|| error(ErrorCode::Expired, ""))?;
            self.with_store(|store| {
                let mut entry = Self::entry(AuditAction::Deny, decider, "ok");
                entry.items = audit_items(&open.items);
                if let Some(save) = &open.request.save {
                    entry.items.push(save_item(save));
                }
                self.audit(store, entry);
                Ok(())
            })?;
            self.changed(&[Changed::Requests, Changed::Audit]);
            self.notice(&settled, false);
            return Ok(None);
        }
        if open.request.access == Access::Save {
            let (grant, settled) = self.decide_save(agent, &open, args, decider)?;
            self.notice(&settled, true);
            return Ok(Some(grant));
        }
        let scope = args.scope.unwrap_or(open.request.scopes[0]);
        ensure!(
            open.request.scopes.contains(&scope),
            "This request offers {}",
            serde_json::to_string(&open.request.scopes)?
        );
        let project = agent.project.clone().unwrap_or_default();
        let minutes = args.minutes.unwrap_or(DEFAULT_PROJECT_MINUTES);
        ensure!(
            scope == Scope::Project || args.minutes.is_none(),
            "minutes is a project grant's"
        );
        ensure!(
            (1..=MAX_PROJECT_MINUTES).contains(&minutes),
            "A project grant lasts 1 to {MAX_PROJECT_MINUTES} minutes"
        );
        ensure!(args.vault.is_none(), "vault is a save's");
        let items: Vec<GrantItem> = open
            .items
            .iter()
            .map(|resolved| GrantItem {
                scheme: resolved.scheme().to_owned(),
                vault_id: resolved.described.item.vault.id.clone(),
                vault: resolved.described.item.vault.name.clone(),
                item_id: Some(resolved.described.item.id.clone()),
                title: Some(resolved.described.item.title.clone()),
                field: Some(resolved.described.field.clone()),
            })
            .collect();
        if open.request.expires_ms <= now {
            return Err(error(ErrorCode::Expired, ""));
        }
        let mut added: Vec<AllowEntry> = Vec::new();
        let (grant, granted, changed) = self.with_store(|store| {
            let (grant, granted, changed) = if scope == Scope::Always {
                for resolved in &open.items {
                    let item = &resolved.described.item;
                    let entry = AllowEntry {
                        item: SecretRef::new(
                            resolved.scheme(),
                            &item.vault.id,
                            &item.id,
                            Some(&resolved.described.field),
                        )?,
                        projects: vec![project.clone()],
                    };
                    if !store.app.allow.contains(&entry) {
                        store.app.allow.push(entry.clone());
                        added.push(entry);
                    }
                }
                store.save_app()?;
                (None, GrantedBy::Allow, Changed::Policy)
            } else {
                let (subject, expires_ms) = match scope {
                    Scope::Project => (
                        Subject::Project {
                            name: project.clone(),
                            person: agent.person.clone(),
                        },
                        now + u64::from(minutes) * project_minute_ms(),
                    ),
                    Scope::Once => (
                        Subject::Conversation {
                            key: agent.conversation_key.clone(),
                        },
                        now + REQUEST_LIFETIME_MS,
                    ),
                    _ => (
                        Subject::Conversation {
                            key: agent.conversation_key.clone(),
                        },
                        now + SESSION_MS,
                    ),
                };
                let grant = Grant {
                    id: new_id("g-"),
                    subject,
                    access: Access::Read,
                    scope,
                    items: items.clone(),
                    created_ms: now,
                    expires_ms: Some(expires_ms),
                    request: open.request.id.clone(),
                };
                let id = grant.id.clone();
                store.grants.push(grant);
                store.save_grants()?;
                (
                    Some(id.clone()),
                    GrantedBy::Grant { grant: id },
                    Changed::Grants,
                )
            };
            let mut entry = Self::entry(AuditAction::Allow, decider.clone(), "ok");
            entry.items = audit_items(&open.items);
            entry.scope = Some(scope);
            entry.granted = Some(granted.clone());
            self.audit(store, entry);
            Ok((grant, granted, changed))
        })?;
        let Some(settled) = self
            .requests
            .settle(&args.request, Decision::Allowed(granted), now)
        else {
            // It expired meanwhile: no grant or allow entry stays behind.
            self.with_store(|store| {
                if let Some(id) = &grant {
                    store.grants.retain(|found| found.id != *id);
                    store.save_grants()?;
                }
                if !added.is_empty() {
                    store.app.allow.retain(|entry| !added.contains(entry));
                    store.save_app()?;
                }
                Ok(())
            })?;
            return Err(error(ErrorCode::Expired, ""));
        };
        self.changed(&[Changed::Requests, Changed::Audit, changed]);
        self.notice(&settled, true);
        Ok(grant)
    }

    /// Allows a save into the vault the owner picked: a once grant for that
    /// vault, which the save uses up.
    pub(crate) fn decide_save(
        &self,
        agent: &AgentRef,
        open: &Open,
        args: &DecideArgs,
        decider: Actor,
    ) -> Result<(String, Open)> {
        let save = open
            .request
            .save
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("A save request names its save"))?;
        ensure!(
            args.scope.is_none_or(|scope| scope == Scope::Once) && args.minutes.is_none(),
            "A save is allowed once"
        );
        let vault = match &args.vault {
            None => save.vault.clone(),
            Some(id) => save
                .vaults
                .iter()
                .find(|vault| vault.id == *id)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("vault is one of the request's save.vaults"))?,
        };
        let now = now_ms();
        let grant = Grant {
            id: new_id("g-"),
            subject: Subject::Conversation {
                key: agent.conversation_key.clone(),
            },
            access: Access::Save,
            scope: Scope::Once,
            items: vec![GrantItem {
                scheme: save.scheme.clone(),
                vault_id: vault.id.clone(),
                vault: vault.name.clone(),
                item_id: None,
                title: Some(save.title.clone()),
                field: None,
            }],
            created_ms: now,
            expires_ms: Some(now + REQUEST_LIFETIME_MS),
            request: open.request.id.clone(),
        };
        let id = grant.id.clone();
        self.with_store(|store| {
            store.grants.push(grant);
            store.save_grants()?;
            let mut entry = Self::entry(AuditAction::Allow, decider, "ok");
            entry.items = vec![AuditItem {
                scheme: save.scheme.clone(),
                vault: vault.name.clone(),
                title: save.title.clone(),
                field: None,
            }];
            entry.scope = Some(Scope::Once);
            self.audit(store, entry);
            Ok(())
        })?;
        let Some(settled) = self.requests.settle_save(
            &args.request,
            Decision::Allowed(GrantedBy::Grant { grant: id.clone() }),
            now,
            Some(vault),
        ) else {
            self.with_store(|store| {
                store.grants.retain(|found| found.id != id);
                store.save_grants()
            })?;
            return Err(error(ErrorCode::Expired, ""));
        };
        self.changed(&[Changed::Requests, Changed::Audit, Changed::Grants]);
        Ok((id, settled))
    }

    /// Tells an agent of the owner's decision on its request when no call of
    /// its waits for it, through `send_message`'s guards, so it need not poll.
    /// `open` is as settled, its `waiting` counted under the requests' lock.
    pub(crate) fn notice(&self, open: &Open, allowed: bool) {
        let id = &open.request.id;
        let Actor::Agent(agent) = &open.request.requester else {
            return;
        };
        if open.waiting > 0 {
            return;
        }
        if let Some(confirm) = &open.request.confirm {
            let what = match confirm.subject {
                ConfirmSubject::Secrets => "config's secrets",
                ConfirmSubject::OwnerAgents => "[owner] agents_may",
                ConfirmSubject::Command => confirm.title.as_str(),
            };
            let what = one_line(what);
            let text = if allowed && confirm.subject == ConfirmSubject::Command {
                format!(
                    "{SECRETS} the owner allowed {what} (request {id}); run the command again with --request {id}."
                )
            } else if allowed {
                format!("{SECRETS} the owner confirmed {what} (request {id}).")
            } else {
                format!("{SECRETS} the owner did not confirm {what} (request {id}).")
            };
            if let Some(notify) = self.notify.lock().unwrap().as_ref() {
                notify(&agent.conversation_key, &text);
            }
            return;
        }
        let what = match (&open.request.save, &open.request.ask) {
            (_, Some(ask)) => format!("a value: {}", ask.label),
            (Some(save), _) => format!("to save {}", save.title),
            (None, None) => open
                .items
                .iter()
                .map(|resolved| resolved.described.item.title.clone())
                .collect::<Vec<_>>()
                .join(", "),
        };
        let what = one_line(&what);
        let text = if allowed {
            format!(
                "{SECRETS} the owner allowed your secret request {id} ({}); run the command again with --request {id}.",
                cut(&what, 120)
            )
        } else {
            format!(
                "{SECRETS} the owner denied your secret request {id} ({}).",
                cut(&what, 120)
            )
        };
        let notify = self.notify.lock().unwrap();
        if let Some(notify) = notify.as_ref() {
            notify(&agent.conversation_key, &text);
        }
    }

    /// The owner's own card: allowed for that one read, no grant kept.
    pub(crate) fn decide_owners(
        &self,
        who: &Who,
        open: &Open,
        args: &DecideArgs,
    ) -> Result<Option<String>> {
        ensure!(
            args.scope.is_none_or(|scope| scope == Scope::Once)
                && args.minutes.is_none()
                && args.vault.is_none(),
            "Your terminal's request is for one read"
        );
        let decision = if args.allow {
            Decision::Allowed(GrantedBy::Owner)
        } else {
            Decision::Denied
        };
        self.requests
            .settle(&args.request, decision, now_ms())
            .ok_or_else(|| error(ErrorCode::Expired, ""))?;
        self.with_store(|store| {
            let action = if args.allow {
                AuditAction::Allow
            } else {
                AuditAction::Deny
            };
            let mut entry = Self::entry(action, actor_of(who), "ok");
            entry.items = audit_items(&open.items);
            entry.scope = args.allow.then_some(Scope::Once);
            self.audit(store, entry);
            Ok(())
        })?;
        self.changed(&[Changed::Requests, Changed::Audit]);
        Ok(None)
    }

    pub(crate) fn grants(&self, who: &Who) -> Result<Vec<Grant>> {
        let now = now_ms();
        self.with_store(|store| {
            Ok(store
                .grants
                .iter()
                .filter(|grant| grant.expires_ms.is_none_or(|end| end > now))
                .filter(|grant| match who {
                    Who::Agent(agent) => subject_is(&grant.subject, agent),
                    _ => true,
                })
                .cloned()
                .collect())
        })
    }

    pub(crate) fn revoke(&self, who: &Who, id: &str) -> Result<()> {
        let actor = match who {
            Who::Agent(agent) => Actor::Agent(agent.clone()),
            Who::Plugin { name, .. } => Actor::Plugin {
                name: name.clone(),
                path: Vec::new(),
            },
            Who::Owner => Actor::Owner,
        };
        self.with_store(|store| {
            let found = store
                .grants
                .iter()
                .find(|grant| grant.id == id)
                .cloned()
                .ok_or_else(|| error(ErrorCode::NotFound, "no such grant"))?;
            if let Who::Agent(agent) = who {
                ensure!(
                    matches!(&found.subject, Subject::Conversation { key } if *key == agent.conversation_key),
                    "An agent revokes only its own grants"
                );
            }
            store.grants.retain(|grant| grant.id != id);
            store.save_grants()?;
            let mut entry = Self::entry(AuditAction::Revoke, actor, "ok");
            entry.items = grant_items(&found.items);
            entry.scope = Some(found.scope);
            self.audit(store, entry);
            Ok(())
        })?;
        self.changed(&[Changed::Grants, Changed::Audit]);
        Ok(())
    }

    pub(crate) fn audit_page(
        &self,
        before: Option<u64>,
        limit: Option<usize>,
    ) -> Result<(Vec<AuditEntry>, bool)> {
        let limit = limit.unwrap_or(100);
        ensure!((1..=1000).contains(&limit), "limit is 1 to 1000");
        self.with_store(|store| store.audit_page(before, limit))
    }
}
