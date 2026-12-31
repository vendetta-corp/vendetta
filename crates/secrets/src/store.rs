//! What the worker keeps of secrets on disk, in `secrets/` (0700) under the
//! state directory, every file 0600: grants (`grants.json`), the audit
//! (`audit.jsonl`, the newest [`AUDIT_KEPT`]), the apps' policy
//! (`policy.json`), and the config the owner confirmed (`confirmed.json`).
//! No value is ever among them.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use vendetta_protocol::secrets::{
    AUDIT_KEPT, AuditEntry, ConfigReference, Grant, Policy, ProviderClaim, Scope, Subject,
};

const GRANTS: &str = "grants.json";
const AUDIT: &str = "audit.jsonl";
const POLICY: &str = "policy.json";
const CONFIRMED: &str = "confirmed.json";
const PENDING: &str = "pending.json";
/// The audit is cut back to [`AUDIT_KEPT`] once it holds this many.
const AUDIT_TRIM: usize = AUDIT_KEPT + AUDIT_KEPT / 10;
/// The largest store file read.
const MAX_FILE: u64 = 16 * 1024 * 1024;

/// What the owner confirmed of config's secrets: its `[secrets]` and its
/// `{ secret }` references, each at its plugin and path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Confirmed {
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub references: Vec<ConfigReference>,
    /// Providers the owner confirmed, each with the command it runs.
    #[serde(default)]
    pub providers: Vec<ProviderClaim>,
    /// Each plugin of the coordinator's whose cards wait to come back, or came
    /// back, as `coordinator-NAME`, with the id of the off it is about: it
    /// waits while `policy` has it off.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub coordinator_off: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantsFile {
    #[serde(default)]
    grants: Vec<Grant>,
}

/// What the owner was already told or denied for pending config secrets,
/// by pending hash, and what others told the worker they read, so a restart
/// never alerts anew for what still waits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denied: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Told>,
    /// What of it nobody told again in time: the question that went with it is
    /// the same one once they do.
    #[serde(default, skip_serializing_if = "Told::is_empty")]
    pub silent: Told,
}

/// What others told the worker last, which they tell late after a restart:
/// until then the owner's question stays as it was.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Told {
    /// The coordinator's references; `None` when it told none.
    #[serde(default)]
    pub coordinator: Option<Vec<ConfigReference>>,
    /// Each plugin's declared references, with the command it ran.
    #[serde(default)]
    pub declared: BTreeMap<String, Vec<ConfigReference>>,
    /// The providers that wait for the owner.
    #[serde(default)]
    pub providers: Vec<ProviderClaim>,
}

impl Told {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub(crate) struct Store {
    dir: PathBuf,
    pub grants: Vec<Grant>,
    /// The once grants a read has claimed: covering nothing else, and not on disk, but
    /// still here to be revoked, or given back when nobody gets the values.
    claimed: Vec<String>,
    pub app: Policy,
    pub confirmed: Confirmed,
    /// Whether `confirmed` holds what the last save of it couldn't write.
    pub confirmed_unsaved: bool,
    pub pending: PendingState,
    /// The next audit entry's `seq`.
    next_seq: u64,
    /// Lines in the audit file now.
    audit_lines: usize,
}

impl Store {
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("Create {}", dir.display()))?;
        let grants = read::<GrantsFile>(&dir.join(GRANTS))?
            .unwrap_or_default()
            .grants;
        let app = read::<Policy>(&dir.join(POLICY))?.unwrap_or_default();
        let confirmed = read::<Confirmed>(&dir.join(CONFIRMED))?.unwrap_or_default();
        let pending_path = dir.join(PENDING);
        let pending = match read::<PendingState>(&pending_path) {
            Ok(Some(pending)) => pending,
            Ok(None) => PendingState::default(),
            Err(_) => {
                eprintln!(
                    "vendetta: {} unreadable; starting empty",
                    pending_path.display()
                );
                PendingState::default()
            }
        };
        let entries = audit_entries(&dir.join(AUDIT))?;
        Ok(Self {
            dir: dir.to_owned(),
            grants,
            claimed: Vec::new(),
            app,
            confirmed,
            confirmed_unsaved: false,
            pending,
            next_seq: entries.last().map_or(1, |entry| entry.seq + 1),
            audit_lines: entries.len(),
        })
    }

    pub(crate) fn save_grants(&self) -> Result<()> {
        write(
            &self.dir.join(GRANTS),
            &GrantsFile {
                grants: self.free_for(&[]).cloned().collect(),
            },
        )
    }

    /// The grants a read may use: not one another read claimed. A read that claimed its
    /// `own` once grants already uses no other once grant.
    pub(crate) fn free_for(&self, own: &[String]) -> impl Iterator<Item = &Grant> {
        self.grants.iter().filter(move |grant| {
            if own.is_empty() {
                !self.claimed.contains(&grant.id)
            } else {
                grant.scope != Scope::Once || own.contains(&grant.id)
            }
        })
    }

    /// Claims the once grants `ids`, free now, for one read: all, or on an error none.
    pub(crate) fn claim(&mut self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let before = self.claimed.len();
        self.claimed.extend_from_slice(ids);
        self.save_grants()
            .inspect_err(|_| self.claimed.truncate(before))
    }

    /// Whether every one of `ids`, claimed for a read, was neither revoked nor ended since.
    pub(crate) fn still_claimed(&self, ids: &[String], now_ms: u64) -> bool {
        ids.iter().all(|id| {
            self.grants
                .iter()
                .any(|grant| grant.id == *id && grant.expires_ms.is_none_or(|end| end > now_ms))
        })
    }

    /// The read that claimed `ids` ended: all are `used`, or as they were before.
    pub(crate) fn unclaim(&mut self, ids: &[String], used: bool) -> Result<()> {
        self.claimed.retain(|claimed| !ids.contains(claimed));
        if used {
            self.grants.retain(|grant| !ids.contains(&grant.id));
        }
        self.save_grants()
    }

    pub(crate) fn save_app(&self) -> Result<()> {
        write(&self.dir.join(POLICY), &self.app)
    }

    pub(crate) fn save_confirmed(&mut self) -> Result<()> {
        let saved = write(&self.dir.join(CONFIRMED), &self.confirmed);
        self.confirmed_unsaved = saved.is_err();
        saved
    }

    pub(crate) fn save_pending(&self) -> Result<()> {
        write(&self.dir.join(PENDING), &self.pending)
    }

    /// Appends `entry` with the next `seq`, and cuts the file back to the
    /// newest [`AUDIT_KEPT`] now and then.
    pub(crate) fn audit(&mut self, mut entry: AuditEntry) -> Result<u64> {
        entry.seq = self.next_seq;
        let path = self.dir.join(AUDIT);
        let mut line = serde_json::to_vec(&entry)?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(&line)?;
        self.next_seq += 1;
        self.audit_lines += 1;
        if self.audit_lines >= AUDIT_TRIM {
            let entries = audit_entries(&path)?;
            let kept = &entries[entries.len().saturating_sub(AUDIT_KEPT)..];
            let mut text = Vec::new();
            for entry in kept {
                serde_json::to_writer(&mut text, entry)?;
                text.push(b'\n');
            }
            write_bytes(&path, &text)?;
            self.audit_lines = kept.len();
        }
        Ok(entry.seq)
    }

    /// The newest entries with `seq` below `before`, newest first, at most
    /// `limit`, and whether older ones remain.
    pub(crate) fn audit_page(
        &self,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<AuditEntry>, bool)> {
        let mut entries: Vec<AuditEntry> = audit_entries(&self.dir.join(AUDIT))?
            .into_iter()
            .filter(|entry| before.is_none_or(|before| entry.seq < before))
            .collect();
        entries.reverse();
        let more = entries.len() > limit;
        entries.truncate(limit);
        Ok((entries, more))
    }

    /// Drops grants past their end, and conversation grants `gone` names;
    /// whether any went.
    pub(crate) fn prune(&mut self, now_ms: u64, gone: impl Fn(&str) -> bool) -> bool {
        let before = self.grants.len();
        self.grants.retain(|grant| {
            grant.expires_ms.is_none_or(|end| end > now_ms)
                && !matches!(&grant.subject, Subject::Conversation { key } if gone(key))
        });
        self.grants.len() != before
    }

    /// Moves conversation grants from each process key to the conversation
    /// its provider named; whether any moved.
    pub(crate) fn rename(&mut self, pairs: &[(String, String)]) -> bool {
        let mut changed = false;
        for grant in &mut self.grants {
            if let Subject::Conversation { key } = &mut grant.subject
                && let Some((_, to)) = pairs.iter().find(|(from, to)| from == key && from != to)
            {
                key.clone_from(to);
                changed = true;
            }
        }
        changed
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(meta) => anyhow::ensure!(meta.len() <= MAX_FILE, "{} is too large", path.display()),
    }
    let text = fs::read(path)?;
    Ok(Some(
        serde_json::from_slice(&text).with_context(|| format!("Read {}", path.display()))?,
    ))
}

/// Every readable entry, oldest first; a damaged line is skipped.
fn audit_entries(path: &Path) -> Result<Vec<AuditEntry>> {
    let file = match fs::File::open(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    Ok(BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect())
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_bytes(path, &serde_json::to_vec_pretty(value)?)
}

/// Replaces `path` whole with a 0600 file, on disk for good once this returns: a grant
/// used up stays so after a power cut.
fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    let folder = path.parent().context("A store file has a folder")?;
    fs::File::open(folder)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use vendetta_protocol::secrets::{Access, Actor, AuditAction, Scope};

    fn grant(id: &str, key: &str, expires_ms: Option<u64>) -> Grant {
        Grant {
            id: id.into(),
            subject: Subject::Conversation { key: key.into() },
            access: Access::Read,
            scope: Scope::Session,
            items: Vec::new(),
            created_ms: 1,
            expires_ms,
            request: "r".into(),
        }
    }

    fn entry() -> AuditEntry {
        AuditEntry {
            seq: 0,
            at_ms: 1,
            action: AuditAction::Policy,
            actor: Actor::Owner,
            items: Vec::new(),
            granted: None,
            also: Vec::new(),
            scope: None,
            program: None,
            origin: None,
            access: None,
            label: None,
            reason: None,
            person: None,
            outcome: "ok".into(),
        }
    }

    #[test]
    fn files_are_private_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets");
        let mut store = Store::open(&path).unwrap();
        store.grants.push(grant("g1", "conv", None));
        store.save_grants().unwrap();
        store.audit(entry()).unwrap();
        store.audit(entry()).unwrap();
        let mode = |name: &str| fs::metadata(path.join(name)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(""), 0o700);
        assert_eq!(mode(GRANTS), 0o600);
        assert_eq!(mode(AUDIT), 0o600);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.grants.len(), 1);
        assert_eq!(store.next_seq, 3);
        let (page, more) = store.audit_page(None, 1).unwrap();
        assert_eq!((page[0].seq, more), (2, true));
        let (page, more) = store.audit_page(Some(2), 10).unwrap();
        assert_eq!((page[0].seq, more), (1, false));
    }

    #[test]
    fn the_audit_keeps_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for _ in 0..AUDIT_TRIM {
            store.audit(entry()).unwrap();
        }
        let (page, more) = store.audit_page(None, AUDIT_KEPT + 5).unwrap();
        assert_eq!(page.len(), AUDIT_KEPT);
        assert!(!more);
        assert_eq!(page[0].seq, AUDIT_TRIM as u64);
    }

    #[test]
    fn grants_follow_their_conversation_and_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store.grants = vec![
            grant("a", "process", None),
            grant("b", "other", Some(10)),
            grant("c", "deleted", None),
        ];
        assert!(store.rename(&[("process".into(), "conversation".into())]));
        assert!(
            matches!(&store.grants[0].subject, Subject::Conversation { key } if key == "conversation")
        );
        assert!(store.prune(10, |key| key == "deleted"));
        assert_eq!(
            store
                .grants
                .iter()
                .map(|g| g.id.as_str())
                .collect::<Vec<_>>(),
            ["a"]
        );
    }
}
