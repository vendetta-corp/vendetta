//! Unit tests for people planning, units, ports, and names.

use super::ops::removal_lines;
use super::plan::{Plan, RESTART_DROP_IN, Seen, Status, Step, choose_port, unit_texts};
use super::registry::{Instance, State};
use super::valid_name;
use crate::people::sandboxes::cli::{Losing, Loss};
use std::collections::HashSet;
use std::path::PathBuf;

/// Podman's boot unit starts people's sandboxes outside any service, so
/// its failing or stopping never kills their conmons.
#[test]
fn the_boot_unit_starts_sandboxes_in_scopes_of_their_own() {
    let units = unit_texts().unwrap();
    let (_, drop_in) = units
        .iter()
        .find(|(name, _)| name == RESTART_DROP_IN)
        .expect("the podman-restart drop-in");
    assert!(RESTART_DROP_IN.starts_with("podman-restart.service.d/"));
    let starts: Vec<&str> = drop_in
        .lines()
        .filter(|line| line.starts_with("ExecStart="))
        .collect();
    assert_eq!(starts[0], "ExecStart=", "the packaged start is replaced");
    assert!(
        starts[1].starts_with("ExecStart=/usr/bin/env -u INVOCATION_ID podman "),
        "{drop_in}"
    );
    assert!(starts[1].contains("start --all --filter should-start-on-boot=true"));
}

fn plan() -> Plan<'static> {
    Plan {
        name: "ana",
        port: 8744,
        no_pair: false,
        master: true,
        master_back: false,
        keep_state: None,
        podman: PathBuf::from("podman"),
    }
}

fn entry(state: State) -> Instance {
    Instance {
        name: "ana".into(),
        port: 8744,
        public_url: "wss://h.ts.net:8744/v1".into(),
        state,
        failed_step: None,
        created: "2026-11-11T00:00:00Z".into(),
        display_name: None,
        master: true,
    }
}

fn names(steps: &[Step]) -> Vec<&'static str> {
    steps.iter().map(|step| step.name).collect()
}

#[test]
fn adding_starts_with_the_record_and_ends_with_the_master_and_pairing() {
    let steps = plan().add(&Seen::default(), &HashSet::new());
    assert_eq!(
        names(&steps),
        [
            "record", "units", "folder", "worker", "serve", "ready", "image", "master", "pair"
        ]
    );
    let shown: Vec<String> = steps
        .iter()
        .flat_map(|step| step.cmds.iter().map(ToString::to_string))
        .collect();
    assert!(
        shown.iter().all(|line| !line.contains("sudo")),
        "nothing runs as root: {shown:?}"
    );
    assert!(shown.contains(
        &"systemctl --user enable --now vendetta-person-schedule@ana.service vendetta-person-notify@ana.service".to_owned()
    ));
    // Vendetta never runs tailscale: without the plugin nothing serves it, and
    // there is nothing to wait for.
    assert!(
        shown.iter().all(|line| !line.starts_with("tailscale")),
        "{shown:?}"
    );
    assert_eq!(
        steps
            .iter()
            .find(|step| step.name == "serve")
            .map(|step| &step.status),
        Some(&Status::Done)
    );
    assert!(shown.contains(&"vendetta person ana sandbox project add chats --new".to_owned()));
}

#[test]
fn the_master_step_is_done_only_once_the_master_is_listed() {
    let master = |seen: &Seen| {
        let steps = plan().add(seen, &HashSet::new());
        let step = steps.into_iter().find(|s| s.name == "master").unwrap();
        let shown: Vec<String> = step.cmds.iter().map(ToString::to_string).collect();
        (step.status, shown)
    };
    // Their Chats made, its Master not: only the Master is made, then waited for.
    let (status, shown) = master(&Seen {
        chats: true,
        ..Default::default()
    });
    assert_eq!(status, Status::Todo);
    assert!(
        !shown.iter().any(|line| line.contains("project add")),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|line| line.contains("agent create --project chats --cwd ")
                && line.contains("/sandboxes/chats/chats/master "))
    );
    assert!(
        shown.last().unwrap().contains("to list their Master"),
        "{shown:?}"
    );
    let (status, _) = master(&Seen {
        chats: true,
        master_agent: true,
        ..Default::default()
    });
    assert_eq!(status, Status::Done);
}

#[test]
fn without_a_master_that_step_is_done() {
    let plan = Plan {
        master: false,
        ..plan()
    };
    let steps = plan.add(&Seen::default(), &HashSet::new());
    assert_eq!(
        steps.iter().find(|s| s.name == "master").unwrap().status,
        Status::Done
    );
}

#[test]
fn an_update_makes_their_master_or_stops_it_and_keeps_its_sandbox() {
    let seen = Seen {
        entry: Some(entry(State::Ready)),
        sandboxes: vec!["chats".into()],
        chats: true,
        ..Default::default()
    };
    let master = |plan: Plan, seen: &Seen| {
        let steps = plan.update(seen, &HashSet::new());
        let step = steps.into_iter().find(|s| s.name == "master").unwrap();
        let shown: Vec<String> = step.cmds.iter().map(ToString::to_string).collect();
        (step.status, shown)
    };
    // On as it was: an update never makes a second one, listed or not.
    assert_eq!(master(plan(), &seen).0, Status::Done);
    // Back on after off: made again, as on a fresh add.
    let back = Plan {
        master_back: true,
        ..plan()
    };
    let (status, shown) = master(back, &seen);
    assert_eq!(status, Status::Todo);
    assert!(
        shown
            .iter()
            .any(|line| line.contains("agent create --project chats --cwd ")
                && line.contains("/sandboxes/chats/chats/master "))
    );
    // Off: stopped, never removed.
    let off = || Plan {
        master: false,
        ..plan()
    };
    let (status, shown) = master(off(), &seen);
    assert_eq!(status, Status::Todo);
    assert_eq!(shown, ["vendetta person ana sandbox stop chats"]);
    // Off with no Chats sandbox: nothing to stop.
    let none = Seen {
        sandboxes: Vec::new(),
        chats: false,
        ..seen
    };
    assert_eq!(master(off(), &none).0, Status::Done);
}

/// A target's copies of the shared skills are read-only, folders too.
#[test]
fn a_persons_folders_go_with_the_read_only_skill_copies_in_them() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (root, runtime) = (dir.path().join("people/ana"), dir.path().join("run"));
    let copy = root.join("targets/sandboxes/m/vendetta-tools/store/0a1b");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join("SKILL.md"), "x").unwrap();
    for (path, mode) in [(copy.join("SKILL.md"), 0o444), (copy.clone(), 0o555)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let sockets = crate::people::person::runtime(&runtime, "ana");
    std::fs::create_dir_all(&sockets).unwrap();
    super::ops::remove_folders("ana", &root, None, &runtime).unwrap();
    assert!(!root.exists() && !sockets.exists());
    // Again, as a removal that stopped halfway is run again.
    super::ops::remove_folders("ana", &root, None, &runtime).unwrap();
}

#[test]
fn removing_takes_each_sandbox_then_the_workers_then_the_folder() {
    let seen = Seen {
        entry: Some(entry(State::Ready)),
        sandboxes: vec!["chats".into(), "pinebox".into()],
        active: true,
        enabled: true,
        targets: true,
        root: true,
        ..Default::default()
    };
    let keep = Plan {
        keep_state: Some(PathBuf::from("/s/people/.removed/ana-20261111")),
        ..plan()
    };
    let steps = keep.remove(&seen, &HashSet::new());
    assert_eq!(
        names(&steps),
        [
            "removing",
            "serve",
            "sandboxes",
            "worker",
            "targets",
            "folder",
            "forget"
        ]
    );
    let sandboxes: Vec<String> = steps[2].cmds.iter().map(ToString::to_string).collect();
    assert_eq!(
        sandboxes[1],
        "podman volume export --output /s/people/.removed/ana-20261111.volumes/vendetta.ana.chats-claude.tar vendetta.ana.chats-claude"
    );
    assert!(
        sandboxes
            .contains(&"vendetta person ana sandbox remove pinebox --purge --force".to_owned())
    );
    let none = Losing::default();
    let (lines, digest) = removal_lines("ana", &entry(State::Ready), &seen, None, "1G", &none);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("vendetta.ana.pinebox"))
    );
    let (_, again) = removal_lines("ana", &entry(State::Ready), &seen, None, "2G", &none);
    assert_eq!(digest, again, "the size is not part of the plan");
}

#[test]
fn a_removals_plan_says_what_work_would_be_lost_and_what_keeps_it() {
    let seen = Seen {
        entry: Some(entry(State::Ready)),
        root: true,
        ..Default::default()
    };
    let loss = |said: &str, agreed: bool| Loss {
        said: said.into(),
        agreed: agreed.then(|| said.to_owned()),
    };
    let losing = |changes: usize, files: usize| Losing {
        kept: vec![
            loss(&format!("{changes} changes"), true),
            loss(&format!("{files} files"), false),
        ],
        gone: vec![loss("alone", true)],
    };
    let archive = PathBuf::from("/s/people/.removed/ana-20261111");
    let plan = |losing: &Losing, archive: Option<&PathBuf>| {
        let entry = entry(State::Ready);
        let archive = archive.map(PathBuf::as_path);
        let (lines, plan) = removal_lines("ana", &entry, &seen, archive, "1G", losing);
        // After its folder and workers.
        (lines[2..].to_vec(), plan)
    };
    let (lines, first) = plan(&losing(1, 1), None);
    assert_eq!(
        lines,
        [
            "1 changes",
            "1 files",
            "--keep-state keeps all of this",
            "alone"
        ]
    );
    // New work is another plan; files alone are not.
    assert_eq!(plan(&losing(1, 2), None).1, first);
    assert_ne!(plan(&losing(2, 1), None).1, first);
    // Kept, only what is not is said.
    assert_eq!(plan(&losing(1, 1), Some(&archive)).0, ["alone"]);
    assert!(plan(&Losing::default(), None).0.is_empty());
}

#[test]
fn an_image_got_is_got_though_a_later_look_fails() {
    let seen = Seen {
        entry: Some(entry(State::Ready)),
        ..Default::default()
    };
    let image = |ran: &[&'static str]| {
        let steps = plan().update(&seen, &ran.iter().copied().collect());
        steps.into_iter().find(|step| step.name == "image").unwrap()
    };
    assert_eq!(image(&[]).status, Status::Todo);
    assert_eq!(image(&["image", "restart"]).status, Status::Done);
}

#[test]
fn an_update_needs_a_ready_person() {
    let seen = Seen {
        entry: Some(entry(State::Adding)),
        ..Default::default()
    };
    let steps = plan().update(&seen, &HashSet::new());
    assert!(
        steps
            .iter()
            .all(|step| matches!(step.status, Status::Blocked(_) | Status::Done))
    );
}

#[test]
fn ports_skip_what_is_taken() {
    let taken = HashSet::from([8744, 8745]);
    assert_eq!(choose_port(None, None, &taken).unwrap(), 8746);
    assert_eq!(choose_port(None, Some(8744), &taken).unwrap(), 8744);
    assert!(choose_port(Some(8744), None, &taken).is_err());
}

#[test]
fn names_are_peoples() {
    assert!(valid_name("ana") && valid_name("bo-2"));
    assert!(!valid_name("root") && !valid_name("Ana") && !valid_name("a.b"));
}

/// Linux: a replaced program's path reads "(deleted)" there alone.
#[cfg(target_os = "linux")]
#[test]
fn once_an_install_replaced_this_program_people_get_the_installed_one() {
    let running = std::env::current_exe().unwrap();
    // Beside it, so a hard link stands in for a copy.
    let dir = tempfile::tempdir_in(running.parent().unwrap()).unwrap();
    let program = dir.path().join("vendetta-0123456789abcdef");
    std::fs::hard_link(&running, &program).unwrap();
    let out = std::process::Command::new(&program)
        .args([
            "people::members::tests::child_replaced",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("VENDETTA_TEST_REPLACED_CHILD", dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success() && dir.path().join("ran").exists(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The test above's process, whose program is replaced while it runs.
#[cfg(target_os = "linux")]
#[test]
fn child_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let Some(dir) = std::env::var_os("VENDETTA_TEST_REPLACED_CHILD") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let program = std::env::current_exe().unwrap();
    let new = dir.join("new");
    std::fs::write(&new, format!("#!/bin/sh\n: > {}/ran\n", dir.display())).unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&new, &program).unwrap();
    let start = format!("ExecStart={} person", program.display());
    let units = unit_texts().unwrap();
    assert!(units.iter().any(|(_, unit)| unit.contains(&start)));
    for (name, unit) in units {
        assert!(!unit.contains("(deleted)"), "{name}: {unit}");
    }
    super::system::System::from_environment()
        .unwrap()
        .run(&super::system::Cmd::Run {
            program: super::system::Program::Vendetta,
            args: vec!["person".into()],
            tolerate: false,
        })
        .unwrap();
}
