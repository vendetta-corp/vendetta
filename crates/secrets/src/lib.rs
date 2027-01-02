//! Secrets (docs/dev/plans/secrets.md; docs/protocol.md, "Secrets"): the
//! worker's policy, grants, approval requests, and audit, over the password
//! managers plugins serve as `secrets-SCHEME`. Values pass through here only
//! in a call's answer: never into a file, an event, a log, or an error.
//! The worker gives [`Secrets`] its [`Providers`]: the plugins serving each
//! scheme, the admin's over a person's link, and what the sharing store gives.

mod answer;
mod ask_cli;
mod asks;
mod caller;
pub mod cli;
pub mod client;
pub mod exec;
mod github_app;
mod handing;
pub mod methods;
mod origin;
pub mod plugin_api;
pub mod policy;
pub mod requests;
pub mod sealed;
mod sight;
pub mod store;
pub mod sweep;

pub use asks::{secrets_confirm_hash, verify_secrets_confirm_hash, worded_secrets};
pub use requests::OPEN_TOTAL;

mod decide;
mod policy_ops;
mod reveal;
mod save;
mod save_target;
use anyhow::{Result, bail, ensure};
use requests::{Added, Decision, Held, Open, Requests, Resolved};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use store::Store;
#[cfg(test)]
use vendetta_protocol::secrets::{ConfirmSubject, ProviderState};
use vendetta_protocol::{
    Event,
    secrets::{
        Access, Actor, AgentRef, AllowEntry, AuditAction, AuditEntry, AuditItem, Changed,
        ConfigChange, ConfigReference, DEFAULT_WAIT_MS, DecideArgs, Described, ErrorCode, Grant,
        GrantItem, GrantedBy, Item, MAX_REASON, MAX_WAIT_MS, PluginReference, Policy,
        ProviderClaim, ProviderStatus, REQUEST_LIFETIME_MS, RequestState, RequestedItem,
        RevealArgs, SaveArgs, SaveTarget, Saved, Scope, SearchArgs, SearchResult, SecretRef,
        SecretRequest, SecretValue, Subject, UrlsArgs,
    },
};

/// A session grant's longest life (the owner's, 2026-11-18).
pub(crate) const SESSION_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// How long `secret_config` waits for its provider by default, and at most.
pub(crate) const CONFIG_WAIT: Duration = Duration::from_secs(30);
pub(crate) const MAX_CONFIG_WAIT: Duration = Duration::from_secs(60);
/// A project grant's minute; `VENDETTA_TEST_SECRETS_MINUTE_MS` in a test, which waits for one
/// to end.
pub(crate) fn project_minute_ms() -> u64 {
    let minute = vendetta_protocol::deadline("SECRETS_MINUTE", Duration::from_secs(60));
    u64::try_from(minute.as_millis()).unwrap_or(60_000)
}
/// Search results when the caller names no limit.
pub(crate) const SEARCH_DEFAULT: usize = 20;
/// The program a fill's audit entries and cards name.
pub const FILL_PROGRAM: &str = "type_secret";
/// A request's command as shown, at most.
const MAX_COMMAND: usize = 200;
/// How often the config is looked at for secrets that wait for the owner; `VENDETTA_TEST_SECRETS_PENDING_MS`
/// in a test.
const PENDING_EVERY: Duration = Duration::from_secs(5);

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
    /// Each command `plugin` serving `scheme` runs now or starts with next, as
    /// [`policy::command`] reads the table it was started with: none when not known.
    fn started(&self, scheme: &str, plugin: &str) -> Vec<Vec<String>>;
    /// Whether `plugin` is enabled here, running or not.
    fn enabled(&self, _plugin: &str) -> bool {
        false
    }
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
    fn save(
        &self,
        scheme: &str,
        args: &SaveArgs,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> Result<Saved>;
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
    /// What `scheme`'s provider is for the items a plugin keeps
    /// ([`plugin_api`]): none, plain, or one that serves `update` and owners.
    fn plugin_provider(&self, _scheme: &str) -> plugin_api::Provider {
        plugin_api::Provider::None
    }
    /// A call of `scheme`'s provider on behalf of plugin `on_behalf`
    /// (`secrets::on_behalf_of`), or of the worker itself.
    fn plugin_call(
        &self,
        scheme: &str,
        _method: &str,
        _args: serde_json::Value,
        _on_behalf: Option<&str>,
        _stop: &AtomicBool,
    ) -> Result<serde_json::Value> {
        Err(error(
            ErrorCode::Unavailable,
            &format!("no provider serves {scheme}://"),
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
    /// Whether `scheme` is the coordinator's, reached over the link, not this worker's own.
    fn forwarded(&self, _scheme: &str) -> bool {
        false
    }
}

/// Whether a save into a vault the provider does not list yet creates it: only `local://`
/// does, and an agent only where this worker keeps it itself (not the coordinator's, not
/// the admin's), so no approval is asked for a vault that cannot be made.
pub(crate) fn creates_vault(scheme: &str, agent: bool, forwarded: bool, admin: bool) -> bool {
    scheme == "local" && (!agent || (!forwarded && !admin))
}

pub use asks::Command;
pub use handing::Handing;
pub use policy_ops::Readable;
pub(crate) use sight::Sight;
pub use sight::{Asker, Context, Given, target_of};

/// The first part of the path of a reference a plugin declared.
pub const DECLARED_PATH: &str = "references";

/// A worker's secrets as the host of its plugins' own items: its providers,
/// and the references its plugins declared, read once confirmed.
pub(crate) struct Hosted<'a>(&'a Secrets);

impl plugin_api::Provide for Hosted<'_> {
    fn provider(&self, scheme: &str) -> plugin_api::Provider {
        self.0.providers.plugin_provider(scheme)
    }
    fn call(
        &self,
        scheme: &str,
        method: &str,
        args: serde_json::Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<serde_json::Value> {
        // A provider is trusted before it is asked anything.
        self.0.trusted(scheme, &Asker::default())?;
        self.0
            .providers
            .plugin_call(scheme, method, args, on_behalf, stop)
    }
}

impl plugin_api::Declared for Hosted<'_> {
    fn declare(&self, plugin: &str, references: Vec<PluginReference>) -> Result<()> {
        self.0.declare_plugin_references(plugin, references);
        Ok(())
    }
    fn read(
        &self,
        plugin: &str,
        reference: &SecretRef,
        wait: Duration,
        stop: &AtomicBool,
    ) -> Result<SecretValue> {
        self.0.config_value(plugin, reference, wait, stop)
    }
}

/// How a coordinator's plugin is named on a worker it is relayed to.
pub const COORDINATOR_PLUGIN: &str = "coordinator-";

/// The plugin a person's worker names as the admin's provider in its trusted list.
pub const ADMIN_PLUGIN: &str = "admin";

pub type Publish = Box<dyn Fn(&Event) + Send + Sync>;
pub type Alert = Arc<dyn Fn(&str, &str) + Send + Sync>;
pub type Notify = Box<dyn Fn(&str, &str) + Send + Sync>;
/// Tells the owner a line wherever they hear of the worker, each chat platform's
/// root chat included.
pub type Tell = Arc<dyn Fn(&str) + Send + Sync>;
pub type ReadConfig = Box<dyn Fn() -> Result<policy::FromConfig> + Send + Sync>;

/// How long plugins, providers and the coordinator have after a start to tell
/// the worker what they read.
pub const TOLD_LATE: Duration = Duration::from_secs(120);

pub struct Secrets {
    pub(crate) store: Mutex<Option<Store>>,
    pub(crate) dir: std::path::PathBuf,
    pub(crate) requests: Requests,
    pub(crate) providers: Box<dyn Providers>,
    pub(crate) config: ReadConfig,
    pub(crate) publish: Mutex<Option<Publish>>,
    /// Whether the worker is stopping, and so keeps no value.
    pub(crate) stopping: Mutex<Option<fn() -> bool>>,
    pub(crate) alert: Mutex<Option<Alert>>,
    pub(crate) tell: Mutex<Option<Tell>>,
    /// The pending config hash the owner was last alerted of.
    pub(crate) alerted: Mutex<Option<String>>,
    /// The `{ secret }` references the coordinator's `coordinator.toml` names,
    /// as its last relayed plugin told them; `None` until one does.
    pub(crate) coordinator: Mutex<Option<Vec<ConfigReference>>>,
    /// Sends an agent, by conversation key, a one-line notice.
    pub(crate) notify: Mutex<Option<Notify>>,
    /// Held while a decision is made.
    pub(crate) deciding: Mutex<()>,
    pub(crate) owner_agents: Mutex<Option<Arc<dyn OwnerAgents>>>,
    /// The references each plugin of this worker reads that it did not save
    /// (`plugin_secret_references`), as config references the owner confirms.
    pub(crate) declared: Mutex<std::collections::BTreeMap<String, Vec<ConfigReference>>>,
    /// When each provider that waits for the owner last served.
    pub(crate) served: Mutex<Vec<(ProviderClaim, Instant)>>,
    pub(crate) started: Instant,
    /// How long what was told before a restart stands with nobody telling it again.
    pub(crate) late: Duration,
}

/// What the worker gives the card confirming `[owner] agents_may` and the
/// coordinator's shared launch settings (`secret_confirm` with subject `owner_agents`).
pub trait OwnerAgents: Send + Sync {
    /// What waits for the owner, as the card's lines; none when nothing does.
    fn waiting(&self) -> Result<Vec<ConfigChange>>;
    /// The owner confirms the lines `hash` names
    /// ([`vendetta_protocol::secrets::changes_hash`]), refused when others
    /// wait now.
    fn confirm(&self, hash: &str) -> Result<()>;
    /// What the owner denied last, by its hash, kept across restarts: it
    /// waits on, and is not put before them again.
    fn denied(&self) -> Option<String>;
    fn deny(&self, hash: Option<&str>);
    /// Whether an app shows the owner the worker's own card, and pushes it.
    fn in_an_app(&self) -> bool;
    /// Whether the coordinator, had it references, would have told them by
    /// now: linked for [`TOLD_LATE`], or none is joined.
    fn coordinator_told(&self) -> bool {
        false
    }
    /// This worker's name, as the owner knows it.
    fn worker(&self) -> String;
    /// What the card names, after "asks you to confirm", for `changes`.
    fn title(&self, _changes: &[ConfigChange]) -> &'static str {
        vendetta_protocol::secrets::ConfirmSubject::OwnerAgents.title()
    }
}

pub(crate) use vendetta_protocol::now_ms;

/// A new id: `prefix` and 16 random hex digits, a request's as
/// `vendetta_protocol::secrets::valid_request_id` knows it.
pub(crate) fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 8];
    let read = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes));
    if read.is_err() {
        bytes = (now_ms() ^ u64::from(std::process::id()) << 40).to_be_bytes();
    }
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{prefix}{hex}")
}

pub(crate) fn error(code: ErrorCode, words: &str) -> anyhow::Error {
    coded(code, words)
}

/// The error text a failed call answers with: a code, then words that name
/// no value and none of the provider's own output; the code's own when empty.
pub fn coded(code: ErrorCode, words: &str) -> anyhow::Error {
    let words = if words.is_empty() {
        code.words()
    } else {
        words
    };
    anyhow::anyhow!("{}: {words}", code.as_str())
}

/// A whole command, of which a card shows at most [`MAX_COMMAND`] characters, hashed
/// word by word; `None` for none.
pub(crate) fn command_hash(command: &[String]) -> Option<[u8; 32]> {
    let mut digest = Sha256::new();
    for word in command {
        digest.update(word.len().to_le_bytes());
        digest.update(word);
    }
    (!command.is_empty()).then(|| digest.finalize().into())
}

/// At most `max` characters, control characters as spaces.
pub(crate) fn cut(text: &str, max: usize) -> String {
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
    /// `None`: the one provider with a vault of that name the caller sees.
    pub scheme: Option<String>,
    pub vault: String,
    pub title: String,
    pub held: Held,
    pub reason: Option<String>,
    pub wait_ms: Option<u64>,
    pub request: Option<String>,
    /// Only keep the values: see [`vendetta_protocol::secrets::SecretSaveArgs::hold`].
    pub hold: bool,
    /// The fields named without a value, for one the worker holds as `request`.
    pub named: Vec<String>,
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
    pub fn new(dir: std::path::PathBuf, providers: Box<dyn Providers>, config: ReadConfig) -> Self {
        Self {
            store: Mutex::new(None),
            dir,
            requests: Requests::default(),
            providers,
            config,
            publish: Mutex::new(None),
            stopping: Mutex::new(None),
            alert: Mutex::new(None),
            tell: Mutex::new(None),
            alerted: Mutex::new(None),
            coordinator: Mutex::new(None),
            notify: Mutex::new(None),
            deciding: Mutex::new(()),
            owner_agents: Mutex::new(None),
            declared: Mutex::default(),
            served: Mutex::default(),
            started: Instant::now(),
            late: vendetta_protocol::deadline("SECRETS_TOLD", TOLD_LATE),
        }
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

    /// Where secrets events go, and whether the worker is `stopping`: its
    /// control server's.
    pub fn install(&self, publish: Publish, stopping: fn() -> bool) {
        *self.publish.lock().unwrap() = Some(publish);
        *self.stopping.lock().unwrap() = Some(stopping);
    }

    /// Runs the upkeep: each minute, ends requests and grants past their
    /// time; every few seconds, alerts the owner of config secrets waiting
    /// for confirmation. `notify` sends an agent, by conversation key, a
    /// decision's one-line notice, never holding up the decision.
    pub fn start(&'static self, alert: Alert, tell: Tell, notify: Notify) -> Result<()> {
        *self.alert.lock().unwrap() = Some(alert);
        *self.tell.lock().unwrap() = Some(tell);
        *self.notify.lock().unwrap() = Some(notify);
        vendetta_instance::Builder::new()
            .name("vendetta-secrets".into())
            .spawn(move || {
                let heartbeat = vendetta_protocol_rt::Heartbeat::new(
                    "Secrets upkeep",
                    Duration::from_secs(120),
                );
                let mut last_prune = Instant::now() - Duration::from_secs(120);
                loop {
                    heartbeat.beat();
                    if last_prune.elapsed() >= Duration::from_secs(60) {
                        self.upkeep(now_ms());
                        last_prune = Instant::now();
                    }
                    self.check_pending();
                    std::thread::sleep(vendetta_protocol::timer("SECRETS_PENDING", PENDING_EVERY));
                }
            })?;
        Ok(())
    }

    /// Process keys whose provider named their conversation: their grants, requests,
    /// and kept values follow.
    pub fn renamed(&self, pairs: &[(String, String)]) {
        if pairs.is_empty() {
            return;
        }
        if self.requests.rename(pairs) {
            self.changed(&[Changed::Requests]);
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

    pub(crate) fn with_store<T>(&self, work: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let mut store = self.store.lock().unwrap();
        if store.is_none() {
            *store = Some(Store::open(&self.dir)?);
        }
        work(store.as_mut().unwrap())
    }

    pub(crate) fn changed(&self, changed: &[Changed]) {
        if let Some(publish) = self.publish.lock().unwrap().as_ref() {
            publish(&Event::Secrets {
                changed: changed.to_vec(),
            });
        }
    }

    /// Alerts the owner.
    pub fn alert(&self, title: &str, text: &str) {
        let alert = self.alert.lock().unwrap().clone();
        if let Some(alert) = alert {
            alert(title, text);
        }
    }

    pub(crate) fn audit(&self, store: &mut Store, entry: AuditEntry) {
        if let Err(error) = store.audit(entry) {
            eprintln!("Secrets audit not written: {error:#}");
        }
    }

    pub(crate) fn entry(action: AuditAction, actor: Actor, outcome: &str) -> AuditEntry {
        AuditEntry {
            seq: 0,
            at_ms: now_ms(),
            action,
            actor,
            items: Vec::new(),
            granted: None,
            also: Vec::new(),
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
                            worker: None,
                        }),
                        Subject::Project { .. } => Actor::Owner,
                    };
                    let mut entry = Self::entry(AuditAction::Expire, actor, "ok");
                    entry.items = grant_items(&grant.items);
                    entry.scope = Some(grant.scope);
                    entry.granted = Some(GrantedBy::grant(&grant.id));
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

    /// Puts `open` before the owner and `entry` in the audit: true with it; else false
    /// with the open request its call waits on, neither audited nor alerted again.
    pub(crate) fn add_request(&self, open: Open, entry: AuditEntry) -> Result<(Open, bool)> {
        let added = self.with_store(|store| {
            let added = self.requests.add(open);
            if matches!(added, Added::New(_)) {
                self.audit(store, entry);
            }
            Ok(added)
        })?;
        match added {
            Added::New(open) => {
                self.changed(&[Changed::Requests, Changed::Audit]);
                Ok((*open, true))
            }
            Added::Again(same) => Ok((*same, false)),
            Added::Full => Err(error(
                ErrorCode::Failed,
                "too many requests wait for the owner already; wait for the owner's answer to them before asking for more",
            )),
        }
    }

    pub(crate) fn open_request(
        &self,
        requester: Actor,
        items: Vec<Resolved>,
        ask: &Ask,
        scopes: Vec<Scope>,
        title: &str,
    ) -> Result<Open> {
        self.open_request_for(requester, items, None, ask, scopes, title)
    }

    /// As [`Self::open_request`], for a save with its values held, or none
    /// yet when it is asked for ahead of the command that mints them.
    pub(crate) fn open_request_for(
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
        let mut entry = Self::entry(AuditAction::Request, request.requester.clone(), "pending");
        entry.items = audit_items(&items);
        if let Some(save) = &request.save {
            entry.items.push(save_item(save));
        }
        entry.reason = reason;
        let open = Open {
            request,
            items,
            decision: None,
            settled_ms: None,
            held,
            vault: None,
            answer: None,
            handing: false,
            command: command_hash(&ask.command),
            waiting: 0,
            counted: false,
            unheard: false,
            used: false,
            from: Vec::new(),
        };
        let (open, new) = self.add_request(open, entry)?;
        if !new {
            return Ok(open);
        }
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
    pub(crate) fn own_request(&self, id: &str, mine: impl Fn(&Actor) -> bool) -> Result<Open> {
        if let Some(card) = self
            .requests
            .moved_to(id)
            .filter(|card| mine(&card.requester))
        {
            let text = format!(
                "its value is on request {} now: go on with that one",
                card.id
            );
            return Err(error(ErrorCode::Expired, &text));
        }
        match self.requests.get(id) {
            None => Err(error(
                ErrorCode::Expired,
                "the worker has neither this request nor a value for it any more: it expired, was used, or the worker restarted",
            )),
            Some(open) if mine(&open.request.requester) => Ok(open),
            Some(_) => Err(error(ErrorCode::NotFound, "no such request")),
        }
    }

    /// A decision as it stands now: the grant or allow entry it gave must
    /// still exist and cover the items (a once grant used, or one revoked,
    /// no longer reads), else it is expired.
    pub(crate) fn await_decision(&self, open: Open, until: Instant, stop: &AtomicBool) -> Asked {
        let decision = self
            .requests
            .wait(&open.request.id, open.counted, until, stop);
        // Decided as its caller went: nobody was told.
        if decision.is_none()
            && let Some((open, allowed)) = self.requests.take_unheard(&open.request.id)
        {
            self.notice(&open, allowed);
        }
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
}

pub(crate) fn actor_of(who: &Who) -> Actor {
    match who {
        Who::Owner => Actor::Owner,
        Who::Plugin { name, .. } => Actor::Plugin {
            name: name.clone(),
            path: Vec::new(),
        },
        Who::Agent(agent) => Actor::Agent(agent.clone()),
    }
}

pub(crate) fn subject_is(subject: &Subject, agent: &AgentRef) -> bool {
    match subject {
        Subject::Conversation { key } => *key == agent.conversation_key,
        Subject::Project { name, person } => {
            agent.project.as_deref() == Some(name.as_str()) && *person == agent.person
        }
    }
}

pub(crate) fn requester_is(requester: &Actor, agent: &AgentRef) -> bool {
    matches!(requester, Actor::Agent(found) if found.conversation_key == agent.conversation_key)
}

pub(crate) fn audit_item(scheme: &str, described: &Described) -> AuditItem {
    let Item { vault, title, .. } = &described.item;
    AuditItem {
        scheme: scheme.to_owned(),
        vault: vault.name.clone(),
        title: title.clone(),
        field: Some(described.field.clone()),
    }
}

pub(crate) fn save_item(save: &SaveTarget) -> AuditItem {
    AuditItem {
        scheme: save.scheme.clone(),
        vault: save.vault.name.clone(),
        title: save.title.clone(),
        field: None,
    }
}

pub(crate) fn grant_items(items: &[GrantItem]) -> Vec<AuditItem> {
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

pub(crate) fn audit_items(items: &[Resolved]) -> Vec<AuditItem> {
    items
        .iter()
        .map(|resolved| audit_item(resolved.scheme(), &resolved.described))
        .collect()
}

#[cfg(test)]
mod grant_tests;
#[cfg(test)]
mod handing_tests;
#[cfg(test)]
mod open_tests;
#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
mod restart_tests;
#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod tests;
