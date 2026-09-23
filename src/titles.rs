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

pub fn choose(terminal: &str, conversation: Option<&str>, project: &str, cwd: &str) -> String {
    let terminal = terminal
        .trim_start_matches(|c: char| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c))
        .trim();
    let directory = Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let generic = terminal.is_empty()
        || [project, directory, "codex", "omp"]
            .iter()
            .any(|name| terminal.eq_ignore_ascii_case(name));
    if generic {
        conversation
            .filter(|s| !s.is_empty())
            .unwrap_or(terminal)
            .into()
    } else {
        terminal.into()
    }
}

// omp prefixes its OSC title with branding, a live spinner, or an input marker.
// Consumers already supply provider and lifecycle state beside the title.
pub fn omp(terminal: &str) -> String {
    let title = terminal.trim();
    let title = title
        .strip_prefix("π ")
        .or_else(|| title.strip_prefix("\u{e22c} "))
        .unwrap_or(title);
    let title = title
        .trim_start_matches(|c: char| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c))
        .trim();
    title.strip_prefix("> ").unwrap_or(title).trim().to_owned()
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
    fn removes_omp_branding_and_spinner_but_preserves_title_content() {
        assert_eq!(omp("π ⠸ acme-art.shop"), "acme-art.shop");
        assert_eq!(omp("π acme-art.shop"), "acme-art.shop");
        assert_eq!(omp("\u{e22c} ⠋ Fix π calculation"), "Fix π calculation");
        assert_eq!(omp("Fix π calculation"), "Fix π calculation");
        assert_eq!(omp("π > Fix a > b comparison"), "Fix a > b comparison");
        assert_eq!(omp("> Fix a > b comparison"), "Fix a > b comparison");
    }
    #[test]
    fn prefers_custom_osc_titles_but_uses_conversation_name_for_project_spinners() {
        assert_eq!(
            choose(
                "⠏ project",
                Some("Fix authentication"),
                "project",
                "/work/project"
            ),
            "Fix authentication"
        );
        assert_eq!(
            choose(
                "Deploying staging",
                Some("Fix authentication"),
                "project",
                "/work/project"
            ),
            "Deploying staging"
        );
        assert_eq!(
            choose("⠏ project", None, "project", "/work/project"),
            "project"
        );
    }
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
