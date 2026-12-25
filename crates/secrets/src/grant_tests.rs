//! Reads that rely on several of the owner's approvals. Every value here is a fixture.
use super::*;
use crate::tests::{Setup, agent, code, decide, setup, stop};
use serde_json::{Value, json};

const PAT: &str = "test://Agents/GitHub PAT";
const KEY: &str = "test://Agents/Deploy key/private_key";
const PHRASE: &str = "test://Agents/Deploy key/passphrase";

fn read<'a>(setup: &'a Setup, references: &[&str]) -> Handing<'a> {
    let params = json!({"references": references, "wait_ms": 0});
    let me = Who::Agent(agent("c1"));
    methods::serve_handing(&setup.secrets, "secret_reveal", params, &me, &stop())
}

/// The owner's approval of one read of `references`, with `scope`: its grant.
fn approve(setup: &Setup, references: &[&str], scope: Scope) -> String {
    let said = read(setup, references)
        .answer(&stop())
        .unwrap_err()
        .to_string();
    assert!(said.starts_with("secrets_pending"), "{said}");
    decide(setup, said.rsplit(' ').next().unwrap(), true, Some(scope)).unwrap()
}

fn policy(setup: &Setup, text: &str) {
    let policy = toml::from_str(text).unwrap();
    setup.secrets.set_app_policy(&Who::Owner, policy).unwrap();
}

/// The grants left, sorted.
fn left(setup: &Setup) -> Vec<String> {
    let grants = setup.secrets.grants(&Who::Owner).unwrap();
    sorted(grants.into_iter().map(|grant| grant.id))
}

/// The grants a read started now could use, as a worker started now would have them.
fn kept(setup: &Setup) -> Vec<String> {
    let text = std::fs::read(setup.dir.path().join("secrets/grants.json")).unwrap();
    let file: Value = serde_json::from_slice(&text).unwrap();
    let grants = file["grants"].as_array().unwrap();
    sorted(
        grants
            .iter()
            .map(|grant| grant["id"].as_str().unwrap().to_owned()),
    )
}

fn sorted(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut ids: Vec<_> = ids.into_iter().collect();
    ids.sort();
    ids
}

fn reveals(setup: &Setup) -> usize {
    setup.calls.lock().unwrap().reveal
}

#[test]
fn a_read_uses_up_every_one_time_approval_it_relies_on() {
    for references in [&[PAT, KEY][..], &[PAT, KEY, PHRASE]] {
        let setup = setup();
        for reference in references {
            approve(&setup, &[reference], Scope::Once);
        }
        let mut handing = read(&setup, references);
        handing.answer(&stop()).unwrap();
        handing.taken();
        assert_eq!(left(&setup), [""; 0]);
        for reference in references {
            let again = read(&setup, &[reference]).answer(&stop());
            assert_eq!(code(again), Some(ErrorCode::Pending), "{reference}");
        }
        assert_eq!(reveals(&setup), references.len());
    }
}

#[test]
fn the_audit_names_every_grant_a_read_relied_on() {
    let setup = setup();
    let pat = approve(&setup, &[PAT], Scope::Session);
    let key = approve(&setup, &[KEY], Scope::Once);
    let phrase = approve(&setup, &[PHRASE], Scope::Once);
    let mut handing = read(&setup, &[PAT, KEY, PHRASE]);
    let answer = handing.answer(&stop()).unwrap();
    assert_eq!(answer["granted"], json!({"by": "grant", "grant": pat}));
    // Read again for the same call, they are all named still.
    handing.answer(&stop()).unwrap();
    handing.taken();
    let all = sorted([pat.clone(), key, phrase]);
    let (entries, _) = setup.secrets.audit_page(None, Some(2)).unwrap();
    for (entry, outcome) in entries.into_iter().zip(["ok", "sent"]) {
        assert_eq!(entry.outcome, outcome);
        let Some(GrantedBy::Grant { grant }) = entry.granted else {
            panic!("{:?}", entry.granted)
        };
        let named = sorted(entry.also.into_iter().chain([grant]));
        assert_eq!(named, all, "{outcome}");
    }
    assert_eq!(left(&setup), [pat], "the lasting one alone");
}

#[test]
fn a_one_time_approval_is_not_used_where_something_lasting_covers_the_item() {
    // Two agents of the project: one approval for all of it, after one for this agent.
    let setup = setup();
    let once = approve(&setup, &[PAT], Scope::Once);
    let phrase = approve(&setup, &[PHRASE], Scope::Once);
    let params = json!({"references": [PAT], "wait_ms": 0});
    let other = Who::Agent(agent("c2"));
    let mut asks = methods::serve_handing(&setup.secrets, "secret_reveal", params, &other, &stop());
    let said = asks.answer(&stop()).unwrap_err().to_string();
    let card = said.rsplit(' ').next().unwrap();
    let project = decide(&setup, card, true, Some(Scope::Project)).unwrap();
    let mut handing = read(&setup, &[PAT, PHRASE]);
    let granted = handing.answer(&stop()).unwrap()["granted"].clone();
    assert_eq!(granted, json!({"by": "grant", "grant": project}));
    handing.taken();
    let (entries, _) = setup.secrets.audit_page(None, Some(1)).unwrap();
    assert_eq!(entries[0].also, [phrase]);
    assert_eq!(left(&setup), sorted([once.clone(), project.clone()]));
    // An allow entry.
    setup.secrets.revoke(&Who::Owner, &project).unwrap();
    let key = approve(&setup, &[KEY], Scope::Once);
    policy(&setup, &format!("[[allow]]\nitem = \"{PAT}\""));
    let mut handing = read(&setup, &[PAT, KEY]);
    let granted = handing.answer(&stop()).unwrap()["granted"].clone();
    assert_eq!(granted, json!({"by": "grant", "grant": key}));
    handing.taken();
    assert_eq!(left(&setup), [once.as_str()]);
    // YOLO.
    policy(&setup, "yolo = true");
    let mut handing = read(&setup, &[PAT, KEY]);
    let granted = handing.answer(&stop()).unwrap()["granted"].clone();
    assert_eq!(granted, json!({"by": "yolo"}));
    handing.taken();
    assert_eq!(left(&setup), [once]);
}

#[test]
fn a_card_for_several_items_is_used_up_alone() {
    let setup = setup();
    let pat = approve(&setup, &[PAT], Scope::Once);
    let both = approve(&setup, &[PAT, KEY], Scope::Once);
    let mut handing = read(&setup, &[PAT, KEY]);
    let granted = handing.answer(&stop()).unwrap()["granted"].clone();
    assert_eq!(granted, json!({"by": "grant", "grant": both}));
    handing.taken();
    assert_eq!(left(&setup), [pat]);
}

#[test]
fn reads_at_the_same_time_never_share_a_one_time_approval() {
    let setup = setup();
    approve(&setup, &[PAT], Scope::Once);
    approve(&setup, &[KEY], Scope::Once);
    let phrase = approve(&setup, &[PHRASE], Scope::Once);
    let mut two = [read(&setup, &[PAT, KEY]), read(&setup, &[KEY, PHRASE])];
    // Both were granted; whichever reads first has KEY's.
    two[0].answer(&stop()).unwrap();
    assert_eq!(code(two[1].answer(&stop())), Some(ErrorCode::Expired));
    assert_eq!(kept(&setup), [phrase.as_str()], "the refused one took none");
    assert_eq!(reveals(&setup), 2);
    let [first, second] = two;
    first.taken();
    drop(second);
    assert_eq!(left(&setup), [phrase]);
    // In threads.
    for reference in [PAT, KEY] {
        approve(&setup, &[reference], Scope::Once);
    }
    let handings: Vec<_> = (0..4).map(|_| read(&setup, &[PAT, KEY])).collect();
    let start = std::sync::Barrier::new(handings.len());
    let had = std::thread::scope(|scope| {
        let reads: Vec<_> = handings
            .into_iter()
            .map(|mut handing| {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    let had = handing.answer(&stop()).is_ok();
                    handing.taken();
                    had
                })
            })
            .collect();
        reads
            .into_iter()
            .map(|read| read.join().unwrap())
            .filter(|had| *had)
            .count()
    });
    assert_eq!(had, 1);
}

fn end(setup: &Setup, grant: &str) {
    let ended = setup.secrets.with_store(|store| {
        let found = store.grants.iter_mut().find(|found| found.id == grant);
        found.unwrap().expires_ms = Some(1);
        Ok(())
    });
    ended.unwrap();
}

#[test]
fn a_read_with_an_approval_that_ended_meanwhile_uses_none() {
    let setup = setup();
    let pat = approve(&setup, &[PAT], Scope::Once);
    let key = approve(&setup, &[KEY], Scope::Once);
    let mut handing = read(&setup, &[PAT, KEY]);
    end(&setup, &key);
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Expired));
    drop(handing);
    assert_eq!((left(&setup), reveals(&setup)), (vec![pat], 0));
}

#[test]
fn an_approval_that_ends_before_an_unsure_retry_ends_the_whole_read() {
    let setup = setup();
    approve(&setup, &[PAT], Scope::Once);
    let key = approve(&setup, &[KEY], Scope::Once);
    let mut handing = read(&setup, &[PAT, KEY]);
    handing.answer(&stop()).unwrap();
    end(&setup, &key);
    // A new approval of the item is another read's.
    let new = {
        let grant = setup.secrets.with_store(|store| {
            let mut grant = store.grants.iter().find(|g| g.id == key).unwrap().clone();
            (grant.id, grant.expires_ms) = ("g-new".into(), Some(now_ms() + 60_000));
            store.grants.push(grant.clone());
            Ok(grant)
        });
        grant.unwrap().id
    };
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Expired));
    drop(handing);
    // The first try may have arrived: both are used.
    assert_eq!((left(&setup), reveals(&setup)), (vec![new], 2));
}

#[test]
fn a_lost_answer_gives_back_every_approval_and_its_call_reads_again() {
    let setup = setup();
    let both = sorted([
        approve(&setup, &[PAT], Scope::Once),
        approve(&setup, &[KEY], Scope::Once),
    ]);
    let mut handing = read(&setup, &[PAT, KEY]);
    handing.answer(&stop()).unwrap();
    assert_eq!(kept(&setup), [""; 0], "a worker started now has neither");
    // Unsure whether it arrived: the same call reads again, no other call does.
    handing.answer(&stop()).unwrap();
    for reference in [PAT, KEY] {
        let other = read(&setup, &[reference]).answer(&stop());
        assert_eq!(code(other), Some(ErrorCode::Pending), "{reference}");
    }
    // It did not arrive.
    handing.back();
    assert_eq!(kept(&setup), both);
    handing.answer(&stop()).unwrap();
    assert_eq!(kept(&setup), [""; 0]);
    handing.taken();
    assert_eq!((left(&setup), reveals(&setup)), (vec![], 6));
}

#[test]
fn approvals_that_cannot_be_recorded_as_used_stay_and_nothing_is_read() {
    let setup = setup();
    let both = sorted([
        approve(&setup, &[PAT], Scope::Once),
        approve(&setup, &[KEY], Scope::Once),
    ]);
    let mut handing = read(&setup, &[PAT, KEY]);
    let dir = setup.dir.path().join("secrets");
    let away = setup.dir.path().join("away");
    std::fs::rename(&dir, &away).unwrap();
    handing.answer(&stop()).unwrap_err();
    std::fs::rename(&away, &dir).unwrap();
    assert_eq!((kept(&setup), reveals(&setup)), (both, 0));
    let mut again = read(&setup, &[PAT, KEY]);
    again.answer(&stop()).unwrap();
    again.taken();
    assert_eq!(left(&setup), [""; 0]);
}

#[test]
fn no_approval_is_used_whose_items_the_others_give() {
    let setup = setup();
    let fields: Vec<String> = (1..=6)
        .map(|n| format!("test://Agents/Deploy key/part{n}"))
        .collect();
    let parts: Vec<&str> = fields.iter().map(String::as_str).collect();
    let middle = approve(&setup, &parts[1..5], Scope::Once);
    approve(&setup, &parts[..3], Scope::Once);
    approve(&setup, &parts[3..], Scope::Once);
    let mut handing = read(&setup, &parts);
    handing.answer(&stop()).unwrap();
    handing.taken();
    assert_eq!(left(&setup), [middle]);
}

/// Another side may run another version: it is told of one grant, as each knows it.
#[test]
fn nothing_sent_to_another_side_names_several_grants() {
    let setup = setup();
    let pat = approve(&setup, &[PAT], Scope::Session);
    let key = approve(&setup, &[KEY], Scope::Once);
    policy(&setup, &format!("[[allow]]\nitem = \"{PHRASE}\""));
    let one = |id: &str| json!({"by": "grant", "grant": id});
    let params = json!({"references": [PAT, KEY, PHRASE], "wait_ms": 0});
    let me = Who::Agent(agent("c1"));
    let mut asked = methods::serve_handing(&setup.secrets, "secret_request", params, &me, &stop());
    let asked = asked.answer(&stop()).unwrap();
    assert_eq!(asked, json!({"state": "granted", "granted": one(&pat)}));
    let mut handing = read(&setup, &[PAT, KEY, PHRASE]);
    // The second answer is a retry's.
    for _ in 0..2 {
        let answer = handing.answer(&stop()).unwrap();
        assert_eq!(answer["granted"], one(&pat));
        assert!(!answer.to_string().contains("also"));
        let told = std::mem::take(&mut setup.calls.lock().unwrap().told);
        let told = serde_json::to_value(told).unwrap();
        assert!(!told.to_string().contains("also"));
        let by: Vec<_> = told
            .as_array()
            .unwrap()
            .iter()
            .map(|c| &c["granted"])
            .collect();
        // Each item's own.
        assert_eq!(by, [&one(&pat), &one(&key), &json!({"by": "allow"})]);
    }
}

#[test]
fn a_read_its_provider_refuses_uses_no_approval() {
    let setup = setup();
    let both = sorted([
        approve(&setup, &[PAT], Scope::Once),
        approve(&setup, &[KEY], Scope::Once),
    ]);
    let mut handing = read(&setup, &[PAT, KEY]);
    // It locks once the read is granted.
    *setup.state.lock().unwrap() = ProviderState::Locked;
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Locked));
    handing.taken();
    assert_eq!((left(&setup), kept(&setup)), (both.clone(), both));
    let (entries, _) = setup.secrets.audit_page(None, Some(1)).unwrap();
    assert_eq!(entries[0].outcome, ErrorCode::Locked.as_str());
    // Unlocked, they serve one read; a retry of it refused after a try that may have
    // arrived uses them all.
    *setup.state.lock().unwrap() = ProviderState::Ready;
    let mut handing = read(&setup, &[PAT, KEY]);
    handing.answer(&stop()).unwrap();
    *setup.state.lock().unwrap() = ProviderState::Locked;
    assert_eq!(code(handing.answer(&stop())), Some(ErrorCode::Locked));
    drop(handing);
    assert_eq!(left(&setup), [""; 0]);
}
