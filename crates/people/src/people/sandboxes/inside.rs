//! What a sandbox's own worker does that the host's never does: it loads the
//! images and pages its agents name, so the host never opens a path of the
//! sandbox's. The bounds are a local agent's.

use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use std::{collections::HashSet, path::Path};
use vendetta_protocol::MessageImage;

/// The most a reply's images may weigh together.
const MAX_TOTAL: usize = 16 * 1024 * 1024;
/// The most a reply may attach.
const MAX_IMAGES: usize = 10;
/// The most a page may weigh, as a local agent's.
const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;

fn encoded(image: &vendetta_media::Image) -> MessageImage {
    MessageImage {
        mime_type: image.mime().into(),
        data: base64::engine::general_purpose::STANDARD.encode(image.bytes()),
    }
}

/// The images a reply names, loaded as a local agent's are: at most ten after
/// its native ones, 8 MiB each and 16 MiB together, each validated.
pub fn load_references(
    references: &[String],
    native: &[MessageImage],
    cwd: &str,
    local_root: Option<&Path>,
) -> Result<Vec<MessageImage>> {
    let mut seen = HashSet::new();
    let mut loaded = Vec::new();
    let mut total: usize = native.iter().map(|image| image.data.len() / 4 * 3).sum();
    for target in references {
        let Some((scoped, path)) = vendetta_media::image_reference_path(target)? else {
            continue;
        };
        let path = if scoped || path.is_absolute() {
            path
        } else {
            ensure!(
                Path::new(cwd).is_absolute(),
                "Relative image requires the agent's exact working directory"
            );
            Path::new(cwd).join(path)
        };
        if !seen.insert((scoped, path.clone())) {
            continue;
        }
        let image = if scoped {
            vendetta_media::Image::read_scoped(
                local_root.context("Exact session artifact root is unavailable")?,
                &path,
            )?
        } else {
            vendetta_media::Image::read(&path)?
        };
        total += image.bytes().len();
        ensure!(total <= MAX_TOTAL, "A reply's images exceed 16 MiB");
        loaded.push(encoded(&image));
        ensure!(
            native.len() + loaded.len() <= MAX_IMAGES,
            "An assistant reply may attach at most ten images"
        );
    }
    Ok(loaded)
}

/// One image at an absolute path, validated.
pub fn file_image(path: &str) -> Result<MessageImage> {
    let path = Path::new(path);
    ensure!(path.is_absolute(), "Name the image by its absolute path");
    Ok(encoded(&vendetta_media::Image::read(path)?))
}

/// How long a photo file the worker wrote is kept.
const PHOTO_LIFETIME: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// The most photo files the worker keeps at once.
const MAX_PHOTOS: usize = 256;

/// A prompt delivering images to a provider with no native image input, as
/// a messaging plugin on this machine would: each image a private file on
/// this worker (a sandbox's, or one a plugin elsewhere sent them to, such as
/// the coordinator's app), kept 24 hours, named in the prompt. The folder is
/// a media folder of the notifications directory, which marks the files as
/// the owner's uploads.
pub fn photo_prompt(images: &[vendetta_media::Image], text: &str) -> Result<String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let directory = vendetta_protocol::media_folder(
        &vendetta_protocol::notifications_directory().join("worker-photos.json"),
    );
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    let now = std::time::SystemTime::now();
    let mut kept = 0;
    for entry in std::fs::read_dir(&directory)?.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > PHOTO_LIFETIME);
        if old {
            let _ = std::fs::remove_file(entry.path());
        } else {
            kept += 1;
        }
    }
    ensure!(
        kept + images.len() <= MAX_PHOTOS,
        "This worker keeps too many photos; older ones expire after 24 hours"
    );
    let mut prompt = text.to_owned();
    for image in images {
        let path = directory.join(format!(
            "image-{}.{}",
            vendetta_protocol::process::uuid()?,
            image.extension()
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        std::io::Write::write_all(&mut file, image.bytes())?;
        prompt = vendetta_protocol::with_photo_file(&prompt, &path);
    }
    Ok(prompt)
}

fn valid_page(page: &str) -> bool {
    !page.is_empty()
        && page.len() <= 200
        && !page.starts_with('.')
        && !page
            .chars()
            .any(|ch| ch == '/' || ch == '\\' || ch.is_control())
}

/// A page from this sandbox's pages folder, base64.
pub fn page(page: &str) -> Result<String> {
    ensure!(valid_page(page), "Not a page name: {page}");
    let directory = vendetta_protocol::state_directory().join("pages");
    let root = std::fs::canonicalize(&directory).context("This sandbox has no pages")?;
    let path = std::fs::canonicalize(directory.join(format!("{page}.html")))
        .with_context(|| format!("No page {page}"))?;
    let metadata = std::fs::metadata(&path)?;
    ensure!(
        path.starts_with(&root) && metadata.is_file() && metadata.len() <= MAX_PAGE_BYTES,
        "Not a page in this sandbox's pages folder"
    );
    Ok(base64::engine::general_purpose::STANDARD.encode(std::fs::read(path)?))
}

/// A plugin command's caller, as the host is told: its work tree's top and
/// branch, read here, where the sandbox's own git may run; the host runs
/// nothing in the clone and treats both as claims.
pub fn with_place(mut caller: serde_json::Value) -> serde_json::Value {
    use std::time::{Duration, Instant};
    let Some(cwd) = caller["cwd"].as_str().map(str::to_owned) else {
        return caller;
    };
    let Ok(mut child) = vendetta_instance::command("git")
        .args([
            "-C",
            &cwd,
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--abbrev-ref",
            "HEAD",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return caller;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return caller;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut out);
    }
    let mut lines = out.lines();
    if let (Some(top), Some(branch)) = (lines.next(), lines.next()) {
        caller["top"] = serde_json::json!(top);
        if branch != "HEAD" {
            caller["branch"] = serde_json::json!(branch);
        }
    }
    caller
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0, 0, 0, 255])
            .unwrap();
        bytes
    }

    #[test]
    fn a_photo_prompt_names_each_photo_as_a_private_file_after_the_caption() {
        let image = vendetta_media::Image::from_bytes(png()).unwrap();
        let prompt =
            photo_prompt(std::slice::from_ref(&image), "What is in this picture?").unwrap();
        assert!(
            prompt.starts_with("What is in this picture?\n\n"),
            "{prompt}"
        );
        assert_eq!(prompt.matches("What is in this picture?").count(), 1);
        let (_, after) = prompt
            .split_once("not a native attachment): ")
            .unwrap_or_else(|| panic!("{prompt}"));
        let path: String = serde_json::Deserializer::from_str(after)
            .into_iter()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), png());
        // A media folder of the notifications directory: the owner's upload.
        let folder = std::path::Path::new(&path).parent().unwrap();
        assert_eq!(
            folder.parent().unwrap(),
            vendetta_protocol::notifications_directory()
        );
        assert!(vendetta_protocol::is_media_folder(
            folder.file_name().unwrap().to_str().unwrap()
        ));
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&path).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn references_load_as_messaging_would() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        std::fs::write(dir.path().join("plot.png"), png()).unwrap();
        std::fs::write(dir.path().join("fake.png"), b"not an image").unwrap();
        let cwd = dir.path().to_str().unwrap();
        let loaded = load_references(
            &["plot.png".into(), format!("{cwd}/plot.png")],
            &[],
            cwd,
            None,
        )
        .unwrap();
        assert_eq!(loaded.len(), 1, "the same image twice is attached once");
        assert_eq!(loaded[0].mime_type, "image/png");
        assert!(load_references(&["fake.png".into()], &[], cwd, None).is_err());
        assert!(load_references(&["plot.png".into()], &[], "relative", None).is_err());
        let ten: Vec<MessageImage> = (0..10).map(|_| loaded[0].clone()).collect();
        assert!(load_references(&["plot.png".into()], &ten, cwd, None).is_err());
        assert!(file_image("plot.png").is_err());
        assert_eq!(
            file_image(&format!("{cwd}/plot.png")).unwrap().mime_type,
            "image/png"
        );
    }

    #[test]
    fn page_names_are_single_file_names() {
        for good in ["2026-11-05-plan", "a b"] {
            assert!(valid_page(good), "{good}");
        }
        for bad in ["", ".hidden", "a/b", "../x", "a\nb", "a\\b"] {
            assert!(!valid_page(bad), "{bad}");
        }
    }
}
