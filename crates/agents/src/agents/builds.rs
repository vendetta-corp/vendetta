//! Harness builds: whether an agent runs an older build of its harness than a
//! launch starts now (`stale_build`), judged from executables alone: the
//! running process's file beside the one its harness's program resolves to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_protocol::StaleBuild;

/// How long a resolved program is trusted: an install changes it rarely.
const FRESH: Duration = Duration::from_secs(10);

/// The canonical program a launch of `provider` in `cwd` runs, by both.
type Resolved = HashMap<(String, String), (Instant, Option<PathBuf>)>;
vendetta_instance::instance_local! {
    static RESOLVED: Mutex<Option<Resolved>> = Mutex::new(None);
}

/// The build an agent of `provider` in `cwd`, running `running`, would move
/// to on a restart, when it is newer than the one it runs.
pub fn stale(provider: &str, cwd: &str, running: &Path) -> Option<StaleBuild> {
    if running.as_os_str().is_empty() {
        return None;
    }
    let installed = installed(provider, cwd)?;
    judge(running, &installed)
}

fn installed(provider: &str, cwd: &str) -> Option<PathBuf> {
    let key = (provider.to_owned(), cwd.to_owned());
    let mut cache = RESOLVED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((at, path)) = cache.get(&key)
        && at.elapsed() < FRESH
    {
        return path.clone();
    }
    let path = crate::agents::harnesses::program(provider, Path::new(cwd))
        .ok()
        .and_then(|program| std::fs::canonicalize(program.first()?).ok());
    if cache.len() > 256 {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), path.clone()));
    path
}

/// `running` against `installed`: a file replaced at the same path, or a
/// sibling build whose name is an older version.
fn judge(running: &Path, installed: &Path) -> Option<StaleBuild> {
    let text = running.to_str()?;
    if let Some(replaced) = text.strip_suffix(" (deleted)") {
        return (Path::new(replaced) == installed).then(|| StaleBuild {
            running: None,
            installed: version(installed),
        });
    }
    if running == installed || running.parent() != installed.parent() {
        return None;
    }
    let (old, new) = (version(running)?, version(installed)?);
    (order(&old) < order(&new)).then_some(StaleBuild {
        running: Some(old),
        installed: Some(new),
    })
}

/// A file name that is a version, such as `2.1.330`.
fn version(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    (name.starts_with(|c: char| c.is_ascii_digit())
        && name.contains('.')
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
    .then(|| name.to_owned())
}

/// A version's numbers, in order, for comparing.
fn order(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().unwrap_or(u64::MAX))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stale(running: &str, installed: &str) -> Option<StaleBuild> {
        judge(Path::new(running), Path::new(installed))
    }

    #[test]
    fn an_older_sibling_build_is_stale_with_both_versions() {
        let found = stale("/v/versions/2.1.330", "/v/versions/2.1.333").unwrap();
        assert_eq!(found.running.as_deref(), Some("2.1.330"));
        assert_eq!(found.installed.as_deref(), Some("2.1.333"));
        assert!(stale("/v/versions/2.1.99", "/v/versions/2.1.100").is_some());
    }

    #[test]
    fn the_same_a_newer_or_an_unrelated_program_is_not() {
        assert!(stale("/v/versions/2.1.333", "/v/versions/2.1.333").is_none());
        assert!(stale("/v/versions/2.1.334", "/v/versions/2.1.333").is_none());
        // A runtime running a script: nothing to compare.
        assert!(stale("/usr/bin/bun", "/usr/bin/node").is_none());
        assert!(stale("/a/2.1.330", "/b/2.1.333").is_none());
    }

    #[test]
    fn a_file_replaced_in_place_is_stale() {
        let found = stale("/usr/bin/codex (deleted)", "/usr/bin/codex").unwrap();
        assert_eq!(found, StaleBuild::default());
        assert!(stale("/usr/bin/other (deleted)", "/usr/bin/codex").is_none());
    }
}
