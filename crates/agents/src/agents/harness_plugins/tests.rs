//! Tests for harness plugin declarations, matching, and registration.

use super::*;

fn declaration(id: &str, names: &[&str]) -> Declaration {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": "Echo",
        "icon": {"glyph": "E", "fallback": "Echo", "color": "#123456"},
        "capabilities": [],
        "detect": {"names": names},
    }))
    .unwrap()
}

fn kept(plugin: &str, declaration: Declaration) -> Kept {
    Kept {
        v: FILE_VERSION,
        plugin: plugin.into(),
        declaration,
    }
}

fn registry(entries: Vec<(&str, Declaration, State)>) -> Registry {
    Registry {
        plugins: entries
            .iter()
            .map(|(plugin, ..)| (*plugin).to_owned())
            .collect(),
        entries: entries
            .into_iter()
            .map(|(plugin, declaration, state)| {
                (
                    declaration.id.clone(),
                    Entry {
                        plugin: plugin.into(),
                        logo: None,
                        declaration,
                        state,
                        remote: None,
                    },
                )
            })
            .collect(),
        directory: None,
        ..Registry::default()
    }
}

fn refusal(registry: &Registry, plugin: &str, declaration: &Declaration) -> String {
    format!("{:#}", check(registry, plugin, declaration).unwrap_err())
}

#[test]
fn detection_another_harness_claims_is_named() {
    let detect = |value: serde_json::Value| -> Detect { serde_json::from_value(value).unwrap() };
    let ours = detect(serde_json::json!({
        "names": ["echo"],
        "scripts": [{"runtime": "node", "basename": "cli.js", "suffix": "/echo/cli.js"}],
        "python_modules": ["echo"],
    }));
    assert_eq!(
        claims(&ours, &detect(serde_json::json!({"names": ["echo"]}))).as_deref(),
        Some("the executable name echo is claimed")
    );
    assert_eq!(
        claims(
            &ours,
            &detect(serde_json::json!({"python_modules": ["echo"]}))
        )
        .as_deref(),
        Some("the Python module echo is claimed")
    );
    // A script with no suffix claims every path of its name; a longer
    // suffix of the same path claims it too.
    for theirs in [
        serde_json::json!({"scripts": [{"runtime": "node", "basename": "cli.js"}]}),
        serde_json::json!({"scripts": [{"runtime": "node", "basename": "cli.js", "suffix": "/lib/echo/cli.js"}]}),
    ] {
        assert_eq!(
            claims(&ours, &detect(theirs)).as_deref(),
            Some("the script cli.js is claimed")
        );
    }
    for theirs in [
        serde_json::json!({"names": ["other"], "python_modules": ["other"]}),
        serde_json::json!({"scripts": [{"runtime": "node", "basename": "cli.js", "suffix": "/other/cli.js"}]}),
        serde_json::json!({"scripts": [{"runtime": "node", "basename": "main.js"}]}),
        serde_json::json!({"scripts": [{"runtime": "python", "basename": "cli.js"}]}),
    ] {
        assert_eq!(claims(&ours, &detect(theirs)), None);
    }
}

#[test]
fn set_harness_refuses_what_another_harness_holds() {
    vendetta_layers_testing::serve();
    let built_in = &vendetta_base::harnesses::all()[0].declaration;
    let empty = registry(Vec::new());
    assert_eq!(
        refusal(
            &empty,
            "harness-x",
            &declaration(built_in.id.as_str(), &["x"])
        ),
        format!("{} is built in", built_in.id)
    );
    let name = built_in.detect.names[0].as_str();
    assert_eq!(
        refusal(&empty, "harness-x", &declaration("echo", &[name])),
        format!(
            "echo: the executable name {name} is claimed by {}",
            built_in.id
        )
    );

    let held = registry(vec![(
        "harness-echo",
        declaration("echo", &["echo"]),
        State::Down,
    )]);
    assert_eq!(
        refusal(&held, "harness-other", &declaration("echo", &["other"])),
        "echo is declared by the plugin harness-echo"
    );
    assert_eq!(
        refusal(&held, "harness-other", &declaration("other", &["echo"])),
        "other: the executable name echo is claimed by echo"
    );
    // Its own plugin may declare it again, changed.
    check(
        &held,
        "harness-echo",
        &declaration("echo", &["echo", "echo2"]),
    )
    .unwrap();
    // A plugin whose other id is kept but not running may move to a new one.
    check(&held, "harness-echo", &declaration("echo-two", &["echo"])).unwrap();

    let running = registry(vec![(
        "harness-echo",
        declaration("echo", &["echo"]),
        State::Running { connection: 1 },
    )]);
    assert_eq!(
        refusal(&running, "harness-echo", &declaration("echo-two", &["two"])),
        "The plugin harness-echo already declares echo"
    );
    let mut bad = declaration("bad", &["bad"]);
    bad.icon.color = "red".into();
    assert_eq!(
        refusal(&empty, "harness-bad", &bad),
        "its color is not #rrggbb"
    );
}

#[test]
fn kept_declarations_load_for_enabled_plugins_first_listed_winning() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("harnesses");
    keep(path, &kept("harness-echo", declaration("echo", &["echo"]))).unwrap();
    keep(path, &kept("harness-gone", declaration("gone", &["gone"]))).unwrap();
    // Claims echo's name: the plugin listed later loses it.
    keep(path, &kept("harness-late", declaration("late", &["echo"]))).unwrap();
    std::fs::write(path.join("broken.json"), b"{").unwrap();
    std::fs::write(
        path.join("misnamed.json"),
        serde_json::to_vec(&kept("harness-echo", declaration("echo", &["x"]))).unwrap(),
    )
    .unwrap();
    let mode = std::fs::metadata(path.join("echo.json"))
        .unwrap()
        .permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
        0o600
    );

    let plugins = ["harness-echo".to_owned(), "harness-late".to_owned()];
    let count = || std::fs::read_dir(path).unwrap().count();
    let before = count();
    let (loaded, dropped) = load(path, &plugins);
    assert_eq!(
        loaded.keys().map(ProviderId::as_str).collect::<Vec<_>>(),
        ["echo"]
    );
    assert!(matches!(loaded["echo"].state, State::Down));
    // Loading changes nothing: the worker forgets what was dropped.
    assert_eq!(count(), before);
    for id in dropped {
        forget_file(path, &id);
    }
    let mut left: Vec<String> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["echo.json"]);
}

#[test]
fn a_harness_is_down_once_its_connection_or_plugin_ends() {
    let mut held = registry(vec![
        ("harness-echo", declaration("echo", &["echo"]), State::Down),
        (
            "harness-two",
            declaration("two", &["two"]),
            State::Running { connection: 7 },
        ),
    ]);
    let running = |registry: &Registry| -> Vec<bool> {
        registry.entries.values().map(Entry::running).collect()
    };
    let connection = |held: u64| move |entry: &Entry| matches!(entry.state, State::Running { connection } if connection == held);
    assert!(!move_to(&mut held, connection(8), || State::Down));
    assert_eq!(running(&held), [false, true]);
    assert!(move_to(&mut held, connection(7), || State::Down));
    assert_eq!(running(&held), [false, false]);
    // A spawned plugin's kept harness is starting; it changes no listing.
    assert!(!move_to(
        &mut held,
        |entry| entry.plugin == "harness-echo",
        || State::Starting
    ));
    assert!(matches!(held.entries["echo"].state, State::Starting));
}

#[test]
fn harnesses_list_in_their_plugins_order() {
    let mut registry = registry(vec![
        ("harness-zed", declaration("zed", &["zed"]), State::Down),
        ("harness-abc", declaration("abc", &["abc"]), State::Down),
    ]);
    let ids = |registry: &Registry| -> Vec<String> {
        registry
            .ordered()
            .iter()
            .map(|entry| entry.declaration.id.to_string())
            .collect()
    };
    assert_eq!(ids(&registry), ["zed", "abc"]);
    registry.plugins.reverse();
    assert_eq!(ids(&registry), ["abc", "zed"]);
}

/// tests/harness_down.py's middle step: while its plugin is down or
/// restarting, discovery still identifies its harness's agents, so they stay
/// listed and their status records keep updating them.
#[test]
fn a_down_or_starting_plugins_harness_still_identifies_its_agents() {
    let mut held = registry(vec![(
        "harness-echo",
        declaration("echo", &["echo"]),
        State::Running { connection: 7 },
    )]);
    for starting in [false, true] {
        let state = || {
            if starting {
                State::Starting
            } else {
                State::Down
            }
        };
        move_to(&mut held, |_| true, state);
        let identified: Vec<String> = held
            .ordered()
            .iter()
            .map(|entry| entry.declaration.id.to_string())
            .collect();
        assert_eq!(identified, ["echo"]);
        assert!(!held.entries["echo"].running());
    }
}

#[test]
fn a_never_declared_harness_is_starting_only_while_its_on_demand_plugin_runs() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.harness-agy]\n[plugins.harness-claude]\n",
            directory.path().join("tmux.sock").display()
        ),
    )
    .unwrap();
    vendetta_base::config::set_running(Some(config));
    let plugins = ["harness-claude".to_owned(), "harness-agy".to_owned()];
    configure(
        &directory.path().join("harnesses"),
        &plugins,
        &["harness-agy".to_owned()],
    );
    // One that always runs is starting until it declares; one that runs
    // while asked for, only while it runs.
    assert!(starting("claude"));
    assert!(!starting("agy"));
    spawned("harness-agy");
    assert!(starting("agy"));
    exited("harness-agy");
    assert!(!starting("agy"));
    // A call wakes only the one that runs while asked for.
    assert!(wake("agy"));
    assert!(!wake("claude"));
    assert_eq!(never_declared(), plugins);
    assert!(!running("agy"));
    // As the worker stops its plugins nothing is starting and no call wakes
    // one, so none waits; configuring them again, as a start does, undoes it.
    stopping();
    assert!(!starting("claude") && !starting("agy"));
    assert!(!wake("agy"));
    configure(
        &directory.path().join("harnesses"),
        &plugins,
        &["harness-agy".to_owned()],
    );
    assert!(starting("claude"));
}

#[test]
fn a_caller_is_placed_once_every_enabled_harness_is_declared_or_the_limit_passed() {
    use crate::agents::owner::{Gate, Refusal};
    let directory = tempfile::tempdir().unwrap();
    let gate = Gate::new(std::process::id());
    let starting = || {
        let refused = gate.not_agent() == Err(Refusal::Starting);
        assert_eq!(gate.take_starting(), refused);
        refused
    };
    let soon = || Instant::now() + std::time::Duration::from_secs(600);
    let plugins = |names: &[&str]| -> Vec<String> { names.iter().map(|&n| n.into()).collect() };
    // Nothing is read yet; then one harness is kept, and one is not.
    await_declared(soon());
    assert!(starting());
    let echo = kept("harness-echo", declaration("echo", &["echo"]));
    keep(directory.path(), &echo).unwrap();
    configure(
        directory.path(),
        &plugins(&["harness-echo", "harness-new"]),
        &[],
    );
    assert!(starting());
    // One that never declares holds nobody past the limit.
    await_declared(Instant::now());
    assert!(!starting());
    await_declared(soon());
    configure(directory.path(), &plugins(&["harness-echo"]), &[]);
    assert!(!starting());
    // Nor does a reload that turns no other on; one that does starts it again.
    await_declared(Instant::now());
    configure(directory.path(), &plugins(&["harness-echo"]), &[]);
    assert!(!starting());
    configure(
        directory.path(),
        &plugins(&["harness-echo", "harness-late"]),
        &[],
    );
    assert!(starting());
}
