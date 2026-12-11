//! Chat pictures: an emoji or a small image kept in its own private file, or
//! the one the worker drew for the chat's conversation (`gen-`), read from it.
use super::*;

/// Chat pictures, one private file per image named by its SHA-256.
pub(super) const AVATARS: &str = "app-avatars";

pub(super) const AVATAR_PREFIX: &str = "avatar-";

pub(crate) const MAX_AVATAR_BYTES: usize = 512 * 1024;

pub(super) const MAX_AVATAR_SIDE: usize = 1024;

pub(super) const MAX_EMOJI_BYTES: usize = 32;

/// A picture the owner chose for a chat, already validated.
pub(crate) enum Picture {
    Emoji(String),
    Image(vendetta_media::Image),
}

/// Whether `id` names a picture the worker drew: `gen-` and 64 hex digits.
pub(crate) fn is_picture(id: &str) -> bool {
    id.strip_prefix("gen-").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// An emoji for a chat's picture: trimmed, 1 to 32 bytes, without whitespace
/// or control characters.
pub(crate) fn avatar_emoji(text: &str) -> Result<String> {
    let emoji = text.trim();
    ensure!(
        !emoji.is_empty()
            && emoji.len() <= MAX_EMOJI_BYTES
            && !emoji
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control()),
        "A chat picture's emoji must be 1 to 32 bytes without spaces"
    );
    Ok(emoji.to_owned())
}

/// An image for a chat's picture: a JPEG, PNG, or WebP of the given type, at
/// most 512 KiB and 1024 pixels a side.
pub(crate) fn avatar_image(mime: &str, bytes: Vec<u8>) -> Result<vendetta_media::Image> {
    ensure!(
        bytes.len() <= MAX_AVATAR_BYTES,
        "A chat picture must be at most 512 KiB"
    );
    let image = vendetta_media::Image::from_bytes(bytes)
        .context("A chat picture must be a JPEG, PNG, or WebP image")?;
    ensure!(
        image.mime() == mime,
        "The picture's type does not match its contents"
    );
    let size = imagesize::blob_size(image.bytes()).context("Invalid picture")?;
    ensure!(
        size.width <= MAX_AVATAR_SIDE && size.height <= MAX_AVATAR_SIDE,
        "A chat picture must be at most 1024 pixels a side"
    );
    Ok(image)
}

/// The file name behind a picture's blob ID: 64 lowercase hex digits.
pub(super) fn avatar_file(id: &str) -> Option<&str> {
    id.strip_prefix(AVATAR_PREFIX).filter(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

pub(super) fn valid_avatar(avatar: &wire::Avatar) -> bool {
    match (&avatar.emoji, &avatar.image) {
        (Some(emoji), None) => avatar_emoji(emoji).is_ok_and(|valid| valid == *emoji),
        (None, Some(image)) => avatar_file(image).is_some(),
        _ => false,
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Keeps an image as a private file named by its content hash, written
/// atomically; the same image for another chat shares the file. Returns its
/// blob ID.
pub(super) fn store_avatar(directory: &Path, bytes: &[u8]) -> Result<String> {
    use sha2::Digest;
    let hash = hex(&sha2::Sha256::digest(bytes));
    let folder = directory.join(AVATARS);
    vendetta_protocol::private_state_directory(&folder)?;
    let temporary = folder.join(format!(".{hash}-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temporary);
    vendetta_protocol::write_atomic(
        &temporary,
        &folder.join(&hash),
        bytes,
        vendetta_protocol::Atomic::PRIVATE,
    )
    .map(|()| format!("{AVATAR_PREFIX}{hash}"))
}

/// Removes picture files no chat shows, left by a failed save or an
/// interrupted write.
pub(super) fn sweep_avatars(directory: &Path, persisted: &Persisted) {
    let shown: HashSet<&str> = persisted
        .topics
        .values()
        .filter(|topic| !topic.deleted)
        .filter_map(|topic| topic.avatar.as_ref()?.image.as_deref())
        .filter_map(avatar_file)
        .collect();
    let folder = directory.join(AVATARS);
    for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let stale = if name.starts_with('.') {
            name.ends_with(".tmp")
        } else {
            avatar_file(&format!("{AVATAR_PREFIX}{name}")).is_some() && !shown.contains(name)
        };
        if stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

impl State {
    /// Sets, replaces, or removes a chat's picture and tells every device.
    /// An image file no chat shows any more is removed.
    pub(crate) fn set_avatar(&mut self, topic: &str, picture: Option<Picture>) -> Result<()> {
        let previous = self
            .topic(topic)
            .context("Unknown or deleted app topic")?
            .avatar
            .clone();
        let avatar = match picture {
            None => None,
            Some(Picture::Emoji(emoji)) => Some(wire::Avatar {
                emoji: Some(emoji),
                image: None,
                generated: None,
            }),
            Some(Picture::Image(image)) => Some(wire::Avatar {
                emoji: None,
                image: Some(store_avatar(&self.directory, image.bytes())?),
                generated: None,
            }),
        };
        if avatar == previous {
            return Ok(());
        }
        let meta = self.persisted.topics.get_mut(topic).expect("checked");
        meta.avatar = avatar.clone();
        let meta = meta.clone();
        if let Err(error) = self.save() {
            // Nothing was published; the chat keeps its picture.
            self.persisted
                .topics
                .get_mut(topic)
                .expect("checked")
                .avatar = previous;
            self.forget_avatar(avatar.as_ref());
            return Err(error);
        }
        self.forget_avatar(previous.as_ref());
        self.emit_topic(&meta);
        Ok(())
    }

    /// Removes a picture's file once no chat shows it.
    pub(super) fn forget_avatar(&self, avatar: Option<&wire::Avatar>) {
        let Some(id) = avatar.and_then(|avatar| avatar.image.as_deref()) else {
            return;
        };
        if let Some(name) = avatar_file(id)
            && !self.avatar_shown(id)
        {
            let _ = fs::remove_file(self.directory.join(AVATARS).join(name));
        }
    }

    pub(super) fn avatar_shown(&self, id: &str) -> bool {
        self.persisted.topics.values().any(|topic| {
            !topic.deleted && topic.avatar.as_ref().and_then(|a| a.image.as_deref()) == Some(id)
        })
    }

    /// Sets each `history` entry's `avatar` as its chat would show it: the
    /// owner's picture for its chat (`topic`), else the one drawn for its
    /// conversation (`picture`). The drawn ones are served by `fetch` until
    /// the next listing.
    pub(crate) fn history_avatars(&mut self, entries: &mut Value) {
        let mut drawn = HashSet::new();
        for entry in entries.as_array_mut().into_iter().flatten() {
            let own = entry["topic"]
                .as_str()
                .and_then(|topic| self.persisted.topics.get(topic))
                .filter(|meta| !meta.deleted)
                .and_then(|meta| meta.avatar.clone());
            let avatar = own.or_else(|| {
                let id = entry["picture"].as_str().filter(|id| is_picture(id))?;
                drawn.insert(id.to_owned());
                Some(wire::Avatar {
                    emoji: None,
                    image: Some(id.to_owned()),
                    generated: Some(true),
                })
            });
            if let (Some(avatar), Some(object)) = (avatar, entry.as_object_mut()) {
                object.insert("avatar".into(), json!(avatar));
            }
        }
        self.history_pictures = drawn;
    }

    /// Whether a chat or the latest `history` shows drawn picture `id`,
    /// which `fetch` then reads from the worker.
    pub(crate) fn picture_shown(&self, id: &str) -> bool {
        self.history_pictures.contains(id)
            || self.pictures.iter().any(|(topic, shown)| {
                shown == id
                    && self
                        .persisted
                        .topics
                        .get(topic)
                        .is_some_and(|meta| !meta.deleted && meta.avatar.is_none())
            })
    }

    /// A chat picture by its blob ID, from its file, while a chat shows it
    /// and the file still holds the content its ID names.
    pub(crate) fn avatar(&self, id: &str) -> Option<Blob> {
        use sha2::Digest;
        let name = avatar_file(id)?;
        if !self.avatar_shown(id) {
            return None;
        }
        let file =
            vendetta_protocol::open_state_file(&self.directory.join(AVATARS), name, false).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_AVATAR_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_AVATAR_BYTES || hex(&sha2::Sha256::digest(&bytes)) != name {
            return None;
        }
        let image = vendetta_media::Image::from_bytes(bytes).ok()?;
        Some(Blob {
            mime: image.mime().into(),
            bytes: Arc::new(image.bytes().to_vec()),
            owner: false,
            topic: None,
            file_name: None,
            duration: None,
        })
    }
}
