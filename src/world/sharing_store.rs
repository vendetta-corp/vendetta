//! The sharing store and its resolver on one worker of the test's (once
//! `tests/sharing_store.py`): a scripted plugin that `proxies` reports a
//! Claude login and skills and servers as the Claude proxy does; ana is a
//! person in the registry only, whose link socket the test calls as her
//! worker would, asking for her sandbox `pinebox` before its container
//! exists (`proxy_target`).

use super::people_overview::admin;
use super::worker::Worker;
use super::*;
use std::os::unix::fs::PermissionsExt;

/// One caller on a link socket the worker serves a person on: hello as
/// `claim`, then plain frames.
struct Linked(std::io::BufReader<std::os::unix::net::UnixStream>, u64);

impl Linked {
    fn open(path: &Path, claim: &str) -> Self {
        let stream = std::os::unix::net::UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .unwrap();
        let mut linked = Self(std::io::BufReader::new(stream), 0);
        linked
            .call(
                "hello",
                json!({"plugin": format!("peer:{claim}"), "protocol": 1}),
            )
            .unwrap();
        linked
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        use std::io::{BufRead, Write};
        self.1 += 1;
        let request = json!({"type": "request", "id": self.1, "method": method, "params": params});
        self.0
            .get_mut()
            .write_all(format!("{request}\n").as_bytes())
            .unwrap();
        loop {
            let mut line = String::new();
            assert!(
                self.0.read_line(&mut line).unwrap() > 0,
                "the link ended during {method}"
            );
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["id"] == self.1 {
                return match frame["error"].as_str() {
                    Some(error) => Err(error.to_owned()),
                    None => Ok(frame["result"].clone()),
                };
            }
        }
    }
}

#[test]
fn the_sharing_store_takes_changes_and_the_resolver_gives_each_target_its_own() {
    // SAFETY: set before the worker starts any thread of this test process.
    unsafe {
        // How long a change waits for the store's lock: 3 s.
        std::env::set_var("VENDETTA_TEST_SHARING_LOCK_MS", "600");
        // How often the worker looks for a store written elsewhere: 2 s.
        std::env::set_var("VENDETTA_TEST_SHARING_WATCH_MS", "300");
    }
    let (dir, instance) = super::worker::folders("admin");
    let state = instance.run(vendetta_protocol::state_directory);
    private(&state);
    let store = state.join("sharing.json");
    std::fs::write(
        state.join("instances.json"),
        json!({"instances": [{"name": "ana", "port": 18744, "public_url": "wss://test.ts.net:18744/v1",
            "state": "ready", "created": "2026-11-22T00:00:00Z", "display_name": "Ana", "master": true}]})
        .to_string(),
    )
    .unwrap();
    let runtime = PathBuf::from(instance.var_os("XDG_RUNTIME_DIR").unwrap());
    let path = dir.path().to_path_buf();
    // The scripted plugin in its config from the start: it runs at once.
    let config = format!(
        "[people]\nmaster = false\n{}proxies = true\nshares_tools = true\n",
        super::worker_agents::scripted_plugin(&instance, &path)
    );
    let worker = Worker::start_in(instance, &path, Some(dir), &config, None).unwrap();
    let plugin = |method: &str, params: Value| worker.plugin_call(Some((method, params))).unwrap();
    plugin(
        "proxy_report",
        json!({"source": {"present": true}, "targets": []}),
    );
    plugin(
        "share_items_report",
        json!({
            "skills": [
                {"id": "notes", "name": "notes", "description": "Take notes well", "source": "skills",
                 "state": "ok", "reason": null},
                {"id": "plans", "name": "plans", "description": "Plans for multi-step work",
                 "source": "skills", "state": "ok", "reason": null},
                {"id": "leaky", "name": "leaky", "description": "", "source": "skills", "state": "refused",
                 "reason": "leaky/key.txt is named like a credential"},
            ],
            "mcp": [{"id": "gate", "name": "gate", "transport": "stdio", "source": "user", "state": "ok",
                     "reason": null}],
        }),
    );
    // Ana's sandbox asks for its targets, through her link, before its container exists.
    let link = runtime
        .join("vendetta/links")
        .join(admin())
        .join("ana.sock");
    wait("ana's link socket at the admin", || link.exists());
    let mut ana = Linked::open(&link, "ana");
    let asked = ana
        .call("proxy_target", json!({"sandbox": "pinebox"}))
        .unwrap();
    assert_eq!(asked["claude_login"], false, "{asked}");

    let owner = worker.owner();
    let set = |to: &str, what: &str, on: bool| {
        worker.as_agent(
            &owner,
            "sharing_set",
            json!({"to": to, "what": what, "on": on}),
        )
    };
    let entries = || -> Value {
        std::fs::read(&store).map_or(json!([]), |raw| {
            serde_json::from_slice::<Value>(&raw).unwrap()["entries"].clone()
        })
    };

    // sharing_set writes sharing.json at once, private, a duplicate once.
    assert_eq!(
        set("person:ana", "claude", true).unwrap(),
        json!({"entry": {"to": "person:ana", "what": "claude"}, "on": true})
    );
    for (to, what) in [
        ("person:ana", "claude"),
        ("everyone", "skill:plans"),
        ("person:ana", "skill:notes"),
        ("project:ana/pinebox", "mcp:gate"),
        ("project:ana/pinebox", "skill:notes"),
    ] {
        set(to, what, true).unwrap();
    }
    assert_eq!(
        entries(),
        json!([{"to": "person:ana", "what": "claude"}, {"to": "everyone", "what": "skill:plans"},
               {"to": "person:ana", "what": "skill:notes"},
               {"to": "project:ana/pinebox", "what": "mcp:gate"},
               {"to": "project:ana/pinebox", "what": "skill:notes"}])
    );
    let mode = std::fs::metadata(&store).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "{mode:o}");

    // What a target never takes, and what the admin has not got, are
    // refused by code; off always works.
    for (to, what, code) in [
        ("project:ana/pinebox", "voice", "sharing_not_here"),
        ("project:ana/chats", "skill:notes", "sharing_chats"),
        ("project:ana/elsewhere", "skill:notes", "sharing_unknown"),
        ("project:mine", "skill:notes", "not_sandbox"),
        ("person:bo", "skill:notes", "sharing_unknown"),
        ("person:ana", "skill:leaky", "sharing_unknown"),
        ("person:ana", "skill:nothing", "sharing_unknown"),
        ("person:ana", "git", "sharing_unknown"),
        ("person:ana", "voice", "sharing_unknown"),
        ("person:ana", "vault:pass://*", "sharing_unknown"),
        ("person:ana", "tool:x", "sharing_unknown"),
        ("people:ana", "claude", "sharing_unknown"),
    ] {
        let refused = format!("{:#}", set(to, what, true).unwrap_err());
        assert!(
            refused.starts_with(&format!("{code}: ")),
            "{to} {what}: {refused}"
        );
    }
    set("person:ana", "skill:nothing", false).unwrap();
    set("person:ana", "voice", false).unwrap();

    // An agent sets skills, never what acts with the owner's credentials.
    let agent = worker.start_agent(&path, "sharing-agent");
    let as_agent = |what: &str, on: bool| {
        worker.as_agent(
            &agent,
            "sharing_set",
            json!({"to": "person:ana", "what": what, "on": on}),
        )
    };
    as_agent("skill:plans", true).unwrap();
    as_agent("skill:plans", false).unwrap();
    for (what, on) in [
        ("claude", true),
        ("mcp:gate", true),
        ("vault:pass://Team", true),
        ("item:pass://Team/Key", true),
        ("voice", false),
    ] {
        let refused = format!("{:#}", as_agent(what, on).unwrap_err());
        assert!(refused.starts_with("owner_only: "), "{what}: {refused}");
    }

    // The resolver: a person gets Everyone's and theirs, their project its
    // own on top, each with its sources.
    let overview = || {
        worker
            .as_agent(&owner, "people_overview", json!({}))
            .unwrap()
    };
    let ana_of = |overview: &Value| {
        overview["people"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["name"] == "ana")
            .unwrap()
            .clone()
    };
    let listed = |items: &Value| -> Vec<Value> {
        items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| json!([item["what"], item["sources"], item["here"]]))
            .collect()
    };
    let now = overview();
    let person = ana_of(&now);
    assert_eq!(
        listed(&person["sharing"]),
        [
            json!(["claude", ["person"], true]),
            json!(["skill:notes", ["person"], true]),
            json!(["skill:plans", ["everyone"], false])
        ]
    );
    assert_eq!(
        listed(&person["project_sharing"]["pinebox"]),
        [
            json!(["claude", ["person"], false]),
            json!(["skill:notes", ["person", "project"], true]),
            json!(["skill:plans", ["everyone"], false]),
            json!(["mcp:gate", ["project"], true])
        ]
    );
    assert_eq!(person["line"], "Claude · notes · plans · 1 project");
    assert_eq!(now["everyone"]["line"], "plans");
    assert_eq!(person["status"], "offline", "{person}");
    assert_eq!(person["projects"][0]["name"], "pinebox", "{person}");
    let sources = worker
        .as_agent(
            &owner,
            "sharing_sources",
            json!({"kind": "skill", "to": "project:ana/pinebox"}),
        )
        .unwrap();
    let item = |title: &str| {
        sources["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["title"] == title)
            .unwrap()
            .clone()
    };
    assert_eq!(item("notes")["on"], true);
    assert_eq!(item("notes")["sources"], json!(["person", "project"]));
    assert_eq!(item("leaky")["state"], "refused");
    assert_eq!(item("leaky")["on"], false);

    // The Claude proxy's target carries what the resolver gives her sandbox,
    // and her sandbox is told it takes the admin's Claude.
    let pinebox = || {
        plugin("proxy_targets", json!({}))["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|target| target["id"] == "instance:ana/sandbox:pinebox")
            .cloned()
    };
    let mut target = None;
    wait("her sandbox's target", || {
        target = pinebox();
        target.is_some()
    });
    let target = target.unwrap();
    assert_eq!(target["claude"], true, "{target}");
    let mut skills: Vec<_> = target["shared"]["skills"].as_array().unwrap().clone();
    skills.sort_by_key(|skill| skill.to_string());
    assert_eq!(skills, [json!("notes"), json!("plans")], "{target}");
    assert_eq!(target["shared"]["mcp"], json!(["gate"]), "{target}");
    let asked = ana
        .call("proxy_target", json!({"sandbox": "pinebox"}))
        .unwrap();
    assert_eq!(asked["claude_login"], true, "{asked}");

    // Another writer holds the lock: busy, nothing changed.
    {
        let held = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(state.join("sharing.lock"))
            .unwrap();
        // SAFETY: a lock on a descriptor this block owns.
        assert_eq!(
            unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&held), libc::LOCK_EX) },
            0
        );
        let started = std::time::Instant::now();
        let refused = format!("{:#}", set("person:ana", "skill:plans", true).unwrap_err());
        assert!(refused.starts_with("sharing_busy: "), "{refused}");
        assert!(started.elapsed() >= std::time::Duration::from_millis(500));
    }
    assert!(
        !entries()
            .as_array()
            .unwrap()
            .contains(&json!({"to": "person:ana", "what": "skill:plans"}))
    );

    // Written elsewhere, as the carry-over writes it: read back, an entry
    // this build cannot read left out; with her Claude gone, her sandbox's
    // target has none.
    let carried = json!({"entries": [
        {"to": "person:ana", "what": "git"}, {"to": "person:ana", "what": "voice"},
        {"to": "person:ana", "what": "skill:notes"},
        {"to": "everyone", "what": "mcp:gate"},
        {"to": "person:ana", "what": "vault:pass://v-team"},
        {"to": "person:ana", "what": "item:pass://v-agents/i-ghpat"},
        {"to": "person:ana", "what": "a-kind-this-build-has-not:x"}]});
    let temporary = state.join(".sharing.json.test");
    std::fs::write(&temporary, carried.to_string()).unwrap();
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&temporary, &store).unwrap();
    let whats = || -> Vec<Value> {
        ana_of(&overview())["sharing"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["what"].clone())
            .collect()
    };
    wait("the carried store is read back", || {
        whats()
            == [
                json!("git"),
                json!("voice"),
                json!("skill:notes"),
                json!("mcp:gate"),
                json!("vault:pass://v-team"),
                json!("item:pass://v-agents/i-ghpat"),
            ]
    });
    let sharing = ana_of(&overview())["sharing"].clone();
    let state_of = |what: &str| {
        sharing
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["what"] == what)
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(state_of("git"), "unavailable");
    assert_eq!(state_of("vault:pass://v-team"), "unavailable");
    let mut target = None;
    wait("Claude off for her sandbox", || {
        target = pinebox().filter(|target| target["claude"] == false);
        target.is_some()
    });
    assert_eq!(
        target.unwrap()["shared"],
        json!({"skills": ["notes"], "mcp": ["gate"]})
    );
}
