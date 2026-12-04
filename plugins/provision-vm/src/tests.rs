use super::*;
use std::os::unix::fs::PermissionsExt;
use vendetta_provision::Description;

fn settings(dir: &Path) -> Value {
    json!({"dir": dir.display().to_string(), "budget": "12G", "min_free": "1G"})
}

/// A stand-in `virsh`: records each argv in `calls`, answers `domstate`
/// from `state` (no file: no such domain), and `list --all` from it too.
fn stand_in(dir: &Path, name: &str) -> PathBuf {
    let script = dir.join("virsh");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{calls}'
shift 2
case "$1" in
  domstate)
    if [ -f '{state}' ]; then cat '{state}'; else echo "error: failed to get domain '$2'" >&2; exit 1; fi ;;
  list)
    printf ' Id   Name   State\n--------------------\n'
    if [ -f '{state}' ]; then printf ' 1    {name}   %s\n' "$(cat '{state}')"; fi ;;
  destroy|undefine|autostart) exit 0 ;;
  *) echo "unexpected $1" >&2; exit 1 ;;
esac
"#,
            calls = dir.join("calls").display(),
            state = dir.join("state").display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn vms(dir: &Path) -> Vms {
    Vms::new(Some(&settings(&dir.join("vms"))), Duration::from_secs(30)).unwrap()
}

fn record(role: Role, volumes: &[&str]) -> Record {
    Record {
        role,
        image: "sha256:abc".into(),
        cpus: 2,
        memory: 2 << 30,
        disk: 20 << 30,
        volumes: volumes.iter().map(|v| v.to_string()).collect(),
        network: true,
        seed: Seed {
            name: "vendetta-groceries".into(),
            hostname: "vendetta-groceries".into(),
            token: "TOKEN".into(),
            env: vec![],
            workdir: None,
            pids: None,
            volumes: vec![],
            config: None,
            enroll: None,
        },
    }
}

#[test]
fn a_domain_boots_its_base_with_the_os_disk_first_and_disks_by_serial() {
    let root = Path::new("/vms");
    let (os, seed, console) = (
        root.join("disks/v/os.qcow2"),
        root.join("disks/v/seed.img"),
        root.join("disks/v/console.log"),
    );
    let (kernel, initrd) = (
        root.join("bases/abc/vmlinuz"),
        root.join("bases/abc/initrd.img"),
    );
    let claude = root.join("volumes/v-claude.img");
    let xml = Domain {
        name: "v",
        role: Role::Sandbox,
        memory: 2 << 30,
        cpus: 2,
        kernel: &kernel,
        initrd: &initrd,
        os: &os,
        seed: &seed,
        disks: vec![Disk {
            file: &claude,
            serial: volume::serial("v-claude"),
        }],
        network: true,
        console: &console,
    }
    .xml();
    let at = |needle: &str| {
        xml.find(needle)
            .unwrap_or_else(|| panic!("{needle} in {xml}"))
    };
    assert!(at("/vms/disks/v/os.qcow2") < at("dev='vda'"));
    assert!(at("dev='vda'") < at("/vms/disks/v/seed.img"));
    assert!(at("/vms/disks/v/seed.img") < at("dev='vdb'"));
    assert!(at("dev='vdb'") < at("<serial>seed</serial>"));
    assert!(at("<serial>seed</serial>") < at("/vms/volumes/v-claude.img"));
    assert!(at("dev='vdc'") < at(&format!("<serial>{}</serial>", volume::serial("v-claude"))));
    at("<cmdline>root=/dev/vda rw console=ttyS0 quiet</cmdline>");
    at("<backend type='passt'/>");
    at("<cid auto='yes'/>");
    at("freePageReporting='on'");
    at("<on_crash>restart</on_crash>");
    if std::env::consts::ARCH == "x86_64" {
        at("<panic model='isa'/>");
    }
    at("<memory unit='b'>2147483648</memory>");
    // Nothing of this host's but the VM folder.
    let paths = xml
        .split(['\'', '<', '>', ' ', '='])
        .filter(|part| part.starts_with('/') && part[1..].contains('/'));
    for path in paths {
        assert!(
            path.starts_with("/vms/") || path == "/dev/urandom" || path == "/dev/vda",
            "{path} in {xml}"
        );
    }
    assert_eq!(domain::role(&xml), Some(Role::Sandbox));
}

#[test]
fn a_throwaway_domain_has_no_network_and_is_never_restarted() {
    let path = Path::new("/vms/x");
    let xml = Domain {
        name: "once",
        role: Role::Once,
        memory: 1 << 30,
        cpus: 1,
        kernel: path,
        initrd: path,
        os: path,
        seed: path,
        disks: vec![],
        network: false,
        console: path,
    }
    .xml();
    assert!(!xml.contains("<interface"));
    assert!(xml.contains("<on_crash>destroy</on_crash>"));
    assert_eq!(domain::role(&xml), Some(Role::Once));
}

#[test]
fn names_are_escaped_and_targets_run_past_z() {
    assert_eq!(domain::target(0), "vda");
    assert_eq!(domain::target(25), "vdz");
    assert_eq!(domain::target(26), "vdaa");
    let path = Path::new("/vms/it's & <odd>");
    let xml = Domain {
        name: "n",
        role: Role::Host,
        memory: 1,
        cpus: 0,
        kernel: path,
        initrd: path,
        os: path,
        seed: path,
        disks: vec![],
        network: true,
        console: path,
    }
    .xml();
    assert!(xml.contains("/vms/it&apos;s &amp; &lt;odd&gt;"));
    assert!(xml.contains("<vcpu>1</vcpu>"));
}

#[test]
fn the_cid_is_read_back_from_the_live_domain() {
    let live = r#"<domain type="kvm" id="3">
  <metadata>
    <vendetta:vm xmlns:vendetta="https://vendetta.sh/xmlns/vm/1" role="host"/>
  </metadata>
  <devices>
    <vsock model="virtio">
      <cid auto="yes" address="7"/>
      <alias name="vsock0"/>
    </vsock>
  </devices>
</domain>"#;
    assert_eq!(domain::cid(live), Some(7));
    assert_eq!(domain::role(live), Some(Role::Host));
    let off = "<domain><devices><vsock model='virtio'><cid auto='yes'/></vsock></devices></domain>";
    assert_eq!(domain::cid(off), None);
    assert_eq!(domain::role("<domain/>"), None);
}

#[test]
fn virsh_tables_and_stats_read_as_states_and_figures() {
    let list = " Id   Name                 State\n------------------------------------\n \
                3    vendetta-groceries   running\n -    lab                  shut off\n \
                -    other                paused\n\n";
    let states = virsh::parse_list(list);
    assert_eq!(states["vendetta-groceries"], Status::Running);
    assert_eq!(states["lab"], Status::Stopped);
    assert_eq!(states["other"], Status::Busy);
    assert_eq!(states.len(), 3);
    assert_eq!(virsh::status("in shutdown"), Status::Busy);
    let stats = "Domain: 'a'\n  cpu.time=1500000000\n  cpu.user=1\n  balloon.rss=2048\n\n\
                 Domain: 'b'\n  cpu.time=7\n";
    let stats = virsh::parse_domstats(stats);
    assert_eq!(stats["a"].cpu_time, Some(1_500_000_000));
    assert_eq!(stats["a"].rss, Some(2 << 20));
    assert_eq!(stats["b"].rss, None);
}

#[test]
fn exec_arguments_read_back_and_end_with_each_terminal_variable() {
    let args = exec::Args {
        name: "vendetta-groceries".into(),
        dir: "/vms".into(),
        connect: "qemu:///session".into(),
        user: Some("agent".into()),
        workdir: Some("/work".into()),
        env: vec![("VENDETTA_PANE".into(), "x=1".into())],
        tty: true,
        command: vec!["bash".into(), "-l".into()],
    };
    let argv = args.argv();
    assert_eq!(argv[0], "exec");
    assert!(argv.contains(&"vendetta-groceries".into()));
    assert!(argv.iter().any(|a| a.ends_with("VENDETTA_PANE=x=1")));
    assert_eq!(exec::Args::parse(&argv[1..]).unwrap(), args);
    let hello = args.hello("TOKEN");
    assert_eq!(hello.tty.unwrap().env, args.env);
    assert!(hello.env.is_empty());
    let plain = exec::Args::parse(&strings(&[
        "n",
        "--dir",
        "/v",
        "--connect",
        "u",
        "--env",
        "A=1",
        "--",
        "sh",
        "-c",
        "--tty",
    ]))
    .unwrap();
    assert!(!plain.tty);
    assert_eq!(plain.command, strings(&["sh", "-c", "--tty"]));
    assert_eq!(plain.hello("t").env, vec![("A".into(), "1".into())]);
    for bad in [
        &["n", "--dir", "/v", "--connect", "u"][..],
        &["n", "--dir", "/v", "--connect", "u", "--"],
        &["n", "--connect", "u", "--", "true"],
        &[
            "n",
            "--dir",
            "/v",
            "--connect",
            "u",
            "--env",
            "A",
            "--",
            "true",
        ],
        &["--dir", "/v", "--connect", "u", "--", "true"],
    ] {
        assert!(exec::Args::parse(&strings(bad)).is_err(), "{bad:?}");
    }
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

#[test]
fn images_never_leave_this_host() {
    let dir = tempfile::tempdir().unwrap();
    let vms = vms(dir.path());
    for request in [
        Request::SaveCommand {
            reference: "x".into(),
        },
        Request::LoadCommand,
    ] {
        let error = vms.call(request).unwrap_err().to_string();
        assert!(error.starts_with(NOT_SUPPORTED), "{error}");
    }
    assert_eq!(
        vms.call(Request::Endpoint).unwrap(),
        json!({"socket": null})
    );
    let description: Description =
        serde_json::from_value(vms.call(Request::Describe).unwrap()).unwrap();
    assert!(description.no_binds);
    assert_eq!(description.os, "linux");
    assert!(description.vm.is_some());
}

#[test]
fn a_sandbox_with_binds_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let error = vms(dir.path())
        .call(Request::Create {
            spec: Spec {
                name: "vendetta-x".into(),
                image: "img".into(),
                binds: vec![vendetta_provision::Bind {
                    source: "/home".into(),
                    path: "/home".into(),
                    read_only: true,
                }],
                ..Spec::default()
            },
        })
        .unwrap_err()
        .to_string();
    assert!(error.starts_with(NOT_SUPPORTED), "{error}");
}

#[test]
fn exec_command_reaches_the_guest_through_this_program() {
    let dir = tempfile::tempdir().unwrap();
    let vms = vms(dir.path());
    let argv: Argv = serde_json::from_value(
        vms.call(Request::ExecCommand {
            name: "vendetta-groceries".into(),
            user: None,
            workdir: Some("/work".into()),
            command: strings(&["vendetta", "sandbox-report"]),
            terminal: None,
        })
        .unwrap(),
    )
    .unwrap();
    let args = exec::Args::parse(&argv.argv[2..]).unwrap();
    assert_eq!(argv.argv[1], "exec");
    assert_eq!(args.user.as_deref(), Some(IMAGE_USER));
    assert_eq!(args.dir, dir.path().join("vms"));
    assert_eq!(args.connect, "qemu:///session");
    assert_eq!(args.command, strings(&["vendetta", "sandbox-report"]));
    assert!(!args.tty);
}

#[test]
fn calls_on_vms_of_another_role_or_none_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let program = stand_in(dir.path(), "lab");
    // SAFETY: each test is its own process under nextest.
    unsafe { std::env::set_var(virsh::TEST_VMM, &program) };
    let vms = vms(dir.path());
    record(Role::Host, &[]).write(&vms.layout, "lab").unwrap();
    let start = vms.call(Request::Start { name: "lab".into() });
    assert!(start.unwrap_err().to_string().contains("No sandbox lab"));
    let remove = vms.call(Request::Remove {
        name: "lab".into(),
        force: true,
    });
    assert!(remove.unwrap_err().to_string().contains("not a sandbox"));
    let stop = vms.host(HostRequest::Stop {
        name: "nothing".into(),
    });
    assert!(stop.unwrap_err().to_string().contains("No host nothing"));
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn a_running_sandbox_is_removed_only_by_force() {
    let dir = tempfile::tempdir().unwrap();
    let program = stand_in(dir.path(), "vendetta-groceries");
    unsafe { std::env::set_var(virsh::TEST_VMM, &program) };
    std::fs::write(dir.path().join("state"), "running\n").unwrap();
    let vms = vms(dir.path());
    let error = vms
        .call(Request::Remove {
            name: "vendetta-groceries".into(),
            force: false,
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("is running"), "{error}");
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(calls, "-c qemu:///session domstate vendetta-groceries\n");
}

#[test]
fn volumes_in_use_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let vms = vms(dir.path());
    record(Role::Sandbox, &["vendetta-groceries-claude"])
        .write(&vms.layout, "vendetta-groceries")
        .unwrap();
    let error = vms
        .call(Request::VolumeRemove {
            name: "vendetta-groceries-claude".into(),
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("in use by vendetta-groceries"), "{error}");
}

#[test]
fn records_never_keep_the_enrollment_and_are_private() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path());
    let mut host = record(Role::Host, &[]);
    host.seed.enroll = Some(vendetta_provision::host::Enroll {
        url: "https://coordinator.example".into(),
        code: "SECRETCODE".into(),
        worker_name: "lab".into(),
        tags: vec![],
    });
    host.write(&layout, "lab").unwrap();
    let path = Record::path(&layout, "lab");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("SECRETCODE"));
    use std::os::unix::fs::MetadataExt;
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    let read = Record::read(&layout, "lab").unwrap().unwrap();
    assert_eq!(read.seed.enroll, None);
    assert_eq!(read.token(), "TOKEN");
    assert_eq!(record::names(&layout).unwrap(), vec!["lab".to_owned()]);
    assert_eq!(Record::read(&layout, "none").unwrap(), None);
}

#[test]
fn names_are_checked_before_anything_is_made() {
    for good in ["vendetta-groceries", "lab", "vendetta.nora.x", "a_b"] {
        valid_name(good).unwrap();
    }
    for bad in ["", "-x", ".x", "a/b", "a b", &"x".repeat(64)] {
        assert!(valid_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_restart_unit_connects_to_the_session_at_login() {
    let text = setup::unit("/usr/bin/virsh", "qemu:///session");
    assert!(text.contains("ExecStart=/usr/bin/virsh -c qemu:///session list --autostart"));
    assert!(text.contains("WantedBy=default.target"));
}

#[test]
fn builds_are_the_guest_stage() {
    let dir = tempfile::tempdir().unwrap();
    let Ok(answer) = vms(dir.path()).call(Request::BuildCommand {
        tag: "t".into(),
        context: "/ctx".into(),
        args: vec![],
    }) else {
        return; // no Podman here
    };
    let argv: Argv = serde_json::from_value(answer).unwrap();
    let build = argv.argv.iter().position(|a| a == "build").unwrap();
    assert_eq!(argv.argv[build + 1..build + 3], ["--target", "guest"]);
    assert_eq!(argv.argv.last().unwrap(), "/ctx");
}

#[test]
fn host_builds_are_the_host_stage() {
    let dir = tempfile::tempdir().unwrap();
    let Ok(answer) = vms(dir.path()).host(HostRequest::BuildCommand {
        tag: "t".into(),
        context: "/ctx".into(),
        args: vec![],
    }) else {
        return; // no Podman here
    };
    let argv: Argv = serde_json::from_value(answer).unwrap();
    let build = argv.argv.iter().position(|a| a == "build").unwrap();
    assert_eq!(argv.argv[build + 1..build + 3], ["--target", "host"]);
    assert_eq!(argv.argv.last().unwrap(), "/ctx");
}

#[test]
fn an_empty_command_is_a_login_shell() {
    let dir = tempfile::tempdir().unwrap();
    let args = vms(dir.path()).exec_args("lab", Some("root"), None, None, &[]);
    assert_eq!(args.command, strings(&["bash", "-l"]));
}
