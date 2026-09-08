use crate::{codex::process_start, tmux::Tmux};
use anyhow::Result;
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

pub fn visible(tmux: &Tmux, directory: &std::path::Path, clients: &[(&str, &str)]) -> Result<bool> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(false);
    };
    let records: Vec<Record> = entries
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
        .collect();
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
