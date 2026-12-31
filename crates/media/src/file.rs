//! Files an agent links in a final reply that are not images, videos, or
//! audio: PDFs, archives, office documents, and text, delivered as documents.
//! Only absolute (or `file://`) links name one, by an extension below, and
//! a file passes only when its first bytes are what that extension says.
use crate::video::Refusal;
use anyhow::{Result, ensure};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// The largest file one link attaches.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// The most files one reply attaches.
pub const MAX_FILES: usize = 10;
/// How much of a text file is checked to be text.
const TEXT_PROBE: usize = 64 * 1024;

/// What a file's first bytes must be.
#[derive(Clone, Copy)]
enum Shape {
    Pdf,
    /// A ZIP archive, or a format inside one (Office Open XML, OpenDocument, EPUB).
    Zip,
    /// A legacy Office compound file.
    Ole,
    Gzip,
    SevenZip,
    Tar,
    Rtf,
    /// UTF-8 text without NULs.
    Text,
}

const TYPES: [(&str, &str, Shape); 20] = [
    ("pdf", "application/pdf", Shape::Pdf),
    ("zip", "application/zip", Shape::Zip),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Shape::Zip,
    ),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Shape::Zip,
    ),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Shape::Zip,
    ),
    ("odt", "application/vnd.oasis.opendocument.text", Shape::Zip),
    (
        "ods",
        "application/vnd.oasis.opendocument.spreadsheet",
        Shape::Zip,
    ),
    (
        "odp",
        "application/vnd.oasis.opendocument.presentation",
        Shape::Zip,
    ),
    ("epub", "application/epub+zip", Shape::Zip),
    ("doc", "application/msword", Shape::Ole),
    ("xls", "application/vnd.ms-excel", Shape::Ole),
    ("ppt", "application/vnd.ms-powerpoint", Shape::Ole),
    ("gz", "application/gzip", Shape::Gzip),
    ("tgz", "application/gzip", Shape::Gzip),
    ("7z", "application/x-7z-compressed", Shape::SevenZip),
    ("tar", "application/x-tar", Shape::Tar),
    ("rtf", "application/rtf", Shape::Rtf),
    ("csv", "text/csv", Shape::Text),
    ("txt", "text/plain", Shape::Text),
    ("md", "text/markdown", Shape::Text),
];

/// What a message's file is stored as, beside [`TYPES`]; of two names the first is the type's.
const MEDIA: [(&str, &str); 13] = [
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("heic", "image/heic"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("m4a", "audio/mp4"),
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("ogg", "audio/ogg"),
    ("flac", "audio/flac"),
];

fn stored() -> impl Iterator<Item = (&'static str, &'static str)> {
    let types = TYPES.iter().map(|(name, mime, _)| (*name, *mime));
    MEDIA.into_iter().chain(types)
}

/// The media type a file of any name is stored as with its message.
pub fn media_type(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|name| name.to_str());
    let extension = extension.unwrap_or_default();
    let mut stored = stored();
    let found = stored.find(|(name, _)| extension.eq_ignore_ascii_case(name));
    found.map_or("application/octet-stream", |(_, mime)| mime)
}

/// The extension a file of that type is written with.
pub fn extension(media_type: &str) -> &'static str {
    let found = stored().find(|(_, mime)| *mime == media_type);
    found.map_or("bin", |(name, _)| name)
}

fn kind(path: &Path) -> Option<(&'static str, Shape)> {
    let extension = path.extension()?.to_str()?;
    TYPES
        .iter()
        .find(|(name, ..)| extension.eq_ignore_ascii_case(name))
        .map(|(_, mime, shape)| (*mime, *shape))
}

/// Whether a link to this path names a file to attach, by its extension.
pub fn is_file(path: &Path) -> bool {
    kind(path).is_some()
}

/// The MIME type a file of this name is sent as.
pub fn mime(path: &Path) -> Option<&'static str> {
    kind(path).map(|(mime, _)| mime)
}

/// Checks that a file's bytes are what its name says and returns its MIME
/// type; `path` names it, `reader` holds its `len` bytes.
pub fn probe<R: Read + Seek>(path: &Path, reader: &mut R, len: u64) -> Result<&'static str> {
    let Some((mime, shape)) = kind(path) else {
        anyhow::bail!("Not a file type Vendetta attaches");
    };
    ensure!(len > 0, "The file is empty");
    reader.seek(SeekFrom::Start(0))?;
    let mut head = vec![0; TEXT_PROBE.min(len as usize)];
    reader.read_exact(&mut head)?;
    let starts = |magic: &[u8]| head.starts_with(magic);
    let fits = match shape {
        Shape::Pdf => starts(b"%PDF-"),
        Shape::Zip => starts(b"PK\x03\x04") || starts(b"PK\x05\x06"),
        Shape::Ole => starts(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]),
        Shape::Gzip => starts(&[0x1F, 0x8B]),
        Shape::SevenZip => starts(&[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C]),
        Shape::Tar => head.get(257..262) == Some(b"ustar"),
        Shape::Rtf => starts(b"{\\rtf"),
        Shape::Text => text(&head, len as usize == head.len()),
    };
    ensure!(fits, "The file is not what its name says");
    Ok(mime)
}

/// UTF-8 without NULs; a character the probe cut short at its end is allowed
/// unless the probe holds the whole file.
fn text(head: &[u8], whole: bool) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(error) => !whole && error.error_len().is_none(),
    }
}

/// Reads a linked file whole from `source`, checking its extension and probe
/// against `named`, when it is at most `limit` bytes (and [`MAX_FILE_BYTES`]).
/// `TooLargeHere` past a `limit` below the bound.
pub fn read_as(
    source: &Path,
    named: &Path,
    limit: u64,
) -> Result<(Vec<u8>, &'static str), Refusal> {
    let (mut file, metadata) =
        crate::video::open_within(source, MAX_FILE_BYTES, Refusal::FileTooLarge)?;
    if metadata.len() > limit {
        return Err(Refusal::TooLargeHere);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refusal::Unreadable)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(Refusal::Unreadable);
    }
    let mime = probe(named, &mut std::io::Cursor::new(&bytes), bytes.len() as u64)
        .map_err(|_| Refusal::UnsupportedFile)?;
    Ok((bytes, mime))
}

/// Reads a linked file whole, as [`crate::video::open_within`] opens it, when
/// it is at most `limit` bytes (and [`MAX_FILE_BYTES`]) and what its name says:
/// its bytes and MIME type. `TooLargeHere` past a `limit` below the bound.
pub fn read(path: &Path, limit: u64) -> Result<(Vec<u8>, &'static str), Refusal> {
    read_as(path, path, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn probed(name: &str, bytes: &[u8]) -> Result<&'static str> {
        probe(Path::new(name), &mut Cursor::new(bytes), bytes.len() as u64)
    }

    #[test]
    fn a_stored_files_type_and_its_extension_name_each_other() {
        for (name, stored, written) in [
            ("a.PNG", "image/png", "png"),
            ("a.jpeg", "image/jpeg", "jpg"),
            ("a.pdf", "application/pdf", "pdf"),
            ("a.odd", "application/octet-stream", "bin"),
            ("a", "application/octet-stream", "bin"),
        ] {
            assert_eq!(media_type(Path::new(name)), stored);
            assert_eq!(extension(stored), written);
        }
    }

    #[test]
    fn names_files_by_extension_only() {
        assert!(is_file(Path::new("/tmp/Plan.PDF")));
        assert!(is_file(Path::new("/tmp/a.docx")));
        assert!(!is_file(Path::new("/tmp/main.rs")));
        assert!(!is_file(Path::new("/tmp/photo.png")));
        assert!(!is_file(Path::new("/tmp/README")));
        assert_eq!(mime(Path::new("/x/t.csv")), Some("text/csv"));
    }

    #[test]
    fn a_file_must_be_what_its_name_says() {
        assert_eq!(
            probed("a.pdf", b"%PDF-1.7\n...").unwrap(),
            "application/pdf"
        );
        assert!(probed("a.pdf", b"<html>").is_err());
        assert_eq!(
            probed("a.docx", b"PK\x03\x04rest").unwrap(),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        assert!(probed("a.zip", b"%PDF-").is_err());
        assert_eq!(
            probed("n.md", "# Plan — é".as_bytes()).unwrap(),
            "text/markdown"
        );
        assert!(probed("n.txt", b"bin\0ary").is_err());
        assert!(probed("n.csv", &[b'a', 0xFF, b'b']).is_err());
        assert!(probed("n.txt", b"").is_err());
        let mut tar = vec![0u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        assert_eq!(probed("a.tar", &tar).unwrap(), "application/x-tar");
        assert!(probed("a.rs", b"fn main() {}").is_err());
    }

    #[test]
    fn reads_a_file_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.pdf");
        std::fs::write(&path, b"%PDF-1.4 tiny").unwrap();
        let (bytes, mime) = read(&path, 1024).unwrap();
        assert_eq!((bytes.len(), mime), (13, "application/pdf"));
        assert_eq!(read(&path, 12).err(), Some(Refusal::TooLargeHere));
        std::fs::write(&path, b"<html>").unwrap();
        assert_eq!(read(&path, 1024).err(), Some(Refusal::UnsupportedFile));
        assert_eq!(
            read(&dir.path().join("gone.pdf"), 1024).err(),
            Some(Refusal::Unreadable)
        );
    }

    #[test]
    fn a_long_text_file_may_cut_a_character_at_the_probe() {
        let mut bytes = vec![b'a'; TEXT_PROBE - 1];
        bytes.extend("é".as_bytes());
        assert!(probed("long.txt", &bytes).is_ok());
        // Whole and cut short, it is not text.
        assert!(probed("short.txt", &[b'a', 0xC3]).is_err());
    }

    #[test]
    fn reads_a_staged_file_under_its_original_name() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join(".tmp-blob");
        std::fs::write(&staged, b"# Plan\n").unwrap();
        let (bytes, mime) = read_as(&staged, Path::new("/remote/docs/protocol.md"), 1024).unwrap();
        assert_eq!((bytes, mime), (b"# Plan\n".to_vec(), "text/markdown"));
    }
}
