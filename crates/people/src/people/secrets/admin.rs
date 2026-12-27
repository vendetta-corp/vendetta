//! The admin's side: a person's calls on the admin's providers, over their
//! link, as the socket it came on names them. Only what the sharing store
//! gives them, for the project the asking agent runs in when it names one
//! (`Given`): whole vaults and single items; saves only into a vault given
//! whole that the provider's session writes. The admin's account name stays
//! here. Each reveal and save
//! goes in the admin's audit with the person's name. Nothing here asks the
//! admin: the person approved on their side.

use super::{Call, Context, Given, clean, seam};
use anyhow::{Context as _, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    Actor, AuditAction, AuditEntry, AuditItem, DESCRIBE, DescribeArgs, Described, ErrorCode,
    GrantedBy, MAX_REASON, MAX_REFERENCES, MAX_SEARCH, MAX_VALUE, ProviderStatus, REVEAL,
    RevealArgs, SAVE, SEARCH, STATUS, SaveArgs, Saved, SearchArgs, SearchResult, SecretRef, Vault,
};

/// A person's calls under way at once, and everyone's.
const EACH: usize = 4;
const ALL: usize = 16;
/// How long a provider's vaults are taken as known.
const VAULTS_FRESH: Duration = Duration::from_secs(30);

vendetta_instance::instance_local! {
    static CALLS: LazyLock<crate::people::shared_services::Counts> = LazyLock::new(Default::default);
}

/// The admin's link methods for people's secrets; `None` for any other.
pub fn serve(
    person: &crate::people::peers::identity::Person,
    method: &str,
    params: Value,
    stop: &AtomicBool,
) -> Option<Result<Value>> {
    if !super::METHODS.contains(&method) {
        return None;
    }
    Some((|| {
        ensure!(
            !person.admin,
            "secrets_unavailable: the admin uses their own vaults"
        );
        let _slot = CALLS
            .take("secrets", method, &person.name, EACH, ALL)
            .context(
                "secrets_failed: too many of your calls on the admin's vaults are under way",
            )?;
        if method == super::STATUS {
            let Value::Object(mut map) = params else {
                anyhow::bail!("A call's arguments are an object");
            };
            let project = Call::project(&mut map)?;
            return status(&given(&person.name, project.as_deref()), stop);
        }
        let call = Call::parse(params)?;
        let given = given(&person.name, call.project.as_deref());
        let answer = Answer {
            person: &person.name,
            given: &given,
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

/// What the store gives `person`, in their sandbox project `project`
/// when the asking agent runs in one.
fn given(person: &str, project: Option<&str>) -> Given {
    use crate::people::sharing::To;
    super::given_of(&match project {
        Some(name) => To::Project {
            owner: Some(person.to_owned()),
            name: name.to_owned(),
        },
        None => To::Person(person.to_owned()),
    })
}

fn vaults_known() -> &'static Mutex<HashMap<String, (Instant, ProviderStatus)>> {
    vendetta_instance::instance_local! {
        static KNOWN: LazyLock<Mutex<HashMap<String, (Instant, ProviderStatus)>>> =
            LazyLock::new(Default::default);
    }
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

/// The provider's status as a person sees it: the vaults they get some of
/// alone, writable only where given whole, and no account name.
fn as_shared(given: &Given, scheme: &str, status: ProviderStatus) -> ProviderStatus {
    let vaults = status
        .vaults
        .into_iter()
        .filter_map(|vault| {
            let whole = given.vault(scheme, &vault.id)?;
            Some(Vault {
                writable: vault.writable && whole,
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
/// the person gets a vault or item of.
fn status(given: &Given, stop: &AtomicBool) -> Result<Value> {
    let providers: Vec<Value> = given
        .schemes()
        .iter()
        .map(|scheme| {
            let scheme = scheme.as_str();
            let status = match provider_status(scheme, false, stop) {
                Ok(status) => as_shared(given, scheme, status),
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
    given: &'a Given,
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
        Ok(as_shared(self.given, scheme, status).vaults)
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
        found.items.retain(|item| {
            ids.contains(&item.vault.id) && self.given.item(&call.scheme, &item.vault.id, &item.id)
        });
        Ok(serde_json::to_value(found)?)
    }

    /// The item a reference names, only one they get: the reference's vault
    /// is matched among theirs first, so another vault of the admin's is
    /// never asked about, and the answer is checked again.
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
        if described.item.vault.id != vault.id
            || !self.given.item(scheme, &vault.id, &described.item.id)
        {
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
            "{}: the admin shares {} with you for reading only, or only some of its items",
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
        granted: context.granted.clone().and_then(granted),
        also: Vec::new(),
        scope: None,
        program: context
            .program
            .as_deref()
            .map(|program| clean(program.rsplit('/').next().unwrap_or_default(), 64))
            .filter(|program| !program.is_empty()),
        origin: None,
        access: None,
        label: None,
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

/// How it was let through there, a grant's id bounded; `None` for one with no id left.
fn granted(granted: GrantedBy) -> Option<GrantedBy> {
    match granted {
        GrantedBy::Grant { grant } => {
            let grant = clean(&grant, 64);
            (!grant.is_empty()).then(|| GrantedBy::grant(grant))
        }
        other => Some(other),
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
            agent.sandbox = agent
                .sandbox
                .filter(|sandbox| vendetta_protocol::valid_sandbox_name(sandbox));
            agent.person = Some(person.to_owned());
            Actor::Agent(agent)
        }
        Some(Actor::Plugin { name, path }) => Actor::Plugin {
            name: clean(&name, 60),
            path: path.iter().take(8).map(|part| clean(part, 60)).collect(),
        },
        // A worker asks for no item itself.
        Some(Actor::Owner | Actor::Worker { .. }) | None => Actor::Owner,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::people::sharing::What;
    use vendetta_protocol::secrets::{AgentRef, ProviderState};

    /// Team given whole, and one item of Drop.
    fn shared() -> Given {
        crate::people::secrets::given_from([
            What::Vault {
                scheme: "pass".into(),
                vault: "v-team".into(),
            },
            What::Item {
                scheme: "pass".into(),
                vault: "v-drop".into(),
                item: "i-ci".into(),
            },
        ])
    }

    fn vault(id: &str, name: &str, writable: bool) -> Vault {
        Vault {
            id: id.into(),
            name: name.into(),
            writable,
        }
    }

    #[test]
    fn a_person_sees_the_vaults_they_get_some_of_writable_only_where_given_whole() {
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
                vault("v-team", "Team", true),
                vault("v-drop", "Drop", false)
            ]
        );
        let mut read_only = status;
        read_only.vaults[0].writable = false;
        assert!(
            !as_shared(&shared(), "pass", read_only).vaults[0].writable,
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
                sandbox: Some("Not A Sandbox!".into()),
                person: Some("someone-else".into()),
                worker: None,
            })),
            granted: Some(GrantedBy::grant("g1")),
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
        assert_eq!(agent.sandbox, None);
        assert_eq!(made.program.as_deref(), Some("gh"));
        assert_eq!(made.granted, Some(GrantedBy::grant("g1")));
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
    fn a_persons_grant_id_is_cleaned_and_bounded() {
        let id = |given: &str| match granted(GrantedBy::grant(given)) {
            Some(GrantedBy::Grant { grant }) => Some(grant),
            other => {
                assert_eq!(other, None);
                None
            }
        };
        assert_eq!(id("g-1\u{1b}[2J\nx").as_deref(), Some("g-1[2Jx"));
        assert_eq!(id(&"g".repeat(500)).map(|id| id.len()), Some(64));
        assert_eq!(id("\n\u{7}"), None);
        assert_eq!(granted(GrantedBy::Yolo), Some(GrantedBy::Yolo));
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
