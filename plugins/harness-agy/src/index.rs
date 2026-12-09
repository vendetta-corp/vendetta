//! agy's own folders, and its conversation index
//! (`antigravity-cli/cache/conversation_metadata.json`): each conversation's
//! workspace and title, read again only when the file changes.

use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// The most of the index read.
const MAX_INDEX: u64 = 32 * 1024 * 1024;

/// `~/.gemini`, agy's folder.
pub fn gemini_home(home: Option<&Path>) -> Option<PathBuf> {
    let home = match home {
        Some(home) => home.to_owned(),
        None => PathBuf::from(vendetta_protocol::dirs::var_os("HOME")?),
    };
    Some(home.join(".gemini"))
}

/// `~/.gemini/antigravity-cli`, the CLI's data: settings, conversations, and logs.
pub fn data_dir(home: Option<&Path>) -> Option<PathBuf> {
    Some(gemini_home(home)?.join("antigravity-cli"))
}

/// One conversation as the index has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Its first workspace folder, absolute.
    pub cwd: Option<String>,
    pub title: Option<String>,
}

struct Cached {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    entries: HashMap<String, Entry>,
}

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// Conversation `id` as the index at `data` (an `antigravity-cli` folder) has it.
pub fn entry(data: &Path, id: &str) -> Option<Entry> {
    let path = data.join("cache/conversation_metadata.json");
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_INDEX {
        return None;
    }
    let modified = metadata.modified().ok();
    let mut cache = CACHE.lock().unwrap_or_else(|poison| poison.into_inner());
    let fresh = cache.as_ref().is_some_and(|cached| {
        cached.path == path && cached.modified == modified && cached.len == metadata.len()
    });
    if !fresh {
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .map(|index| parse(&index))
            .unwrap_or_default();
        *cache = Some(Cached {
            path,
            modified,
            len: metadata.len(),
            entries,
        });
    }
    cache.as_ref()?.entries.get(id).cloned()
}

/// The index's conversations by id.
pub fn parse(index: &Value) -> HashMap<String, Entry> {
    index["conversations"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, conversation)| {
            let summary = &conversation["summary"];
            let cwd = summary["WorkspaceURIs"]
                .as_array()
                .and_then(|uris| uris.first())
                .and_then(Value::as_str)
                .and_then(file_path);
            let title = summary["Title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty() && !title.chars().any(char::is_control))
                .map(|title| title.chars().take(200).collect());
            (id.clone(), Entry { cwd, title })
        })
        .collect()
}

/// The absolute path of a `file://` URI, percent-decoded.
pub fn file_path(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    (path.starts_with('/') && !path.chars().any(char::is_control)).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspaces_and_titles_come_from_the_index() {
        let index = serde_json::json!({"conversations": {
            "a": {"summary": {"WorkspaceURIs": ["file:///tmp/my%20repo"], "Title": "Fix it"}},
            "b": {"summary": {"WorkspaceURIs": [], "Title": ""}},
        }});
        let entries = parse(&index);
        assert_eq!(entries["a"].cwd.as_deref(), Some("/tmp/my repo"));
        assert_eq!(entries["a"].title.as_deref(), Some("Fix it"));
        assert_eq!(entries["b"], Entry::default());
        assert_eq!(file_path("https://x"), None);
        assert_eq!(file_path("file://relative"), None);
    }
}
