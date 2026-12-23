//! Tests for remote VM host validation and management helpers.

use super::*;

#[test]
fn host_names_are_hostnames() {
    for good in ["lab", "lab-2", "a"] {
        assert!(valid_name(good), "{good}");
    }
    for bad in ["", "Lab", "2lab", "lab-", "lab_2", "lab.x", &"a".repeat(64)] {
        assert!(!valid_name(bad), "{bad}");
    }
}

#[test]
fn a_host_is_refused_without_a_linked_coordinator() {
    let none = parent(None, false).unwrap_err().to_string();
    assert!(none.starts_with("host_needs_coordinator:"), "{none}");
    let down = parent(Some("abc".into()), false).unwrap_err().to_string();
    assert!(down.starts_with("host_needs_coordinator:"), "{down}");
    assert_eq!(parent(Some("abc".into()), true).unwrap(), "abc");
}

#[test]
fn a_hosts_worker_runs_agents_in_tmux_takes_claude_from_the_coordinator_and_sandboxes_in_podman_on_a_full_vm_only()
 {
    let vm = guest_config("vm", &["gpu".into()]);
    let parsed: toml::Table = toml::from_str(&vm).unwrap();
    assert_eq!(parsed["claude"]["login"].as_str(), Some("coordinator"));
    assert_eq!(parsed["worker"]["tags"][0].as_str(), Some("gpu"));
    // Its agents run in tmux's default server.
    assert!(
        parsed["plugins"]["terminal-tmux"]
            .as_table()
            .unwrap()
            .is_empty()
    );
    // The host image has Podman alone.
    assert_eq!(parsed["sandboxes"]["runtime"].as_str(), Some("podman"));
    let micro: toml::Table = toml::from_str(&guest_config("microvm", &[])).unwrap();
    assert_eq!(micro["sandboxes"]["runtime"].as_str(), Some("none"));
    assert!(micro.get("worker").is_none());
    // Both read as a worker's config.
    for text in [vm, guest_config("microvm", &[])] {
        vendetta_base::config::Config::parse(&text, std::path::Path::new("guest.toml")).unwrap();
    }
}

#[test]
fn destroy_names_the_agents_of_the_hosts_worker_only() {
    let answer = json!({"workers": [
        {"id": "w1", "name": "lab", "result": {"agents": [
            {"title": "Fix the build", "provider": "claude"},
            {"title": " ", "provider": "codex"}]}},
        {"id": "w2", "name": "mac", "result": {"agents": [{"title": "Other"}]}},
        {"id": "w3", "name": "down", "error": "timed out"},
    ]});
    assert_eq!(agent_titles(&answer, "w1"), ["Fix the build", "codex"]);
    assert!(agent_titles(&answer, "w3").is_empty());
    assert!(agent_titles(&answer, "w9").is_empty());
}

#[test]
fn a_host_lists_its_provisioners_state_and_its_workers_link() {
    let made = made::Made {
        kind: "microvm".into(),
        cpus: 2,
        memory: "2g".into(),
        disk: "20G".into(),
        tags: Vec::new(),
        worker_id: Some("w1".into()),
        created_ms: 1,
    };
    let info = HostInfo {
        status: Status::Running,
        cpus: 2,
        memory: 2 << 30,
        disk: 20 << 30,
        disk_used: 5 << 20,
        image: "sha256:x".into(),
        enrolled: true,
    };
    let workers = vec![ProvisionedWorker {
        id: "w1".into(),
        name: "lab".into(),
        linked: true,
    }];
    let listed = entry("lab", &made, Some(&info), &workers, false);
    assert_eq!((listed.state.as_str(), listed.linked), ("running", true));
    assert_eq!(listed.disk_used, 5 << 20);
    let gone = entry("lab", &made, None, &[], false);
    assert_eq!((gone.state.as_str(), gone.linked), ("missing", false));
    assert_eq!(gone.memory, 2 << 30);
    assert_eq!(
        entry("lab", &made, Some(&info), &workers, true).state,
        "busy"
    );
}

#[test]
fn a_hosts_sizes_default_to_vms_and_are_checked() {
    let vms = VmSettings::default();
    let none = vendetta_protocol::rpc::hosts::VmSize::default();
    assert_eq!(sizes(&vms, &none).unwrap(), (2, "2g".into(), "20G".into()));
    let small = vendetta_protocol::rpc::hosts::VmSize {
        disk: Some("1G".into()),
        ..Default::default()
    };
    assert!(sizes(&vms, &small).is_err());
}

/// A stand-in host provisioner: keeps each call's argv and request in `calls`, and
/// answers `create`, `destroy`, and `hosts` from the file so named (ok, and none, when
/// absent).
fn stand_in(root: &std::path::Path) -> vendetta_provision::Driver {
    use std::os::unix::fs::PermissionsExt;
    let program = root.join("vendetta-provision-stand");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nroot={root}\nread -r line\nprintf '%s | %s\\n' \"$*\" \"$line\" >> $root/calls\n\
             case \"$line\" in\n\
             *'\"method\":\"create\"'*) if [ -f $root/create ]; then cat $root/create; else echo '{{\"ok\":null}}'; fi;;\n\
             *'\"method\":\"destroy\"'*) if [ -f $root/destroy ]; then cat $root/destroy; else echo '{{\"ok\":null}}'; fi;;\n\
             *'\"method\":\"hosts\"'*) if [ -f $root/hosts ]; then cat $root/hosts; else echo '{{\"ok\":{{}}}}'; fi;;\n\
             *) echo '{{\"error\":\"unexpected\"}}';;\nesac\n",
            root = root.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    vendetta_provision::Driver {
        name: "stand".into(),
        path: program,
        program: None,
        env: Vec::new(),
        settings: None,
    }
}

fn made_vm() -> made::Made {
    made::Made {
        kind: "vm".into(),
        cpus: 2,
        memory: "2g".into(),
        disk: "20G".into(),
        tags: vec!["gpu".into()],
        worker_id: None,
        created_ms: 0,
    }
}

fn enroll(code: &str) -> Enroll {
    Enroll {
        url: "https://coordinator.example".into(),
        code: code.into(),
        worker_name: "lab".into(),
        tags: vec!["gpu".into()],
    }
}

#[test]
fn the_enrollment_code_reaches_the_create_call_alone() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let driver = stand_in(root.path());
    create_vm(
        &driver,
        &state,
        "lab",
        &made_vm(),
        "img".into(),
        enroll("CODE-1234"),
        true,
    )
    .unwrap();
    let calls = std::fs::read_to_string(root.path().join("calls")).unwrap();
    let (argv, request) = calls.trim().split_once(" | ").unwrap();
    assert_eq!(argv, "host -", "never an argument");
    assert!(request.contains("\"method\":\"create\""), "{request}");
    assert!(request.contains("CODE-1234"), "{request}");
    assert!(request.contains("\"host_loopback\":true"), "{request}");
    let record = std::fs::read_to_string(state.join("hosts/made.json")).unwrap();
    assert!(!record.contains("CODE-1234"), "{record}");
    assert!(made::read(&state).unwrap().contains_key("lab"));
}

#[test]
fn a_failed_create_keeps_no_record_and_no_code_in_its_error() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::write(root.path().join("create"), "{\"error\":\"no room\"}\n").unwrap();
    let driver = stand_in(root.path());
    let error = create_vm(
        &driver,
        &state,
        "lab",
        &made_vm(),
        "img".into(),
        enroll("CODE-1234"),
        false,
    )
    .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("no room"), "{text}");
    assert!(!text.contains("CODE-1234"), "{text}");
    assert!(made::read(&state).unwrap().is_empty());
    let calls = std::fs::read_to_string(root.path().join("calls")).unwrap();
    assert_eq!(calls.matches("CODE-1234").count(), 1, "{calls}");
}

/// What `Hosts` answers of a host there is.
const THERE: &str = r#"{"ok":{"lab":{"status":"stopped","cpus":2,"memory":1,"disk":1,"disk_used":1,"image":"x","enrolled":false}}}"#;

#[test]
fn a_host_is_forgotten_only_when_its_provisioner_says_it_has_none() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let driver = stand_in(root.path());
    let answers = |method: &str, answer: &str| {
        std::fs::write(root.path().join(method), format!("{answer}\n")).unwrap();
    };
    let kept = || made::read(&state).unwrap().contains_key("lab");
    let destroy = |made: &made::Made| {
        made::update(&state, |records| {
            records.insert("lab".into(), made.clone());
            Ok(())
        })
        .unwrap();
        destroy_vm(&driver, &state, "lab", made, &|_| ()).map_err(|error| format!("{error:#}"))
    };
    let old = made_vm();
    destroy(&old).unwrap();
    assert!(!kept());

    // Its VM went with a call whose worker ended before it could forget it.
    answers("destroy", r#"{"error":"No host lab"}"#);
    destroy(&old).unwrap();
    assert!(!kept());

    // It is there, or nobody says.
    for hosts in [THERE, r#"{"error":"no answer"}"#] {
        answers("hosts", hosts);
        assert!(destroy(&old).unwrap_err().contains("No host lab"));
        assert!(kept(), "{hosts}");
    }
    answers("create", r#"{"error":"no room"}"#);
    let image = "img".into();
    let made = create_vm(&driver, &state, "lab", &old, image, enroll("C"), false);
    assert!(format!("{:#}", made.unwrap_err()).contains("no room"));
    assert!(kept());

    // A create may go on without its worker for its time; one that joined is made.
    answers("hosts", r#"{"ok":{}}"#);
    let mut new = made::read(&state).unwrap().remove("lab").unwrap();
    assert!(new.created_ms > 0);
    let refused = destroy(&new).unwrap_err();
    assert!(refused.starts_with("host_busy: lab may still"), "{refused}");
    assert!(kept());
    new.worker_id = Some("w1".into());
    destroy(&new).unwrap();
    assert!(!kept());
}

#[test]
fn a_host_without_its_workers_id_is_found_by_name() {
    let worker = |id: &str, name: &str| ProvisionedWorker {
        id: id.into(),
        name: name.into(),
        linked: true,
    };
    let workers = [worker("w1", "other"), worker("w2", "lab")];
    let mut made = made_vm();
    let found = |made: &made::Made| worker_of("lab", made, &workers).map(|it| it.id.clone());
    assert_eq!(found(&made).as_deref(), Some("w2"));
    let listed = entry("lab", &made, None, &workers, false);
    assert_eq!(
        (listed.worker_id.as_deref(), listed.linked),
        (Some("w2"), true)
    );
    // Its own id goes before its name.
    made.worker_id = Some("w3".into());
    assert_eq!(found(&made), None);

    let state = tempfile::tempdir().unwrap();
    keep_worker(state.path(), "lab", "w2".into()).unwrap();
    assert!(made::read(state.path()).unwrap().is_empty());
}

#[test]
fn destroy_is_refused_naming_the_running_agents() {
    let refused = refuse_busy_with("lab", &["fix the build".into(), "claude".into()])
        .unwrap_err()
        .to_string();
    assert_eq!(
        refused,
        "host_busy: agents run on lab: fix the build, claude. Stop them first"
    );
    refuse_busy_with("lab", &[]).unwrap();
}

#[test]
fn a_coordinator_on_this_host_is_reached_through_the_vms_gateway() {
    let gateway = Some(std::net::Ipv4Addr::new(192, 168, 1, 1));
    // Only a coordinator on this host's loopback gives the VM a way there.
    for (url, expected, loopback) in [
        ("http://127.0.0.1:8787", "http://192.168.1.1:8787", true),
        ("http://localhost:8787/x", "http://192.168.1.1:8787/x", true),
        (
            "https://box.example.ts.net",
            "https://box.example.ts.net",
            false,
        ),
        ("http://10.0.0.5:8787", "http://10.0.0.5:8787", false),
    ] {
        assert_eq!(
            super::guest_url(url, gateway).unwrap(),
            (expected.to_owned(), loopback),
            "{url}"
        );
    }
    // passt takes the IPv4 gateway to 127.0.0.1 only.
    let six = super::guest_url("http://[::1]:8787", gateway).unwrap_err();
    assert!(six.to_string().contains("127.0.0.1"), "{six}");
    let none = super::guest_url("http://127.0.0.1:8787", None).unwrap_err();
    assert!(
        none.to_string().starts_with("host_needs_coordinator"),
        "{none}"
    );
    let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                  wlan0\t0001A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n\
                  wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
    let expected = if cfg!(target_endian = "little") {
        std::net::Ipv4Addr::new(192, 168, 1, 1)
    } else {
        std::net::Ipv4Addr::new(1, 1, 168, 192)
    };
    assert_eq!(super::default_gateway(routes), Some(expected));
    assert_eq!(
        super::default_gateway("Iface\tDestination\tGateway\n"),
        None
    );
}

#[test]
fn coordinator_loopback_matches_the_guest_url_check() {
    let mut config = vendetta_base::config::Config::default();
    assert!(!super::coordinator_loopback(&config));
    for (url, expected) in [
        ("http://127.0.0.1:8787", true),
        ("http://localhost:8787/path", true),
        ("http://127.0.0.5:8787", true),
        ("https://coordinator.example", false),
        ("http://10.0.0.5:8787", false),
        ("http://[::1]:8787", false),
    ] {
        config.coordinator =
            Some(vendetta_base::settings::coordinator::Settings { url: url.into() });
        assert_eq!(super::coordinator_loopback(&config), expected, "{url}");
    }
}

#[test]
fn a_step_shorter_than_a_poll_is_still_said() {
    use super::cli::passed_steps;
    let steps = ["image", "disks", "boot", "enroll", "linked"];
    assert_eq!(passed_steps(&steps, None, Some("image")), ["image"]);
    assert_eq!(
        passed_steps(&steps, Some("disks"), Some("enroll")),
        ["boot", "enroll"]
    );
    assert_eq!(
        passed_steps(&steps, None, Some("disks")),
        ["image", "disks"]
    );
    assert_eq!(
        passed_steps(&steps, Some("enroll"), Some("other")),
        ["other"]
    );
    assert!(passed_steps(&steps, Some("enroll"), None).is_empty());
}
