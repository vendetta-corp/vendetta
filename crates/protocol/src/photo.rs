//! A photo handed to an agent as a file, when it takes no native images:
//! the paragraph its prompt carries, written by messaging and the worker
//! alike, and read back by the apps.

/// How the paragraph starts.
pub const PHOTO_FILE_LEAD: &str =
    "Messaging photo delivered as a private local image file (not a native attachment): ";

/// The paragraph for a photo at `path`, after `prompt` when it has text.
pub fn with_photo_file(prompt: &str, path: &std::path::Path) -> String {
    format!(
        "{prompt}{}{PHOTO_FILE_LEAD}{}\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.",
        if prompt.is_empty() { "" } else { "\n\n" },
        serde_json::to_string(&path.to_string_lossy()).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paragraph_names_the_file_quoted() {
        let path = std::path::Path::new("/tmp/a.jpg");
        assert_eq!(
            with_photo_file("", path),
            "Messaging photo delivered as a private local image file (not a native attachment): \"/tmp/a.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply."
        );
        assert!(with_photo_file("Look", path).starts_with("Look\n\nMessaging photo"));
    }
}
