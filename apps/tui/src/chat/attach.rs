//! Files the owner attaches to a message (docs/app-protocol.md, Attachments
//! and Uploads): what a pasted path, `file://` URI, or the clipboard holds,
//! each file's kind and whether it goes inline or uploads first, the limits
//! the app plugin keeps, the chip the message box shows, and Tab completion
//! for the path prompt.
use anyhow::{Context, Result, bail, ensure};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MIB: u64 = 1024 * 1024;
/// A photo's most bytes; a larger image goes as a file.
pub(crate) const MAX_PHOTO: u64 = 8 * MIB;
/// A file's most bytes sent inline, in the message itself; larger ones upload.
pub(crate) const MAX_INLINE: u64 = 20 * MIB;
/// An uploaded video's or file's most bytes.
pub(crate) const MAX_UPLOAD: u64 = 256 * MIB;
/// Most uploads in one message: the server holds four on a device.
pub(crate) const MAX_UPLOADS: usize = 4;
/// A message's inline attachments together: their base64 stays inside the
/// app's 48 MiB frame.
pub(crate) const MAX_INLINE_TOTAL: u64 = 32 * MIB;
/// A send's uploads together.
pub(crate) const MAX_TOTAL: u64 = 1024 * MIB;
/// Most attachments in one message.
pub(crate) const MAX_ATTACHMENTS: usize = 10;
/// An upload piece's most bytes, whatever the server asks for.
pub(crate) const MAX_CHUNK: u64 = 4 * MIB;
/// How long a clipboard tool may take.
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(3);

/// What an attachment goes as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Photo,
    Video,
    Document,
}

impl Kind {
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Kind::Photo => "photo",
            Kind::Video => "video",
            Kind::Document => "document",
        }
    }

    /// The glyph a transcript and a chip show it by.
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Kind::Photo => "🖼",
            Kind::Video => "🎞",
            Kind::Document => "📄",
        }
    }
}

/// One file attached to the message being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attachment {
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub kind: Kind,
    pub size: u64,
    /// A clipboard image's private copy, removed once it is not needed.
    pub temporary: bool,
}

impl Attachment {
    /// The file at `path`, refused when it is no file, empty, or too large.
    pub(crate) fn from_path(path: &Path) -> Result<Attachment> {
        let meta =
            std::fs::metadata(path).with_context(|| format!("No file {}", path.display()))?;
        ensure!(meta.is_file(), "{} is not a file", path.display());
        let size = meta.len();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        ensure!(size > 0, "{name} is empty");
        ensure!(size <= MAX_UPLOAD, "{name} is over 256 MiB");
        let mut head = [0u8; 16];
        let read = std::fs::File::open(path)
            .and_then(|mut file| file.read(&mut head))
            .with_context(|| format!("Read {}", path.display()))?;
        let mime = mime_of(&name, &head[..read]);
        Ok(Attachment {
            path: path.to_owned(),
            kind: kind_of(&mime, size),
            name,
            mime,
            size,
            temporary: false,
        })
    }

    /// "shot.png · PNG · 240 KB"
    pub(crate) fn chip(&self) -> String {
        format!(
            "{} · {} · {}",
            self.name,
            type_label(&self.name, &self.mime),
            size_text(self.size)
        )
    }

    /// Removes a clipboard image's private copy.
    pub(crate) fn discard(&self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// What a file of `mime` and `size` goes as: JPEG, PNG, and WebP up to
/// 8 MiB as photos, MP4 and QuickTime as videos, anything else as a file.
pub(crate) fn kind_of(mime: &str, size: u64) -> Kind {
    match mime {
        "image/jpeg" | "image/png" | "image/webp" if size <= MAX_PHOTO => Kind::Photo,
        "video/mp4" | "video/quicktime" => Kind::Video,
        _ => Kind::Document,
    }
}

/// Whether each of `list` uploads before its message, in order; refused
/// past the app's limits.
pub(crate) fn plan(list: &[Attachment]) -> Result<Vec<bool>> {
    ensure!(
        list.len() <= MAX_ATTACHMENTS,
        "At most {MAX_ATTACHMENTS} attachments in one message"
    );
    let mut inline = 0;
    let mut uploaded = 0;
    let mut plan = Vec::with_capacity(list.len());
    // Photos go inline whatever else does: they come first.
    for attachment in list.iter().filter(|a| a.kind == Kind::Photo) {
        inline += attachment.size;
    }
    ensure!(
        inline <= MAX_INLINE_TOTAL,
        "Photos in one message are at most 32 MiB together"
    );
    for attachment in list {
        let upload = match attachment.kind {
            Kind::Photo => false,
            Kind::Video => true,
            Kind::Document => {
                attachment.size > MAX_INLINE || inline + attachment.size > MAX_INLINE_TOTAL
            }
        };
        if upload {
            uploaded += attachment.size;
        } else if attachment.kind == Kind::Document {
            inline += attachment.size;
        }
        plan.push(upload);
    }
    ensure!(
        plan.iter().filter(|&&upload| upload).count() <= MAX_UPLOADS,
        "At most {MAX_UPLOADS} videos or large files in one message"
    );
    ensure!(
        uploaded <= MAX_TOTAL,
        "A message's uploads are at most 1 GiB together"
    );
    Ok(plan)
}

/// A file's type: its first bytes for the common ones, else its extension.
pub(crate) fn mime_of(name: &str, head: &[u8]) -> String {
    let sniffed = if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("image/webp")
    } else if head.starts_with(b"GIF8") {
        Some("image/gif")
    } else if head.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else if head.len() >= 12 && &head[4..8] == b"ftyp" {
        Some(if &head[8..10] == b"qt" {
            "video/quicktime"
        } else {
            match extension(name).as_str() {
                "m4a" => "audio/mp4",
                "heic" | "heif" => "image/heic",
                _ => "video/mp4",
            }
        })
    } else {
        None
    };
    if let Some(mime) = sniffed {
        return mime.to_owned();
    }
    match extension(name).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "xz" => "application/x-xz",
        "7z" => "application/x-7z-compressed",
        "json" => "application/json",
        "csv" => "text/csv",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "txt" | "log" => "text/plain",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
    .to_owned()
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// A short type for a chip: the extension, else the type's own name.
pub(crate) fn type_label(name: &str, mime: &str) -> String {
    let extension = extension(name);
    if !extension.is_empty() && extension.len() <= 5 {
        return match extension.as_str() {
            "jpg" => "JPEG".into(),
            other => other.to_ascii_uppercase(),
        };
    }
    match mime.split('/').nth(1) {
        Some(sub) if mime != "application/octet-stream" && sub.len() <= 8 => {
            sub.to_ascii_uppercase()
        }
        _ => "File".into(),
    }
}

/// "812 B", "240 KB", "3.4 MB"
pub(crate) fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{:.1} MB", bytes as f64 / MIB as f64)
    }
}

/// The files a paste names, when every word of it is one: absolute paths,
/// `~/` paths, and `file://` URIs, a line each or several on a line (quoted
/// or with escaped spaces, as file managers and terminals paste them).
/// Anything else is text.
pub(crate) fn pasted_paths(text: &str) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(path) = path_of(line) {
            paths.push(path);
            continue;
        }
        for word in words(line)? {
            paths.push(path_of(&word)?);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

/// A typed or pasted path as an existing file's: `~/`, `file://`, or absolute.
pub(crate) fn existing_file(word: &str) -> Option<PathBuf> {
    path_of(word)
}

/// One pasted word as an existing file's path.
fn path_of(word: &str) -> Option<PathBuf> {
    let path = if let Some(rest) = word.strip_prefix("file://") {
        // file:///path, or file://host/path.
        let start = rest.find('/')?;
        PathBuf::from(percent_decode(&rest[start..])?)
    } else if let Some(rest) = word.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else {
        PathBuf::from(word)
    };
    (path.is_absolute() && path.is_file()).then_some(path)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A line split as a shell splits it: quotes and backslashes keep spaces.
fn words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => word.push(chars.next()?),
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                started = true;
                word.push(chars.next()?);
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    Some(words)
}

/// What the clipboard holds for the message box.
#[derive(Debug)]
pub(crate) enum Clip {
    /// Files it names, or its image as a private copy.
    Files(Vec<Attachment>),
    Text(String),
}

/// The clipboard, through `wl-paste` on Wayland, `xclip` on X11, and
/// `osascript` on macOS: files it names first, then an image (kept in
/// `dir`), then text. Blocking; run it off the loop.
pub(crate) fn clipboard(dir: &Path) -> Result<Clip> {
    if cfg!(target_os = "macos") {
        return mac_clipboard(dir);
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let read = |kind: Option<&str>| -> Result<Vec<u8>> {
        if wayland {
            let mut args = vec!["--no-newline"];
            match kind {
                Some(kind) => args.extend(["--type", kind]),
                None => args.push("--list-types"),
            }
            run("wl-paste", &args)
        } else {
            let target = kind.unwrap_or("TARGETS");
            run("xclip", &["-selection", "clipboard", "-t", target, "-o"])
        }
    };
    let types = String::from_utf8_lossy(&read(None)?).into_owned();
    let types: Vec<&str> = types.lines().map(str::trim).collect();
    if types.contains(&"text/uri-list") {
        let list = String::from_utf8_lossy(&read(Some("text/uri-list"))?).into_owned();
        if let Some(paths) = pasted_paths(&list) {
            return files(&paths);
        }
    }
    let image = ["image/png", "image/jpeg", "image/webp"]
        .into_iter()
        .find(|kind| types.contains(kind))
        .or_else(|| {
            types
                .iter()
                .copied()
                .find(|kind| kind.starts_with("image/"))
        });
    if let Some(kind) = image {
        let bytes = read(Some(kind))?;
        return Ok(Clip::Files(vec![keep(dir, &bytes)?]));
    }
    let text = [
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "STRING",
    ]
    .into_iter()
    .find(|kind| types.contains(kind));
    match text {
        Some(kind) => {
            let text = String::from_utf8_lossy(&read(Some(kind))?).into_owned();
            match pasted_paths(&text) {
                Some(paths) => files(&paths),
                None => Ok(Clip::Text(text)),
            }
        }
        None => bail!("The clipboard holds no image, file, or text"),
    }
}

fn mac_clipboard(dir: &Path) -> Result<Clip> {
    if let Ok(path) = run(
        "osascript",
        &["-e", "POSIX path of (the clipboard as «class furl»)"],
    ) {
        let path = String::from_utf8_lossy(&path).trim().to_owned();
        if let Some(paths) = pasted_paths(&path) {
            return files(&paths);
        }
    }
    let target = private_file(dir, "png")?;
    let script = format!(
        "set f to open for access POSIX file \"{}\" with write permission\nwrite (the clipboard as «class PNGf») to f\nclose access f",
        target.display()
    );
    if run("osascript", &["-e", &script]).is_ok()
        && std::fs::metadata(&target).is_ok_and(|m| m.len() > 0)
    {
        let mut attachment = Attachment::from_path(&target)?;
        attachment.temporary = true;
        attachment.name = "image.png".into();
        return Ok(Clip::Files(vec![attachment]));
    }
    let _ = std::fs::remove_file(&target);
    let text = run("pbpaste", &[])?;
    Ok(Clip::Text(String::from_utf8_lossy(&text).into_owned()))
}

fn files(paths: &[PathBuf]) -> Result<Clip> {
    paths
        .iter()
        .map(|path| Attachment::from_path(path))
        .collect::<Result<_>>()
        .map(Clip::Files)
}

/// A clipboard image kept as a private file in `dir`.
fn keep(dir: &Path, bytes: &[u8]) -> Result<Attachment> {
    ensure!(!bytes.is_empty(), "The clipboard's image is empty");
    let mime = mime_of("", &bytes[..bytes.len().min(16)]);
    let extension = match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "img",
    };
    let path = private_file(dir, extension)?;
    write_private(&path, bytes)?;
    let mut attachment = Attachment::from_path(&path)?;
    attachment.name = format!("image.{extension}");
    attachment.temporary = true;
    Ok(attachment)
}

/// A new file's path in `dir`, made private first.
pub(crate) fn private_file(dir: &Path, extension: &str) -> Result<PathBuf> {
    private_dir(dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok(dir.join(format!("{stamp:x}.{extension}")))
}

/// `dir`, created 0700.
pub(crate) fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("Create {}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Writes `bytes` to a new 0600 file at `path`.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("Create {}", path.display()))?;
    file.write_all(bytes)?;
    Ok(())
}

/// Where this chooser keeps clipboard images and opened attachments.
pub(crate) fn folder(what: &str) -> PathBuf {
    vendetta_protocol::runtime_directory()
        .unwrap_or_else(std::env::temp_dir)
        .join("vendetta-tui")
        .join(format!("{what}-{}", std::process::id()))
}

/// `program`'s output, at most `MAX_UPLOAD` bytes, ended past `CLIPBOARD_TIMEOUT`.
fn run(program: &str, args: &[&str]) -> Result<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("{program} is not installed"))?;
    let mut stdout = child.stdout.take().context("No output")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let read = (&mut stdout).take(MAX_UPLOAD + 1).read_to_end(&mut out);
        read.map(|_| out)
    });
    let deadline = Instant::now() + CLIPBOARD_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} did not answer");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = reader
        .join()
        .map_err(|_| anyhow::anyhow!("{program}'s output was lost"))??;
    ensure!(status.success(), "{program} found nothing to paste");
    ensure!(
        out.len() as u64 <= MAX_UPLOAD,
        "The clipboard is over 256 MiB"
    );
    Ok(out)
}

/// The path prompt's Tab: `input` completed as far as the files it can
/// name agree, and those files (folders end in `/`), at most 50.
pub(crate) fn complete(input: &str) -> (String, Vec<String>) {
    let Some(at) = input.rfind('/') else {
        return (input.to_owned(), Vec::new());
    };
    let (lead, prefix) = (&input[..=at], &input[at + 1..]);
    let Ok(entries) = std::fs::read_dir(prompt_path(lead)) else {
        return (input.to_owned(), Vec::new());
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            let folder = entry.path().is_dir();
            Some(if folder { format!("{name}/") } else { name })
        })
        .collect();
    names.sort();
    names.truncate(50);
    let Some(first) = names.first() else {
        return (input.to_owned(), names);
    };
    let mut common = first.clone();
    for name in &names[1..] {
        let shared = common
            .char_indices()
            .zip(name.chars())
            .take_while(|((_, a), b)| a == b)
            .last()
            .map_or(0, |((at, c), _)| at + c.len_utf8());
        common.truncate(shared);
    }
    (format!("{lead}{common}"), names)
}

/// The path prompt's text as a file's path: `~` expanded.
pub(crate) fn prompt_path(input: &str) -> PathBuf {
    let input = input.trim();
    match input.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => PathBuf::from(format!(
            "{}{rest}",
            std::env::var("HOME").unwrap_or_default()
        )),
        _ => PathBuf::from(input),
    }
}

#[cfg(test)]
mod tests;
