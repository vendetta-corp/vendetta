//! The question about config's secrets over a worker's restarts and updates,
//! where providers, plugins and the coordinator tell what they read late.
use super::*;
use crate::tests::{APP, CONFIG, FakeOwnerAgents, Setup, setup};
use std::sync::{Arc, Mutex, atomic::Ordering};
use vendetta_protocol::secrets::{ConfigReference, PluginReference};

const PROVIDER: &str = "[plugins.builds]\ncommand = [\"builds\"]\n";

fn coordinators(reference: &str) -> Vec<ConfigReference> {
    policy::coordinator_references(
        &toml::from_str(&format!("[ntfy]\ntoken = {{ secret = \"{reference}\" }}\n")).unwrap(),
    )
}

fn declared(reference: &str) -> Vec<PluginReference> {
    vec![PluginReference {
        owner: "hook".into(),
        reference: SecretRef::parse(reference).unwrap(),
    }]
}

fn cards(setup: &Setup) -> Vec<SecretRequest> {
    setup.secrets.requests(&Who::Owner)
}

fn titles(setup: &Setup) -> Vec<String> {
    let changes = cards(setup).remove(0).confirm.unwrap().changes;
    changes.into_iter().map(|change| change.title).collect()
}

fn alerts(setup: &Setup) -> usize {
    setup.alerts.lock().unwrap().len()
}

fn confirm(setup: &Setup) {
    let view = setup.secrets.policy_view().unwrap();
    let hash = view.config_pending.unwrap().hash;
    setup.secrets.confirm(&Who::Owner, &hash).unwrap();
}

/// What tells the worker late, in the order it does at a start.
const LATE: [&str; 3] = ["provider", "plugin", "coordinator"];

fn tell(setup: &Setup, who: &str) {
    match who {
        "provider" => *setup.served.lock().unwrap() = served(),
        "plugin" => {
            (setup.secrets).declare_plugin_references("notes", declared("pass://Builds/token"));
        }
        "coordinator" => {
            (setup.secrets).set_coordinator_references(coordinators("pass://Builds/key"));
        }
        // The worker's own config.
        _ => {
            *setup.config.lock().unwrap() +=
                "[plugins.ntfy]\ntoken = { secret = \"pass://Builds/own\" }\n"
        }
    }
}

fn served() -> Vec<(String, String)> {
    [("test", "fake"), ("pass", "builds")]
        .map(|(scheme, plugin)| (scheme.to_owned(), plugin.to_owned()))
        .to_vec()
}

/// A worker that was told by everyone; all but `open` is confirmed.
fn told(open: &str) -> Setup {
    let setup = setup();
    *setup.config.lock().unwrap() += PROVIDER;
    for who in LATE.into_iter().filter(|who| *who != open) {
        tell(&setup, who);
    }
    confirm(&setup);
    setup.secrets.check_pending();
    assert!(cards(&setup).is_empty() && alerts(&setup) == 0);
    if !open.is_empty() {
        tell(&setup, open);
        setup.secrets.check_pending();
        assert_eq!(cards(&setup).len(), 1, "{open}");
        assert_eq!(alerts(&setup), 1, "{open}");
    }
    setup
}

/// Restarts as an update does; `each` looks at every state on the way.
fn update(setup: &mut Setup, each: impl Fn(&Setup, &str)) {
    setup.served.lock().unwrap().clear();
    setup.restart();
    setup.secrets.check_pending();
    each(setup, "nobody told yet");
    for who in LATE {
        tell(setup, who);
        setup.secrets.check_pending();
        each(setup, who);
    }
}

const OPEN: [&str; 4] = ["provider", "plugin", "coordinator", "config"];

#[test]
fn an_update_asks_nothing_of_what_was_confirmed() {
    let mut setup = told("");
    for _ in 0..2 {
        update(&mut setup, |setup, when| {
            assert!(cards(setup).is_empty(), "{when}");
            assert_eq!(alerts(setup), 0, "{when}");
        });
    }
}

#[test]
fn an_open_question_stays_the_same_over_updates() {
    for open in OPEN {
        let mut setup = told(open);
        let id = cards(&setup).remove(0).id;
        for _ in 0..2 {
            update(&mut setup, |setup, when| {
                let ids: Vec<_> = cards(setup).into_iter().map(|card| card.id).collect();
                assert_eq!(ids, std::slice::from_ref(&id), "{open}, {when}");
                assert_eq!(alerts(setup), 1, "{open}, {when}");
            });
        }
        confirm(&setup);
        update(&mut setup, |setup, when| {
            assert!(cards(setup).is_empty(), "{open}, {when}");
        });
    }
}

#[test]
fn a_no_stays_a_no_over_updates() {
    for open in OPEN {
        let mut setup = told(open);
        let args = serde_json::json!({"request": cards(&setup)[0].id, "allow": false});
        let args = serde_json::from_value(args).unwrap();
        setup.secrets.decide(&APP(), &args).unwrap();
        for _ in 0..2 {
            update(&mut setup, |setup, when| {
                assert!(cards(setup).is_empty(), "{open}, {when}");
                assert_eq!(alerts(setup), 1, "{open}, {when}");
            });
        }
        assert!(
            setup
                .secrets
                .policy_view()
                .unwrap()
                .config_pending
                .is_some()
        );
    }
}

/// One card, of the new reference alone, whoever names it.
#[test]
fn what_is_new_at_an_update_is_asked_once_and_alone() {
    let mut setup = told("");
    tell(&setup, "config");
    update(&mut setup, |setup, when| {
        assert_eq!(cards(setup).len(), 1, "{when}");
        assert_eq!(titles(setup), ["ntfy · token"], "{when}");
        assert_eq!(alerts(setup), 1, "{when}");
    });

    // The coordinator's changed while this worker was away.
    let mut setup = told("");
    update(&mut setup, |setup, _| assert!(cards(setup).is_empty()));
    (setup.secrets).set_coordinator_references(coordinators("pass://Builds/other"));
    setup.secrets.check_pending();
    assert_eq!(titles(&setup), ["coordinator-ntfy · token"]);
    assert_eq!(alerts(&setup), 1);
}

/// What is confirmed coming or going is no other question.
#[test]
fn a_confirmed_reference_taken_away_leaves_the_question() {
    let setup = told("plugin");
    let id = cards(&setup).remove(0).id;
    setup.secrets.set_coordinator_references(Vec::new());
    setup.secrets.check_pending();
    assert_eq!(cards(&setup).remove(0).id, id);
    assert_eq!(alerts(&setup), 1);
}

/// The state file of a version that kept only the hashes.
#[test]
fn a_question_kept_by_its_hash_alone_is_still_the_same() {
    for (open, key) in OPEN.iter().flat_map(|o| [(*o, "alerted"), (*o, "denied")]) {
        let mut setup = told(open);
        let changes = cards(&setup).remove(0).confirm.unwrap().changes;
        let hash = asks::secrets_confirm_hash(&changes, &"a".repeat(64));
        let file = setup.dir.path().join("secrets/pending.json");
        std::fs::write(
            &file,
            serde_json::json!({"alerted": hash, key: hash}).to_string(),
        )
        .unwrap();
        update(&mut setup, |setup, when| {
            assert_eq!(alerts(setup), 1, "{open}, {key}, {when}");
        });
        assert_eq!(cards(&setup).len(), usize::from(key == "alerted"), "{open}");
    }
}

/// A yes given before everyone told takes back nothing confirmed, and is none
/// to what was taken away and written again.
#[test]
fn a_yes_right_after_a_restart_keeps_what_was_confirmed() {
    let mut setup = told("");
    let plain = setup.config.lock().unwrap().clone();
    setup.served.lock().unwrap().clear();
    setup.restart();
    tell(&setup, "config");
    confirm(&setup);
    for who in LATE {
        tell(&setup, who);
        setup.secrets.check_pending();
        assert!(cards(&setup).is_empty(), "{who}");
    }
    let with = std::mem::replace(&mut *setup.config.lock().unwrap(), plain.clone());
    *setup.config.lock().unwrap() +=
        "[plugins.other]\ntoken = { secret = \"pass://Builds/own\" }\n";
    confirm(&setup);
    *setup.config.lock().unwrap() = with;
    setup.secrets.check_pending();
    assert_eq!(titles(&setup), ["ntfy · token"]);
}

/// What nobody tells again in time asks no longer; the coordinator's stands
/// while it is only away, and holds nothing else back.
#[test]
fn a_question_ends_once_what_asked_it_is_gone() {
    for open in LATE {
        let mut setup = told(open);
        setup.served.lock().unwrap().clear();
        setup.restart();
        let owner = Arc::new(FakeOwnerAgents::default());
        setup.secrets.install_owner_agents(owner.clone());
        setup.secrets.check_pending();
        assert_eq!(cards(&setup).len(), 1, "{open}");

        setup.secrets.late = Duration::ZERO;
        setup.secrets.check_pending();
        assert_eq!(cards(&setup).len(), usize::from(open == "coordinator"));
        tell(&setup, "config");
        setup.secrets.check_pending();
        assert!(titles(&setup).contains(&"ntfy · token".into()), "{open}");
        assert_eq!(alerts(&setup), 2, "{open}");

        owner.coordinator_told.store(true, Ordering::Relaxed);
        setup.secrets.check_pending();
        assert_eq!(titles(&setup), ["ntfy · token"], "{open}");
        // Gone from the disk too.
        setup.restart();
        setup.secrets.check_pending();
        assert_eq!(titles(&setup), ["ntfy · token"], "{open}");
    }
}

/// A plugin taken out of the config or run by another command: what it told
/// before asks nothing by itself.
#[test]
fn a_plugin_that_changed_while_away_asks_only_once_it_tells() {
    let mut setup = told("");
    *setup.config.lock().unwrap() += "[plugins.notes]\ncommand = [\"notes\"]\n";
    confirm(&setup);
    setup.secrets.check_pending();
    let text = (setup.config.lock().unwrap()).replace("[\"notes\"]", "[\"other\"]");
    *setup.config.lock().unwrap() = text;
    setup.served.lock().unwrap().clear();
    setup.restart();
    setup.secrets.check_pending();
    assert!(cards(&setup).is_empty());
    tell(&setup, "plugin");
    setup.secrets.check_pending();
    assert_eq!(titles(&setup), ["notes · references.hook"]);
}

/// A question an app showed is not told again where none does after a restart.
#[test]
fn a_question_an_app_showed_is_not_told_after_a_restart() {
    let mut setup = told("");
    let owner = Arc::new(FakeOwnerAgents::default());
    owner.in_an_app.store(true, Ordering::Relaxed);
    setup.secrets.install_owner_agents(owner);
    tell(&setup, "config");
    setup.secrets.check_pending();
    assert_eq!((cards(&setup).len(), alerts(&setup)), (1, 0));
    update(&mut setup, |setup, when| {
        assert_eq!((cards(setup).len(), alerts(setup)), (1, 0), "{when}");
    });
}

/// A provider that starts again beside a worker that runs on.
#[test]
fn a_provider_starting_again_leaves_its_question() {
    let mut setup = told("provider");
    let id = cards(&setup).remove(0).id;
    setup.served.lock().unwrap().clear();
    setup.secrets.check_pending();
    assert_eq!(cards(&setup).remove(0).id, id);
    tell(&setup, "provider");
    setup.secrets.check_pending();
    assert_eq!((cards(&setup).remove(0).id, alerts(&setup)), (id, 1));
    setup.served.lock().unwrap().clear();
    setup.secrets.late = Duration::ZERO;
    setup.secrets.check_pending();
    assert!(cards(&setup).is_empty());
}

/// Asked by who then stays silent past the time to tell, as the coordinator to
/// a worker that stood in for another: told again, it is the same question.
#[test]
fn a_question_nobody_told_for_a_while_comes_back_as_it_was() {
    for (open, no) in LATE.into_iter().flat_map(|o| [(o, false), (o, true)]) {
        let mut setup = told(open);
        let id = cards(&setup).remove(0).id;
        if no {
            let args = serde_json::json!({"request": id, "allow": false});
            let args = serde_json::from_value(args).unwrap();
            setup.secrets.decide(&APP(), &args).unwrap();
        }
        setup.served.lock().unwrap().clear();
        setup.restart();
        let owner = Arc::new(FakeOwnerAgents::default());
        owner.coordinator_told.store(true, Ordering::Relaxed);
        setup.secrets.install_owner_agents(owner);
        setup.secrets.late = Duration::ZERO;
        for _ in 0..2 {
            setup.secrets.check_pending();
            assert!(cards(&setup).is_empty(), "{open}");
        }
        update(&mut setup, |_, _| {});
        let ids: Vec<_> = cards(&setup).into_iter().map(|card| card.id).collect();
        assert_eq!(ids, if no { vec![] } else { vec![id] }, "{open}");
        assert_eq!(alerts(&setup), 1, "{open}, {no}");

        // Taken away by who asked it, and asked again: a new question.
        if open == "coordinator" {
            setup.secrets.set_coordinator_references(Vec::new());
            setup.secrets.check_pending();
            tell(&setup, open);
            setup.secrets.check_pending();
            assert_eq!((cards(&setup).len(), alerts(&setup)), (1, 2));
        }
    }
}

/// Taken back by who asked it, or out of the config, it is a new question when
/// it is asked again, also after a silence and a no.
#[test]
fn a_question_taken_back_and_asked_again_is_new() {
    for (open, silent) in LATE.into_iter().flat_map(|o| [(o, false), (o, true)]) {
        let mut setup = told(open);
        let args = serde_json::json!({"request": cards(&setup)[0].id, "allow": false});
        let args = serde_json::from_value(args).unwrap();
        setup.secrets.decide(&APP(), &args).unwrap();
        let config = setup.config.lock().unwrap().clone();
        if silent {
            setup.served.lock().unwrap().clear();
            setup.restart();
            let owner = Arc::new(FakeOwnerAgents::default());
            owner.coordinator_told.store(true, Ordering::Relaxed);
            setup.secrets.install_owner_agents(owner);
            setup.secrets.late = Duration::ZERO;
            setup.secrets.check_pending();
        }
        match open {
            "provider" => {
                setup.served.lock().unwrap().clear();
                *setup.config.lock().unwrap() = CONFIG.to_owned();
            }
            "plugin" => setup.secrets.declare_plugin_references("notes", Vec::new()),
            _ => setup.secrets.set_coordinator_references(Vec::new()),
        }
        setup.secrets.check_pending();
        assert!(cards(&setup).is_empty(), "{open}, {silent}");
        *setup.config.lock().unwrap() = config;
        tell(&setup, open);
        setup.secrets.check_pending();
        let found = (cards(&setup).len(), alerts(&setup));
        assert_eq!(found, (1, 2), "{open}, {silent}");
    }
}

/// Vendetta's own plugin running another program, which nobody confirmed.
const OTHER: &str = "[plugins.proton-pass]\npass_cli = \"/opt/other\"\n";
const BROKEN: &str = "[plugins.builds\n";

fn trusted(setup: &Setup) -> Vec<String> {
    let trusted = setup.secrets.trusted_providers().into_iter();
    trusted.map(|(_, plugin)| plugin).collect()
}

fn write(setup: &Setup, text: &str) {
    *setup.config.lock().unwrap() = text.to_owned();
}

/// Vendetta's own two and `builds`, whose command is confirmed.
fn managers() -> Setup {
    let setup = told("");
    *setup.served.lock().unwrap() = [
        ("build", "builds"),
        ("local", "local-secrets"),
        ("pass", "proton-pass"),
    ]
    .map(|(scheme, plugin)| (scheme.to_owned(), plugin.to_owned()))
    .to_vec();
    confirm(&setup);
    assert_eq!(trusted(&setup), ["builds", "local-secrets", "proton-pass"]);
    setup
}

#[test]
fn while_the_config_cant_be_read_a_provider_counts_as_what_it_was_started_with() {
    let setup = managers();
    let before = setup.config.lock().unwrap().clone();
    let text = format!("{before}{OTHER}");
    // Those confirmed and those as shipped serve on, and nobody is asked.
    for broken in [BROKEN, "secrets = 1\n"] {
        write(&setup, &before);
        trusted(&setup);
        write(&setup, broken);
        assert_eq!(trusted(&setup), ["builds", "local-secrets", "proton-pass"]);
        setup.secrets.check_pending();
        assert!(cards(&setup).is_empty() && alerts(&setup) == 0);
        assert!(
            setup
                .secrets
                .policy_view()
                .unwrap()
                .config_pending
                .is_none()
        );
        write(&setup, &before);
        setup.secrets.check_pending();
        assert!(cards(&setup).is_empty() && alerts(&setup) == 0);

        // One started with a program nobody confirmed does not.
        write(&setup, &text);
        assert_eq!(trusted(&setup), ["builds", "local-secrets"]);
        write(&setup, broken);
        assert_eq!(trusted(&setup), ["builds", "local-secrets"]);
        let refused = setup.secrets.trusted("pass", &Asker::default());
        let refused = format!("{:#}", refused.unwrap_err());
        assert!(refused.contains("vendetta config check"), "{refused}");
    }
    // Read again, it waits as any other, once.
    write(&setup, &text);
    let refused = setup.secrets.trusted("pass", &Asker::default());
    assert!(format!("{:#}", refused.unwrap_err()).contains("secret confirm"));
    for _ in 0..2 {
        setup.secrets.check_pending();
        assert_eq!(cards(&setup).len(), 1);
        assert_eq!(alerts(&setup), 1);
    }
    confirm(&setup);
    write(&setup, BROKEN);
    assert_eq!(trusted(&setup), ["builds", "local-secrets", "proton-pass"]);
}

#[test]
fn a_provider_nobody_started_here_is_not_trusted() {
    let mut setup = managers();
    let before = setup.config.lock().unwrap().clone();
    write(&setup, BROKEN);
    setup.restart();
    setup.secrets.check_pending();
    assert!(trusted(&setup).is_empty());
    assert!(cards(&setup).is_empty() && alerts(&setup) == 0);
    write(&setup, &before);
    setup.secrets.check_pending();
    assert_eq!(trusted(&setup), ["builds", "local-secrets", "proton-pass"]);
    assert!(cards(&setup).is_empty() && alerts(&setup) == 0);
}

#[test]
fn a_provider_counts_as_its_old_command_until_that_ended() {
    let setup = managers();
    let other = vec!["pass_cli=/opt/other".to_owned()];
    (setup.started.lock().unwrap().old).insert("proton-pass".into(), other);
    assert_eq!(trusted(&setup), ["builds", "local-secrets"]);
    setup.started.lock().unwrap().old.clear();
    assert_eq!(trusted(&setup), ["builds", "local-secrets", "proton-pass"]);
}

/// `coordinator.toml` names the command, and its layer is left out.
#[test]
fn a_command_from_a_layer_left_out_counts_as_started() {
    let mut setup = managers();
    let all = setup.config.lock().unwrap().clone();
    let own = Arc::new(Mutex::new(all.replace(PROVIDER, "")));
    let text = own.clone();
    setup.secrets.config = Box::new(move || {
        let mut found = policy::parse_config(&text.lock().unwrap())?;
        found.problem = Some("coordinator.toml ignored".into());
        Ok(found)
    });
    assert_eq!(trusted(&setup), ["builds", "local-secrets", "proton-pass"]);
    // Started with one nobody confirmed.
    write(&setup, &format!("{all}{OTHER}"));
    assert_eq!(trusted(&setup), ["builds", "local-secrets"]);
    // Not started with it yet, but the file that reads names it.
    write(&setup, &all);
    own.lock().unwrap().push_str(OTHER);
    assert_eq!(trusted(&setup), ["builds", "local-secrets"]);
    setup.secrets.check_pending();
    assert!(cards(&setup).is_empty() && alerts(&setup) == 0);
}
