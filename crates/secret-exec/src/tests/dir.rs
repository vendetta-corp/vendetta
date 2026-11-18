//! The private directory and the sweep.

use crate::{Error, PrivateDir, Secret, sweep_stale_in};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
};
use vendetta_protocol::process::process_start;

fn mode(path: &std::path::Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn the_directory_is_private_named_for_this_process_and_removed_when_dropped() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("vendetta/secrets");
    let dir = PrivateDir::create_in(&root).unwrap();
    let pid = std::process::id();
    assert_eq!(
        dir.path(),
        root.join(format!("exec-{pid}-{}", process_start(pid)))
    );
    assert_eq!(mode(&root), 0o700);
    assert_eq!(mode(dir.path()), 0o700);

    let value = b"apiVersion: v1\nusers:\n- user:\n    token: made-up\n".to_vec();
    let path = dir
        .write("KUBECONFIG", &Secret::new(value.clone()))
        .unwrap();
    assert_eq!(path, dir.path().join("KUBECONFIG"));
    assert_eq!(mode(&path), 0o600);
    assert!(
        fs::read(&path).unwrap() == value,
        "the file holds the value"
    );
    assert!(matches!(
        dir.write("KUBECONFIG", &Secret::new(b"other".to_vec())),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists
    ));
    for name in ["../escape", "a/b", "", "1ST", "A-B"] {
        assert!(
            matches!(
                dir.write(name, &Secret::new(b"x".to_vec())),
                Err(Error::Name(_))
            ),
            "{name:?} is refused"
        );
    }
    assert!(matches!(
        PrivateDir::create_in(&root),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists
    ));

    let kept = dir.path().to_path_buf();
    drop(dir);
    assert!(!kept.exists());
    assert!(root.exists(), "the root stays for the next one");
}

#[test]
fn a_root_open_to_others_or_a_symlink_is_refused() {
    let temporary = tempfile::tempdir().unwrap();
    let open = temporary.path().join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        PrivateDir::create_in(&open),
        Err(Error::Unsafe(_))
    ));

    let target = temporary.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
    let link = temporary.path().join("link");
    symlink(&target, &link).unwrap();
    assert!(matches!(
        PrivateDir::create_in(&link),
        Err(Error::Unsafe(_))
    ));
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[test]
fn the_sweep_removes_only_directories_whose_process_is_gone() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let pid = std::process::id();
    let mut gone = Command::new("true").spawn().unwrap();
    let gone_pid = gone.id();
    gone.wait().unwrap();

    let live = root.join(format!("exec-{pid}-{}", process_start(pid)));
    let reused = root.join(format!("exec-{pid}-1"));
    let ended = root.join(format!("exec-{gone_pid}-1"));
    for dir in [&live, &reused, &ended] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("TOKEN"), b"made-up").unwrap();
    }
    let others = ["exec-", "exec-12", "exec-x-1", "exec-1-x", "other"];
    for name in others {
        fs::create_dir(root.join(name)).unwrap();
    }
    fs::write(root.join("exec-1-1"), b"a file").unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep"), b"").unwrap();
    symlink(outside.path(), root.join("exec-2-2")).unwrap();

    assert_eq!(sweep_stale_in(root).unwrap(), 2);
    assert!(live.exists());
    assert!(!reused.exists() && !ended.exists());
    for name in others {
        assert!(root.join(name).exists(), "{name} stays");
    }
    assert!(root.join("exec-1-1").exists());
    assert!(root.join("exec-2-2").exists() && outside.path().join("keep").exists());
    assert_eq!(sweep_stale_in(&root.join("missing")).unwrap(), 0);
}
