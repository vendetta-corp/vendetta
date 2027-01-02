//! Unit tests for plugin manifests, `[plugins]` table validation, and process supervision.

use super::*;
use crate::config::{
    TEST_PATH, configured_as, enabled_as, enabled_where, has_program, implicit, parse_plugins,
    serves,
};
use crate::manifest::SHIPPED;
use crate::supervisor::{Bell, table};
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod secrets_role_tests {
    use super::*;

    fn table(text: &str) -> Plugin {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn only_the_shipped_messaging_binaries_approve_secrets() {
        let holders: Vec<&str> = SHIPPED
            .iter()
            .filter(|(_, manifest)| manifest.approves_secrets)
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(holders, ["app", "telegram", "discord"]);
        assert!(table("").manifest("telegram").approves_secrets);
        // Another program under the shipped name gets no say.
        let replaced = table(r#"command = ["/tmp/evil"]"#);
        assert!(!replaced.manifest("telegram").approves_secrets);
        assert!(replaced.manifest("telegram").commands.len() == 1);
        // No table grants it: the key is only the plugin's own setting.
        let claimed = table("approves_secrets = true");
        assert!(!claimed.manifest("mine").approves_secrets);
    }
}

use std::fs;

#[test]
fn the_shipped_plugins_that_run_with_no_table_run_on_joined_workers_too() {
    let none = Plugins::new();
    for joined in [false, true] {
        let names: Vec<String> = enabled_as(&none, |_| true, joined)
            .map(|(name, _)| name.clone())
            .collect();
        for name in ["tools", "library", "local-secrets"] {
            assert!(names.contains(&name.to_owned()), "{name}, joined: {joined}");
            assert!(configured_as(&none, name, joined).is_some());
        }
    }
}

fn load(source: &str) -> Result<Plugins> {
    parse_plugins(source)
}

/// The worker names the coordinator's plugins `coordinator-NAME`: none of
/// its own may take such a name.
#[test]
fn a_local_plugin_never_takes_a_coordinator_plugins_name() {
    let refused = load("[plugins.coordinator-tools]\ncommand = ['/bin/true']\n")
        .err()
        .expect("refused");
    assert!(
        format!("{refused:#}").contains("coordinator-"),
        "{refused:#}"
    );
    assert!(load("[plugins.tools-coordinator]\ncommand = ['/bin/true']\n").is_ok());
}

#[test]
fn plugin_tables_are_opaque_except_command_and_enabled() {
    let config = load(
        "[plugins.terminal-tmux]\nsocket = '/tmp/vendetta-plugin-test.sock'\n\
             [plugins.app]\ntelegram = { owner_id = 1 }\nanything = [1, 2]\n\
             [plugins.other]\ncommand = ['other-plugin', '--flag']\nenabled = false\n",
    )
    .unwrap();
    assert!(config["app"].enabled);
    assert_eq!(config["app"].command, None);
    assert!(!config["other"].enabled);
    assert_eq!(
        enabled_plugins(&config)
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["app", "terminal-tmux", "tools", "library", "local-secrets"]
    );
    assert_eq!(
        config["terminal-tmux"]
            .settings::<vendetta_protocol_rt::TerminalTmux>()
            .unwrap()
            .tmux_socket(),
        PathBuf::from("/tmp/vendetta-plugin-test.sock")
    );
    assert!(config["app"].argv("app").unwrap()[0].ends_with("vendetta-app"));
    assert_eq!(
        config["other"].argv("other").unwrap(),
        ["other-plugin", "--flag"]
    );
}

#[test]
fn shipped_harnesses_run_without_a_table_until_one_turns_them_off() {
    let enabled = |config: &Plugins, installed: bool| -> Vec<String> {
        enabled_where(config, move |_| installed)
            .map(|(name, _)| name.clone())
            .collect()
    };
    let config = load("").unwrap();
    assert_eq!(
        enabled(&config, true),
        [
            "tools",
            "library",
            "local-secrets",
            "harness-codex",
            "harness-omp",
            "harness-claude",
            "harness-opencode",
            "harness-agy"
        ]
    );
    let agy = configured(&config, "harness-agy").unwrap();
    assert!(agy.manifest("harness-agy").harness);
    assert!(agy.argv("harness-agy").unwrap()[0].ends_with("vendetta-harness-agy"));
    let config = load("[plugins.harness-agy]\nenabled = false\n").unwrap();
    assert_eq!(
        enabled(&config, true),
        [
            "tools",
            "library",
            "local-secrets",
            "harness-codex",
            "harness-omp",
            "harness-claude",
            "harness-opencode"
        ]
    );
    assert!(!configured(&config, "harness-agy").unwrap().enabled);
    assert!(configured(&config, "app").is_none());
}

#[test]
fn a_sandbox_reports_the_harness_plugins_installed_in_it_by_id() {
    // A table naming its own command is installed wherever it runs.
    let config = load(
        "[plugins.harness-mine]\ncommand = ['mine']\nharness = true\n\
             [plugins.app]\ncommand = ['app']\n",
    )
    .unwrap();
    assert!(installed_harness_ids(&config).contains(&"mine".to_owned()));
    assert!(!installed_harness_ids(&config).contains(&"app".to_owned()));
}

#[test]
fn a_shipped_plugin_not_installed_does_not_run() {
    let enabled = |source: &str| -> Vec<String> {
        enabled_where(&load(source).unwrap(), |_| false)
            .map(|(name, _)| name.clone())
            .collect()
    };
    assert!(enabled("").is_empty());
    // A group left out at install: its table stays, and it does not run.
    assert!(enabled("[plugins.app]\n[plugins.telegram]\n").is_empty());
    // A table naming its own command runs that, installed or not, as does
    // any plugin Vendetta does not ship.
    assert_eq!(
        enabled(
            "[plugins.harness-agy]\ncommand = ['agy-harness']\n[plugins.app]\n\
                 [plugins.pager]\ncommand = ['pager']\n"
        ),
        ["harness-agy", "pager"]
    );
}

#[test]
fn a_keys_change_alone_restarts_no_plugin_that_reads_its_keys_itself() {
    let raw = |key: &str| -> toml::Table {
        toml::from_str(&format!(
                "[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.terminal-tmux.keys]\nchooser = '{key}'\n\
                 [plugins.pager]\ncommand = ['pager']\n[plugins.pager.keys]\nchooser = '{key}'\n"
            ))
            .unwrap()
    };
    let (before, after) = (raw("alt+s"), raw("alt+x"));
    let host = shipped_manifest(vendetta_protocol_rt::TERMINAL_TMUX).unwrap();
    assert!(host.live_keys && shipped_manifest("shortcuts").unwrap().live_keys);
    assert_eq!(
        table(&before, vendetta_protocol_rt::TERMINAL_TMUX, host),
        table(&after, vendetta_protocol_rt::TERMINAL_TMUX, host)
    );
    // Anything else in its table still restarts it; another plugin's keys are its settings.
    let moved: toml::Table =
        toml::from_str("[plugins.terminal-tmux]\nsocket = '/tmp/y.sock'\n").unwrap();
    assert_ne!(
        table(&before, vendetta_protocol_rt::TERMINAL_TMUX, host),
        table(&moved, vendetta_protocol_rt::TERMINAL_TMUX, host)
    );
    assert_ne!(
        table(&before, "pager", Manifest::default()),
        table(&after, "pager", Manifest::default())
    );
    assert!(load("[plugins.shortcuts]\nlive_keys = true\n").is_err());
    load("[plugins.pager]\ncommand = ['pager']\nlive_keys = true\n").unwrap();
}

#[test]
fn a_harness_with_no_table_runs_only_with_its_program_on_path() {
    let bin = tempfile::tempdir().unwrap();
    let path = bin.path().join("claude");
    std::fs::write(&path, "#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Not executable: not a program.
    std::fs::write(bin.path().join("codex"), "").unwrap();
    TEST_PATH.set(Some(bin.path().into()));
    assert!(has_program("harness-claude"));
    assert!(!has_program("harness-codex"));
    assert!(!has_program("harness-agy"));
    // Its launcher alone is no agy.
    let launcher = bin.path().join("vendetta-agy");
    std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!has_program("harness-agy"));
    assert!(has_program("dashboard"));
    // A table runs it whatever PATH holds.
    let config = load("[plugins.harness-agy]\n").unwrap();
    let named = |config: &Plugins| -> Vec<String> {
        enabled_where(config, |_| true)
            .filter(|(name, _)| serves(config, name))
            .map(|(name, _)| name.clone())
            .collect()
    };
    assert_eq!(
        named(&config),
        [
            "harness-agy",
            "tools",
            "library",
            "local-secrets",
            "harness-claude"
        ]
    );
    assert_eq!(
        named(&load("").unwrap()),
        ["tools", "library", "local-secrets", "harness-claude"]
    );
}

#[test]
fn an_uninstalled_plugin_waits_and_the_tmux_socket_must_be_absolute() {
    load("[plugins.app]\n").unwrap();
    assert!(load("[plugins.terminal-tmux]\nsocket = 'relative'\n[plugins.app]\n").is_err());
    // On with no command: not installed yet, so it does not run.
    let waiting = load(
            "[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\nsource = 'me/unknown'\n",
        )
        .unwrap();
    assert!(!enabled_plugins(&waiting).any(|(name, _)| name == "unknown"));
    assert!(
        load("[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = []\n")
            .is_err()
    );
    assert!(load("[plugins.Bad_Name]\nenabled = false\n").is_err());
    // What group chats are kept under in the message log.
    assert!(load("[plugins.group]\nenabled = false\n").is_err());
    load("[plugins.unknown]\nenabled = false\n").unwrap();
    load("[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = ['x']\n")
        .unwrap();
    load("").unwrap();
}

#[test]
fn a_person_runs_no_host_plugin_that_runs_without_a_table() {
    let mut plugins = Plugins::new();
    without_host_plugins(&mut plugins);
    assert!(!plugins["tools"].enabled);
    // What the person's config names is left as it is.
    let mut named = Plugins::new();
    named.insert("tools".into(), implicit());
    without_host_plugins(&mut named);
    assert!(named["tools"].enabled);
}

#[test]
fn manifests_keep_host_plugins_out_of_a_persons_vendetta() {
    let person = "[person]\nname = 'ana'\nadmin = 'georgi'\nroot = '/tmp/people/ana'\nlinks = '/tmp/links'\n";
    // Shipped plugins carry Vendetta's manifest, and no table changes it.
    let config = load("[plugins.hud]\n[plugins.ntfy]\n[plugins.app]\n").unwrap();
    assert!(config["hud"].manifest("hud").host_only);
    assert!(config["ntfy"].manifest("ntfy").delivers_alerts);
    let desktop = load("[plugins.desktop-alerts]\n").unwrap();
    let desktop = desktop["desktop-alerts"].manifest("desktop-alerts");
    assert!(desktop.delivers_alerts && desktop.host_only);
    let app = config["app"].manifest("app");
    assert!(app.serves_apps && !app.host_only && !app.delivers_alerts);
    assert!(load("[plugins.hud]\nhost_only = true\n").is_err());
    assert!(load("[plugins.ntfy]\ndelivers_alerts = true\n").is_err());
    // Another plugin's is its table's.
    let config = load(
        "[plugins.pager]\ncommand = ['pager']\ndelivers_alerts = true\n\
             [plugins.panel]\ncommand = ['panel']\nhost_only = true\n",
    )
    .unwrap();
    assert!(config["pager"].manifest("pager").delivers_alerts);
    assert!(config["panel"].manifest("panel").host_only);
    // A person runs neither a shipped host plugin nor another declared one.
    load(&format!("{person}[plugins.app]\n[plugins.ntfy]\n")).unwrap();
    // Their own apps plugin, which `vendetta people` turns on.
    load(&format!("{person}[plugins.apps]\n")).unwrap();
    let Err(hud) = load(&format!("{person}[plugins.hud]\n")) else {
        panic!("a person ran the HUD");
    };
    assert!(format!("{hud:#}").contains("runs no hud"), "{hud:#}");
    assert!(
        load(&format!(
            "{person}[plugins.panel]\ncommand = ['panel']\nhost_only = true\n"
        ))
        .is_err()
    );
    load(&format!("{person}[plugins.hud]\nenabled = false\n")).unwrap();
}

#[test]
fn roles_are_granted_by_the_manifest_to_one_plugin_each() {
    let config =
        load("[plugins.tailscale]\n[plugins.claude-proxy]\n[plugins.git-proxy]\n").unwrap();
    assert!(config["tailscale"].manifest("tailscale").exposes);
    assert!(config["claude-proxy"].manifest("claude-proxy").proxies);
    // The fleet's logins are lent beside this computer's own proxy, which a
    // joined one always runs.
    let both = load("[plugins.shared-logins]\n[plugins.claude-proxy]\n").unwrap();
    assert!(!both["shared-logins"].manifest("shared-logins").proxies);
    // Each proxy holds its own role alone.
    let git = config["git-proxy"].manifest("git-proxy");
    assert!(git.proxies_git && !git.proxies);
    assert!(!config["claude-proxy"].manifest("claude-proxy").proxies_git);
    assert!(load("[plugins.tailscale]\nproxies = true\n").is_err());
    assert!(load("[plugins.claude-proxy]\nproxies_git = true\n").is_err());
    // Another exposer takes the role only while the shipped one is off.
    let tunnel = "[plugins.tunnel]\ncommand = ['tunnel']\nexposes = true\n";
    let Err(refused) = load(&format!("{tunnel}[plugins.tailscale]\n")) else {
        panic!("two plugins that expose were accepted");
    };
    assert!(
        format!("{refused:#}").contains("both exposes"),
        "{refused:#}"
    );
    let config = load(&format!("{tunnel}[plugins.tailscale]\nenabled = false\n")).unwrap();
    assert!(config["tunnel"].manifest("tunnel").exposes);
    let config = load("[plugins.relay]\ncommand = ['relay']\nproxies = true\n").unwrap();
    assert!(config["relay"].manifest("relay").proxies);
}

#[test]
fn pairing_runs_the_plugin_that_pairs() {
    let shipped = load("[plugins.app]\n").unwrap();
    let argv = pairing(&shipped, Some(Path::new("/c.toml")), true).unwrap();
    assert!(argv[0].ends_with("/vendetta-app"), "{argv:?}");
    assert_eq!(argv[1..], ["--config", "/c.toml", "pair", "--json"]);
    let other = "[plugins.pairer]\ncommand = ['pairer', 'x']\nserves_apps = true\n";
    let Err(both) = load(&format!("{other}[plugins.app]\n")) else {
        panic!("two plugins that pair were accepted");
    };
    assert!(format!("{both:#}").contains("both serves_apps"), "{both:#}");
    let config = load(&format!("{other}[plugins.app]\nenabled = false\n")).unwrap();
    assert_eq!(
        pairing(&config, None, false).unwrap(),
        ["pairer", "x", "pair"]
    );
    assert!(pairing(&load("").unwrap(), None, true).is_err());
    assert!(load("[plugins.app]\nserves_apps = true\n").is_err());
    assert_eq!(apps_plugin(&config), "pairer");
    assert_eq!(apps_plugin(&load("").unwrap()), APP);
}

fn supervised_config(directory: &Path, script: &str) -> Plugins {
    load(&format!(
            "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.fake]\ncommand = ['/bin/sh', '-c', '{}', 'fake']\n",
            directory.join("tmux.sock").display(),
            script.replace('\'', "'\\''")
        ))
        .unwrap()
}

fn wait_for(description: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "{description}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_plugin_is_trusted_by_pid_and_start_time_and_receives_its_environment() {
    let directory = tempfile::tempdir().unwrap();
    let record = directory.path().join("record");
    let config = supervised_config(
        directory.path(),
        &format!(
            "echo $$ > {0}.pid; echo \"$VENDETTA_CONTROL_SOCKET|$VENDETTA_CONFIG\" > {0}; cat >/dev/null",
            record.display()
        ),
    );
    let supervision = Supervision::default();
    let control = directory.path().join("control.sock");
    let config_file = directory.path().join("config.toml");
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &control,
        Some(&config_file),
        &supervision,
        Vec::new(),
    )
    .unwrap();
    assert_eq!(supervisor.states()["fake"], "starting");
    wait_for("plugin did not start", || record.exists());
    let pid: u32 = fs::read_to_string(record.with_extension("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(supervision.plugin(pid).as_deref(), Some("fake"));
    assert_eq!(supervision.plugin(std::process::id()), None);
    assert_eq!(
        fs::read_to_string(&record).unwrap().trim(),
        format!("{}|{}", control.display(), config_file.display())
    );
    supervision.report("fake", "running").unwrap();
    assert_eq!(supervisor.states()["fake"], "running");
    drop(supervisor);
    assert_eq!(supervision.plugin(pid), None);
    assert!(!vendetta_protocol_rt::process::alive(pid));
}

#[test]
fn state_is_plain_names_of_a_plugin_that_runs_once() {
    load("[plugins.pager]\ncommand = ['pager']\nruns = 'once'\nstate = ['seen.json']\n").unwrap();
    for table in [
        "[plugins.pager]\ncommand = ['pager']\nstate = ['seen.json']\n",
        "[plugins.pager]\ncommand = ['pager']\nruns = 'once'\nstate = ['../seen.json']\n",
        "[plugins.pager]\ncommand = ['pager']\nruns = 'once'\nstate = ['.seen']\n",
        "[plugins.telegram]\nstate = ['seen.json']\n",
        "[plugins.pager]\ncommand = ['pager']\nruns = 'once'\nstate = ['a']\nowner_id = '../me'\n",
        "[plugins.pager]\ncommand = ['pager']\nruns = 'once'\nstate = ['a']\nowner_id = '.me'\n",
        "[plugins.pager]\ncommand = ['pager']\nruns = 'once'\nstate = ['a']\nowner_id = 'a'\n",
    ] {
        assert!(load(table).is_err(), "{table}");
    }
}

#[test]
fn the_owners_places_program_is_one_computers_to_run() {
    load("[plugins.places]\ncommand = ['pick']\nruns = 'once'\n").unwrap();
    load("[plugins.places]\nenabled = false\n").unwrap();
    for table in [
        "[plugins.places]\ncommand = ['pick']\n",
        "[plugins.places]\nruns = 'once'\n",
    ] {
        let refused = format!("{:#}", load(table).err().expect(table));
        assert!(refused.contains("runs = \"once\""), "{refused}");
    }
}

#[test]
fn a_plugin_that_runs_once_has_a_job_of_its_own_or_its_accounts() {
    let config = load(
        "[plugins.telegram]\nowner_id = 42\n[plugins.discord]\nowner_id = '7'\n\
             [plugins.ntfy]\n[plugins.app]\n[plugins.usage]\n[plugins.github]\n\
             [plugins.pager]\ncommand = ['pager']\nruns = 'once'\nowner_id = 'me'\n\
             [plugins.hub]\ncommand = ['hub']\nowner_id = 'me'\n",
    )
    .unwrap();
    let job = |name: &str| config[name].job(name);
    assert_eq!(job("telegram").as_deref(), Some("chat:telegram:42"));
    assert_eq!(job("discord").as_deref(), Some("chat:discord:7"));
    // Each computer delivers its own alerts while the coordinator is away.
    assert_eq!(job("ntfy"), None);
    assert_eq!(job("pager").as_deref(), Some("chat:pager:me"));
    for other in ["app", "usage", "github", "hub"] {
        assert_eq!(job(other), None, "{other}");
    }
    for (name, manifest) in SHIPPED {
        let has = Plugin::job(&crate::config::implicit(), name).is_some();
        assert_eq!(has, manifest.runs == Runs::Once, "{name}");
    }
    assert!(load("[plugins.x]\ncommand = ['x']\nruns = 'once'\nowner_id = 'a:b'\n").is_err());
}

#[test]
fn a_plugin_that_is_down_says_what_it_ended_on_until_it_starts_again() {
    let directory = tempfile::tempdir().unwrap();
    let control = directory.path().join("control.sock");
    let again = directory.path().join("again");
    // A program a plugin runs may write its file too: only the plugin's own word counts.
    let config = load(&format!(
        "[plugins.terminal-tmux]\nsocket = '{}'\n\
         [plugins.says]\ncommand = ['/bin/sh', '-c', 'printf \"$$\\\\nno such key\" > $VENDETTA_LAST_ERROR; exit 1']\n\
         [plugins.quiet]\ncommand = ['/bin/sh', '-c', 'exit 3']\n\
         [plugins.child]\ncommand = ['/bin/sh', '-c', 'printf \"1\\\\nnot mine\" > $VENDETTA_LAST_ERROR; exit 4']\n\
         [plugins.hangs]\ncommand = ['/bin/sh', '-c', 'test -e {again} && exec sleep 600; exit 5']\n",
        directory.path().join("tmux.sock").display(),
        again = again.display(),
    ))
    .unwrap();
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &control,
        None,
        &Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    let why = |name: &str| supervisor.reasons().remove(name);
    for (name, reason) in [
        ("says", "no such key"),
        ("quiet", "it ended with exit status: 3"),
        ("child", "it ended with exit status: 4"),
        ("hangs", "it ended with exit status: 5"),
    ] {
        wait_for(name, || why(name).as_deref() == Some(reason));
    }
    // Up but not ready, it is down for another reason, which nobody knows.
    fs::write(&again, "").unwrap();
    supervisor.restart(&["hangs".to_owned()]);
    wait_for("it still says why it ended before", || {
        supervisor.states()["hangs"] == "starting" && why("hangs").is_none()
    });
}

#[test]
fn an_on_demand_plugin_runs_from_an_ask_until_it_goes_unasked() {
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_IDLE_MS", "400") };
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let config = load(&format!(
        "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.harness-agy]\n\
             command = ['/bin/sh', '-c', 'echo run >> {}; exec sleep 600']\n",
        directory.path().join("tmux.sock").display(),
        runs.display()
    ))
    .unwrap();
    assert!(config["harness-agy"].manifest("harness-agy").on_demand);
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &directory.path().join("control.sock"),
        None,
        &Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
    let state = || supervisor.states()["harness-agy"].clone();
    wait_for("it started unasked", || state() == "standby");
    assert_eq!(count(), 0);
    demand("harness-agy");
    wait_for("an ask did not start it", || count() == 1);
    // Asked again while it runs, it keeps running.
    for _ in 0..4 {
        // sleep-ok: asks spread past the idle time must keep it running.
        thread::sleep(Duration::from_millis(150));
        demand("harness-agy");
    }
    assert_eq!(count(), 1);
    assert_ne!(state(), "standby");
    wait_for("it kept running unasked", || state() == "standby");
    demand("harness-agy");
    wait_for("a later ask did not start it again", || count() == 2);
}

#[test]
fn a_held_plugin_starts_again_until_released() {
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_IDLE_MS", "100") };
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    // Its first run ends at once, as one the worker refused.
    let config = load(&format!(
        "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.harness-agy]\n\
             command = ['/bin/sh', '-c', 'echo run >> {runs}; \
             [ $(wc -l < {runs}) -gt 1 ] && exec sleep 600']\n",
        directory.path().join("tmux.sock").display(),
        runs = runs.display()
    ))
    .unwrap();
    hold(["harness-agy".to_owned()].into());
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &directory.path().join("control.sock"),
        None,
        &Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
    let state = || supervisor.states()["harness-agy"].clone();
    wait_for("it was not started again", || count() == 2);
    // sleep-ok: well past the idle time, a held one must still run.
    thread::sleep(Duration::from_millis(400));
    assert_ne!(state(), "standby");
    // Restarted by name, at once.
    supervisor.restart(&["harness-agy".to_owned()]);
    wait_for("it was not restarted", || count() == 3);
    release("harness-agy");
    wait_for("it kept running once released", || state() == "standby");
}

#[test]
fn vendettas_own_held_plugin_gets_longer_to_declare_each_time_and_anothers_is_left_be() {
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_DECLARES_MS", "100") };
    unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_IDLE_MS", "200") };
    let directory = tempfile::tempdir().unwrap();
    let at = |name: &str| directory.path().join(name);
    // agy's takes longer to declare than the first limits, as on a slow machine.
    let config = load(&format!(
        "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.harness-agy]\n\
             command = ['/bin/sh', '-c', 'echo run >> {}; sleep 0.3; echo > {}; exec sleep 600']\n\
             [plugins.harness-mine]\nharness = true\n\
             command = ['/bin/sh', '-c', 'echo run >> {}; exec sleep 600']\n",
        at("tmux.sock").display(),
        at("agy").display(),
        at("declared").display(),
        at("mine").display()
    ))
    .unwrap();
    hold(["harness-agy".to_owned(), "harness-mine".to_owned()].into());
    let _supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &at("control.sock"),
        None,
        &Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    let count = |name: &str| fs::read_to_string(at(name)).map_or(0, |text| text.lines().count());
    wait_for("it never got long enough", || at("declared").exists());
    assert!(count("agy") > 1, "it was not started again");
    assert_eq!(count("mine"), 1);
}

#[test]
fn a_harness_whose_program_the_config_names_runs_without_a_table() {
    let mut plugins = load("[plugins.harness-agy]\nenabled = false\n").unwrap();
    with_harnesses(&mut plugins, ["codex", "agy", "nobody"].into_iter());
    assert!(plugins["harness-codex"].enabled);
    // Turned off, it stays off; an id no shipped harness has adds nothing.
    assert_eq!(harness_plugins_off(&plugins), ["harness-agy"]);
    assert_eq!(plugins.len(), 2);
}

/// Grants a test decides: how long the job is left, and how long its process may take to end.
#[derive(Default)]
struct Decided {
    left: Mutex<Option<Duration>>,
    to_end: Mutex<Duration>,
    running: AtomicBool,
    failed: Mutex<Vec<Duration>>,
    alone: AtomicBool,
}

impl Grants for Decided {
    fn placed(&self, _: &str) -> bool {
        true
    }
    fn left(&self, job: &str) -> Option<Duration> {
        assert_eq!(job, "fake");
        *self.left.lock().unwrap()
    }
    fn starts(&self, job: &str) -> bool {
        self.left(job).is_some() && !self.running.swap(true, Ordering::AcqRel)
    }
    fn ended(&self, _: &str) {
        assert!(self.running.swap(false, Ordering::AcqRel));
    }
    fn to_end(&self, _: &str) -> Duration {
        *self.to_end.lock().unwrap()
    }
    fn failed(&self, _: &str, span: Duration) -> bool {
        self.failed.lock().unwrap().push(span);
        !self.alone.load(Ordering::Acquire)
    }
}

fn once(directory: &Path, script: &str) -> Plugins {
    let mut config = supervised_config(directory, script);
    config.get_mut("fake").unwrap().runs = Runs::Once;
    config
}

fn under(config: &Plugins, directory: &Path, grants: &Arc<Decided>) -> Supervisor {
    Supervisor::start(
        config,
        &toml::Table::new(),
        &directory.join("control.sock"),
        None,
        &Supervision::default().with_grants(grants.clone()),
        Vec::new(),
    )
    .unwrap()
}

#[test]
fn each_half_of_speech_set_up_alone_has_a_job_of_its_own() {
    let job = |text: &str| {
        let plugins = parse_plugins(text).unwrap();
        plugins["speech"].job("speech").unwrap()
    };
    let transcription = "[plugins.speech.transcription]\nprovider = \"chatgpt\"\n";
    let narration = "[plugins.speech.narration]\nprovider = \"elevenlabs\"\n";
    assert_eq!(job(transcription), "chat:speech:transcription");
    assert_eq!(job(narration), "chat:speech:narration");
    assert_eq!(job(&format!("{transcription}{narration}")), "speech");
    assert_eq!(job("[plugins.speech]\n"), "speech");
    for job in [job(transcription), job(narration)] {
        assert_eq!(
            vendetta_protocol::rpc::coordinator::job_plugin(&job),
            Some("speech")
        );
    }
}

#[test]
fn a_plugin_that_runs_once_runs_only_while_it_is_granted() {
    let directory = tempfile::tempdir().unwrap();
    let pid = directory.path().join("pid");
    // It ignores SIGTERM and the end of its input.
    let config = once(
        directory.path(),
        &format!(
            "trap \"\" TERM; echo $$ > {}; while :; do sleep 0.05; done",
            pid.display()
        ),
    );
    let grants = Arc::new(Decided::default());
    let supervisor = under(&config, directory.path(), &grants);
    let allow = |left: Option<Duration>| {
        *grants.left.lock().unwrap() = left;
        ring(&["fake".to_owned()].into());
    };
    wait_for("it did not wait for its grant", || {
        supervisor.states()["fake"] == "standby"
    });
    assert!(!pid.exists());
    *grants.to_end.lock().unwrap() = Duration::MAX;
    allow(Some(Duration::from_secs(50)));
    let started = || fs::read_to_string(&pid).ok()?.trim().parse::<u32>().ok();
    wait_for("it did not start with its grant", || started().is_some());
    let first = started().unwrap();
    assert!(grants.running.load(Ordering::Acquire));
    // Its grant over, it is told to end, and is dead once it may take no longer.
    allow(None);
    *grants.to_end.lock().unwrap() = Duration::ZERO;
    wait_for("it outlived its grant", || {
        supervisor.states()["fake"] == "standby"
    });
    assert!(!vendetta_protocol_rt::process::alive(first));
    assert!(!grants.running.load(Ordering::Acquire));
    // One that has not ended keeps another of the job from starting.
    grants.running.store(true, Ordering::Release);
    fs::remove_file(&pid).unwrap();
    allow(Some(Duration::MAX));
    // sleep-ok: nothing may start for as long as the other runs.
    thread::sleep(Duration::from_millis(300));
    assert!(!pid.exists());
    grants.running.store(false, Ordering::Release);
    wait_for("it did not start again", || started().is_some());
}

#[test]
fn a_plugin_that_fails_three_times_is_left_to_another_computer_unless_this_one_is_alone() {
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_JOB_BACKOFF_MS", "60000") };
    unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_RESTART_MS", "20") };
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let config = once(
        directory.path(),
        &format!("echo run >> {}; exit 1", runs.display()),
    );
    let grants = Arc::new(Decided::default());
    *grants.left.lock().unwrap() = Some(Duration::MAX);
    let supervisor = under(&config, directory.path(), &grants);
    let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
    wait_for("it was not given up", || {
        !grants.failed.lock().unwrap().is_empty()
    });
    assert_eq!(count(), 3);
    // Asked to start again, it is wanted at once.
    grants.alone.store(true, Ordering::Release);
    supervisor.restart(&["fake".to_owned()]);
    wait_for("alone, it was not tried a fourth time in a row", || {
        count() >= 7
    });
    assert!(grants.failed.lock().unwrap().contains(&Duration::ZERO));
}

#[test]
fn a_plugin_run_elsewhere_waits_in_standby_until_it_runs_here() {
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let config = supervised_config(
        directory.path(),
        &format!("echo run >> {}; exec sleep 600", runs.display()),
    );
    let elsewhere = Arc::new(AtomicBool::new(true));
    let supervision = Supervision::default().with_elsewhere(&["fake"], {
        let elsewhere = elsewhere.clone();
        Arc::new(move |_: &str| elsewhere.load(Ordering::Acquire))
    });
    assert!(supervision.runs_here("other") && !supervision.may_run_elsewhere("other"));
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &directory.path().join("control.sock"),
        None,
        &supervision,
        Vec::new(),
    )
    .unwrap();
    let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
    wait_for("it did not wait in standby", || {
        supervisor.states()["fake"] == "standby"
    });
    assert_eq!(count(), 0);
    elsewhere.store(false, Ordering::Release);
    wait_for("it did not start here", || count() == 1);
    elsewhere.store(true, Ordering::Release);
    wait_for("it did not stop once run elsewhere", || {
        supervisor.states()["fake"] == "standby"
    });
}

#[test]
fn an_exited_plugin_is_unavailable_and_restarts_with_backoff() {
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let config = supervised_config(directory.path(), &format!("echo run >> {}", runs.display()));
    let supervision = Supervision::default();
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &directory.path().join("control.sock"),
        None,
        &supervision,
        Vec::new(),
    )
    .unwrap();
    let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
    wait_for("plugin did not start", || count() >= 1);
    wait_for("plugin was not reported unavailable", || {
        supervisor.states()["fake"] == "unavailable"
    });
    // The first restart waits about a second; it is not immediate.
    assert_eq!(count(), 1);
    wait_for("plugin was not restarted", || count() >= 2);
}

#[test]
fn a_plugin_that_cannot_be_executed_never_registers() {
    let directory = tempfile::tempdir().unwrap();
    let config = load(&format!(
        "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.fake]\ncommand = ['{}']\n",
        directory.path().join("tmux.sock").display(),
        directory.path().join("missing-plugin").display()
    ))
    .unwrap();
    let supervision = Supervision::default();
    let supervisor = Supervisor::start(
        &config,
        &toml::Table::new(),
        &directory.path().join("control.sock"),
        None,
        &supervision,
        Vec::new(),
    )
    .unwrap();
    wait_for("failure was not reported", || {
        supervisor.states()["fake"] == "unavailable"
    });
    assert_eq!(supervision.health("fake"), None);
}

#[test]
fn a_reload_starts_stops_and_restarts_only_the_plugins_it_changed() {
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let source = |plugin: &str, enabled: bool, setting: u32| {
        format!(
            "[plugins.{plugin}]\ncommand = ['/bin/sh', '-c', 'echo $0 >> {}; cat >/dev/null', '{plugin}']\n\
                 enabled = {enabled}\nsetting = {setting}\n",
            runs.display()
        )
    };
    // The plugins that run with no table stay out of it.
    let off = "[plugins.tools]\nenabled = false\n[plugins.library]\nenabled = false\n\
               [plugins.local-secrets]\nenabled = false\n";
    let parsed = |text: &str| {
        let text = format!("{off}{text}");
        (load(&text).unwrap(), text.parse::<toml::Table>().unwrap())
    };
    let count = |plugin: &str| {
        fs::read_to_string(&runs)
            .unwrap_or_default()
            .lines()
            .filter(|line| *line == plugin)
            .count()
    };
    let (config, raw) = parsed(&(source("one", true, 1) + &source("two", true, 1)));
    let supervision = Supervision::default();
    let mut supervisor = Supervisor::start(
        &config,
        &raw,
        &directory.path().join("control.sock"),
        None,
        &supervision,
        Vec::new(),
    )
    .unwrap();
    wait_for("plugins did not start", || {
        count("one") == 1 && count("two") == 1
    });

    // The same file again changes nothing.
    let (changes, errors) = supervisor.apply(&config, &raw, false);
    assert_eq!(changes, Changes::default());
    assert!(errors.is_empty());

    // One plugin's table changed: only it restarts.
    let (config, raw) = parsed(&(source("one", true, 2) + &source("two", true, 1)));
    let (changes, _) = supervisor.apply(&config, &raw, false);
    assert_eq!(changes.restarted, ["one"]);
    assert!(changes.started.is_empty() && changes.stopped.is_empty());
    wait_for("plugin one did not restart", || count("one") == 2);
    // sleep-ok: a window in which the unchanged plugin must not restart.
    thread::sleep(Duration::from_millis(300));
    assert_eq!(count("two"), 1);

    // Turned off: it stops; turned on again: it starts.
    let (config, raw) = parsed(&(source("one", false, 2) + &source("two", true, 1)));
    let (changes, _) = supervisor.apply(&config, &raw, false);
    assert_eq!(changes.stopped, ["one"]);
    assert!(!supervisor.states().contains_key("one"));
    let (config, raw) = parsed(&(source("one", true, 2) + &source("two", true, 1)));
    let (changes, _) = supervisor.apply(&config, &raw, false);
    assert_eq!(changes.started, ["one"]);
    wait_for("plugin one did not start again", || count("one") == 3);

    // A section every plugin reads restarts them all.
    let (changes, _) = supervisor.apply(&config, &raw, true);
    assert_eq!(changes.restarted, ["one", "two"]);
    wait_for("plugins did not restart", || {
        count("one") == 4 && count("two") == 2
    });
}

#[test]
fn a_plugin_changed_while_it_waits_to_restart_runs_the_new_table() {
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let source = |script: &str| {
        format!(
            "[plugins.one]\ncommand = ['/bin/sh', '-c', '{script}']\n",
            script = script.replace("RUNS", &runs.display().to_string())
        )
    };
    let parsed = |text: &str| (load(text).unwrap(), text.parse::<toml::Table>().unwrap());
    let count = |word: &str| {
        fs::read_to_string(&runs)
            .unwrap_or_default()
            .lines()
            .filter(|line| *line == word)
            .count()
    };
    // It exits at once, so it waits out its backoff between runs.
    let (config, raw) = parsed(&source("echo old >> RUNS"));
    let supervision = Supervision::default();
    let mut supervisor = Supervisor::start(
        &config,
        &raw,
        &directory.path().join("control.sock"),
        None,
        &supervision,
        Vec::new(),
    )
    .unwrap();
    wait_for("plugin did not start", || count("old") >= 1);
    let (config, raw) = parsed(&source("echo new >> RUNS; cat >/dev/null"));
    assert_eq!(supervisor.apply(&config, &raw, false).0.restarted, ["one"]);
    wait_for("the new table did not run", || count("new") == 1);
    // The restart it was asked for ended no run of the new table.
    // sleep-ok: a window past the 1 s backoff the old run waited out, in which no second run may start.
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(count("new"), 1);
    assert_eq!(supervisor.states()["one"], "starting");
}

#[test]
fn a_plugins_table_is_known_from_its_start_to_its_end() {
    let directory = tempfile::tempdir().unwrap();
    let (runs, go) = (directory.path().join("runs"), directory.path().join("go"));
    // It ends only once told, however it is stopped.
    let script = format!(
        "trap \"\" TERM; echo run >> {}; until [ -e {} ]; do sleep 0.05; done",
        runs.display(),
        go.display()
    );
    let parsed = |setting: u32| {
        let text = format!(
            "[plugins.one]\ncommand = ['/bin/sh', '-c', '{script}']\nsetting = {setting}\n"
        );
        (load(&text).unwrap(), text.parse::<toml::Table>().unwrap())
    };
    let settings = || -> Vec<i64> {
        let tables = crate::started::tables("one");
        let setting = |table: &toml::Value| table["setting"].as_integer().unwrap();
        (tables
            .iter()
            .map(|table| setting((**table).as_ref().unwrap())))
        .collect()
    };
    let (config, raw) = parsed(1);
    let mut supervisor = Supervisor::start(
        &config,
        &raw,
        &directory.path().join("control.sock"),
        None,
        &Supervision::default(),
        Vec::new(),
    )
    .unwrap();
    wait_for("plugin did not start", || runs.exists());
    assert_eq!(settings(), [1]);

    // Changed: the old process still runs, the new one is next.
    let (config, raw) = parsed(2);
    supervisor.apply(&config, &raw, false);
    assert_eq!(settings(), [1, 2]);
    fs::write(&go, "").unwrap();
    wait_for("the old table was kept", || settings() == [2]);

    drop(supervisor);
    assert!(settings().is_empty());
}

/// The programs a plugin's table sets come from the table it is started with, on a restart
/// too, not from what the file says by then.
#[test]
fn a_plugin_is_given_the_programs_of_the_table_it_starts_with() {
    use vendetta_protocol_rt::plugin_programs::{PROGRAMS_ENV, Programs};
    let directory = tempfile::tempdir().unwrap();
    let (given, file) = (
        directory.path().join("given"),
        directory.path().join("config.toml"),
    );
    let plugin = |name: &str, setting: &str| {
        let script = format!("echo \"${PROGRAMS_ENV}\" >> {}; exit 1", given.display());
        format!("[plugins.{name}]\ncommand = ['/bin/sh', '-c', '{script}']\n{setting}")
    };
    let start = |text: &str| {
        // The file names another by the time it starts.
        fs::write(&file, plugin("one", "pass_cli = '/opt/other'\n")).unwrap();
        let _ = fs::remove_file(&given);
        let supervisor = Supervisor::start(
            &load(text).unwrap(),
            &text.parse::<toml::Table>().unwrap(),
            &directory.path().join("control.sock"),
            Some(&file),
            &Supervision::default(),
            Vec::new(),
        )
        .unwrap();
        let lines = || fs::read_to_string(&given).unwrap_or_default();
        wait_for("plugin did not restart", || lines().lines().count() > 1);
        drop(supervisor);
        lines()
            .lines()
            .map(|line| Programs::parse(line).unwrap())
            .collect::<Vec<_>>()
    };
    for programs in start(&plugin("one", "")) {
        assert_eq!(programs, Programs::default());
    }
    for programs in start(&plugin("one", "pass_cli = '/opt/own'\n")) {
        assert_eq!(programs.get("pass_cli"), Some("/opt/own"));
        assert_eq!(programs.get("systemd_creds"), None);
    }
}

#[test]
fn a_replaced_executable_keeps_its_directory() {
    assert!(sibling("vendetta-app").unwrap().is_absolute());
}

#[test]
fn a_grant_that_runs_out_right_after_the_look_ends_the_plugin_at_once() {
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    // The first look still finds the grant, which runs out as it returns.
    let ran_out = std::cell::Cell::new(None::<Instant>);
    let told = std::cell::Cell::new(None::<Duration>);
    crate::supervisor::wait(
        child,
        stdin,
        None,
        &Bell::new(),
        || match ran_out.get() {
            None => Duration::from_millis(10),
            Some(_) => Duration::from_secs(1),
        },
        || match ran_out.get() {
            None => {
                ran_out.set(Some(Instant::now()));
                false
            }
            Some(at) => {
                told.set(Some(at.elapsed()));
                true
            }
        },
        || None,
        || crate::SHUTDOWN,
    );
    let told = told.get().unwrap();
    assert!(told < Duration::from_millis(500), "told after {told:?}");
}
