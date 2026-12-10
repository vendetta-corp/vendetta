//! Terminal titles: what a pane's own program set, never the host's name.

/// A pane's title as its program set it, or empty: tmux titles every pane
/// with the host's name until its program sets one.
pub fn terminal(title: &str) -> &str {
    let host = host_name();
    let trimmed = title.trim();
    if !host.is_empty() && (trimmed == host || host.split('.').next() == Some(trimmed)) {
        ""
    } else {
        title
    }
}

pub fn host_name() -> &'static str {
    vendetta_instance::instance_local! {
        static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    }
    NAME.get_or_init(|| {
        let mut buffer = [0u8; 256];
        // SAFETY: gethostname writes at most the buffer's length into it.
        if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
            return String::new();
        }
        let end = buffer
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use vendetta_harness::served::TitleIndex;

    #[test]
    fn tmux_default_titles_are_no_title() {
        let host = host_name();
        assert!(!host.is_empty());
        assert_eq!(terminal(host), "");
        assert_eq!(terminal(&format!(" {host} ")), "");
        assert_eq!(terminal(&format!("✳ {host}")), format!("✳ {host}"));
        assert_eq!(terminal("Fix the build"), "Fix the build");
    }

    #[test]
    fn follows_automatic_names_and_renames_without_consuming_partial_entries() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{{\"id\":\"thread\",\"thread_name\":\"First name\"}}").unwrap();
        let mut titles = TitleIndex::default();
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
