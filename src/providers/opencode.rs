//! OpenCode: session roots and headers, resume arguments, transcript records, and progress.

pub(super) fn resume_arguments(id: &str) -> Vec<&str> {
    vec!["--session", id]
}
