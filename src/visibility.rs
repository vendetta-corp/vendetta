use crate::{codex::process_start, tmux::Tmux};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Deserialize, Serialize)]
struct Record {
    pid: u32,
    start: String,
    tty: PathBuf,
    client: Option<String>,
}

/// Advertise only full chooser instances, including popups without tmux panes.
pub struct Chooser(PathBuf);

impl Chooser {
    pub fn new(tmux: &Tmux, client: Option<&str>) -> Result<Self> {
        let directory = crate::hud::runtime_file(tmux, "display.choosers")?;
        fs::create_dir_all(&directory)?;
        let pid = std::process::id();
        let record = Record {
            pid,
            start: process_start(pid),
            tty: fs::read_link("/proc/self/fd/0")?,
            client: client.map(str::to_owned),
        };
        let path = directory.join(format!("{pid}.json"));
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(&record)?)?;
        fs::rename(temporary, &path)?;
        Ok(Self(path))
    }
}

impl Drop for Chooser {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn live_records(directory: &std::path::Path) -> Vec<Record> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| {
            let record: Record = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            if record.start.is_empty() || process_start(record.pid) != record.start {
                // A killed chooser must not leave the panel hidden, including PID reuse.
                let _ = fs::remove_file(entry.path());
                return None;
            }
            Some(record)
        })
        .collect()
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
        && fs::read_link(format!("/proc/{}/fd/0", record.pid))
            .is_ok_and(|current| current == record.tty)
}

/// Route the physical shortcut only to the invoking client's active registered
/// chooser. A vanished/moved chooser fails closed rather than sending to a shell.
pub fn forward_master(tmux: &Tmux, client: &str) -> Result<bool> {
    const FORMAT: &str = "#{client_name}\x1f#{pane_id}\x1f#{pane_tty}";
    let clients = tmux.call(&["list-clients", "-F", FORMAT])?;
    let (pane, tty) = active_pane(&clients, client)?;
    let records = live_records(&crate::hud::runtime_file(tmux, "display.choosers")?);
    let Some(record) = chooser_for_tty(&records, tty) else {
        return Ok(false);
    };
    let current_clients = tmux.call(&["list-clients", "-F", FORMAT])?;
    ensure!(
        active_pane(&current_clients, client)? == (pane, tty) && still_on_tty(record, tty),
        "Chooser or client changed before Master focus; press the shortcut again"
    );
    tmux.call(&["send-keys", "-t", pane, "M-D"])?;
    Ok(true)
}

pub fn visible(tmux: &Tmux, directory: &std::path::Path, clients: &[(&str, &str)]) -> Result<bool> {
    let records = live_records(directory);
    if records.is_empty() {
        return Ok(false);
    }
    let panes = tmux.call(&[
        "list-panes",
        "-a",
        "-F",
        "#{window_id}\x1f#{pane_tty}\x1f#{pane_active}\x1f#{window_zoomed_flag}",
    ])?;
    for record in records {
        let mut in_pane = false;
        for fields in panes
            .lines()
            .map(|line| line.split('\x1f').collect::<Vec<_>>())
        {
            if fields.len() == 4 && record.tty == std::path::Path::new(fields[1]) {
                in_pane = true;
                if clients.iter().any(|(_, window)| *window == fields[0])
                    && (fields[3] != "1" || fields[2] == "1")
                {
                    return Ok(true);
                }
            }
        }
        // Popup terminals aren't panes. Scope them to their originating client,
        // so a chooser on a phone doesn't hide the local desktop panel.
        if !in_pane
            && clients
                .iter()
                .any(|(client, _)| record.client.as_deref() == Some(*client))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let tty = fs::read_link("/proc/self/fd/0").unwrap();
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
        let directory = tempfile::tempdir().unwrap();
        let tty = fs::read_link("/proc/self/fd/0").unwrap();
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
