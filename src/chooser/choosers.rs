//! The full choosers open now, each as it announced itself on its own
//! connection (`chooser_shown`): its process, the terminal on its standard
//! input, and the viewport a popup started from. They go with their
//! connection. Desktop panels hide by them (`window_viewports`), and the
//! Master key in a viewport where one shows is the chooser's to act on.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_agents::agents::discovery::process_start;
use vendetta_agents::terminals::terminal::{Terminals, Viewport};

/// A chooser that shows, as the worker saw its process when it announced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) pid: u32,
    pub(crate) start: String,
    pub(crate) tty: PathBuf,
    pub(crate) client: Option<String>,
}

vendetta_instance::instance_local! {
    /// The choosers shown, by the connection that announced each.
    static SHOWN: Mutex<BTreeMap<u64, Record>> = Mutex::new(BTreeMap::new());
}

/// The chooser `pid` shows, on connection `connection`: its terminal is
/// the one on its standard input, as the kernel says, never the caller.
pub(crate) fn show(connection: u64, pid: u32, client: Option<String>) -> Result<()> {
    let start = process_start(pid);
    ensure!(!start.is_empty(), "The chooser's process is gone");
    let tty = vendetta_protocol::process::descriptor(pid, 0)
        .filter(|tty| tty.starts_with("/dev/"))
        .context("A chooser shows on a terminal; this process has none")?;
    SHOWN.lock().unwrap().insert(
        connection,
        Record {
            pid,
            start,
            tty,
            client,
        },
    );
    Ok(())
}

/// The chooser on `connection` closed; whether one showed.
pub(crate) fn hide(connection: u64) -> bool {
    SHOWN.lock().unwrap().remove(&connection).is_some()
}

/// The choosers that show and still run as they announced.
pub(crate) fn live() -> Vec<Record> {
    SHOWN
        .lock()
        .unwrap()
        .values()
        .filter(|record| process_start(record.pid) == record.start)
        .cloned()
        .collect()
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

/// A full chooser belongs to its pane's terminal; a popup's matches no pane
/// and has the keyboard itself.
fn chooser_for_tty<'a>(records: &'a [Record], tty: &str) -> Option<&'a Record> {
    records.iter().find(|record| record.tty == Path::new(tty))
}

fn still_on_tty(record: &Record, tty: &str) -> bool {
    !record.start.is_empty()
        && process_start(record.pid) == record.start
        && record.tty == Path::new(tty)
        && vendetta_protocol::process::descriptor(record.pid, 0)
            .is_some_and(|current| current == record.tty)
}

/// The chooser in `viewport`'s active pane, which the Master key there is
/// for: none in a terminal that routes the key itself, or where none shows.
/// A chooser or pane that changed meanwhile fails closed.
pub(crate) fn in_viewport(terminals: &Terminals, viewport: &str) -> Result<Option<u32>> {
    let current = terminals.viewports();
    if current
        .iter()
        .any(|candidate| candidate.id == viewport && candidate.pane_tty.is_empty())
    {
        return Ok(None);
    }
    let (pane, tty) = active_pane(&current, viewport)?;
    let records = live();
    let Some(record) = chooser_for_tty(&records, tty) else {
        return Ok(None);
    };
    let again = terminals.viewports();
    ensure!(
        active_pane(&again, viewport)? == (pane, tty) && still_on_tty(record, tty),
        "Chooser or client changed before Master focus; press the shortcut again"
    );
    Ok(Some(record.pid))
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
    fn the_master_key_finds_only_the_chooser_in_its_clients_active_pane() {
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
    fn a_chooser_must_still_run_on_its_terminal() {
        let Some(tty) = vendetta_protocol::process::descriptor(std::process::id(), 0) else {
            return;
        };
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
    fn a_chooser_shows_until_its_connection_ends_and_only_while_it_runs() {
        let connection = u64::MAX - 7;
        let me = std::process::id();
        SHOWN.lock().unwrap().insert(
            connection,
            Record {
                pid: me,
                start: process_start(me),
                tty: "/dev/pts/77".into(),
                client: None,
            },
        );
        SHOWN.lock().unwrap().insert(
            connection - 1,
            Record {
                pid: me,
                start: "another lifetime".into(),
                tty: "/dev/pts/78".into(),
                client: None,
            },
        );
        let shown = live();
        assert!(
            shown
                .iter()
                .any(|record| record.tty == Path::new("/dev/pts/77"))
        );
        assert!(
            !shown
                .iter()
                .any(|record| record.tty == Path::new("/dev/pts/78"))
        );
        assert!(hide(connection) && hide(connection - 1));
        assert!(!hide(connection));
    }
}
