//! A reply's video that phones and browsers cannot play as it is, converted
//! with ffmpeg to H.264 and AAC on one background thread, one at a time, and
//! sent below the reply once kept; the reply says it follows. A conversion a
//! restart cut off is tried once more at start.

use super::*;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Mutex as StdMutex, OnceLock,
        mpsc::{self, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};
use vendetta_media::video::{Linked, MAX_VIDEO_BYTES, Refusal};

/// The largest video converted.
const MAX_INPUT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Conversions waiting behind the one running.
const WAITING: usize = 4;
/// How long one conversion may take.
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// One video to convert, and where it goes.
struct Job {
    topic: Option<String>,
    anchor: String,
    path: PathBuf,
    /// Local staged copy when converting a video from another machine.
    input: Option<PathBuf>,
    quiet: bool,
    /// The ffmpeg found when it was put in line.
    ffmpeg: &'static Path,
}

static QUEUE: OnceLock<StdMutex<Option<SyncSender<Job>>>> = OnceLock::new();

/// Puts a reply's video in line to convert: `Converting` once it waits, or
/// why it will not be.
pub(super) fn enqueue(
    hub: &Arc<Hub>,
    topic: Option<&str>,
    anchor: &str,
    path: &Path,
    size: u64,
    quiet: bool,
) -> std::result::Result<(), Refusal> {
    enqueue_input(hub, topic, anchor, path, None, size, quiet)
}

pub(super) fn enqueue_staged(
    hub: &Arc<Hub>,
    topic: Option<&str>,
    anchor: &str,
    path: &Path,
    staged: &Path,
    size: u64,
    quiet: bool,
) -> std::result::Result<(), Refusal> {
    if size > MAX_INPUT_BYTES {
        return Err(Refusal::TooLarge);
    }
    if converter().is_none() {
        return Err(Refusal::NoConverter);
    }
    let directory = hub.media().directory().to_owned();
    let suffix = crate::random_bytes::<8>()
        .map(|bytes| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
        .map_err(|_| Refusal::Unreadable)?;
    let input = directory.join(format!(".convert-src-{suffix}"));
    if fs::copy(staged, &input).is_err() {
        let _ = fs::remove_file(&input);
        return Err(Refusal::Unreadable);
    }
    let enqueued = enqueue_input(hub, topic, anchor, path, Some(input.clone()), size, quiet);
    if enqueued.is_err() {
        let _ = fs::remove_file(&input);
    }
    enqueued
}

fn enqueue_input(
    hub: &Arc<Hub>,
    topic: Option<&str>,
    anchor: &str,
    path: &Path,
    input: Option<PathBuf>,
    size: u64,
    quiet: bool,
) -> std::result::Result<(), Refusal> {
    if size > MAX_INPUT_BYTES {
        return Err(Refusal::TooLarge);
    }
    let Some(ffmpeg) = converter() else {
        return Err(Refusal::NoConverter);
    };
    let job = Job {
        topic: topic.map(str::to_owned),
        anchor: anchor.to_owned(),
        path: path.to_owned(),
        input,
        quiet,
        ffmpeg,
    };
    let mut queue = QUEUE
        .get_or_init(|| StdMutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let sender = queue.get_or_insert_with(|| start(hub.clone()));
    match sender.try_send(job) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) => Err(Refusal::Busy),
        Err(TrySendError::Disconnected(_)) => {
            *queue = None;
            Err(Refusal::Busy)
        }
    }
}

/// Conversions a restart cut off, from the store's decisions: each tried
/// once more, marked so a second cut leaves it refused.
pub(crate) fn resume(hub: &Arc<Hub>) {
    let cut: Vec<(Option<String>, String, PathBuf)> = hub.media().converting();
    for (topic, anchor, path) in cut {
        let _ = hub.media().record_reply_refusal(
            topic.as_deref(),
            &anchor,
            &path,
            Refusal::NotConverted,
        );
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(u64::MAX);
        if enqueue(hub, topic.as_deref(), &anchor, &path, size, true).is_ok() {
            let _ = hub.media().record_reply_refusal(
                topic.as_deref(),
                &anchor,
                &path,
                Refusal::Converting,
            );
        }
    }
}

fn start(hub: Arc<Hub>) -> SyncSender<Job> {
    let (sender, jobs) = mpsc::sync_channel::<Job>(WAITING);
    std::thread::Builder::new()
        .name("video-convert".into())
        .spawn(move || {
            for job in jobs {
                run(&hub, &job);
            }
        })
        .expect("the conversion thread starts");
    sender
}

#[cfg(test)]
thread_local! {
    /// The converter a test runs in its place, its thread's alone, since
    /// `cargo test` runs tests side by side in one process; none by default.
    pub(crate) static TEST_CONVERTER: std::cell::Cell<Option<&'static Path>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn converter() -> Option<&'static Path> {
    TEST_CONVERTER.get()
}

/// The ffmpeg on PATH, looked up once.
#[cfg(not(test))]
fn converter() -> Option<&'static Path> {
    use std::os::unix::fs::PermissionsExt;
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join("ffmpeg"))
                    .find(|candidate| {
                        fs::metadata(candidate)
                            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    })
            })
        })
        .as_deref()
}

fn run(hub: &Arc<Hub>, job: &Job) {
    let name = job
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| job.path.display().to_string());
    match convert(hub, job) {
        Ok(blob) => {
            if send(hub, job, Kind::Video, String::new(), Some(blob)).is_err() {
                eprintln!("app: a converted video's chat is gone");
            }
        }
        Err(why) => {
            let _ = hub.media().record_reply_refusal(
                job.topic.as_deref(),
                &job.anchor,
                &job.path,
                Refusal::NotConverted,
            );
            let text = format!("Video {name} could not be converted: {why}. It stays a link.");
            let _ = send(hub, job, Kind::Text, text, None);
        }
    }
    if let Some(input) = &job.input {
        let _ = fs::remove_file(input);
    }
}

/// Converts and keeps the video, recorded as the reply's: its blob.
fn convert(hub: &Arc<Hub>, job: &Job) -> std::result::Result<wire::BlobRef, String> {
    let ffmpeg = job.ffmpeg;
    let source = job.input.as_deref().unwrap_or(&job.path);
    let metadata = fs::symlink_metadata(source).map_err(|_| "the file is gone".to_owned())?;
    if !metadata.is_file() || metadata.len() > MAX_INPUT_BYTES {
        return Err("it is not a regular file of at most 2 GiB".into());
    }
    let directory = hub.media().directory().to_owned();
    let output = directory.join(format!(
        ".convert-{}.mp4",
        crate::random_bytes::<8>()
            .map(|bytes| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
            .map_err(|_| "no randomness".to_owned())?
    ));
    let result = (|| {
        let mut input = std::ffi::OsString::from("file:");
        input.push(source.as_os_str());
        let mut command = Command::new(ffmpeg);
        command
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(&input)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                "-c:a",
                "aac",
                "-b:a",
                "160k",
                "-movflags",
                "+faststart",
                "-fs",
            ])
            .arg(MAX_VIDEO_BYTES.to_string())
            .args(["-f", "mp4"])
            .arg(&output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Below the agents and the desktop.
        unsafe {
            use std::os::unix::process::CommandExt;
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                Ok(())
            });
        }
        let mut child = vendetta_protocol_rt::child::OwnedChild::spawn(&mut command)
            .map_err(|_| "ffmpeg did not start".to_owned())?;
        let deadline = Instant::now() + vendetta_protocol::deadline("CONVERT", LIMIT);
        let Ok(Some(status)) = child.wait_until(deadline) else {
            return Err("it took longer than 15 minutes".to_owned());
        };
        if !status.success() {
            return Err("ffmpeg could not read it as a video".into());
        }
        let size = fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
        if size >= MAX_VIDEO_BYTES - 1024 * 1024 {
            return Err("it would pass 256 MiB converted".into());
        }
        let name = job
            .path
            .file_stem()
            .map(|stem| format!("{}.mp4", stem.to_string_lossy()))
            .unwrap_or_else(|| "video.mp4".into());
        let staged = crate::media_store::Store::stage_media(&directory, &output, Linked::Video)
            .map_err(|refusal| refusal.to_string())?
            .named(name);
        let mut media = hub.media();
        if media.reply_bytes(job.topic.as_deref(), &job.anchor) + staged.size()
            > super::media::MAX_REPLY_VIDEO_BYTES
        {
            return Err(Refusal::ReplyTooLarge.to_string());
        }
        let id = media
            .commit(staged, job.topic.as_deref())
            .map_err(|_| Refusal::Unkept.to_string())?;
        media
            .record_export(job.topic.as_deref(), &job.anchor, &job.path, &id)
            .map_err(|_| Refusal::Unkept.to_string())?;
        media
            .blob_ref(&id)
            .ok_or_else(|| Refusal::Unkept.to_string())
    })();
    let _ = fs::remove_file(&output);
    result
}

/// Adds a message below the reply, in its chat while the chat is there.
fn send(
    hub: &Arc<Hub>,
    job: &Job,
    kind: Kind,
    text: String,
    blob: Option<wire::BlobRef>,
) -> Result<()> {
    let mut state = hub.lock();
    ensure!(
        state.destination(job.topic.as_deref()).is_some(),
        "Unknown or deleted app topic"
    );
    let id = state.next_id().to_string();
    let mut message = wire::Message::new(
        id,
        job.topic.clone(),
        Sender::Agent,
        crate::app_devices::now_ms(),
        kind,
        text,
    );
    match blob {
        Some(blob) => {
            message.same.push(wire::media_key(&job.anchor, &blob.id));
            message.blobs.push(blob);
        }
        None => message.format = TextFormat::Plain,
    }
    message.quiet = state.quiet_in(message.topic.as_deref(), job.quiet);
    if !job.quiet {
        super::reads::notify(&mut state, &message);
    }
    state.push_message(message);
    drop(state);
    hub.changed.notify_all();
    Ok(())
}
