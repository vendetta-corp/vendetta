//! Where Claude Code keeps what a conversation needs besides its own folders: its plan, and the
//! memory its project's conversations share. As Claude Code 2.1.358 names them.

use icu_normalizer::ComposingNormalizerBorrowed;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

/// How much of a transcript's end is looked through for its plan's name. Claude writes it in every
/// record from the first plan on; where none is in there, a later look finds it.
const END: u64 = 256 * 1024;
/// A longer folder name is cut there, and ends with a hash of the whole path.
const LONGEST: usize = 200;

/// The plan of the conversation, and those of its subagents.
pub(crate) fn plans(root: &Path, transcript: &Path) -> Vec<PathBuf> {
    let Some(slug) = slug(transcript) else {
        return Vec::new();
    };
    let (own, agents) = (format!("{slug}.md"), format!("{slug}-agent-"));
    let entries = fs::read_dir(root.join("plans"));
    let entries = entries.into_iter().flatten().flatten();
    let its = |path: &PathBuf| {
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| name == own || name.starts_with(&agents))
    };
    entries.map(|entry| entry.path()).filter(its).collect()
}

fn slug(transcript: &Path) -> Option<String> {
    let file = fs::File::open(transcript).ok()?;
    let size = file.metadata().ok()?.len();
    let from = size.saturating_sub(END);
    let mut end = vec![0; (size - from) as usize];
    file.read_exact_at(&mut end, from).ok()?;
    let slug = end.rsplit(|byte| *byte == b'\n').find_map(|line| {
        let record: Value = serde_json::from_slice(line).ok()?;
        Some(record["slug"].as_str()?.to_owned())
    })?;
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    (!slug.is_empty() && slug.chars().all(plain)).then_some(slug)
}

/// Where a file of conversation `id` named so below another computer's folder goes below this one's,
/// whose conversations are in `projects`. Its transcript keeps the folder it was in, as Claude finds
/// one in any; a plan is only a plan.
pub(crate) fn place(projects: &Path, name: &Path, id: &str) -> Option<PathBuf> {
    let parts: Option<Vec<&str>> = name.iter().map(|part| part.to_str()).collect();
    let its = match parts?.as_slice() {
        ["projects", _, file] => file.strip_suffix(".jsonl") == Some(id),
        ["projects", _, folder, _, ..] => *folder == id,
        ["file-history" | "tasks" | "uploads", folder, _, ..] => *folder == id,
        ["plans", plan] => plan.ends_with(".md"),
        _ => false,
    };
    its.then(|| Some(projects.parent()?.join(name)))?
}

/// The folder of `project`'s memory.
pub(crate) fn memory(root: &Path, project: &Path) -> Option<PathBuf> {
    let name = folder_name(project.to_str()?);
    Some(root.join("projects").join(name).join("memory"))
}

/// What Claude calls the folder of its conversations in `path`. It counts in UTF-16.
fn folder_name(path: &str) -> String {
    let path = ComposingNormalizerBorrowed::new_nfc().normalize(path);
    let units: Vec<u16> = path.encode_utf16().collect();
    let plain = |unit: &u16| match u8::try_from(*unit) {
        Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
        _ => '-',
    };
    let mut name: String = units.iter().map(plain).collect();
    if name.len() > LONGEST {
        let hash = units.iter().fold(0_i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(*unit))
        });
        name.truncate(LONGEST);
        name.push('-');
        name += &base36(hash.unsigned_abs());
    }
    name
}

fn base36(mut number: u32) -> String {
    let mut digits = Vec::new();
    loop {
        digits.extend(char::from_digit(number % 36, 36));
        number /= 36;
        if number == 0 {
            return digits.into_iter().rev().collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Claude Code 2.1.358 named them when tried.
    #[test]
    fn folders_are_named_as_claude_names_them() {
        let long = format!(
            "/private/tmp/pp/mem/r/{}/{}",
            "l".repeat(110),
            "m".repeat(110)
        );
        let cut = format!(
            "-private-tmp-pp-mem-r-{}-{}-q0ojoc",
            "l".repeat(110),
            "m".repeat(67)
        );
        for (path, name) in [
            ("/tmp/r/a_repo.x", "-tmp-r-a-repo-x"),
            ("/tmp/a😀b", "-tmp-a--b"),
            // A letter and its mark apart, as macOS may give them, are one.
            ("/tmp/\u{438}\u{306}x", "-tmp--x"),
            (&long, &cut),
        ] {
            assert_eq!(folder_name(path), name);
        }
    }

    #[test]
    fn a_plan_is_named_by_the_last_record_that_names_one() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("one.jsonl");
        fs::create_dir(dir.path().join("plans")).unwrap();
        for name in [
            "old.md",
            "new-one.md",
            "new-one-agent-a1.md",
            "new-one-more.md",
        ] {
            fs::write(dir.path().join("plans").join(name), "x").unwrap();
        }
        let found = |lines: &str| {
            fs::write(&transcript, lines).unwrap();
            let mut names: Vec<_> = plans(dir.path(), &transcript)
                .iter()
                .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
                .collect();
            names.sort();
            names
        };
        let filler = format!("{{\"text\":\"{}\"}}\n", "x".repeat(300_000));
        let named = "{\"slug\":\"old\"}\n{\"slug\":\"new-one\"}\n";
        // Words that speak of one, and a line still being written, name none.
        let rest = "{\"text\":\"{\\\"slug\\\":\\\"old\\\"}\"}\n{\"slug\":\"ol";
        assert_eq!(
            found(&format!("{filler}{named}{rest}")),
            ["new-one-agent-a1.md", "new-one.md"]
        );
        for none in ["{\"text\":1}\n", "{\"slug\":\"../plans/old\"}\n", ""] {
            assert_eq!(found(none), [] as [&str; 0]);
        }
    }
}
