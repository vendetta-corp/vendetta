//! Tests for the Cloud Hypervisor microVM sandbox provisioner.

use crate::{
    CloudHypervisor, Tools,
    cli::Exec,
    machine::{self, Disk, Kind, Machine},
    systemd::{self, Systemd},
};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use vendetta_provision::{Call, Provisioner, Request, Status, host::HostCall};
use vendetta_vm::{backend::Backend, layout::Layout, seed::Seed};

/// A stand-in `systemctl`: records each argv in `calls`, answers `show`
/// with `show.txt` (its `UnitPath` with `unitpath.txt`), and every other
/// call with success.
fn stand_in(folder: &Path) -> PathBuf {
    let script = folder.join("systemctl");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {dir}/calls\n\
             case \"$*\" in\n\
             *UnitPath*) cat {dir}/unitpath.txt ;;\n\
             *show*) cat {dir}/show.txt 2>/dev/null ;;\n\
             esac\n",
            dir = folder.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn calls(folder: &Path) -> Vec<String> {
    std::fs::read_to_string(folder.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn tools(folder: &Path) -> Tools {
    Tools {
        hypervisor: folder.join("no-cloud-hypervisor"),
        ch_remote: folder.join("no-ch-remote"),
        passt: folder.join("no-passt"),
        systemctl: stand_in(folder),
        this: PathBuf::from("/opt/vendetta/vendetta-provision-microvm"),
        units: Some(folder.join("units")),
        runtime: folder.join("run"),
        cgroup: folder.join("cgroup"),
    }
}

fn machine(root: &Path, name: &str, kind: Kind) -> Machine {
    let disks = root.join("disks").join(name);
    Machine {
        kind,
        cpus: 2,
        memory: 2 << 30,
        disk: 20 << 30,
        image: "sha256:abc".into(),
        user: "agent".into(),
        kernel: root.join("bases/abc/vmlinuz"),
        initrd: root.join("bases/abc/initrd.img"),
        rootfs: root.join("bases/abc/rootfs.raw"),
        os: disks.join("os.qcow2"),
        disks: vec![
            Disk {
                path: disks.join("seed.img"),
                serial: "seed".into(),
                readonly: true,
            },
            Disk {
                path: root.join("volumes/vendetta-groceries-claude.img"),
                serial: vendetta_vm::volume::serial("vendetta-groceries-claude"),
                readonly: false,
            },
        ],
        runtime: root.join("run").join(name),
        seed: Seed {
            name: name.into(),
            hostname: name.into(),
            token: "TOKEN".into(),
            env: vec![],
            workdir: None,
            pids: None,
            volumes: vec![],
            config: None,
            enroll: None,
        },
        enrolled: false,
        hypervisor: None,
        passt: None,
        network: true,
        host_loopback: Some(false),
    }
}

fn settings(root: &Path) -> Value {
    json!({"dir": root.join("vms").display().to_string(), "budget": "12G"})
}

fn call(provisioner: &CloudHypervisor, root: &Path, request: Request) -> anyhow::Result<Value> {
    provisioner.call(Call {
        request,
        program: None,
        settings: Some(settings(root)),
        deadline_ms: 5_000,
    })
}

#[test]
fn the_unit_boots_through_this_program_and_restarts_only_on_a_crash() {
    let text = machine::unit_text(
        Path::new("/opt/v 1/vendetta-provision-microvm"),
        Path::new("/home/me/vms%$"),
        "vendetta-groceries",
        None,
    );
    assert!(!text.contains("Slice="), "{text}");
    assert!(text.contains(
        "ExecStart=\"/opt/v 1/vendetta-provision-microvm\" boot --dir \"/home/me/vms%%$$\" \"vendetta-groceries\"\n"
    ));
    for line in [
        "Restart=on-failure",
        "UMask=0077",
        "KillMode=control-group",
        "WantedBy=default.target",
    ] {
        assert!(text.contains(line), "{line} missing from\n{text}");
    }
    let sliced = machine::unit_text(
        Path::new("/opt/vendetta-provision-microvm"),
        Path::new("/home/me/vms"),
        "vendetta-groceries",
        Some("vendetta_tests.slice"),
    );
    assert!(
        sliced.contains("TimeoutStopSec=20\nSlice=vendetta_tests.slice\n\n[Install]"),
        "{sliced}"
    );
    assert_eq!(
        machine::unit("vendetta-groceries"),
        "vendetta-microvm@vendetta-groceries.service"
    );
}

#[test]
fn the_vmm_gets_the_os_disk_first_then_serials_and_only_the_vms_own_paths() {
    let root = Path::new("/vms");
    let args = machine(root, "vendetta-groceries", Kind::Sandbox).hypervisor_args();
    let joined = args.join(" ");
    let disk = args.iter().position(|arg| arg == "--disk").unwrap();
    assert_eq!(
        args[disk + 1],
        "path=/vms/disks/vendetta-groceries/os.qcow2,image_type=qcow2,backing_files=on"
    );
    assert_eq!(
        args[disk + 2],
        "path=/vms/disks/vendetta-groceries/seed.img,image_type=raw,serial=seed,readonly=on"
    );
    assert!(args[disk + 3].ends_with(&format!(
        "serial={}",
        vendetta_vm::volume::serial("vendetta-groceries-claude")
    )));
    assert!(joined.contains(&format!("--cmdline {}", machine::CMDLINE)));
    assert!(joined.contains("--memory size=2048M,shared=on"));
    assert!(joined.contains("--balloon size=0,free_page_reporting=on"));
    assert!(joined.contains("--vsock cid=3,socket=/vms/run/vendetta-groceries/vsock.sock"));
    assert!(joined.contains("--net vhost_user=true,socket=/vms/run/vendetta-groceries/passt.sock"));
    assert!(joined.contains("--seccomp true --landlock"));
    assert!(joined.contains("--landlock-rules path=/vms/bases/abc/rootfs.raw,access=r"));
    // Every path it names is the VM's folder, its base, a volume, or its sockets.
    for word in joined.split([' ', ',', '=']) {
        if word.starts_with('/') && word != "/dev/vda" {
            assert!(
                word.starts_with("/vms/"),
                "{word} is outside the VM's files"
            );
        }
    }
    // The token never reaches an argv.
    assert!(!joined.contains("TOKEN"));
}

#[test]
fn unit_states_read_as_container_states() {
    let shown = "Id=vendetta-microvm@a.service\nActiveState=active\nSubState=running\n\
                 ControlGroup=/user.slice/a\nMemoryCurrent=1024\n\n\
                 Id=vendetta-microvm@b.service\nActiveState=activating\nSubState=auto-restart\n\
                 ControlGroup=\nMemoryCurrent=[not set]\n\n\
                 Id=vendetta-microvm@c.service\nActiveState=failed\nSubState=failed\n";
    let states = systemd::parse_show(shown);
    let a = &states["vendetta-microvm@a.service"];
    assert_eq!(a.status, Status::Running);
    assert_eq!(a.cgroup.as_deref(), Some("/user.slice/a"));
    assert_eq!(a.memory, Some(1024));
    let b = &states["vendetta-microvm@b.service"];
    assert_eq!(
        (b.status, b.cgroup.clone(), b.memory),
        (Status::Busy, None, None)
    );
    assert_eq!(states["vendetta-microvm@c.service"].status, Status::Stopped);
    assert_eq!(
        systemd::status("deactivating", "stop-sigterm"),
        Status::Busy
    );
    assert_eq!(systemd::status("inactive", "dead"), Status::Stopped);
}

#[test]
fn units_are_written_where_the_manager_reads_and_reloaded_only_on_change() {
    let folder = tempfile::tempdir().unwrap();
    let systemctl = stand_in(folder.path());
    std::fs::write(
        folder.path().join("unitpath.txt"),
        "/run/user/1/systemd/user.control /home/me/.config/systemd/user.control /home/me/.config/systemd/user /usr/lib/systemd/user\n",
    )
    .unwrap();
    let systemd = Systemd {
        program: &systemctl,
    };
    assert_eq!(
        systemd.unit_dir(Path::new("/home/me")).unwrap(),
        PathBuf::from("/home/me/.config/systemd/user")
    );
    let units = folder.path().join("units");
    systemd.install(&units, "a", "one").unwrap();
    systemd.install(&units, "a", "one").unwrap();
    systemd.install(&units, "a", "two").unwrap();
    assert_eq!(
        std::fs::read_to_string(units.join("vendetta-microvm@a.service")).unwrap(),
        "two"
    );
    systemd.enable_now("a").unwrap();
    systemd.uninstall(&units, "a").unwrap();
    assert!(!units.join("vendetta-microvm@a.service").exists());
    assert_eq!(
        calls(folder.path()),
        [
            "--user show --property=UnitPath --value",
            "--user daemon-reload",
            "--user daemon-reload",
            "--user reset-failed vendetta-microvm@a.service",
            "--user enable --now vendetta-microvm@a.service",
            "--user disable --now vendetta-microvm@a.service",
            "--user reset-failed vendetta-microvm@a.service",
            "--user daemon-reload",
        ]
    );
}

#[test]
fn exec_lines_round_trip_and_keep_the_name_and_each_pair_whole() {
    let exec = Exec {
        dir: "/vms".into(),
        name: "vendetta-groceries".into(),
        user: Some("agent".into()),
        workdir: Some("/home/agent/src".into()),
        env: vec![("VENDETTA_PANE".into(), "a b".into())],
        tty: true,
        command: vec!["bash".into(), "-l".into()],
    };
    let argv = exec.argv(Path::new("/bin/vendetta-provision-microvm"));
    assert!(argv.contains(&"vendetta-groceries".to_owned()));
    assert!(argv.contains(&"VENDETTA_PANE=a b".to_owned()));
    assert_eq!(Exec::parse(&argv[2..]).unwrap(), exec);
    let hello = exec.hello("TOKEN");
    assert_eq!(hello.tty.unwrap().env, exec.env);
    assert!(hello.env.is_empty());
    let plain = Exec { tty: false, ..exec };
    assert_eq!(plain.hello("TOKEN").env, plain.env);
    assert!(Exec::parse(&["--dir".into(), "/vms".into(), "a".into()]).is_err());
    assert!(Exec::parse(&["a".into(), "--".into(), "true".into()]).is_err());
}

#[test]
fn names_are_unit_instances_and_hostnames() {
    assert!(machine::valid_name("vendetta-groceries_2").is_ok());
    for bad in ["", "-a", "a/b", "a b", "a.service", &"x".repeat(64)] {
        assert!(machine::valid_name(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn describe_says_no_binds_and_why_vms_cannot_run() {
    let folder = tempfile::tempdir().unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let described = call(&provisioner, folder.path(), Request::Describe).unwrap();
    assert_eq!(described["no_binds"], true);
    assert_eq!(described["os"], "linux");
    assert_eq!(described["vm"]["available"], false);
    assert!(described["vm"]["reason"].as_str().unwrap().len() > 3);
}

#[test]
fn images_never_move_and_binds_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    for request in [
        Request::SaveCommand {
            reference: "x".into(),
        },
        Request::LoadCommand,
        Request::PushCommand {
            reference: "x".into(),
        },
    ] {
        let error = call(&provisioner, folder.path(), request).unwrap_err();
        assert!(error.to_string().starts_with("not_supported"), "{error}");
    }
    let spec = vendetta_provision::Spec {
        name: "vendetta-groceries".into(),
        binds: vec![vendetta_provision::Bind {
            source: "/home".into(),
            path: "/home".into(),
            read_only: true,
        }],
        ..Default::default()
    };
    let error = call(&provisioner, folder.path(), Request::Create { spec }).unwrap_err();
    assert!(error.to_string().contains("binds"), "{error}");
    assert_eq!(
        call(&provisioner, folder.path(), Request::Endpoint).unwrap(),
        json!({"socket": null})
    );
}

#[test]
fn exec_commands_run_this_program_as_the_image_user_or_root_on_a_host() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    machine(&root, "sand", Kind::Sandbox)
        .write(&layout, "sand")
        .unwrap();
    machine(&root, "lab", Kind::Host)
        .write(&layout, "lab")
        .unwrap();
    let mode = std::fs::metadata(Machine::path(&layout, "sand"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let argv = call(
        &provisioner,
        folder.path(),
        Request::ExecCommand {
            name: "sand".into(),
            user: None,
            workdir: None,
            command: vec!["id".into()],
            terminal: Some(vendetta_provision::Terminal {
                env: vec![("VENDETTA_PANE".into(), "1".into())],
            }),
            long_lived: false,
        },
    )
    .unwrap();
    let argv: Vec<String> = serde_json::from_value(argv["argv"].clone()).unwrap();
    assert_eq!(
        argv,
        [
            "/opt/vendetta/vendetta-provision-microvm",
            "exec",
            "--dir",
            &root.display().to_string(),
            "sand",
            "--user",
            "agent",
            "--tty",
            "--env",
            "VENDETTA_PANE=1",
            "--",
            "id",
        ]
    );
    let host = provisioner
        .host(HostCall {
            request: vendetta_provision::host::HostRequest::ExecCommand {
                name: "lab".into(),
                user: None,
                command: vec![],
                terminal: None,
            },
            settings: Some(settings(folder.path())),
            deadline_ms: 5_000,
        })
        .unwrap();
    let argv: Vec<String> = serde_json::from_value(host["argv"].clone()).unwrap();
    assert_eq!(&argv[5..], ["--user", "root", "--", "/bin/bash", "-l"]);
    // A sandbox is not a host.
    assert!(
        provisioner
            .host(HostCall {
                request: vendetta_provision::host::HostRequest::Stop {
                    name: "sand".into()
                },
                settings: Some(settings(folder.path())),
                deadline_ms: 5_000,
            })
            .is_err()
    );
}

#[test]
fn a_stopped_vm_is_disabled_and_its_sockets_removed() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    let record = machine(&root, "sand", Kind::Sandbox);
    record.write(&layout, "sand").unwrap();
    std::fs::create_dir_all(&record.runtime).unwrap();
    std::fs::write(record.vsock(), "").unwrap();
    std::fs::write(
        folder.path().join("show.txt"),
        "Id=vendetta-microvm@sand.service\nActiveState=inactive\nSubState=dead\n",
    )
    .unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    call(
        &provisioner,
        folder.path(),
        Request::Stop {
            name: "sand".into(),
        },
    )
    .unwrap();
    assert!(!record.runtime.exists());
    let calls = calls(folder.path());
    assert!(calls.contains(&"--user disable --now vendetta-microvm@sand.service".to_owned()));
    // Stopped already: no poweroff was tried.
    assert!(!calls.iter().any(|call| call.contains("poweroff")));
    let containers = call(
        &provisioner,
        folder.path(),
        Request::Containers {
            names: vec!["nope".into(), "../x".into()],
        },
    )
    .unwrap();
    assert_eq!(containers, json!({}));
}

/// Its own failure reads as one, so its stop falls back to the power button.
#[test]
fn a_guest_that_does_not_answer_is_an_error_not_an_exit_code() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    let record = machine(&root, "sand", Kind::Sandbox);
    record.write(&layout, "sand").unwrap();
    std::fs::write(
        folder.path().join("show.txt"),
        "Id=vendetta-microvm@sand.service\nActiveState=active\nSubState=running\n",
    )
    .unwrap();
    let script = |name: &str, text: String| {
        let path = folder.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let provisioner = CloudHypervisor {
        tools: Some(Tools {
            this: script(
                "this",
                "echo 'exec: its agent is not up' >&2; exit 125".into(),
            ),
            // The guest heeds it: its unit is over.
            ch_remote: script(
                "ch-remote",
                format!(
                    "echo \"$*\" >> {dir}/buttons; sed -i s/=active/=inactive/ {dir}/show.txt",
                    dir = folder.path().display()
                ),
            ),
            ..tools(folder.path())
        }),
    };
    let exec = call(
        &provisioner,
        folder.path(),
        Request::Exec {
            name: "sand".into(),
            user: None,
            workdir: None,
            command: vec!["/usr/bin/true".into()],
        },
    );
    let error = exec.unwrap_err().to_string();
    assert!(error.contains("its agent is not up"), "{error}");
    let stop = Request::Stop {
        name: "sand".into(),
    };
    call(&provisioner, folder.path(), stop).unwrap();
    let buttons = std::fs::read_to_string(folder.path().join("buttons")).unwrap_or_default();
    assert!(buttons.contains("power-button"), "{buttons}");
}

#[test]
fn sandbox_images_are_built_from_the_guest_stage() {
    let folder = tempfile::tempdir().unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let request = Request::BuildCommand {
        tag: "vendetta-sandbox:x".into(),
        context: "/ctx".into(),
        args: vec![("REVISION".into(), "abc".into())],
    };
    let settings = json!({"dir": folder.path().display().to_string(), "images": "/usr/bin/podman"});
    let argv = provisioner
        .call(Call {
            request,
            program: None,
            settings: Some(settings),
            deadline_ms: 5_000,
        })
        .unwrap();
    let argv: Vec<String> = serde_json::from_value(argv["argv"].clone()).unwrap();
    let build = argv.iter().position(|arg| arg == "build").unwrap();
    assert_eq!(argv[build + 1..build + 3], ["--target", "guest"]);
    assert!(argv.contains(&"REVISION=abc".to_owned()));
    assert_eq!(argv.last().unwrap(), "/ctx");
}

#[test]
fn host_images_are_built_from_the_host_stage() {
    let folder = tempfile::tempdir().unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let settings = json!({"dir": folder.path().display().to_string(), "images": "/usr/bin/podman"});
    let argv = provisioner
        .host(vendetta_provision::host::HostCall {
            request: vendetta_provision::host::HostRequest::BuildCommand {
                tag: "vendetta-host:x".into(),
                context: "/ctx".into(),
                args: vec![],
            },
            settings: Some(settings),
            deadline_ms: 5_000,
        })
        .unwrap();
    let argv: Vec<String> = serde_json::from_value(argv["argv"].clone()).unwrap();
    let build = argv.iter().position(|arg| arg == "build").unwrap();
    assert_eq!(argv[build + 1..build + 3], ["--target", "host"]);
    assert_eq!(argv.last().unwrap(), "/ctx");
}

#[test]
fn vms_names_the_vmm_and_passt_and_boot_runs_what_the_last_start_named() {
    let settings = vendetta_provision::vm_settings::VmSettings::from_call(Some(&json!({
        "cloud_hypervisor": "/opt/ch/cloud-hypervisor",
        "ch_remote": "/opt/ch/ch-remote",
        "passt": "/opt/passt/passt",
    })))
    .unwrap();
    let found = Tools::find(&settings);
    assert_eq!(found.hypervisor, PathBuf::from("/opt/ch/cloud-hypervisor"));
    assert_eq!(found.ch_remote, PathBuf::from("/opt/ch/ch-remote"));
    assert_eq!(found.passt, PathBuf::from("/opt/passt/passt"));
    // A named program that is missing is what describe reports.
    let reason = found.support().reason.unwrap_or_default();
    assert!(
        reason.contains("/opt/ch/cloud-hypervisor") || reason.contains("kvm"),
        "{reason}"
    );
    let mut record = machine(Path::new("/vms"), "sand", Kind::Sandbox);
    record.hypervisor = Some("/opt/ch/cloud-hypervisor".into());
    record.passt = Some("/opt/passt/passt".into());
    assert_eq!(
        crate::cli::programs(&record),
        (
            PathBuf::from("/opt/ch/cloud-hypervisor"),
            PathBuf::from("/opt/passt/passt")
        )
    );
    let text = serde_json::to_string(&record).unwrap();
    record.hypervisor = None;
    assert!(
        !serde_json::to_string(&record)
            .unwrap()
            .contains("hypervisor\"")
    );
    assert!(text.contains("/opt/passt/passt"));
}

#[test]
fn a_run_with_volumes_goes_to_the_running_vm_holding_them_at_their_paths_or_none() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    let mut record = machine(&root, "sand", Kind::Sandbox);
    record.seed.volumes = vec![vendetta_vm::seed::SeedVolume {
        serial: vendetta_vm::volume::serial("vendetta-groceries-claude"),
        path: "/home/agent/.claude".into(),
    }];
    record.write(&layout, "sand").unwrap();
    std::fs::write(
        folder.path().join("show.txt"),
        "Id=vendetta-microvm@sand.service\nActiveState=active\nSubState=running\n",
    )
    .unwrap();
    let tools = tools(folder.path());
    let settings =
        vendetta_provision::vm_settings::VmSettings::from_call(Some(&settings(folder.path())))
            .unwrap();
    let vms = crate::Vms::new(&tools, settings, std::time::Duration::from_secs(5)).unwrap();
    let volume = |name: &str, path: &str| vendetta_provision::Volume {
        volume: name.into(),
        path: path.into(),
    };
    let claude = volume("vendetta-groceries-claude", "/home/agent/.claude");
    assert_eq!(
        vendetta_vm::backend::holder(vms.holdings().unwrap(), std::slice::from_ref(&claude))
            .unwrap()
            .as_deref(),
        Some("sand")
    );
    let elsewhere = volume("vendetta-groceries-claude", "/mnt");
    assert!(
        vendetta_vm::backend::holder(vms.holdings().unwrap(), &[elsewhere])
            .unwrap_err()
            .to_string()
            .contains("mounted elsewhere")
    );
    let other = volume("vendetta-groceries-state", "/state");
    assert!(
        vendetta_vm::backend::holder(vms.holdings().unwrap(), &[claude, other.clone()])
            .unwrap_err()
            .to_string()
            .contains("some of these volumes")
    );
    assert_eq!(
        vendetta_vm::backend::holder(vms.holdings().unwrap(), &[other]).unwrap(),
        None
    );
    // Stopped, it holds nothing: a throwaway VM may take the volume.
    std::fs::write(
        folder.path().join("show.txt"),
        "Id=vendetta-microvm@sand.service\nActiveState=inactive\nSubState=dead\n",
    )
    .unwrap();
    let claude = volume("vendetta-groceries-claude", "/home/agent/.claude");
    assert_eq!(
        vendetta_vm::backend::holder(vms.holdings().unwrap(), &[claude]).unwrap(),
        None
    );
}

#[test]
fn a_run_without_network_has_no_nic_and_binds_are_refused() {
    let mut record = machine(Path::new("/vms"), "once", Kind::Once);
    record.network = false;
    assert!(!record.hypervisor_args().iter().any(|arg| arg == "--net"));
    let folder = tempfile::tempdir().unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let error = call(
        &provisioner,
        folder.path(),
        Request::RunOnce {
            image: "x".into(),
            entrypoint: "true".into(),
            args: vec![],
            binds: vec![vendetta_provision::Bind {
                source: "/etc".into(),
                path: "/etc".into(),
                read_only: true,
            }],
            volumes: vec![vendetta_provision::Volume {
                volume: "v".into(),
                path: "/v".into(),
            }],
            network: false,
            user: Default::default(),
            arch: String::new(),
        },
    )
    .unwrap_err();
    assert!(error.to_string().starts_with("not_supported"), "{error}");
}

/// A stand-in image runtime: records each argv in `images.calls`, and
/// answers `image inspect` with the id `sha256:abc`.
fn stand_in_images(folder: &Path) -> PathBuf {
    let script = folder.join("podman");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {dir}/images.calls\n\
             case \"$*\" in\n\
             'image inspect'*) echo sha256:abc ;;\n\
             esac\n",
            dir = folder.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[test]
fn volumes_and_images_a_vm_uses_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    machine(&root, "vendetta-groceries", Kind::Sandbox)
        .write(&layout, "vendetta-groceries")
        .unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let images = stand_in_images(folder.path());
    let settings =
        json!({"dir": root.display().to_string(), "images": images.display().to_string()});
    let call = |request| {
        provisioner.call(Call {
            request,
            program: None,
            settings: Some(settings.clone()),
            deadline_ms: 5_000,
        })
    };
    let error = call(Request::VolumeRemove {
        name: "vendetta-groceries-claude".into(),
    })
    .unwrap_err()
    .to_string();
    assert_eq!(
        error,
        "Volume vendetta-groceries-claude is in use by vendetta-groceries"
    );
    let error = call(Request::ImageRemove {
        reference: "vendetta-sandbox:latest".into(),
    })
    .unwrap_err()
    .to_string();
    assert_eq!(
        error,
        "vendetta-sandbox:latest is in use by vendetta-groceries"
    );
    let removed = |calls: &str| calls.lines().any(|line| line.starts_with("image rm"));
    let calls = std::fs::read_to_string(folder.path().join("images.calls")).unwrap();
    assert!(!removed(&calls), "{calls}");

    call(Request::VolumeRemove {
        name: "vendetta-other-claude".into(),
    })
    .unwrap();
    std::fs::remove_file(layout.disks("vendetta-groceries").join(machine::RECORD)).unwrap();
    call(Request::ImageRemove {
        reference: "vendetta-sandbox:latest".into(),
    })
    .unwrap();
    let calls = std::fs::read_to_string(folder.path().join("images.calls")).unwrap();
    assert!(removed(&calls), "{calls}");
}

#[test]
fn removing_an_image_prunes_the_bases_no_disk_backs() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    let base = layout.base("sha256:abc");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("rootfs.raw"), "rootfs").unwrap();
    let provisioner = CloudHypervisor {
        tools: Some(tools(folder.path())),
    };
    let images = stand_in_images(folder.path());
    provisioner
        .call(Call {
            request: Request::ImageRemove {
                reference: "vendetta-sandbox:latest".into(),
            },
            program: None,
            settings: Some(
                json!({"dir": root.display().to_string(), "images": images.display().to_string()}),
            ),
            deadline_ms: 5_000,
        })
        .unwrap();
    assert!(!base.exists(), "{} is left", base.display());
}

#[test]
fn legacy_host_records_keep_loopback_until_start_sets_it_from_the_coordinator() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("vms");
    let layout = Layout::new(&root);
    let mut legacy = machine(&root, "lab", Kind::Host);
    legacy.host_loopback = None;
    let json = serde_json::to_value(&legacy).unwrap();
    assert!(json.get("host_loopback").is_none(), "{json}");
    let disk = layout.disks("lab").join(machine::RECORD);
    std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
    std::fs::write(&disk, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
    let read = Machine::read(&layout, "lab").unwrap();
    assert_eq!(read.host_loopback, None);
    assert!(crate::cli::host_loopback(&read));

    let mut sandbox = machine(&root, "sand", Kind::Sandbox);
    sandbox.host_loopback = None;
    assert!(!crate::cli::host_loopback(&sandbox));

    // Starting the host writes the coordinator-derived flag onto its record.
    std::fs::write(
        folder.path().join("unitpath.txt"),
        format!("{}\n", folder.path().join("units").display()),
    )
    .unwrap();
    std::fs::write(
        folder.path().join("show.txt"),
        "Id=vendetta-microvm@lab.service\nActiveState=active\nSubState=running\n",
    )
    .unwrap();
    let mut tools = tools(folder.path());
    tools.this = folder.path().join("ok");
    let provisioner = CloudHypervisor { tools: Some(tools) };
    // `wait_agent` sees a guest that runs its command at once: a stand-in `ok` binary and vsock.
    std::fs::write(
        folder.path().join("ok"),
        "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(
        folder.path().join("ok"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::create_dir_all(read.runtime.clone()).unwrap();
    std::fs::write(read.vsock(), "").unwrap();
    let mut call_settings = settings(folder.path());
    call_settings["min_free"] = json!("0");
    for flag in [true, false] {
        provisioner
            .host(HostCall {
                request: vendetta_provision::host::HostRequest::Start {
                    name: "lab".into(),
                    host_loopback: flag,
                },
                settings: Some(call_settings.clone()),
                deadline_ms: 5_000,
            })
            .unwrap();
        let updated = Machine::read(&layout, "lab").unwrap();
        assert_eq!(updated.host_loopback, Some(flag));
        assert_eq!(crate::cli::host_loopback(&updated), flag);
    }
}
