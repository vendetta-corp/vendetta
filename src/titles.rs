use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Default)]
pub struct Titles {
    offset: u64,
    names: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    thread_name: String,
}

impl Titles {
    pub fn refresh(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.offset {
            self.offset = 0;
            self.names.clear();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file.take(8 * 1024 * 1024));
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? > 0 {
            // Don't consume an entry that Codex is still writing.
            if !line.ends_with(b"\n") {
                break;
            }
            self.offset += line.len() as u64;
            if let Ok(entry) = serde_json::from_slice::<Entry>(&line) {
                self.names.insert(
                    entry.id,
                    entry
                        .thread_name
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            line.clear();
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&str> {
        self.names
            .get(id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn follows_automatic_names_and_renames_without_consuming_partial_entries() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{{\"id\":\"thread\",\"thread_name\":\"First name\"}}").unwrap();
        let mut titles = Titles::default();
        titles.refresh(file.path()).unwrap();
        assert_eq!(titles.get("thread"), Some("First name"));
        write!(file, "{{\"id\":\"thread\",\"thread_name\":\"New title\"").unwrap();
        titles.refresh(file.path()).unwrap();
        assert_eq!(titles.get("thread"), Some("First name"));
        writeln!(file, "}}").unwrap();
        titles.refresh(file.path()).unwrap();
        assert_eq!(titles.get("thread"), Some("New title"));
    }
}
