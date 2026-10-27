use crate::codex::process_start;
use anyhow::{Context, Result, ensure};
use muxscope_tmux::Tmux;
use muxscope_ui_common::visibility::{Record, live_records};
use std::path::PathBuf;

pub use muxscope_ui_common::visibility::Chooser;

/// The shared per-server runtime files, addressed by the chooser's tmux.
pub fn runtime_file(tmux: &Tmux, extension: &str) -> Result<PathBuf> {
    muxscope_ui_common::runtime::runtime_file(
        &muxscope_ui_common::tmux::Tmux::new(tmux.socket.clone()),
        extension,
    )
}

/// Advertise this full chooser to the desktop panel.
pub fn advertise(tmux: &Tmux, client: Option<&str>) -> Result<Chooser> {
    Chooser::new(
        &muxscope_ui_common::tmux::Tmux::new(tmux.socket.clone()),
        client,
    )
}

fn active_pane<'a>(clients: &'a str, client: &str) -> Result<(&'a str, &'a str)> {
    clients
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\x1f');
            let name = fields.next()?;
            let pane = fields.next()?;
            let tty = fields.next()?;
            (name == client && !pane.is_empty() && !tty.is_empty()).then_some((pane, tty))
        })
        .next()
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

/// Route the physical shortcut only to the invoking client's active registered
/// chooser. A vanished/moved chooser fails closed rather than sending to a shell.
pub fn forward_master(tmux: &Tmux, client: &str) -> Result<bool> {
    const FORMAT: &str = "#{client_name}\x1f#{pane_id}\x1f#{pane_tty}";
    let clients = tmux.call(&["list-clients", "-F", FORMAT])?;
    let (pane, tty) = active_pane(&clients, client)?;
    let records = live_records(&runtime_file(tmux, "display.choosers")?);
    let Some(record) = chooser_for_tty(&records, tty) else {
        return Ok(false);
    };
    let current_clients = tmux.call(&["list-clients", "-F", FORMAT])?;
    ensure!(
        active_pane(&current_clients, client)? == (pane, tty) && still_on_tty(record, tty),
        "Chooser or client changed before Master focus; press the shortcut again"
    );
    tmux.call(&["send-keys", "-t", pane, "M-A"])?;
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
        let clients = "/dev/pts/1\x1f%10\x1f/dev/pts/10\n/dev/pts/2\x1f%20\x1f/dev/pts/20\n";
        let records = vec![
            current_record("/dev/pts/11".into()), // An inactive chooser.
            current_record("/dev/pts/20".into()), // The other client's chooser.
            current_record("/dev/pts/99".into()), // A popup, not a pane TTY.
        ];
        let (pane, tty) = active_pane(clients, "/dev/pts/1").unwrap();
        assert_eq!(pane, "%10");
        assert!(chooser_for_tty(&records, tty).is_none());
        let (pane, tty) = active_pane(clients, "/dev/pts/2").unwrap();
        assert_eq!(pane, "%20");
        assert_eq!(
            chooser_for_tty(&records, tty).unwrap().tty,
            PathBuf::from("/dev/pts/20")
        );
        assert!(active_pane(clients, "/dev/pts/").is_err());
        assert!(active_pane(clients, "/dev/pts/3").is_err());
        let switched = "/dev/pts/2\x1f%21\x1f/dev/pts/21\n";
        assert_ne!(active_pane(switched, "/dev/pts/2").unwrap(), (pane, tty));
        assert!(
            chooser_for_tty(&records, active_pane(switched, "/dev/pts/2").unwrap().1).is_none()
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
