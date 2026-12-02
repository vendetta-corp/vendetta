//! Finding the Kitty processes that listen for remote control.
use crate::kitty::Instance;
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::{fs, os::unix::fs::MetadataExt};

/// Whether `pid` is `ancestor` or runs under it.
pub fn descendant(mut pid: u32, ancestor: u32) -> bool {
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        match vendetta_protocol::process::info(pid).map(|(parent, _)| parent) {
            Some(parent) if parent > 0 && parent != pid => pid = parent,
            _ => return false,
        }
    }
    false
}

/// The Kitty listening on `socket`, whose address may start with `unix:`.
pub fn at(socket: &str) -> Option<Instance> {
    let socket = socket.strip_prefix("unix:").unwrap_or(socket);
    let stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
    let (pid, _) = vendetta_protocol::process::peer(&stream).ok()?;
    Some(Instance {
        socket: socket.to_owned(),
        pid,
    })
}

/// Every Kitty of this user with a listening socket that reports to this
/// worker's state directory. The panels Vendetta's own
/// plugins draw are Kitty processes too, with private sockets, and are no terminals.
#[cfg(target_os = "linux")]
pub fn instances() -> Vec<Instance> {
    let listening = listening_sockets();
    let uid = fs::metadata("/proc/self").map(|own| own.uid()).ok();
    let own_state = vendetta_protocol::state_directory();
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if fs::metadata(entry.path()).map(|owner| owner.uid()).ok() != uid
            || fs::read_to_string(entry.path().join("comm"))
                .ok()
                .as_deref()
                .map(str::trim)
                != Some("kitty")
        {
            continue;
        }
        let command = fs::read(entry.path().join("cmdline")).unwrap_or_default();
        if command
            .split(|byte| *byte == 0)
            .any(|part| part == b"panel" || part == b"+kitten")
        {
            continue;
        }
        // A Kitty whose environment names another state directory, such as
        // an owned test's, terminals that directory's worker, never this one.
        if fs::read(entry.path().join("environ"))
            .ok()
            .and_then(|environment| vendetta_protocol::state_directory_of(&environment))
            .is_some_and(|theirs| theirs != own_state)
        {
            continue;
        }
        let Ok(descriptors) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for descriptor in descriptors.flatten() {
            let Ok(target) = fs::read_link(descriptor.path()) else {
                continue;
            };
            let Some(inode) = target
                .to_str()
                .and_then(|text| text.strip_prefix("socket:["))
                .and_then(|text| text.strip_suffix(']'))
            else {
                continue;
            };
            if let Some(socket) = listening.get(inode) {
                found.push(Instance {
                    socket: socket.clone(),
                    pid,
                });
                break;
            }
        }
    }
    found.sort_by_key(|instance| instance.pid);
    found
}

/// Only an explicit `sockets` setting finds Kitty here.
#[cfg(not(target_os = "linux"))]
pub fn instances() -> Vec<Instance> {
    Vec::new()
}

/// Listening Unix socket paths by inode.
#[cfg(target_os = "linux")]
fn listening_sockets() -> HashMap<String, String> {
    std::fs::read_to_string("/proc/net/unix")
        .map(|table| parse_unix_table(&table))
        .unwrap_or_default()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_unix_table(table: &str) -> HashMap<String, String> {
    const LISTENING: &str = "00010000";
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [_, _, _, flags, _, _, inode, path] = fields[..] else {
                return None;
            };
            (flags == LISTENING && path.starts_with('/'))
                .then(|| (inode.to_owned(), path.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listening_named_sockets_count() {
        let table = "Num RefCount Protocol Flags Type St Inode Path\n\
            0000: 00000002 00000000 00010000 0001 01 111 /tmp/kitty.sock-1\n\
            0000: 00000002 00000000 00000000 0001 03 222 /tmp/connected\n\
            0000: 00000002 00000000 00010000 0001 01 333 @abstract\n\
            0000: 00000002 00000000 00010000 0001 01 444\n";
        let sockets = parse_unix_table(table);
        assert_eq!(sockets.len(), 1);
        assert_eq!(sockets["111"], "/tmp/kitty.sock-1");
    }

    #[test]
    fn a_process_descends_from_itself_and_its_parents() {
        let own = std::process::id();
        assert!(descendant(own, own));
        let parent = vendetta_protocol::process::info(own).unwrap().0;
        assert!(descendant(own, parent));
        assert!(!descendant(parent, own));
    }
}
