//! The worker's secrets over a fixture provider and config, in process.
//! Every value here is a fixture.
use super::*;
use std::sync::atomic::Ordering;
use vendetta_protocol::secrets::{Vault, VaultName};

const VALUE: &str = "fixture-value-0123";

#[derive(Default)]
struct Calls {
    describe: Vec<String>,
    search: Vec<Option<Vec<String>>>,
    reveal: usize,
}

struct Fixture {
    served: Mutex<Vec<(String, String)>>,
    state: Arc<Mutex<ProviderState>>,
    calls: Arc<Mutex<Calls>>,
}

fn vault(id: &str, name: &str) -> Vault {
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
    fn status(&self, _: &str, _: &AtomicBool) -> Result<ProviderStatus> {
        Ok(ProviderStatus {
            name: "Fixture".into(),
            state: *self.state.lock().unwrap(),
            account: Some("owner@example.test".into()),
            vaults: vec![vault("v-a", "Agents"), vault("v-p", "Private")],
        })
    }
    fn search(&self, _: &str, args: &SearchArgs, _: &AtomicBool) -> Result<SearchResult> {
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
    fn describe(&self, reference: &SecretRef, _: Duration, _: &AtomicBool) -> Result<Described> {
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
    fn reveal(&self, _: &str, _: &RevealArgs, _: &AtomicBool) -> Result<SecretValue> {
        self.calls.lock().unwrap().reveal += 1;
        Ok(SecretValue::new(VALUE.into()))
    }
}

const CONFIG: &str = r#"
[secrets]
agent_vaults = ["test://Agents"]

[plugins.telegram]
token = { secret = "test://Agents/GitHub PAT" }
"#;

struct Setup {
    secrets: Secrets,
    calls: Arc<Mutex<Calls>>,
    state: Arc<Mutex<ProviderState>>,
    config: Arc<Mutex<String>>,
    alerts: Arc<Mutex<Vec<String>>>,
    dir: tempfile::TempDir,
}

/// A worker's secrets with the fixture serving `test`, the config confirmed.
fn setup() -> Setup {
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

fn unconfirmed() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(Mutex::new(Calls::default()));
    let state = Arc::new(Mutex::new(ProviderState::Ready));
    let config = Arc::new(Mutex::new(CONFIG.to_owned()));
    let alerts = Arc::new(Mutex::new(Vec::new()));
    let read = {
        let config = config.clone();
        Box::new(move || policy::parse_config(&config.lock().unwrap()))
    };
    let secrets = Secrets::new(
        dir.path().join("secrets"),
        Box::new(Fixture {
            served: Mutex::new(vec![("test".into(), "fake".into())]),
            calls: calls.clone(),
            state: state.clone(),
        }),
        read,
    );
    let heard = alerts.clone();
    *secrets.alert.lock().unwrap() = Some(Arc::new(move |title: &str, text: &str| {
        heard.lock().unwrap().push(format!("{title}: {text}"));
    }));
    Setup {
        secrets,
        calls,
        state,
        config,
        alerts,
        dir,
    }
}

fn agent(key: &str) -> AgentRef {
    AgentRef {
        conversation_key: key.into(),
        title: Some("Release".into()),
        provider: Some("claude".into()),
        project: Some("vendetta".into()),
        machine: None,
        person: None,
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

fn code(result: Result<impl std::fmt::Debug>) -> Option<ErrorCode> {
    ErrorCode::of(&format!("{:#}", result.unwrap_err()))
}

fn stop() -> AtomicBool {
    AtomicBool::new(false)
}

fn decide(setup: &Setup, request: &str, allow: bool, scope: Option<Scope>) -> Option<String> {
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
            },
        )
        .unwrap()
}

/// Every store file, read whole: never a value.
fn stored(setup: &Setup) -> String {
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
    assert_eq!(owner.providers[0].status.vaults.len(), 2);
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
    assert!(setup.secrets.requests().is_empty());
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
    let card = &setup.secrets.requests()[0];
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
    assert_eq!(
        granted,
        GrantedBy::Grant {
            grant: grant.clone()
        }
    );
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
    assert!(setup.secrets.requests().is_empty());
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
    let card = setup.secrets.requests()[0].clone();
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
    assert!(setup.secrets.requests().is_empty());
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
    assert!(!setup.secrets.approvals_on("telegram"));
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
    assert_eq!(entries[0].granted, Some(GrantedBy::Grant { grant }));
    assert_eq!(entries[0].items[0].title, "GitHub PAT");
}
