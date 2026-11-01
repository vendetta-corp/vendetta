use crate::{
    codex::process_start,
    host::{Host, Hosts, KeyPress, Viewport},
};
use anyhow::{Context, Result, ensure};
use muxscope_ui_common::visibility::{Record, live_records};
use std::path::{Path, PathBuf};

pub use muxscope_ui_common::visibility::Chooser;

/// The shared runtime files of the user's hosts at `socket`.
pub fn runtime_file(socket: &Path, extension: &str) -> Result<PathBuf> {
    muxscope_ui_common::runtime::runtime_file(
        &muxscope_ui_common::tmux::Tmux::new(socket),
        extension,
    )
}

/// Advertise this full chooser to the desktop panel and the worker.
pub fn advertise(socket: &Path, viewport: Option<&str>) -> Result<Chooser> {
    Chooser::new(&muxscope_ui_common::tmux::Tmux::new(socket), viewport)
}

fn active_pane<'a>(viewports: &'a [Viewport], id: &str) -> Result<(&'a str, &'a str)> {
    viewports
        .iter()
        .find(|viewport| {
            viewport.id == id && !viewport.pane.is_empty() && !viewport.pane_tty.is_empty()
        })
        .map(|viewport| (viewport.pane.as_str(), viewport.pane_tty.as_str()))
        .context("Originating client disappeared")
}

fn chooser_for_tty<'a>(records: &'a [Record], tty: &str) -> Option<&'a Record> {
    // Full-screen choosers belong to their pane TTY, not the shell's reported
    // command. Popup TTYs cannot match a pane and receive keyboard input directly.
    records
        .iter()
        .find(|record| record.tty == std::path::Path::new(tty))
}

fn still_on_tty(record: &Record, tty: &str) -> bool {
    !record.start.is_empty()
        && process_start(record.pid) == record.start
        && record.tty == std::path::Path::new(tty)
        && muxscope_protocol::process::descriptor(record.pid, 0)
            .is_some_and(|current| current == record.tty)
}

/// Route the physical shortcut only to the invoking viewport's active registered
/// chooser. A vanished/moved chooser fails closed rather than sending to a shell.
pub(crate) fn forward_master(hosts: &Hosts, viewport: &str) -> Result<bool> {
    let current = hosts.viewports();
    // A terminal routes the key itself; only a multiplexer's panes have choosers
    // that its bindings would otherwise take the key from.
    if current
        .iter()
        .any(|candidate| candidate.id == viewport && candidate.pane_tty.is_empty())
    {
        return Ok(false);
    }
    let (pane, tty) = active_pane(&current, viewport)?;
    let records = live_records(&runtime_file(hosts.socket(), "display.choosers")?);
    let Some(record) = chooser_for_tty(&records, tty) else {
        return Ok(false);
    };
    let again = hosts.viewports();
    ensure!(
        active_pane(&again, viewport)? == (pane, tty) && still_on_tty(record, tty),
        "Chooser or client changed before Master focus; press the shortcut again"
    );
    hosts.host_of(viewport)?.press(
        pane,
        &KeyPress {
            key: "A".into(),
            ctrl: false,
            alt: true,
            shift: false,
        },
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn current_record(tty: PathBuf) -> Record {
        let pid = std::process::id();
        Record {
            pid,
            start: process_start(pid),
            tty,
            client: Some("/dev/pts/origin".into()),
        }
    }

    #[test]
    fn master_forwarding_resolves_only_exact_clients_active_pane_tty() {
        let viewport = |id: &str, pane: &str, tty: &str| Viewport {
            id: id.into(),
            pane: pane.into(),
            pane_tty: tty.into(),
            ..Viewport::default()
        };
        let clients = [
            viewport("/dev/pts/1", "%10", "/dev/pts/10"),
            viewport("/dev/pts/2", "%20", "/dev/pts/20"),
        ];
        let records = vec![
            current_record("/dev/pts/11".into()), // An inactive chooser.
            current_record("/dev/pts/20".into()), // The other client's chooser.
            current_record("/dev/pts/99".into()), // A popup, not a pane TTY.
        ];
        let (pane, tty) = active_pane(&clients, "/dev/pts/1").unwrap();
        assert_eq!(pane, "%10");
        assert!(chooser_for_tty(&records, tty).is_none());
        let (pane, tty) = active_pane(&clients, "/dev/pts/2").unwrap();
        assert_eq!(pane, "%20");
        assert_eq!(
            chooser_for_tty(&records, tty).unwrap().tty,
            PathBuf::from("/dev/pts/20")
        );
        assert!(active_pane(&clients, "/dev/pts/").is_err());
        assert!(active_pane(&clients, "/dev/pts/3").is_err());
        let switched = [viewport("/dev/pts/2", "%21", "/dev/pts/21")];
        assert_ne!(active_pane(&switched, "/dev/pts/2").unwrap(), (pane, tty));
        assert!(
            chooser_for_tty(&records, active_pane(&switched, "/dev/pts/2").unwrap().1).is_none()
        );
    }

    #[test]
    fn master_forwarding_revalidates_process_lifetime_and_stdin() {
        let tty = muxscope_protocol::process::descriptor(std::process::id(), 0).unwrap();
        let mut record = current_record(tty.clone());
        let tty = tty.to_str().unwrap();
        assert!(still_on_tty(&record, tty));
        assert!(!still_on_tty(&record, "/dev/pts/different"));
        record.start.push_str("-stale");
        assert!(!still_on_tty(&record, tty));
        record.start.clear();
        assert!(!still_on_tty(&record, tty));
        record.start = process_start(record.pid);
        record.tty = "/dev/pts/reassigned".into();
        assert!(!still_on_tty(&record, "/dev/pts/reassigned"));
    }

    #[test]
    fn master_forwarding_ignores_stale_and_corrupt_registry_records() {
        let directory = crate::test_support::tempdir().unwrap();
        let tty = muxscope_protocol::process::descriptor(std::process::id(), 0).unwrap();
        let mut record = current_record(tty.clone());
        fs::write(
            directory.path().join("live.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        record.start.push_str("-previous-lifetime");
        fs::write(
            directory.path().join("stale.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        fs::write(directory.path().join("corrupt.json"), b"{").unwrap();
        let records = live_records(directory.path());
        assert_eq!(records.len(), 1);
        assert!(still_on_tty(&records[0], tty.to_str().unwrap()));
        assert!(!directory.path().join("stale.json").exists());
    }
}
