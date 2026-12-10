//! A final reply's linked documents on a chat service, which keeps no copy:
//! each is checked when its reply renders and read again, unchanged, when
//! it is sent.
use crate::app_wire;
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path, path::PathBuf};
use vendetta_media::video::Refusal;

/// Documents remembered between their check and their send.
const MAX_PENDING: usize = 256;

/// One document as checked.
#[derive(Clone)]
struct Checked {
    path: PathBuf,
    result: Result<app_wire::BlobRef, Refusal>,
}

/// A document read for sending: its bytes, type, and name.
pub struct LinkedFile {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub name: String,
}

/// The documents a chat service attaches, `limit` bytes each at most.
pub struct LinkedFiles {
    limit: u64,
    /// By reply anchor and path: decided once, so a reply renders the same
    /// parts each time it is delivered.
    checked: HashMap<(String, PathBuf), Checked>,
}

impl LinkedFiles {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            checked: HashMap::new(),
        }
    }

    /// Checks a linked document: its blob names it by its contents' hash.
    pub fn pin(
        &mut self,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
    ) -> Result<app_wire::BlobRef, Refusal> {
        if kind != vendetta_media::video::Linked::File {
            return Err(Refusal::Unsupported);
        }
        let key = (anchor.to_owned(), path.to_owned());
        if let Some(checked) = self.checked.get(&key) {
            return checked.result.clone();
        }
        let result =
            vendetta_media::file::read(path, self.limit).map(|(bytes, mime)| app_wire::BlobRef {
                id: id(&bytes),
                mime: mime.to_owned(),
                size: bytes.len() as u32,
                width: None,
                height: None,
                file_name: name(path),
                duration: None,
                duration_ms: None,
                frame_rate: None,
                subtitles: Vec::new(),
            });
        if self.checked.len() >= MAX_PENDING {
            self.checked.clear();
        }
        self.checked.insert(
            key,
            Checked {
                path: path.to_owned(),
                result: result.clone(),
            },
        );
        result
    }

    /// Reads a pinned document again for sending; it must be what was
    /// checked. A refusal here sends nothing.
    pub fn read(&self, anchor: &str, blob: &app_wire::BlobRef) -> Result<LinkedFile> {
        let checked = self
            .checked
            .iter()
            .find(|((at, _), checked)| {
                at == anchor && checked.result.as_ref().is_ok_and(|kept| kept.id == blob.id)
            })
            .map(|(_, checked)| checked)
            .ok_or(crate::Refused { retry_after: None })?;
        let (bytes, mime) = vendetta_media::file::read(&checked.path, self.limit)
            .map_err(|_| crate::Refused { retry_after: None })?;
        ensure!(id(&bytes) == blob.id, crate::Refused { retry_after: None });
        Ok(LinkedFile {
            bytes,
            mime: mime.to_owned(),
            name: blob.file_name.clone().unwrap_or_else(|| "file".into()),
        })
    }
}

fn id(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("f-{}", &hex[..32])
}

/// A file name safe for a multipart header: its control characters, quotes,
/// and backslashes replaced.
fn name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    Some(
        name.chars()
            .map(|ch| {
                if ch.is_control() || matches!(ch, '"' | '\\') {
                    '_'
                } else {
                    ch
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_media::video::Linked;

    #[test]
    fn sends_only_what_was_checked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Plan \"v2\".pdf");
        std::fs::write(&path, b"%PDF-1.7 plan").unwrap();
        let mut files = LinkedFiles::new(1024);
        let blob = files.pin("a1", Linked::File, &path).unwrap();
        assert_eq!(blob.mime, "application/pdf");
        assert_eq!(blob.file_name.as_deref(), Some("Plan _v2_.pdf"));
        // Decided once per reply.
        assert_eq!(files.pin("a1", Linked::File, &path).unwrap(), blob);
        let file = files.read("a1", &blob).unwrap();
        assert_eq!(file.bytes, b"%PDF-1.7 plan");
        // Changed since: nothing is sent, and the refusal is settled.
        std::fs::write(&path, b"%PDF-1.7 other").unwrap();
        let error = files.read("a1", &blob).err().unwrap();
        assert!(error.downcast_ref::<crate::Refused>().is_some());
        assert!(files.read("a2", &blob).is_err());
        // Videos stay links on a chat service; past the limit, a file does too.
        assert_eq!(
            files.pin("a3", Linked::Video, &path).err(),
            Some(Refusal::Unsupported)
        );
        std::fs::write(dir.path().join("big.txt"), vec![b'a'; 2048]).unwrap();
        assert_eq!(
            files
                .pin("a3", Linked::File, &dir.path().join("big.txt"))
                .err(),
            Some(Refusal::TooLargeHere)
        );
    }
}
