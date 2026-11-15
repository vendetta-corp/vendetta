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
        // "\ No newline at end of file" and anything else is not a line.
        if let Some(op @ ('+' | '-' | ' ')) = chars.next() {
            if op == '+' {
                file.add += 1;
            } else if op == '-' {
                file.del += 1;
            }
            hunk.lines.push((op, chars.as_str().to_owned()));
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
        assert!(lockfile(&files[3].path) && !lockfile(&a.path));
    }
}
