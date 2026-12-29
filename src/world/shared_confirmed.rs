//! Confirmed shared settings from the coordinator's `[[shared]]`:
//! - Harness `args`/`env`, paths (`vms.dir`), addresses (`plugins.app.public_url`),
//!   and plugin programs (`plugins.NAME.command`) wait for the owner's confirm on
//!   each joined worker: not in force before, in force after, asked anew after a
//!   change, and removals wait too.
//! - Credentials by value are refused on the coordinator and ignored on a worker.
//! - Sandboxes and people's workers take no shared settings.

use super::coordinator::Coordinator;
use super::people::{person, registry};
use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_agents::agents::harnesses::{Launch, LaunchPolicy};
use vendetta_base::settings::shared::Layers;

const NAME: &str = "demo";
const FLAG: &str = "--shared-flag";

/// What `worker` launches the fixture harness with, as its config loads now.
fn policy(worker: &super::worker::Worker) -> LaunchPolicy {
    worker.run(|| {
        vendetta_base::config::Config::load(Some(worker.config().to_owned()))
            .unwrap()
            .harnesses
            .policy("fixture")
            .unwrap()
    })
}

/// Effective config table of `worker`.
fn effective(worker: &super::worker::Worker) -> toml::Table {
    worker.run(|| Layers::read(worker.config()).unwrap().effective())
}

#[test]
fn shared_confirmed_settings_reach_the_owners_worker_but_no_sandbox_or_person() {
    let coordinator = Coordinator::start(
        "coordinator",
        &format!(
            "[[shared]]\nsettings.harnesses.fixture.args = [{FLAG:?}]\n\
             settings.harnesses.fixture.env.SHARED_SWITCH = '1'\n"
        ),
    );
    let host = Host::start_with(
        "host",
        &[NAME],
        "[people]\nmaster = false\n",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "300"),
            ("VENDETTA_TEST_COORDINATOR_POLL_MS", "100"),
        ],
    );
    host.worker.join(&coordinator, "box").unwrap();
    let state = || host.worker.call("owner_agents", json!({})).unwrap();
    wait("the shared settings wait for the owner", || {
        state()["shared"].is_object()
    });
    let waiting = state();
    let changes = waiting["shared"]["changes"].to_string();
    assert!(
        changes.contains(FLAG) && changes.contains("SHARED_SWITCH"),
        "{changes}"
    );
    let before = policy(&host.worker);
    assert!(before.arguments.is_empty(), "{before:?}");
    assert!(before.environment.is_empty(), "{before:?}");
    // The list alone confirms the list alone; other settings than those that
    // wait, nothing.
    let owner = host.worker.owner();
    let confirm = |shared: Value| {
        host.worker.as_agent(
            &owner,
            "owner_agents_confirm",
            json!({"agents_may": [], "shared": shared}),
        )
    };
    assert!(confirm(Value::Null).unwrap()["shared"].is_object());
    assert!(confirm(json!("another")).is_err());
    assert!(policy(&host.worker).arguments.is_empty());
    let confirmed = confirm(waiting["shared"]["hash"].clone()).unwrap();
    assert!(confirmed["shared"].is_null(), "{confirmed}");
    assert_eq!(policy(&host.worker).arguments, [FLAG]);
    assert_eq!(policy(&host.worker).environment, ["SHARED_SWITCH=1"]);

    // An agent the host starts in its sandbox.
    host.create(NAME);
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    wait("the sandbox agent idle", || {
        host.agents(NAME)
            .iter()
            .any(|agent| agent["state"] == "idle")
    });
    let inside = host.inside(NAME);
    // Its launcher notes each start's arguments, one a line.
    let noted: Vec<String> = std::fs::read_dir(inside.state().with_file_name("world"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("args-")
        })
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    assert!(!noted.is_empty());
    for arguments in &noted {
        assert!(
            !arguments.lines().any(|line| line == FLAG),
            "the sandbox agent took the owner's flag: {arguments}"
        );
    }
    let taken = policy(&inside);
    assert!(!taken.arguments.contains(&FLAG.to_owned()), "{taken:?}");
    assert!(taken.environment.is_empty(), "{taken:?}");

    // A person's worker on the same computer, even with the layer's file
    // beside its config: it has joined no coordinator.
    registry(&host.worker.state(), &[("ana", "Ana")]);
    let ana = person(&host.worker, "ana", |_, _| String::new());
    let shared =
        std::fs::read_to_string(vendetta_protocol::config::shared_path(host.worker.config()))
            .unwrap();
    assert!(shared.contains(FLAG), "{shared}");
    std::fs::write(vendetta_protocol::config::shared_path(ana.config()), shared).unwrap();
    assert!(Layers::read(ana.config()).unwrap().shared.is_none());
    let theirs = policy(&ana);
    assert!(theirs.arguments.is_empty(), "{theirs:?}");
    assert!(theirs.environment.is_empty(), "{theirs:?}");
    // Nor do they start one outside a sandbox.
    let started: anyhow::Result<Value> = ana.call(
        "create_agent",
        json!({"provider": "fixture", "cwd": host.repos[NAME]}),
    );
    assert!(started.is_err(), "{started:?}");
}

#[test]
fn confirmed_path_address_and_plugin_program_wait_for_owner_and_ask_anew() {
    let coordinator = Coordinator::start_with(
        "coordinator-confirmed",
        "[[shared]]\n\
         on = { worker = 'box' }\n\
         settings.vms.dir = '/srv/vms-a'\n\
         settings.plugins.app.public_url = 'wss://box.example/v1'\n\
         settings.plugins.custom-tool.command = ['/opt/bin/custom-tool']\n\
         settings.plugins.custom-tool.enabled = false\n",
        &[("VENDETTA_TEST_COORDINATOR_POLL_MS", "100")],
    );
    let reconfigure = |toml: &str| {
        let path = coordinator.run(vendetta_base::settings::coordinator_file::config_path);
        let listen = coordinator.url();
        let listen = listen.strip_prefix("http://").unwrap();
        std::fs::write(
            &path,
            format!("[coordinator]\nlisten = \"{listen}\"\n{toml}\n"),
        )
        .unwrap();
    };
    let worker = super::worker::Worker::start("box", "");
    worker.join(&coordinator, "box").unwrap();

    let state = || worker.call("owner_agents", json!({})).unwrap();
    wait(
        "confirmed path, address, and program wait for the owner",
        || state()["shared"].is_object(),
    );
    let waiting = state();
    let changes = waiting["shared"]["changes"].to_string();
    assert!(changes.contains("/srv/vms-a"), "{changes}");
    assert!(changes.contains("wss://box.example/v1"), "{changes}");
    assert!(changes.contains("/opt/bin/custom-tool"), "{changes}");

    // Nothing confirmed is in force or in shared.toml before confirmation.
    let shared_text = || {
        std::fs::read_to_string(vendetta_protocol::config::shared_path(worker.config()))
            .unwrap_or_default()
    };
    assert!(!shared_text().contains("/srv/vms-a"), "{}", shared_text());
    assert!(
        !shared_text().contains("wss://box.example/v1"),
        "{}",
        shared_text()
    );
    assert!(
        !shared_text().contains("/opt/bin/custom-tool"),
        "{}",
        shared_text()
    );
    assert!(effective(&worker).get("vms").is_none());

    // Confirm: all three are now in force.
    let owner = worker.owner();
    let first_hash = waiting["shared"]["hash"].clone();
    worker
        .as_agent(
            &owner,
            "owner_agents_confirm",
            json!({"agents_may": [], "shared": first_hash}),
        )
        .unwrap();
    let eff = effective(&worker);
    assert_eq!(eff["vms"]["dir"].as_str(), Some("/srv/vms-a"));
    assert_eq!(
        eff["plugins"]["app"]["public_url"].as_str(),
        Some("wss://box.example/v1")
    );
    assert_eq!(
        eff["plugins"]["custom-tool"]["command"].as_array().unwrap()[0].as_str(),
        Some("/opt/bin/custom-tool")
    );

    // Change the path: asks anew, old value stays in force, old hash is refused.
    reconfigure(
        "[[shared]]\n\
         on = { worker = 'box' }\n\
         settings.vms.dir = '/srv/vms-b'\n\
         settings.plugins.app.public_url = 'wss://box.example/v1'\n\
         settings.plugins.custom-tool.command = ['/opt/bin/custom-tool']\n\
         settings.plugins.custom-tool.enabled = false\n",
    );
    wait("changed path waits for owner", || {
        state()["shared"]["changes"]
            .to_string()
            .contains("/srv/vms-b")
    });
    assert_eq!(
        effective(&worker)["vms"]["dir"].as_str(),
        Some("/srv/vms-a")
    );
    assert!(
        worker
            .as_agent(
                &owner,
                "owner_agents_confirm",
                json!({"agents_may": [], "shared": first_hash}),
            )
            .is_err()
    );
    let second_hash = state()["shared"]["hash"].clone();
    worker
        .as_agent(
            &owner,
            "owner_agents_confirm",
            json!({"agents_may": [], "shared": second_hash}),
        )
        .unwrap();
    assert_eq!(
        effective(&worker)["vms"]["dir"].as_str(),
        Some("/srv/vms-b")
    );

    // Removal waits too: old values stay until confirmed, then leave.
    reconfigure("");
    wait("removal waits for owner", || {
        state()["shared"]["changes"].to_string().contains("removed")
    });
    assert_eq!(
        effective(&worker)["vms"]["dir"].as_str(),
        Some("/srv/vms-b")
    );
    let remove_hash = state()["shared"]["hash"].clone();
    worker
        .as_agent(
            &owner,
            "owner_agents_confirm",
            json!({"agents_may": [], "shared": remove_hash}),
        )
        .unwrap();
    assert!(effective(&worker).get("vms").is_none());
    assert!(state()["shared"].is_null());

    // A credential by value is refused in coordinator.toml.
    let bad = vendetta_base::settings::coordinator_file::Config::parse(
        "[[shared]]\nsettings.plugins.ntfy.token = 'raw-secret-value'\n",
    );
    assert!(bad.is_err());
    let err = format!("{:#}", bad.unwrap_err());
    assert!(!err.contains("raw-secret-value"), "{err}");
}

#[test]
fn leave_copies_in_force_shared_settings_into_config_and_leaves_nothing_half_done_on_error() {
    use std::os::unix::fs::PermissionsExt;

    let coordinator = Coordinator::start_with(
        "coordinator-leave",
        "[[placement]]\ndeny = 'omp'\n\
         [[shared]]\n\
         settings.icons = 'nerd'\n\
         settings.auto_delete.after = '3d'\n\
         settings.vms.dir = '/srv/vms-keep'\n",
        &[("VENDETTA_TEST_COORDINATOR_POLL_MS", "100")],
    );
    let reconfigure = |toml: &str| {
        let path = coordinator.run(vendetta_base::settings::coordinator_file::config_path);
        let listen = coordinator.url();
        let listen = listen.strip_prefix("http://").unwrap();
        std::fs::write(
            &path,
            format!("[coordinator]\nlisten = \"{listen}\"\n{toml}\n"),
        )
        .unwrap();
    };

    let worker = super::worker::Worker::start(
        "leaver",
        "# keep my comment\n[auto_delete]\nafter = '1d'  # keep inline comment\n",
    );
    worker.join(&coordinator, "leaver").unwrap();

    // Confirm vms.dir so it is in force in shared.toml.
    let state = || worker.call("owner_agents", json!({})).unwrap();
    wait("vms.dir waits for owner", || state()["shared"].is_object());
    let owner = worker.owner();
    let hash = state()["shared"]["hash"].clone();
    worker
        .as_agent(
            &owner,
            "owner_agents_confirm",
            json!({"agents_may": [], "shared": hash}),
        )
        .unwrap();
    wait("vms.dir in force", || {
        effective(&worker)
            .get("vms")
            .and_then(|v| v.get("dir"))
            .and_then(toml::Value::as_str)
            == Some("/srv/vms-keep")
    });

    // Add a second Confirmed key that stays unconfirmed.
    reconfigure(
        "[[placement]]\ndeny = 'omp'\n\
         [[shared]]\n\
         settings.icons = 'nerd'\n\
         settings.auto_delete.after = '3d'\n\
         settings.vms.dir = '/srv/vms-keep'\n\
         settings.launch.window = ['kitty']\n",
    );
    wait("unconfirmed launch.window waits", || {
        state()["shared"]["changes"]
            .to_string()
            .contains("launch.window")
    });

    let config_path = worker.config().to_owned();
    let shared_path = vendetta_protocol::config::shared_path(&config_path);
    let config_dir = config_path.parent().unwrap().to_owned();
    assert!(shared_path.exists());

    // Failure case: unwritable config directory leaves shared.toml and [coordinator] in place.
    let orig_mode = std::fs::metadata(&config_dir).unwrap().permissions().mode();
    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let failed = worker.run(|| crate::worker::coordinator::leave(Some(config_path.clone()), true));
    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(orig_mode)).unwrap();
    assert!(
        failed.is_err(),
        "leave --keep-settings should fail when config.toml cannot be written"
    );
    assert!(
        shared_path.exists(),
        "shared.toml must stay in place when leave fails"
    );
    assert!(
        std::fs::read_to_string(&config_path)
            .unwrap()
            .contains("[coordinator]"),
        "[coordinator] must stay in place when leave fails"
    );

    // Success case: real leave --keep-settings copies in-force settings into config.toml and deletes shared.toml.
    worker
        .run(|| crate::worker::coordinator::leave(Some(config_path.clone()), true))
        .unwrap();
    assert!(
        !shared_path.exists(),
        "shared.toml must be removed on leave"
    );
    let final_raw = std::fs::read_to_string(&config_path).unwrap();
    assert!(final_raw.contains("# keep my comment"), "{final_raw}");
    assert!(final_raw.contains("# keep inline comment"), "{final_raw}");
    assert!(!final_raw.contains("[coordinator]"), "{final_raw}");
    assert!(!final_raw.contains("placement"), "{final_raw}");
    assert!(!final_raw.contains("kitty"), "{final_raw}");

    let loaded = worker.run(|| vendetta_base::config::Config::load(Some(config_path)).unwrap());
    assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
    assert_eq!(loaded.auto_delete.after, "1d");
    assert_eq!(loaded.vms.dir, "/srv/vms-keep");
    assert!(loaded.placement.is_empty());
}

#[test]
fn leave_without_keep_settings_drops_shared_settings() {
    let coordinator = Coordinator::start_with(
        "coordinator-leave-default",
        "[[shared]]\nsettings.icons = 'nerd'\nsettings.auto_delete.after = '3d'\n",
        &[("VENDETTA_TEST_COORDINATOR_POLL_MS", "100")],
    );
    let worker = super::worker::Worker::start("leaver-default", "# own comment\n");
    worker.join(&coordinator, "leaver-default").unwrap();
    let config_path = worker.config().to_owned();
    let shared_path = vendetta_protocol::config::shared_path(&config_path);
    wait("shared.toml written", || {
        std::fs::read_to_string(&shared_path)
            .unwrap_or_default()
            .contains("nerd")
    });

    worker
        .run(|| crate::worker::coordinator::leave(Some(config_path.clone()), false))
        .unwrap();
    assert!(
        !shared_path.exists(),
        "shared.toml must be removed on leave"
    );
    let final_raw = std::fs::read_to_string(&config_path).unwrap();
    assert!(final_raw.contains("# own comment"), "{final_raw}");
    assert!(!final_raw.contains("nerd"), "{final_raw}");
    assert!(!final_raw.contains("3d"), "{final_raw}");
    let loaded = worker.run(|| vendetta_base::config::Config::load(Some(config_path)).unwrap());
    assert_eq!(loaded.icons, vendetta_protocol::Icons::Auto);
}

#[test]
fn coordinator_leave_keep_settings_follows_symlink_and_preserves_mode() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let dotfiles = temp.path().join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    let real_config = dotfiles.join("config.toml");
    std::fs::write(
        &real_config,
        "# symlinked\n[coordinator]\nurl = 'https://c.example'\n",
    )
    .unwrap();
    std::fs::set_permissions(&real_config, std::fs::Permissions::from_mode(0o640)).unwrap();

    let config_dir = temp.path().join("cfg/vendetta");
    std::fs::create_dir_all(&config_dir).unwrap();
    let link_config = config_dir.join("config.toml");
    std::os::unix::fs::symlink(&real_config, &link_config).unwrap();

    let worker = vendetta_instance::Instance::new("leave-symlink");
    worker.set_var("XDG_CONFIG_HOME", temp.path().join("cfg"));
    worker.set_var("XDG_STATE_HOME", temp.path().join("state"));
    worker.set_var("XDG_DATA_HOME", temp.path().join("data"));

    let entries = vendetta_base::settings::coordinator_file::Config::parse(
        "[[shared]]\nsettings.icons = 'nerd'\n",
    )
    .unwrap()
    .shared;
    worker.run(|| {
        vendetta_base::config::set_running(Some(link_config.clone()));
        crate::worker::shared_settings::told("mac", &entries, &[]);
        crate::worker::coordinator::leave(Some(link_config.clone()), true).unwrap();
        vendetta_base::config::set_running(None);
    });

    assert!(
        std::fs::symlink_metadata(&link_config)
            .unwrap()
            .file_type()
            .is_symlink(),
        "config.toml must remain a symlink"
    );
    let mode = std::fs::metadata(&real_config)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o640, "target file mode must be preserved");
    let text = std::fs::read_to_string(&real_config).unwrap();
    assert!(text.contains("# symlinked"), "{text}");
    assert!(text.contains("icons = \"nerd\""), "{text}");
}
