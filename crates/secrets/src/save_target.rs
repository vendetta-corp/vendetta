//! Where a save goes (`save_target`), what lets it through (`save_at_once`), and
//! whether it would be taken (`save_check`), asked before there is a value to lose.

use crate::requests::Held;
use crate::save::check_save;
use crate::sight::Asker;
use crate::{Ask, Secrets, Sight, Who, creates_vault, cut, error, policy, save};
use anyhow::{Result, bail, ensure};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    Actor, AgentRef, DEFAULT_FIELD, DEFAULT_WAIT_MS, ErrorCode, GrantedBy, MAX_SEARCH, MAX_WAIT_MS,
    Policy, ProviderState, ProviderStatus, SaveTarget, Scope, SearchArgs, SecretRef,
    SecretSaveCheckAnswer, SecretSaveCheckArgs, Vault, VaultName, VaultSelector, login_takes_field,
    valid_local_vault,
};

/// A vault that takes a save.
pub(crate) struct Target {
    pub scheme: String,
    /// Its provider, as the owner knows it.
    provider: String,
    pub vault: Vault,
    /// The provider's other vaults a save could go to, which the owner may pick.
    others: Vec<VaultName>,
}

impl Target {
    /// `vault` among those the caller has whole (`seen`) of `scheme`'s provider;
    /// refused when no reference could name `title` in it.
    fn new(
        scheme: &str,
        status: &ProviderStatus,
        vault: Vault,
        seen: &[&Vault],
        title: &str,
    ) -> Result<Self> {
        let all: Vec<&Vault> = status.vaults.iter().collect();
        let nameable = |vault: &Vault| {
            named(vault, &all, |part| {
                SecretRef::new(scheme, part, title, None).ok()
            })
            .is_some()
        };
        if !nameable(&vault) {
            let why = if written(scheme, &vault, &all).is_none() {
                "neither the vault's name nor its id fits a reference (1 to 256 bytes, no control characters): save to another vault"
            } else {
                "the title is too long for a reference into this vault (1,024 bytes in all, each '/' and '%' as 3): give a shorter one"
            };
            return Err(error(ErrorCode::Failed, why));
        }
        Ok(Self {
            scheme: scheme.to_owned(),
            provider: status.name.clone(),
            others: seen
                .iter()
                .filter(|other| other.writable && other.id != vault.id && nameable(other))
                .map(|other| name_of(other))
                .collect(),
            vault,
        })
    }
}

pub(crate) fn name_of(vault: &Vault) -> VaultName {
    VaultName {
        id: vault.id.clone(),
        name: vault.name.clone(),
    }
}

/// How long a save waits for the owner.
pub(crate) fn until(wait_ms: Option<u64>) -> Instant {
    Instant::now() + Duration::from_millis(wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS))
}

/// The vaults of `scheme` a save may name: every one, or for an `agent` those it has whole.
fn seen_whole<'a>(
    sight: &Sight,
    agent: bool,
    scheme: &str,
    status: &'a ProviderStatus,
) -> Vec<&'a Vault> {
    let vaults = status.vaults.iter();
    vaults
        .filter(|vault| !agent || sight.whole(scheme, &name_of(vault)))
        .collect()
}

/// The vaults `named` means, by id first, else by name.
fn matching<'a>(vaults: &[&'a Vault], named: &str) -> Vec<&'a Vault> {
    let by = |key: fn(&Vault) -> &str| -> Vec<&'a Vault> {
        let found = vaults.iter().filter(|vault| key(vault) == named);
        found.copied().collect()
    };
    let ids = by(|vault| &vault.id);
    if ids.is_empty() {
        by(|vault| &vault.name)
    } else {
        ids
    }
}

/// `vault` by its name, unless others in `among` share it, else by its id: the
/// first that `fits`.
fn named<T>(vault: &Vault, among: &[&Vault], fits: impl Fn(&str) -> Option<T>) -> Option<T> {
    let unique = among.iter().filter(|one| one.name == vault.name).count() < 2;
    let by_name = if unique { fits(&vault.name) } else { None };
    by_name.or_else(|| fits(&vault.id))
}

/// `SCHEME://VAULT` as `--vault` takes it, if either its name or its id can be
/// written there.
fn written(scheme: &str, vault: &Vault, among: &[&Vault]) -> Option<String> {
    named(vault, among, |part| {
        VaultSelector {
            scheme: scheme.to_owned(),
            vault: Some(part.to_owned()),
        }
        .written()
    })
}

/// [`written`] in a list of choices.
fn choice(scheme: &str, vault: &Vault, among: &[&Vault]) -> String {
    written(scheme, vault, among)
        .unwrap_or_else(|| format!("one of {scheme}:// that no reference can name"))
}

fn several(named: &str, mut choices: Vec<String>) -> anyhow::Error {
    choices.sort();
    error(
        ErrorCode::Ambiguous,
        &format!(
            "more than one vault is named “{}”; name one of: {}",
            cut(named, 80),
            choices.join(", ")
        ),
    )
}

/// A provider that did not answer: its scheme, and why.
struct Silent {
    scheme: String,
    code: ErrorCode,
    why: String,
}

impl Silent {
    fn new(scheme: String, error: &anyhow::Error) -> Self {
        let text = format!("{error:#}");
        let code = ErrorCode::of(&text).unwrap_or(ErrorCode::Failed);
        let why = text
            .strip_prefix(code.as_str())
            .map_or(text.as_str(), |rest| rest.trim_start_matches(':').trim())
            .to_owned();
        Self { scheme, code, why }
    }
}

impl Secrets {
    /// `scheme`'s status when it is trusted and ready, else why it is not.
    fn ready(&self, scheme: &str, asker: &Asker, stop: &AtomicBool) -> Result<ProviderStatus> {
        self.trusted(scheme, asker)?;
        let status = self.providers.status(scheme, asker, stop)?;
        match status.state {
            ProviderState::Ready => Ok(status),
            ProviderState::Locked => Err(error(ErrorCode::Locked, "")),
            ProviderState::SignedOut => Err(error(ErrorCode::SignedOut, "")),
            ProviderState::Error => Err(error(ErrorCode::Failed, "")),
        }
    }

    /// The writable vault `named` means to `who`: of `scheme`, else of the one
    /// provider with a vault of that name. Only what `who` sees whole counts or
    /// is named; a provider that could hold it and does not answer is said. One
    /// where no reference could name `title` is refused.
    pub(crate) fn save_target(
        &self,
        who: &Who,
        effective: &Policy,
        scheme: Option<&str>,
        named: &str,
        title: &str,
        stop: &AtomicBool,
    ) -> Result<Target> {
        let target = match scheme {
            Some(scheme) => self.vault_in(who, effective, scheme, named, title, stop)?,
            None => self.vault_named(who, effective, named, title, stop)?,
        };
        if !target.vault.writable {
            return Err(error(ErrorCode::ReadOnly, ""));
        }
        Ok(target)
    }

    fn vault_in(
        &self,
        who: &Who,
        effective: &Policy,
        scheme: &str,
        named: &str,
        title: &str,
        stop: &AtomicBool,
    ) -> Result<Target> {
        let asker = Asker::of(who);
        let agent = matches!(who, Who::Agent(_));
        let status = self.ready(scheme, &asker, stop)?;
        let sight = Sight::of(effective, who, &*self.providers);
        let seen = seen_whole(&sight, agent, scheme, &status);
        let vault = match matching(&seen, named)[..] {
            [vault] => vault.clone(),
            [] => {
                // A save into a new `local://` vault creates it: the provider
                // lists only vaults that exist. An agent creates none where
                // `local://` is the coordinator's or the admin's: there is
                // nothing for the owner to approve.
                let created = Vault {
                    id: named.to_owned(),
                    name: named.to_owned(),
                    writable: true,
                };
                let creates = creates_vault(
                    scheme,
                    agent,
                    self.providers
                        .admin_serves(scheme, asker.project.as_deref()),
                );
                if !creates || (agent && !sight.whole(scheme, &name_of(&created))) {
                    return Err(error(
                        ErrorCode::NotFound,
                        &format!(
                            "no vault named “{}” in {scheme}:// that you may use",
                            cut(named, 80)
                        ),
                    ));
                }
                ensure!(
                    valid_local_vault(named),
                    "secrets_failed: a local:// vault's name is 1 to 64 letters, digits, spaces, '.', '_' or '-', not starting with '.'"
                );
                created
            }
            ref found => {
                let choices: Vec<String> = found
                    .iter()
                    .map(|vault| choice(scheme, vault, &seen))
                    .collect();
                return Err(several(named, choices));
            }
        };
        Target::new(scheme, &status, vault, &seen, title)
    }

    fn vault_named(
        &self,
        who: &Who,
        effective: &Policy,
        named: &str,
        title: &str,
        stop: &AtomicBool,
    ) -> Result<Target> {
        let asker = Asker::of(who);
        let agent = matches!(who, Who::Agent(_));
        let sight = Sight::of(effective, who, &*self.providers);
        let only = |pairs: Vec<(String, String)>| pairs.into_iter().map(|(scheme, _)| scheme);
        let mut schemes: Vec<String> = only(self.trusted_for(&asker))
            .filter(|scheme| !agent || sight.any(scheme))
            .collect();
        // Those that answer nothing now: `agent_vaults` names the vault in one,
        // or it waits for the owner, who alone hears of it.
        let named_in = |scheme: &str| {
            let vault = VaultName {
                id: named.to_owned(),
                name: named.to_owned(),
            };
            effective.agent_vaults.iter().any(|selector| {
                selector.vault.is_some()
                    && policy::selects(std::slice::from_ref(selector), scheme, &vault)
            })
        };
        let served: Vec<String> = only(self.providers.served()).collect();
        let opened = effective.agent_vaults.iter().map(|found| &found.scheme);
        let opened = opened.filter(|scheme| named_in(scheme));
        for scheme in opened.chain(served.iter().filter(|_| !agent)) {
            if !schemes.contains(scheme) {
                schemes.push(scheme.clone());
            }
        }
        let mut found: Vec<(String, Result<Target>)> = Vec::new();
        let mut silent = Vec::new();
        for scheme in schemes {
            let status = match self.ready(&scheme, &asker, stop) {
                Ok(status) => status,
                Err(error) => {
                    silent.push(Silent::new(scheme, &error));
                    continue;
                }
            };
            let seen = seen_whole(&sight, agent, &scheme, &status);
            for vault in matching(&seen, named) {
                found.push((
                    choice(&scheme, vault, &seen),
                    Target::new(&scheme, &status, vault.clone(), &seen, title),
                ));
            }
        }
        if found.len() > 1 {
            let choices: Vec<String> = found.into_iter().map(|(choice, _)| choice).collect();
            return Err(several(named, choices));
        }
        let short = cut(named, 80);
        let Some((choice, target)) = found.pop() else {
            let Some(first) = silent.first() else {
                return Err(error(
                    ErrorCode::NotFound,
                    &format!(
                        "no vault named “{short}” that you may use; `vendetta secret status` lists yours"
                    ),
                ));
            };
            let whys: Vec<String> = silent
                .iter()
                .map(|silent| format!("{}:// does not answer: {}", silent.scheme, silent.why))
                .collect();
            return Err(error(
                first.code,
                &format!(
                    "no vault named “{short}” in the password managers that answer. {}",
                    whys.join(". ")
                ),
            ));
        };
        // The policy names this vault in a running provider that does not
        // answer: which one is meant is not a guess to make.
        if let Some(other) = silent
            .iter()
            .find(|silent| served.contains(&silent.scheme) && named_in(&silent.scheme))
        {
            return Err(error(
                other.code,
                &format!(
                    "“{short}” is a vault of {scheme}:// too, which does not answer: {why}. To save to the other, name it {choice}",
                    scheme = other.scheme,
                    why = other.why,
                ),
            ));
        }
        target
    }

    /// What lets a save into `target` through without a card, if anything does.
    pub(crate) fn save_at_once(
        &self,
        who: &Who,
        effective: &Policy,
        target: &Target,
    ) -> Option<GrantedBy> {
        if !matches!(who, Who::Agent(_)) {
            return Some(GrantedBy::Owner);
        }
        // A vault the admin gives this person saves only after a card.
        let project = Asker::of(who).project;
        if self
            .providers
            .admin_serves(&target.scheme, project.as_deref())
        {
            return None;
        }
        let vault = name_of(&target.vault);
        if policy::selects(&effective.save_vaults, &target.scheme, &vault) {
            Some(GrantedBy::Allow)
        } else {
            effective.yolo.then_some(GrantedBy::Yolo)
        }
    }

    /// Asks the owner for a save into `target`, or another of its provider's
    /// vaults they pick; `held` has no fields when the value is yet to be made.
    pub(crate) fn open_save(
        &self,
        agent: &AgentRef,
        target: &Target,
        title: &str,
        fields: Vec<String>,
        held: Held,
        reason: Option<&str>,
    ) -> Result<crate::requests::Open> {
        let vault = name_of(&target.vault);
        let save = SaveTarget {
            provider: target.provider.clone(),
            scheme: target.scheme.clone(),
            vaults: [std::slice::from_ref(&vault), &target.others[..]].concat(),
            vault,
            title: title.to_owned(),
            fields,
        };
        self.open_request_for(
            Actor::Agent(agent.clone()),
            Vec::new(),
            Some((save, held)),
            &Ask {
                reason: reason.map(str::to_owned),
                ..Ask::default()
            },
            vec![Scope::Once],
            agent.title.as_deref().unwrap_or("An agent"),
        )
    }

    /// What `scheme`'s own provider would refuse of a save, where it is known.
    pub(crate) fn provider_takes(
        &self,
        who: &Who,
        target: &Target,
        title: &str,
        fields: &[String],
        stop: &AtomicBool,
    ) -> Result<()> {
        if target.scheme == policy::SHIPPED_PROVIDER.0
            && let Some(field) = fields.iter().find(|field| !login_takes_field(field))
        {
            bail!(
                "secrets_failed: a Proton Pass login takes no field “{}”; it has a '.' or is one the login keeps for itself",
                cut(field, 64)
            );
        }
        if target.scheme == policy::LOCAL_PROVIDER.0 {
            let alike = self.providers.search(
                &target.scheme,
                &SearchArgs {
                    query: title.to_owned(),
                    vaults: Some(vec![target.vault.id.clone()]),
                    limit: MAX_SEARCH,
                },
                &Asker::of(who),
                stop,
            )?;
            if alike.items.iter().any(|item| item.title == title) {
                return Err(error(ErrorCode::Exists, ""));
            }
        }
        Ok(())
    }

    /// `secret_save_check`: refuses what `secret_save` would, and with `ask`
    /// settles the owner's approval, before the caller makes the value.
    pub(crate) fn save_check(
        &self,
        who: &Who,
        args: SecretSaveCheckArgs,
        stop: &AtomicBool,
    ) -> Result<SecretSaveCheckAnswer> {
        let details = Held {
            fields: Default::default(),
            username: args.username.clone(),
            urls: args.urls.clone(),
            note: args.note.clone(),
        };
        let effective = self.effective()?;
        let mut kept = None;
        let mut fields = args.fields.clone();
        if let Some(id) = &args.request {
            match self.requests.kept_for(id, vendetta_protocol::now_ms()) {
                Some((requester, names)) if save::is_mine(who, &requester) => {
                    fields = save::kept_as(names, &fields)?;
                    kept = Some(id.clone());
                }
                Some(_) => return Err(error(ErrorCode::NotFound, "no such request")),
                None => return self.check_asked(who, &effective, id, &args, stop),
            }
        }
        check_save(&args.title, fields.iter().map(String::as_str), &details)?;
        let target = self.save_target(
            who,
            &effective,
            args.scheme.as_deref(),
            &args.vault,
            &args.title,
            stop,
        )?;
        self.provider_takes(who, &target, &args.title, &fields, stop)?;
        let answer = SecretSaveCheckAnswer {
            scheme: target.scheme.clone(),
            vault: name_of(&target.vault),
            held: kept.is_some(),
            request: kept,
        };
        // A held value waits on its own card.
        let Who::Agent(agent) = who else {
            return Ok(answer);
        };
        if answer.held || !args.ask || self.save_at_once(who, &effective, &target).is_some() {
            return Ok(answer);
        }
        let open = self.open_save(
            agent,
            &target,
            &args.title,
            fields,
            details,
            args.reason.as_deref(),
        )?;
        let id = open.request.id.clone();
        let (vault, granted) = self.save_decided(open, until(args.wait_ms), stop)?;
        self.save_stands(&granted, false)?;
        Ok(SecretSaveCheckAnswer {
            vault: vault.unwrap_or(answer.vault),
            request: Some(id),
            ..answer
        })
    }

    /// [`Self::save_check`] on a request the owner was asked: whether the
    /// worker holds its value, else whether the value may be made now.
    fn check_asked(
        &self,
        who: &Who,
        effective: &Policy,
        id: &str,
        args: &SecretSaveCheckArgs,
        stop: &AtomicBool,
    ) -> Result<SecretSaveCheckAnswer> {
        let open = self.own_request(id, |requester| save::is_mine(who, requester))?;
        let save = save::saves(&open)?;
        let valued = open.held.as_ref().map(|held| !held.fields.is_empty());
        if valued == Some(true) {
            if !args.fields.is_empty() {
                save::same_save(&save, &save.title, args.fields.iter())?;
            }
            return Ok(SecretSaveCheckAnswer {
                scheme: save.scheme,
                vault: open.vault.unwrap_or(save.vault),
                held: true,
                request: Some(id.to_owned()),
            });
        }
        let (vault, granted) = self.save_decided(open, until(args.wait_ms), stop)?;
        if valued.is_none() {
            return Err(save::spent());
        }
        // None named: the field every command names by itself.
        let default = [DEFAULT_FIELD.to_owned()];
        let fields = if args.fields.is_empty() {
            &default[..]
        } else {
            &args.fields
        };
        save::same_save(&save, &args.title, fields.iter())?;
        self.save_stands(&granted, false)?;
        let vault = vault.unwrap_or(save.vault);
        // Asked a while ago: it may be locked by now.
        self.save_target(
            who,
            effective,
            Some(&save.scheme),
            &vault.id,
            &save.title,
            stop,
        )?;
        Ok(SecretSaveCheckAnswer {
            scheme: save.scheme,
            vault,
            held: false,
            request: Some(id.to_owned()),
        })
    }
}
