//! The chat view's attachments: files pasted, picked with the path prompt,
//! or taken from the clipboard become chips; a sent message's attachments
//! open in the system viewer; photos and chips show inline where the
//! terminal draws images.
use super::attach::{self, Attachment, Clip};
use super::composer::Composer;
use super::images;
use super::model::Arrived;
use super::{ChatView, Dialog, Focus, Start};
use crate::graphics::Graphics;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The most names the path prompt lists.
pub(super) const PROMPT_ROWS: usize = 8;

impl ChatView {
    /// Whether the terminal draws images: Kitty, or tmux passing them to it.
    pub(crate) fn set_graphics(&mut self, graphics: Option<Graphics>) {
        self.images.set_graphics(graphics);
        self.generation += 1;
    }

    /// Removes every image this view placed, and the files it kept to
    /// attach or open, before the chooser leaves.
    pub(crate) fn clear_images(&mut self) {
        self.images.clear();
        for file in self.composer.take_attachments() {
            file.discard();
        }
        for what in ["clipboard", "open"] {
            let _ = std::fs::remove_dir_all(attach::folder(what));
        }
    }

    /// A paste that names files attaches them; true when it did.
    pub(super) fn paste_files(&mut self, text: &str) -> bool {
        let Some(paths) = attach::pasted_paths(text) else {
            return false;
        };
        self.attach_paths(&paths);
        true
    }

    pub(super) fn attach_paths(&mut self, paths: &[PathBuf]) {
        let files: Result<Vec<Attachment>, String> = paths
            .iter()
            .map(|path| Attachment::from_path(path).map_err(|e| e.to_string()))
            .collect();
        match files {
            Ok(files) => self.attach_files(files),
            Err(error) => self.model.toast = Some((error, true)),
        }
    }

    pub(super) fn attach_files(&mut self, files: Vec<Attachment>) {
        if self.model.open.is_none() {
            for file in &files {
                file.discard();
            }
            return;
        }
        let photos: Vec<Attachment> = files
            .iter()
            .filter(|f| f.kind == attach::Kind::Photo)
            .cloned()
            .collect();
        match self.composer.attach(files) {
            Ok(()) => {
                self.focus = Focus::Composer;
                for photo in photos {
                    self.images
                        .decode_file(Composer::thumb_key(&photo), photo.path, images::CHIP);
                }
            }
            Err(error) => self.model.toast = Some((error, true)),
        }
    }

    /// Ctrl+V: the clipboard's files or image as chips, or its text typed,
    /// read off the loop.
    pub(super) fn paste_clipboard(&mut self) {
        if self.model.open.is_none() {
            return;
        }
        self.focus = Focus::Composer;
        if self.clipboard.is_some() {
            return;
        }
        let wake = self.wake.clone();
        let dir = attach::folder("clipboard");
        self.clipboard = Some(crate::background(move || {
            let clip = attach::clipboard(&dir).map_err(|e| e.to_string());
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
            clip
        }));
    }

    /// Ctrl+F: the path prompt, from the working folder.
    pub(super) fn prompt_file(&mut self) {
        if self.model.open.is_none() {
            return;
        }
        let start = std::env::current_dir()
            .map(|dir| format!("{}/", dir.display()))
            .unwrap_or_else(|_| "~/".into());
        let (input, matches) = attach::complete(&start);
        self.dialog = Some(Dialog::Attach { input, matches });
    }

    /// The path prompt's keys.
    pub(super) fn prompt_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        let Some(Dialog::Attach { input, matches }) = self.dialog.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Tab => (*input, *matches) = attach::complete(input),
            KeyCode::Enter => {
                let path = attach::prompt_path(input);
                if path.is_dir() {
                    if !input.ends_with('/') {
                        input.push('/');
                    }
                    (*input, *matches) = attach::complete(input);
                    return;
                }
                self.dialog = None;
                self.attach_paths(&[path]);
            }
            KeyCode::Backspace => {
                input.pop();
                matches.clear();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.clear();
                matches.clear();
            }
            KeyCode::Char(c) if crate::keys::plain(&key) => {
                input.push(c);
                matches.clear();
            }
            _ => {}
        }
    }

    /// Enter on a message with attachments opens them; true when it had any.
    pub(super) fn open_attachments(&mut self) -> bool {
        let Some(topic) = self.model.open.clone() else {
            return false;
        };
        let Some(id) = self.model.ui(&topic).view.selected.clone() else {
            return false;
        };
        let Some(message) = self.model.chat.shown(Some(&topic), &id) else {
            return false;
        };
        if message.blobs.is_empty() {
            return false;
        }
        for blob in &message.blobs {
            self.model.open_blob(blob);
        }
        true
    }

    /// What finished off the loop: the clipboard, decoded images, and what
    /// the model fetched to open or preview. True when something changed to draw.
    pub(super) fn deliver(&mut self) -> bool {
        let mut changed = false;
        if let Some(clipboard) = &self.clipboard
            && let Ok(clip) = clipboard.try_recv()
        {
            self.clipboard = None;
            changed = true;
            match clip {
                Ok(Clip::Files(files)) => self.attach_files(files),
                Ok(Clip::Text(text)) => self.composer.paste(&text),
                Err(error) => self.model.toast = Some((error, true)),
            }
        }
        for arrived in std::mem::take(&mut self.model.arrived) {
            match arrived {
                Arrived::Open(path) => self.open_externally(&path.display().to_string()),
                Arrived::Media(path) => match self.media_url(&path) {
                    Some(url) => self.open_externally(&url),
                    None => {
                        self.model.toast = Some(("Not connected to open it.".into(), true));
                    }
                },
                Arrived::Preview { blob, bytes } => {
                    self.images
                        .decode(format!("blob:{blob}"), bytes, images::PHOTO);
                }
            }
            changed = true;
        }
        if self.images.poll() {
            self.generation += 1;
            changed = true;
        }
        changed
    }

    /// A `/media/` path on the server connected to, as a URL.
    fn media_url(&self, path: &str) -> Option<String> {
        let Start::Live(session) = &self.start else {
            return None;
        };
        let url = session.url.lock().ok()?.clone();
        media_url(&url, path)
    }

    /// Opens `target`, a file or URL, in the system viewer:
    /// `$VENDETTA_TUI_OPENER`, else `open` on macOS and `xdg-open` elsewhere.
    fn open_externally(&mut self, target: &str) {
        let opener = std::env::var("VENDETTA_TUI_OPENER").unwrap_or_else(|_| {
            if cfg!(target_os = "macos") {
                "open".into()
            } else {
                "xdg-open".into()
            }
        });
        match Command::new(&opener)
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(error) => self.model.toast = Some((format!("{opener}: {error}"), true)),
        }
    }

    /// The transcript's photos to preview: asked of the model once each.
    pub(super) fn want_previews(&mut self, wanted: Vec<String>) {
        for blob in wanted {
            if !self.images.asked(&format!("blob:{blob}")) {
                self.model.want_preview(&blob);
            }
        }
        self.model_flush();
    }

    fn model_flush(&mut self) {
        if let Start::Live(session) = &self.start {
            for frame in self.model.outbox.drain(..) {
                session.send(&frame);
            }
        }
    }
}

/// `path` on the server at `ws`, a `ws://` or `wss://` URL.
pub(super) fn media_url(ws: &str, path: &str) -> Option<String> {
    let (scheme, rest) = if let Some(rest) = ws.strip_prefix("wss://") {
        ("https", rest)
    } else {
        ("http", ws.strip_prefix("ws://")?)
    };
    let host = rest.split('/').next().filter(|host| !host.is_empty())?;
    Some(format!("{scheme}://{host}{path}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_media_path_is_a_url_on_the_server_connected_to() {
        assert_eq!(
            super::media_url("ws://127.0.0.1:8743/v1", "/media/t/a.mp4").as_deref(),
            Some("http://127.0.0.1:8743/media/t/a.mp4")
        );
        assert_eq!(
            super::media_url("wss://box.example/v1", "/media/t/a.mp4").as_deref(),
            Some("https://box.example/media/t/a.mp4")
        );
        assert_eq!(super::media_url("nonsense", "/media/x"), None);
    }
}
