//! Saves where several providers run, asked ahead of the command that makes
//! the value, and after one that failed. Every value here is a fixture.
use super::*;
use crate::requests::{KEPT_MOST, KEPT_TOTAL};
use crate::tests::{Setup, VALUE, agent, code, decide, save, setup, stop, stored, vault};
use vendetta_protocol::secrets::{
    KEPT, MAX_VALUE, ProviderState, SecretSaveCheckAnswer, SecretSaveCheckArgs, Vault,
};

/// Beside `test`, whose Agents, Builds and read-only Archive an agent sees and
/// whose Private it does not: `bw` and `synced`.
fn providers(bw: ProviderState, vaults: &[&str]) -> Setup {
    let setup = setup();
    let vaults: Vec<Vault> = vaults
        .iter()
        .map(|name| vault(&format!("bw-{name}"), name))
        .collect();
    let synced = Vault {
        writable: false,
        ..vault("synced", "synced")
    };
    setup.others.lock().unwrap().extend([
        ("bw".to_owned(), (bw, vaults)),
        ("synced".to_owned(), (ProviderState::Ready, vec![synced])),
    ]);
    setup.served.lock().unwrap().extend([
        ("bw".to_owned(), "bitwarden".to_owned()),
        ("synced".to_owned(), "vendetta".to_owned()),
    ]);
    policy(
        &setup,
        r#"agent_vaults = ["test://Agents", "test://Builds", "test://Archive", "bw://Agents", "bw://Work"]"#,
    );
    setup
}

/// Config's `[secrets]` as `lines`, confirmed.
fn policy(setup: &Setup, lines: &str) {
    *setup.config.lock().unwrap() = format!("[secrets]\n{lines}\n");
    let pending = setup.secrets.policy_view().unwrap().config_pending;
    if let Some(pending) = pending {
        setup.secrets.confirm(&Who::Owner, &pending.hash).unwrap();
    }
}

fn plain(vault: &str) -> SaveAsk {
    SaveAsk {
        scheme: None,
        ..save(vault, "Deploy")
    }
}

/// Picks up the value the worker holds for `request`.
fn own(request: &str, vault: &str) -> SaveAsk {
    SaveAsk {
        held: Held::default(),
        ..made(request, vault)
    }
}

/// Brings a value for `request`.
fn made(request: &str, vault: &str) -> SaveAsk {
    SaveAsk {
        request: Some(request.to_owned()),
        ..plain(vault)
    }
}

/// Hands a value over once an answer was lost.
fn handed(vault: &str) -> SaveAsk {
    SaveAsk {
        hold: true,
        ..plain(vault)
    }
}

fn args(vault: &str) -> SecretSaveCheckArgs {
    SecretSaveCheckArgs {
        scheme: None,
        vault: vault.into(),
        title: "Deploy".into(),
        username: None,
        urls: Vec::new(),
        fields: vec!["password".into()],
        note: None,
        reason: None,
        ask: true,
        wait_ms: Some(0),
        request: None,
    }
}

fn on(request: &str, vault: &str) -> SecretSaveCheckArgs {
    SecretSaveCheckArgs {
        request: Some(request.to_owned()),
        ..args(vault)
    }
}

/// Asks the owner nothing.
fn quiet(vault: &str) -> SecretSaveCheckArgs {
    SecretSaveCheckArgs {
        ask: false,
        ..args(vault)
    }
}

fn me() -> Who {
    Who::Agent(agent("c1"))
}

fn check(setup: &Setup, who: &Who, args: SecretSaveCheckArgs) -> Result<SecretSaveCheckAnswer> {
    setup.secrets.save_check(who, args, &stop())
}

fn put(setup: &Setup, who: &Who, ask: SaveAsk) -> Result<(SecretRef, Saved, GrantedBy)> {
    setup.secrets.save(who, ask, &stop())
}

fn words(result: Result<impl std::fmt::Debug>) -> String {
    format!("{:#}", result.unwrap_err())
}

fn asked(result: Result<impl std::fmt::Debug>) -> String {
    let text = words(result);
    let id = text.strip_prefix("secrets_pending: request ");
    id.unwrap_or_else(|| panic!("{text}")).to_owned()
}

fn kept(text: &str) -> String {
    let (_, id) = text.split_once(KEPT).unwrap_or_else(|| panic!("{text}"));
    id.to_owned()
}

fn saved(setup: &Setup) -> Vec<(String, String)> {
    setup.calls.lock().unwrap().saved.clone()
}

#[test]
fn a_plain_name_is_the_one_provider_with_that_vault() {
    let setup = providers(ProviderState::Ready, &["Work", "Bank"]);
    // By id too, and the save itself reads a name the same way.
    for (named, scheme, id) in [
        ("Agents", "test", "v-a"),
        ("Work", "bw", "bw-Work"),
        ("v-b", "test", "v-b"),
    ] {
        let found = check(&setup, &Who::Owner, args(named)).unwrap();
        assert_eq!((&*found.scheme, &*found.vault.id), (scheme, id));
    }
    let (reference, ..) = put(&setup, &Who::Owner, plain("Builds")).unwrap();
    assert_eq!(reference.to_string(), "test://Builds/Deploy");
}

#[test]
fn a_name_in_several_providers_is_refused_with_only_what_the_caller_sees() {
    let setup = providers(ProviderState::Ready, &["Agents", "Private", "Builds"]);
    let text = words(check(&setup, &me(), args("Agents")));
    assert!(text.starts_with("secrets_ambiguous: "), "{text}");
    assert!(text.contains("bw://Agents, test://Agents"), "{text}");
    // bw's Builds is not this agent's: the name is one vault to it, and two to
    // the owner.
    let quiet = quiet("Builds");
    assert_eq!(check(&setup, &me(), quiet).unwrap().scheme, "test");
    let text = words(check(&setup, &Who::Owner, args("Builds")));
    assert!(text.contains("bw://Builds, test://Builds"), "{text}");
    // Two it may not see read as none.
    let text = words(check(&setup, &me(), args("Private")));
    let none = words(check(&setup, &me(), args("Nowhere")));
    assert!(text.starts_with("secrets_not_found: "), "{text}");
    assert_eq!(text.replace("Private", "Nowhere"), none);
    for scheme in ["test", "bw", "synced"] {
        assert!(!text.contains(scheme), "{text}");
    }
}

#[test]
fn vaults_named_alike_in_one_provider_are_named_by_id() {
    let setup = providers(ProviderState::Ready, &[]);
    setup.others.lock().unwrap().insert(
        "bw".into(),
        (
            ProviderState::Ready,
            vec![vault("one", "Work"), vault("two", "Work")],
        ),
    );
    let text = words(check(&setup, &me(), args("Work")));
    assert!(text.contains("bw://one, bw://two"), "{text}");
    assert_eq!(
        check(&setup, &Who::Owner, args("two")).unwrap().vault.id,
        "two"
    );
}

/// Beside `test`, `bw` with `vaults` by id and name, all of them agents'.
fn odd(vaults: &[(&str, &str)]) -> Setup {
    let setup = providers(ProviderState::Ready, &[]);
    let vaults = vaults.iter().map(|(id, name)| vault(id, name)).collect();
    let bw = (ProviderState::Ready, vaults);
    setup.others.lock().unwrap().insert("bw".into(), bw);
    policy(
        &setup,
        r#"agent_vaults = ["test://Agents", "bw://*"]
save_vaults = ["bw://*"]"#,
    );
    setup
}

#[test]
fn a_vault_whose_name_no_reference_can_hold_is_named_by_its_id() {
    let long = "я".repeat(144);
    let setup = odd(&[("long", &long), ("tab", "two\tparts"), ("star", "*")]);
    for who in [me(), Who::Owner] {
        for (named, id) in [
            ("long", "long"),
            (&*long, "long"),
            ("tab", "tab"),
            ("two\tparts", "tab"),
        ] {
            assert_eq!(check(&setup, &who, args(named)).unwrap().vault.id, id);
            let (reference, ..) = put(&setup, &who, plain(named)).unwrap();
            assert_eq!(reference.to_string(), format!("bw://{id}/Deploy"));
        }
    }
    // Named in a list of choices the same way, whatever can be written of each.
    let setup = odd(&[("one", &long), ("t\tid", &long), ("Agents", "x")]);
    let text = words(check(&setup, &me(), args(&long)));
    assert!(
        text.ends_with("bw://one, one of bw:// that no reference can name"),
        "{text}"
    );
}

#[test]
fn an_item_no_reference_could_name_is_refused_before_it_is_saved() {
    let setup = odd(&[("t\tid", "t\tname"), (&"i".repeat(256), &"n".repeat(256))]);
    let refused = |vault: &str, title: &str, says: &str| {
        let ahead = SecretSaveCheckArgs {
            title: title.into(),
            ..args(vault)
        };
        let text = words(check(&setup, &me(), ahead));
        assert!(text.contains(says), "{text}");
        let ask = SaveAsk {
            title: title.into(),
            ..plain(vault)
        };
        let text = words(put(&setup, &me(), ask));
        assert!(text.contains(says), "{text}");
        kept(&text);
    };
    refused("t\tid", "Deploy", "neither the vault's name nor its id");
    let slashes = "/".repeat(256);
    refused(&"n".repeat(256), &slashes, "the title is too long");
    assert!(saved(&setup).is_empty());
    let short = SaveAsk {
        title: "/".repeat(200),
        ..plain(&"n".repeat(256))
    };
    put(&setup, &me(), short).unwrap();
    // Its id is short enough: the item is saved, and named by it.
    let setup = odd(&[("short", &"n".repeat(256))]);
    let ask = SaveAsk {
        title: slashes.clone(),
        ..plain("short")
    };
    let (reference, ..) = put(&setup, &me(), ask).unwrap();
    assert_eq!((reference.vault(), reference.item()), ("short", &*slashes));
    // Nor may the owner pick such a vault on another's card.
    let setup = odd(&[("fine", "Fine"), ("t\tid", "t\tname")]);
    policy(&setup, r#"agent_vaults = ["bw://*"]"#);
    asked(check(&setup, &me(), args("Fine")));
    let card = setup.secrets.requests(&Who::Owner)[0].clone().save.unwrap();
    assert_eq!(card.vaults.len(), 1);
}

#[test]
fn a_value_handed_over_while_its_card_is_open_waits_on_that_card() {
    let setup = setup();
    let hold = |who: &Who, vault: &str, value: &str| {
        let mut ask = handed(vault);
        ask.held.fields = [("password".to_owned(), SecretValue::new(value.into()))].into();
        put(&setup, who, ask)
    };
    let card = asked(put(&setup, &me(), plain("Agents")));
    // By either name of the vault, and as often as it is handed over.
    assert_eq!(asked(hold(&me(), "Agents", VALUE)), card);
    assert_eq!(asked(hold(&me(), "v-a", VALUE)), card);
    assert_eq!(setup.secrets.requests(&Who::Owner).len(), 1);
    // Another value is not the card's, which is said, and waits as its own.
    let text = words(hold(&me(), "Agents", "fixture-other-4567"));
    let says = format!("Request {card} saves another value under this title, not this one; ");
    assert!(text.contains(&says), "{text}");
    assert_ne!(kept(&text), card);
    // Another agent, or another vault, learns nothing of the card.
    for text in [
        words(hold(&Who::Agent(agent("c2")), "Agents", VALUE)),
        words(hold(&me(), "Builds", VALUE)),
    ] {
        assert!(!text.contains(&card), "{text}");
        kept(&text);
    }
    // Allowed and not saved yet, it is still the one; saved, it is not.
    decide(&setup, &card, true, None);
    assert_eq!(asked(hold(&me(), "Agents", VALUE)), card);
    put(&setup, &me(), own(&card, "Agents")).unwrap();
    assert_eq!(saved(&setup).len(), 1);
    kept(&words(hold(&me(), "Agents", VALUE)));
    // An agent that comes back for it is not told to make another.
    let text = words(check(&setup, &me(), on(&card, "Agents")));
    assert!(text.contains("may be saved: search"), "{text}");
}

#[test]
fn a_save_that_fails_once_allowed_keeps_its_value_under_its_cards_request() {
    let setup = setup();
    let own = |card: &str| own(card, "Agents");
    let card = asked(put(&setup, &me(), plain("Agents")));
    decide(&setup, &card, true, None);
    *setup.fails.lock().unwrap() = Some(error(ErrorCode::Locked, ""));
    let text = words(put(&setup, &me(), own(&card)));
    assert_eq!(kept(&text), card);
    // The owner is asked again, on a card the value moves to.
    let next = asked(put(&setup, &me(), own(&card)));
    assert_ne!(next, card);
    decide(&setup, &next, true, None);
    // Which one, the same caller is told, and no other.
    let text = words(put(&setup, &me(), own(&card)));
    assert!(text.contains(&format!("on request {next} now")), "{text}");
    let text = words(check(&setup, &me(), on(&card, "Agents")));
    assert!(text.contains(&format!("on request {next} now")), "{text}");
    let text = words(put(&setup, &Who::Agent(agent("c2")), own(&card)));
    assert!(!text.contains(&next), "{text}");
    put(&setup, &me(), own(&next)).unwrap();
    assert_eq!(saved(&setup).len(), 1);
    // So is a value made once the owner allowed it.
    let ahead = asked(check(&setup, &me(), args("Agents")));
    decide(&setup, &ahead, true, None);
    *setup.fails.lock().unwrap() = Some(error(ErrorCode::Locked, ""));
    let text = words(put(&setup, &me(), made(&ahead, "Agents")));
    assert_eq!(kept(&text), ahead);
}

#[test]
fn a_provider_that_does_not_answer_is_said_in_place_of_no_such_vault() {
    let setup = providers(ProviderState::Locked, &[]);
    let text = words(check(&setup, &me(), args("Work")));
    assert!(text.starts_with("secrets_locked: "), "{text}");
    assert!(
        text.contains("bw://") && text.contains("is locked"),
        "{text}"
    );
    // The policy names Agents in both: the locked one may be the one meant.
    let text = words(check(&setup, &me(), args("Agents")));
    assert!(text.starts_with("secrets_locked: "), "{text}");
    assert!(text.contains("test://Agents"), "{text}");
    // Builds is only test's, by the policy: the locked one is not in question.
    let builds = quiet("Builds");
    assert_eq!(check(&setup, &me(), builds).unwrap().scheme, "test");
    // An agent that sees nothing of the locked one does not hear of it.
    policy(&setup, r#"agent_vaults = ["test://Agents"]"#);
    let text = words(check(&setup, &me(), args("Work")));
    assert!(
        text.starts_with("secrets_not_found: ") && !text.contains("bw"),
        "{text}"
    );
    let text = words(check(&setup, &Who::Owner, args("Work")));
    assert!(text.contains("bw:// does not answer"), "{text}");
}

#[test]
fn a_provider_the_policy_names_and_nothing_serves_is_said() {
    let setup = providers(ProviderState::Ready, &[]);
    policy(&setup, r#"agent_vaults = ["pass://Work", "test://Agents"]"#);
    let text = words(check(&setup, &me(), args("Work")));
    assert!(text.starts_with("secrets_unavailable: "), "{text}");
    assert!(text.contains("pass://"), "{text}");
    // It runs nowhere here, so Agents is test's whatever the policy says of it.
    policy(
        &setup,
        r#"agent_vaults = ["pass://Agents", "test://Agents"]"#,
    );
    let agents = quiet("Agents");
    assert_eq!(check(&setup, &me(), agents).unwrap().scheme, "test");
}

#[test]
fn a_check_refuses_what_the_save_would_and_asks_nobody() {
    let setup = providers(ProviderState::Ready, &["Work"]);
    let refused = |code: &str, says: &str, change: &dyn Fn(&mut SecretSaveCheckArgs)| {
        for who in [me(), Who::Owner] {
            let mut asked = args("Work");
            change(&mut asked);
            let text = words(check(&setup, &who, asked));
            assert!(
                text.starts_with(&format!("secrets_{code}: ")) && text.contains(says),
                "{text}"
            );
        }
    };
    refused("read_only", "", &|ask| ask.vault = "Archive".into());
    refused("not_found", "", &|ask| ask.vault = "Nowhere".into());
    refused("failed", "title", &|ask| ask.title = "two\nlines".into());
    refused("failed", "title", &|ask| ask.title = "x".repeat(257));
    refused("failed", "note", &|ask| ask.note = Some("é".repeat(513)));
    refused("failed", "fields", &|ask| ask.fields = Vec::new());
    refused("failed", "URL", &|ask| ask.urls = vec!["u".into(); 17]);
    assert!(setup.secrets.requests(&Who::Owner).is_empty(), "no card");
    assert!(saved(&setup).is_empty());
    // What #388 saved: neither its title nor its note is refused.
    let mut fine = args("Work");
    fine.title = "Deploy token (CI) · 2026-12-09".into();
    fine.note = Some("Pages: write · no expiry".into());
    assert!(check(&setup, &Who::Owner, fine).is_ok());
}

#[test]
fn a_provider_refuses_its_own_field_names_and_titles_ahead() {
    let setup = setup();
    let mine = vec![vault("mine", "Mine")];
    setup.others.lock().unwrap().extend([
        ("pass".to_owned(), (ProviderState::Ready, mine.clone())),
        (
            "local".to_owned(),
            (ProviderState::Ready, vec![vault("v-a", "Agents")]),
        ),
    ]);
    setup.served.lock().unwrap().extend([
        ("pass".to_owned(), "proton-pass".to_owned()),
        ("local".to_owned(), "local-secrets".to_owned()),
    ]);
    let mut kept_by_the_login = args("Mine");
    kept_by_the_login.fields = vec!["Email".into()];
    let text = words(check(&setup, &Who::Owner, kept_by_the_login));
    assert!(text.contains("Email"), "{text}");
    let mut held_already = args("Agents");
    held_already.scheme = Some("local".into());
    held_already.title = "GitHub PAT".into();
    assert_eq!(
        code(check(&setup, &Who::Owner, held_already)),
        Some(ErrorCode::Exists)
    );
    // `local://` makes a vault that is named with it, by a name that can be a
    // file's; a plain name makes none.
    let mut new = args("New");
    new.scheme = Some("local".into());
    assert_eq!(
        check(&setup, &Who::Owner, new.clone()).unwrap().vault.id,
        "New"
    );
    new.vault = "a/b".into();
    assert!(check(&setup, &Who::Owner, new).is_err());
    assert_eq!(
        code(check(&setup, &Who::Owner, args("New"))),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn the_owner_decides_before_the_value_is_made() {
    let setup = providers(ProviderState::Ready, &["Work"]);
    let mut first = args("Builds");
    first.note = Some("for CI".into());
    let id = asked(check(&setup, &me(), first));
    let shown = setup.secrets.requests(&Who::Owner)[0].clone().save.unwrap();
    assert_eq!((&*shown.title, &*shown.vault.name), ("Deploy", "Builds"));
    assert_eq!(shown.fields, ["password"]);
    let again = on(&id, "Builds");
    // Undecided, or another's: no value is made.
    assert_eq!(asked(check(&setup, &me(), again.clone())), id);
    assert_eq!(
        code(check(&setup, &Who::Agent(agent("c2")), again.clone())),
        Some(ErrorCode::NotFound)
    );
    let picked = DecideArgs {
        request: id.clone(),
        allow: true,
        scope: None,
        minutes: None,
        vault: Some("v-a".into()),
        value: None,
        also: Vec::new(),
    };
    setup.secrets.decide(&Who::Owner, &picked).unwrap();
    // The value is for what the owner was asked, nothing else.
    for change in [
        SecretSaveCheckArgs {
            title: "Other".into(),
            ..again.clone()
        },
        SecretSaveCheckArgs {
            fields: vec!["token".into()],
            ..again.clone()
        },
    ] {
        let text = words(check(&setup, &me(), change));
        assert!(text.contains("asked to save “Deploy”"), "{text}");
    }
    // Locked since: still no value.
    *setup.state.lock().unwrap() = ProviderState::Locked;
    assert_eq!(
        code(check(&setup, &me(), again.clone())),
        Some(ErrorCode::Locked)
    );
    *setup.state.lock().unwrap() = ProviderState::Ready;
    let allowed = check(&setup, &me(), again.clone()).unwrap();
    assert_eq!((allowed.vault.id.as_str(), allowed.held), ("v-a", false));
    assert_eq!(allowed.request.as_deref(), Some(id.as_str()));
    let (reference, _, granted) = put(&setup, &me(), made(&id, "Builds")).unwrap();
    assert_eq!(reference.to_string(), "test://Agents/Deploy");
    assert!(matches!(granted, GrantedBy::Grant { .. }));
    // Used: another run makes no value.
    assert_eq!(code(check(&setup, &me(), again)), Some(ErrorCode::Expired));
    assert_eq!(saved(&setup).len(), 1);
}

#[test]
fn a_denied_or_revoked_request_makes_no_value() {
    let setup = providers(ProviderState::Ready, &["Work"]);
    let again = |id: &str| on(id, "Builds");
    let id = asked(check(&setup, &me(), args("Builds")));
    decide(&setup, &id, false, None);
    assert_eq!(
        code(check(&setup, &me(), again(&id))),
        Some(ErrorCode::Denied)
    );
    let id = asked(check(&setup, &me(), args("Builds")));
    let grant = decide(&setup, &id, true, None).unwrap();
    setup.secrets.revoke(&Who::Owner, &grant).unwrap();
    assert_eq!(
        code(check(&setup, &me(), again(&id))),
        Some(ErrorCode::Expired)
    );
    // Revoked while the command ran: nothing is saved, and the value waits.
    let text = words(put(&setup, &me(), made(&id, "Builds")));
    assert!(text.starts_with("secrets_expired: "), "{text}");
    kept(&text);
    assert!(saved(&setup).is_empty());
}

#[test]
fn a_save_that_fails_keeps_its_value_for_its_caller_alone() {
    let setup = providers(ProviderState::Ready, &["Work"]);
    policy(
        &setup,
        r#"agent_vaults = ["test://Agents", "test://Builds"]
save_vaults = ["test://Agents"]"#,
    );
    *setup.fails.lock().unwrap() = Some(error(ErrorCode::Failed, "the store is down"));
    let text = words(put(&setup, &me(), plain("Agents")));
    assert!(
        text.starts_with("secrets_failed: the store is down; "),
        "{text}"
    );
    assert!(!text.contains(VALUE));
    let id = kept(&text);
    let again = |vault: &str| own(&id, vault);
    let ahead = |vault: &str| on(&id, vault);
    // Another's, the owner's terminal included, is not found.
    for other in [Who::Agent(agent("c2")), Who::Owner] {
        assert_eq!(
            code(check(&setup, &other, ahead("Agents"))),
            Some(ErrorCode::NotFound)
        );
        assert_eq!(
            code(put(&setup, &other, again("Agents"))),
            Some(ErrorCode::NotFound)
        );
    }
    // The check says the worker holds it, so no command runs again, and still
    // refuses a vault that takes no save.
    assert!(check(&setup, &me(), ahead("Agents")).unwrap().held);
    assert_eq!(
        code(check(&setup, &me(), ahead("Private"))),
        Some(ErrorCode::NotFound)
    );
    // A second failure keeps it under the same request.
    let text = words(put(&setup, &me(), again("Private")));
    assert_eq!(kept(&text), id);
    // Another vault asks the owner as any save, the value on that card.
    let card = asked(put(&setup, &me(), again("Builds")));
    assert_ne!(card, id);
    decide(&setup, &card, true, None);
    let (reference, ..) = put(&setup, &me(), own(&card, "Builds")).unwrap();
    assert_eq!(reference.to_string(), "test://Builds/Deploy");
    assert_eq!(saved(&setup), [("v-b".to_owned(), "Deploy".to_owned())]);
    // Saved, so it is kept no more, and nothing was written down.
    assert_eq!(
        code(put(&setup, &me(), again("Agents"))),
        Some(ErrorCode::Expired)
    );
    assert!(!stored(&setup).contains(VALUE));
}

#[test]
fn a_kept_value_ends_with_its_time_and_few_are_kept() {
    let setup = setup();
    let hold = handed("Agents");
    let id = kept(&words(put(&setup, &me(), hold.clone())));
    assert!(saved(&setup).is_empty(), "held, not saved");
    let ahead = on(&id, "Agents");
    assert!(check(&setup, &me(), ahead.clone()).unwrap().held);
    setup.secrets.upkeep(now_ms() + REQUEST_LIFETIME_MS + 1);
    assert_eq!(code(check(&setup, &me(), ahead)), Some(ErrorCode::Expired));
    let holds = |who: &Who| words(put(&setup, who, hold.clone()));
    let first = kept(&holds(&me()));
    for _ in 1..KEPT_MOST {
        kept(&holds(&me()));
    }
    assert!(holds(&me()).contains("the worker does not keep the value"));
    // One tried again keeps its place.
    let text = words(put(&setup, &me(), own(&first, "Nowhere")));
    assert_eq!(kept(&text), first);
    // Another agent's are its own; a sandbox's agents, whom it names itself, share
    // one limit; and all have one.
    let sandboxed = |name: &str, key: usize| {
        Who::Agent(AgentRef {
            sandbox: Some(name.into()),
            ..agent(&format!("sandbox:{name}:{key}"))
        })
    };
    for key in 0..KEPT_MOST {
        kept(&holds(&sandboxed("pinebox", key)));
    }
    assert!(holds(&sandboxed("pinebox", KEPT_MOST)).contains("the worker does not keep the value"));
    for key in 2 * KEPT_MOST..KEPT_TOTAL {
        kept(&holds(&Who::Agent(agent(&format!("other-{key}")))));
    }
    assert!(holds(&Who::Agent(agent("last"))).contains("the worker does not keep the value"));
}

#[test]
fn what_is_kept_is_within_a_saves_bounds() {
    let setup = setup();
    let hold = |change: &dyn Fn(&mut Held)| {
        let mut ask = handed("Agents");
        change(&mut ask.held);
        words(put(&setup, &me(), ask))
    };
    // The value stays, with every part that fits; the others are named.
    let taken = |text: &str| {
        let requests = &setup.secrets.requests;
        requests.take_kept(&kept(text), now_ms()).unwrap()
    };
    let full = |held: &mut Held| {
        held.note = Some("for CI".into());
        held.username = Some("bot".into());
        held.urls = vec!["https://a.example".into()];
    };
    let text = hold(&full);
    assert!(!text.contains("does not fit"), "{text}");
    for (change, named) in [
        (
            &(|held: &mut Held| held.note = Some("n".repeat(1025))) as &dyn Fn(&mut Held),
            "the note",
        ),
        (
            &|held| held.username = Some("two\nlines".into()),
            "the username",
        ),
        (&|held| held.urls = vec!["u".into(); 17], "the URLs"),
        (
            &|held| {
                held.note = Some("n".repeat(1025));
                held.urls.push("u".repeat(1025));
            },
            "the note, the URLs",
        ),
    ] {
        let text = hold(&|held| {
            full(held);
            change(held);
        });
        assert!(text.contains(&format!("does not fit: {named}; ")), "{text}");
        let held = taken(&text);
        assert_eq!(held.fields.len(), 1);
        assert_eq!(held.note.is_none(), named.contains("note"));
        assert_eq!(held.username.is_none(), named.contains("username"));
        assert_eq!(held.urls.is_empty(), named.contains("URLs"));
    }
    let named = |name: String| {
        move |held: &mut Held| {
            held.fields = [(name.clone(), SecretValue::new(VALUE.into()))].into();
        }
    };
    let many = |held: &mut Held| {
        held.fields = (0..9)
            .map(|n| (n.to_string(), SecretValue::new(VALUE.into())))
            .collect();
    };
    let long = |held: &mut Held| {
        let value = SecretValue::new("x".repeat(MAX_VALUE + 1));
        held.fields = [("password".to_owned(), value)].into();
    };
    for change in [&named("f".repeat(65)) as &dyn Fn(&mut Held), &many, &long] {
        let text = hold(change);
        assert!(
            text.contains("the value is lost") && !text.contains(KEPT),
            "{text}"
        );
    }
}

#[test]
fn only_the_owners_denial_drops_a_value() {
    let setup = setup();
    // A provider's codes are not the owner's, nor a request's.
    for theirs in [ErrorCode::Denied, ErrorCode::Pending, ErrorCode::Expired] {
        *setup.fails.lock().unwrap() = Some(error(theirs, "the password manager refused it"));
        let text = words(put(&setup, &Who::Owner, plain("Agents")));
        assert!(text.starts_with(theirs.as_str()), "{text}");
        kept(&text);
    }
    let card = asked(put(&setup, &me(), plain("Agents")));
    decide(&setup, &card, false, None);
    let text = words(put(&setup, &me(), made(&card, "Agents")));
    assert_eq!(
        text,
        "secrets_denied: the owner said no; the value is dropped"
    );
}

#[test]
fn kept_values_and_requests_follow_a_renamed_conversation() {
    let setup = setup();
    let process = Who::Agent(agent("process"));
    let conversation = Who::Agent(agent("conv"));
    let hold = handed("Agents");
    let held = kept(&words(put(&setup, &process, hold)));
    let card = asked(put(&setup, &process, plain("Agents")));
    setup.secrets.renamed(&[("process".into(), "conv".into())]);
    decide(&setup, &card, true, None);
    for request in [held, card] {
        let again = own(&request, "Agents");
        assert_eq!(
            code(put(&setup, &process, again.clone())),
            Some(ErrorCode::NotFound)
        );
        let result = put(&setup, &conversation, again);
        if let Err(error) = &result {
            // The kept one asks the owner as any save, for the conversation.
            assert!(
                error.to_string().starts_with("secrets_pending: "),
                "{error}"
            );
        }
    }
    assert_eq!(saved(&setup).len(), 1);
}

#[test]
fn a_retry_names_the_field_only_as_far_as_the_owner_allowed() {
    let setup = providers(ProviderState::Ready, &["Work"]);
    let hold = |names: &[&str]| {
        let mut ask = handed("Agents");
        ask.held.fields = names
            .iter()
            .map(|name| ((*name).to_owned(), SecretValue::new(VALUE.into())))
            .collect();
        kept(&words(put(&setup, &me(), ask)))
    };
    let named = |request: &str, names: &[&str]| SaveAsk {
        request: Some(request.to_owned()),
        held: Held {
            fields: names
                .iter()
                .map(|name| ((*name).to_owned(), SecretValue::new(String::new())))
                .collect(),
            ..Held::default()
        },
        ..plain("Agents")
    };
    let ahead = |request: &str, names: &[&str]| SecretSaveCheckArgs {
        request: Some(request.to_owned()),
        fields: names.iter().map(|name| (*name).to_owned()).collect(),
        ..args("Agents")
    };
    // A kept value's one field takes another name, which the owner is asked for.
    let id = hold(&["a.b"]);
    assert!(check(&setup, &me(), ahead(&id, &["token"])).unwrap().held);
    let card = asked(put(&setup, &me(), named(&id, &["token"])));
    let shown = setup.secrets.requests(&Who::Owner)[0].clone().save.unwrap();
    assert_eq!(shown.fields, ["token"]);
    // Asked, no other: neither the check nor the save goes on, and the card stays.
    for text in [
        words(check(&setup, &me(), ahead(&card, &["other"]))),
        words(put(&setup, &me(), named(&card, &["other"]))),
    ] {
        assert!(text.contains("field token: give the same"), "{text}");
    }
    decide(&setup, &card, true, None);
    let text = words(put(&setup, &me(), named(&card, &["other"])));
    assert!(text.contains("field token: give the same"), "{text}");
    assert!(saved(&setup).is_empty());
    assert!(check(&setup, &me(), ahead(&card, &["token"])).unwrap().held);
    let (_, saved, _) = put(&setup, &me(), named(&card, &[])).unwrap();
    assert_eq!(saved.item.fields, ["token"]);
    // Several fields keep their names, and the value waits on.
    let id = hold(&["one", "two"]);
    for text in [
        words(check(&setup, &me(), ahead(&id, &["token"]))),
        words(put(&setup, &me(), named(&id, &["token"]))),
    ] {
        assert!(text.contains("keeps the fields one, two"), "{text}");
    }
    assert!(check(&setup, &me(), ahead(&id, &[])).unwrap().held);
}

#[test]
fn a_value_sent_with_a_request_that_has_one_waits_as_its_own() {
    let setup = setup();
    let sent = |request: &str| {
        let ask = made(request, "Agents");
        words(put(&setup, &me(), ask))
    };
    let hold = handed("Agents");
    let held = kept(&words(put(&setup, &me(), hold)));
    let card = asked(put(&setup, &me(), plain("Agents")));
    let refused = |request: &str| {
        let text = sent(request);
        assert!(
            text.contains(&format!("{request} holds a value already")),
            "{text}"
        );
        assert_ne!(kept(&text), request);
    };
    refused(&held);
    refused(&card);
    decide(&setup, &card, true, None);
    refused(&card);
    assert!(saved(&setup).is_empty());
    // The card's own value is still the one saved.
    put(&setup, &me(), own(&card, "Agents")).unwrap();
    assert_eq!(saved(&setup).len(), 1);
    // Asked ahead and undecided, a card takes no value yet: that one waits too.
    let ahead = asked(check(&setup, &me(), args("Agents")));
    let text = sent(&ahead);
    assert!(
        text.contains(&format!("has not decided request {ahead} yet")),
        "{text}"
    );
    assert_ne!(kept(&text), ahead);
    decide(&setup, &ahead, true, None);
    put(&setup, &me(), made(&ahead, "Agents")).unwrap();
}

#[test]
fn a_retry_that_cannot_be_saved_leaves_the_kept_value_as_it_was() {
    let setup = setup();
    let mut hold = handed("Agents");
    hold.held.note = Some("for CI".into());
    let id = kept(&words(put(&setup, &Who::Owner, hold)));
    let again = |name: &str, note: Option<String>| {
        let ask = SaveAsk {
            request: Some(id.clone()),
            held: Held {
                fields: [(name.to_owned(), SecretValue::new(String::new()))].into(),
                note,
                ..Held::default()
            },
            ..plain("Agents")
        };
        put(&setup, &Who::Owner, ask)
    };
    for text in [
        words(again("", None)),
        words(again("two\nlines", None)),
        words(again(&"f".repeat(65), None)),
        words(again("token", Some("n".repeat(1025)))),
    ] {
        assert!(text.starts_with("secrets_failed: a "), "{text}");
        assert!(!text.contains("lost") && !text.contains(KEPT), "{text}");
    }
    let (_, saved, _) = again("token", None).unwrap();
    assert_eq!(saved.item.fields, ["token"]);
}

#[test]
fn a_save_that_cannot_be_recorded_is_still_a_save() {
    let setup = setup();
    let card = asked(put(&setup, &me(), plain("Agents")));
    decide(&setup, &card, true, None);
    // Its grant is used up in the store once more after the save.
    *setup.unwritable.lock().unwrap() = Some(setup.dir.path().join("secrets"));
    put(&setup, &me(), own(&card, "Agents")).unwrap();
    assert_eq!(saved(&setup).len(), 1);
}

#[test]
fn a_sandboxs_agent_saves_by_name_only_into_a_vault_its_project_gets_whole() {
    let setup = providers(ProviderState::Locked, &[]);
    policy(&setup, "agent_vaults = []");
    let mut given = Given::default();
    given.give_vault("test".into(), "v-b".into());
    given.give_item("test".into(), "v-p".into(), "i-bank".into());
    *setup.given.lock().unwrap() = given;
    let sandboxed = Who::Agent(AgentRef {
        sandbox: Some("pinebox".into()),
        project: Some("pinebox".into()),
        ..agent("sandbox:pinebox:c1")
    });
    let found = check(&setup, &sandboxed, quiet("Builds")).unwrap();
    assert_eq!(found.vault.id, "v-b");
    // One item of Private is its project's, the vault is not; bw is not at all.
    let text = words(check(&setup, &sandboxed, quiet("Private")));
    let none = words(check(&setup, &sandboxed, quiet("Nowhere")));
    assert_eq!(text.replace("Private", "Nowhere"), none);
    assert!(!text.contains("://") && !text.contains("bw"), "{text}");
    // An agent beside the sandbox gets nothing of what the project gets.
    assert_eq!(
        code(check(&setup, &me(), quiet("Builds"))),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn a_persons_agent_saves_by_name_into_what_the_admin_shares_after_a_card() {
    let setup = providers(ProviderState::Ready, &["Team"]);
    setup
        .served
        .lock()
        .unwrap()
        .retain(|(scheme, _)| scheme != "bw");
    *setup.admin.lock().unwrap() = vec!["bw".into()];
    policy(
        &setup,
        r#"agent_vaults = ["test://Agents"]
save_vaults = ["test://Agents", "bw://Team"]
yolo = true"#,
    );
    assert_eq!(check(&setup, &me(), args("Agents")).unwrap().request, None);
    asked(check(&setup, &me(), args("Team")));
    let card = setup.secrets.requests(&Who::Owner)[0].clone().save.unwrap();
    assert_eq!((&*card.scheme, &*card.vault.name), ("bw", "Team"));
    let text = words(check(&setup, &me(), args("Private")));
    assert!(text.starts_with("secrets_not_found: "), "{text}");
}

#[test]
fn a_stopping_worker_promises_to_keep_nothing() {
    let setup = setup();
    *setup.secrets.stopping.lock().unwrap() = Some(|| true);
    *setup.fails.lock().unwrap() = Some(error(ErrorCode::Unavailable, "it stopped"));
    let text = words(put(&setup, &Who::Owner, plain("Agents")));
    assert!(text.starts_with("worker_stopping: "), "{text}");
    // A card with the value on it ends with this worker too.
    let text = words(put(&setup, &me(), plain("Agents")));
    assert!(text.starts_with("worker_stopping: "), "{text}");
    assert!(!text.contains("lost"), "its caller has the value: {text}");
    // One that waited here goes with it, and is said to.
    *setup.secrets.stopping.lock().unwrap() = Some(|| false);
    let hold = handed("Agents");
    let id = kept(&words(put(&setup, &Who::Owner, hold)));
    *setup.secrets.stopping.lock().unwrap() = Some(|| true);
    *setup.fails.lock().unwrap() = Some(error(ErrorCode::Unavailable, "it stopped"));
    let text = words(put(&setup, &Who::Owner, own(&id, "Agents")));
    assert!(text.starts_with("worker_stopping: "), "{text}");
    assert!(text.contains("the value it kept is lost"), "{text}");
}
