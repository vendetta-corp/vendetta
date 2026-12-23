//! Reading final replies by their references, many in one call: each record
//! where it was, else looked for, one pass over a file for all that moved.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    ops::ControlFlow,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

use super::super::{Kit, back};
use super::scan::stands;
use super::{MAX_LINE_BYTES, NOFOLLOW, NONBLOCK};
use crate::{ParseContext, hash_bytes, rpc::caller_left};
use vendetta_protocol::{FinalReference, NoFinal};

pub const MAX_FINAL_TEXT_BYTES: usize = 1024 * 1024;
/// How far back a record is looked for.
pub(super) const RECORD_BYTES: u64 = 512 * 1024 * 1024;
/// How long the look may take, below its calls' deadlines.
pub(crate) const RECORD_TIME: Duration = Duration::from_secs(6);

/// What `reference` says its record is of, to hash with the record itself.
fn identity_digest(reference: &FinalReference) -> Sha256 {
    let mut digest = Sha256::new();
    for part in [
        reference.provider.as_bytes(),
        reference.session_id.as_bytes(),
        reference.conversation.as_bytes(),
        reference.path.as_os_str().as_bytes(),
        reference.record_id.as_bytes(),
    ] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest
}

/// The digest of `line` as the record `reference` names, in two halves. The
/// first is of the line alone: a pass over a transcript hashes each line once,
/// however many references it looks for. The second binds the line's whole hash
/// to what the reference says of it, and no other reference's second half fits.
pub fn record_digest(reference: &FinalReference, line: &[u8]) -> String {
    digest_of(reference, &Sha256::digest(line))
}

/// [`record_digest`] of the line with the SHA-256 `line`.
fn digest_of(reference: &FinalReference, line: &[u8]) -> String {
    let bound = identity_digest(reference).chain_update(line).finalize();
    format!("{:032x}{:032x}", half(line), half(&bound))
}

/// The first half of a SHA-256.
fn half(digest: &[u8]) -> u128 {
    u128::from_be_bytes(digest[..16].try_into().expect("a SHA-256 has 32 bytes"))
}

/// What a reference came to: its reply's text, or the error [`NoFinal`] tells
/// from.
type Answer = Result<String, String>;

fn told(error: anyhow::Error) -> String {
    format!("{error:#}")
}

/// The full text of the final reply each of `references` names, in their order
/// and each on its own, never of a record that changed or is not a final.
///
/// The session's header and the digest over the whole record prove a record, so
/// nothing else of its file has to have stayed: not its inode, nor its device's
/// number, which a mount gives anew. It is read where it was, else looked for
/// from the newest record back, as a harness that rewrites its transcript moves
/// it. The digest covers the path too: a transcript moved elsewhere reads as
/// gone.
pub(crate) fn read_finals(provider: &Kit, references: &[FinalReference]) -> Vec<Answer> {
    read_finals_by(provider, references, Instant::now() + RECORD_TIME)
}

/// [`read_finals`], what it did not reach by `until` being "not now".
pub(super) fn read_finals_by(
    provider: &Kit,
    references: &[FinalReference],
    until: Instant,
) -> Vec<Answer> {
    let mut answers: Vec<Option<Answer>> = vec![None; references.len()];
    let mut files: BTreeMap<(&Path, &str), Vec<usize>> = BTreeMap::new();
    for (at, reference) in references.iter().enumerate() {
        if let Err(error) = reference.validate() {
            answers[at] = Some(Err(told(NoFinal::refused(error))));
        } else if !provider.capabilities.transcripts || reference.provider != provider.id {
            answers[at] = Some(Err(told(NoFinal::refused("Unsupported final provider"))));
        } else {
            let file = (reference.path.as_path(), reference.session_id.as_str());
            files.entry(file).or_default().push(at);
        }
    }
    let mut moved = Vec::new();
    for ((path, session_id), mut named) in files {
        let mut transcript = match Transcript::open(provider, path, session_id) {
            Ok(transcript) => transcript,
            Err(error) => {
                let error = told(error);
                for at in named {
                    answers[at] = Some(Err(error.clone()));
                }
                continue;
            }
        };
        named.retain(|&at| {
            let read = if Instant::now() >= until || caller_left() {
                Err(back::out_of_time())
            } else {
                transcript.in_place(&references[at])
            };
            answers[at] = read.map_err(told).transpose();
            answers[at].is_none()
        });
        if !named.is_empty() {
            moved.push((transcript, named));
        }
    }
    // The long ones last: what they leave no time for is asked again without
    // the rest.
    moved.sort_by_key(|(transcript, _)| transcript.len);
    for (transcript, named) in moved {
        let mut wanted: HashMap<&str, Vec<usize>> = HashMap::new();
        for at in named {
            wanted
                .entry(&references[at].digest[..32])
                .or_default()
                .push(at);
        }
        let searched = back::search(
            back::For::Finals,
            &transcript.file,
            transcript.len,
            RECORD_BYTES,
            until.saturating_duration_since(Instant::now()),
            |start, line| {
                let hash = Sha256::digest(line);
                let own = format!("{:032x}", half(&hash));
                if let Some(named) = wanted.get_mut(own.as_str()) {
                    named.retain(|&at| {
                        let reference = &references[at];
                        if digest_of(reference, &hash) != reference.digest {
                            return true;
                        }
                        answers[at] = Some(transcript.text(reference, start, line).map_err(told));
                        false
                    });
                    if named.is_empty() {
                        wanted.remove(own.as_str());
                    }
                }
                if wanted.is_empty() {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        );
        let left = searched.map_or_else(told, |()| {
            told(NoFinal::gone("its record is no longer in its transcript"))
        });
        for at in wanted.into_values().flatten() {
            answers[at] = Some(Err(left.clone()));
        }
    }
    answers
        .into_iter()
        .map(|answer| answer.expect("each reference is answered"))
        .collect()
}

/// An open transcript, its header the session's.
struct Transcript<'a> {
    provider: &'a Kit,
    file: File,
    len: u64,
}

impl<'a> Transcript<'a> {
    fn open(provider: &'a Kit, path: &Path, session_id: &str) -> Result<Self> {
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW | NONBLOCK)
            .open(path);
        let mut file = opened.map_err(|error| match error.raw_os_error() {
            // A link in its place is never followed.
            Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => {
                NoFinal::gone("its transcript is removed or moved")
            }
            _ => anyhow::Error::new(error).context("Exact final transcript is unavailable"),
        })?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || provider
                .session_metadata_file(&mut file, session_id)
                .is_none()
        {
            return Err(NoFinal::gone("its transcript is another's now"));
        }
        let len = metadata.len();
        Ok(Self {
            provider,
            file,
            len,
        })
    }

    /// The reply of the record `reference` names; `None` when it is not where
    /// it was.
    fn in_place(&mut self, reference: &FinalReference) -> Result<Option<String>> {
        let mut line = Vec::new();
        self.file.seek(SeekFrom::Start(reference.offset))?;
        BufReader::new((&mut self.file).take(MAX_LINE_BYTES as u64))
            .read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") || record_digest(reference, &line) != reference.digest {
            return Ok(None);
        }
        self.text(reference, reference.offset, &line).map(Some)
    }

    /// The reply the record `line` at `offset` holds, proven to be the one
    /// `reference` names.
    fn text(&self, reference: &FinalReference, offset: u64, line: &[u8]) -> Result<String> {
        let value: Value = serde_json::from_slice(line)
            .map_err(|_| NoFinal::refused("Invalid final transcript record"))?;
        let after = offset + line.len() as u64;
        if !stands(self.provider, &value, &self.file, after, self.len)? {
            return Err(NoFinal::refused("the agent went on past this reply"));
        }
        final_text(self.provider, reference, offset, line, &value).map_err(NoFinal::refused)
    }
}

/// The full text of the final reply `line`, read as `value`, records.
fn final_text(
    provider: &Kit,
    reference: &FinalReference,
    offset: u64,
    line: &[u8],
    value: &Value,
) -> Result<String> {
    provider.validate_record(Some(value), &reference.session_id)?;
    let (content, text_type) = provider.final_text_blocks(value);
    // A harness whose final is plain text says so by its blocks' field.
    let text_bytes: usize = match content {
        Value::String(text) => text.len(),
        content => content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == text_type)
            .filter_map(|block| block["text"].as_str())
            .map(str::len)
            .sum(),
    };
    ensure!(
        text_bytes > 0 && text_bytes <= MAX_FINAL_TEXT_BYTES,
        "Full final text exceeds the speech reference limit or is empty"
    );
    // A zero text end suppresses image/blob resolution. Only the
    // existing final-only parsers can supply speech text.
    let message = provider
        .parse_final(
            value,
            &ParseContext {
                line_start: offset,
                line_hash: hash_bytes(line),
                blob_root: None,
                text_end: 0,
            },
        )?
        .context("Referenced record is not a final answer")?;
    ensure!(
        !message.text.trim().is_empty() && message.text.len() <= MAX_FINAL_TEXT_BYTES,
        "Full final text exceeds the speech reference limit or is empty"
    );
    Ok(message.text)
}
