//! Which key of a run-once plugin a worker can't read, and a plugin reading a
//! synced one.

use super::super::*;
use super::{Asker, MARKER, Vault};
use crate::fleet_tests::timers;
use crate::worker::plugin_keys::{Why, look, missing};
use vendetta_secrets::sealed::{Sealed, public_key};

#[test]
fn a_run_once_plugins_unreadable_key_is_named_and_a_synced_one_is_read() {
    const VALUE: &str = "fixture-synced-value-one";
    const NEWER: &str = "fixture-synced-value-two";
    timers(&[("SECRETS_TOLD", "1"), ("PLUGIN_KEYS_ASKED", "1")]);
    let world = World::new();
    let vault = Vault::serve();
    world.trust();

    // This worker is enrolled; one synced credential is sealed to it, one is not.
    let directory = vendetta_base::enrollment::directory();
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("enrollment.json"),
        json!({"worker_id": "aaaa", "token": "t"}).to_string(),
    )
    .unwrap();
    let me = public_key(&vendetta_people::identity::seal_public().unwrap()).unwrap();
    let keep = |name: &str, version: u64, value: &str, id: &str| {
        let sealed = Sealed::new(name, version, value.as_bytes(), &[(id.into(), me)]).unwrap();
        vendetta_people::credentials::records()
            .put(&sealed)
            .unwrap();
    };
    keep("mine", 1, VALUE, "aaaa");
    keep("theirs", 1, VALUE, "bbbb");

    let table = |name: &str, token: &str| {
        format!(
            "\n[plugins.{name}]\nruns = \"once\"\ncommand = [\"/bin/sh\", \"x\"]\ntoken = {token}\n"
        )
    };
    let secret =
        |name: &str, reference: &str| table(name, &format!("{{ secret = \"{reference}\" }}"));
    let unset = "{ env = \"VENDETTA_TEST_NO_SUCH_KEY\" }";
    world.configure(
        &[
            table("env", unset),
            table(
                "program",
                "{ command = [\"no-such-program\", \"--argument\"] }",
            ),
            table("there", "{ command = [\"/bin/sh\", \"-c\", \"exit 1\"] }"),
            secret("mine", "synced://synced/mine"),
            secret("theirs", "synced://synced/theirs"),
            secret("item", "test://Personal/Nothing"),
            secret("scheme", "nope://Vault/Item"),
            secret("ok", "test://Personal/Bank"),
        format!(
            "{}[plugins.hooks.hooks]\none = {{ secret = {unset} }}\ntwo = {{ secret = {{ env = \"PATH\" }} }}\n",
            "\n[plugins.hooks]\nruns = \"once\"\ncommand = [\"/bin/sh\", \"x\"]\n"
        ),
            // Runs on every computer, or is off: not this question.
            format!("\n[plugins.local]\ncommand = [\"/bin/sh\", \"x\"]\ntoken = {unset}\n"),
            format!("{}enabled = false\n", table("off", unset)),
        ]
        .concat(),
    );

    let found = || -> Vec<(String, Why)> {
        look(true)
            .into_iter()
            .map(|(plugin, missing)| (plugin, missing.why))
            .collect()
    };
    let named = |expected: &[(&str, Why)]| -> Vec<(String, Why)> {
        expected
            .iter()
            .map(|(plugin, why)| ((*plugin).to_owned(), *why))
            .collect()
    };
    assert_eq!(
        found(),
        named(&[
            ("env", Why::EnvUnset),
            ("hooks", Why::EnvUnset),
            ("item", Why::NotConfirmed),
            ("mine", Why::NotConfirmed),
            ("ok", Why::NotConfirmed),
            ("program", Why::NoProgram),
            ("scheme", Why::NotConfirmed),
            ("theirs", Why::NotSynced),
        ])
    );

    let pending = world.config_pending();
    world
        .secret(
            None,
            "secret_policy_confirm",
            json!({"hash": pending["hash"]}),
        )
        .unwrap();
    assert_eq!(
        found(),
        named(&[
            ("env", Why::EnvUnset),
            ("hooks", Why::EnvUnset),
            ("item", Why::NoItem),
            ("program", Why::NoProgram),
            ("scheme", Why::NoProvider),
            ("theirs", Why::NotSynced),
        ])
    );
    assert!(vault.calls("reveal").is_empty(), "a key was read");

    let said: Vec<String> = look(false).values().map(ToString::to_string).collect();
    let said = said.join("\n");
    assert!(
        said.contains(
            "can't read its key `token`: synced credential theirs isn't on this computer; run \
             `vendetta secret sync approve theirs NAME` on one that has it"
        ),
        "{said}"
    );
    // One hook's key keeps nothing from running, and is said all the same.
    assert_eq!(missing("hooks"), None);
    assert!(said.contains("`hooks.one.secret`"), "{said}");
    assert_eq!(
        missing("theirs").unwrap().brief(),
        "can't read its key `token`: not synced to this computer"
    );
    for hidden in [VALUE, MARKER, "--argument", "VENDETTA_TEST_NO_SUCH_KEY"] {
        assert!(!said.contains(hidden), "{said}");
    }
    assert_eq!(missing("env").unwrap().setting, "token");
    assert_eq!(missing("mine"), None);

    // An old "no such item" goes once the password manager can't say.
    vault.set_state("locked");
    // sleep-ok: the kept answer has to age past its 1 ms.
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(!look(false).contains_key("item"));
    vault.set_state("ready");

    // The plugin reads the synced key, and its next version.
    let read = || {
        world
            .secret_as(
                Asker::Plugin("mine", false),
                "secret_config",
                json!({"reference": "synced://synced/mine"}),
            )
            .unwrap()["value"]
            .clone()
    };
    assert!(read() == VALUE, "another value");
    keep("mine", 2, NEWER, "aaaa");
    assert!(read() == NEWER, "not the new version");
}
