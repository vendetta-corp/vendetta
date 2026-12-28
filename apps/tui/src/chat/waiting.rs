//! The owner's messages not yet seen to have arrived, kept over the chooser's end: a file each, mode
//! 0600, in `tui-waiting/` in the state directory, another computer's in a folder of their own, with
//! their clipboard images. A file goes as its message is seen to have arrived, is cancelled, or
//! fails; an image, which Send again may still need, a day later. The chooser
//! that shows a message holds its file's lock, so of several open ones a single one sends it.
use super::attach::{self, Attachment};
use super::hosts::COORDINATOR;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long an image stays without its message's file.
const IMAGES_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// One message, as the owner wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Waited {
    pub topic: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Attachment>,
    pub ts: i64,
    /// When it was first written to its server, and as which device; none while it waits to be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Default)]
pub(crate) struct Waiting {
    /// Where they are kept; none in tests that keep nothing.
    dir: Option<PathBuf>,
    /// Those this chooser shows, by client ID, each with its locked file where one could be kept.
    held: HashMap<String, Option<File>>,
}

impl Waiting {
    pub(crate) fn at(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            held: HashMap::new(),
        }
    }

    /// Those for the server on `host`, by its id; this computer's without.
    pub(crate) fn of_state(host: Option<&str>) -> Self {
        let folder = match host {
            None => "tui-waiting".to_owned(),
            Some(id)
                if id == COORDINATOR
                    || vendetta_protocol::rpc::coordinator::valid_worker_id(id) =>
            {
                format!("tui-waiting-{id}")
            }
            Some(_) => return Self::default(),
        };
        Self::at(vendetta_protocol_rt::state_directory().join(folder))
    }

    /// The messages this chooser shows of those kept.
    pub(super) fn ids(&self) -> impl Iterator<Item = &String> {
        self.held.keys()
    }

    /// Whether the message is kept over the chooser's end.
    pub(super) fn keeps(&self, client_id: &str) -> bool {
        matches!(self.held.get(client_id), Some(Some(_)))
    }

    /// Moves a clipboard image, which goes with the chooser, beside the message's file.
    pub(super) fn keep_file(&self, client_id: &str, index: usize, file: &mut Attachment) {
        let Some(dir) = self.dir.as_ref().filter(|_| file.temporary) else {
            return;
        };
        let kept = dir.join(format!("{client_id}-{index}.png"));
        let copied = kept != file.path
            && vendetta_protocol_rt::private_state_directory(dir).is_ok()
            && std::fs::read(&file.path)
                .is_ok_and(|bytes| vendetta_safe_fs::write_private_new(&kept, &bytes).is_ok());
        if copied {
            file.discard();
            file.path = kept;
        }
    }

    /// Keeps a message as it now is, until [`Self::forget`]; false when it is only held while the
    /// chooser runs.
    pub(super) fn keep(&mut self, client_id: &str, message: &Waited) -> bool {
        let file = self.dir.as_ref().and_then(|dir| {
            vendetta_protocol_rt::private_state_directory(dir).ok()?;
            write(dir, client_id, message).ok()
        });
        // One that could not be written anew stays as it was.
        if file.is_some() || !self.held.contains_key(client_id) {
            self.held.insert(client_id.to_owned(), file);
        }
        self.dir.is_none() || self.keeps(client_id)
    }

    pub(super) fn forget(&mut self, client_id: &str) {
        if let Some(Some(_)) = self.held.remove(client_id)
            && let Some(dir) = &self.dir
        {
            let _ = std::fs::remove_file(path(dir, client_id));
        }
    }

    /// The messages no open chooser shows, in the order written: those whose chat is `listed`,
    /// which this one shows from now on, and how many wait for another.
    pub(super) fn take(&mut self, listed: impl Fn(&str) -> bool) -> (Vec<(String, Waited)>, usize) {
        let (mut taken, mut others) = (Vec::new(), 0);
        let entries = (self.dir.as_ref()).and_then(|dir| std::fs::read_dir(dir).ok());
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|name| name.to_str());
            let Some(id) = name.and_then(|name| name.strip_suffix(".json")) else {
                if is_left(&path) {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            };
            if self.held.contains_key(id) {
                continue;
            }
            let Some((file, message)) = claim(&path) else {
                continue;
            };
            if listed(&message.topic) {
                self.held.insert(id.to_owned(), Some(file));
                taken.push((id.to_owned(), message));
            } else {
                others += 1;
            }
        }
        taken.sort_by(|(a, one), (b, other)| (one.ts, a).cmp(&(other.ts, b)));
        (taken, others)
    }
}

fn path(dir: &Path, client_id: &str) -> PathBuf {
    dir.join(format!("{client_id}.json"))
}

/// Whether an image, or a file never named, is of no message here: not at once, as an image comes
/// before its message's file.
fn is_left(path: &Path) -> bool {
    let own = match path.extension().and_then(|e| e.to_str()) {
        Some("png") => path.file_stem().and_then(|stem| stem.to_str()),
        Some("new") => return is_old(path),
        _ => None,
    };
    own.and_then(|stem| stem.rsplit_once('-'))
        .is_some_and(|(id, _)| !path.with_file_name(format!("{id}.json")).exists() && is_old(path))
}

fn is_old(path: &Path) -> bool {
    let changed = std::fs::metadata(path).and_then(|meta| meta.modified());
    changed.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > IMAGES_KEPT))
}

/// Locked before it has its name, so no other chooser takes it.
fn write(dir: &Path, client_id: &str, message: &Waited) -> anyhow::Result<File> {
    let new = dir.join(format!("{client_id}.new"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    let kept = (|| {
        file.lock()?;
        file.write_all(&serde_json::to_vec(message)?)?;
        file.sync_all()?;
        std::fs::rename(&new, path(dir, client_id))?;
        Ok(file)
    })();
    if kept.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    kept
}

/// The message at `path`, locked; none while another chooser shows it, or once it went.
fn claim(path: &Path) -> Option<(File, Waited)> {
    let file = File::open(path).ok()?;
    file.try_lock().ok()?;
    // Sent and removed as this one waited to read it.
    if file.metadata().ok()?.nlink() == 0 {
        return None;
    }
    let message = serde_json::from_reader(&file).ok()?;
    Some((file, message))
}

/// Why a message whose file is gone does not go.
pub(super) fn missing(file: &Attachment, error: &std::io::Error) -> String {
    format!("Could not read {}: {error}", file.name)
}

/// The clipboard images a message keeps with it.
pub(super) fn temporary(files: &[Attachment]) -> Vec<attach::Attachment> {
    files.iter().filter(|a| a.temporary).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(topic: &str, ts: i64) -> Waited {
        Waited {
            topic: topic.into(),
            text: format!("words {ts}"),
            reply_to: Some("m7".into()),
            mentions: vec![("task".into(), "9".into())],
            files: Vec::new(),
            ts,
            first_ms: None,
            device: None,
        }
    }

    #[test]
    fn a_message_is_kept_0600_and_one_chooser_takes_it() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join("state").join("tui-waiting");
        let mut first = Waiting::at(dir.clone());
        assert!(first.keep("c2", &message("t1", 2)));
        assert!(first.keep("c1", &message("t1", 1)));
        assert!(first.keep("c3", &message("gone", 3)));
        let mode = std::fs::metadata(path(&dir, "c1"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // Open still, it alone sends them.
        let mut second = Waiting::at(dir.clone());
        assert_eq!(second.take(|_| true), (Vec::new(), 0));
        first.forget("c2");
        drop(first);
        let (taken, others) = second.take(|topic| topic == "t1");
        assert_eq!(taken, [("c1".to_owned(), message("t1", 1))]);
        assert_eq!(others, 1, "its chat isn't listed");
        second.forget("c1");
        drop(second);
        let (taken, _) = Waiting::at(dir).take(|_| true);
        assert_eq!(taken, [("c3".to_owned(), message("gone", 3))]);
    }

    #[test]
    fn an_image_goes_a_day_after_its_message() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join("tui-waiting");
        let mut waiting = Waiting::at(dir.clone());
        assert!(waiting.keep("tui-1-a-1", &message("t1", 1)));
        let image = |name: &str, old: bool| {
            let path = dir.join(name);
            std::fs::write(&path, b"png").unwrap();
            if old {
                let at = std::time::SystemTime::now() - IMAGES_KEPT - Duration::from_secs(60);
                File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(at)
                    .unwrap();
            }
            path
        };
        let waits = image("tui-1-a-1-0.png", true);
        let went = image("tui-1-a-2-0.png", true);
        let new = image("tui-1-a-3-0.png", false);
        Waiting::at(dir.clone()).take(|_| true);
        assert!(waits.exists() && new.exists() && !went.exists());
    }
}
