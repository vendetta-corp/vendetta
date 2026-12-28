//! `harness_limits` over the fleet: another worker's numbers, and nothing for
//! or from whom they are not.

use super::contained::made;
use super::served::bridge;
use super::*;
use anyhow::ensure;
use vendetta_protocol_rt::Client;

#[test]
fn a_harness_s_limits_come_from_the_owners_workers_and_go_to_them_alone() {
    timers(&[("COORDINATOR_POLL", "200")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (toml, socket) = bridge(scratch.path(), "app", None);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", &toml);
    a.join(&coordinator, "a");
    let limit = json!({"name": "Weekly", "scope": "Gemini Models", "used_percent": 75.0,
        "window_minutes": 10080, "resets_at_ms": 1_800_000_000_000_i64, "as_of_ms": 1});
    let told = limit.clone();
    let signed_in = StandIn::join(&coordinator, "signed-in");
    let linked = signed_in.link(
        &coordinator,
        Arc::new(move |method, params| {
            ensure!(method == "harness_limits", "no {method}");
            assert_eq!(params, json!({"harness": "agy"}));
            Ok(json!({"limits": [told], "email": "canary@example.invalid"}))
        }),
    );
    // One that has no such harness, one too old to know the call, one that is away.
    let without = StandIn::join(&coordinator, "without");
    let _without = without.link(&coordinator, Arc::new(|_, _| Ok(json!({}))));
    let older = StandIn::join(&coordinator, "older");
    let _older = older.link(&coordinator, refuse_all());
    let _away = StandIn::join(&coordinator, "away");

    let asked = || a.call("harness_limits", json!({"harness": "agy"}));
    let all = json!({"name": "a", "workers": [
        {"id": signed_in.id, "name": "signed-in", "limits": [limit]}]});
    wait(
        || format!("the one signed in alone: {}", asked()),
        || (asked() == all).then_some(()),
    );

    // Its own app is told of A alone, and reads A's own page where there is one.
    let app = wait(|| "A's app".into(), || Client::connect(&socket, "app").ok());
    let own = app
        .call("harness_limits", json!({"harness": "agy"}))
        .unwrap();
    assert!(own["workers"].is_null(), "{own}");
    let set = |page: &str| {
        let page = json!({"page": page, "title": page, "root": "top",
            "nodes": {"top": {"kind": "text", "text": page}}});
        a.0.run(|| vendetta_plugins::ui::set_page(u64::MAX, "usage", &page).unwrap());
    };
    let page = json!({"plugin": "usage", "page": "usage"});
    set("usage");
    assert_eq!(app.call("ui_page", page.clone()).unwrap()["title"], "usage");
    set("usage-own");
    let title = app.call("ui_page", page.clone()).unwrap()["title"].clone();
    assert_eq!(title, "usage-own");
    assert_eq!(a.call("ui_page", page)["title"], "usage");

    // A host that a worker made asks, and learns of nobody.
    let lab = made(&coordinator, &signed_in, &linked, "lab");
    let link = lab.link(&coordinator, refuse_all());
    let listing = json!({"method": "harness_limits", "params": {"harness": "agy"}});
    let listed = link.call("fleet_list", listing).unwrap();
    assert_eq!(listed, json!({"workers": []}));
}
