//! The pipeline on a small tar fixture with a stand-in container runtime, and
//! the guest agent over a Unix socket pair.

use crate::{
    agent::Agent,
    budget::Budget,
    disk,
    guest::{self, Frame, Hello, Tty},
    image::{self, Images},
    layout::Layout,
    seed::{self, Seed, SeedVolume},
    tar::{self, Entry},
    volume,
};
use std::{
    io::Write,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
};

const ROOMY: Budget = Budget {
    total: 64 << 30,
    min_free: 0,
};

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    layout: Layout,
    images: Images,
}

/// The fixture's ids: `podman image inspect` knows these two.
const IMAGE_A: &str = "sha256:aaaa";
const IMAGE_B: &str = "bbbb";

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let mut archive = Vec::new();
    let file = |path, mode, uid, gid, contents| Entry {
        path,
        mode,
        uid,
        gid,
        contents: Some(contents),
        link: None,
    };
    let folder = |path, mode, uid, gid| Entry {
        path,
        mode,
        uid,
        gid,
        contents: None,
        link: None,
    };
    tar::write(
        &mut archive,
        &[
            folder("usr", 0o755, 0, 0),
            folder("usr/lib", 0o755, 0, 0),
            folder("usr/lib/modules", 0o755, 0, 0),
            folder("usr/lib/modules/6.9.0-test", 0o755, 0, 0),
            file(
                "usr/lib/modules/6.9.0-test/vmlinuz",
                0o644,
                0,
                0,
                b"KERNEL-OLD",
            ),
            file(
                "usr/lib/modules/6.9.0-test/initramfs.img",
                0o644,
                0,
                0,
                b"INITRD-OLD",
            ),
            // bootc's: the kernel's files hard links to its ostree repository's.
            folder("sysroot", 0o755, 0, 0),
            file("sysroot/obj-initrd", 0o644, 0, 0, b"INITRD"),
            folder("usr/lib/modules/6.12.0-test", 0o755, 0, 0),
            file(
                "usr/lib/modules/6.12.0-test/vmlinuz",
                0o644,
                0,
                0,
                b"KERNEL",
            ),
            Entry {
                path: "usr/lib/modules/6.12.0-test/initramfs.img",
                mode: 0o644,
                uid: 0,
                gid: 0,
                contents: Some(b""),
                link: Some("sysroot/obj-initrd"),
            },
            folder("home", 0o755, 0, 0),
            folder("home/agent", 0o700, 1000, 1000),
            file("home/agent/notes", 0o640, 1000, 1000, b"mine"),
            folder("etc", 0o755, 0, 0),
            file("etc/secret", 0o600, 0, 0, b"root's"),
        ],
    )
    .unwrap();
    std::fs::write(root.join("fixture.tar"), archive).unwrap();
    let inspect = |id: &str| {
        serde_json::json!([{
            "Id": id,
            "Size": 3u64 << 20,
            "Labels": {"dev.vendetta.sources": "src-hash", "org.opencontainers.image.revision": "c0ffee"},
        }])
        .to_string()
    };
    std::fs::write(root.join("a.json"), inspect(IMAGE_A)).unwrap();
    std::fs::write(root.join("b.json"), inspect(IMAGE_B)).unwrap();
    let script = root.join("podman");
    let r = root.display();
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
echo "$*" >> {r}/calls
case "$1 $2" in
  "image inspect")
    case "$3" in
      {IMAGE_A}|guest:a) cat {r}/a.json ;;
      {IMAGE_B}|guest:b) cat {r}/b.json ;;
      *) echo "[]"; exit 125 ;;
    esac ;;
  export*) cp {r}/fixture.tar "$3" ;;
  rm*) ;;
esac
"#
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    World {
        layout: Layout::new(root.join("vms")),
        images: Images { program: script },
        root,
        _dir: dir,
    }
}

impl World {
    fn calls(&self, verb: &str) -> usize {
        std::fs::read_to_string(self.root.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with(verb))
            .count()
    }
}

/// `debugfs`'s mode, owner, and group of `path` in the ext4 `image`.
fn stat(image: &Path, path: &str) -> (u32, u32, u32) {
    let output = vendetta_instance::command("debugfs")
        .args(["-R", &format!("stat {path}")])
        .arg(image)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let field = |name: &str| -> u32 {
        let rest = &text[text
            .find(name)
            .unwrap_or_else(|| panic!("{name} in {text}"))
            + name.len()..];
        let word = rest.split_whitespace().next().unwrap();
        if name == "Mode:" {
            u32::from_str_radix(word, 8).unwrap()
        } else {
            word.parse().unwrap()
        }
    };
    (field("Mode:") & 0o7777, field("User:"), field("Group:"))
}

fn cat(image: &Path, path: &str) -> String {
    let output = vendetta_instance::command("debugfs")
        .args(["-R", &format!("cat {path}")])
        .arg(image)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_base_keeps_owners_and_modes_and_is_made_once_per_image() {
    let world = world();
    let base = image::base_for(&world.layout, &ROOMY, &world.images, "guest:a").unwrap();
    assert_eq!(base.dir, world.layout.base(IMAGE_A));
    assert_eq!(base.meta.image_id, IMAGE_A);
    assert_eq!(base.meta.sources, "src-hash");
    assert_eq!(base.meta.commit, "c0ffee");
    assert_eq!(base.meta.kernel, "6.12.0-test");
    assert_eq!(std::fs::read(&base.kernel).unwrap(), b"KERNEL");
    assert_eq!(std::fs::read(&base.initrd).unwrap(), b"INITRD");
    assert_eq!(
        std::fs::metadata(&base.rootfs).unwrap().len(),
        image::MIN_ROOTFS
    );
    // Sparse: a 4 GiB file allocates a few MiB.
    assert!(crate::allocated(&base.rootfs).unwrap() < 64 << 20);
    assert_eq!(stat(&base.rootfs, "/home/agent"), (0o700, 1000, 1000));
    assert_eq!(stat(&base.rootfs, "/home/agent/notes"), (0o640, 1000, 1000));
    assert_eq!(stat(&base.rootfs, "/etc/secret"), (0o600, 0, 0));
    assert_eq!(stat(&base.rootfs, "/"), (0o755, 0, 0));
    assert_eq!(cat(&base.rootfs, "/home/agent/notes"), "mine");
    // No tar or partial folder left behind.
    let left: Vec<_> = std::fs::read_dir(world.layout.root().join("bases"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(!base.dir.join("rootfs.tar").exists());

    let again = image::base_for(&world.layout, &ROOMY, &world.images, IMAGE_A).unwrap();
    assert_eq!(again, base);
    // Its container has the base's name, and one that a cut call left goes first.
    let calls = std::fs::read_to_string(world.root.join("calls")).unwrap();
    let calls: Vec<Vec<&str>> = calls
        .lines()
        .map(|call| call.split(' ').collect())
        .filter(|call: &Vec<&str>| call[0] != "image")
        .collect();
    let [removed, created, exported, last] = calls.as_slice() else {
        panic!("{calls:?}");
    };
    let name = created[2];
    assert!(name.starts_with("vendetta-base-"), "{name}");
    assert_eq!(created[..], ["create", "--name", name, IMAGE_A]);
    assert_eq!(removed[..], ["rm", "-f", name]);
    assert_eq!((exported[0], exported[3]), ("export", name));
    assert_eq!(last, removed);
    assert_eq!(image::base(&world.layout, IMAGE_A).unwrap(), Some(base));
    assert_eq!(image::base(&world.layout, IMAGE_B).unwrap(), None);
    assert!(image::base_for(&world.layout, &ROOMY, &world.images, "guest:none").is_err());
}

#[test]
fn prune_keeps_the_bases_disks_back() {
    let world = world();
    let a = image::base_for(&world.layout, &ROOMY, &world.images, IMAGE_A).unwrap();
    let b = image::base_for(&world.layout, &ROOMY, &world.images, IMAGE_B).unwrap();
    let os = disk::os_disk(&world.layout, &ROOMY, "vm1", &a, 20 << 30).unwrap();
    assert_eq!(os, world.layout.disks("vm1").join(disk::OS));
    assert_eq!(
        disk::backing(&os).unwrap(),
        Some(std::fs::canonicalize(&a.rootfs).unwrap())
    );
    assert_eq!(
        disk::image_of(&world.layout, "vm1").unwrap().as_deref(),
        Some(IMAGE_A)
    );
    assert!(disk::allocated(&world.layout, "vm1").unwrap() < 4 << 20);
    // A recreate replaces it in place.
    disk::os_disk(&world.layout, &ROOMY, "vm1", &a, 20 << 30).unwrap();

    let freed = image::prune(&world.layout).unwrap();
    assert!(freed > 0);
    assert!(a.dir.exists());
    assert!(!b.dir.exists());
    assert_eq!(image::bases(&world.layout).unwrap().len(), 1);

    disk::write_labels(
        &world.layout,
        "vm1",
        &[("vendetta.project".into(), "groceries".into())],
    )
    .unwrap();
    assert_eq!(
        disk::labels(&world.layout, "vm1").unwrap()["vendetta.project"],
        "groceries"
    );
    assert_eq!(disk::names(&world.layout).unwrap(), ["vm1"]);
    disk::remove(&world.layout, "vm1").unwrap();
    disk::remove(&world.layout, "vm1").unwrap();
    image::prune(&world.layout).unwrap();
    assert!(image::bases(&world.layout).unwrap().is_empty());
    assert_eq!(disk::image_of(&world.layout, "vm1").unwrap(), None);
    assert!(disk::os_disk(&world.layout, &ROOMY, "../escape", &a, 1 << 30).is_err());
}

#[test]
fn a_base_past_the_budget_is_refused_and_leaves_nothing() {
    let world = world();
    let tight = Budget {
        total: 4 << 10,
        min_free: 0,
    };
    let error = image::base_for(&world.layout, &tight, &world.images, IMAGE_A)
        .unwrap_err()
        .to_string();
    assert!(error.contains("vm_disk_budget: "), "{error}");
    assert!(error.contains("of 0 MiB used"), "{error}");
    // Refused on the image's size, before anything is exported.
    assert!(error.contains("for 6 MiB more"), "{error}");
    assert_eq!(world.calls("create"), 0);
    assert!(error.contains("vendetta vm prune"), "{error}");
    let bases = world.layout.root().join("bases");
    assert!(!bases.exists() || std::fs::read_dir(bases).unwrap().next().is_none());
}

/// One cut off while mke2fs writes it would else be taken for a finished one.
#[test]
fn a_volume_is_at_its_path_only_once_made() {
    let world = world();
    let bin = tempfile::tempdir().unwrap();
    let path = world.layout.volume("groceries-clone");
    let seen = bin.path().join("seen");
    let real = std::env::var("PATH").unwrap();
    std::fs::write(
        bin.path().join("mke2fs"),
        format!(
            "#!/bin/sh\n[ -e '{}' ] && : > '{}'\nPATH='{real}' exec mke2fs \"$@\"\n",
            path.display(),
            seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        bin.path().join("mke2fs"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    // What a maker that was killed left is made over.
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path.with_file_name(".groceries-clone.img.making"), "half").unwrap();
    let instance = vendetta_instance::Instance::new("a-volume-made-aside");
    instance.set_var("PATH", format!("{}:{real}", bin.path().display()));
    instance.run(|| {
        volume::create(
            &world.layout,
            &ROOMY,
            "groceries-clone",
            &[],
            (1000, 1000),
            1 << 30,
        )
        .unwrap();
    });
    assert!(!seen.exists(), "it was at its path while it was made");
    assert_eq!(stat(&path, "/"), (0o755, 1000, 1000));
    let mut left = walk(path.parent().unwrap());
    left.sort();
    assert_eq!(left, ["groceries-clone.img", "groceries-clone.json"]);
}

/// A file where its folder should be, so a look for it fails.
#[test]
fn a_volume_that_cannot_be_looked_for_is_not_missing() {
    let world = world();
    let folder = world.layout.volume("groceries-clone");
    let folder = folder.parent().unwrap();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    assert_eq!(
        volume::labels(&world.layout, "groceries-clone").unwrap(),
        None
    );
    std::fs::write(folder, "").unwrap();
    let error = volume::labels(&world.layout, "groceries-clone").unwrap_err();
    assert!(
        format!("{error:#}").contains("groceries-clone"),
        "{error:#}"
    );
    volume::create(
        &world.layout,
        &ROOMY,
        "groceries-clone",
        &[],
        (1000, 1000),
        1 << 30,
    )
    .unwrap_err();
}

/// A recreate frees the disks the sandbox has: only what others hold is in its way.
#[test]
fn room_for_a_sandbox_is_looked_for_without_the_disks_it_has() {
    let world = world();
    let disks = world.layout.disks("vendetta-groceries");
    std::fs::create_dir_all(&disks).unwrap();
    // Written out: some filesystems count a file's blocks only then.
    let mut disk = std::fs::File::create(disks.join("os.qcow2")).unwrap();
    disk.write_all(&vec![1; 4 << 20]).unwrap();
    disk.sync_all().unwrap();
    let budget = Budget {
        total: 3 << 20,
        min_free: 0,
    };
    disk::room(&world.layout, &budget, "vendetta-groceries").unwrap();
    let error = disk::room(&world.layout, &budget, "vendetta-other").unwrap_err();
    assert!(error.to_string().contains("vm_disk_budget: "), "{error}");
}

#[test]
fn volumes_and_home_disks_are_sparse_ext4_owned_by_the_user() {
    let world = world();
    let labels = [("vendetta.sandbox".to_owned(), "groceries".to_owned())];
    volume::create(
        &world.layout,
        &ROOMY,
        "groceries-claude",
        &labels,
        (1000, 1000),
        20 << 30,
    )
    .unwrap();
    let path = world.layout.volume("groceries-claude");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 20 << 30);
    assert!(crate::allocated(&path).unwrap() < 64 << 20);
    assert_eq!(stat(&path, "/"), (0o755, 1000, 1000));
    // Its label is its serial, which the seed names.
    let blkid = vendetta_instance::command("debugfs")
        .args(["-R", "stats"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&blkid.stdout).contains(&volume::serial("groceries-claude")));
    let found = volume::labels(&world.layout, "groceries-claude")
        .unwrap()
        .unwrap();
    assert_eq!(found["vendetta.sandbox"], "groceries");
    // Made again: kept as it is.
    volume::create(
        &world.layout,
        &ROOMY,
        "groceries-claude",
        &[],
        (0, 0),
        1 << 30,
    )
    .unwrap();
    assert_eq!(stat(&path, "/"), (0o755, 1000, 1000));
    // What a maker that was killed left goes with the volume of its name.
    let half = image::aside(&path);
    std::fs::write(&half, "").unwrap();
    volume::remove(&world.layout, "groceries-claude").unwrap();
    assert!(!half.exists());
    assert_eq!(
        volume::labels(&world.layout, "groceries-claude").unwrap(),
        None
    );

    let home = disk::home_disk(&world.layout, &ROOMY, "lab", (0, 0), 8 << 30).unwrap();
    assert_eq!(home, world.layout.disks("lab").join(disk::HOME));
    assert_eq!(stat(&home, "/"), (0o755, 0, 0));
    assert_eq!(
        std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
        0o600
    );
    disk::remove(&world.layout, "lab").unwrap();
    let left: Vec<_> = walk(world.layout.root());
    assert_eq!(left, ["vms.lock"], "{left:?}");
}

fn walk(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    found
}

#[test]
fn the_seed_is_root_only_and_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("seed.img");
    let token = seed::token().unwrap();
    assert_eq!(token.len(), 64);
    assert_ne!(token, seed::token().unwrap());
    let written = Seed {
        name: "groceries".into(),
        hostname: "groceries".into(),
        token: token.clone(),
        env: vec![("VENDETTA_SANDBOX".into(), "groceries".into())],
        workdir: Some("/home/agent/projects/groceries".into()),
        pids: Some(4096),
        volumes: vec![SeedVolume {
            serial: volume::serial("groceries-claude"),
            path: "/home/agent/.claude".into(),
        }],
        config: None,
        enroll: Some(vendetta_provision::host::Enroll {
            url: "https://coordinator.test".into(),
            code: "CODE-123".into(),
            worker_name: "lab".into(),
            tags: vec!["vm".into()],
        }),
    };
    seed::write(&path, &written).unwrap();
    assert_eq!(seed::read(&path).unwrap(), written);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(stat(&path, "/seed.json"), (0o600, 0, 0));
    assert!(std::fs::metadata(&path).unwrap().len() <= 8 << 20);
    // Written again: replaced.
    let mut changed = written.clone();
    changed.enroll = None;
    seed::write(&path, &changed).unwrap();
    assert_eq!(seed::read(&path).unwrap(), changed);
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["seed.img"]);
    let debug = format!("{written:?}");
    assert!(
        !debug.contains(&token) && !debug.contains("CODE-123"),
        "{debug}"
    );
}

// The guest agent, as this user.

fn me() -> String {
    let entry = unsafe { libc::getpwuid(libc::geteuid()) };
    unsafe { std::ffi::CStr::from_ptr((*entry).pw_name) }
        .to_string_lossy()
        .into_owned()
}

fn agent() -> UnixStream {
    let (host, guest) = UnixStream::pair().unwrap();
    vendetta_instance::spawn(move || {
        Agent {
            token: "right".into(),
            env: vec![("FROM_IMAGE".into(), "yes".into())],
        }
        .handle(guest)
        .unwrap();
    });
    host
}

fn hello(command: &[&str]) -> Hello {
    Hello {
        token: "right".into(),
        user: Some(me()),
        workdir: Some("/".into()),
        env: vec![("ASKED".into(), "too".into())],
        command: command.iter().map(|word| (*word).to_owned()).collect(),
        tty: None,
    }
}

fn run(hello: &Hello, input: &'static [u8]) -> (anyhow::Result<i32>, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = guest::session(agent(), hello, input, &mut out, &mut err, None);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn the_agent_refuses_a_wrong_token_before_running_anything() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let mut wrong = hello(&["touch", marker.to_str().unwrap()]);
    wrong.token = "wrong".into();
    let (code, _, _) = run(&wrong, b"");
    assert_eq!(code.unwrap_err().to_string(), "token");
    wrong.token = String::new();
    assert_eq!(run(&wrong, b"").0.unwrap_err().to_string(), "token");
    assert!(!marker.exists());
    let mut nobody = hello(&["true"]);
    nobody.user = Some("vendetta-no-such-user".into());
    let error = run(&nobody, b"").0.unwrap_err().to_string();
    assert!(error.contains("no such user"), "{error}");
}

#[test]
fn the_agent_runs_with_stdio_env_and_exit_codes() {
    let (code, out, err) = run(
        &hello(&[
            "sh",
            "-c",
            "cat; echo \"$FROM_IMAGE $ASKED $PWD\"; echo oops >&2; exit 7",
        ]),
        b"in\0put\n",
    );
    assert_eq!(code.unwrap(), 7);
    assert_eq!(out, "in\0put\nyes too /\n");
    assert_eq!(err, "oops\n");
    let (code, _, _) = run(&hello(&["sh", "-c", "kill -TERM $$"]), b"");
    assert_eq!(code.unwrap(), 128 + libc::SIGTERM);
    let (code, _, _) = run(&hello(&["vendetta-no-such-program"]), b"");
    assert!(code.unwrap_err().to_string().contains("starting"));
    // More than a frame of output arrives whole.
    let (code, out, _) = run(&hello(&["head", "-c", "300000", "/dev/zero"]), b"");
    assert_eq!(code.unwrap(), 0);
    assert_eq!(out.len(), 300_000);
}

#[test]
fn a_terminal_takes_its_size_and_resizes() {
    let mut stream = agent();
    let mut asked = hello(&["sh", "-c", "stty size; read line; stty size"]);
    asked.tty = Some(Tty {
        env: vec![("TERM".into(), "xterm-256color".into())],
        rows: 24,
        cols: 80,
    });
    let mut line = serde_json::to_vec(&asked).unwrap();
    line.push(b'\n');
    stream.write_all(&line).unwrap();
    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
    let mut out = String::new();
    let mut resized = false;
    loop {
        match Frame::read(&mut reader).unwrap().unwrap() {
            Frame::Stdout(bytes) => {
                out.push_str(&String::from_utf8_lossy(&bytes));
                if !resized && out.contains("24 80") {
                    resized = true;
                    Frame::Resize {
                        rows: 50,
                        cols: 200,
                    }
                    .write(&mut stream)
                    .unwrap();
                    Frame::Stdin(b"\n".to_vec()).write(&mut stream).unwrap();
                }
            }
            Frame::Exit(code) => {
                assert_eq!(code, 0);
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(out.contains("24 80") && out.contains("50 200"), "{out:?}");
}
