//! A unified diff read into files and hunks, which files start collapsed
//! and why, and how a line moves from one revision of a file to the next.

/// A file's change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    /// Where a renamed file came from.
    pub old_path: Option<String>,
    pub status: Status,
    pub add: u32,
    pub del: u32,
    pub hunks: Vec<Hunk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Added,
    Modified,
    Deleted,
    Renamed,
    Binary,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
            Self::Binary => "binary",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// What follows `@@ … @@`: often the enclosing function.
    pub header: String,
    pub old_start: u32,
    pub new_start: u32,
    /// Each line's op (` `, `+`, `-`) and text.
    pub lines: Vec<(char, String)>,
}

impl Hunk {
    /// Each line's old and new numbers, as the sides show them.
    pub fn numbers(&self) -> Vec<(Option<u32>, Option<u32>)> {
        let (mut old, mut new) = (self.old_start, self.new_start);
        self.lines
            .iter()
            .map(|(op, _)| match op {
                '+' => {
                    new += 1;
                    (None, Some(new - 1))
                }
                '-' => {
                    old += 1;
                    (Some(old - 1), None)
                }
                _ => {
                    old += 1;
                    new += 1;
                    (Some(old - 1), Some(new - 1))
                }
            })
            .collect()
    }
}

/// Paths of a `diff --git a/X b/Y` line, unquoted.
fn header_paths(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("diff --git ")?;
    if let Some(rest) = rest.strip_prefix('"') {
        let (a, rest) = rest.split_once("\" ")?;
        let b = rest.trim_matches('"');
        return Some((
            unquote(a.strip_prefix("a/")?),
            unquote(b.strip_prefix("b/")?),
        ));
    }
    // `a/X b/X`: the halves are the same length unless renamed, which the
    // rename lines then say.
    let half = rest.len() / 2;
    let (a, b) = (&rest[..half], rest[half..].trim_start());
    match (a.strip_prefix("a/"), b.strip_prefix("b/")) {
        (Some(a), Some(b)) => Some((a.to_owned(), b.to_owned())),
        _ => {
            let (a, b) = rest.split_once(" b/")?;
            Some((a.strip_prefix("a/")?.to_owned(), b.to_owned()))
        }
    }
}

/// Git's C-style quoting of unusual paths, undone for the common escapes.
fn unquote(path: &str) -> String {
    let mut out = String::new();
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn path_after(line: &str, prefix: &str) -> Option<String> {
    let rest = line.strip_prefix(prefix)?;
    Some(if let Some(quoted) = rest.strip_prefix('"') {
        unquote(quoted.trim_end_matches('"'))
    } else {
        rest.to_owned()
    })
}

fn range(text: &str) -> Option<u32> {
    text.split(',').next()?.parse().ok()
}

/// Reads `git diff` output.
pub fn parse(diff: &str) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    for line in diff.lines() {
        if let Some((a, b)) = header_paths(line) {
            files.push(File {
                path: b.clone(),
                old_path: (a != b).then_some(a),
                status: Status::Modified,
                add: 0,
                del: 0,
                hunks: Vec::new(),
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if file.hunks.is_empty() {
            if line.starts_with("new file mode") {
                file.status = Status::Added;
            } else if line.starts_with("deleted file mode") {
                file.status = Status::Deleted;
            } else if let Some(from) = path_after(line, "rename from ") {
                file.old_path = Some(from);
                file.status = Status::Renamed;
            } else if let Some(to) = path_after(line, "rename to ") {
                file.path = to;
                file.status = Status::Renamed;
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                file.status = Status::Binary;
            }
        }
        if let Some(rest) = line.strip_prefix("@@ -") {
            let Some((ranges, header)) = rest.split_once(" @@") else {
                continue;
            };
            let Some((old, new)) = ranges.split_once(" +") else {
                continue;
            };
            file.hunks.push(Hunk {
                header: header.trim().to_owned(),
                old_start: range(old).unwrap_or(0),
                new_start: range(new).unwrap_or(0),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(hunk) = file.hunks.last_mut() else {
            continue;
        };
        let mut chars = line.chars();
        match chars.next() {
            Some(op @ ('+' | '-' | ' ')) => {
                if op == '+' {
                    file.add += 1;
                } else if op == '-' {
                    file.del += 1;
                }
                hunk.lines.push((op, chars.as_str().to_owned()));
            }
            // "\ No newline at end of file" and anything else: not a line.
            _ => {}
        }
    }
    for file in &mut files {
        if file.status == Status::Renamed && file.old_path.is_none() {
            file.status = Status::Modified;
        }
    }
    files
}

/// Files whose content nobody reads line by line.
pub fn lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock")
        || name.ends_with(".lockb")
        || matches!(
            name,
            "package-lock.json"
                | "npm-shrinkwrap.json"
                | "pnpm-lock.yaml"
                | "go.sum"
                | "composer.lock"
                | "Gemfile.lock"
                | "Package.resolved"
        )
}

/// Whether a file's first added lines say a tool wrote it.
pub fn says_generated(file: &File) -> bool {
    file.hunks.first().is_some_and(|hunk| {
        hunk.new_start <= 3
            && hunk.lines.iter().take(5).any(|(_, text)| {
                text.contains("@generated")
                    || text.contains("DO NOT EDIT")
                    || text.contains("do not edit")
            })
    })
}

/// Why a file starts collapsed, if it does.
pub fn collapsed(file: &File, generated: bool, large: u32) -> Option<&'static str> {
    if file.status == Status::Binary {
        Some("binary")
    } else if lockfile(&file.path) {
        Some("lockfile")
    } else if generated || says_generated(file) {
        Some("generated")
    } else if file.add + file.del > large {
        Some("large")
    } else {
        None
    }
}

/// Where new line `line` of a file is after a later diff of it (`hunks`, from
/// the earlier revision to the later): its line there, or `None` when that
/// diff changed it.
pub fn follow(line: u32, hunks: &[Hunk]) -> Option<u32> {
    let mut shift: i64 = 0;
    for hunk in hunks {
        let numbers = hunk.numbers();
        let first_old = hunk.old_start;
        let old_count = numbers.iter().filter(|(old, _)| old.is_some()).count() as u32;
        if line < first_old {
            break;
        }
        if line < first_old + old_count.max(1) {
            // Inside the hunk: kept only when it is a context line.
            for ((op, _), (old, new)) in hunk.lines.iter().zip(&numbers) {
                if *old == Some(line) {
                    return (*op == ' ').then_some(new.unwrap_or(line));
                }
            }
            return None;
        }
        let new_count = numbers.iter().filter(|(_, new)| new.is_some()).count() as i64;
        shift += new_count - i64::from(old_count);
    }
    u32::try_from(i64::from(line) + shift).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,4 +10,5 @@ fn retry() {
 let a = 1;
-let n = 2;
+let n = 3;
+loop {}
 let b = 2;
\\ No newline at end of file
diff --git a/old name.rs b/new name.rs
similarity index 90%
rename from old name.rs
rename to new name.rs
diff --git a/img.png b/img.png
new file mode 100644
Binary files /dev/null and b/img.png differ
diff --git a/Cargo.lock b/Cargo.lock
deleted file mode 100644
--- a/Cargo.lock
+++ /dev/null
@@ -1,2 +0,0 @@
-x
-y
";

    #[test]
    fn a_diff_reads_into_files_and_hunks() {
        let files = parse(DIFF);
        assert_eq!(files.len(), 4);
        let a = &files[0];
        assert_eq!(
            (a.path.as_str(), a.add, a.del, a.status),
            ("src/a.rs", 2, 1, Status::Modified)
        );
        assert_eq!(a.hunks[0].header, "fn retry() {");
        assert_eq!(a.hunks[0].lines.len(), 5);
        assert_eq!(
            a.hunks[0].numbers(),
            [
                (Some(10), Some(10)),
                (Some(11), None),
                (None, Some(11)),
                (None, Some(12)),
                (Some(12), Some(13))
            ]
        );
        assert_eq!(files[1].status, Status::Renamed);
        assert_eq!(files[1].old_path.as_deref(), Some("old name.rs"));
        assert_eq!(files[1].path, "new name.rs");
        assert_eq!(files[2].status, Status::Binary);
        assert_eq!(files[3].status, Status::Deleted);
        assert_eq!(collapsed(&files[3], false, 1000), Some("lockfile"));
        assert_eq!(collapsed(&files[2], false, 1000), Some("binary"));
        assert_eq!(collapsed(a, false, 2), Some("large"));
        assert_eq!(collapsed(a, false, 1000), None);
        assert_eq!(collapsed(a, true, 1000), Some("generated"));
    }

    #[test]
    fn lines_follow_a_later_diff_or_go_outdated() {
        let later = &parse(DIFF)[0].hunks;
        assert_eq!(follow(5, later), Some(5));
        assert_eq!(follow(10, later), Some(10));
        assert_eq!(follow(11, later), None);
        assert_eq!(follow(12, later), Some(13));
        assert_eq!(follow(40, later), Some(41));
    }
}
