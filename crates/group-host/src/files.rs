//! The files of a message, given to the member it asks before its turn, piece by piece.

use crate::{Groups, Home, limit, step::lock};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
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

impl<H: Home> Groups<H> {
    /// Gives the member of a turn the files of what it asks, and has its prompt name them. One that
    /// its worker doesn't take, as for a sandbox, holds up no turn: the prompt says how many there
    /// were. An error is the log's alone, and the turn is tried again.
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
        let mut left = MAX_FILES;
        for (at, row) in asks.files.clone() {
            let mut paths = Vec::new();
            for file in self.files_of(group, row)?.into_iter().take(left) {
                let Some(bytes) = self.bytes(&file)? else {
                    continue;
                };
                let piece = |file| GroupFile {
                    agent: agent.clone(),
                    group: group.to_owned(),
                    no,
                    turn: turn.clone(),
                    file,
                };
                match self.give(line, &file.media_type, &bytes, piece) {
                    Ok(path) => paths.push(path),
                    // Were its worker away, the turn itself fails next, and all is tried again.
                    Err(_) => return Ok(()),
                }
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
            let params: Value = serde_json::to_value(asked).map_err(|error| error.to_string())?;
            let came = self.home.ask(line, GroupFile::METHOD, params, limit())?;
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
