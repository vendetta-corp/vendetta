//! A message written in the owner's editor (Alt+Shift+E): the draft in a 0600
//! file under the runtime folder, `$VISUAL` or `$EDITOR` (else `vi`) on it
//! while the chooser steps aside, and the file gone once it is read back.
use super::attach;
use anyhow::{Context, Result};
use std::process::Command;

/// The editor the owner set.
fn editor() -> String {
    ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "vi".to_owned())
}

/// `text` edited in the owner's editor: none when it quit with an error.
pub(crate) fn edit(text: &str) -> Result<Option<String>> {
    edit_with(&editor(), text)
}

/// `text` edited with `editor`, a shell command the file's path follows.
pub(crate) fn edit_with(editor: &str, text: &str) -> Result<Option<String>> {
    let folder = attach::folder("edit");
    attach::private_dir(&folder)?;
    let path = folder.join("message.md");
    let _ = std::fs::remove_file(&path);
    attach::write_private(&path, text.as_bytes())?;
    let status = Command::new("sh")
        .args(["-c", &format!("{editor} \"$1\""), "sh"])
        .arg(&path)
        .status()
        .with_context(|| format!("Could not run {editor}"));
    let read = std::fs::read_to_string(&path);
    let _ = std::fs::remove_dir_all(&folder);
    if !status?.success() {
        return Ok(None);
    }
    let edited = read.context("The edited message could not be read")?;
    Ok(Some(edited.trim_end_matches('\n').to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_gets_the_draft_and_its_file_goes() {
        // Its mode by find, which BSD and GNU read alike, unlike stat.
        let script = "f() { [ -n \"$(find \"$1\" -perm 600)\" ] && printf 'line one\\nline two\\n' > \"$1\"; }; f";
        let edited = edit_with(script, "first").unwrap();
        assert_eq!(edited.as_deref(), Some("line one\nline two"));
        assert!(!attach::folder("edit").exists());
        // An editor quitting with an error leaves the draft as it was.
        assert_eq!(edit_with("false", "first").unwrap(), None);
        assert!(!attach::folder("edit").exists());
    }
}
