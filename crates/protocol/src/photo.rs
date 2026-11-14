//! A photo handed to an agent as a file, when it takes no native images:
//! the paragraph its prompt carries, written by plugins and the worker
//! alike, and read back by the apps; and the folder a plugin keeps such
//! files in, which the worker recognises as the owner's uploads.

use std::path::{Path, PathBuf};

/// The private folder beside a plugin's checkpoint (`NAME.json` in the
/// notifications directory) that holds the files it hands to agents.
pub fn media_folder(checkpoint: &Path) -> PathBuf {
    checkpoint.with_extension("media")
}

/// Whether a folder's name is a [`media_folder`]'s.
pub fn is_media_folder(name: &str) -> bool {
    name.len() > ".media".len() && name.ends_with(".media")
}

/// How the paragraph starts.
pub const PHOTO_FILE_LEAD: &str =
    "Messaging photo delivered as a private local image file (not a native attachment): ";

/// The paragraph for a photo at `path`, after `prompt` when it has text.
pub fn with_photo_file(prompt: &str, path: &Path) -> String {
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

    #[test]
    fn the_media_folder_sits_beside_its_checkpoint() {
        let folder = media_folder(Path::new("/s/messaging-app-native-owner.json"));
        assert_eq!(folder, Path::new("/s/messaging-app-native-owner.media"));
        assert!(is_media_folder(
            folder.file_name().unwrap().to_str().unwrap()
        ));
        assert!(is_media_folder("other.media"));
        assert!(!is_media_folder("messaging-app.json") && !is_media_folder(".media"));
    }
}
