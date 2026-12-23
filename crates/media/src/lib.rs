//! Validated image bytes, remote media descriptors, and local media caching
//! shared by Vendetta and its plugins.

use anyhow::{Context, Result, ensure};
use imagesize::ImageType;
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Parser, Tag};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

pub mod audio;
pub mod file;
pub mod photo_cache;
pub mod remote;
pub mod subtitles;
pub mod video;

pub use remote::{
    MAX_DOCUMENT_BYTES, RemoteDocument, RemotePhoto, RemoteVoice, document_entry, said,
    with_documents,
};

pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_IMAGE_PIXELS: usize = 64_000_000;
// Matching the messaging worker's safe-file handling.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;
const NONBLOCK: i32 = libc::O_NONBLOCK;

/// Extract attachments from the complete accepted final reply, never a text fragment.
/// Markdown code and ordinary paths are not references; remote URLs are never fetched.
pub fn image_references(text: &str) -> Result<Vec<String>> {
    let mut references = Vec::new();
    let mut seen = HashSet::new();
    for event in Parser::new(text) {
        let Event::Start(Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. }) = event else {
            continue;
        };
        let Some(reference) = image_reference_path(dest_url.as_ref())? else {
            continue;
        };
        if seen.insert(reference) {
            ensure!(
                references.len() < 10,
                "An assistant reply may attach at most ten images"
            );
            references.push(dest_url.into_string());
        }
    }
    Ok(references)
}

/// As [`image_references`], for a reply already written: the first ten valid references,
/// and how many more (past ten, or malformed) were left out. A reply is never refused for
/// its images: the ones left out are said, and the reply and those after it still reach
/// the owner.
pub fn image_references_within(text: &str) -> (Vec<String>, usize) {
    let mut references = Vec::new();
    let mut seen = HashSet::new();
    let mut left_out = 0;
    for event in Parser::new(text) {
        let Event::Start(Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. }) = event else {
            continue;
        };
        match image_reference_path(dest_url.as_ref()) {
            Ok(None) => {}
            Ok(Some(reference)) => {
                if !seen.insert(reference) {
                    continue;
                }
                if references.len() < 10 {
                    references.push(dest_url.into_string());
                } else {
                    left_out += 1;
                }
            }
            Err(_) => left_out += 1,
        }
    }
    (references, left_out)
}

/// Decode a bounded explicit local URL without resolving it against a working directory.
/// The boolean identifies a local:// path confined to the exact session artifact root.
pub fn image_reference_path(target: &str) -> Result<Option<(bool, PathBuf)>> {
    let scoped = target.starts_with("local://");
    let path = if let Some(local) = target.strip_prefix("local://") {
        local.strip_prefix('/').unwrap_or(local)
    } else if let Some(local) = target.strip_prefix("file://") {
        if !local.starts_with('/') {
            return Ok(None);
        }
        local
    } else {
        if target.contains(':') || target.starts_with("//") {
            return Ok(None);
        }
        target
    };
    if path.contains(['?', '#']) {
        return Ok(None);
    }
    ensure!(target.len() <= 4096, "Invalid local image reference");
    let decoded = percent_decode_str(path).decode_utf8()?;
    ensure!(!decoded.contains('\0'), "Invalid local image reference");
    let path = Path::new(decoded.as_ref());
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["jpg", "jpeg", "png", "webp"]
                .iter()
                .any(|allowed| extension.eq_ignore_ascii_case(allowed))
        })
    {
        return Ok(None);
    }
    if scoped {
        ensure!(
            !path.is_absolute()
                && !decoded.contains('\\')
                && path
                    .components()
                    .all(|component| matches!(component, Component::Normal(_))),
            "Local image reference escapes its session"
        );
    }
    Ok(Some((scoped, path.to_owned())))
}

/// Encoded image bytes with bounded, probed dimensions; decoding is explicit.
/// Deliberately neither Debug nor serializable: attachments must not enter logs or state.
pub struct Image {
    bytes: Vec<u8>,
    kind: ImageType,
    width: usize,
    height: usize,
    /// The file it was read from, when it came from one.
    source: Option<PathBuf>,
}

#[derive(Default)]
struct PngOutput {
    bytes: Vec<u8>,
    exceeded: bool,
}

impl Write for PngOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_IMAGE_BYTES - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::other("Converted image exceeds 8 MiB"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Image {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
            "Image must contain between 1 byte and 8 MiB"
        );
        let kind = imagesize::image_type(&bytes).context("Unrecognized image header")?;
        ensure!(
            matches!(kind, ImageType::Jpeg | ImageType::Png | ImageType::Webp),
            "Only JPEG, PNG, and WebP images are supported"
        );
        let size = imagesize::blob_size(&bytes).context("Invalid or truncated image header")?;
        ensure!(
            size.width > 0
                && size.height > 0
                && size
                    .width
                    .checked_mul(size.height)
                    .is_some_and(|pixels| pixels <= MAX_IMAGE_PIXELS),
            "Image dimensions must be positive and at most 64 million pixels"
        );
        Ok(Self {
            bytes,
            kind,
            width: size.width,
            height: size.height,
            source: None,
        })
    }

    /// Reads a caller-authorized path without following its final symlink or blocking on a FIFO.
    pub fn read(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW | NONBLOCK)
            .open(path)
            .context("Cannot safely open image file")?;
        let mut image = Self::read_file(file)?;
        image.source = Some(path.to_owned());
        Ok(image)
    }

    /// Pins every directory component so a local:// reference cannot escape through symlinks.
    pub fn read_scoped(root: &Path, relative: &Path) -> Result<Self> {
        ensure!(
            root.is_absolute() && !relative.is_absolute(),
            "Invalid scoped image path"
        );
        let mut directory = File::open("/")?;
        for component in root.components() {
            match component {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(name) => {
                    directory = OpenOptions::new()
                        .read(true)
                        .custom_flags(NOFOLLOW | NONBLOCK | libc::O_DIRECTORY)
                        .open(vendetta_protocol_rt::process::anchored(&directory)?.join(name))
                        .context("Cannot safely open image artifact directory")?;
                }
                _ => anyhow::bail!("Image artifact root contains traversal"),
            }
        }
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                anyhow::bail!("Scoped image path contains traversal");
            };
            let path = vendetta_protocol_rt::process::anchored(&directory)?.join(name);
            if components.peek().is_none() {
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(NOFOLLOW | NONBLOCK)
                    .open(path)
                    .context("Cannot safely open image artifact")?;
                let mut image = Self::read_file(file)?;
                image.source = Some(root.join(relative));
                return Ok(image);
            }
            directory = OpenOptions::new()
                .read(true)
                .custom_flags(NOFOLLOW | NONBLOCK | libc::O_DIRECTORY)
                .open(path)
                .context("Cannot safely open image artifact directory")?;
        }
        anyhow::bail!("Scoped image reference has no file")
    }

    fn read_file(mut file: File) -> Result<Self> {
        let before = file.metadata().context("Cannot inspect image file")?;
        let owner = vendetta_protocol_rt::process::uid();
        ensure!(
            before.is_file() && before.uid() == owner && before.nlink() == 1,
            "Image must be an owned regular file with one hard link"
        );
        ensure!(
            before.len() > 0 && before.len() <= MAX_IMAGE_BYTES as u64,
            "Image file must contain between 1 byte and 8 MiB"
        );
        // The extra byte detects growth even when metadata is untrustworthy or changes.
        let mut bytes = Vec::with_capacity(before.len() as usize + 1);
        Read::by_ref(&mut file)
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .context("Cannot read image file")?;
        let after = file.metadata().context("Cannot recheck image file")?;
        ensure!(
            after.is_file()
                && after.uid() == owner
                && after.nlink() == 1
                && before.dev() == after.dev()
                && before.ino() == after.ino()
                && before.len() == after.len()
                && before.mtime() == after.mtime()
                && before.mtime_nsec() == after.mtime_nsec()
                && before.ctime() == after.ctime()
                && before.ctime_nsec() == after.ctime_nsec()
                && bytes.len() as u64 == before.len(),
            "Image file changed while being read"
        );
        Self::from_bytes(bytes)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// The file it was read from: absent for bytes that came inline.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    pub fn mime(&self) -> &'static str {
        match self.kind {
            ImageType::Jpeg => "image/jpeg",
            ImageType::Png => "image/png",
            ImageType::Webp => "image/webp",
            _ => unreachable!("image type checked at construction"),
        }
    }

    pub fn extension(&self) -> &'static str {
        match self.kind {
            ImageType::Jpeg => "jpg",
            ImageType::Png => "png",
            ImageType::Webp => "webp",
            _ => unreachable!("image type checked at construction"),
        }
    }
    /// Convert static WebP to a photo-viewer format without changing its pixels.
    /// Keep the original file when animation, dimensions, or PNG size require a document.
    pub fn webp_photo(&self) -> Result<Option<Self>> {
        if self.kind != ImageType::Webp || !self.photo_dimensions() {
            return Ok(None);
        }
        let mut decoder = image_webp::WebPDecoder::new(Cursor::new(&self.bytes))
            .context("Cannot decode WebP preview")?;
        decoder.set_memory_limit(MAX_IMAGE_PIXELS * 4);
        if decoder.is_animated() {
            return Ok(None);
        }
        let (width, height) = decoder.dimensions();
        ensure!(
            (width as usize, height as usize) == (self.width, self.height),
            "WebP preview dimensions changed during decoding"
        );
        let size = decoder
            .output_buffer_size()
            .context("Invalid WebP pixel buffer")?;
        ensure!(
            size <= MAX_IMAGE_PIXELS * 4,
            "WebP pixel buffer exceeds bounds"
        );
        let mut pixels = vec![0; size];
        decoder
            .read_image(&mut pixels)
            .context("Invalid WebP preview pixels")?;
        let mut output = PngOutput::default();
        let encoded = (|| -> Result<()> {
            let mut encoder = png::Encoder::new(&mut output, width, height);
            encoder.set_color(if decoder.has_alpha() {
                png::ColorType::Rgba
            } else {
                png::ColorType::Rgb
            });
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            {
                let mut stream = writer.stream_writer()?;
                stream.write_all(&pixels)?;
                stream.finish()?;
            }
            writer.finish()?;
            Ok(())
        })();
        if output.exceeded {
            return Ok(None);
        }
        encoded.context("Cannot encode WebP preview as PNG")?;
        Self::from_bytes(output.bytes).map(Some)
    }

    fn photo_dimensions(&self) -> bool {
        self.width + self.height <= 10_000
            && self.width.max(self.height) <= self.width.min(self.height) * 20
    }

    pub fn photo_compatible(&self) -> bool {
        matches!(self.kind, ImageType::Jpeg | ImageType::Png) && self.photo_dimensions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use std::{
        fs,
        os::unix::{ffi::OsStrExt, fs::symlink, net::UnixListener},
    };

    fn png(width: u32, height: u32) -> Vec<u8> {
        // A real one-pixel PNG; altered dimensions are synthetic probe fixtures, not decoded.
        let mut bytes = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap();
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        bytes
    }

    #[test]
    fn extracts_only_explicit_local_markdown_image_references() {
        let text = "![plot](out/plot%20one.PNG) [same](out/plot%20one.PNG)\n\
                    ![absolute](file:///tmp/photo.webp) ![artifact](local://images/plot.png)\n\
                    ![remote](https://example.com/image.png) ![remote](//example.com/image.png)\n\
                    ![host](file://example.com/image.png) [notes](notes.txt)\n\
                    ![query](out/image.png?download=1) ![anchor](out/image.png#section)\n\
                    /tmp/plain.png `/tmp/inline.png`\n\
                    ```markdown\n![example](/tmp/not-an-attachment.jpg)\n```";
        assert_eq!(
            image_references(text).unwrap(),
            [
                "out/plot%20one.PNG",
                "file:///tmp/photo.webp",
                "local://images/plot.png"
            ]
        );
    }

    #[test]
    fn a_written_reply_keeps_its_first_ten_images_and_counts_the_rest() {
        let many: String = (0..13)
            .map(|n| format!("![s{n}](/tmp/shot{n}.png) "))
            .collect();
        let bad = format!("![bad](/{}.png)", "a".repeat(4096));
        let (kept, left_out) =
            image_references_within(&format!("{many} {bad} ![again](/tmp/shot0.png)"));
        assert_eq!(kept.len(), 10);
        assert_eq!(kept[0], "/tmp/shot0.png");
        assert_eq!(kept[9], "/tmp/shot9.png");
        // Three past ten, one malformed; a repeat is no new image.
        assert_eq!(left_out, 4);
        assert!(
            image_references(&many).is_err(),
            "the strict reading still refuses"
        );
        assert_eq!(image_references_within("no images"), (Vec::new(), 0));
    }

    #[test]
    fn bounds_and_validates_explicit_image_references() {
        for reference in [
            "/tmp/bad%00.png",
            "/tmp/bad%FF.png",
            "local://%2e%2e/private.png",
            "local://%2Fprivate.png",
            "local://dir%5Cprivate.png",
        ] {
            assert!(image_references(&format!("![x]({reference})")).is_err());
        }
        assert!(image_references(&format!("![x]({}.png)", "a".repeat(4096))).is_err());
        let ten = (0..10)
            .map(|i| format!("![x]({i}.png)\n"))
            .collect::<String>();
        assert_eq!(
            image_references(&ten).unwrap(),
            (0..10).map(|i| format!("{i}.png")).collect::<Vec<_>>()
        );
        assert!(image_references(&format!("{ten}![x](extra.png)")).is_err());
        assert_eq!(
            image_references("![x](a%20b.png) [same](<a b.png>)").unwrap(),
            ["a%20b.png"]
        );
    }

    #[test]
    fn scoped_images_cannot_escape_through_traversal_or_symlinked_directories() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("artifacts");
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let bytes = png(1, 1);
        fs::write(nested.join("image.png"), &bytes).unwrap();
        fs::write(directory.path().join("private.png"), &bytes).unwrap();
        assert_eq!(
            Image::read_scoped(&root, Path::new("nested/image.png"))
                .unwrap()
                .bytes(),
            bytes
        );
        assert!(Image::read_scoped(&root, Path::new("../private.png")).is_err());
        symlink(directory.path(), root.join("escape")).unwrap();
        assert!(Image::read_scoped(&root, Path::new("escape/private.png")).is_err());
        symlink(nested.join("image.png"), root.join("image.png")).unwrap();
        assert!(Image::read_scoped(&root, Path::new("image.png")).is_err());
        let alias = directory.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(Image::read_scoped(&alias, Path::new("nested/image.png")).is_err());
    }

    fn jpeg() -> Vec<u8> {
        // Synthetic SOI/SOF0/EOI header, sufficient to probe a 3-by-2 JPEG without pixels.
        vec![
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x02, 0x00, 0x03, 0x01, 0x01, 0x11,
            0x00, 0xff, 0xd9,
        ]
    }

    fn webp() -> Vec<u8> {
        // A one-pixel lossless WebP.
        base64::engine::general_purpose::STANDARD
            .decode("UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==")
            .unwrap()
    }

    #[test]
    fn webp_photo_keeps_rgb_pixels_without_adding_transparency() {
        let pixels = [255, 0, 0, 0, 0, 255];
        let mut bytes = Vec::new();
        image_webp::WebPEncoder::new(&mut bytes)
            .encode(&pixels, 2, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        let source = Image::from_bytes(bytes).unwrap();
        let converted = source.webp_photo().unwrap().unwrap();
        assert!(converted.photo_compatible());
        let mut reader = png::Decoder::new(Cursor::new(converted.bytes()))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut decoded).unwrap();
        assert_eq!(
            (frame.width, frame.height, frame.color_type),
            (2, 1, png::ColorType::Rgb)
        );
        assert_eq!(&decoded[..frame.buffer_size()], pixels);
    }

    #[test]
    fn converted_png_output_enforces_the_encoded_byte_limit() {
        let mut output = PngOutput::default();
        output.write_all(&vec![7; MAX_IMAGE_BYTES - 1]).unwrap();
        output.write_all(&[8]).unwrap();
        assert!(!output.exceeded);
        assert!(output.write_all(&[9]).is_err());
        assert!(output.exceeded);
        assert_eq!(output.bytes.len(), MAX_IMAGE_BYTES);
        assert_eq!(output.bytes[MAX_IMAGE_BYTES - 1], 8);
    }

    #[test]
    fn recognizes_supported_formats_from_bytes() {
        for (bytes, mime, extension, photo) in [
            (jpeg(), "image/jpeg", "jpg", true),
            (png(1, 1), "image/png", "png", true),
            (webp(), "image/webp", "webp", false),
        ] {
            let image = Image::from_bytes(bytes.clone()).unwrap();
            assert_eq!(image.mime(), mime);
            assert_eq!(image.extension(), extension);
            assert_eq!(image.photo_compatible(), photo);
            assert_eq!(image.bytes(), bytes);
        }
    }

    #[test]
    fn rejects_empty_truncated_unsupported_and_oversized_inputs() {
        assert!(Image::from_bytes(Vec::new()).is_err());
        for (bytes, length) in [(jpeg(), 10), (png(1, 1), 23), (webp(), 24)] {
            assert!(Image::from_bytes(bytes[..length].to_vec()).is_err());
        }
        assert!(Image::from_bytes(b"GIF89a\x01\x00\x01\x00\x00\x00".to_vec()).is_err());
        let mut bytes = png(1, 1);
        bytes.resize(MAX_IMAGE_BYTES + 1, 0);
        assert!(Image::from_bytes(bytes).is_err());
    }

    #[test]
    fn bounds_dimensions_and_telegram_geometry() {
        assert!(Image::from_bytes(png(0, 1)).is_err());
        assert!(Image::from_bytes(png(1, 0)).is_err());
        assert!(Image::from_bytes(png(8_000, 8_000)).is_ok());
        assert!(Image::from_bytes(png(8_001, 8_000)).is_err());
        assert!(Image::from_bytes(png(u32::MAX, u32::MAX)).is_err());
        for (width, height, photo) in [
            (5_000, 5_000, true),
            (5_001, 5_000, false),
            (20, 1, true),
            (21, 1, false),
            (1, 20, true),
            (1, 21, false),
        ] {
            assert_eq!(
                Image::from_bytes(png(width, height))
                    .unwrap()
                    .photo_compatible(),
                photo
            );
        }
    }

    #[test]
    fn reads_owned_bytes_without_trusting_filename_suffix() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("spoofed.jpg");
        let bytes = png(1, 1);
        fs::write(&path, &bytes).unwrap();
        let image = Image::read(&path).unwrap();
        assert_eq!(image.mime(), "image/png");
        assert_eq!(image.extension(), "png");
        assert_eq!(image.bytes(), bytes);
        fs::write(&path, b"not an image").unwrap();
        assert!(Image::read(&path).is_err());
    }

    #[test]
    fn refuses_symlinks_hardlinks_and_nonregular_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image");
        fs::write(&path, png(1, 1)).unwrap();
        let link = directory.path().join("symlink");
        symlink(&path, &link).unwrap();
        assert!(Image::read(&link).is_err());
        let hardlink = directory.path().join("hardlink");
        fs::hard_link(&path, &hardlink).unwrap();
        assert!(Image::read(&path).is_err());
        assert!(Image::read(&hardlink).is_err());
        assert!(Image::read(directory.path()).is_err());
        let socket = directory.path().join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        assert!(Image::read(&socket).is_err());

        unsafe extern "C" {
            fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
        }
        let fifo = directory.path().join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a live NUL-terminated path; mkfifo does not retain the pointer.
        assert_eq!(unsafe { mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(Image::read(&fifo).is_err());
    }

    #[test]
    fn refuses_empty_and_declared_oversized_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.png");
        let file = fs::File::create(&path).unwrap();
        assert!(Image::read(&path).is_err());
        file.set_len(MAX_IMAGE_BYTES as u64 + 1).unwrap();
        assert!(Image::read(&path).is_err());
    }
}
