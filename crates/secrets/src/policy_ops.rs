//! Policy views, provider trust, owner config confirmation, and plugin config value reads.

use crate::requests::Open;
use crate::sight::{Asker, Context};
use crate::{
    ADMIN_PLUGIN, COORDINATOR_PLUGIN, DECLARED_PATH, Hosted, Secrets, Who, actor_of, audit_item,
    error, methods, policy, store,
};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vendetta_protocol::{
    now_ms,
    secrets::{
        Access, Actor, AuditAction, AuditEntry, Changed, ConfigReference, ConfirmSubject,
        ConfirmTarget, ErrorCode, GrantedBy, PluginReference, Policy, PolicyView, ProviderClaim,
        RevealArgs, Scope, SecretRef, SecretRequest, SecretValue, UNTIL_DECIDED_MS,
        raised_request_id,
    },
};

/// What [`Secrets::config_readable`] found of a config reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable {
    Yes,
    /// The owner has not confirmed it, or its provider.
    NotConfirmed,
    /// No password manager here serves its scheme.
    NoProvider,
    /// The password manager here holds no such item or field.
    NoItem,
    /// Nothing says yet: a provider starting, asleep, locked or not answering.
    Unknown,
}

/// `current` to confirm: an error while any layer can't be read.
fn whole(current: policy::FromConfig) -> Result<policy::FromConfig> {
    if let Some(problem) = &current.problem {
        anyhow::bail!("{problem}");
    }
    Ok(current)
}

impl Secrets {
    pub(crate) fn policy_view(&self) -> Result<PolicyView> {
        // An unreadable config grants nothing of its own, and nothing of it waits.
        let read = self.read().ok();
        let readable = (read.as_ref()).is_some_and(|(current, _)| current.problem.is_none());
        let (current, told) = read.unwrap_or_default();
        let claims = self.claims_told(&current, &told);
        self.with_store(|store| {
            Ok(PolicyView {
                config: policy::tightened(&current.policy, &store.confirmed.policy),
                app: store.app.clone(),
                effective: policy::merged(
                    &policy::tightened(&current.policy, &store.confirmed.policy),
                    &store.app,
                ),
                config_pending: readable
                    .then(|| policy::pending(&current, &store.confirmed, &claims))
                    .flatten(),
            })
        })
    }

    /// Each provider serving now, with the command its table runs.
    pub(crate) fn claims(&self, current: &policy::FromConfig) -> Vec<ProviderClaim> {
        self.providers
            .served()
            .into_iter()
            .map(|(scheme, plugin)| ProviderClaim {
                command: current.command(&plugin),
                scheme,
                plugin,
            })
            .collect()
    }

    /// Those serving now, and those that wait for the owner and served last: a
    /// provider starting again is no other question.
    fn claims_told(&self, current: &policy::FromConfig, told: &store::Told) -> Vec<ProviderClaim> {
        let mut claims = self.claims(current);
        for claim in &told.providers {
            if !claims.contains(claim) {
                claims.push(claim.clone());
            }
        }
        claims.sort_by(|a, b| (&a.scheme, &a.plugin).cmp(&(&b.scheme, &b.plugin)));
        claims
    }

    /// The providers trusted now, by scheme and plugin: Vendetta's own as
    /// shipped, and those the owner confirmed, by the command each was started
    /// with and the one the config names, where that can be read. An impostor
    /// serving a scheme first is never called with a reference or a value.
    pub fn trusted_providers(&self) -> Vec<(String, String)> {
        self.trusted_for(&Asker::default())
    }

    /// As [`Self::trusted_providers`], with the admin's provider as it
    /// serves `asker` on a person's worker.
    pub(crate) fn trusted_for(&self, asker: &Asker) -> Vec<(String, String)> {
        let current = self.current().ok();
        let claims = self.claims(current.as_ref().unwrap_or(&Default::default()));
        let confirmed = self.confirmed_providers();
        let mut trusted: Vec<(String, String)> = claims
            .into_iter()
            .filter(|claim| {
                let started = self.providers.started(&claim.scheme, &claim.plugin);
                let trusted = started.iter().all(|command| {
                    let command = command.clone();
                    let started = ProviderClaim {
                        command,
                        ..claim.clone()
                    };
                    policy::provider_trusted(&started, &confirmed)
                });
                // Not known is not trusted, as shipped or otherwise.
                !started.is_empty()
                    && trusted
                    && current.as_ref().is_none_or(|current| {
                        // With a layer left out, the config may name only part of the command.
                        let part = |command: &Vec<String>| {
                            claim.command.iter().all(|word| command.contains(word))
                        };
                        policy::provider_trusted(claim, &confirmed)
                            || current.problem.is_some() && started.iter().any(part)
                    })
            })
            .map(|claim| (claim.scheme, claim.plugin))
            .collect();
        // The admin's, on a person's worker: their link is the trust.
        for scheme in self.providers.admin_schemes(asker.project.as_deref()) {
            if !trusted.iter().any(|(served, _)| *served == scheme) {
                trusted.push((scheme, ADMIN_PLUGIN.into()));
            }
        }
        trusted
    }

    fn confirmed_providers(&self) -> Vec<ProviderClaim> {
        self.with_store(|store| Ok(store.confirmed.providers.clone()))
            .unwrap_or_default()
    }

    /// Refuses a scheme no trusted provider serves now.
    pub(crate) fn trusted(&self, scheme: &str, asker: &Asker) -> Result<()> {
        if self
            .trusted_for(asker)
            .iter()
            .any(|(served, _)| served == scheme)
        {
            return Ok(());
        }
        if self
            .providers
            .served()
            .iter()
            .any(|(served, _)| served == scheme)
        {
            let confirmed = self.confirmed_providers();
            let waits = self.confirmable().is_ok_and(|current| {
                (self.claims(&current).iter()).any(|claim| {
                    claim.scheme == scheme && !policy::provider_trusted(claim, &confirmed)
                })
            });
            let why = if waits {
                "waits for the owner's `vendetta secret confirm`"
            } else {
                "is not known to run what the config names; see `vendetta config check`"
            };
            return Err(error(
                ErrorCode::Unavailable,
                &format!("the provider of {scheme} {why}"),
            ));
        }
        Err(error(
            ErrorCode::Unavailable,
            &format!("no plugin serves secrets-{scheme}"),
        ))
    }

    /// Whether messaging plugin `platform` shows and decides approval cards:
    /// off in config, as confirmed (`FromConfig::policy`), or the apps' part
    /// wins. A coordinator's is the platform it is for. An error, not off,
    /// while the stored policy can't be read.
    pub(crate) fn approvals_on(&self, platform: &str) -> Result<bool> {
        let platform = platform
            .strip_prefix(crate::COORDINATOR_PLUGIN)
            .unwrap_or(platform);
        Ok(policy::approvals_on(&self.effective()?, platform))
    }

    /// Keeps each platform config turns off as confirmed off: off applies with
    /// no question, and on again then waits for the owner. One that can't be
    /// saved holds in memory, and each check tries again.
    fn keep_approvals_off(&self) -> Result<()> {
        let current = self.current()?;
        self.with_store(|store| {
            let before = store.confirmed.policy.approvals.clone();
            let off = (current.policy.approvals.into_iter()).filter(|(_, on)| !on);
            store.confirmed.policy.approvals.extend(off);
            let failed = store.confirmed_unsaved;
            if store.confirmed.policy.approvals == before && !failed {
                return Ok(());
            }
            if let Err(error) = store.save_confirmed()
                && !failed
            {
                eprintln!("Secrets: a platform's cards are off, but not saved yet: {error:#}");
            }
            Ok(())
        })
    }

    /// `secret_approvals_confirmed`: the coordinator's plugins in `off` stay
    /// off until the owner confirms they show cards again, each with the id of
    /// its off, so a yes to an earlier one is none to this. They replace those
    /// told before. Which of them the owner confirmed.
    pub(crate) fn coordinator_approvals_confirmed(
        &self,
        off: BTreeMap<String, String>,
    ) -> Result<Vec<String>> {
        let named = |name: &str| format!("{COORDINATOR_PLUGIN}{name}");
        let told: BTreeMap<String, String> = (off.iter())
            .map(|(name, id)| (named(name), id.clone()))
            .collect();
        let (confirmed, changed) = self.with_store(|store| {
            let changed = store.confirmed.coordinator_off != told;
            if changed {
                let known = std::mem::replace(&mut store.confirmed.coordinator_off, told.clone());
                let approvals = &mut store.confirmed.policy.approvals;
                approvals.retain(|name, _| {
                    !name.starts_with(COORDINATOR_PLUGIN) || told.contains_key(name)
                });
                for (name, id) in &told {
                    if known.get(name) != Some(id) {
                        approvals.insert(name.clone(), false);
                    }
                }
                store.save_confirmed()?;
            }
            let on = |name: &&String| policy::approvals_on(&store.confirmed.policy, &named(name));
            Ok((off.keys().filter(on).cloned().collect(), changed))
        })?;
        if changed {
            self.changed(&[Changed::Policy]);
            self.check_pending();
        }
        Ok(confirmed)
    }

    pub(crate) fn effective(&self) -> Result<Policy> {
        Ok(self.policy_view()?.effective)
    }

    /// Keeps the worker's own card for changed config secrets and alerts once
    /// per question, persisted across restarts. The worker checks before it
    /// serves its first client, who would else miss a card still open.
    pub fn check_pending(&self) {
        self.check_pending_secrets();
        self.check_owner_agents();
    }

    /// Keeps what others told the worker for its next start.
    fn keep_told(&self) -> Result<()> {
        let (current, mut told) = self.read()?;
        if current.problem.is_some() {
            return Ok(());
        }
        let serving = self.claims(&current);
        told.providers = self.claims_told(&current, &told);
        self.with_store(|store| {
            let waits = |claim: &ProviderClaim| {
                !policy::provider_trusted(claim, &store.confirmed.providers)
            };
            told.providers.retain(waits);
            let mut served = self.served.lock().unwrap();
            served.retain(|(claim, _)| told.providers.contains(claim) && !serving.contains(claim));
            let now = Instant::now();
            served.extend(serving.into_iter().filter(waits).map(|claim| (claim, now)));
            drop(served);
            let before = store.pending.clone();
            let mut silent = std::mem::take(&mut store.pending.silent);
            if let Some(before) = store.pending.told.take() {
                silent.coordinator = before.coordinator.or(silent.coordinator);
                silent.declared.extend(before.declared);
                silent.providers.extend(before.providers);
            }
            // Only what waits, and neither told again nor out of the config.
            let confirmed = &store.confirmed;
            let waiting = |references: &mut Vec<ConfigReference>| {
                references.retain(|found| !policy::confirmed_at(confirmed, found));
                !references.is_empty()
            };
            silent.coordinator = silent
                .coordinator
                .filter(|_| told.coordinator.is_none())
                .and_then(|mut found| waiting(&mut found).then_some(found));
            silent.declared.retain(|plugin, references| {
                let command = current.command(plugin);
                references.retain(|found| found.command == command);
                !told.declared.contains_key(plugin) && waiting(references)
            });
            silent.providers.retain(|claim| {
                !told.providers.contains(claim)
                    && claim.command == current.command(&claim.plugin)
                    && !policy::provider_trusted(claim, &confirmed.providers)
            });
            store.pending.silent = silent;
            store.pending.told = Some(told);
            if store.pending == before {
                return Ok(());
            }
            store.save_pending()
        })
    }

    fn check_pending_secrets(&self) {
        // A decision under way is looked at the next time.
        let Ok(_deciding) = self.deciding.try_lock() else {
            return;
        };
        let _ = self.keep_approvals_off();
        let Ok(waiting) = self.confirm_waiting(ConfirmSubject::Secrets) else {
            return;
        };
        let hash = waiting.as_ref().map(|(hash, _)| hash.clone());
        let same = |kept: &Option<String>| {
            kept.as_deref()
                .zip(waiting.as_ref())
                .is_some_and(|(kept, (hash, changes))| {
                    crate::asks::same_question(kept, hash, changes)
                })
        };
        // A question kept without what others told: they tell it again first.
        let half = self.with_store(|store| {
            let pending = &store.pending;
            Ok(pending.told.is_none()
                && (pending.alerted.is_some() || pending.denied.is_some())
                && !same(&pending.alerted)
                && !same(&pending.denied))
        });
        if half.unwrap_or(false) && self.started.elapsed() < self.late {
            return;
        }
        let _ = self.keep_told();
        self.end_stale_confirmations(ConfirmSubject::Secrets, hash.as_deref());
        let policy_changed = {
            let mut alerted = self.alerted.lock().unwrap();
            let changed = *alerted != hash;
            if changed {
                alerted.clone_from(&hash);
            }
            changed
        };
        if policy_changed {
            self.changed(&[Changed::Policy]);
        }
        let (was_alerted, was_denied) = self
            .with_store(|store| {
                let mut dirty = false;
                let was_denied = same(&store.pending.denied);
                let was_alerted = same(&store.pending.alerted);
                if !store.pending.silent.is_empty() {
                    if hash.is_none() {
                        return Ok((false, false));
                    }
                    store.pending.silent = store::Told::default();
                    dirty = true;
                }
                if store.pending.denied.is_some() && !was_denied {
                    store.pending.denied = None;
                    dirty = true;
                }
                if hash.is_none() && store.pending.alerted.is_some() {
                    store.pending.alerted = None;
                    dirty = true;
                }
                if dirty {
                    let _ = store.save_pending();
                }
                Ok((was_alerted, was_denied))
            })
            .unwrap_or((false, false));
        let Some((hash, changes)) = waiting else {
            return;
        };
        if was_denied {
            return;
        }
        let now = now_ms();
        let subject = ConfirmSubject::Secrets;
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
                title: subject.title().to_owned(),
                hash: hash.clone(),
                changes,
            }),
            reason: None,
            command: None,
            scopes: vec![Scope::Once],
        }));
        if raised {
            let _ = self.with_store(|store| {
                let mut entry = Self::entry(AuditAction::Request, requester, "pending");
                entry.access = Some(Access::Confirm);
                self.audit(store, entry);
                Ok(())
            });
            self.changed(&[Changed::Requests, Changed::Audit]);
        }
        if !was_alerted {
            // The coordinator's app shows no card while its own wait.
            let coordinators_app = format!("{COORDINATOR_PLUGIN}app");
            let in_an_app = self.owner_agents().is_ok_and(|agents| agents.in_an_app())
                && self.effective().is_ok_and(|policy| {
                    ["app", &coordinators_app]
                        .iter()
                        .all(|app| policy::approvals_on(&policy, app))
                });
            let delivered = in_an_app
                || {
                    let tell = self.tell.lock().unwrap().clone();
                    if let Some(tell) = tell {
                        let worker = self
                            .owner_agents()
                            .map(|agents| agents.worker())
                            .unwrap_or_else(|_| vendetta_protocol_rt::programs::host_name());
                        tell(&format!(
                            "{worker} asks you to confirm config's secrets: see it with `vendetta secret confirm` in a terminal, or in the Vendetta app"
                        ));
                        true
                    } else {
                        let alert = self.alert.lock().unwrap().clone();
                        if let Some(alert) = alert {
                            alert(
                                "Vendetta secrets",
                                "The config's secrets changed; confirm with `vendetta secret confirm`",
                            );
                            true
                        } else {
                            false
                        }
                    }
                };
            if delivered {
                let _ = self.with_store(|store| {
                    store.pending.alerted = Some(hash.clone());
                    store.save_pending()
                });
            }
        }
    }

    /// `secret_policy_set`: replaces the apps' part.
    pub(crate) fn set_app_policy(&self, who: &Who, policy: Policy) -> Result<()> {
        self.edit_app_policy(who, |app| {
            *app = policy;
            Ok(())
        })
        .map(drop)
    }

    /// Changes the apps' part in place under the store's lock, so two
    /// devices' changes never clobber each other: the owner's terminal or
    /// the app plugin, as `secret_policy_set` allows. The new part.
    pub(crate) fn edit_app_policy(
        &self,
        who: &Who,
        edit: impl FnOnce(&mut Policy) -> Result<()>,
    ) -> Result<Policy> {
        methods::may_set_policy(self, who)?;
        let actor = actor_of(who);
        let policy = self.with_store(|store| {
            let mut policy = store.app.clone();
            edit(&mut policy)?;
            // A policy that reads back differently is never stored.
            let text = serde_json::to_value(&policy)?;
            ensure!(
                serde_json::from_value::<Policy>(text)? == policy,
                "Invalid policy"
            );
            store.app = policy.clone();
            store.save_app()?;
            self.audit(store, Self::entry(AuditAction::Policy, actor, "ok"));
            Ok(policy)
        })?;
        self.changed(&[Changed::Policy, Changed::Audit]);
        Ok(policy)
    }

    /// Appends an audit entry (its `seq` and, when zero, `at_ms` assigned)
    /// and tells subscribers: for callers outside this module, such as a
    /// person's use of the admin's vaults.
    pub fn record(&self, mut entry: AuditEntry) -> Result<u64> {
        if entry.at_ms == 0 {
            entry.at_ms = now_ms();
        }
        let seq = self.with_store(|store| store.audit(entry))?;
        self.changed(&[Changed::Audit]);
        Ok(seq)
    }

    /// `secret_policy_confirm`: the owner confirms config's secrets as
    /// `hash` named them, settling any open Secrets confirm cards immediately.
    pub(crate) fn confirm(&self, who: &Who, hash: &str) -> Result<()> {
        self.confirm_without_settling(who, hash)?;
        self.end_stale_confirmations(ConfirmSubject::Secrets, None);
        Ok(())
    }

    pub(crate) fn confirm_without_settling(&self, who: &Who, hash: &str) -> Result<()> {
        let actor = actor_of(who);
        let (current, told) = self.read()?;
        let current = whole(current)?;
        let claims = self.claims_told(&current, &told);
        self.with_store(|store| {
            let pending = policy::pending(&current, &store.confirmed, &claims)
                .ok_or_else(|| anyhow::anyhow!("Nothing waits for confirmation"))?;
            let in_force = policy::tightened(&current.policy, &store.confirmed.policy);
            let changes = crate::asks::card_changes(&in_force, &pending);
            let card_hash = crate::asks::secrets_confirm_hash(&changes, &pending.hash);
            ensure!(
                pending.hash == hash
                    || (card_hash == hash && changes != [crate::asks::elsewhere()]),
                "changed: the config differs from what you reviewed; review it again"
            );
            // Providers confirmed before stay so while restarting.
            let mut providers = store.confirmed.providers.clone();
            for claim in claims {
                if !providers.contains(&claim) {
                    providers.push(claim);
                }
            }
            let mut references = current.references.clone();
            // While no coordinator plugin has told this worker its references,
            // those confirmed before stay so.
            if told.coordinator.is_none() {
                references.extend(
                    store
                        .confirmed
                        .references
                        .iter()
                        .filter(|found| found.plugin.starts_with(COORDINATOR_PLUGIN))
                        .cloned(),
                );
            }
            // What a plugin declared before this worker started stays confirmed
            // until that plugin declares again.
            references.extend(
                store
                    .confirmed
                    .references
                    .iter()
                    .filter(|found| {
                        found.path.first().map(String::as_str) == Some(DECLARED_PATH)
                            && !found.plugin.starts_with(COORDINATOR_PLUGIN)
                            && !told.declared.contains_key(&found.plugin)
                    })
                    .cloned(),
            );
            store.confirmed = store::Confirmed {
                policy: current.policy.clone(),
                references,
                providers,
                coordinator_off: store.confirmed.coordinator_off.clone(),
            };
            store.save_confirmed()?;
            if store.pending.alerted.is_some() || store.pending.denied.is_some() {
                store.pending.alerted = None;
                store.pending.denied = None;
                let _ = store.save_pending();
            }
            self.audit(store, Self::entry(AuditAction::Policy, actor, "ok"));
            Ok(())
        })?;
        *self.alerted.lock().unwrap() = None;
        self.changed(&[Changed::Policy, Changed::Audit]);
        Ok(())
    }

    /// Config's secrets as they read now: the worker's config file's, and the
    /// references its coordinator's `coordinator.toml` names.
    pub(crate) fn current(&self) -> Result<policy::FromConfig> {
        Ok(self.read()?.0)
    }

    /// [`Self::current`], and what others told that is in it: what they told
    /// this worker since it started, else what they told it before.
    fn read(&self) -> Result<(policy::FromConfig, store::Told)> {
        let mut current = (self.config)()?;
        current
            .references
            .retain(|found| !found.plugin.starts_with(COORDINATOR_PLUGIN));
        // Its plugins' cards are off as the coordinator tells
        // (`coordinator_approvals_confirmed`), never by this config.
        (current.policy.approvals).retain(|name, _| !name.starts_with(COORDINATOR_PLUGIN));
        let mut told = self
            .with_store(|store| Ok(store.pending.told.clone()))
            .ok()
            .flatten()
            .unwrap_or_default();
        let coordinator = self.coordinator.lock().unwrap().clone();
        if coordinator.is_some()
            || told.coordinator.is_some()
                && (self.owner_agents()).is_ok_and(|agents| agents.coordinator_told())
        {
            told.coordinator = coordinator;
        }
        (current.references).extend(told.coordinator.iter().flatten().cloned());
        // A plugin or provider that runs another command, or none, tells anew.
        let recent = |at: Instant| at.elapsed() < self.late;
        told.declared.retain(|plugin, references| {
            let command = current.command(plugin);
            recent(self.started) && references.iter().all(|found| found.command == command)
        });
        let served = self.served.lock().unwrap().clone();
        told.providers.retain(|claim| {
            let last = served.iter().find(|(known, _)| known == claim);
            recent(last.map_or(self.started, |(_, at)| *at))
                && claim.command == current.command(&claim.plugin)
        });
        // A plugin's declared references are bound to the command it runs
        // now, as its config's are: another command waits for the owner again.
        for (plugin, references) in self.declared.lock().unwrap().iter() {
            let bound = references
                .iter()
                .map(|found| ConfigReference {
                    command: current.command(&found.plugin),
                    ..found.clone()
                })
                .collect();
            told.declared.insert(plugin.clone(), bound);
        }
        (current.references).extend(told.declared.values().flatten().cloned());
        Ok((current, told))
    }

    /// [`Self::current`] to confirm: an error while any layer can't be read.
    pub(crate) fn confirmable(&self) -> Result<policy::FromConfig> {
        whole(self.current()?)
    }

    /// What plugin `plugin` declared it reads (`plugin_secret_references`),
    /// replacing what it declared before: the owner confirms each as config's
    /// (`path` `references/OWNER`).
    pub fn declare_plugin_references(&self, plugin: &str, references: Vec<PluginReference>) {
        let references: Vec<ConfigReference> = references
            .into_iter()
            .map(|found| ConfigReference {
                plugin: plugin.to_owned(),
                path: vec![DECLARED_PATH.to_owned(), found.owner],
                reference: found.reference,
                command: Vec::new(),
                new: false,
            })
            .collect();
        let mut declared = self.declared.lock().unwrap();
        if declared.get(plugin) == Some(&references) {
            return;
        }
        declared.insert(plugin.to_owned(), references);
        drop(declared);
        self.changed(&[Changed::Policy]);
    }

    /// `secret_confirmed`: whether the owner confirmed `reference` as a
    /// reference of plugin `name`'s (a coordinator's plugin as this worker names it).
    pub(crate) fn reference_confirmed(&self, name: &str, reference: &SecretRef) -> Result<bool> {
        let current = self.current()?;
        self.with_store(|store| {
            Ok(current
                .references
                .iter()
                .filter(|found| found.plugin == name && found.reference == *reference)
                .any(|found| policy::confirmed_at(&store.confirmed, found)))
        })
    }

    /// This worker as the host of a plugin's own secrets ([`plugin_api`]).
    pub(crate) fn hosted(&self) -> Hosted<'_> {
        Hosted(self)
    }

    /// The references the coordinator's `coordinator.toml` names, as a plugin it
    /// relays here told them (`relay:NAME`'s hello): each a `coordinator-NAME`
    /// plugin's. Reading one waits for the owner's confirmation as the
    /// worker's own config does.
    pub fn set_coordinator_references(&self, references: Vec<ConfigReference>) {
        let references: Vec<_> = references
            .into_iter()
            .filter(|found| found.plugin.starts_with(COORDINATOR_PLUGIN))
            .collect();
        let mut known = self.coordinator.lock().unwrap();
        if known.as_ref() == Some(&references) {
            return;
        }
        *known = Some(references);
        drop(known);
        self.changed(&[Changed::Policy]);
    }

    /// Whether `secret_config` could answer plugin `name`'s `reference` at
    /// `path` of its table, found out by name alone: it reads no value, raises
    /// no card and wakes no provider that sleeps.
    pub fn config_readable(
        &self,
        name: &str,
        path: &[String],
        reference: &SecretRef,
        stop: &AtomicBool,
    ) -> Readable {
        let Ok(current) = self.confirmable() else {
            return Readable::Unknown;
        };
        let Some(found) = current.references.iter().find(|found| {
            found.plugin == name && found.path == path && found.reference == *reference
        }) else {
            return Readable::Unknown;
        };
        match self.with_store(|store| Ok(policy::confirmed_at(&store.confirmed, found))) {
            Ok(true) => {}
            Ok(false) => return Readable::NotConfirmed,
            Err(_) => return Readable::Unknown,
        }
        let scheme = reference.scheme();
        // The coordinator's `local://` is the owner's: no plugin reads it.
        if self.providers.forwarded(scheme) {
            return Readable::NoProvider;
        }
        if self.trusted(scheme, &Asker::default()).is_err() {
            let claims = self.claims(&current);
            let mut claims = claims
                .iter()
                .filter(|claim| claim.scheme == scheme)
                .peekable();
            if claims.peek().is_some() {
                let confirmed = self.confirmed_providers();
                return if claims.any(|claim| !policy::provider_trusted(claim, &confirmed)) {
                    Readable::NotConfirmed
                } else {
                    Readable::Unknown
                };
            }
            // One that just started, restarts or crashed has not declared.
            let starting = self.started.elapsed() < self.late
                || (self.confirmed_providers().iter())
                    .any(|claim| claim.scheme == scheme && self.providers.enabled(&claim.plugin))
                || self.providers.plugin_provider(scheme) == crate::plugin_api::Provider::Starting;
            return if starting {
                Readable::Unknown
            } else {
                Readable::NoProvider
            };
        }
        if self.providers.asleep(scheme) {
            return Readable::Unknown;
        }
        match self
            .providers
            .describe(reference, Duration::ZERO, &Asker::default(), stop)
        {
            Ok(_) => Readable::Yes,
            Err(failed) => match ErrorCode::of(&format!("{failed:#}")) {
                Some(
                    ErrorCode::NotFound
                    | ErrorCode::NoField
                    | ErrorCode::Ambiguous
                    | ErrorCode::Denied,
                ) => Readable::NoItem,
                _ => Readable::Unknown,
            },
        }
    }

    /// `secret_config`: a value plugin `name`'s own table names at a path the
    /// owner confirmed it at.
    pub(crate) fn config_value(
        &self,
        name: &str,
        reference: &SecretRef,
        wait: Duration,
        stop: &AtomicBool,
    ) -> Result<SecretValue> {
        let current = self.current()?;
        let named: Vec<_> = current
            .references
            .iter()
            .filter(|found| found.plugin == name && found.reference == *reference)
            .collect();
        if named.is_empty() {
            return Err(error(
                ErrorCode::NotFound,
                &format!("[plugins.{name}] names no such secret"),
            ));
        }
        let confirmed = self.with_store(|store| {
            Ok(named
                .iter()
                .find(|found| policy::confirmed_at(&store.confirmed, found))
                .map(|found| found.path.clone()))
        })?;
        let Some(path) = confirmed else {
            self.check_pending();
            return Err(error(
                ErrorCode::Pending,
                "confirm the config's secrets with `vendetta secret confirm`",
            ));
        };
        let actor = Actor::Plugin {
            name: name.to_owned(),
            path: path.clone(),
        };
        let until = Instant::now() + wait;
        while !self
            .providers
            .served()
            .iter()
            .any(|(scheme, _)| scheme == reference.scheme())
            && Instant::now() < until
            && !stop.load(std::sync::atomic::Ordering::Acquire)
        {
            std::thread::sleep(Duration::from_millis(200));
        }
        let outcome = self
            .trusted(reference.scheme(), &Asker::default())
            .and_then(|()| {
                self.providers
                    .describe(reference, Duration::ZERO, &Asker::default(), stop)
            })
            .and_then(|described| {
                let value = self.providers.reveal(
                    reference.scheme(),
                    &RevealArgs {
                        vault: described.item.vault.id.clone(),
                        item: described.item.id.clone(),
                        field: described.field.clone(),
                        reason: format!("Vendetta config: plugins.{name}.{}", path.join(".")),
                    },
                    &Asker {
                        context: Context {
                            actor: Some(actor.clone()),
                            ..Default::default()
                        },
                        project: None,
                        quiet: false,
                    },
                    stop,
                )?;
                Ok((described, value))
            });
        let (code, items) = match &outcome {
            Ok((described, _)) => (
                "ok".to_owned(),
                vec![audit_item(reference.scheme(), described)],
            ),
            Err(failed) => (
                ErrorCode::of(&format!("{failed:#}"))
                    .unwrap_or(ErrorCode::Failed)
                    .as_str()
                    .to_owned(),
                Vec::new(),
            ),
        };
        self.with_store(|store| {
            let mut entry = Self::entry(AuditAction::Reveal, actor, &code);
            entry.items = items;
            entry.granted = Some(GrantedBy::Config);
            self.audit(store, entry);
            Ok(())
        })?;
        self.changed(&[Changed::Audit]);
        Ok(outcome?.1)
    }
}
