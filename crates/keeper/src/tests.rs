//! Tests of the private socket, who may have it after whom, and a build replaced beneath a helper.

use super::transport::{
    DeadlineReader, Socket, SocketOwner, lifetime_gone, read_line, reclaim_socket,
};
use super::*;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

fn executable_fixture(path: &Path) -> Executable {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    fs::write(path, b"test executable").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let metadata = fs::metadata(path).unwrap();
    Executable {
        path: path.into(),
        dev: metadata.dev(),
        ino: metadata.ino(),
    }
}

#[test]
fn upgrade_ignores_missing_empty_nonexecutable_and_directory_replacements() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let executable = executable_fixture(&directory.path().join("vendetta"));
    assert!(!executable.replaced());
    let _old = fs::File::open(&executable.path).unwrap();
    fs::remove_file(&executable.path).unwrap();
    assert!(!executable.replaced());
    fs::create_dir(&executable.path).unwrap();
    assert!(!executable.replaced());
    fs::remove_dir(&executable.path).unwrap();
    fs::write(&executable.path, b"").unwrap();
    fs::set_permissions(&executable.path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!executable.replaced());
    fs::write(&executable.path, b"not executable").unwrap();
    fs::set_permissions(&executable.path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!executable.replaced());
    let replacement = executable.path.with_extension("new");
    executable_fixture(&replacement);
    fs::rename(replacement, &executable.path).unwrap();
    assert!(executable.replaced());
}

#[test]
fn bounded_lines_reject_truncation_and_overflow() {
    assert!(read_line(&mut &b"1234\n"[..], 4).is_err());
    assert!(read_line(&mut &b"123"[..], 4).is_err());
    assert_eq!(read_line(&mut &b"123\n"[..], 4).unwrap(), b"123");
}

#[test]
fn deadline_reader_bounds_silent_peer() {
    let (_client, mut server) = UnixStream::pair().unwrap();
    let mut reader = DeadlineReader {
        reader: &mut server,
        deadline: Instant::now() - Duration::from_millis(1),
    };
    assert_eq!(
        reader.read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::TimedOut
    );
}

struct SocketFixture {
    directory: PathBuf,
    path: PathBuf,
    owner: SocketOwner,
    listener: Option<UnixListener>,
}

impl SocketFixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("vendetta-bridge-test-{}", nonce().unwrap()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let path = directory.join("test.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        Self {
            directory,
            path,
            owner: SocketOwner {
                root: 42,
                root_start: "77".into(),
                helper: u32::MAX,
                helper_start: "1".into(),
                uid: uid(),
                dev: meta.dev(),
                ino: meta.ino(),
            },
            listener: Some(listener),
        }
    }
    fn provenance(&self) {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.path.with_extension("owner"))
            .unwrap();
        serde_json::to_writer(&mut file, &self.owner).unwrap();
    }
}

impl Drop for SocketFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn recovery_requires_dead_lifetime_and_refused_socket() {
    let mut fixture = SocketFixture::new();
    fixture.provenance();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
    fixture.listener.take();
    // A fork elsewhere in the test binary can hold the listener until it execs.
    let deadline = Instant::now() + Duration::from_secs(2);
    while reclaim_socket(&fixture.path, 42, "77").is_err() {
        assert!(
            Instant::now() < deadline,
            "The closed socket was never reclaimed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
}

#[test]
fn recovery_rejects_live_helpers_and_replaced_inodes() {
    let mut fixture = SocketFixture::new();
    fixture.owner.helper = std::process::id();
    fixture.owner.helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    fixture.provenance();
    fixture.listener.take();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
    let mut replacement = SocketFixture::new();
    replacement.owner.ino = replacement.owner.ino.wrapping_add(1);
    replacement.provenance();
    replacement.listener.take();
    assert!(reclaim_socket(&replacement.path, 42, "77").is_err());
    assert!(replacement.path.exists());
}

#[test]
fn a_new_helper_retires_the_live_one_a_reloaded_mod_left() {
    // This test process stands for the program; its child for the helper
    // the plugin before the reload started, still running.
    let root = std::process::id();
    let root_start = vendetta_protocol_rt::process::process_start(root);
    let mut earlier = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let mut fixture = SocketFixture::new();
    fixture.owner.root = root;
    fixture.owner.root_start = root_start.clone();
    fixture.owner.helper = earlier.id();
    fixture.owner.helper_start = vendetta_protocol_rt::process::process_start(earlier.id());
    fixture.provenance();
    fixture.listener.take();
    let reclaimed = reclaim_socket(&fixture.path, root, &root_start);
    let status = earlier.wait().unwrap();
    reclaimed.unwrap();
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(libc::SIGTERM)
    );
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
}

#[test]
fn a_live_owner_that_is_not_the_roots_child_is_left_running() {
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let mut fixture = SocketFixture::new();
    // Root 42 is not this test's child's parent.
    fixture.owner.helper = other.id();
    fixture.owner.helper_start = vendetta_protocol_rt::process::process_start(other.id());
    fixture.provenance();
    fixture.listener.take();
    let reclaimed = reclaim_socket(&fixture.path, 42, "77");
    let running = other.try_wait().unwrap().is_none();
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(reclaimed.is_err());
    assert!(running);
    assert!(fixture.path.exists());
}

#[test]
fn recovery_rejects_wrong_root_unknown_owner_and_symlinks() {
    let mut fixture = SocketFixture::new();
    fixture.listener.take();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    fixture.provenance();
    assert!(reclaim_socket(&fixture.path, 43, "77").is_err());
    assert!(reclaim_socket(&fixture.path, 42, "78").is_err());
    fs::remove_file(fixture.path.with_extension("owner")).unwrap();
    std::os::unix::fs::symlink("/dev/null", fixture.path.with_extension("owner")).unwrap();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
}

#[test]
fn helper_lifetime_distinguishes_pid_reuse_without_assuming_death() {
    let pid = std::process::id();
    let start = vendetta_protocol_rt::process::process_start(pid);
    assert!(!lifetime_gone(pid, &start).unwrap());
    assert!(lifetime_gone(pid, "0").unwrap());
    assert!(lifetime_gone(pid, "").is_err());
}

#[test]
fn recovery_removes_proven_stale_orphan_and_allows_rebind() {
    let mut fixture = SocketFixture::new();
    fixture.provenance();
    fixture.listener.take();
    fs::remove_file(&fixture.path).unwrap();
    let socket = Socket::bind(
        fixture.path.clone(),
        42,
        "77",
        &vendetta_protocol_rt::process::process_start(std::process::id()),
    )
    .unwrap();
    assert!(socket.path.exists());
    assert!(socket.path.with_extension("owner").exists());
    drop(socket);
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
}

#[test]
fn orphan_recovery_preserves_live_unknown_and_wrong_root_provenance() {
    let mut live = SocketFixture::new();
    live.owner.helper = std::process::id();
    live.owner.helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    live.provenance();
    live.listener.take();
    fs::remove_file(&live.path).unwrap();
    assert!(reclaim_socket(&live.path, 42, "77").is_err());
    assert!(live.path.with_extension("owner").exists());
    let mut stale = SocketFixture::new();
    stale.provenance();
    stale.listener.take();
    fs::remove_file(&stale.path).unwrap();
    assert!(reclaim_socket(&stale.path, 43, "77").is_err());
    assert!(stale.path.with_extension("owner").exists());
    fs::remove_file(stale.path.with_extension("owner")).unwrap();
    std::os::unix::fs::symlink(
        stale.directory.join("missing"),
        stale.path.with_extension("owner"),
    )
    .unwrap();
    assert!(reclaim_socket(&stale.path, 42, "77").is_err());
    assert!(
        fs::symlink_metadata(stale.path.with_extension("owner"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// A program may kill a helper with the plugin it unloads, at any moment: what it had begun to bind once
/// kept every later one of that program from starting.
#[test]
fn what_a_helper_killed_as_it_binds_leaves_stops_no_later_one() {
    let whole = br#"{"root":42,"root_start":"77","helper":15543,"helper_start":"17985"#;
    for note in [None, Some(&whole[..0]), Some(&whole[..])] {
        for socket in [true, false] {
            if note.is_none() && !socket {
                continue;
            }
            let mut fixture = SocketFixture::new();
            let owner = fixture.path.with_extension("owner");
            if let Some(note) = note {
                fs::write(&owner, note).unwrap();
                fs::set_permissions(&owner, fs::Permissions::from_mode(0o600)).unwrap();
            }
            if !socket {
                fs::remove_file(&fixture.path).unwrap();
            }
            let bind = || Socket::bind(fixture.path.clone(), 42, "77", "9");
            // Just made, it may be another's that still starts; so may one that takes connections.
            assert!(bind().is_err());
            for path in [&owner, &fixture.path] {
                if path.exists() {
                    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
                    let old = [libc::timeval {
                        tv_sec: 1_000_000_000,
                        tv_usec: 0,
                    }; 2];
                    // SAFETY: a path that ends in a zero, and two times.
                    assert_eq!(unsafe { libc::utimes(path.as_ptr(), old.as_ptr()) }, 0);
                }
            }
            if socket {
                assert!(bind().is_err() && fixture.path.exists());
            }
            drop(fixture.listener.take());
            // Closed, macOS takes a moment to refuse its connections.
            let deadline = Instant::now() + Duration::from_secs(5);
            let bound = loop {
                match Socket::bind(fixture.path.clone(), 42, "77", "9") {
                    Ok(bound) => break bound,
                    Err(error) => assert!(Instant::now() < deadline, "{error}"),
                }
                std::thread::yield_now();
            };
            let note: SocketOwner = serde_json::from_slice(&fs::read(&owner).unwrap()).unwrap();
            assert_eq!((note.root, note.ino), (42, bound.ino));
            // Nothing else stays beside them.
            assert_eq!(fs::read_dir(&fixture.directory).unwrap().count(), 2);
            drop(bound);
            assert_eq!(fs::read_dir(&fixture.directory).unwrap().count(), 0);
        }
    }
}

/// Waits until a closed socket refuses connections: a fork elsewhere in
/// the test binary can hold its listener until it execs.
fn closed(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let refused = std::os::unix::net::UnixStream::connect(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused);
        if refused {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "The closed socket kept accepting"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn companion_fixture(helper_matches: bool) -> (SocketFixture, PathBuf) {
    let mut fixture = SocketFixture::new();
    let external = fixture.directory.join("claude-42-77.sock");
    fs::rename(&fixture.path, &external).unwrap();
    fixture.path = external;
    fixture.provenance();
    fixture.listener.take();
    closed(&fixture.path);
    let control = fixture.directory.join(format!(
        "claude-control-{}-{}.sock",
        fixture.owner.helper, fixture.owner.helper_start
    ));
    let listener = UnixListener::bind(&control).unwrap();
    fs::set_permissions(&control, fs::Permissions::from_mode(0o600)).unwrap();
    let metadata = fs::symlink_metadata(&control).unwrap();
    let owner = SocketOwner {
        root: 42,
        root_start: "77".into(),
        helper: if helper_matches {
            fixture.owner.helper
        } else {
            std::process::id()
        },
        helper_start: fixture.owner.helper_start.clone(),
        uid: uid(),
        dev: metadata.dev(),
        ino: metadata.ino(),
    };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(control.with_extension("owner"))
        .unwrap();
    serde_json::to_writer(&mut file, &owner).unwrap();
    drop(listener);
    closed(&control);
    (fixture, control)
}

#[test]
fn external_recovery_reclaims_exact_dead_control_companion() {
    let (fixture, control) = companion_fixture(true);
    reclaim_socket(&fixture.path, 42, "77").unwrap();
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
    assert!(!control.exists());
    assert!(!control.with_extension("owner").exists());
}

#[test]
fn companion_replacement_is_preserved_with_external_provenance() {
    let (fixture, control) = companion_fixture(false);
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
    assert!(fixture.path.with_extension("owner").exists());
    assert!(control.exists());
    assert!(control.with_extension("owner").exists());
}
