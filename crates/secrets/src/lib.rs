//! Secrets (docs/dev/plans/secrets.md; docs/protocol.md, "Secrets"): the
//! worker's policy, grants, approval requests, and audit, over the password
//! managers plugins serve as `secrets-SCHEME`. Values pass through here only
//! in a call's answer: never into a file, an event, a log, or an error.
//! The worker gives [`Secrets`] its [`Providers`]: the plugins serving each
//! scheme, the admin's over a person's link, and what the sharing store gives.

mod ask_cli;
mod asks;
mod caller;
pub mod cli;
pub mod exec;
mod github_app;
pub mod methods;
mod origin;
pub mod page;
pub mod policy;
pub mod requests;
pub mod sealed;
mod sight;
pub mod store;
pub mod sweep;

use anyhow::{Result, bail, ensure};
use requests::{Decision, Held, Open, Requests, Resolved};
use std::{
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use store::Store;
use vendetta_protocol::{
    Event,
    secrets::{
        Access, Actor, AgentRef, AllowEntry, AuditAction, AuditEntry, AuditItem, Changed,
        ConfigReference, ConfirmSubject, DEFAULT_FIELD, DEFAULT_PROJECT_MINUTES, DEFAULT_WAIT_MS,
        DecideArgs, Described, ErrorCode, Found, Grant, GrantItem, GrantedBy, Item,
        MAX_PROJECT_MINUTES, MAX_REASON, MAX_REFERENCES, MAX_SEARCH, MAX_WAIT_MS, Policy,
        PolicyView, ProviderClaim, ProviderState, ProviderStatus, ProviderSummary,
        REQUEST_LIFETIME_MS, RequestState, RequestedItem, RevealArgs, RevealedValue, SaveArgs,
        SaveTarget, Scope, SearchArgs, SearchResult, SecretRef, SecretRequest, SecretValue,
        StatusAnswer, Subject, UrlsArgs, VaultName,
    },
};

/// A session grant's longest life (the owner's, 2026-11-18).
pub(crate) const SESSION_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// How long `secret_config` waits for its provider by default, and at most.
pub(crate) const CONFIG_WAIT: Duration = Duration::from_secs(30);
pub(crate) const MAX_CONFIG_WAIT: Duration = Duration::from_secs(60);
/// A project grant's minute; `VENDETTA_TEST_SECRETS_MINUTE_MS` in a test, which waits for one
/// to end.
fn project_minute_ms() -> u64 {
    let minute = vendetta_protocol::deadline("SECRETS_MINUTE", Duration::from_secs(60));
    u64::try_from(minute.as_millis()).unwrap_or(60_000)
}
/// Search results when the caller names no limit.
const SEARCH_DEFAULT: usize = 20;
/// The program a fill's audit entries and cards name.
pub const FILL_PROGRAM: &str = "type_secret";
/// A request's command as shown, at most.
const MAX_COMMAND: usize = 200;

/// Who calls, as the control server found from the kernel's peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    /// The owner's terminal (the owner gate), or the worker itself.
    Owner,
    /// A supervised plugin: whether it holds `approves_secrets`, and whether
    /// it is the app plugin as well, which alone sets or confirms policy.
    Plugin {
        name: String,
        approves: bool,
        apps: bool,
    },
    /// The nearest agent of this worker's among the caller and its ancestors.
    Agent(AgentRef),
}

/// What the worker asks its providers: `providers.rs` for the plugins
/// serving `secrets-SCHEME`, or the admin's over a person's link; a fixture
/// in tests. `asker` says who asks, from which sandbox project, and for a
/// reveal or save how it was let through: what the admin answers and audits.
pub trait Providers: Send + Sync {
    /// Each scheme served, with its plugin.
    fn served(&self) -> Vec<(String, String)>;
    /// Whether `scheme`'s provider runs on demand and is down now: a
    /// background read keeps what it said last.
    fn asleep(&self, _scheme: &str) -> bool {
        false
    }
    fn status(&self, scheme: &str, asker: &Asker, stop: &AtomicBool) -> Result<ProviderStatus>;
    fn search(
        &self,
        scheme: &str,
        args: &SearchArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<SearchResult>;
    fn describe(
        &self,
        reference: &SecretRef,
        wait: Duration,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<Described>;
    fn reveal(
        &self,
        scheme: &str,
        args: &RevealArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<SecretValue>;
    fn save(&self, scheme: &str, args: &SaveArgs, asker: &Asker, stop: &AtomicBool)
    -> Result<Item>;
    /// The login URLs an item lists, for a fill's origin check.
    fn urls(
        &self,
        _scheme: &str,
        _args: &UrlsArgs,
        _asker: &Asker,
        _stop: &AtomicBool,
    ) -> Result<Vec<String>> {
        Err(error(
            ErrorCode::Failed,
            "this password manager lists no URLs",
        ))
    }
    /// What the sharing store gives an agent of this worker's beside the
    /// policy: the entries of the sandbox project it runs in.
    fn given(&self, _agent: &AgentRef) -> Given {
        Given::default()
    }
    /// The schemes the admin's provider serves here for `project`: on a
    /// person's worker, those none of its own plugins serves.
    fn admin_schemes(&self, _project: Option<&str>) -> Vec<String> {
        Vec::new()
    }
    /// Whether the admin's provider serves `scheme` here for `project`.
    fn admin_serves(&self, _scheme: &str, _project: Option<&str>) -> bool {
        false
    }
}

pub(crate) use sight::Sight;
pub use sight::{Asker, Context, Given, target_of};

/// How a coordinator's plugin is named on a worker it is relayed to.
pub const COORDINATOR_PLUGIN: &str = "coordinator-";

/// The plugin a person's worker names as the admin's provider in its trusted list.
pub const ADMIN_PLUGIN: &str = "admin";

pub type Publish = Box<dyn Fn(&Event) + Send + Sync>;
pub type Alert = Arc<dyn Fn(&str, &str) + Send + Sync>;
pub type Notify = Box<dyn Fn(&str, &str) + Send + Sync>;
pub type ReadConfig = Box<dyn Fn() -> Result<policy::FromConfig> + Send + Sync>;
pub type ConfigPath = Box<dyn Fn() -> std::path::PathBuf + Send + Sync>;

pub struct Secrets {
    store: Mutex<Option<Store>>,
    dir: std::path::PathBuf,
    requests: Requests,
    providers: Box<dyn Providers>,
    config: ReadConfig,
    /// The config file the worker runs with, which the page's switches edit.
    config_path: ConfigPath,
    publish: Mutex<Option<Publish>>,
    alert: Mutex<Option<Alert>>,
    /// The pending config hash the owner was last alerted of.
    alerted: Mutex<Option<String>>,
    /// The `{ secret }` references the coordinator's `coordinator.toml` names,
    /// as its last relayed plugin told them; `None` until one does.
    coordinator: Mutex<Option<Vec<ConfigReference>>>,
    /// Sends an agent, by conversation key, a one-line notice.
    notify: Mutex<Option<Notify>>,
    /// Held while a decision is made.
    deciding: Mutex<()>,
    /// The credentials synced through this worker's coordinator, for the page.
    synced: Mutex<Option<Arc<dyn Synced>>>,
    owner_agents: Mutex<Option<Arc<dyn OwnerAgents>>>,
}

/// A synced credential as the page shows it (docs/dev/plugin-ui-secrets.md, `synced`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncedRow {
    pub name: String,
    pub version: u64,
    /// How many workers hold it.
    pub holders: usize,
    /// Whether this worker holds it, and so may give it.
    pub here: bool,
    /// Enrolled workers that do not, as `(id, name)`: each waits for the owner.
    pub pending: Vec<(String, String)>,
}

/// What the worker gives the page of its synced credentials: `None` from a
/// worker that has joined no coordinator.
pub trait Synced: Send + Sync {
    fn list(&self) -> Option<Vec<SyncedRow>>;
    /// The owner gives worker `worker` (an id) credential `name`.
    fn approve(&self, name: &str, worker: &str) -> Result<()>;
}

/// What waits for a confirmation: its hash, and the card's lines as
/// `(title, detail)`.
pub type Waiting = (String, Vec<(String, String)>);

/// What the worker gives the card confirming `[owner] agents_may`
/// (`secret_confirm` with subject `owner_agents`).
pub trait OwnerAgents: Send + Sync {
    /// What waits for the owner: its hash and the card's lines, `None` when
    /// nothing does.
    fn waiting(&self) -> Result<Option<Waiting>>;
    /// The owner confirms what `hash` names, refused when something else waits now.
    fn confirm(&self, hash: &str) -> Result<()>;
}

pub(crate) use vendetta_protocol::now_ms;

/// A new id: `prefix` and 16 random hex digits.
fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 8];
    let read = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes));
    if read.is_err() {
        bytes = (now_ms() ^ u64::from(std::process::id()) << 40).to_be_bytes();
    }
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{prefix}{hex}")
}

fn error(code: ErrorCode, words: &str) -> anyhow::Error {
    coded(code, words)
}

/// The error text a failed call answers with: a code, then words that name
/// no value and none of the provider's own output beyond its code.
pub fn coded(code: ErrorCode, words: &str) -> anyhow::Error {
    if words.is_empty() {
        anyhow::anyhow!("{}", code.as_str())
    } else {
        anyhow::anyhow!("{}: {words}", code.as_str())
    }
}

/// At most `max` characters, control characters as spaces.
fn cut(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// What a read call asks: `secret_request` and `secret_reveal`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ask {
    pub references: Vec<SecretRef>,
    pub reason: Option<String>,
    pub command: Vec<String>,
    pub wait_ms: Option<u64>,
    pub request: Option<String>,
    /// The owner's terminal: read outside the vaults agents see without a card.
    pub any_vault: bool,
}

/// What a fill asks: `secret_fill`, for the agent its caller token names.
#[derive(Clone, Debug)]
pub(crate) struct Fill {
    /// The item to read, or `ask`'s label in its place.
    pub reference: Option<SecretRef>,
    pub ask: Option<String>,
    /// The page's URL; only its scheme and host are used and kept.
    pub origin: String,
    pub reason: Option<String>,
    pub wait_ms: Option<u64>,
    pub request: Option<String>,
}

/// What a save asks: `secret_save`.
#[derive(Clone, Debug, Default)]
pub(crate) struct SaveAsk {
    pub scheme: String,
    pub vault: String,
    pub title: String,
    pub held: Held,
    pub reason: Option<String>,
    pub wait_ms: Option<u64>,
    pub request: Option<String>,
}

/// What became of an [`Ask`].
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub state: RequestState,
    pub request: Option<String>,
    pub granted: Option<GrantedBy>,
    pub items: Vec<Resolved>,
}

impl Secrets {
    pub fn new(
        dir: std::path::PathBuf,
        providers: Box<dyn Providers>,
        config: ReadConfig,
        config_path: ConfigPath,
    ) -> Self {
        Self {
            store: Mutex::new(None),
            dir,
            requests: Requests::default(),
            providers,
            config,
            config_path,
            publish: Mutex::new(None),
            alert: Mutex::new(None),
            alerted: Mutex::new(None),
            coordinator: Mutex::new(None),
            notify: Mutex::new(None),
            deciding: Mutex::new(()),
            synced: Mutex::new(None),
            owner_agents: Mutex::new(None),
        }
    }

    /// Where secrets events go: the worker's control server.
    /// The worker's synced credentials, for the page.
    pub fn install_synced(&self, synced: Arc<dyn Synced>) {
        *self.synced.lock().unwrap() = Some(synced);
    }

    /// The worker's `[owner] agents_may`, for its confirmation card.
    pub fn install_owner_agents(&self, owner_agents: Arc<dyn OwnerAgents>) {
        *self.owner_agents.lock().unwrap() = Some(owner_agents);
    }

    pub(crate) fn owner_agents(&self) -> Result<Arc<dyn OwnerAgents>> {
        self.owner_agents.lock().unwrap().clone().ok_or_else(|| {
            anyhow::anyhow!("This worker confirms [owner] agents_may at its terminal")
        })
    }

    pub(crate) fn synced(&self) -> Option<Arc<dyn Synced>> {
        self.synced.lock().unwrap().clone()
    }

    pub fn install(&self, publish: Publish) {
        *self.publish.lock().unwrap() = Some(publish);
    }

    /// Runs the upkeep: each minute, ends requests and grants past their
    /// time; every few seconds, alerts the owner of config secrets waiting
    /// for confirmation. `notify` sends an agent, by conversation key, a
    /// decision's one-line notice, never holding up the decision.
    pub fn start(&'static self, alert: Alert, notify: Notify) -> Result<()> {
        *self.alert.lock().unwrap() = Some(alert);
        *self.notify.lock().unwrap() = Some(notify);
        vendetta_instance::Builder::new()
            .name("vendetta-secrets".into())
            .spawn(move || {
                let heartbeat =
                    vendetta_protocol::Heartbeat::new("Secrets upkeep", Duration::from_secs(120));
                let mut last_prune = Instant::now() - Duration::from_secs(120);
                loop {
                    heartbeat.beat();
                    if last_prune.elapsed() >= Duration::from_secs(60) {
                        self.upkeep(now_ms());
                        last_prune = Instant::now();
                    }
                    self.check_pending();
                    std::thread::sleep(Duration::from_secs(5));
                }
            })?;
        Ok(())
    }

    /// Process keys whose provider named their conversation: their grants follow.
    pub fn renamed(&self, pairs: &[(String, String)]) {
        if pairs.is_empty() {
            return;
        }
        let changed = self
            .with_store(|store| {
                let changed = store.rename(pairs);
                if changed {
                    store.save_grants()?;
                }
                Ok(changed)
            })
            .unwrap_or(false);
        if changed {
            self.changed(&[Changed::Grants]);
        }
    }

    /// Deleted conversations, or ended unnamed processes: their grants end.
    pub fn forget(&self, gone: impl Fn(&str) -> bool) {
        let changed = self
            .with_store(|store| {
                let changed = store.prune(now_ms(), &gone);
                if changed {
                    store.save_grants()?;
                }
                Ok(changed)
            })
            .unwrap_or(false);
        if changed {
            self.changed(&[Changed::Grants]);
        }
    }

    fn with_store<T>(&self, work: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let mut store = self.store.lock().unwrap();
        if store.is_none() {
            *store = Some(Store::open(&self.dir)?);
        }
        work(store.as_mut().unwrap())
    }

    fn changed(&self, changed: &[Changed]) {
        page::touch(changed);
        if let Some(publish) = self.publish.lock().unwrap().as_ref() {
            publish(&Event::Secrets {
                changed: changed.to_vec(),
            });
        }
    }

    fn alert(&self, title: &str, text: &str) {
        let alert = self.alert.lock().unwrap().clone();
        if let Some(alert) = alert {
            alert(title, text);
        }
    }

    fn audit(&self, store: &mut Store, entry: AuditEntry) {
        if let Err(error) = store.audit(entry) {
            eprintln!("Secrets audit not written: {error:#}");
        }
    }

    fn entry(action: AuditAction, actor: Actor, outcome: &str) -> AuditEntry {
        AuditEntry {
            seq: 0,
            at_ms: now_ms(),
            action,
            actor,
            items: Vec::new(),
            granted: None,
            scope: None,
            program: None,
            origin: None,
            access: None,
            label: None,
            reason: None,
            person: None,
            outcome: outcome.to_owned(),
        }
    }

    /// Config's secrets as the file reads now, with config's part as far as
    /// confirmed, the apps' part, and what waits.
    pub(crate) fn policy_view(&self) -> Result<PolicyView> {
        // An unreadable config grants nothing of its own.
        let current = self.current().unwrap_or_default();
        self.with_store(|store| {
            Ok(PolicyView {
                config: policy::tightened(&current.policy, &store.confirmed.policy),
                app: store.app.clone(),
                effective: policy::merged(
                    &policy::tightened(&current.policy, &store.confirmed.policy),
                    &store.app,
                ),
                config_pending: policy::pending(&current, &store.confirmed, &self.claims(&current)),
            })
        })
    }

    /// Each provider serving now, with the command its table runs.
    fn claims(&self, current: &policy::FromConfig) -> Vec<ProviderClaim> {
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

    /// The providers trusted now, by scheme and plugin: Vendetta's own Proton
    /// Pass as shipped, and those the owner confirmed. An impostor serving a
    /// scheme first is never called with a reference or a value.
    pub fn trusted_providers(&self) -> Vec<(String, String)> {
        self.trusted_for(&Asker::default())
    }

    /// As [`Self::trusted_providers`], with the admin's provider as it
    /// serves `asker` on a person's worker.
    fn trusted_for(&self, asker: &Asker) -> Vec<(String, String)> {
        let current = self.current().unwrap_or_default();
        let claims = self.claims(&current);
        let confirmed = self
            .with_store(|store| Ok(store.confirmed.providers.clone()))
            .unwrap_or_default();
        let mut trusted: Vec<(String, String)> = claims
            .into_iter()
            .filter(|claim| policy::provider_trusted(claim, &confirmed))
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

    /// Refuses a scheme no trusted provider serves now.
    fn trusted(&self, scheme: &str, asker: &Asker) -> Result<()> {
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
            return Err(error(
                ErrorCode::Unavailable,
                &format!(
                    "the provider of {scheme} waits for the owner's `vendetta secret confirm`"
                ),
            ));
        }
        Err(error(
            ErrorCode::Unavailable,
            &format!("no plugin serves secrets-{scheme}"),
        ))
    }

    /// Whether messaging plugin `platform` shows and decides approval cards:
    /// off in config's `[secrets]`, the apps' part, or its own table's
    /// `secret_approvals` wins.
    pub(crate) fn approvals_on(&self, platform: &str) -> bool {
        let current = self.current().unwrap_or_default();
        !current.approvals_off.iter().any(|off| off == platform)
            && self
                .effective()
                .is_ok_and(|policy| policy::approvals_on(&policy, platform))
    }

    fn effective(&self) -> Result<Policy> {
        Ok(self.policy_view()?.effective)
    }

    /// Alerts the owner once for each new pending config.
    pub(crate) fn check_pending(&self) {
        let Ok(view) = self.policy_view() else {
            return;
        };
        let hash = view
            .config_pending
            .as_ref()
            .map(|pending| pending.hash.clone());
        self.end_stale_confirmations(ConfirmSubject::Secrets, hash.as_deref());
        self.check_owner_agents();
        let mut alerted = self.alerted.lock().unwrap();
        if *alerted == hash {
            return;
        }
        alerted.clone_from(&hash);
        drop(alerted);
        self.changed(&[Changed::Policy]);
        if hash.is_some() {
            self.alert(
                "Vendetta secrets",
                "The config's secrets changed; confirm with `vendetta secret confirm`",
            );
        }
    }

    /// Ends requests and grants past their time.
    pub(crate) fn upkeep(&self, now_ms: u64) {
        let expired = self.requests.expire(now_ms);
        let pruned = self
            .with_store(|store| {
                for open in &expired {
                    let mut entry = Self::entry(
                        AuditAction::Expire,
                        open.request.requester.clone(),
                        ErrorCode::Expired.as_str(),
                    );
                    entry.items = audit_items(&open.items);
                    self.audit(store, entry);
                }
                let ended: Vec<Grant> = store
                    .grants
                    .iter()
                    .filter(|grant| grant.expires_ms.is_some_and(|end| end <= now_ms))
                    .cloned()
                    .collect();
                for grant in ended {
                    let actor = match &grant.subject {
                        Subject::Conversation { key } => Actor::Agent(AgentRef {
                            conversation_key: key.clone(),
                            title: None,
                            provider: None,
                            project: None,
                            sandbox: None,
                            person: None,
                        }),
                        Subject::Project { .. } => Actor::Owner,
                    };
                    let mut entry = Self::entry(AuditAction::Expire, actor, "ok");
                    entry.items = grant_items(&grant.items);
                    entry.scope = Some(grant.scope);
                    entry.granted = Some(GrantedBy::Grant {
                        grant: grant.id.clone(),
                    });
                    let _ = store.audit(entry);
                }
                let pruned = store.prune(now_ms, |_| false);
                if pruned {
                    store.save_grants()?;
                }
                Ok(pruned)
            })
            .unwrap_or(false);
        let mut changed = Vec::new();
        if !expired.is_empty() {
            changed.extend([Changed::Requests, Changed::Audit]);
        }
        if pruned {
            changed.push(Changed::Grants);
        }
        if !changed.is_empty() {
            self.changed(&changed);
        }
    }

    // ---- Methods ----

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
    fn resolve(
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
    fn within_visible(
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

    /// How an agent's reads are covered without asking, if they are.
    fn covered(
        &self,
        store: &Store,
        effective: &Policy,
        agent: &AgentRef,
        items: &[Resolved],
        now_ms: u64,
    ) -> Option<GrantedBy> {
        let project = agent.project.as_deref().unwrap_or_default();
        let mut grant: Option<String> = None;
        let mut allow = false;
        for resolved in items {
            let item = &resolved.described.item;
            let field = &resolved.described.field;
            if let Some(found) = store.grants.iter().find(|grant| {
                grant.access == Access::Read
                    && grant.expires_ms.is_none_or(|end| end > now_ms)
                    && subject_is(&grant.subject, agent)
                    && grant.items.iter().any(|granted| {
                        granted.scheme == resolved.scheme()
                            && granted.vault_id == item.vault.id
                            && granted.item_id.as_deref() == Some(item.id.as_str())
                            && granted.field.as_deref().is_none_or(|named| named == field)
                    })
            }) {
                grant.get_or_insert_with(|| found.id.clone());
            } else if policy::allows(effective, resolved.scheme(), item, field, project) {
                allow = true;
            } else if !effective.yolo {
                return None;
            }
        }
        Some(match (grant, allow) {
            (Some(grant), _) => GrantedBy::Grant { grant },
            (None, true) => GrantedBy::Allow,
            (None, false) => GrantedBy::Yolo,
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
            self.with_store(|store| Ok(self.covered(store, &effective, agent, &items, now)))?;
        if let Some(granted) = covered {
            return Ok(Asked {
                state: RequestState::Granted,
                request: None,
                granted: Some(granted),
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

    /// Opens an approval request for the owner, audited and alerted.
    fn open_request(
        &self,
        requester: Actor,
        items: Vec<Resolved>,
        ask: &Ask,
        scopes: Vec<Scope>,
        title: &str,
    ) -> Result<Open> {
        self.open_request_for(requester, items, None, ask, scopes, title)
    }

    /// As [`Self::open_request`], for a save with its values held.
    fn open_request_for(
        &self,
        requester: Actor,
        items: Vec<Resolved>,
        save: Option<(SaveTarget, Held)>,
        ask: &Ask,
        scopes: Vec<Scope>,
        title: &str,
    ) -> Result<Open> {
        let now = now_ms();
        let (save, held) = match save {
            Some((target, held)) => (Some(target), Some(held)),
            None => (None, None),
        };
        let reason = ask
            .reason
            .as_deref()
            .map(|reason| cut(reason, MAX_REASON))
            .filter(|reason| !reason.is_empty());
        let command = (!ask.command.is_empty()).then(|| cut(&ask.command.join(" "), MAX_COMMAND));
        let request = SecretRequest {
            id: new_id("r-"),
            access: if save.is_some() {
                Access::Save
            } else {
                Access::Read
            },
            at_ms: now,
            expires_ms: now + REQUEST_LIFETIME_MS,
            requester,
            items: items
                .iter()
                .map(|resolved| RequestedItem {
                    reference: resolved.reference.clone(),
                    provider: resolved.scheme().to_owned(),
                    vault: resolved.described.item.vault.name.clone(),
                    title: resolved.described.item.title.clone(),
                    kind: resolved.described.item.kind.clone(),
                    field: resolved.described.field.clone(),
                })
                .collect(),
            save,
            ask: None,
            confirm: None,
            reason: reason.clone(),
            command,
            scopes,
        };
        self.with_store(|store| {
            let mut entry = Self::entry(AuditAction::Request, request.requester.clone(), "pending");
            entry.items = audit_items(&items);
            if let Some(save) = &request.save {
                entry.items.push(save_item(save));
            }
            entry.reason = reason;
            self.audit(store, entry);
            Ok(())
        })?;
        let open = Open {
            request,
            items,
            decision: None,
            settled_ms: None,
            held,
            vault: None,
            answer: None,
            waiting: 0,
            used: false,
        };
        self.requests.add(open.clone());
        self.changed(&[Changed::Requests, Changed::Audit]);
        let what = match &open.request.save {
            Some(save) => format!("asks to save {} to {}", save.title, save.vault.name),
            None => {
                let names: Vec<&str> = open
                    .items
                    .iter()
                    .map(|resolved| resolved.described.item.title.as_str())
                    .collect();
                format!("asks for {}", names.join(", "))
            }
        };
        self.alert(
            title,
            &format!("{}: `vendetta secret requests`", cut(&what, 160)),
        );
        Ok(open)
    }

    /// The caller's own request `id`: another's is not found; one the worker
    /// no longer knows (it expired long ago, or the worker restarted) expired.
    fn own_request(&self, id: &str, mine: impl Fn(&Actor) -> bool) -> Result<Open> {
        match self.requests.get(id) {
            None => Err(error(ErrorCode::Expired, "")),
            Some(open) if mine(&open.request.requester) => Ok(open),
            Some(_) => Err(error(ErrorCode::NotFound, "no such request")),
        }
    }

    /// A decision as it stands now: the grant or allow entry it gave must
    /// still exist and cover the items (a once grant used, or one revoked,
    /// no longer reads), else it is expired.
    fn still_granted(&self, agent: &AgentRef, mut asked: Asked) -> Result<Asked> {
        if asked.state != RequestState::Granted {
            return Ok(asked);
        }
        let effective = self.effective()?;
        let now = now_ms();
        let covered =
            self.with_store(|store| Ok(self.covered(store, &effective, agent, &asked.items, now)))?;
        match covered {
            Some(granted) => asked.granted = Some(granted),
            None => {
                asked.state = RequestState::Expired;
                asked.granted = None;
            }
        }
        Ok(asked)
    }

    /// What covers a read now, a once grant used up in the same store edit,
    /// before any provider call, so two calls at once never both read it.
    fn claim(&self, agent: &AgentRef, items: &[Resolved]) -> Result<GrantedBy> {
        let effective = self.effective()?;
        let now = now_ms();
        let claimed = self.with_store(|store| {
            let Some(granted) = self.covered(store, &effective, agent, items, now) else {
                return Ok(None);
            };
            if let GrantedBy::Grant { grant } = &granted
                && store
                    .grants
                    .iter()
                    .any(|found| found.id == *grant && found.scope == Scope::Once)
            {
                store.grants.retain(|found| found.id != *grant);
                store.save_grants()?;
            }
            Ok(Some(granted))
        })?;
        claimed.ok_or_else(|| error(ErrorCode::Expired, ""))
    }

    fn await_decision(&self, open: Open, until: Instant, stop: &AtomicBool) -> Asked {
        let decision = self.requests.wait(&open.request.id, until, stop);
        let (state, granted) = match decision {
            None => (RequestState::Pending, None),
            Some(Decision::Allowed(granted)) => (RequestState::Granted, Some(granted)),
            Some(Decision::Denied) => (RequestState::Denied, None),
            Some(Decision::Expired) => (RequestState::Expired, None),
        };
        Asked {
            state,
            request: Some(open.request.id),
            granted,
            items: open.items,
        }
    }

    /// How the owner's terminal reads: at once in a vault agents see; with
    /// `any_vault` in any other; else after a card the owner decides (owner
    /// decision on review finding 5, 2026-11-18).
    fn owner_grant(&self, ask: &Ask, stop: &AtomicBool) -> Result<(Vec<Resolved>, GrantedBy)> {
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
    fn reveal_for(
        &self,
        who: &Who,
        ask: &Ask,
        origin: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<(Vec<RevealedValue>, GrantedBy)> {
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
        let (actor, items, granted) = match who {
            Who::Owner => {
                let (items, granted) = self.owner_grant(ask, stop)?;
                (Actor::Owner, items, granted)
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
                let granted = self.claim(agent, &asked.items)?;
                (Actor::Agent(agent.clone()), asked.items, granted)
            }
            Who::Plugin { .. } => bail!("owner_only: secret_reveal is not for plugins"),
        };
        let mut values = Vec::new();
        let mut outcome = Ok(());
        for resolved in &items {
            let item = &resolved.described.item;
            match self.providers.reveal(
                resolved.scheme(),
                &RevealArgs {
                    vault: item.vault.id.clone(),
                    item: item.id.clone(),
                    field: resolved.described.field.clone(),
                    reason: reason.clone().unwrap_or_else(|| "Vendetta".to_owned()),
                },
                &Asker::of(who).granted(Some(granted.clone()), program.clone()),
                stop,
            ) {
                Ok(value) => values.push(RevealedValue {
                    reference: resolved.reference.clone(),
                    value,
                }),
                Err(failed) => {
                    outcome = Err(failed);
                    break;
                }
            }
        }
        let code = match &outcome {
            Ok(()) => "ok".to_owned(),
            Err(failed) => ErrorCode::of(&format!("{failed:#}"))
                .unwrap_or(ErrorCode::Failed)
                .as_str()
                .to_owned(),
        };
        self.with_store(|store| {
            // A once grant ends at the call that used it.
            if let GrantedBy::Grant { grant } = &granted
                && store
                    .grants
                    .iter()
                    .any(|found| found.id == *grant && found.scope == Scope::Once)
            {
                store.grants.retain(|found| found.id != *grant);
                store.save_grants()?;
            }
            let mut entry = Self::entry(AuditAction::Reveal, actor.clone(), &code);
            entry.items = audit_items(&items);
            entry.granted = Some(granted.clone());
            entry.program = program.clone();
            entry.origin = origin.map(str::to_owned);
            entry.reason = reason;
            self.audit(store, entry);
            Ok(())
        })?;
        let program_words = program;
        self.changed(&[Changed::Audit, Changed::Grants]);
        if matches!(who, Who::Owner) {
            let what: Vec<String> = items
                .iter()
                .map(|resolved| {
                    format!(
                        "{} ({})",
                        resolved.described.item.title, resolved.described.item.vault.name
                    )
                })
                .collect();
            self.alert(
                "Vendetta secrets",
                &cut(
                    &format!(
                        "Your terminal read {}{}{}",
                        what.join(", "),
                        program_words
                            .map(|p| format!(" for {p}"))
                            .unwrap_or_default(),
                        if outcome.is_ok() {
                            ""
                        } else {
                            ", which failed"
                        }
                    ),
                    280,
                ),
            );
        }
        outcome?;
        Ok((values, granted))
    }

    /// `secret_save`: a new item, at once for the owner's terminal, in a
    /// `save_vaults` vault, or with YOLO; else once the owner allows it, into
    /// the vault the owner picks. The values wait in memory meanwhile.
    pub(crate) fn save(
        &self,
        who: &Who,
        ask: SaveAsk,
        stop: &AtomicBool,
    ) -> Result<(SecretRef, Item, GrantedBy)> {
        let reason = ask
            .reason
            .as_deref()
            .map(|reason| cut(reason, MAX_REASON))
            .filter(|reason| !reason.is_empty());
        let wait = Duration::from_millis(ask.wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS));
        let until = Instant::now() + wait;
        let agent = match who {
            Who::Agent(agent) => Some(agent),
            Who::Owner => None,
            Who::Plugin { .. } => bail!("owner_only: secret_save is for agents and the owner"),
        };
        let asker = Asker::of(who);
        let (scheme, vault, title, held, granted) = match &ask.request {
            Some(id) => {
                // Asked again: the held values and the owner's pick.
                let open = self.own_request(id, |requester| match agent {
                    Some(agent) => requester_is(requester, agent),
                    None => *requester == Actor::Owner,
                })?;
                let save = open
                    .request
                    .save
                    .clone()
                    .ok_or_else(|| error(ErrorCode::NotFound, "no such save request"))?;
                let (vault, held, granted) = self.saved_after(open, until, stop)?;
                (
                    save.scheme,
                    vault.unwrap_or(save.vault),
                    save.title,
                    held,
                    granted,
                )
            }
            None => {
                check_save(&ask)?;
                self.trusted(&ask.scheme, &asker)?;
                let status = self.providers.status(&ask.scheme, &asker, stop)?;
                match status.state {
                    ProviderState::Ready => {}
                    ProviderState::Locked => return Err(error(ErrorCode::Locked, "")),
                    ProviderState::SignedOut => return Err(error(ErrorCode::SignedOut, "")),
                    ProviderState::Error => return Err(error(ErrorCode::Failed, "")),
                }
                let effective = self.effective()?;
                let sight = Sight::of(&effective, who, &*self.providers);
                let name = |vault: &vendetta_protocol::secrets::Vault| VaultName {
                    id: vault.id.clone(),
                    name: vault.name.clone(),
                };
                let sees = |vault: &vendetta_protocol::secrets::Vault| {
                    agent.is_none() || sight.whole(&ask.scheme, &name(vault))
                };
                let matching: Vec<&vendetta_protocol::secrets::Vault> = status
                    .vaults
                    .iter()
                    .filter(|vault| vault.id == ask.vault || vault.name == ask.vault)
                    .filter(|vault| sees(vault))
                    .collect();
                let chosen = match matching.as_slice() {
                    [] => return Err(error(ErrorCode::NotFound, "")),
                    [vault] => *vault,
                    _ => return Err(error(ErrorCode::Ambiguous, "")),
                };
                if !chosen.writable {
                    return Err(error(ErrorCode::ReadOnly, ""));
                }
                let at_once = match agent {
                    None => Some(GrantedBy::Owner),
                    // A vault the admin gives this person saves only after a card.
                    Some(_)
                        if !self
                            .providers
                            .admin_serves(&ask.scheme, asker.project.as_deref())
                            && policy::selects(
                                &effective.save_vaults,
                                &ask.scheme,
                                &name(chosen),
                            ) =>
                    {
                        Some(GrantedBy::Allow)
                    }
                    Some(_)
                        if effective.yolo
                            && !self
                                .providers
                                .admin_serves(&ask.scheme, asker.project.as_deref()) =>
                    {
                        Some(GrantedBy::Yolo)
                    }
                    Some(_) => None,
                };
                match (at_once, agent) {
                    (Some(granted), _) => (
                        ask.scheme.clone(),
                        name(chosen),
                        ask.title.clone(),
                        ask.held.clone(),
                        granted,
                    ),
                    (None, None) => bail!("The owner's terminal saves at once"),
                    (None, Some(agent)) => {
                        // The owner may pick another vault agents see and the
                        // provider's session writes; the agent's first.
                        let mut vaults = vec![name(chosen)];
                        vaults.extend(
                            status
                                .vaults
                                .iter()
                                .filter(|vault| {
                                    vault.writable && vault.id != chosen.id && sees(vault)
                                })
                                .map(name),
                        );
                        let target = SaveTarget {
                            provider: status.name.clone(),
                            scheme: ask.scheme.clone(),
                            vault: name(chosen),
                            title: ask.title.clone(),
                            fields: ask.held.fields.keys().cloned().collect(),
                            vaults,
                        };
                        let open = self.open_request_for(
                            Actor::Agent(agent.clone()),
                            Vec::new(),
                            Some((target, ask.held.clone())),
                            &Ask {
                                reason: ask.reason.clone(),
                                ..Ask::default()
                            },
                            vec![Scope::Once],
                            agent.title.as_deref().unwrap_or("An agent"),
                        )?;
                        let (vault, held, granted) = self.saved_after(open, until, stop)?;
                        (
                            ask.scheme.clone(),
                            vault.unwrap_or_else(|| name(chosen)),
                            ask.title.clone(),
                            held,
                            granted,
                        )
                    }
                }
            }
        };
        let outcome = self.providers.save(
            &scheme,
            &SaveArgs {
                vault: vault.id.clone(),
                title: title.clone(),
                username: held.username.clone(),
                urls: held.urls.clone(),
                fields: held.fields,
                note: held.note.clone(),
                reason: reason.clone().unwrap_or_else(|| "Vendetta".to_owned()),
            },
            &Asker::of(who).granted(Some(granted.clone()), None),
            stop,
        );
        let code = match &outcome {
            Ok(_) => "ok".to_owned(),
            Err(failed) => ErrorCode::of(&format!("{failed:#}"))
                .unwrap_or(ErrorCode::Failed)
                .as_str()
                .to_owned(),
        };
        self.with_store(|store| {
            // The once grant a decision gave is used up.
            if let GrantedBy::Grant { grant } = &granted {
                store.grants.retain(|found| found.id != *grant);
                store.save_grants()?;
            }
            let mut entry = Self::entry(AuditAction::Save, actor_of(who), &code);
            entry.items = vec![AuditItem {
                scheme: scheme.clone(),
                vault: vault.name.clone(),
                title: title.clone(),
                field: None,
            }];
            entry.granted = Some(granted.clone());
            entry.reason = reason;
            self.audit(store, entry);
            Ok(())
        })?;
        self.changed(&[Changed::Audit, Changed::Grants]);
        let item = outcome?;
        // Names when they are unique, else the provider's ids, so the
        // reference a save answers is never ambiguous.
        let vault_part = match self.providers.status(&scheme, &asker, stop) {
            Ok(status)
                if status
                    .vaults
                    .iter()
                    .filter(|found| found.name == vault.name)
                    .count()
                    == 1 =>
            {
                vault.name.clone()
            }
            _ => vault.id.clone(),
        };
        let alike = self.providers.search(
            &scheme,
            &SearchArgs {
                query: title.clone(),
                vaults: Some(vec![vault.id.clone()]),
                limit: MAX_SEARCH,
            },
            &asker,
            stop,
        );
        let title_part = match alike {
            Ok(found)
                if found
                    .items
                    .iter()
                    .filter(|found| found.title == title)
                    .count()
                    <= 1 =>
            {
                title.clone()
            }
            _ => item.id.clone(),
        };
        let reference = SecretRef::new(&scheme, &vault_part, &title_part, None)?;
        Ok((reference, item, granted))
    }

    /// Waits for the owner on a save request: the vault picked, the held
    /// values (taken, so they are saved once), and how it was granted.
    fn saved_after(
        &self,
        open: Open,
        until: Instant,
        stop: &AtomicBool,
    ) -> Result<(Option<VaultName>, Held, GrantedBy)> {
        let id = open.request.id.clone();
        let asked = self.await_decision(open, until, stop);
        match asked.state {
            RequestState::Granted => {}
            RequestState::Pending => {
                return Err(error(ErrorCode::Pending, &format!("request {id}")));
            }
            RequestState::Denied => return Err(error(ErrorCode::Denied, "")),
            RequestState::Expired => return Err(error(ErrorCode::Expired, "")),
        }
        let settled = self
            .requests
            .get(&id)
            .ok_or_else(|| error(ErrorCode::Expired, ""))?;
        let granted = asked.granted.unwrap_or(GrantedBy::Owner);
        // The save grant the decision gave must stand (not revoked or
        // expired), and is used up here, before the provider is called.
        if let GrantedBy::Grant { grant } = &granted {
            let now = now_ms();
            let stood = self.with_store(|store| {
                let stands = store.grants.iter().any(|found| {
                    found.id == *grant
                        && found.access == Access::Save
                        && found.expires_ms.is_none_or(|end| end > now)
                });
                if stands {
                    store.grants.retain(|found| found.id != *grant);
                    store.save_grants()?;
                }
                Ok(stands)
            })?;
            if !stood {
                self.requests.take_held(&id);
                return Err(error(ErrorCode::Expired, ""));
            }
        }
        let held = self
            .requests
            .take_held(&id)
            .ok_or_else(|| error(ErrorCode::Expired, "its values were saved already"))?;
        Ok((settled.vault, held, granted))
    }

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
    fn decide_save(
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
    fn notice(&self, open: &Open, allowed: bool) {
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
            };
            let text = if allowed {
                format!("Vendetta: the owner confirmed {what} (request {id}).")
            } else {
                format!("Vendetta: the owner did not confirm {what} (request {id}).")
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
        let text = if allowed {
            format!(
                "Vendetta: the owner allowed your secret request {id} ({}); run the command again with --request {id}.",
                cut(&what, 120)
            )
        } else {
            format!(
                "Vendetta: the owner denied your secret request {id} ({}).",
                cut(&what, 120)
            )
        };
        let notify = self.notify.lock().unwrap();
        if let Some(notify) = notify.as_ref() {
            notify(&agent.conversation_key, &text);
        }
    }

    /// The owner's own card: allowed for that one read, no grant kept.
    fn decide_owners(&self, who: &Who, open: &Open, args: &DecideArgs) -> Result<Option<String>> {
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
    /// `hash` named them.
    pub(crate) fn confirm(&self, who: &Who, hash: &str) -> Result<()> {
        let actor = actor_of(who);
        let current = self.current()?;
        self.with_store(|store| {
            let pending = policy::pending(&current, &store.confirmed, &self.claims(&current))
                .ok_or_else(|| anyhow::anyhow!("Nothing waits for confirmation"))?;
            ensure!(
                pending.hash == hash,
                "changed: the config differs from what you reviewed; review it again"
            );
            // Providers confirmed before stay so while restarting.
            let mut providers = store.confirmed.providers.clone();
            for claim in self.claims(&current) {
                if !providers.contains(&claim) {
                    providers.push(claim);
                }
            }
            let mut references = current.references.clone();
            // While no coordinator plugin has told this worker its references,
            // those confirmed before stay so.
            if self.coordinator.lock().unwrap().is_none() {
                references.extend(
                    store
                        .confirmed
                        .references
                        .iter()
                        .filter(|found| found.plugin.starts_with(COORDINATOR_PLUGIN))
                        .cloned(),
                );
            }
            store.confirmed = store::Confirmed {
                policy: current.policy.clone(),
                references,
                providers,
            };
            store.save_confirmed()?;
            self.audit(store, Self::entry(AuditAction::Policy, actor, "ok"));
            Ok(())
        })?;
        *self.alerted.lock().unwrap() = None;
        self.changed(&[Changed::Policy, Changed::Audit]);
        Ok(())
    }

    /// Config's secrets as they read now: the worker's config file's, and the
    /// references its coordinator's `coordinator.toml` names.
    fn current(&self) -> Result<policy::FromConfig> {
        let mut current = (self.config)()?;
        current
            .references
            .retain(|found| !found.plugin.starts_with(COORDINATOR_PLUGIN));
        if let Some(coordinator) = &*self.coordinator.lock().unwrap() {
            current.references.extend(coordinator.iter().cloned());
        }
        Ok(current)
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

fn actor_of(who: &Who) -> Actor {
    match who {
        Who::Owner => Actor::Owner,
        Who::Plugin { name, .. } => Actor::Plugin {
            name: name.clone(),
            path: Vec::new(),
        },
        Who::Agent(agent) => Actor::Agent(agent.clone()),
    }
}

fn subject_is(subject: &Subject, agent: &AgentRef) -> bool {
    match subject {
        Subject::Conversation { key } => *key == agent.conversation_key,
        Subject::Project { name, person } => {
            agent.project.as_deref() == Some(name.as_str()) && *person == agent.person
        }
    }
}

/// A call that picks up a request names the references the owner decided on, in any
/// order: the answer is the request's items, so another reference would get another's
/// value. The field defaults as a reference reads.
fn same_references(references: &[SecretRef], open: &Open) -> Result<()> {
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

fn requester_is(requester: &Actor, agent: &AgentRef) -> bool {
    matches!(requester, Actor::Agent(found) if found.conversation_key == agent.conversation_key)
}

fn audit_item(scheme: &str, described: &Described) -> AuditItem {
    let Item { vault, title, .. } = &described.item;
    AuditItem {
        scheme: scheme.to_owned(),
        vault: vault.name.clone(),
        title: title.clone(),
        field: Some(described.field.clone()),
    }
}

/// A save's own bounds: a title, 1 to 8 fields of at most 16 KiB each.
fn check_save(ask: &SaveAsk) -> Result<()> {
    ensure!(
        !ask.title.trim().is_empty()
            && ask.title.len() <= 256
            && !ask.title.chars().any(char::is_control),
        "A save's title is 1 to 256 bytes, no control characters"
    );
    ensure!(
        (1..=MAX_REFERENCES).contains(&ask.held.fields.len()),
        "A save names 1 to {MAX_REFERENCES} fields"
    );
    for (name, value) in &ask.held.fields {
        ensure!(
            !name.is_empty() && name.len() <= 64 && !name.chars().any(char::is_control),
            "A field's name is 1 to 64 bytes"
        );
        if value.expose().len() > vendetta_protocol::secrets::MAX_VALUE {
            return Err(error(ErrorCode::TooLarge, ""));
        }
    }
    ensure!(
        ask.held.note.as_ref().is_none_or(|note| note.len() <= 1024),
        "A note is at most 1,024 bytes"
    );
    Ok(())
}

fn save_item(save: &SaveTarget) -> AuditItem {
    AuditItem {
        scheme: save.scheme.clone(),
        vault: save.vault.name.clone(),
        title: save.title.clone(),
        field: None,
    }
}

fn grant_items(items: &[GrantItem]) -> Vec<AuditItem> {
    items
        .iter()
        .map(|item| AuditItem {
            scheme: item.scheme.clone(),
            vault: item.vault.clone(),
            title: item.title.clone().unwrap_or_default(),
            field: item.field.clone(),
        })
        .collect()
}

fn audit_items(items: &[Resolved]) -> Vec<AuditItem> {
    items
        .iter()
        .map(|resolved| audit_item(resolved.scheme(), &resolved.described))
        .collect()
}

#[cfg(test)]
mod tests;
