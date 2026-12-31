//! The files of a message, given to the member it asks before its turn, piece by piece.

use crate::{Groups, Home, limit, step::lock};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::collections::HashMap;
use vendetta_groups::{Call, What};
use vendetta_message_log::{File, Kind};
use vendetta_protocol::{
    group_prompt::MAX_PROMPT,
    rpc::{
        Request,
        group_chats::{HARNESS, MAX_FILES},
        groups::GroupFile,
        people::{MAX_STAGED_PIECE, StageAgentFile, StagedAgentFile},
    },
};

/// Where members open the files they have, by turn: the file's row, and which of that row it is.
pub(crate) type Given = HashMap<String, HashMap<(i64, usize), String>>;

impl<H: Home> Groups<H> {
    /// Gives the member of a turn the files of what it asks, and has its prompt name them. A
    /// sandbox takes none: the prompt says how many there were. After any other error the turn is
    /// tried again, with the files that the member has by then.
    pub(crate) fn give_files(
        &self,
        line: &str,
        group: &str,
        call: &mut Call,
    ) -> Result<(), String> {
        let (agent, no) = (call.agent.clone(), call.no);
        let What::Turn { turn, asks, .. } = &mut call.what else {
            return Ok(());
        };
        let given = self.with_given(group, |given| given.get(turn).cloned());
        let given = given.flatten().unwrap_or_default();
        let mut left = MAX_FILES;
        for (at, row) in asks.files.clone() {
            let mut paths = Vec::new();
            let files = self.files_of(group, row)?.into_iter().take(left);
            for (nth, file) in files.enumerate() {
                if let Some(path) = given.get(&(row, nth)) {
                    paths.push(path.clone());
                    continue;
                }
                let bytes = self.bytes(&file)?.filter(|bytes| !bytes.is_empty());
                let Some(bytes) = bytes else {
                    continue;
                };
                let piece = |file| GroupFile {
                    agent: agent.clone(),
                    group: group.to_owned(),
                    no,
                    turn: turn.clone(),
                    file,
                };
                let path = match self.give(line, &file.media_type, &bytes, piece) {
                    Err(said) if said.starts_with("sandbox_unsupported") => return Ok(()),
                    came => came?,
                };
                self.with_given(group, |given| {
                    let given = given.entry(turn.clone()).or_default();
                    given.insert((row, nth), path.clone());
                });
                paths.push(path);
            }
            left -= paths.len();
            asks.prompt.entries[at].files = paths;
            if asks.text().len() > MAX_PROMPT {
                asks.prompt.entries[at].files.clear();
                break;
            }
        }
        Ok(())
    }

    /// The member has the files of this turn no more: they are given anew.
    pub(crate) fn files_went(&self, group: &str, turn: &str) {
        self.with_given(group, |given| given.remove(turn));
    }

    fn with_given<T>(&self, group: &str, act: impl FnOnce(&mut Given) -> T) -> Option<T> {
        let mut state = self.state();
        state.groups.get_mut(group).map(|slot| act(&mut slot.given))
    }

    fn files_of(&self, group: &str, n: i64) -> Result<Vec<File>, String> {
        let log = self.home.log().ok_or("the log is not open")?;
        let log = lock(&log);
        let row = log.chat_of(HARNESS, group).and_then(|chat| match chat {
            Some(chat) => log.between(&chat.id, &[Kind::Message], (n - 1, n + 1), 1),
            None => Ok(Vec::new()),
        });
        let row = row.map_err(|error| error.to_string())?.pop();
        Ok(row.map(|row| row.files).unwrap_or_default())
    }

    fn bytes(&self, file: &File) -> Result<Option<Vec<u8>>, String> {
        let log = self.home.log().ok_or("the log is not open")?;
        let bytes = lock(&log).file(&file.hash);
        bytes.map_err(|error| error.to_string())
    }

    /// Where the member opens a file, once it has all of it.
    fn give(
        &self,
        line: &str,
        media_type: &str,
        bytes: &[u8],
        piece: impl Fn(StageAgentFile) -> GroupFile,
    ) -> Result<String, String> {
        let extension = vendetta_media::file::extension(media_type);
        let mut upload = None;
        for (at, data) in bytes.chunks(MAX_STAGED_PIECE).enumerate() {
            let asked = piece(StageAgentFile {
                id: String::new(),
                upload: upload.take(),
                offset: (at * MAX_STAGED_PIECE) as u64,
                size: bytes.len() as u64,
                data: STANDARD.encode(data),
                video: matches!(extension, "mp4" | "mov"),
                extension: extension.to_owned(),
            });
            let of = Some((asked.group.clone(), asked.no));
            let params: Value = serde_json::to_value(asked).map_err(|error| error.to_string())?;
            let came = self.ask(line, of, GroupFile::METHOD, params, limit())?;
            let came: StagedAgentFile =
                serde_json::from_value(came).map_err(|error| error.to_string())?;
            if let Some(path) = came.path {
                return Ok(path.to_string_lossy().into_owned());
            }
            upload = Some(came.upload);
        }
        Err("the file was not taken whole".to_owned())
    }
}
