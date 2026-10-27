//! A HUD card's own state, whichever desktop draws it: whether it is
//! minimized, a file a keybinding's command can flip, and the place its
//! header was dragged to, kept across restarts.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

/// Where a card's layer sits: its distance from the top-right corner of the
/// monitor's free area, beside any bar, in logical pixels.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Position {
    pub right: i32,
    pub top: i32,
}

impl Position {
    /// Kept on a free area of `width` by `height` for a layer of `size`.
    pub fn within(self, (width, height): (i32, i32), size: (i32, i32)) -> Self {
        Self {
            right: self.right.clamp(0, (width - size.0).max(0)),
            top: self.top.clamp(0, (height - size.1).max(0)),
        }
    }

    /// Moved as far as the pointer went from `from` to `to`.
    pub fn dragged(self, from: (f64, f64), to: (f64, f64)) -> Self {
        Self {
            right: self.right - (to.0 - from.0).round() as i32,
            top: self.top + (to.1 - from.1).round() as i32,
        }
    }
}

/// A card is minimized while this file's key exists, so a keybinding's
/// command can flip it as well as the card's own button. The same key names
/// the place a card was dragged to.
pub fn key(namespace: &str, id: &str) -> String {
    format!("{namespace}.{id}")
}

fn minimized_file(key: &str) -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("muxscope/panels")
        .join(format!("{key}.minimized"))
}

pub fn minimized(key: &str) -> bool {
    minimized_file(key).exists()
}

pub fn set_minimized(key: &str, minimized: bool) -> Result<()> {
    let file = minimized_file(key);
    if minimized {
        private_directory(&file)?;
        fs::write(&file, "")?;
    } else {
        remove(&file)?;
    }
    Ok(())
}

/// Places last across restarts, so they live with Muxscope's state.
fn position_file(key: &str) -> PathBuf {
    muxscope_protocol::state_directory()
        .join("panels")
        .join(format!("{key}.position.json"))
}

/// Where a card was dragged to; `None` while it stacks in the corner.
pub fn position(key: &str) -> Option<Position> {
    let text = crate::safe_file::read_regular_text(&position_file(key), 1024).ok()?;
    serde_json::from_str(&text).ok()
}

/// Keep a card at `position`, or with `None` return it to the stack.
pub fn set_position(key: &str, position: Option<Position>) -> Result<()> {
    let file = position_file(key);
    match position {
        Some(position) => {
            private_directory(&file)?;
            let partial = file.with_extension("json.partial");
            fs::write(&partial, serde_json::to_vec(&position)?)?;
            fs::rename(partial, &file)?;
        }
        None => remove(&file)?,
    }
    Ok(())
}

fn private_directory(file: &Path) -> Result<()> {
    if let Some(directory) = file.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    Ok(())
}

fn remove(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimizing_is_a_file_a_command_can_flip() {
        let key = key(&format!("muxscope-test-{}", std::process::id()), "agents");
        assert!(!minimized(&key));
        set_minimized(&key, true).unwrap();
        assert!(minimized(&key));
        set_minimized(&key, false).unwrap();
        set_minimized(&key, false).unwrap();
        assert!(!minimized(&key));
    }

    #[test]
    fn a_dragged_card_follows_the_pointer_and_stays_on_screen() {
        let start = Position { right: 2, top: 2 };
        // Left and down: farther from the right edge, lower from the top.
        let moved = start.dragged((1000.0, 100.0), (700.0, 350.0));
        assert_eq!(
            moved,
            Position {
                right: 302,
                top: 252
            }
        );
        let area = (1920, 1044);
        let size = (408, 300);
        assert_eq!(moved.within(area, size), moved);
        // Past the right edge, or below the free area, it stops at the edge.
        let far = start.dragged((1000.0, 100.0), (1200.0, 2000.0));
        assert_eq!(far.within(area, size), Position { right: 0, top: 744 });
        // Past the left edge.
        let left = start.dragged((1000.0, 100.0), (-2000.0, 100.0));
        assert_eq!(left.within(area, size).right, 1512);
        // A card larger than the area sits at the corner.
        assert_eq!(
            moved.within((100, 100), size),
            Position { right: 0, top: 0 }
        );
    }
}
