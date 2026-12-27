//! What two copies of a log are compared by: how many rows a chat has, and a hash over their keys
//! and change numbers. Every change gives its row a new number, so equal sums are equal rows, and
//! none of what they say is read.

use crate::{Copied, Log, chat_no, types::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt::Write as _};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sum {
    pub rows: i64,
    /// The newest change among them.
    pub newest: i64,
    pub hash: String,
}

/// The sums of a copy's chats, and the place it stood at then.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sums {
    pub at: Option<Position>,
    /// By the chat's id. One deleted here is not among them, one it never got has no rows.
    pub chats: BTreeMap<String, Sum>,
}

impl Log {
    pub fn sum(&self, chat: &str) -> Result<Sum> {
        let no = chat_no(&self.db, chat)?;
        let mut rows = self
            .db
            .prepare_cached("SELECT key, rev FROM row WHERE chat = ?1 ORDER BY key")?;
        let mut rows = rows.query([no])?;
        let mut sum = Sum::default();
        let mut hasher = Sha256::new();
        while let Some(row) = rows.next()? {
            let (key, rev): (i64, i64) = (row.get(0)?, row.get(1)?);
            hasher.update(key.to_le_bytes());
            hasher.update(rev.to_le_bytes());
            sum.rows += 1;
            sum.newest = sum.newest.max(rev);
        }
        if sum.rows > 0 {
            for byte in &hasher.finalize()[..16] {
                let _ = write!(sum.hash, "{byte:02x}");
            }
        }
        Ok(sum)
    }

    /// The chats with a row changed after `after`, or all with one when there is none or this log
    /// never was there.
    pub fn changed_after(&self, after: Option<&Position>) -> Result<Vec<String>> {
        let from = match after {
            None => 0,
            Some(at) => match self.changes(Some(at), 0, 0) {
                Ok(_) => at.rev,
                Err(Error::Elsewhere(_)) => 0,
                Err(error) => return Err(error),
            },
        };
        let mut chats = self.db.prepare_cached(
            "SELECT id FROM chat WHERE no IN (SELECT chat FROM row WHERE rev > ?1) ORDER BY no",
        )?;
        let chats = chats.query_map([from], |row| row.get(0))?;
        Ok(chats.collect::<rusqlite::Result<_>>()?)
    }
}

impl Copied {
    pub fn sums(&self, chats: &[String]) -> Result<Sums> {
        let mut sums = Sums {
            at: self.stands()?,
            ..Sums::default()
        };
        for chat in chats {
            let sum = match self.log().sum(chat) {
                Err(Error::NoChat) => Sum::default(),
                Err(Error::Gone) => continue,
                sum => sum?,
            };
            sums.chats.insert(chat.clone(), sum);
        }
        Ok(sums)
    }
}
