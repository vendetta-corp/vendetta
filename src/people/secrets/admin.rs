//! The admin's side: a person's calls on the admin's providers, over their
//! link, as the socket it came on names them. Only the vaults shared with
//! them (`shares`), saves only where shared for saves and the provider's
//! session writes; the admin's account name stays here. Each reveal and save
//! goes in the admin's audit with the person's name. Nothing here asks the
//! admin: the person approved on their side.

use super::{Call, Context, clean, seam, shares};
use anyhow::{Context as _, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    Actor, AuditAction, AuditEntry, AuditItem, DESCRIBE, DescribeArgs, Described, ErrorCode,
    MAX_REASON, MAX_REFERENCES, MAX_SEARCH, MAX_VALUE, ProviderStatus, REVEAL, RevealArgs, SAVE,
    SEARCH, STATUS, SaveArgs, Saved, SearchArgs, SearchResult, SecretRef, Vault,
};

/// A person's calls under way at once, and everyone's.
const EACH: usize = 4;
const ALL: usize = 16;
/// How long a provider's vaults are taken as known.
const VAULTS_FRESH: Duration = Duration::from_secs(30);

static CALLS: LazyLock<crate::people::shared_services::Counts> = LazyLock::new(Default::default);

/// The admin's link methods for people's secrets; `None` for any other.
pub(crate) fn serve(
    person: &crate::people::peers::identity::Person,
    method: &str,
    params: Value,
    stop: &AtomicBool,
) -> Option<Result<Value>> {
    if !super::METHODS.contains(&method) {
        return None;
    }
    Some((|| {
        let shared = shared_with(person)?;
        let _slot = CALLS
            .take("secrets", method, &person.name, EACH, ALL)
            .context(
                "secrets_failed: too many of your calls on the admin's vaults are under way",
            )?;
        if method == super::STATUS {
            return status(&shared, stop);
        }
        let call = Call::parse(params)?;
        let answer = Answer {
            person: &person.name,
            shared: &shared,
            stop,
        };
        match method {
            super::SEARCH => answer.search(call),
            super::DESCRIBE => answer.describe(call),
            super::REVEAL => answer.reveal(call),
            _ => answer.save(call),
        }
    })())
}

/// What the admin shares with someone it added and who is ready, as the
/// socket their link came on names them.
fn shared_with(person: &crate::people::peers::identity::Person) -> Result<Vec<shares::Shared>> {
    ensure!(
        !person.admin,
        "secrets_unavailable: the admin uses their own vaults"
    );
    let state = vendetta_protocol::state_directory();
    let registry = crate::people::instances::registry::Store::peek(&state)?;
    ensure!(
        registry.instances.iter().any(|instance| {
            instance.name == person.name
                && instance.state == crate::people::instances::registry::State::Ready
        }),
        "secrets_unavailable: the admin shares no vaults with {}",
        person.name
    );
    Ok(shares::of(&state, &person.name))
}

fn vaults_known() -> &'static Mutex<HashMap<String, (Instant, ProviderStatus)>> {
    static KNOWN: LazyLock<Mutex<HashMap<String, (Instant, ProviderStatus)>>> =
        LazyLock::new(Default::default);
    &KNOWN
}

/// The provider's status, as known within [`VAULTS_FRESH`] or asked now.
fn provider_status(scheme: &str, fresh: bool, stop: &AtomicBool) -> Result<ProviderStatus> {
    if !fresh
        && let Some((at, status)) = vaults_known().lock().unwrap().get(scheme)
        && at.elapsed() < VAULTS_FRESH
    {
        return Ok(status.clone());
    }
    let status: ProviderStatus =
        serde_json::from_value(seam::provider_call(scheme, STATUS, json!({}), stop)?)
            .map_err(|_| anyhow!("secrets_failed: the {scheme} provider's status is not one"))?;
    vaults_known()
        .lock()
        .unwrap()
        .insert(scheme.to_owned(), (Instant::now(), status.clone()));
    Ok(status)
}

/// The provider's status as a person sees it: their shared vaults alone,
/// writable only where shared for saves, and no account name.
fn as_shared(shared: &[shares::Shared], scheme: &str, status: ProviderStatus) -> ProviderStatus {
    let vaults = status
        .vaults
        .into_iter()
        .filter_map(|vault| {
            let save = shares::access(shared, scheme, &vault)?;
            Some(Vault {
                writable: vault.writable && save,
                ..vault
            })
        })
        .collect();
    ProviderStatus {
        name: status.name,
        state: status.state,
        account: None,
        vaults,
    }
}

/// `admin_secret_status {}`: `{providers: [{scheme, status}]}`, each scheme
/// the person has a vault of shared.
fn status(shared: &[shares::Shared], stop: &AtomicBool) -> Result<Value> {
    let mut schemes: Vec<&str> = shared.iter().map(|s| s.vault.scheme.as_str()).collect();
    schemes.sort_unstable();
    schemes.dedup();
    let providers: Vec<Value> = schemes
        .into_iter()
        .map(|scheme| {
            let status = match provider_status(scheme, false, stop) {
                Ok(status) => as_shared(shared, scheme, status),
                Err(_) => ProviderStatus {
                    name: scheme.to_owned(),
                    state: vendetta_protocol::secrets::ProviderState::Error,
                    account: None,
                    vaults: Vec::new(),
                },
            };
            json!({"scheme": scheme, "status": status})
        })
        .collect();
    Ok(json!({"providers": providers}))
}

struct Answer<'a> {
    person: &'a str,
    shared: &'a [shares::Shared],
    stop: &'a AtomicBool,
}

impl Answer<'_> {
    /// The person's vaults of `scheme`, asking the provider again when the
    /// vault `named` (an id or a name) is not among those known, as one made
    /// or renamed since would not be.
    fn vaults(&self, scheme: &str, named: Option<&str>) -> Result<Vec<Vault>> {
        let mut status = provider_status(scheme, false, self.stop)?;
        let known = |vault: &Vault, named: &str| vault.id == named || vault.name == named;
        if named.is_some_and(|named| !status.vaults.iter().any(|vault| known(vault, named))) {
            status = provider_status(scheme, true, self.stop)?;
        }
        Ok(as_shared(self.shared, scheme, status).vaults)
    }

    fn not_found() -> anyhow::Error {
        anyhow!(ErrorCode::NotFound.as_str())
    }

    fn search(&self, call: Call) -> Result<Value> {
        let args: SearchArgs = serde_json::from_value(call.args)?;
        let ids: Vec<String> = self
            .vaults(&call.scheme, None)?
            .into_iter()
            .map(|vault| vault.id)
            .filter(|id| args.vaults.as_ref().is_none_or(|asked| asked.contains(id)))
            .collect();
        if ids.is_empty() {
            return Ok(serde_json::to_value(SearchResult { items: Vec::new() })?);
        }
        let asked = SearchArgs {
            query: clean(&args.query, 200),
            vaults: Some(ids.clone()),
            limit: args.limit.min(MAX_SEARCH),
        };
        let mut found: SearchResult = serde_json::from_value(seam::provider_call(
            &call.scheme,
            SEARCH,
            serde_json::to_value(asked)?,
            self.stop,
        )?)?;
        found.items.retain(|item| ids.contains(&item.vault.id));
        Ok(serde_json::to_value(found)?)
    }

    /// The item a reference names, only in a vault shared with them: the
    /// reference's vault is matched among those first, so another vault of
    /// the admin's is never asked about, and the answer is checked again.
    fn described(&self, scheme: &str, reference: &SecretRef) -> Result<Described> {
        if reference.scheme() != scheme {
            return Err(Self::not_found());
        }
        let vaults: Vec<Vault> = self
            .vaults(scheme, Some(reference.vault()))?
            .into_iter()
            .filter(|vault| vault.id == reference.vault() || vault.name == reference.vault())
            .collect();
        let vault = match vaults.as_slice() {
            [] => return Err(Self::not_found()),
            [vault] => vault,
            _ => return Err(anyhow!(ErrorCode::Ambiguous.as_str())),
        };
        let by_id = SecretRef::new(scheme, &vault.id, reference.item(), reference.field())?;
        let described: Described = serde_json::from_value(seam::provider_call(
            scheme,
            DESCRIBE,
            serde_json::to_value(DescribeArgs { reference: by_id })?,
            self.stop,
        )?)?;
        if described.item.vault.id != vault.id {
            return Err(Self::not_found());
        }
        Ok(described)
    }

    fn describe(&self, call: Call) -> Result<Value> {
        let args: DescribeArgs = serde_json::from_value(call.args)?;
        Ok(serde_json::to_value(
            self.described(&call.scheme, &args.reference)?,
        )?)
    }

    fn reveal(&self, call: Call) -> Result<Value> {
        let args: RevealArgs = serde_json::from_value(call.args)?;
        let reference = SecretRef::new(&call.scheme, &args.vault, &args.item, Some(&args.field))?;
        let described = self.described(&call.scheme, &reference)?;
        let item = AuditItem {
            scheme: call.scheme.clone(),
            vault: described.item.vault.name.clone(),
            title: described.item.title.clone(),
            field: Some(described.field.clone()),
        };
        let asked = RevealArgs {
            vault: described.item.vault.id.clone(),
            item: described.item.id.clone(),
            field: described.field.clone(),
            reason: self.reason(&args.reason),
        };
        let result = seam::provider_call(
            &call.scheme,
            REVEAL,
            serde_json::to_value(asked)?,
            self.stop,
        );
        self.audit(
            AuditAction::Reveal,
            item,
            &call.context,
            &args.reason,
            &result,
        );
        result
    }

    fn save(&self, call: Call) -> Result<Value> {
        let args: SaveArgs = serde_json::from_value(call.args)?;
        ensure!(
            !args.fields.is_empty()
                && args.fields.len() <= MAX_REFERENCES
                && args
                    .fields
                    .values()
                    .all(|value| value.expose().len() <= MAX_VALUE),
            "{}: a save is 1 to {MAX_REFERENCES} fields of at most {MAX_VALUE} bytes",
            ErrorCode::TooLarge.as_str()
        );
        let vault = self
            .vaults(&call.scheme, Some(&args.vault))?
            .into_iter()
            .find(|vault| vault.id == args.vault)
            .ok_or_else(Self::not_found)?;
        ensure!(
            vault.writable,
            "{}: the admin shares {} with you for reading only",
            ErrorCode::ReadOnly.as_str(),
            vault.name
        );
        let item = AuditItem {
            scheme: call.scheme.clone(),
            vault: vault.name.clone(),
            title: clean(&args.title, 200),
            field: None,
        };
        let reason = args.reason.clone();
        let asked = SaveArgs {
            vault: vault.id.clone(),
            reason: self.reason(&args.reason),
            ..args
        };
        let result =
            seam::provider_call(&call.scheme, SAVE, serde_json::to_value(asked)?, self.stop)
                .and_then(|saved| {
                    let saved: Saved = serde_json::from_value(saved)?;
                    ensure!(
                        saved.item.vault.id == vault.id,
                        "secrets_failed: the provider saved elsewhere"
                    );
                    Ok(serde_json::to_value(saved)?)
                });
        self.audit(AuditAction::Save, item, &call.context, &reason, &result);
        result
    }

    /// The provider's audit context: whose call, and their reason.
    fn reason(&self, reason: &str) -> String {
        clean(
            &format!("Shared with {}: {}", self.person, clean(reason, MAX_REASON)),
            MAX_REASON + 60,
        )
    }

    fn audit(
        &self,
        action: AuditAction,
        item: AuditItem,
        context: &Context,
        reason: &str,
        result: &Result<Value>,
    ) {
        let entry = entry(self.person, action, item, context, reason, result);
        if let Err(error) = seam::record_audit(entry) {
            eprintln!(
                "Audit of {}'s call on a shared vault: {error:#}",
                self.person
            );
        }
    }
}

/// The admin's audit entry for a person's reveal or save: who asked as their
/// worker says, with their name and their agent's key wrapped as theirs.
fn entry(
    person: &str,
    action: AuditAction,
    item: AuditItem,
    context: &Context,
    reason: &str,
    result: &Result<Value>,
) -> AuditEntry {
    let reason = clean(reason, MAX_REASON);
    AuditEntry {
        seq: 0,
        at_ms: 0,
        action,
        actor: actor(person, context.actor.clone()),
        items: vec![item],
        granted: context.granted.clone(),
        scope: None,
        program: context
            .program
            .as_deref()
            .map(|program| clean(program.rsplit('/').next().unwrap_or_default(), 64))
            .filter(|program| !program.is_empty()),
        reason: (!reason.is_empty()).then_some(reason),
        person: Some(person.to_owned()),
        outcome: match result {
            Ok(_) => "ok".into(),
            Err(error) => ErrorCode::of(&error.to_string())
                .unwrap_or(ErrorCode::Failed)
                .as_str()
                .into(),
        },
    }
}

/// Who asked, as the person's worker says: shown, bounded, and named theirs.
fn actor(person: &str, actor: Option<Actor>) -> Actor {
    match actor {
        Some(Actor::Agent(mut agent)) => {
            agent.conversation_key =
                vendetta_protocol::peer_key(person, &agent.conversation_key).unwrap_or_default();
            agent.title = agent.title.map(|title| clean(&title, 120));
            agent.provider = agent.provider.map(|provider| clean(&provider, 20));
            agent.project = agent.project.map(|project| clean(&project, 120));
            agent.machine = agent
                .machine
                .filter(|machine| vendetta_protocol::valid_machine_name(machine));
            agent.person = Some(person.to_owned());
            Actor::Agent(agent)
        }
        Some(Actor::Plugin { name, path }) => Actor::Plugin {
            name: clean(&name, 60),
            path: path.iter().take(8).map(|part| clean(part, 60)).collect(),
        },
        Some(Actor::Owner) | None => Actor::Owner,
    }
}

// The People page's vault switches.

/// The admin's vaults as the People page lists them: each of its own
/// providers' as last known. A stale one is asked again in the background,
/// so building the page never waits on a provider.
fn page_vaults() -> Vec<(String, ProviderStatus)> {
    static ASKING: LazyLock<Mutex<std::collections::HashSet<String>>> =
        LazyLock::new(Default::default);
    let mut known = Vec::new();
    for scheme in seam::local_schemes() {
        let entry = vaults_known().lock().unwrap().get(&scheme).cloned();
        let stale = entry
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= VAULTS_FRESH);
        if stale && ASKING.lock().unwrap().insert(scheme.clone()) {
            let asked = scheme.clone();
            let _ = std::thread::Builder::new()
                .name("vaults".into())
                .spawn(move || {
                    let _ = provider_status(&asked, true, &AtomicBool::new(false));
                    ASKING.lock().unwrap().remove(&asked);
                });
        }
        if let Some((_, status)) = entry {
            known.push((scheme, status));
        }
    }
    known
}

/// One person's vault switches for their People page, by node id: a caption,
/// a switch per vault of the admin's, and for a shared one the provider's
/// session writes, a switch for saves into it; a share naming no vault known
/// now is listed so it can be turned off.
pub(crate) fn person_rows(person: &str) -> Vec<(String, Value)> {
    rows(
        &shares::of(&vendetta_protocol::state_directory(), person),
        &page_vaults(),
    )
}

fn rows(shared: &[shares::Shared], vaults: &[(String, ProviderStatus)]) -> Vec<(String, Value)> {
    if vaults.is_empty() && shared.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![(
        "vaults".to_owned(),
        json!({"kind": "text", "text": "Vaults their agents may use, they approving", "style": "caption"}),
    )];
    let mut covered = vec![false; shared.len()];
    for (scheme, status) in vaults {
        for vault in &status.vaults {
            let named: Vec<usize> = (0..shared.len())
                .filter(|&i| shares::names(&shared[i].vault, scheme, vault))
                .collect();
            for &i in &named {
                covered[i] = true;
            }
            // A switch turns off the shares naming this vault; one for every
            // vault is its own row.
            let own: Vec<&shares::Shared> = named
                .iter()
                .map(|&i| &shared[i])
                .filter(|share| share.vault.vault.is_some())
                .collect();
            let by_all = named.iter().any(|&i| shared[i].vault.vault.is_none());
            let on = !own.is_empty();
            let selector = own.first().map_or_else(
                || format!("{scheme}://{}", vault.name),
                |share| share.vault.to_string(),
            );
            let mut row = json!({"kind": "toggle_row", "title": vault.name,
                "detail": status.name, "value": on || by_all,
                "on": {"action": "share_vault", "args": {"vault": selector, "on": !on}}});
            if by_all && !on {
                row["locked"] = json!(true);
                row["status"] = json!("Shared with all your vaults");
                row["tone"] = json!("muted");
            }
            rows.push((format!("vault:{scheme}:{}", vault.id), row));
            let save = own.iter().any(|share| share.save);
            if on && vault.writable {
                rows.push((
                    format!("save:{scheme}:{}", vault.id),
                    json!({"kind": "toggle_row", "title": format!("Saves into {}", vault.name),
                        "detail": "Their agents may save new items there, they approving",
                        "value": save,
                        "on": {"action": "share_vault",
                            "args": {"vault": selector, "on": true, "save": !save}}}),
                ));
            }
        }
    }
    // Every vault of a provider, and shares naming no vault known now: a
    // switch to turn each off.
    for (share, covered) in shared.iter().zip(covered) {
        let selector = share.vault.to_string();
        let mut row = json!({"kind": "toggle_row", "title": selector, "value": true,
            "on": {"action": "share_vault", "args": {"vault": selector, "on": false}}});
        if share.vault.vault.is_none() {
            row["title"] = json!(format!("Every {} vault", share.vault.scheme));
        } else if covered {
            continue;
        } else {
            row["status"] = json!("No such vault now");
            row["tone"] = json!("muted");
        }
        rows.push((format!("share:{selector}"), row));
    }
    rows
}

/// A People page's vault switch, at once: `{vault, on, save?}` shares the
/// vault (for saves too with `save`) or stops sharing it.
pub(crate) fn switch(person: &str, args: &Value) -> Result<()> {
    let vault = vendetta_protocol::secrets::VaultSelector::parse(
        args["vault"].as_str().context("Which vault")?,
    )?;
    let on = args["on"].as_bool().context("on is true or false")?;
    let save = args["save"].as_bool().unwrap_or(false);
    let state = vendetta_protocol::state_directory();
    let registry = crate::people::instances::registry::Store::peek(&state)?;
    ensure!(
        registry.get(person).is_some(),
        "{person} is not a person Vendetta added"
    );
    shares::change(&state, person, |shared| {
        shares::switch(shared, &vault, on, save);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::secrets::{AgentRef, GrantedBy, ProviderState, VaultSelector};

    fn shared() -> Vec<shares::Shared> {
        vec![
            shares::Shared {
                vault: VaultSelector::parse("pass://Team").unwrap(),
                save: false,
            },
            shares::Shared {
                vault: VaultSelector::parse("pass://Drop").unwrap(),
                save: true,
            },
        ]
    }

    fn vault(id: &str, name: &str, writable: bool) -> Vault {
        Vault {
            id: id.into(),
            name: name.into(),
            writable,
        }
    }

    #[test]
    fn a_person_sees_their_vaults_alone_writable_only_where_shared_for_saves() {
        let status = ProviderStatus {
            name: "Proton Pass".into(),
            state: ProviderState::Ready,
            account: Some("admin@example.test".into()),
            vaults: vec![
                vault("v-team", "Team", true),
                vault("v-drop", "Drop", true),
                vault("v-home", "Home", true),
            ],
        };
        let seen = as_shared(&shared(), "pass", status.clone());
        assert_eq!(
            seen.account, None,
            "the admin's account stays with the admin"
        );
        assert_eq!(
            seen.vaults,
            [
                vault("v-team", "Team", false),
                vault("v-drop", "Drop", true)
            ]
        );
        let mut read_only = status;
        read_only.vaults[1].writable = false;
        assert!(
            !as_shared(&shared(), "pass", read_only).vaults[1].writable,
            "never more than the provider's session writes"
        );
        assert!(
            as_shared(
                &shared(),
                "op",
                ProviderStatus {
                    name: "Other".into(),
                    state: ProviderState::Ready,
                    account: None,
                    vaults: vec![vault("v-team", "Team", true)],
                }
            )
            .vaults
            .is_empty()
        );
    }

    #[test]
    fn the_admins_audit_names_the_person_and_wraps_their_agents_key() {
        let key = vendetta_protocol::conversation_key("boot", "claude", 170, "100", "s-1");
        let context = Context {
            actor: Some(Actor::Agent(AgentRef {
                conversation_key: key.clone(),
                title: Some("Release\nnow".into()),
                provider: Some("claude".into()),
                project: Some("shop".into()),
                machine: Some("Not A Machine!".into()),
                person: Some("someone-else".into()),
            })),
            granted: Some(GrantedBy::Grant { grant: "g1".into() }),
            program: Some("/usr/bin/gh".into()),
        };
        let item = AuditItem {
            scheme: "pass".into(),
            vault: "Team".into(),
            title: "GitHub PAT".into(),
            field: Some("password".into()),
        };
        let made = entry(
            "ana",
            AuditAction::Reveal,
            item.clone(),
            &context,
            "publish",
            &Ok(json!({})),
        );
        let Actor::Agent(agent) = &made.actor else {
            panic!("{:?}", made.actor)
        };
        assert_eq!(
            agent.person.as_deref(),
            Some("ana"),
            "the socket's name, not theirs"
        );
        assert_eq!(
            vendetta_protocol::peer_identity(&agent.conversation_key),
            Some(("ana", key.as_str()))
        );
        assert_eq!(agent.title.as_deref(), Some("Releasenow"));
        assert_eq!(agent.machine, None);
        assert_eq!(made.program.as_deref(), Some("gh"));
        assert_eq!(made.outcome, "ok");
        let refused = entry(
            "ana",
            AuditAction::Reveal,
            item,
            &Context::default(),
            "",
            &Err(anyhow!("secrets_locked: the vault is locked")),
        );
        assert_eq!(refused.outcome, "secrets_locked");
        assert_eq!(refused.actor, Actor::Owner);
        assert_eq!(refused.reason, None);
        let text = serde_json::to_string(&made).unwrap();
        assert!(!text.contains("admin@"), "{text}");
    }

    #[test]
    fn the_people_page_has_a_switch_per_vault_and_one_for_saves_where_writable() {
        let status = ProviderStatus {
            name: "Proton Pass".into(),
            state: ProviderState::Ready,
            account: Some("admin@example.test".into()),
            vaults: vec![
                vault("v-team", "Team", true),
                vault("v-drop", "Drop", true),
                vault("v-ro", "Read only", false),
            ],
        };
        let mut shared = shared();
        shared.push(shares::Shared {
            vault: VaultSelector::parse("pass://Gone").unwrap(),
            save: false,
        });
        let made = rows(&shared, &[("pass".into(), status.clone())]);
        let keys: Vec<&str> = made.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "vaults",
                "vault:pass:v-team",
                "save:pass:v-team",
                "vault:pass:v-drop",
                "save:pass:v-drop",
                "vault:pass:v-ro",
                "share:pass://Gone"
            ]
        );
        let row = |key: &str| made.iter().find(|(k, _)| k == key).unwrap().1.clone();
        assert_eq!(row("vault:pass:v-team")["value"], true);
        assert_eq!(
            row("vault:pass:v-team")["on"]["args"],
            json!({"vault": "pass://Team", "on": false})
        );
        assert_eq!(row("save:pass:v-team")["value"], false);
        assert_eq!(
            row("save:pass:v-drop")["on"]["args"],
            json!({"vault": "pass://Drop", "on": true, "save": false})
        );
        assert_eq!(row("vault:pass:v-ro")["value"], false);
        assert_eq!(
            row("vault:pass:v-ro")["on"]["args"],
            json!({"vault": "pass://Read only", "on": true})
        );
        assert_eq!(row("share:pass://Gone")["on"]["args"]["on"], false);
        let text = serde_json::to_string(&made).unwrap();
        assert!(!text.contains("admin@"), "{text}");
        // Shared with every vault: each shows on, locked, but the all row turns it off.
        let all = [shares::Shared {
            vault: VaultSelector::parse("pass://*").unwrap(),
            save: false,
        }];
        let made = rows(&all, &[("pass".into(), status)]);
        let team = &made
            .iter()
            .find(|(k, _)| k == "vault:pass:v-team")
            .unwrap()
            .1;
        assert_eq!(
            (team["value"].clone(), team["locked"].clone()),
            (json!(true), json!(true))
        );
        let every = &made.iter().find(|(k, _)| k == "share:pass://*").unwrap().1;
        assert_eq!(every["title"], "Every pass vault");
        assert_eq!(
            every["on"]["args"],
            json!({"vault": "pass://*", "on": false})
        );
        assert!(
            rows(&[], &[]).is_empty(),
            "no providers and nothing shared: no rows"
        );
    }

    #[test]
    fn only_the_secret_methods_are_answered_here() {
        let person = crate::people::peers::identity::Person {
            name: "ana".into(),
            display_name: "Ana".into(),
            admin: true,
            socket: Default::default(),
        };
        let stop = AtomicBool::new(false);
        assert!(serve(&person, "admin_services", json!({}), &stop).is_none());
        let error = serve(&person, super::super::STATUS, json!({}), &stop)
            .unwrap()
            .unwrap_err();
        assert!(
            error.to_string().starts_with("secrets_unavailable"),
            "{error}"
        );
    }
}
