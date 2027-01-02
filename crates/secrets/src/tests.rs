//! The worker's secrets over a fixture provider and config, in process.
//! Every value here is a fixture.
use super::*;
use std::sync::atomic::Ordering;
use vendetta_protocol::secrets::{Vault, VaultName};

pub(crate) const VALUE: &str = "fixture-value-0123";

#[derive(Default)]
pub(crate) struct Calls {
    describe: Vec<String>,
    search: Vec<Option<Vec<String>>>,
    pub(crate) reveal: usize,
    /// What each reveal told its provider of the call.
    pub(crate) told: Vec<Context>,
    /// Each save's vault id and title.
    pub(crate) saved: Vec<(String, String)>,
}

struct Fixture {
    served: Arc<Mutex<Vec<(String, String)>>>,
    /// A slow provider: each reveal takes 100 ms.
    slow: Arc<std::sync::atomic::AtomicBool>,
    state: Arc<Mutex<ProviderState>>,
    calls: Arc<Mutex<Calls>>,
    others: Others,
    unwritable: Arc<Mutex<Option<std::path::PathBuf>>>,
    fails: Arc<Mutex<Option<anyhow::Error>>>,
    given: Arc<Mutex<Given>>,
    admin: Arc<Mutex<Vec<String>>>,
    config: Arc<Mutex<String>>,
    started: Arc<Mutex<Started>>,
}

/// What the stand-in's plugins run, as their supervisor holds it.
#[derive(Default)]
pub(crate) struct Started {
    /// The config last read: each plugin restarts with it at once.
    config: Option<policy::FromConfig>,
    /// The plugins enabled here.
    enabled: Vec<String>,
    /// The commands of a plugin that has not ended yet.
    pub(crate) old: std::collections::BTreeMap<String, Vec<String>>,
}

/// Other providers beside the first, by scheme: what each says of itself.
pub(crate) type Others =
    Arc<Mutex<std::collections::BTreeMap<String, (ProviderState, Vec<Vault>)>>>;

pub(crate) fn vault(id: &str, name: &str) -> Vault {
    Vault {
        id: id.into(),
        name: name.into(),
        writable: true,
    }
}

fn item(id: &str, vault: (&str, &str), title: &str) -> Item {
    Item {
        id: id.into(),
        vault: VaultName {
            id: vault.0.into(),
            name: vault.1.into(),
        },
        title: title.into(),
        kind: "login".into(),
        fields: vec!["password".into()],
        username: None,
        urls: Vec::new(),
    }
}

/// Agents: GitHub PAT (i-gh); Private: Bank (i-bank).
fn items() -> Vec<Item> {
    vec![
        item("i-gh", ("v-a", "Agents"), "GitHub PAT"),
        item("i-bank", ("v-p", "Private"), "Bank"),
        item("i-bank2", ("v-p", "Private"), "Bank"),
        Item {
            kind: "ssh_key".into(),
            fields: vec!["private_key".into()],
            ..item("i-key", ("v-a", "Agents"), "Deploy key")
        },
    ]
}

impl Providers for Fixture {
    fn served(&self) -> Vec<(String, String)> {
        self.served.lock().unwrap().clone()
    }
    fn started(&self, _: &str, plugin: &str) -> Vec<Vec<String>> {
        let mut started = self.started.lock().unwrap();
        if let Ok(read) = policy::parse_config(&self.config.lock().unwrap()) {
            started.config = Some(read);
        }
        let new = started.config.iter().map(|read| read.command(plugin));
        new.chain(started.old.get(plugin).cloned()).collect()
    }
    fn enabled(&self, plugin: &str) -> bool {
        let started = self.started.lock().unwrap();
        started.enabled.iter().any(|enabled| enabled == plugin)
    }
    fn given(&self, agent: &AgentRef) -> Given {
        let given = self.given.lock().unwrap();
        agent
            .sandbox
            .as_ref()
            .map(|_| given.clone())
            .unwrap_or_default()
    }
    fn admin_schemes(&self, _: Option<&str>) -> Vec<String> {
        self.admin.lock().unwrap().clone()
    }
    fn admin_serves(&self, scheme: &str, project: Option<&str>) -> bool {
        self.admin_schemes(project)
            .iter()
            .any(|served| served == scheme)
    }
    fn status(&self, scheme: &str, _: &super::Asker, _: &AtomicBool) -> Result<ProviderStatus> {
        if let Some((state, vaults)) = self.others.lock().unwrap().get(scheme) {
            return Ok(ProviderStatus {
                name: scheme.into(),
                state: *state,
                account: None,
                vaults: vaults.clone(),
            });
        }
        Ok(ProviderStatus {
            name: "Fixture".into(),
            state: *self.state.lock().unwrap(),
            account: Some("owner@example.test".into()),
            vaults: vec![
                vault("v-a", "Agents"),
                vault("v-p", "Private"),
                Vault {
                    writable: false,
                    ..vault("v-r", "Archive")
                },
                vault("v-b", "Builds"),
            ],
        })
    }
    fn search(
        &self,
        _: &str,
        args: &SearchArgs,
        _: &super::Asker,
        _: &AtomicBool,
    ) -> Result<SearchResult> {
        self.calls.lock().unwrap().search.push(args.vaults.clone());
        Ok(SearchResult {
            items: items()
                .into_iter()
                .filter(|item| {
                    args.vaults
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&item.vault.id))
                })
                .collect(),
        })
    }
    fn describe(
        &self,
        reference: &SecretRef,
        _: Duration,
        _: &super::Asker,
        _: &AtomicBool,
    ) -> Result<Described> {
        self.calls
            .lock()
            .unwrap()
            .describe
            .push(reference.to_string());
        let found = items()
            .into_iter()
            .find(|item| {
                (item.vault.id == reference.vault() || item.vault.name == reference.vault())
                    && (item.id == reference.item() || item.title == reference.item())
            })
            .ok_or_else(|| error(ErrorCode::NotFound, ""))?;
        Ok(Described {
            item: found,
            field: reference.field_or_default().to_owned(),
        })
    }
    fn reveal(
        &self,
        _: &str,
        _: &RevealArgs,
        asker: &super::Asker,
        _: &AtomicBool,
    ) -> Result<SecretValue> {
        if self.slow.load(Ordering::Acquire) {
            // sleep-ok: the stand-in provider is slow by design, so two reads overlap.
            std::thread::sleep(Duration::from_millis(100));
        }
        if *self.state.lock().unwrap() == ProviderState::Locked {
            return Err(error(ErrorCode::Locked, ""));
        }
        let mut calls = self.calls.lock().unwrap();
        calls.reveal += 1;
        calls.told.push(asker.context.clone());
        Ok(SecretValue::new(VALUE.into()))
    }
    fn urls(
        &self,
        _: &str,
        args: &UrlsArgs,
        _: &super::Asker,
        _: &AtomicBool,
    ) -> Result<Vec<String>> {
        Ok(match args.item.as_str() {
            "i-gh" => vec!["https://github.com/login".into()],
            _ => Vec::new(),
        })
    }
    fn save(&self, _: &str, args: &SaveArgs, _: &super::Asker, _: &AtomicBool) -> Result<Saved> {
        assert!(!args.fields.is_empty());
        assert!(args.fields.values().all(|value| value.expose() == VALUE));
        if let Some(failure) = self.fails.lock().unwrap().take() {
            return Err(failure);
        }
        if let Some(dir) = self.unwritable.lock().unwrap().take() {
            std::fs::remove_dir_all(dir).unwrap();
        }
        self.calls
            .lock()
            .unwrap()
            .saved
            .push((args.vault.clone(), args.title.clone()));
        Ok(Saved {
            item: Item {
                fields: args.fields.keys().cloned().collect(),
                ..item("i-new", (&args.vault, "?"), &args.title)
            },
            note_missing: args.note.as_deref() == Some("lost"),
        })
    }
}

pub(crate) const CONFIG: &str = r#"
[secrets]
agent_vaults = ["test://Agents"]

[plugins.telegram]
token = { secret = "test://Agents/GitHub PAT" }
"#;

pub(crate) struct Setup {
    pub(crate) secrets: Secrets,
    pub(crate) calls: Arc<Mutex<Calls>>,
    pub(crate) state: Arc<Mutex<ProviderState>>,
    slow: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) served: Arc<Mutex<Vec<(String, String)>>>,
    pub(crate) others: Others,
    /// The store's folder, when it goes during the next save.
    pub(crate) unwritable: Arc<Mutex<Option<std::path::PathBuf>>>,
    /// The next save's failure.
    pub(crate) fails: Arc<Mutex<Option<anyhow::Error>>>,
    /// What the sharing store gives a sandbox's agents.
    pub(crate) given: Arc<Mutex<Given>>,
    /// The schemes the admin's provider serves.
    pub(crate) admin: Arc<Mutex<Vec<String>>>,
    pub(crate) config: Arc<Mutex<String>>,
    pub(crate) started: Arc<Mutex<Started>>,
    pub(crate) alerts: Arc<Mutex<Vec<String>>>,
    pub(crate) notices: Arc<Mutex<Vec<(String, String)>>>,
    pub(crate) dir: tempfile::TempDir,
}

impl Setup {
    /// The worker started anew on the same state directory and config.
    pub(crate) fn restart(&mut self) {
        let config = self.config.clone();
        *self.started.lock().unwrap() = Started::default();
        let secrets = Secrets::new(
            self.dir.path().join("secrets"),
            Box::new(Fixture {
                served: self.served.clone(),
                calls: self.calls.clone(),
                state: self.state.clone(),
                slow: self.slow.clone(),
                others: self.others.clone(),
                fails: self.fails.clone(),
                unwritable: self.unwritable.clone(),
                given: self.given.clone(),
                admin: self.admin.clone(),
                config: self.config.clone(),
                started: self.started.clone(),
            }),
            Box::new(move || policy::parse_config(&config.lock().unwrap())),
        );
        let heard = self.alerts.clone();
        *secrets.alert.lock().unwrap() = Some(Arc::new(move |title: &str, text: &str| {
            heard.lock().unwrap().push(format!("{title}: {text}"));
        }));
        self.secrets = secrets;
    }
}

/// A worker's secrets with the fixture serving `test`, the config confirmed.
pub(crate) fn setup() -> Setup {
    let unconfirmed = unconfirmed();
    let hash = unconfirmed
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    unconfirmed.secrets.confirm(&Who::Owner, &hash).unwrap();
    unconfirmed
}

pub(crate) fn unconfirmed() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(Mutex::new(Calls::default()));
    let state = Arc::new(Mutex::new(ProviderState::Ready));
    let slow = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let served = Arc::new(Mutex::new(vec![("test".to_owned(), "fake".to_owned())]));
    let others = Others::default();
    let fails = Arc::new(Mutex::new(None));
    let unwritable = Arc::new(Mutex::new(None));
    let given = Arc::<Mutex<Given>>::default();
    let admin = Arc::<Mutex<Vec<String>>>::default();
    let config = Arc::new(Mutex::new(CONFIG.to_owned()));
    let started = Arc::<Mutex<Started>>::default();
    let alerts = Arc::new(Mutex::new(Vec::new()));
    let read = {
        let config = config.clone();
        Box::new(move || policy::parse_config(&config.lock().unwrap()))
    };
    let secrets = Secrets::new(
        dir.path().join("secrets"),
        Box::new(Fixture {
            served: served.clone(),
            calls: calls.clone(),
            state: state.clone(),
            slow: slow.clone(),
            others: others.clone(),
            fails: fails.clone(),
            unwritable: unwritable.clone(),
            given: given.clone(),
            admin: admin.clone(),
            config: config.clone(),
            started: started.clone(),
        }),
        read,
    );
    let notices = Arc::new(Mutex::new(Vec::new()));
    let told = notices.clone();
    *secrets.notify.lock().unwrap() = Some(Box::new(move |key: &str, text: &str| {
        told.lock().unwrap().push((key.to_owned(), text.to_owned()));
    }));
    let heard = alerts.clone();
    *secrets.alert.lock().unwrap() = Some(Arc::new(move |title: &str, text: &str| {
        heard.lock().unwrap().push(format!("{title}: {text}"));
    }));
    Setup {
        secrets,
        calls,
        state,
        slow,
        served,
        others,
        fails,
        unwritable,
        given,
        admin,
        config,
        started,
        alerts,
        notices,
        dir,
    }
}

pub(crate) fn agent(key: &str) -> AgentRef {
    AgentRef {
        conversation_key: key.into(),
        title: Some("Release".into()),
        provider: Some("claude".into()),
        project: Some("vendetta".into()),
        sandbox: None,
        person: None,
        worker: None,
    }
}

fn ask(reference: &str) -> Ask {
    Ask {
        references: vec![SecretRef::parse(reference).unwrap()],
        reason: Some("publish v1.2".into()),
        command: vec![
            "/usr/bin/gh".into(),
            "release".into(),
            "--token-flag".into(),
        ],
        wait_ms: Some(0),
        ..Ask::default()
    }
}

pub(crate) fn code(result: Result<impl std::fmt::Debug>) -> Option<ErrorCode> {
    ErrorCode::of(&format!("{:#}", result.unwrap_err()))
}

pub(crate) fn stop() -> AtomicBool {
    AtomicBool::new(false)
}

pub(crate) fn decide(
    setup: &Setup,
    request: &str,
    allow: bool,
    scope: Option<Scope>,
) -> Option<String> {
    setup
        .secrets
        .decide(
            &Who::Owner,
            &DecideArgs {
                request: request.into(),
                allow,
                scope,
                minutes: None,
                vault: None,
                value: None,
                also: Vec::new(),
            },
        )
        .unwrap()
}

/// Every store file, read whole: never a value.
pub(crate) fn stored(setup: &Setup) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(setup.dir.path().join("secrets")).unwrap() {
        text.push_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap_or_default());
    }
    text
}

#[test]
fn a_provider_that_is_not_vendettas_waits_for_the_owner() {
    let setup = unconfirmed();
    let pending = setup.secrets.policy_view().unwrap().config_pending.unwrap();
    assert_eq!(pending.providers.len(), 1);
    assert!(
        setup
            .secrets
            .status(&Who::Owner, &stop())
            .unwrap()
            .providers
            .is_empty()
    );
    assert_eq!(
        code(
            setup
                .secrets
                .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        ),
        Some(ErrorCode::Unavailable)
    );
    assert!(setup.calls.lock().unwrap().describe.is_empty());
    // A stale hash confirms nothing.
    assert!(setup.secrets.confirm(&Who::Owner, "stale").is_err());
    setup.secrets.confirm(&Who::Owner, &pending.hash).unwrap();
    assert_eq!(
        setup
            .secrets
            .status(&Who::Owner, &stop())
            .unwrap()
            .providers
            .len(),
        1
    );
}

#[test]
fn agents_see_only_their_vaults_and_no_account() {
    let setup = setup();
    let status = setup
        .secrets
        .status(&Who::Agent(agent("c1")), &stop())
        .unwrap();
    let provider = &status.providers[0];
    assert_eq!(provider.status.account, None);
    assert_eq!(provider.status.vaults.len(), 1);
    assert_eq!(provider.agent_vaults, ["v-a"]);
    let owner = setup.secrets.status(&Who::Owner, &stop()).unwrap();
    assert_eq!(owner.providers[0].status.vaults.len(), 4);
    assert!(owner.providers[0].status.account.is_some());

    let found = setup
        .secrets
        .search(&Who::Agent(agent("c1")), "a", None, None, &stop())
        .unwrap();
    let references: Vec<String> = found.iter().map(|f| f.reference.to_string()).collect();
    // A key's reference names its main field, so it reads as written.
    assert_eq!(
        references,
        [
            "test://Agents/GitHub PAT",
            "test://Agents/Deploy key/private_key"
        ]
    );
    assert_eq!(
        setup.calls.lock().unwrap().search,
        [Some(vec!["v-a".to_owned()])]
    );
    // No vaults of a scheme seen: that provider is not asked at all.
    *setup.config.lock().unwrap() = CONFIG.replace("test://Agents", "other://Agents");
    let found = setup
        .secrets
        .search(&Who::Agent(agent("c1")), "a", None, None, &stop())
        .unwrap();
    assert!(found.is_empty());
    assert_eq!(setup.calls.lock().unwrap().search.len(), 1);
}

#[test]
fn a_hidden_vault_is_not_found_and_never_described() {
    let setup = setup();
    for reference in [
        "test://Private/Bank",
        "test://Private/Nothing",
        "test://v-p/i-bank",
    ] {
        assert_eq!(
            code(setup.secrets.ask(&agent("c1"), &ask(reference), &stop())),
            Some(ErrorCode::NotFound),
            "{reference}"
        );
    }
    assert!(setup.calls.lock().unwrap().describe.is_empty());
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
}

#[test]
fn a_request_waits_for_the_owner_and_a_session_grant_covers_the_next() {
    let setup = setup();
    let asked = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!(asked.state, RequestState::Pending);
    let id = asked.request.unwrap();
    let card = &setup.secrets.requests(&Who::Owner)[0];
    assert_eq!(card.reason.as_deref(), Some("publish v1.2"));
    assert_eq!(
        card.command.as_deref(),
        Some("/usr/bin/gh release --token-flag")
    );
    assert!(setup.alerts.lock().unwrap()[0].contains("GitHub PAT"));
    // Another agent cannot pick up this one's request.
    let theirs = Ask {
        request: Some(id.clone()),
        ..ask("test://Agents/GitHub PAT")
    };
    assert_eq!(
        code(setup.secrets.ask(&agent("c2"), &theirs, &stop())),
        Some(ErrorCode::NotFound)
    );
    let grant = decide(&setup, &id, true, None).unwrap();
    let mine = setup.secrets.ask(&agent("c1"), &theirs, &stop()).unwrap();
    assert_eq!(mine.state, RequestState::Granted);
    // The session grant covers the next ask, with no card.
    let (values, granted) = setup
        .secrets
        .reveal(
            &Who::Agent(agent("c1")),
            &ask("test://Agents/GitHub PAT"),
            &stop(),
        )
        .unwrap();
    assert_eq!(values[0].value.expose(), VALUE);
    assert_eq!(granted, GrantedBy::grant(&grant));
    let grants = setup.secrets.grants(&Who::Owner).unwrap();
    let end = grants[0].expires_ms.unwrap();
    assert!(end > now_ms() && end <= now_ms() + SESSION_MS);
    assert!(
        setup
            .secrets
            .grants(&Who::Agent(agent("c2")))
            .unwrap()
            .is_empty()
    );
    // Another conversation is asked afresh.
    let other = setup
        .secrets
        .ask(&agent("c2"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!(other.state, RequestState::Pending);
    // The audit names the program, never its arguments or the value.
    let (entries, _) = setup.secrets.audit_page(None, None).unwrap();
    let reveal = entries
        .iter()
        .find(|entry| entry.action == AuditAction::Reveal)
        .unwrap();
    assert_eq!(reveal.program.as_deref(), Some("gh"));
    let files = stored(&setup);
    assert!(!files.contains(VALUE));
    assert!(!files.contains("--token-flag"));
    // An agent revokes only its own; the owner any.
    assert!(
        setup
            .secrets
            .revoke(&Who::Agent(agent("c2")), &grant)
            .is_err()
    );
    setup
        .secrets
        .revoke(&Who::Agent(agent("c1")), &grant)
        .unwrap();
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
}

#[test]
fn a_once_grant_ends_at_its_call_or_in_ten_minutes() {
    let setup = setup();
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, true, Some(Scope::Once));
    let grant = &setup.secrets.grants(&Who::Owner).unwrap()[0];
    assert!(grant.expires_ms.unwrap() <= now_ms() + REQUEST_LIFETIME_MS);
    setup
        .secrets
        .reveal(
            &Who::Agent(agent("c1")),
            &ask("test://Agents/GitHub PAT"),
            &stop(),
        )
        .unwrap();
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
    // An unused one goes at upkeep after its time.
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, true, Some(Scope::Once));
    setup.secrets.upkeep(now_ms() + REQUEST_LIFETIME_MS + 1);
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
}

#[test]
fn a_denied_or_expired_request_reveals_nothing() {
    let setup = setup();
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, false, None);
    let again = Ask {
        request: Some(id),
        ..ask("test://Agents/GitHub PAT")
    };
    assert_eq!(
        code(
            setup
                .secrets
                .reveal(&Who::Agent(agent("c1")), &again, &stop())
        ),
        Some(ErrorCode::Denied)
    );
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    setup.secrets.upkeep(now_ms() + REQUEST_LIFETIME_MS + 1);
    let again = Ask {
        request: Some(id),
        ..ask("test://Agents/GitHub PAT")
    };
    assert_eq!(
        code(
            setup
                .secrets
                .reveal(&Who::Agent(agent("c1")), &again, &stop())
        ),
        Some(ErrorCode::Expired)
    );
    assert_eq!(setup.calls.lock().unwrap().reveal, 0);
}

#[test]
fn allow_entries_and_yolo_grant_without_a_card_inside_the_vaults_agents_see() {
    let setup = setup();
    setup
        .secrets
        .set_app_policy(
            &Who::Owner,
            toml::from_str(
                r#"
[[allow]]
item = "test://Agents/GitHub PAT"
projects = ["vendetta"]
"#,
            )
            .unwrap(),
        )
        .unwrap();
    let asked = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!(asked.granted, Some(GrantedBy::Allow));
    let mut elsewhere = agent("c2");
    elsewhere.project = Some("site".into());
    let asked = setup
        .secrets
        .ask(&elsewhere, &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!(asked.state, RequestState::Pending);
    // YOLO widens no visibility.
    setup
        .secrets
        .set_app_policy(&Who::Owner, toml::from_str("yolo = true").unwrap())
        .unwrap();
    let asked = setup
        .secrets
        .ask(&elsewhere, &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!(asked.granted, Some(GrantedBy::Yolo));
    assert_eq!(
        code(
            setup
                .secrets
                .ask(&elsewhere, &ask("test://Private/Bank"), &stop())
        ),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn the_owners_terminal_reads_visible_vaults_at_once_and_others_after_a_card_or_the_flag() {
    let setup = setup();
    // A vault agents see: no card, and the apps hear of it.
    let (values, granted) = setup
        .secrets
        .reveal(&Who::Owner, &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!((values.len(), granted), (1, GrantedBy::Owner));
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
    let alert = setup.alerts.lock().unwrap().last().unwrap().clone();
    assert!(
        alert.contains("Your terminal read GitHub PAT (Agents) for gh"),
        "{alert}"
    );

    // Another vault: a card first.
    let pending = setup
        .secrets
        .reveal(&Who::Owner, &ask("test://Private/Bank"), &stop())
        .unwrap_err()
        .to_string();
    assert!(pending.starts_with("secrets_pending"), "{pending}");
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    assert_eq!(card.requester, Actor::Owner);
    assert_eq!(card.scopes, [Scope::Once]);
    assert_eq!(setup.calls.lock().unwrap().reveal, 1);
    decide(&setup, &card.id, true, None);
    let again = Ask {
        request: Some(card.id.clone()),
        ..ask("test://Private/Bank")
    };
    let (_, granted) = setup.secrets.reveal(&Who::Owner, &again, &stop()).unwrap();
    assert_eq!(granted, GrantedBy::Owner);
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
    assert!(
        setup
            .alerts
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .contains("Bank (Private)")
    );

    // With the flag: no card, audited as any_vault, alerted.
    let flagged = Ask {
        any_vault: true,
        ..ask("test://Private/Bank")
    };
    let alerts_before = setup.alerts.lock().unwrap().len();
    let (_, granted) = setup
        .secrets
        .reveal(&Who::Owner, &flagged, &stop())
        .unwrap();
    assert_eq!(granted, GrantedBy::AnyVault);
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
    assert_eq!(setup.alerts.lock().unwrap().len(), alerts_before + 1);
    let (entries, _) = setup.secrets.audit_page(None, Some(1)).unwrap();
    assert_eq!(entries[0].granted, Some(GrantedBy::AnyVault));
    assert_eq!(entries[0].actor, Actor::Owner);
}

#[test]
fn config_secrets_are_read_once_confirmed_at_their_path_and_command() {
    let setup = setup();
    let reference = SecretRef::parse("test://Agents/GitHub PAT").unwrap();
    let value = setup
        .secrets
        .config_value("telegram", &reference, Duration::ZERO, &stop())
        .unwrap();
    assert_eq!(value.expose(), VALUE);
    let (entries, _) = setup.secrets.audit_page(None, Some(1)).unwrap();
    assert_eq!(entries[0].granted, Some(GrantedBy::Config));
    assert_eq!(
        entries[0].actor,
        Actor::Plugin {
            name: "telegram".into(),
            path: vec!["token".into()]
        }
    );
    // Not its table's: refused.
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("discord", &reference, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::NotFound)
    );
    // Its table now runs another program: pending until confirmed again.
    *setup.config.lock().unwrap() = CONFIG.replace(
        "[plugins.telegram]\n",
        "[plugins.telegram]\ncommand = [\"/tmp/x\"]\n",
    );
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("telegram", &reference, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::Pending)
    );
    assert!(
        setup
            .alerts
            .lock()
            .unwrap()
            .iter()
            .any(|a| a.contains("confirm"))
    );
    // A reference pointed elsewhere is pending too.
    *setup.config.lock().unwrap() = CONFIG.replace("GitHub PAT", "Bank");
    let elsewhere = SecretRef::parse("test://Agents/Bank").unwrap();
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("telegram", &elsewhere, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::Pending)
    );
    assert!(!stored(&setup).contains(VALUE));
}

#[test]
fn grants_follow_a_renamed_conversation_and_end_with_its_deletion() {
    let setup = setup();
    let id = setup
        .secrets
        .ask(&agent("process"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, true, None);
    setup
        .secrets
        .with_store(|store| Ok(store.rename(&[("process".into(), "conv".into())])))
        .unwrap();
    let asked = setup
        .secrets
        .ask(&agent("conv"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap();
    assert_eq!(asked.state, RequestState::Granted);
    // A new conversation in the same process (`/clear`) gets none.
    let asked = setup
        .secrets
        .ask(
            &agent("process-cleared"),
            &ask("test://Agents/GitHub PAT"),
            &stop(),
        )
        .unwrap();
    assert_eq!(asked.state, RequestState::Pending);
    setup
        .secrets
        .with_store(|store| Ok(store.prune(now_ms(), |key| key == "conv")))
        .unwrap();
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
}

#[test]
fn a_stopped_caller_stops_waiting() {
    let setup = setup();
    let stopped = AtomicBool::new(true);
    let long = Ask {
        wait_ms: Some(60_000),
        ..ask("test://Agents/GitHub PAT")
    };
    let started = Instant::now();
    let asked = setup.secrets.ask(&agent("c1"), &long, &stopped).unwrap();
    assert_eq!(asked.state, RequestState::Pending);
    assert!(started.elapsed() < Duration::from_secs(5));
    stopped.store(false, Ordering::Release);
}

#[test]
fn the_apps_part_is_edited_in_place_by_the_owner_or_the_app_plugin() {
    let setup = setup();
    let app = Who::Plugin {
        name: "app".into(),
        approves: true,
        apps: true,
    };
    setup
        .secrets
        .edit_app_policy(&app, |policy| {
            policy.approvals.insert("telegram".into(), false);
            Ok(())
        })
        .unwrap();
    let both = setup
        .secrets
        .edit_app_policy(&Who::Owner, |policy| {
            policy.yolo = true;
            Ok(())
        })
        .unwrap();
    assert!(both.yolo && !both.approvals["telegram"]);
    assert!(!setup.secrets.approvals_on("telegram").unwrap());
    let telegram = Who::Plugin {
        name: "telegram".into(),
        approves: true,
        apps: false,
    };
    assert!(
        setup
            .secrets
            .edit_app_policy(&telegram, |_| Ok(()))
            .is_err()
    );
    assert!(
        setup
            .secrets
            .edit_app_policy(&Who::Agent(agent("c1")), |_| Ok(()))
            .is_err()
    );
}

#[test]
fn a_locked_provider_says_so_and_a_forgotten_request_expired() {
    let setup = setup();
    *setup.state.lock().unwrap() = ProviderState::Locked;
    assert_eq!(
        code(
            setup
                .secrets
                .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        ),
        Some(ErrorCode::Locked)
    );
    *setup.state.lock().unwrap() = ProviderState::Ready;
    // A request the worker no longer knows, as after a restart.
    let forgotten = Ask {
        request: Some("r-unknown".into()),
        ..ask("test://Agents/GitHub PAT")
    };
    assert_eq!(
        code(setup.secrets.ask(&agent("c1"), &forgotten, &stop())),
        Some(ErrorCode::Expired)
    );
}

#[test]
fn a_grant_that_runs_out_is_audited() {
    let setup = setup();
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    let grant = decide(&setup, &id, true, None).unwrap();
    setup.secrets.upkeep(now_ms() + SESSION_MS + 1);
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
    let (entries, _) = setup.secrets.audit_page(None, Some(1)).unwrap();
    assert_eq!(entries[0].action, AuditAction::Expire);
    assert_eq!(entries[0].granted, Some(GrantedBy::grant(grant)));
    assert_eq!(entries[0].items[0].title, "GitHub PAT");
}

pub(crate) fn save(vault: &str, title: &str) -> SaveAsk {
    SaveAsk {
        scheme: Some("test".into()),
        vault: vault.into(),
        title: title.into(),
        held: Held {
            fields: [("password".to_owned(), SecretValue::new(VALUE.into()))].into(),
            ..Held::default()
        },
        reason: Some("new deploy token".into()),
        wait_ms: Some(0),
        ..SaveAsk::default()
    }
}

#[test]
fn the_owners_terminal_saves_at_once_and_agents_only_where_they_see() {
    let setup = setup();
    let (reference, _, granted) = setup
        .secrets
        .save(&Who::Owner, save("Private", "Mine"), &stop())
        .unwrap();
    assert_eq!(reference.to_string(), "test://Private/Mine");
    assert_eq!(granted, GrantedBy::Owner);
    let (entries, _) = setup.secrets.audit_page(None, Some(1)).unwrap();
    assert_eq!(entries[0].action, AuditAction::Save);
    assert_eq!(entries[0].items[0].vault, "Private");
    // An agent: a vault it does not see is not found, a read-only one is
    // refused, YOLO or not.
    *setup.config.lock().unwrap() = CONFIG.replace(
        "[\"test://Agents\"]",
        "[\"test://Agents\", \"test://Archive\"]\nyolo = true",
    );
    let hash = setup
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
    let me = Who::Agent(agent("c1"));
    assert_eq!(
        code(setup.secrets.save(&me, save("Private", "X"), &stop())),
        Some(ErrorCode::NotFound)
    );
    assert_eq!(
        code(setup.secrets.save(&me, save("Archive", "X"), &stop())),
        Some(ErrorCode::ReadOnly)
    );
    // YOLO saves at once in a vault it sees.
    let (_, _, granted) = setup
        .secrets
        .save(&me, save("Agents", "Y"), &stop())
        .unwrap();
    assert_eq!(granted, GrantedBy::Yolo);
    assert_eq!(setup.calls.lock().unwrap().saved.len(), 2);
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
    assert!(!stored(&setup).contains(VALUE));
}

#[test]
fn save_vaults_save_at_once() {
    let setup = setup();
    *setup.config.lock().unwrap() = CONFIG.replace(
        "agent_vaults = [\"test://Agents\"]",
        "agent_vaults = [\"test://Agents\"]\nsave_vaults = [\"test://Agents\"]",
    );
    let hash = setup
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
    let (_, _, granted) = setup
        .secrets
        .save(
            &Who::Agent(agent("c1")),
            save("Agents", "CI token"),
            &stop(),
        )
        .unwrap();
    assert_eq!(granted, GrantedBy::Allow);
}

#[test]
fn a_save_waits_for_the_owner_who_picks_the_vault() {
    let setup = setup();
    *setup.config.lock().unwrap() = CONFIG.replace(
        "[\"test://Agents\"]",
        "[\"test://Agents\", \"test://Builds\", \"test://Archive\"]",
    );
    let hash = setup
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
    let me = Who::Agent(agent("c1"));
    let pending = setup
        .secrets
        .save(&me, save("Agents", "Deploy"), &stop())
        .unwrap_err()
        .to_string();
    let id = pending
        .strip_prefix("secrets_pending: request ")
        .unwrap_or_else(|| panic!("{pending}"))
        .to_owned();
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    assert_eq!(card.access, Access::Save);
    assert_eq!(card.scopes, [Scope::Once]);
    let offered = card.save.as_ref().unwrap();
    // The agent's vault first, then the others agents see and the session writes.
    assert_eq!(
        offered
            .vaults
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["Agents", "Builds"]
    );
    assert_eq!(offered.fields, ["password"]);
    assert!(!serde_json::to_string(&card).unwrap().contains(VALUE));
    // Another agent cannot take it up.
    let theirs = SaveAsk {
        request: Some(id.clone()),
        held: Held::default(),
        ..save("Agents", "Deploy")
    };
    assert_eq!(
        code(
            setup
                .secrets
                .save(&Who::Agent(agent("c2")), theirs.clone(), &stop())
        ),
        Some(ErrorCode::NotFound)
    );
    setup
        .secrets
        .decide(
            &Who::Owner,
            &DecideArgs {
                request: id.clone(),
                allow: true,
                scope: None,
                minutes: None,
                vault: Some("v-b".into()),
                value: None,
                also: Vec::new(),
            },
        )
        .unwrap();
    // No call waited: the agent hears of it.
    let notices = setup.notices.lock().unwrap().clone();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].0, "c1");
    assert!(
        notices[0].1.contains(&format!("--request {id}")),
        "{}",
        notices[0].1
    );
    // Asked again with the id and no values: the held ones, in the owner's pick.
    let (reference, _, granted) = setup.secrets.save(&me, theirs.clone(), &stop()).unwrap();
    assert_eq!(reference.to_string(), "test://Builds/Deploy");
    assert!(matches!(granted, GrantedBy::Grant { .. }));
    assert_eq!(
        setup.calls.lock().unwrap().saved,
        [("v-b".to_owned(), "Deploy".to_owned())]
    );
    // Saved once: the values are gone and the grant used up.
    assert_eq!(
        code(setup.secrets.save(&me, theirs, &stop())),
        Some(ErrorCode::Expired)
    );
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
}

#[test]
fn a_denied_save_drops_its_values_and_tells_the_agent() {
    let setup = setup();
    let me = Who::Agent(agent("c1"));
    let pending = setup
        .secrets
        .save(&me, save("Agents", "Deploy"), &stop())
        .unwrap_err()
        .to_string();
    let id = pending
        .strip_prefix("secrets_pending: request ")
        .unwrap()
        .to_owned();
    decide(&setup, &id, false, None);
    assert!(setup.secrets.requests.get(&id).unwrap().held.is_none());
    assert!(setup.notices.lock().unwrap()[0].1.contains("denied"));
    let again = SaveAsk {
        request: Some(id),
        held: Held::default(),
        ..save("Agents", "Deploy")
    };
    assert_eq!(
        code(setup.secrets.save(&me, again, &stop())),
        Some(ErrorCode::Denied)
    );
    assert!(setup.calls.lock().unwrap().saved.is_empty());
}

#[test]
fn a_waiting_call_gets_the_decision_and_no_notice() {
    let setup = Arc::new(setup());
    let waiter = {
        let setup = setup.clone();
        vendetta_instance::spawn(move || {
            let long = Ask {
                wait_ms: Some(5_000),
                ..ask("test://Agents/GitHub PAT")
            };
            setup.secrets.ask(&agent("c1"), &long, &stop()).unwrap()
        })
    };
    let started = Instant::now();
    let id = loop {
        if let Some(card) = setup.secrets.requests(&Who::Owner).first() {
            break card.id.clone();
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    };
    // sleep-ok: lets the call start waiting first; it gets the decision either way.
    std::thread::sleep(Duration::from_millis(50));
    decide(&setup, &id, true, None);
    assert_eq!(waiter.join().unwrap().state, RequestState::Granted);
    assert!(setup.notices.lock().unwrap().is_empty());
}

#[test]
fn search_prints_ids_where_names_repeat() {
    let setup = setup();
    let found = setup
        .secrets
        .search(&Who::Owner, "x", None, None, &stop())
        .unwrap();
    let references: Vec<String> = found.iter().map(|f| f.reference.to_string()).collect();
    assert!(references.contains(&"test://Agents/GitHub PAT".to_owned()));
    // Two items titled alike in one vault: ids keep the references apart.
    assert!(
        references.contains(&"test://Private/i-bank".to_owned()),
        "{references:?}"
    );
    assert!(references.contains(&"test://Private/i-bank2".to_owned()));
}

#[test]
fn a_request_id_reads_only_while_its_grant_stands() {
    let setup = setup();
    let me = Who::Agent(agent("c1"));
    // Once: one read, then the request id reads no more.
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, true, Some(Scope::Once));
    let again = Ask {
        request: Some(id),
        ..ask("test://Agents/GitHub PAT")
    };
    setup.secrets.reveal(&me, &again, &stop()).unwrap();
    assert_eq!(
        code(setup.secrets.reveal(&me, &again, &stop())),
        Some(ErrorCode::Expired)
    );
    // Session, revoked: the request id reads no more at once.
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    let grant = decide(&setup, &id, true, None).unwrap();
    let again = Ask {
        request: Some(id),
        ..ask("test://Agents/GitHub PAT")
    };
    setup.secrets.reveal(&me, &again, &stop()).unwrap();
    setup.secrets.revoke(&Who::Owner, &grant).unwrap();
    assert_eq!(
        code(setup.secrets.reveal(&me, &again, &stop())),
        Some(ErrorCode::Expired)
    );
    assert_eq!(setup.calls.lock().unwrap().reveal, 2);
    // The owner's card allows one read.
    let pending = setup
        .secrets
        .reveal(&Who::Owner, &ask("test://Private/Bank"), &stop())
        .unwrap_err()
        .to_string();
    let id = pending
        .strip_prefix("secrets_pending: request ")
        .unwrap()
        .to_owned();
    decide(&setup, &id, true, None);
    let again = Ask {
        request: Some(id),
        ..ask("test://Private/Bank")
    };
    setup.secrets.reveal(&Who::Owner, &again, &stop()).unwrap();
    assert_eq!(
        code(setup.secrets.reveal(&Who::Owner, &again, &stop())),
        Some(ErrorCode::Expired)
    );
}

#[test]
fn a_request_id_reads_only_the_references_it_was_for() {
    let setup = setup();
    let me = Who::Agent(agent("c1"));
    let both = |first: &str, second: &str| Ask {
        references: vec![
            SecretRef::parse(first).unwrap(),
            SecretRef::parse(second).unwrap(),
        ],
        ..ask(first)
    };
    let (gh, key) = (
        "test://Agents/GitHub PAT",
        "test://Agents/Deploy key/private_key",
    );
    let id = setup
        .secrets
        .ask(&agent("c1"), &both(gh, key), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, true, None);
    let with = |ask: Ask| Ask {
        request: Some(id.clone()),
        ..ask
    };
    // Another reference, or one more or fewer: refused, nothing read.
    for other in [
        with(both(gh, "test://Private/Bank")),
        with(ask(gh)),
        with(both("test://Agents/GitHub PAT/username", key)),
    ] {
        assert_eq!(
            code(setup.secrets.reveal(&me, &other, &stop())),
            Some(ErrorCode::NotFound)
        );
        assert_eq!(
            code(setup.secrets.ask(&agent("c1"), &other, &stop())),
            Some(ErrorCode::NotFound)
        );
    }
    assert_eq!(setup.calls.lock().unwrap().reveal, 0);
    // The same ones in another order, or the default field written out: read, each
    // answered under its own reference.
    let (values, _) = setup
        .secrets
        .reveal(
            &me,
            &with(both(key, "test://Agents/GitHub PAT/password")),
            &stop(),
        )
        .unwrap();
    let answered: Vec<String> = values
        .iter()
        .map(|value| value.reference.to_string())
        .collect();
    assert_eq!(answered, [gh, key]);
}

#[test]
fn two_surfaces_deciding_one_card_leave_one_outcome() {
    let setup = Arc::new(setup());
    for _ in 0..20 {
        let id = setup
            .secrets
            .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
            .unwrap()
            .request
            .unwrap();
        let deciders: Vec<_> = [true, false, true]
            .into_iter()
            .map(|allow| {
                let (setup, id) = (setup.clone(), id.clone());
                vendetta_instance::spawn(move || {
                    setup.secrets.decide(
                        &Who::Owner,
                        &DecideArgs {
                            request: id,
                            allow,
                            scope: Some(Scope::Project),
                            minutes: None,
                            vault: None,
                            value: None,
                            also: Vec::new(),
                        },
                    )
                })
            })
            .collect();
        let decided = deciders
            .into_iter()
            .map(|decider| decider.join().unwrap())
            .filter(Result::is_ok)
            .count();
        assert_eq!(decided, 1);
        let open = setup.secrets.requests.get(&id).unwrap();
        let grants = setup.secrets.grants(&Who::Owner).unwrap();
        match open.decision {
            Some(Decision::Allowed(_)) => assert_eq!(grants.len(), 1),
            _ => assert!(grants.is_empty()),
        }
        for grant in grants {
            setup.secrets.revoke(&Who::Owner, &grant.id).unwrap();
        }
    }
}

#[test]
fn a_saves_reference_uses_the_id_where_its_title_repeats() {
    let setup = setup();
    let (reference, saved, _) = setup
        .secrets
        .save(&Who::Owner, save("Private", "Bank"), &stop())
        .unwrap();
    assert_eq!(
        reference.to_string(),
        format!("test://Private/{}", saved.item.id)
    );
    let (reference, _, _) = setup
        .secrets
        .save(&Who::Owner, save("Private", "Fresh"), &stop())
        .unwrap();
    assert_eq!(reference.to_string(), "test://Private/Fresh");
}

#[test]
fn a_save_that_lost_its_note_answers_so() {
    let setup = setup();
    let saved = |note: &str| {
        let ask = serde_json::json!({"vault": "Private", "title": note, "note": note, "fields": {"password": VALUE}});
        methods::serve_as(
            &setup.secrets,
            vendetta_protocol::secrets::SECRET_SAVE,
            ask,
            &Who::Owner,
            &stop(),
        )
        .unwrap()
    };
    assert_eq!(saved("lost")["note_missing"], true);
    assert!(saved("kept").get("note_missing").is_none());
}

#[test]
fn two_calls_at_once_read_a_once_grant_once() {
    let setup = Arc::new(setup());
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    decide(&setup, &id, true, Some(Scope::Once));
    setup.slow.store(true, Ordering::Release);
    let calls: Vec<_> = (0..2)
        .map(|_| {
            let (setup, id) = (setup.clone(), id.clone());
            vendetta_instance::spawn(move || {
                let again = Ask {
                    request: Some(id),
                    ..ask("test://Agents/GitHub PAT")
                };
                setup
                    .secrets
                    .reveal(&Who::Agent(agent("c1")), &again, &stop())
            })
        })
        .collect();
    let read = calls
        .into_iter()
        .map(|call| call.join().unwrap())
        .filter(Result::is_ok)
        .count();
    assert_eq!(read, 1);
    assert_eq!(setup.calls.lock().unwrap().reveal, 1);
}

#[test]
fn a_revoked_save_grant_saves_nothing() {
    let setup = setup();
    let me = Who::Agent(agent("c1"));
    let pending = setup
        .secrets
        .save(&me, save("Agents", "Deploy"), &stop())
        .unwrap_err()
        .to_string();
    let id = pending
        .strip_prefix("secrets_pending: request ")
        .unwrap()
        .to_owned();
    let grant = decide(&setup, &id, true, None).unwrap();
    setup.secrets.revoke(&Who::Owner, &grant).unwrap();
    let again = SaveAsk {
        request: Some(id.clone()),
        held: Held::default(),
        ..save("Agents", "Deploy")
    };
    assert_eq!(
        code(setup.secrets.save(&me, again, &stop())),
        Some(ErrorCode::Expired)
    );
    assert!(setup.calls.lock().unwrap().saved.is_empty());
    assert!(setup.secrets.requests.get(&id).unwrap().held.is_none());
}

#[test]
fn deciding_an_expired_request_writes_nothing() {
    let setup = setup();
    let id = setup
        .secrets
        .ask(&agent("c1"), &ask("test://Agents/GitHub PAT"), &stop())
        .unwrap()
        .request
        .unwrap();
    setup.secrets.requests.ends(&id, 1);
    assert!(
        setup
            .secrets
            .decide(
                &Who::Owner,
                &DecideArgs {
                    request: id,
                    allow: true,
                    scope: Some(Scope::Always),
                    minutes: None,
                    vault: None,
                    value: None,
                    also: Vec::new(),
                },
            )
            .is_err()
    );
    assert!(setup.secrets.policy_view().unwrap().app.allow.is_empty());
    assert!(setup.secrets.grants(&Who::Owner).unwrap().is_empty());
}

#[test]
fn a_confirmed_provider_stays_confirmed_while_it_restarts() {
    let setup = setup();
    // `test` was confirmed; while it is down, a config change is confirmed.
    *setup.served.lock().unwrap() = Vec::new();
    *setup.config.lock().unwrap() = CONFIG.replace("GitHub PAT", "Other");
    let hash = setup
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
    // Back up: still trusted, nothing pending.
    *setup.served.lock().unwrap() = vec![("test".into(), "fake".into())];
    assert_eq!(setup.secrets.trusted_providers().len(), 1);
    assert!(
        setup
            .secrets
            .policy_view()
            .unwrap()
            .config_pending
            .is_none()
    );
}

fn fill(origin: &str) -> Fill {
    Fill {
        reference: Some(SecretRef::parse("test://Agents/GitHub PAT").unwrap()),
        ask: None,
        origin: origin.into(),
        reason: Some("sign in".into()),
        wait_ms: Some(0),
        request: None,
    }
}

#[test]
fn a_fill_reads_only_for_a_page_on_the_items_site_under_the_agents_grants() {
    let setup = setup();
    // No grant yet: the owner's card names the page.
    let asked = setup
        .secrets
        .fill(&agent("c1"), &fill("https://github.com/session"), &stop());
    assert_eq!(code(asked), Some(ErrorCode::Pending));
    let requests = setup.secrets.requests(&Who::Owner);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].command.as_deref(),
        Some("type_secret https://github.com")
    );
    decide(&setup, &requests[0].id, true, Some(Scope::Session));
    let (value, granted) = setup
        .secrets
        .fill(&agent("c1"), &fill("https://github.com/session"), &stop())
        .unwrap();
    assert_eq!(value.expose(), VALUE);
    assert!(matches!(granted, GrantedBy::Grant { .. }));
    // A look-alike page is refused before any card or read.
    let reads = setup.calls.lock().unwrap().reveal;
    for page in [
        "https://github.com.example.test/login",
        "http://github.com/login",
        "about:blank",
    ] {
        let refused = setup.secrets.fill(&agent("c1"), &fill(page), &stop());
        assert_eq!(code(refused), Some(ErrorCode::Origin), "{page}");
    }
    assert_eq!(setup.calls.lock().unwrap().reveal, reads);
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
    // An item listing no URLs fills nowhere.
    let mut key = fill("https://github.com/");
    key.reference = Some(SecretRef::parse("test://Agents/Deploy key/private_key").unwrap());
    assert_eq!(
        code(setup.secrets.fill(&agent("c1"), &key, &stop())),
        Some(ErrorCode::Origin)
    );
    // Both are audited with the page's origin, never a value.
    let (entries, _) = setup.secrets.audit_page(None, Some(3)).unwrap();
    assert_eq!(entries[0].outcome, "secrets_origin");
    assert_eq!(entries[0].program.as_deref(), Some(FILL_PROGRAM));
    let read = entries
        .iter()
        .chain(setup.secrets.audit_page(None, None).unwrap().0.iter())
        .find(|entry| entry.action == AuditAction::Reveal && entry.outcome == "ok")
        .cloned()
        .unwrap();
    assert_eq!(read.origin.as_deref(), Some("https://github.com"));
    assert_eq!(read.program.as_deref(), Some(FILL_PROGRAM));
    assert!(!stored(&setup).contains(VALUE));
    // YOLO lets another agent fill at once; visibility still holds.
    setup
        .secrets
        .set_app_policy(&Who::Owner, toml::from_str("yolo = true").unwrap())
        .unwrap();
    let (_, granted) = setup
        .secrets
        .fill(&agent("c2"), &fill("https://github.com/"), &stop())
        .unwrap();
    assert_eq!(granted, GrantedBy::Yolo);
    let mut private = fill("https://bank.example.test/");
    private.reference = Some(SecretRef::parse("test://Private/Bank").unwrap());
    assert_eq!(
        code(setup.secrets.fill(&agent("c2"), &private, &stop())),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn a_filler_unit_applies_once_the_owner_confirms_it() {
    let setup = setup();
    assert!(!setup.secrets.filler("brave-mcp.service"));
    *setup.config.lock().unwrap() = CONFIG.replace(
        "[secrets]\n",
        "[secrets]\nfillers = [\"brave-mcp.service\"]\n",
    );
    assert!(!setup.secrets.filler("brave-mcp.service"));
    let pending = setup.secrets.policy_view().unwrap().config_pending.unwrap();
    assert_eq!(pending.policy.fillers, ["brave-mcp.service"]);
    setup.secrets.confirm(&Who::Owner, &pending.hash).unwrap();
    assert!(setup.secrets.filler("brave-mcp.service"));
    assert!(!setup.secrets.filler("other.service"));
    // A caller token names its process, and only this worker's key signs one.
    let token = setup.secrets.caller_token("boot:7:99").unwrap();
    assert_eq!(
        setup.secrets.caller_process(&token).as_deref(),
        Some("boot:7:99")
    );
    assert_eq!(setup.secrets.caller_process("vc1.x.y"), None);
}

fn asked(label: &str) -> asks::AskValue {
    asks::AskValue {
        label: label.into(),
        reason: Some("sign in to publish".into()),
        command: vec!["/usr/bin/gh".into(), "auth".into()],
        wait_ms: Some(0),
        ..asks::AskValue::default()
    }
}

fn answer(setup: &Setup, who: &Who, request: &str, value: Option<&str>) -> Result<Option<String>> {
    setup.secrets.decide(
        who,
        &DecideArgs {
            request: request.into(),
            allow: value.is_some(),
            scope: None,
            minutes: None,
            vault: None,
            value: value.map(|value| SecretValue::new(value.into())),
            also: Vec::new(),
        },
    )
}

fn pending_id(result: Result<SecretValue>) -> String {
    let text = format!("{:#}", result.unwrap_err());
    assert_eq!(ErrorCode::of(&text), Some(ErrorCode::Pending), "{text}");
    text.rsplit(' ').next().unwrap().to_owned()
}

const TELEGRAM: fn() -> Who = || Who::Plugin {
    name: "telegram".into(),
    approves: true,
    apps: false,
};
pub(crate) const APP: fn() -> Who = || Who::Plugin {
    name: "app".into(),
    approves: true,
    apps: true,
};

#[test]
fn an_ask_waits_for_the_value_the_owner_types_and_gives_it_once() {
    let setup = setup();
    let id = pending_id(
        setup
            .secrets
            .ask_value(&agent("c1"), &asked("GitHub 2FA code"), &stop()),
    );
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    assert_eq!(card.access, Access::Ask);
    assert_eq!(card.ask.as_ref().unwrap().label, "GitHub 2FA code");
    assert_eq!(card.scopes, vec![Scope::Once]);
    assert!(setup.alerts.lock().unwrap()[0].contains("GitHub 2FA code"));
    // Telegram and Discord never see nor answer it: their chats keep what is typed.
    assert!(setup.secrets.requests(&TELEGRAM()).is_empty());
    assert!(answer(&setup, &TELEGRAM(), &id, Some(VALUE)).is_err());
    // Allowing it takes a value.
    let mut no_value = DecideArgs {
        request: id.clone(),
        allow: true,
        scope: None,
        minutes: None,
        vault: None,
        value: None,
        also: Vec::new(),
    };
    assert!(setup.secrets.decide(&APP(), &no_value).is_err());
    no_value.value = Some(SecretValue::new(String::new()));
    assert!(setup.secrets.decide(&APP(), &no_value).is_err());
    answer(&setup, &APP(), &id, Some(VALUE)).unwrap();
    // No call waited: the agent is told to pick it up.
    let notices = setup.notices.lock().unwrap().clone();
    assert!(notices[0].1.contains(&id), "{notices:?}");
    let again = asks::AskValue {
        request: Some(id.clone()),
        ..asked("ignored")
    };
    // Another agent cannot take it.
    assert_eq!(
        code(setup.secrets.ask_value(&agent("c2"), &again, &stop())),
        Some(ErrorCode::NotFound)
    );
    let value = setup
        .secrets
        .ask_value(&agent("c1"), &again, &stop())
        .unwrap();
    assert_eq!(value.expose(), VALUE);
    assert_eq!(
        code(setup.secrets.ask_value(&agent("c1"), &again, &stop())),
        Some(ErrorCode::Expired)
    );
    // Never on disk; the audit names the label and the program alone.
    let stored = stored(&setup);
    assert!(!stored.contains(VALUE));
    assert!(stored.contains("GitHub 2FA code"));
    assert!(!stored.contains("auth"));
}

#[test]
fn an_answer_nobody_takes_is_dropped_and_a_denied_ask_gives_nothing() {
    let setup = setup();
    let id = pending_id(
        setup
            .secrets
            .ask_value(&agent("c1"), &asked("PIN"), &stop()),
    );
    answer(&setup, &Who::Owner, &id, Some(VALUE)).unwrap();
    setup
        .secrets
        .upkeep(now_ms() + vendetta_protocol::secrets::ANSWER_KEPT_MS);
    let again = asks::AskValue {
        request: Some(id),
        ..asked("PIN")
    };
    assert_eq!(
        code(setup.secrets.ask_value(&agent("c1"), &again, &stop())),
        Some(ErrorCode::Expired)
    );
    let id = pending_id(
        setup
            .secrets
            .ask_value(&agent("c1"), &asked("PIN"), &stop()),
    );
    answer(&setup, &Who::Owner, &id, None).unwrap();
    let again = asks::AskValue {
        request: Some(id),
        ..asked("PIN")
    };
    assert_eq!(
        code(setup.secrets.ask_value(&agent("c1"), &again, &stop())),
        Some(ErrorCode::Denied)
    );
    // A label is the agent's few words.
    assert!(
        setup
            .secrets
            .ask_value(&agent("c1"), &asked(" "), &stop())
            .is_err()
    );
    assert!(
        setup
            .secrets
            .ask_value(&agent("c1"), &asked(&"x".repeat(81)), &stop())
            .is_err()
    );
}

#[test]
fn a_fill_with_an_ask_names_its_page_and_types_what_the_owner_gave() {
    let setup = setup();
    let asking = Fill {
        reference: None,
        ask: Some("SMS code".into()),
        ..fill("https://bank.example/verify?x=1")
    };
    let pending = setup.secrets.fill(&agent("c1"), &asking, &stop());
    assert_eq!(code(pending), Some(ErrorCode::Pending));
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    let target = card.ask.unwrap();
    assert_eq!(target.label, "SMS code");
    assert_eq!(target.origin.as_deref(), Some("https://bank.example"));
    assert_eq!(
        card.command.as_deref(),
        Some("type_secret https://bank.example")
    );
    answer(&setup, &APP(), &card.id, Some(VALUE)).unwrap();
    let again = Fill {
        request: Some(card.id),
        ..asking
    };
    let (value, granted) = setup.secrets.fill(&agent("c1"), &again, &stop()).unwrap();
    assert_eq!(value.expose(), VALUE);
    assert_eq!(granted, GrantedBy::Owner);
    let both = Fill {
        ask: Some("SMS code".into()),
        ..fill("https://bank.example")
    };
    assert!(setup.secrets.fill(&agent("c1"), &both, &stop()).is_err());
}

#[test]
fn an_agent_asks_the_owner_to_confirm_config_on_its_card() {
    let setup = setup();
    // Nothing waits: granted, no card.
    let none = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            None,
            &stop(),
        )
        .unwrap();
    assert_eq!((none.state, none.request), (RequestState::Granted, None));
    *setup.config.lock().unwrap() = CONFIG.replace(
        "agent_vaults = [\"test://Agents\"]",
        "agent_vaults = [\"test://Agents\", \"test://Builds\"]",
    );
    let asked = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            None,
            &stop(),
        )
        .unwrap();
    assert_eq!(asked.state, RequestState::Pending);
    let id = asked.request.unwrap();
    // Asking again waits on the same card.
    let twice = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            None,
            &stop(),
        )
        .unwrap();
    assert_eq!(twice.request.as_deref(), Some(id.as_str()));
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    assert_eq!(card.access, Access::Confirm);
    let changes = &card.confirm.as_ref().unwrap().changes;
    assert!(
        changes.iter().any(|change| change.title == "test://Builds"),
        "{changes:?}"
    );
    assert!(setup.secrets.requests(&TELEGRAM()).is_empty());
    assert!(answer(&setup, &TELEGRAM(), &id, None).is_err());
    // A value is an ask's alone.
    assert!(answer(&setup, &APP(), &id, Some(VALUE)).is_err());
    setup
        .secrets
        .decide(
            &APP(),
            &DecideArgs {
                request: id.clone(),
                allow: true,
                scope: None,
                minutes: None,
                vault: None,
                value: None,
                also: Vec::new(),
            },
        )
        .unwrap();
    assert!(
        setup
            .secrets
            .policy_view()
            .unwrap()
            .config_pending
            .is_none()
    );
    let done = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            Some(&id),
            &stop(),
        )
        .unwrap();
    assert_eq!(done.state, RequestState::Granted);
}

#[test]
fn a_confirmation_ends_when_config_changes_or_is_confirmed_elsewhere() {
    let setup = setup();
    let wider = |vaults: &str| CONFIG.replace("\"test://Agents\"]", vaults);
    *setup.config.lock().unwrap() = wider("\"test://Agents\", \"test://Builds\"]");
    let first = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            None,
            &stop(),
        )
        .unwrap()
        .request
        .unwrap();
    // The config changes again: the card no longer shows what waits.
    *setup.config.lock().unwrap() = wider("\"test://*\"]");
    setup.secrets.check_pending();
    let ended = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            Some(&first),
            &stop(),
        )
        .unwrap();
    assert_eq!(ended.state, RequestState::Expired);
    let second = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            None,
            &stop(),
        )
        .unwrap()
        .request
        .unwrap();
    // Confirmed by the owner: the agent's card holds.
    let hash = setup
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
    setup.secrets.check_pending();
    let held = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            Some(&second),
            &stop(),
        )
        .unwrap();
    assert_eq!(held.state, RequestState::Granted);
}

/// `[owner] agents_may` as a test worker keeps it: configured and confirmed.
#[derive(Default)]
pub(crate) struct FakeOwnerAgents {
    configured: Mutex<Vec<String>>,
    confirmed: Mutex<Vec<String>>,
    denied: Mutex<Option<String>>,
    pub(crate) in_an_app: std::sync::atomic::AtomicBool,
    pub(crate) coordinator_told: std::sync::atomic::AtomicBool,
}

impl OwnerAgents for FakeOwnerAgents {
    fn waiting(&self) -> Result<Vec<ConfigChange>> {
        let configured = self.configured.lock().unwrap().clone();
        let confirmed = self.confirmed.lock().unwrap().clone();
        if configured.iter().all(|name| confirmed.contains(name)) {
            return Ok(Vec::new());
        }
        let line = |name: &String| ConfigChange {
            title: name.clone(),
            detail: format!("agents can {name}"),
        };
        Ok(configured.iter().map(line).collect())
    }

    fn confirm(&self, hash: &str) -> Result<()> {
        let now = vendetta_protocol::secrets::changes_hash(&self.waiting()?);
        ensure!(hash == now, "changed since it was shown");
        *self.confirmed.lock().unwrap() = self.configured.lock().unwrap().clone();
        Ok(())
    }

    fn denied(&self) -> Option<String> {
        self.denied.lock().unwrap().clone()
    }

    fn deny(&self, hash: Option<&str>) {
        *self.denied.lock().unwrap() = hash.map(str::to_owned);
    }

    fn in_an_app(&self) -> bool {
        self.in_an_app.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn coordinator_told(&self) -> bool {
        self.coordinator_told
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn worker(&self) -> String {
        "mac".into()
    }
}

/// The worker's own card, with no agent asking: one, of what waits now, until
/// the owner decides or it is taken back; a yes counts for what it showed.
#[test]
fn the_worker_raises_its_own_card_until_it_is_decided_or_taken_back() {
    let setup = setup();
    let fake = Arc::new(FakeOwnerAgents::default());
    setup.secrets.install_owner_agents(fake.clone());
    let set = |names: &[&str]| {
        *fake.configured.lock().unwrap() = names.iter().map(|name| (*name).into()).collect();
        setup.secrets.check_pending();
    };
    let cards = || setup.secrets.requests(&Who::Owner);
    let decide = |id: &str, allow: bool| {
        let args = serde_json::from_value(serde_json::json!({"request": id, "allow": allow}));
        setup.secrets.decide(&APP(), &args.unwrap())
    };
    set(&[]);
    assert!(cards().is_empty());

    set(&["trust_project"]);
    let first = cards().remove(0);
    assert!(matches!(first.requester, Actor::Worker { .. }), "{first:?}");
    let much_later = now_ms() + 30 * 24 * 60 * 60 * 1000;
    setup.secrets.upkeep(much_later);
    setup.secrets.check_pending();
    assert_eq!(
        cards(),
        std::slice::from_ref(&first),
        "it stays, and stays one"
    );
    assert!(setup.secrets.requests(&TELEGRAM()).is_empty());

    // Changed again: one card, of the newest, and the older yes counts for nothing.
    *fake.configured.lock().unwrap() = vec!["workflow_set".into()];
    assert!(decide(&first.id, true).is_err());
    assert!(fake.confirmed.lock().unwrap().is_empty());
    set(&["workflow_set"]);
    let second = cards();
    assert_eq!(second.len(), 1);
    assert_ne!(second[0].id, first.id);
    assert!(decide(&first.id, true).is_err());
    assert!(fake.confirmed.lock().unwrap().is_empty());

    // Taken back: no card. Made again: its card again.
    set(&[]);
    assert!(cards().is_empty());
    set(&["workflow_set"]);
    assert_eq!(cards()[0].id, second[0].id);

    // Denied: not put before the owner again until it changes.
    decide(&second[0].id, false).unwrap();
    set(&["workflow_set"]);
    assert!(cards().is_empty());
    set(&["workflow_set", "trust_project"]);
    let third = cards().remove(0);
    decide(&third.id, true).unwrap();
    assert_eq!(fake.confirmed.lock().unwrap().len(), 2);
    setup.secrets.check_pending();
    assert!(cards().is_empty());
}

/// Where no app shows the card, the owner is told of it once, by the worker's name.
#[test]
fn the_owner_is_told_of_the_workers_card_where_no_app_shows_it() {
    let setup = setup();
    let fake = Arc::new(FakeOwnerAgents::default());
    setup.secrets.install_owner_agents(fake.clone());
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let hears = told.clone();
    *setup.secrets.tell.lock().unwrap() = Some(Arc::new(move |text: &str| {
        hears.lock().unwrap().push(text.to_owned());
    }));
    let set = |name: &str| {
        *fake.configured.lock().unwrap() = vec![name.into()];
        setup.secrets.check_pending();
        setup.secrets.check_pending();
    };
    set("trust_project");
    {
        let told = told.lock().unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].starts_with("mac asks you to confirm"), "{told:?}");
        assert!(told[0].contains("`vendetta secret requests`"), "{told:?}");
    }
    fake.in_an_app
        .store(true, std::sync::atomic::Ordering::Relaxed);
    set("workflow_set");
    assert_eq!(told.lock().unwrap().len(), 1);
}

/// An agent asking for the same waits on the worker's card and changes nothing
/// of it; agents' cards never keep the worker's from the owner.
#[test]
fn agents_neither_word_nor_crowd_out_the_workers_card() {
    let setup = setup();
    let fake = Arc::new(FakeOwnerAgents::default());
    setup.secrets.install_owner_agents(fake.clone());
    for number in 0..OPEN_TOTAL {
        let label = crate::asks::AskValue {
            label: format!("Label {number}"),
            wait_ms: Some(0),
            ..Default::default()
        };
        let who = agent(&format!("c{}", number / 16));
        let _ = setup.secrets.ask_value(&who, &label, &stop());
    }
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), OPEN_TOTAL);
    *fake.configured.lock().unwrap() = vec!["trust_project".into()];
    setup.secrets.check_pending();
    let raised = || {
        let mut open = setup.secrets.requests(&Who::Owner);
        open.retain(|open| open.confirm.is_some());
        open
    };
    let card = raised();
    assert_eq!(card.len(), 1);
    let ask = |request: Option<&str>| {
        let subject = ConfirmSubject::OwnerAgents;
        let who = agent("c1");
        let asked = setup
            .secrets
            .confirm_request(&who, subject, Some(0), request, &stop());
        asked.unwrap()
    };
    assert_eq!(ask(None).request.as_ref(), Some(&card[0].id));
    assert_eq!(raised(), card);
    let args = serde_json::json!({"request": card[0].id, "allow": true});
    let args = serde_json::from_value(args).unwrap();
    let who = Who::Agent(agent("c1"));
    assert!(setup.secrets.decide(&who, &args).is_err());
    setup.secrets.decide(&Who::Owner, &args).unwrap();
    assert_eq!(ask(Some(&card[0].id)).state, RequestState::Granted);
}

#[test]
fn an_agent_asks_the_owner_to_confirm_agents_may_on_its_card() {
    let setup = setup();
    let fake = Arc::new(FakeOwnerAgents::default());
    setup.secrets.install_owner_agents(fake.clone());
    let ask = |request: Option<&str>| {
        setup
            .secrets
            .confirm_request(
                &agent("c1"),
                ConfirmSubject::OwnerAgents,
                Some(0),
                request,
                &stop(),
            )
            .unwrap()
    };
    assert_eq!(ask(None).request, None);
    *fake.configured.lock().unwrap() = vec!["trust_project".into()];
    let id = ask(None).request.unwrap();
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    let confirm = card.confirm.unwrap();
    assert_eq!(confirm.subject, ConfirmSubject::OwnerAgents);
    assert_eq!(confirm.title, "what agents may do");
    assert_eq!(confirm.changes[0].detail, "agents can trust_project");
    // Neither a chat that only relays nor a denial confirms it.
    assert!(answer(&setup, &TELEGRAM(), &id, None).is_err());
    let decide = |allow: bool| DecideArgs {
        request: id.clone(),
        allow,
        scope: None,
        minutes: None,
        vault: None,
        value: None,
        also: Vec::new(),
    };
    setup.secrets.decide(&APP(), &decide(true)).unwrap();
    assert_eq!(
        *fake.confirmed.lock().unwrap(),
        vec!["trust_project".to_owned()]
    );
    assert_eq!(ask(Some(&id)).state, RequestState::Granted);
    // A list changed after the card was shown ends it unconfirmed.
    *fake.configured.lock().unwrap() = vec!["trust_project".into(), "workflow_set".into()];
    let second = ask(None).request.unwrap();
    *fake.configured.lock().unwrap() = vec!["workflow_install".into()];
    setup.secrets.check_pending();
    assert_eq!(ask(Some(&second)).state, RequestState::Expired);
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);
    assert_eq!(
        *fake.confirmed.lock().unwrap(),
        vec!["trust_project".to_owned()]
    );
}

#[test]
fn a_coordinators_references_wait_for_confirmation_on_the_card_and_then_read() {
    let setup = setup();
    let reference = SecretRef::parse("test://Agents/GitHub PAT").unwrap();
    let plugins: toml::Table = toml::from_str(
        "[ntfy]\ntoken = { secret = \"test://Agents/GitHub PAT\" }\n\
         [git-proxy.hosts.\"forge.example\"]\ntoken = { env = \"T\" }\n",
    )
    .unwrap();
    let references = policy::coordinator_references(&plugins);
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].plugin, "coordinator-ntfy");
    // Unknown before a relayed plugin tells them: not found.
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("coordinator-ntfy", &reference, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::NotFound)
    );
    setup.secrets.set_coordinator_references(references.clone());
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("coordinator-ntfy", &reference, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::Pending)
    );
    // The worker's own plugin of that name reads none of it, nor the other way.
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("ntfy", &reference, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::NotFound)
    );
    // An agent's `secret confirm` shows it on its card.
    let asked = setup
        .secrets
        .confirm_request(
            &agent("c1"),
            ConfirmSubject::Secrets,
            Some(0),
            None,
            &stop(),
        )
        .unwrap();
    let id = asked.request.unwrap();
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    let changes = &card.confirm.as_ref().unwrap().changes;
    assert!(
        changes
            .iter()
            .any(|change| change.title == "coordinator-ntfy · token"),
        "{changes:?}"
    );
    setup
        .secrets
        .decide(
            &APP(),
            &DecideArgs {
                request: id,
                allow: true,
                scope: None,
                minutes: None,
                vault: None,
                value: None,
                also: Vec::new(),
            },
        )
        .unwrap();
    let value = setup
        .secrets
        .config_value("coordinator-ntfy", &reference, Duration::ZERO, &stop())
        .unwrap();
    assert_eq!(value.expose(), VALUE);
    // A worker's config confirmed again keeps them; another reference waits again.
    setup
        .secrets
        .set_coordinator_references(policy::coordinator_references(
            &toml::from_str("[ntfy]\ntoken = { secret = \"test://Agents/Bank\" }\n").unwrap(),
        ));
    let elsewhere = SecretRef::parse("test://Agents/Bank").unwrap();
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("coordinator-ntfy", &elsewhere, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::Pending)
    );
    // A worker's own config never names a coordinator's plugin.
    *setup.config.lock().unwrap() = format!(
        "{CONFIG}\n[plugins.coordinator-ntfy]\ntoken = {{ secret = \"test://Agents/GitHub PAT\" }}\n"
    );
    setup.secrets.set_coordinator_references(Vec::new());
    assert_eq!(
        code(
            setup
                .secrets
                .config_value("coordinator-ntfy", &reference, Duration::ZERO, &stop())
        ),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn a_command_card_is_one_agents_and_one_commands_and_ends_unanswered() {
    let setup = setup();
    let command = Command {
        title: "running trust_project".into(),
        hash: "h1".into(),
        changes: vec![("Method".into(), "trust_project".into())],
    };
    let ask = |who: &AgentRef, command: &Command, request: Option<&str>| {
        setup
            .secrets
            .command_request(who, command, Some(0), request, &stop())
    };
    let id = ask(&agent("c1"), &command, None).unwrap().request.unwrap();
    // Asking again waits on the same card.
    assert_eq!(
        ask(&agent("c1"), &command, None)
            .unwrap()
            .request
            .as_deref(),
        Some(id.as_str())
    );
    // Neither another agent, another command, nor another subject picks it up.
    assert!(ask(&agent("c2"), &command, Some(&id)).is_err());
    let other = Command {
        hash: "h2".into(),
        ..command.clone()
    };
    assert!(ask(&agent("c1"), &other, Some(&id)).is_err());
    for subject in [ConfirmSubject::Secrets, ConfirmSubject::OwnerAgents] {
        let error = setup
            .secrets
            .confirm_request(&agent("c1"), subject, Some(0), Some(&id), &stop())
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("no such confirmation"),
            "{error:#}"
        );
    }
    assert!(
        setup
            .secrets
            .confirm_request(
                &agent("c1"),
                ConfirmSubject::Command,
                Some(0),
                None,
                &stop()
            )
            .is_err()
    );
    // Unanswered, it expires and nothing is claimed.
    setup
        .secrets
        .requests
        .expire(now_ms() + REQUEST_LIFETIME_MS + 1);
    assert_eq!(
        ask(&agent("c1"), &command, Some(&id)).unwrap().state,
        RequestState::Expired
    );
    // Allowed, its one run is claimed once.
    let id = ask(&agent("c1"), &command, None).unwrap().request.unwrap();
    setup
        .secrets
        .decide(
            &APP(),
            &DecideArgs {
                request: id.clone(),
                allow: true,
                scope: None,
                minutes: None,
                vault: None,
                value: None,
                also: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(
        ask(&agent("c1"), &command, Some(&id)).unwrap().state,
        RequestState::Granted
    );
    assert!(setup.secrets.claim_command(&id));
    assert!(!setup.secrets.claim_command(&id));
}

#[test]
fn a_new_local_vault_is_made_for_the_owner_and_for_an_agent_only_where_this_worker_keeps_it() {
    use super::creates_vault;
    assert!(
        creates_vault("local", false, true, true),
        "the owner, wherever it is kept"
    );
    assert!(
        creates_vault("local", true, false, false),
        "an agent, kept here"
    );
    assert!(
        !creates_vault("local", true, true, false),
        "an agent, the coordinator's"
    );
    assert!(
        !creates_vault("local", true, false, true),
        "an agent, the admin's"
    );
    assert!(
        !creates_vault("pass", false, false, false),
        "no other scheme"
    );
}

#[test]
fn pending_secrets_card_is_raised_and_alerted_once_across_restarts() {
    let setup = setup();
    let dir = setup.dir.path().join("secrets");
    let config = Arc::new(Mutex::new(
        "[secrets]\nagent_vaults = [\"test://Work\"]\n".to_owned(),
    ));
    let make = || {
        let cfg = config.clone();
        let secrets = Secrets::new(
            dir.clone(),
            Box::new(Fixture {
                served: setup.served.clone(),
                calls: setup.calls.clone(),
                state: setup.state.clone(),
                slow: setup.slow.clone(),
                others: setup.others.clone(),
                fails: setup.fails.clone(),
                unwritable: setup.unwritable.clone(),
                given: setup.given.clone(),
                admin: setup.admin.clone(),
                config: config.clone(),
                started: setup.started.clone(),
            }),
            Box::new(move || policy::parse_config(&cfg.lock().unwrap())),
        );
        let alerted: Arc<Mutex<Vec<String>>> = Arc::default();
        let hears = alerted.clone();
        *secrets.alert.lock().unwrap() = Some(Arc::new(move |_, text: &str| {
            hears.lock().unwrap().push(text.to_owned());
        }));
        (secrets, alerted)
    };
    let (first, alerted) = make();
    first.check_pending();
    // Raises a worker-owned confirm card for config's secrets and alerts once.
    let cards = first.requests(&Who::Owner);
    assert_eq!(cards.len(), 1);
    assert_eq!(
        cards[0].confirm.as_ref().unwrap().subject,
        ConfirmSubject::Secrets
    );
    assert_eq!(alerted.lock().unwrap().len(), 1);

    // Simulated worker restart with the same pending config: card is raised again
    // so it remains confirmable, but the alert is NOT fired a second time.
    let (restarted, alerted2) = make();
    restarted.check_pending();
    assert_eq!(restarted.requests(&Who::Owner).len(), 1);
    assert!(
        alerted2.lock().unwrap().is_empty(),
        "same hash must not re-alert after restart"
    );

    // A new change alerts again and updates the card.
    *config.lock().unwrap() = "[secrets]\nagent_vaults = [\"test://*\"]\n".to_owned();
    restarted.check_pending();
    assert_eq!(alerted2.lock().unwrap().len(), 1);
}

/// Off applies at once; on again waits for the owner, however it is written.
#[test]
fn a_platforms_cards_come_back_once_the_owner_confirms() {
    const TABLE: &str = "[plugins.telegram]\nsecret_approvals = false\n";
    const SECTION: &str = "[secrets]\napprovals = { telegram = false }\n";
    for (off, on) in [
        (TABLE, "[plugins.telegram]\n"),
        (TABLE, "[plugins.telegram]\nsecret_approvals = true\n"),
        (TABLE, "[plugins.other]\nsecret_approvals = true\n"),
        (TABLE, ""),
        (TABLE, "[secrets]\napprovals = { telegram = true }\n"),
        (SECTION, ""),
        (SECTION, "[secrets]\napprovals = { telegram = true }\n"),
        (SECTION, "[plugins.telegram]\nsecret_approvals = true\n"),
    ] {
        let setup = setup();
        let write = |text: &str| *setup.config.lock().unwrap() = text.to_owned();
        let shows = |name: &str| setup.secrets.approvals_on(name).unwrap();
        let cards = || setup.secrets.requests(&Who::Owner);
        // Never off: on, and nothing is asked.
        write(on);
        setup.secrets.check_pending();
        assert!(shows("telegram") && cards().is_empty(), "{on}");

        write(off);
        assert!(!shows("telegram") && !shows("coordinator-telegram"));
        assert!(shows("discord"));
        setup.secrets.check_pending();
        assert!(cards().is_empty(), "off asks nothing: {off}");

        // Kept over a restart.
        *setup.secrets.store.lock().unwrap() = None;
        write(on);
        assert!(!shows("telegram") && !shows("coordinator-telegram"), "{on}");
        let refused = methods::serve(
            &setup.secrets,
            "secret_requests",
            serde_json::json!({}),
            Ok(TELEGRAM()),
            &stop(),
        );
        assert!(refused.is_err(), "{on}");
        setup.secrets.check_pending();
        let card = cards().remove(0);
        let confirm = card.confirm.unwrap();
        assert_eq!(confirm.changes.len(), 1, "{on}");
        assert_eq!(confirm.changes[0].title, "telegram");
        // Another computer takes the card as it is.
        assert!(asks::worded_secrets(&confirm.changes));
        assert!(asks::verify_secrets_confirm_hash(&confirm.changes, &confirm.hash).is_some());

        // Denied: off still. Off and on again: its card again.
        let decide = |id: &str, allow: bool| {
            let args = serde_json::json!({"request": id, "allow": allow});
            let args = serde_json::from_value(args).unwrap();
            setup.secrets.decide(&APP(), &args).unwrap();
            setup.secrets.check_pending();
        };
        decide(&card.id, false);
        assert!(cards().is_empty() && !shows("telegram"));
        write(off);
        setup.secrets.check_pending();
        write(on);
        setup.secrets.check_pending();
        decide(&cards()[0].id, true);
        assert!(cards().is_empty() && shows("telegram"), "{on}");
        let view = setup.secrets.policy_view().unwrap();
        assert!(view.config_pending.is_none(), "{on}");
    }
}

/// Off holds while it can't be saved, and is saved once it can be.
#[test]
fn an_unsaved_off_holds_and_is_saved_later() {
    let setup = setup();
    let write = |text: &str| *setup.config.lock().unwrap() = text.to_owned();
    let shows = || setup.secrets.approvals_on("telegram").unwrap();
    setup.secrets.check_pending();
    // A folder in the file's place: nothing can be saved there.
    let file = setup.dir.path().join("secrets/confirmed.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    write("[plugins.telegram]\nsecret_approvals = false\n");
    setup.secrets.check_pending();
    write("");
    setup.secrets.check_pending();
    assert!(!shows());
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);

    std::fs::remove_dir(&file).unwrap();
    setup.secrets.check_pending();
    *setup.secrets.store.lock().unwrap() = None;
    assert!(!shows());
}

/// What a terminal listed before a platform's cards came to wait is not a yes to them.
#[test]
fn a_yes_covers_only_the_platforms_it_listed() {
    let setup = setup();
    let write = |text: &str| *setup.config.lock().unwrap() = text.to_owned();
    let pending = || setup.secrets.policy_view().unwrap().config_pending.unwrap();
    let vault = "[secrets]\nagent_vaults = [\"test://Builds\"]\n";
    write(vault);
    let listed = pending().hash;
    write(&format!(
        "{vault}[plugins.telegram]\nsecret_approvals = false\n"
    ));
    setup.secrets.check_pending();
    // Off waits for nobody, and what else waits is the same.
    assert_eq!(pending().hash, listed);
    write(vault);
    assert!(setup.secrets.confirm(&Who::Owner, &listed).is_err());
    assert!(!setup.secrets.approvals_on("telegram").unwrap());
}

/// While the config can't be read, what was off stays off and no card says otherwise.
#[test]
fn an_unreadable_config_changes_no_platforms_cards() {
    let setup = setup();
    let write = |text: &str| *setup.config.lock().unwrap() = text.to_owned();
    write("[plugins.telegram]\nsecret_approvals = \"off\"\n");
    setup.secrets.check_pending();
    write("[plugins.telegram\n");
    setup.secrets.check_pending();
    assert!(!setup.secrets.approvals_on("telegram").unwrap());
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
    let view = setup.secrets.policy_view().unwrap();
    assert!(view.config_pending.is_none());

    // A card already up stays, and a yes to it is none while it can't be checked.
    write("");
    setup.secrets.check_pending();
    let card = setup.secrets.requests(&Who::Owner).remove(0);
    write("[plugins.telegram\n");
    setup.secrets.check_pending();
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);
    let args = serde_json::json!({"request": card.id, "allow": true});
    let args = serde_json::from_value(args).unwrap();
    assert!(setup.secrets.decide(&APP(), &args).is_err());
    assert!(!setup.secrets.approvals_on("telegram").unwrap());
}

/// While a layer can't be read, what `config.toml` says and the owner confirmed
/// works on, a provider's own command counts, and nothing can be confirmed.
#[test]
fn a_layer_left_out_leaves_the_rest_as_it_is() {
    let mut setup = setup();
    let write = |setup: &Setup, text: &str| *setup.config.lock().unwrap() = text.to_owned();
    let off = "[plugins.discord]\nsecret_approvals = false\n";
    write(&setup, &format!("{CONFIG}{off}"));
    setup.secrets.check_pending();
    let text = setup.config.clone();
    setup.secrets.config = Box::new(move || {
        let mut found = policy::parse_config(&text.lock().unwrap())?;
        found.problem = Some("coordinator.toml ignored".into());
        Ok(found)
    });
    let more = "[plugins.local-secrets]\ncommand = [\"mine\"]\n";
    write(&setup, &format!("{CONFIG}{more}"));
    (setup.served.lock().unwrap()).push(("local".into(), "local-secrets".into()));

    let read = methods::serve(
        &setup.secrets,
        "secret_config",
        serde_json::json!({"reference": "test://Agents/GitHub PAT"}),
        Ok(TELEGRAM()),
        &stop(),
    );
    assert_eq!(read.unwrap()["value"], VALUE);
    let trusted = setup.secrets.trusted_providers();
    assert_eq!(trusted, [("test".to_owned(), "fake".to_owned())]);
    let view = setup.secrets.policy_view().unwrap();
    assert_eq!(view.effective.agent_vaults.len(), 1);
    assert!(view.config_pending.is_none());
    setup.secrets.check_pending();
    assert!(setup.secrets.requests(&Who::Owner).is_empty());
    assert!(!setup.secrets.approvals_on("discord").unwrap());
    let refused = setup.secrets.confirm(&Who::Owner, "any").unwrap_err();
    assert!(
        format!("{refused:#}").contains("coordinator.toml"),
        "{refused:#}"
    );
}

/// The app shows no card while its own are off, so the owner is told.
#[test]
fn the_owner_is_told_when_the_apps_own_cards_wait() {
    let setup = setup();
    let fake = Arc::new(FakeOwnerAgents::default());
    (fake.in_an_app).store(true, Ordering::Relaxed);
    setup.secrets.install_owner_agents(fake);
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let hears = told.clone();
    *setup.secrets.tell.lock().unwrap() = Some(Arc::new(move |text: &str| {
        hears.lock().unwrap().push(text.to_owned());
    }));
    for (text, count) in [("[plugins.app]\nsecret_approvals = false\n", 0), ("", 1)] {
        *setup.config.lock().unwrap() = text.to_owned();
        setup.secrets.check_pending();
        assert_eq!(told.lock().unwrap().len(), count, "{text}");
    }
}

/// The coordinator's plugins, whose own config the worker does not read: off as
/// the coordinator tells, on once the owner confirms that very off.
#[test]
fn a_coordinators_cards_come_back_once_the_owner_confirms() {
    let setup = setup();
    let fake = Arc::new(FakeOwnerAgents::default());
    (fake.in_an_app).store(true, Ordering::Relaxed);
    setup.secrets.install_owner_agents(fake);
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let hears = told.clone();
    *setup.secrets.tell.lock().unwrap() = Some(Arc::new(move |text: &str| {
        hears.lock().unwrap().push(text.to_owned());
    }));
    let relayed = |name: &str| Who::Plugin {
        name: name.into(),
        approves: false,
        apps: false,
    };
    let asked = |who: Who, off: serde_json::Value| {
        let args = serde_json::json!({ "off": off });
        methods::serve_as(
            &setup.secrets,
            "secret_approvals_confirmed",
            args,
            &who,
            &stop(),
        )
    };
    let on = |off: serde_json::Value| {
        asked(relayed("coordinator-app"), off).unwrap()["confirmed"]
            .as_array()
            .unwrap()
            .len()
    };
    let off = |id: &str| serde_json::json!({ "app": id });
    let cards = || setup.secrets.requests(&Who::Owner);
    let pending = || setup.secrets.policy_view().unwrap().config_pending;
    for who in [Who::Owner, relayed("tools"), TELEGRAM()] {
        let refused = asked(who, off("1")).unwrap_err();
        assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    }
    assert!(pending().is_none());

    assert_eq!(on(off("1")), 0);
    let card = cards().remove(0);
    let changes = card.confirm.unwrap().changes;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].title, "coordinator-app");
    // The app that shows cards is the one that is off, so the owner is told.
    assert_eq!(told.lock().unwrap().len(), 1);
    // This computer's own app is another platform, and its config says nothing of that one.
    assert!(setup.secrets.approvals_on("app").unwrap());
    let plain = setup.config.lock().unwrap().clone();
    *setup.config.lock().unwrap() =
        format!("{plain}\n[plugins.coordinator-app]\nsecret_approvals = true\n");
    assert_eq!(on(off("1")), 0);
    *setup.config.lock().unwrap() = plain;
    // Kept over a restart.
    *setup.secrets.store.lock().unwrap() = None;
    assert_eq!(on(off("1")), 0);

    let hash = pending().unwrap().hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
    assert!(cards().is_empty() && pending().is_none());
    *setup.secrets.store.lock().unwrap() = None;
    assert_eq!(on(off("1")), 1);
    // Off once more since: that yes was to the earlier one.
    assert_eq!(on(off("2")), 0);
    assert_eq!(cards().len(), 1);
    // Off in the coordinator's file again, or another worker asks: no card here.
    assert_eq!(on(serde_json::json!({})), 0);
    assert!(cards().is_empty() && pending().is_none());
}

#[test]
fn a_card_that_cannot_show_every_change_is_confirmed_in_a_terminal_alone() {
    let setup = setup();
    let vaults: Vec<String> = (0..200).map(|n| format!("\"test://V{n}\"")).collect();
    *setup.config.lock().unwrap() = format!("[secrets]\nagent_vaults = [{}]\n", vaults.join(","));
    setup.secrets.check_pending();
    let card = setup.secrets.requests(&Who::Owner)[0].clone();
    let confirm = card.confirm.unwrap();
    assert_eq!(confirm.changes, [crate::asks::elsewhere()]);
    let yes = DecideArgs {
        request: card.id.clone(),
        allow: true,
        scope: None,
        minutes: None,
        vault: None,
        value: None,
        also: Vec::new(),
    };
    let refused = setup.secrets.decide(&APP(), &yes).unwrap_err();
    assert!(
        format!("{refused:#}").contains("vendetta secret confirm"),
        "{refused:#}"
    );
    assert!(setup.secrets.confirm(&Who::Owner, &confirm.hash).is_err());
    // It waits still; the terminal, which lists them all, confirms it.
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);
    let pending = setup.secrets.policy_view().unwrap().config_pending.unwrap();
    setup.secrets.confirm(&Who::Owner, &pending.hash).unwrap();
    let view = setup.secrets.policy_view().unwrap();
    assert_eq!(view.config.agent_vaults.len(), 200);
    assert!(view.config_pending.is_none());
}

#[test]
fn corrupt_or_newer_pending_json_falls_back_to_empty_without_breaking_store() {
    let setup = setup();
    let dir = setup.dir.path().join("secrets");
    std::fs::create_dir_all(&dir).unwrap();
    // Corrupt JSON does not break policy_view / store opening.
    std::fs::write(dir.join("pending.json"), b"{not valid json").unwrap();
    assert!(setup.secrets.policy_view().is_ok());
    // Unknown future fields are ignored cleanly.
    std::fs::write(
        dir.join("pending.json"),
        b"{\"alerted\":\"abc\",\"future_field\":123}",
    )
    .unwrap();
    *setup.secrets.store.lock().unwrap() = None;
    assert!(setup.secrets.policy_view().is_ok());
}

#[test]
fn check_pending_respects_deciding_lock_confirm_closes_card_and_alerted_waits_for_delivery() {
    let setup = setup();
    *setup.config.lock().unwrap() = "[secrets]\nagent_vaults = [\"test://Work\"]\n".to_owned();
    // (c) Without any alert/tell callback installed, check_pending must NOT mark alerted on disk.
    *setup.secrets.alert.lock().unwrap() = None;
    *setup.secrets.tell.lock().unwrap() = None;
    setup.secrets.check_pending();
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);

    // Once a callback is installed, the still-pending hash alerts once.
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let copy = heard.clone();
    *setup.secrets.alert.lock().unwrap() = Some(Arc::new(move |_, text: &str| {
        copy.lock().unwrap().push(text.to_owned());
    }));
    setup.secrets.check_pending();
    assert_eq!(heard.lock().unwrap().len(), 1);
    setup.secrets.check_pending();
    assert_eq!(heard.lock().unwrap().len(), 1);

    // (b) Terminal confirm() immediately settles the open Secrets card.
    let raw_hash = setup
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    setup.secrets.confirm(&Who::Owner, &raw_hash).unwrap();
    assert!(setup.secrets.requests(&Who::Owner).is_empty());

    // (a) While deciding lock is held, check_pending_secrets skips instead of racing.
    *setup.config.lock().unwrap() = "[secrets]\nagent_vaults = [\"test://*\"]\n".to_owned();
    let guard = setup.secrets.deciding.lock().unwrap();
    setup.secrets.check_pending();
    assert!(
        setup.secrets.requests(&Who::Owner).is_empty(),
        "check_pending must not raise while deciding lock is held"
    );
    drop(guard);
    setup.secrets.check_pending();
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);
}

#[test]
fn a_provider_that_is_enabled_but_not_up_is_not_called_absent() {
    let mut setup = setup();
    setup.secrets.late = Duration::ZERO;
    setup.served.lock().unwrap().clear();
    let reference = SecretRef::parse("test://Agents/GitHub PAT").unwrap();
    let readable = || {
        let path = ["token".to_owned()];
        setup
            .secrets
            .config_readable("telegram", &path, &reference, &AtomicBool::new(false))
    };
    assert_eq!(readable(), crate::Readable::NoProvider);
    setup.started.lock().unwrap().enabled = vec!["fake".to_owned()];
    assert_eq!(readable(), crate::Readable::Unknown);
}
