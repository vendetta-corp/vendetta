//! Secret discovery (`status`, `search`), agent read requests (`ask`), reveals (`reveal`), and fills (`fill`).

use crate::handing::SENT;
use crate::requests::{Open, Resolved};
use crate::sight::Asker;
use crate::store::Store;
use crate::{
    Ask, Asked, FILL_PROGRAM, Fill, SEARCH_DEFAULT, Secrets, Sight, Who, actor_of, asks,
    audit_items, caller, cut, error, origin, policy, requester_is, subject_is,
};
use anyhow::{Result, bail, ensure};
use std::{
    cmp::Reverse,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vendetta_protocol::{
    now_ms,
    secrets::{
        Access, Actor, AgentRef, AuditAction, Changed, DEFAULT_FIELD, DEFAULT_WAIT_MS, Described,
        ErrorCode, Found, Grant, GrantedBy, MAX_REASON, MAX_REFERENCES, MAX_SEARCH, MAX_WAIT_MS,
        Policy, ProviderState, ProviderStatus, ProviderSummary, RequestState, RevealArgs,
        RevealedValue, Scope, SearchArgs, SecretRef, SecretValue, StatusAnswer, UrlsArgs,
        VaultName,
    },
};

impl Secrets {
    pub(crate) fn status(&self, who: &Who, stop: &AtomicBool) -> Result<StatusAnswer> {
        let effective = self.effective()?;
        let asker = Asker::of(who);
        let sight = Sight::of(&effective, who, &*self.providers);
        let mut providers = Vec::new();
        for (scheme, plugin) in self.trusted_for(&asker) {
            let mut status = self
                .providers
                .status(&scheme, &asker, stop)
                .unwrap_or_else(|error| ProviderStatus::failed(plugin.clone(), &error));
            let visible = |vault: &vendetta_protocol::secrets::Vault| {
                sight.vault(
                    &scheme,
                    &vendetta_protocol::secrets::VaultName {
                        id: vault.id.clone(),
                        name: vault.name.clone(),
                    },
                )
            };
            let agent_vaults: Vec<String> = status
                .vaults
                .iter()
                .filter(|vault| visible(vault))
                .map(|vault| vault.id.clone())
                .collect();
            if matches!(who, Who::Agent(_)) {
                status.vaults.retain(|vault| visible(vault));
                status.account = None;
            }
            providers.push(ProviderSummary {
                scheme,
                plugin,
                status,
                agent_vaults,
            });
        }
        Ok(StatusAnswer {
            providers,
            yolo: effective.yolo,
        })
    }

    pub(crate) fn search(
        &self,
        who: &Who,
        query: &str,
        scheme: Option<&str>,
        limit: Option<usize>,
        stop: &AtomicBool,
    ) -> Result<Vec<Found>> {
        let limit = limit.unwrap_or(SEARCH_DEFAULT);
        ensure!(
            (1..=MAX_SEARCH).contains(&limit),
            "limit is 1 to {MAX_SEARCH}"
        );
        ensure!(
            !query.trim().is_empty() && query.len() <= 256,
            "Search for 1 to 256 bytes"
        );
        let effective = self.effective()?;
        let asker = Asker::of(who);
        let sight = Sight::of(&effective, who, &*self.providers);
        let mut found = Vec::new();
        for (served, _) in self.trusted_for(&asker) {
            if scheme.is_some_and(|scheme| scheme != served) {
                continue;
            }
            let vaults = match who {
                Who::Agent(_) => {
                    if !sight.any(&served) {
                        continue;
                    }
                    let status = self.providers.status(&served, &asker, stop)?;
                    let ids: Vec<String> = status
                        .vaults
                        .iter()
                        .filter(|vault| {
                            sight.vault(
                                &served,
                                &vendetta_protocol::secrets::VaultName {
                                    id: vault.id.clone(),
                                    name: vault.name.clone(),
                                },
                            )
                        })
                        .map(|vault| vault.id.clone())
                        .collect();
                    // Never `None`, which a provider reads as every vault.
                    if ids.is_empty() {
                        continue;
                    }
                    Some(ids)
                }
                _ => None,
            };
            let result = self.providers.search(
                &served,
                &SearchArgs {
                    query: query.to_owned(),
                    vaults: vaults.clone(),
                    limit,
                },
                &asker,
                stop,
            )?;
            let status = self.providers.status(&served, &asker, stop).ok();
            let vault_unique = |vault: &VaultName| {
                status.as_ref().is_some_and(|status| {
                    status
                        .vaults
                        .iter()
                        .filter(|found| found.name == vault.name)
                        .count()
                        == 1
                })
            };
            let titles: Vec<(String, String)> = result
                .items
                .iter()
                .map(|item| (item.vault.id.clone(), item.title.clone()))
                .collect();
            for item in result.items {
                // A provider's answer outside the vaults asked for never reaches an agent.
                if let Some(ids) = &vaults
                    && (!ids.contains(&item.vault.id)
                        || !sight.item(&served, &item.vault, &item.id))
                {
                    continue;
                }
                // The default field when the item has it, else its main one
                // (a note's `note`, an SSH key's `private_key`).
                let field = (!item.fields.iter().any(|field| field == DEFAULT_FIELD))
                    .then(|| item.fields.first().map(String::as_str))
                    .flatten();
                // Names when they are unique, else the provider's ids, so a
                // reference search prints is never ambiguous.
                let vault = if vault_unique(&item.vault) {
                    &item.vault.name
                } else {
                    &item.vault.id
                };
                let title_unique = titles
                    .iter()
                    .filter(|(vault, title)| *vault == item.vault.id && *title == item.title)
                    .count()
                    == 1;
                let name = if title_unique { &item.title } else { &item.id };
                if let Ok(reference) = SecretRef::new(&served, vault, name, field) {
                    found.push(Found { reference, item });
                }
            }
        }
        found.truncate(limit);
        Ok(found)
    }

    /// Resolves an agent's references through their providers, refusing as
    /// not found any outside the vaults agents see.
    pub(crate) fn resolve(
        &self,
        references: &[SecretRef],
        sight: Option<&Sight>,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<Vec<Resolved>> {
        ensure!(
            (1..=MAX_REFERENCES).contains(&references.len()),
            "Name 1 to {MAX_REFERENCES} references"
        );
        let mut resolved = Vec::new();
        for reference in references {
            self.trusted(reference.scheme(), asker)?;
            // An agent's reference is resolved in the vaults it sees alone,
            // so no answer tells of an item elsewhere.
            let asked = match sight {
                None => reference.clone(),
                Some(sight) => self.within_visible(reference, sight, asker, stop)?,
            };
            let described = self
                .providers
                .describe(&asked, Duration::ZERO, asker, stop)?;
            if let Some(sight) = sight
                && !sight.item(
                    reference.scheme(),
                    &described.item.vault,
                    &described.item.id,
                )
            {
                return Err(error(ErrorCode::NotFound, ""));
            }
            resolved.push(Resolved {
                reference: reference.clone(),
                described,
            });
        }
        Ok(resolved)
    }

    /// `reference` with its vault named by the id of the one visible vault
    /// it names; not found when it names none, ambiguous only among
    /// visible ones.
    pub(crate) fn within_visible(
        &self,
        reference: &SecretRef,
        sight: &Sight,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<SecretRef> {
        let scheme = reference.scheme();
        if !sight.any(scheme) {
            return Err(error(ErrorCode::NotFound, ""));
        }
        let status = self.providers.status(scheme, asker, stop)?;
        // A locked or signed-out provider says so, which tells of no item.
        match status.state {
            ProviderState::Ready => {}
            ProviderState::Locked => return Err(error(ErrorCode::Locked, "")),
            ProviderState::SignedOut => return Err(error(ErrorCode::SignedOut, "")),
            ProviderState::Error => return Err(error(ErrorCode::Failed, "")),
        }
        let matching: Vec<&vendetta_protocol::secrets::Vault> = status
            .vaults
            .iter()
            .filter(|vault| vault.id == reference.vault() || vault.name == reference.vault())
            .filter(|vault| {
                sight.vault(
                    scheme,
                    &vendetta_protocol::secrets::VaultName {
                        id: vault.id.clone(),
                        name: vault.name.clone(),
                    },
                )
            })
            .collect();
        match matching.as_slice() {
            [] => Err(error(ErrorCode::NotFound, "")),
            [vault] => SecretRef::new(scheme, &vault.id, reference.item(), reference.field()),
            _ => Err(error(ErrorCode::Ambiguous, "")),
        }
    }

    /// How an agent's reads are covered without asking, if they are; `own`: the once
    /// grants this read claimed already. An item takes a once grant only when nothing
    /// lasting covers it.
    pub(crate) fn covered(
        &self,
        store: &Store,
        effective: &Policy,
        agent: &AgentRef,
        items: &[Resolved],
        own: &[String],
        now_ms: u64,
    ) -> Option<Cover> {
        let project = agent.project.as_deref().unwrap_or_default();
        let (once, lasting): (Vec<&Grant>, Vec<&Grant>) = store
            .free_for(own)
            .filter(|grant| {
                grant.access == Access::Read
                    && grant.expires_ms.is_none_or(|end| end > now_ms)
                    && subject_is(&grant.subject, agent)
            })
            .partition(|grant| grant.scope == Scope::Once);
        // What covers each item, and those only a once grant can.
        let mut by: Vec<Option<GrantedBy>> = Vec::new();
        let mut left = Vec::new();
        for resolved in items {
            let Resolved { described, .. } = resolved;
            by.push(
                if let Some(found) = lasting.iter().find(|grant| gives(grant, resolved)) {
                    Some(GrantedBy::grant(&found.id))
                } else if policy::allows(
                    effective,
                    resolved.scheme(),
                    &described.item,
                    &described.field,
                    project,
                ) {
                    Some(GrantedBy::Allow)
                } else if effective.yolo {
                    Some(GrantedBy::Yolo)
                } else {
                    left.push(resolved);
                    None
                },
            );
        }
        let once = fewest(&once, &left)?;
        let by = items.iter().zip(by).map(|(resolved, by)| {
            by.or_else(|| {
                let found = once.iter().find(|grant| gives(grant, resolved))?;
                Some(GrantedBy::grant(&found.id))
            })
        });
        Some(Cover {
            by: by.collect::<Option<_>>()?,
            once: once.iter().map(|grant| grant.id.clone()).collect(),
        })
    }

    /// `secret_request` for an agent: a grant covering the references, or an
    /// approval request the owner decides, waited for.
    pub(crate) fn ask(&self, agent: &AgentRef, ask: &Ask, stop: &AtomicBool) -> Result<Asked> {
        let wait = Duration::from_millis(ask.wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS));
        let until = Instant::now() + wait;
        if let Some(id) = &ask.request {
            let open = self.own_request(id, |requester| requester_is(requester, agent))?;
            same_references(&ask.references, &open)?;
            let asked = self.await_decision(open, until, stop);
            return self.still_granted(agent, asked);
        }
        let effective = self.effective()?;
        let who = Who::Agent(agent.clone());
        let items = self.resolve(
            &ask.references,
            Some(&Sight::of(&effective, &who, &*self.providers)),
            &Asker::of(&who),
            stop,
        )?;
        let now = now_ms();
        let covered =
            self.with_store(|store| Ok(self.covered(store, &effective, agent, &items, &[], now)))?;
        if let Some(cover) = covered {
            return Ok(Asked {
                state: RequestState::Granted,
                request: None,
                granted: Some(cover.granted()),
                items,
            });
        }
        let mut scopes = vec![Scope::Session, Scope::Once];
        if agent.project.as_deref().is_some_and(|p| !p.is_empty()) {
            scopes.extend([Scope::Project, Scope::Always]);
        }
        let open = self.open_request(
            Actor::Agent(agent.clone()),
            items,
            ask,
            scopes,
            agent.title.as_deref().unwrap_or("An agent"),
        )?;
        let asked = self.await_decision(open, until, stop);
        self.still_granted(agent, asked)
    }

    pub(crate) fn still_granted(&self, agent: &AgentRef, mut asked: Asked) -> Result<Asked> {
        if asked.state != RequestState::Granted {
            return Ok(asked);
        }
        let effective = self.effective()?;
        let now = now_ms();
        let covered = self.with_store(|store| {
            Ok(self.covered(store, &effective, agent, &asked.items, &[], now))
        })?;
        match covered {
            Some(cover) => asked.granted = Some(cover.granted()),
            None => {
                asked.state = RequestState::Expired;
                asked.granted = None;
            }
        }
        Ok(asked)
    }

    /// What covers a read now, its once grants claimed together in the same store edit,
    /// before any provider call, so two calls at once never both read by one.
    pub(crate) fn claim(&self, agent: &AgentRef, items: &[Resolved]) -> Result<Cover> {
        let effective = self.effective()?;
        let now = now_ms();
        let claimed = self.with_store(|store| {
            let cover = self.covered(store, &effective, agent, items, &[], now);
            if let Some(cover) = &cover {
                store.claim(&cover.once)?;
            }
            Ok(cover)
        })?;
        claimed.ok_or_else(|| error(ErrorCode::Expired, ""))
    }

    /// What covers a read that claimed `once` when it is made again: all of those, and
    /// what covers its other items, must stand still.
    fn reclaim(&self, agent: &AgentRef, items: &[Resolved], once: &[String]) -> Result<Cover> {
        let effective = self.effective()?;
        let now = now_ms();
        let covered = self.with_store(|store| {
            Ok(self
                .covered(store, &effective, agent, items, once, now)
                .filter(|_| store.still_claimed(once, now)))
        })?;
        let Cover { by, .. } = covered.ok_or_else(|| error(ErrorCode::Expired, ""))?;
        // Still claimed, though a newer grant may cover an item of theirs by now.
        let once = once.to_vec();
        Ok(Cover { by, once })
    }

    /// How the owner's terminal reads: at once in a vault agents see; with
    /// `any_vault` in any other; else after a card the owner decides (owner
    /// decision on review finding 5, 2026-11-18).
    pub(crate) fn owner_grant(
        &self,
        ask: &Ask,
        stop: &AtomicBool,
    ) -> Result<(Vec<Resolved>, GrantedBy)> {
        let wait = Duration::from_millis(ask.wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS));
        let until = Instant::now() + wait;
        let mut asked = if let Some(id) = &ask.request {
            let open = self.own_request(id, |requester| *requester == Actor::Owner)?;
            same_references(&ask.references, &open)?;
            self.await_decision(open, until, stop)
        } else {
            let items = self.resolve(&ask.references, None, &Asker::of(&Who::Owner), stop)?;
            let effective = self.effective()?;
            let sight = Sight::of(&effective, &Who::Owner, &*self.providers);
            let hidden = items.iter().any(|resolved| {
                !sight.item(
                    resolved.scheme(),
                    &resolved.described.item.vault,
                    &resolved.described.item.id,
                )
            });
            if !hidden {
                return Ok((items, GrantedBy::Owner));
            }
            if ask.any_vault {
                return Ok((items, GrantedBy::AnyVault));
            }
            let open =
                self.open_request(Actor::Owner, items, ask, vec![Scope::Once], "Your terminal")?;
            self.await_decision(open, until, stop)
        };
        // The owner's card allows one read.
        if asked.state == RequestState::Granted
            && !asked
                .request
                .as_deref()
                .is_some_and(|id| self.requests.use_once(id))
        {
            asked.state = RequestState::Expired;
        }
        match asked.state {
            RequestState::Granted => Ok((asked.items, GrantedBy::Owner)),
            RequestState::Pending => Err(error(
                ErrorCode::Pending,
                &format!("request {}", asked.request.unwrap_or_default()),
            )),
            RequestState::Denied => Err(error(ErrorCode::Denied, "")),
            RequestState::Expired => Err(error(ErrorCode::Expired, "")),
        }
    }

    /// `secret_reveal`: the owner's at once; an agent's once granted. The
    /// values are in the answer alone.
    #[cfg(test)]
    pub(crate) fn reveal(
        &self,
        who: &Who,
        ask: &Ask,
        stop: &AtomicBool,
    ) -> Result<(Vec<RevealedValue>, GrantedBy)> {
        self.reveal_for(who, ask, None, stop)
    }

    /// Whether a process in systemd user unit (macOS: launchd job) `unit`
    /// may call `secret_fill`: `[secrets] fillers` names it, as confirmed.
    pub fn filler(&self, unit: &str) -> bool {
        self.effective()
            .is_ok_and(|policy| policy.fillers.iter().any(|known| known == unit))
    }

    /// The fillers `[secrets] fillers` names, as confirmed.
    pub fn fillers(&self) -> Vec<String> {
        self.effective()
            .map(|policy| policy.fillers.clone())
            .unwrap_or_default()
    }

    /// A signed token naming the process key of the agent that asks
    /// (`secret_caller`).
    pub(crate) fn caller_token(&self, process_key: &str) -> Result<String> {
        caller::token(&self.dir, process_key)
    }

    /// The process key a caller token names, if this worker signed it.
    pub fn caller_process(&self, token: &str) -> Option<String> {
        caller::process_key(&self.dir, token)
    }

    /// `secret_fill`: one value for a filler to type into the page at
    /// `fill.origin` for `agent`, once that page is on a site the item lists
    /// and the agent's grants, YOLO, or the owner allow the read. Checked
    /// before any card, so the owner is never asked for a look-alike page.
    pub(crate) fn fill(
        &self,
        agent: &AgentRef,
        fill: &Fill,
        stop: &AtomicBool,
    ) -> Result<(SecretValue, GrantedBy)> {
        let shown = origin::shown(&fill.origin)
            .ok_or_else(|| error(ErrorCode::Origin, "the page has no web origin"))?;
        let reference = match (&fill.reference, &fill.ask) {
            (Some(reference), None) => reference.clone(),
            (None, Some(label)) => {
                let value = self.ask_value(
                    agent,
                    &asks::AskValue {
                        label: label.clone(),
                        reason: fill.reason.clone(),
                        command: vec![FILL_PROGRAM.to_owned(), shown.clone()],
                        wait_ms: fill.wait_ms,
                        request: fill.request.clone(),
                        origin: Some(shown),
                    },
                    stop,
                )?;
                return Ok((value, GrantedBy::Owner));
            }
            _ => bail!("A fill names either reference or ask"),
        };
        let who = Who::Agent(agent.clone());
        let ask = Ask {
            references: vec![reference],
            reason: fill.reason.clone(),
            command: vec![FILL_PROGRAM.to_owned(), shown.clone()],
            wait_ms: fill.wait_ms,
            request: fill.request.clone(),
            any_vault: false,
        };
        let effective = self.effective()?;
        let items = self.resolve(
            &ask.references,
            Some(&Sight::of(&effective, &who, &*self.providers)),
            &Asker::of(&who),
            stop,
        )?;
        let resolved = items
            .first()
            .ok_or_else(|| error(ErrorCode::NotFound, ""))?;
        let item = &resolved.described.item;
        let urls = self.providers.urls(
            resolved.scheme(),
            &UrlsArgs {
                vault: item.vault.id.clone(),
                item: item.id.clone(),
                reason: format!("Vendetta: check {shown} before filling"),
            },
            &Asker::of(&who),
            stop,
        )?;
        if !origin::matches(&fill.origin, &urls) {
            self.with_store(|store| {
                let mut entry = Self::entry(
                    AuditAction::Reveal,
                    Actor::Agent(agent.clone()),
                    ErrorCode::Origin.as_str(),
                );
                entry.items = audit_items(&items);
                entry.program = Some(FILL_PROGRAM.to_owned());
                entry.origin = Some(shown.clone());
                self.audit(store, entry);
                Ok(())
            })?;
            self.changed(&[Changed::Audit]);
            return Err(error(
                ErrorCode::Origin,
                "the page is not on a site the item lists",
            ));
        }
        let (mut values, granted) = self.reveal_for(&who, &ask, Some(&shown), stop)?;
        let value = values
            .pop()
            .ok_or_else(|| error(ErrorCode::NotFound, ""))?
            .value;
        Ok((value, granted))
    }

    /// As [`Self::reveal`], audited with a fill's page origin.
    pub(crate) fn reveal_for(
        &self,
        who: &Who,
        ask: &Ask,
        origin: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<(Vec<RevealedValue>, GrantedBy)> {
        let mut revealing = self.revealing(who, ask, origin, stop)?;
        let read = revealing.read(stop)?;
        revealing.used("ok");
        Ok(read)
    }

    /// [`Self::reveal_for`] up to the owner's word: nothing is read yet.
    pub(crate) fn revealing(
        &self,
        who: &Who,
        ask: &Ask,
        origin: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Revealing<'_>> {
        let reason = ask
            .reason
            .as_deref()
            .map(|reason| cut(reason, MAX_REASON))
            .filter(|reason| !reason.is_empty());
        let program = ask.command.first().and_then(|program| {
            std::path::Path::new(program)
                .file_name()
                .map(|name| cut(&name.to_string_lossy(), 64))
        });
        let (request, items, granted) = match who {
            Who::Owner => {
                let (items, granted) = self.owner_grant(ask, stop)?;
                (None, items, Some(granted))
            }
            Who::Agent(agent) => {
                let asked = self.ask(agent, ask, stop)?;
                match asked.state {
                    RequestState::Granted => {}
                    RequestState::Pending => {
                        return Err(error(
                            ErrorCode::Pending,
                            &format!("request {}", asked.request.unwrap_or_default()),
                        ));
                    }
                    RequestState::Denied => return Err(error(ErrorCode::Denied, "")),
                    RequestState::Expired => return Err(error(ErrorCode::Expired, "")),
                }
                (asked.request, asked.items, None)
            }
            Who::Plugin { .. } => bail!("owner_only: secret_reveal is not for plugins"),
        };
        Ok(Revealing {
            secrets: self,
            who: who.clone(),
            request,
            items,
            reason,
            program,
            origin: origin.map(str::to_owned),
            granted,
            by: Vec::new(),
            also: Vec::new(),
            once: Vec::new(),
            out: false,
            read: false,
            sent: false,
        })
    }
}

/// What lets a read through: what covers each of its items, in their order, and the once
/// grants it uses up.
pub(crate) struct Cover {
    by: Vec<GrantedBy>,
    once: Vec<String>,
}

impl Cover {
    /// Every grant the read relies on, once each.
    fn grants(&self) -> Vec<String> {
        let mut grants: Vec<String> = Vec::new();
        let covering = self.by.iter().filter_map(|by| match by {
            GrantedBy::Grant { grant } => Some(grant),
            _ => None,
        });
        for id in covering.chain(&self.once) {
            if !grants.contains(id) {
                grants.push(id.clone());
            }
        }
        grants
    }

    /// What let the read through in one word: its first grant, else an allow entry, else
    /// YOLO.
    fn granted(&self) -> GrantedBy {
        match self.grants().into_iter().next() {
            Some(grant) => GrantedBy::grant(grant),
            None if self.by.contains(&GrantedBy::Allow) => GrantedBy::Allow,
            None => GrantedBy::Yolo,
        }
    }
}

/// Whether one of `grant`'s items is `resolved`.
fn gives(grant: &Grant, resolved: &Resolved) -> bool {
    let Described { item, field } = &resolved.described;
    grant.items.iter().any(|granted| {
        granted.scheme == resolved.scheme()
            && granted.vault_id == item.vault.id
            && granted.item_id.as_deref() == Some(item.id.as_str())
            && granted.field.as_deref().is_none_or(|named| named == field)
    })
}

/// Those of the `once` grants that together give `items`, none of them for nothing;
/// `None` when an item is given by none.
fn fewest<'a>(once: &[&'a Grant], items: &[&Resolved]) -> Option<Vec<&'a Grant>> {
    let mut left = items.to_vec();
    let mut chosen: Vec<&'a Grant> = Vec::new();
    while !left.is_empty() {
        // The one giving most of what is left; among equals the one with least besides.
        let (_, best) = once
            .iter()
            .map(|grant| {
                (
                    left.iter().filter(|item| gives(grant, item)).count(),
                    *grant,
                )
            })
            .filter(|(count, _)| *count > 0)
            .min_by_key(|(count, grant)| (Reverse(*count), grant.items.len()))?;
        left.retain(|item| !gives(best, item));
        chosen.push(best);
    }
    // Those chosen later may give all that an earlier one was chosen for.
    let mut at = 0;
    while at < chosen.len() {
        let one = chosen.remove(at);
        if !items
            .iter()
            .all(|item| chosen.iter().any(|grant| gives(grant, item)))
        {
            chosen.insert(at, one);
            at += 1;
        }
    }
    Some(chosen)
}

/// A read that is granted, its values in their provider until a call can have them.
pub(crate) struct Revealing<'a> {
    secrets: &'a Secrets,
    who: Who,
    request: Option<String>,
    items: Vec<Resolved>,
    reason: Option<String>,
    program: Option<String>,
    origin: Option<String>,
    /// What let it through; an agent's is claimed for each try.
    granted: Option<GrantedBy>,
    /// What covers each of an agent's items, for its provider.
    by: Vec<GrantedBy>,
    /// The grants relied on beside the one in `granted`, for the audit alone.
    also: Vec<String>,
    /// The once grants this try claimed.
    once: Vec<String>,
    /// The values are on their way.
    out: bool,
    /// They were read, and no audit entry says so yet.
    read: bool,
    /// Audited as sent, once.
    sent: bool,
}

impl Revealing<'_> {
    pub(crate) fn answer(&mut self, stop: &AtomicBool) -> Result<serde_json::Value> {
        let (values, granted) = self.read(stop)?;
        Ok(serde_json::to_value(
            vendetta_protocol::secrets::SecretRevealAnswer { values, granted },
        )?)
    }

    fn read(&mut self, stop: &AtomicBool) -> Result<(Vec<RevealedValue>, GrantedBy)> {
        if let Who::Agent(agent) = &self.who {
            // A try that may have arrived keeps its once grants: nobody else reads by them.
            let claimed = if self.once.is_empty() {
                self.secrets.claim(agent, &self.items)
            } else {
                self.secrets.reclaim(agent, &self.items, &self.once)
            };
            match claimed {
                Ok(cover) => {
                    self.granted = Some(cover.granted());
                    self.also = cover.grants().into_iter().skip(1).collect();
                    (self.by, self.once) = (cover.by, cover.once);
                }
                Err(failed) => {
                    // Read before, and nothing says yet what became of it.
                    if self.read {
                        self.refused(ErrorCode::Expired);
                    }
                    return Err(failed);
                }
            }
        }
        let granted = self
            .granted
            .clone()
            .ok_or_else(|| error(ErrorCode::Expired, ""))?;
        let mut values = Vec::new();
        for (at, resolved) in self.items.iter().enumerate() {
            let item = &resolved.described.item;
            let by = self.by.get(at).unwrap_or(&granted).clone();
            let read = self.secrets.providers.reveal(
                resolved.scheme(),
                &RevealArgs {
                    vault: item.vault.id.clone(),
                    item: item.id.clone(),
                    field: resolved.described.field.clone(),
                    reason: self.reason.clone().unwrap_or_else(|| "Vendetta".to_owned()),
                },
                &Asker::of(&self.who).granted(Some(by), self.program.clone()),
                stop,
            );
            match read {
                Ok(value) => values.push(RevealedValue {
                    reference: resolved.reference.clone(),
                    value,
                }),
                Err(failed) => {
                    let code = ErrorCode::of(&format!("{failed:#}")).unwrap_or(ErrorCode::Failed);
                    self.refused(code);
                    return Err(failed);
                }
            }
        }
        (self.out, self.read) = (true, true);
        Ok((values, granted))
    }

    /// Audited before the values leave for a caller that may miss them, once.
    pub(crate) fn sending(&mut self) {
        if !std::mem::replace(&mut self.sent, true) {
            self.audit(SENT);
        }
    }

    /// Its once grants are the agent's again, until they would have ended.
    pub(crate) fn back(&mut self) {
        self.out = false;
        self.unclaim(false);
    }

    /// The values are handed over as `outcome` says.
    pub(crate) fn used(&mut self, outcome: &str) {
        if self.out {
            self.close(outcome);
        }
    }

    fn unclaim(&mut self, used: bool) {
        let once = std::mem::take(&mut self.once);
        if once.is_empty() {
            return;
        }
        let ended = self.secrets.with_store(|store| store.unclaim(&once, used));
        if let Err(error) = ended {
            eprintln!("Secrets: a read by once grants ended: {error:#}");
        }
        self.secrets.changed(&[Changed::Grants]);
    }

    /// A try was refused with `code`: not all there is to say while an earlier one may
    /// have arrived. When none did, nobody has a value, and the once grants are the
    /// agent's again.
    fn refused(&mut self, code: ErrorCode) {
        let code = if self.out {
            ErrorCode::Failed
        } else {
            self.unclaim(false);
            code
        };
        self.close(code.as_str());
    }

    /// The once grants still claimed are used, and the read audited as `outcome`.
    fn close(&mut self, outcome: &str) {
        (self.out, self.read) = (false, false);
        self.unclaim(true);
        self.audit(outcome);
        if self.who == Who::Owner {
            self.alert(outcome == "ok");
        }
    }

    fn audit(&self, outcome: &str) {
        let _ = self.secrets.with_store(|store| {
            let mut entry = Secrets::entry(AuditAction::Reveal, actor_of(&self.who), outcome);
            entry.items = audit_items(&self.items);
            entry.granted.clone_from(&self.granted);
            entry.also.clone_from(&self.also);
            entry.program.clone_from(&self.program);
            entry.origin.clone_from(&self.origin);
            entry.reason.clone_from(&self.reason);
            self.secrets.audit(store, entry);
            Ok(())
        });
        self.secrets.changed(&[Changed::Audit]);
    }

    pub(crate) fn missed(mut self) {
        // The provider was asked, though nobody got the values.
        if self.read {
            self.close(ErrorCode::Failed.as_str());
        }
        if let Some(request) = &self.request {
            self.secrets.unheard(request);
        }
    }

    fn alert(&self, done: bool) {
        let what: Vec<String> = self
            .items
            .iter()
            .map(|resolved| {
                format!(
                    "{} ({})",
                    resolved.described.item.title, resolved.described.item.vault.name
                )
            })
            .collect();
        let text = format!(
            "Your terminal read {}{}{}",
            what.join(", "),
            self.program
                .as_ref()
                .map(|p| format!(" for {p}"))
                .unwrap_or_default(),
            if done { "" } else { ", which failed" }
        );
        self.secrets.alert("Vendetta secrets", &cut(&text, 280));
    }
}

impl Drop for Revealing<'_> {
    fn drop(&mut self) {
        self.back();
    }
}

/// A call that picks up a request names the references the owner decided on, in any
/// order: the answer is the request's items, so another reference would get another's
/// value. The field defaults as a reference reads.
pub(crate) fn same_references(references: &[SecretRef], open: &Open) -> Result<()> {
    let key = |reference: &SecretRef| {
        (
            reference.scheme().to_owned(),
            reference.vault().to_owned(),
            reference.item().to_owned(),
            reference.field_or_default().to_owned(),
        )
    };
    let mut asked: Vec<_> = references.iter().map(key).collect();
    let mut decided: Vec<_> = open.items.iter().map(|item| key(&item.reference)).collect();
    for keys in [&mut asked, &mut decided] {
        keys.sort_unstable();
        keys.dedup();
    }
    if asked != decided {
        return Err(error(
            ErrorCode::NotFound,
            &format!(
                "request {} was for other references; name the same ones, or ask anew",
                open.request.id
            ),
        ));
    }
    Ok(())
}
