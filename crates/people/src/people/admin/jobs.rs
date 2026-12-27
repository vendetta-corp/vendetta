//! Slow work the apps start: a person's add, update, or removal, and a
//! sandbox project's creation, removal, or recreation. Each job runs the
//! CLI command that does the same in a terminal, in a process of its own,
//! and follows its `== TARGET: STEP` lines. The newest 32 are kept in memory;
//! a failed job is never retried on its own.

use anyhow::{Context, Result};
use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::Event;
use vendetta_protocol_rt::child::LastingChild;

const KEPT: usize = 32;
/// The most output a job keeps, for its error.
const TAIL: usize = 4096;

pub use vendetta_protocol::rpc::people::{Job, JobKind as Kind, JobResult, JobState as State};

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

#[derive(Default)]
struct Jobs {
    list: Mutex<VecDeque<Job>>,
    publish: OnceLock<Publish>,
}

vendetta_instance::instance_local! {
    static JOBS: OnceLock<Jobs> = OnceLock::new();
}

fn jobs() -> &'static Jobs {
    JOBS.get_or_init(Jobs::default)
}

/// Jobs tell the worker's subscribers each step through `publish`.
pub fn start(publish: Publish) {
    let _ = jobs().publish.set(publish);
}

fn published() {
    if let Some(publish) = jobs().publish.get() {
        publish(&Event::Jobs);
    }
}

pub fn list() -> Vec<Job> {
    jobs().list.lock().unwrap().iter().rev().cloned().collect()
}

#[cfg(test)]
pub fn get(id: &str) -> Option<Job> {
    jobs()
        .list
        .lock()
        .unwrap()
        .iter()
        .find(|job| job.id == id)
        .cloned()
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// A new running job.
pub fn begin(kind: Kind, person: Option<&str>, target: &str, steps: &[&str]) -> Result<Job> {
    let job = Job {
        id: format!(
            "j-{}",
            &vendetta_protocol_rt::process::uuid()?.replace('-', "")[..12]
        ),
        kind,
        person: person.map(str::to_owned),
        target: target.to_owned(),
        step: steps.first().map(|step| (*step).to_owned()),
        steps: steps.iter().map(|step| (*step).to_owned()).collect(),
        state: State::Running,
        error: None,
        started_ms: now_ms(),
        ended_ms: None,
        title: None,
        result: None,
    };
    {
        let mut list = jobs().list.lock().unwrap();
        list.push_back(job.clone());
        while list.len() > KEPT {
            // The oldest finished one goes; running ones stay.
            match list.iter().position(|job| job.state != State::Running) {
                Some(index) => {
                    list.remove(index);
                }
                None => break,
            }
        }
    }
    published();
    Ok(job)
}

pub fn update(id: &str, change: impl FnOnce(&mut Job)) {
    let changed = {
        let mut list = jobs().list.lock().unwrap();
        list.iter_mut().find(|job| job.id == id).map(|job| {
            let before = format!("{job:?}");
            change(job);
            if job.state != State::Running && job.ended_ms.is_none() {
                job.ended_ms = Some(now_ms());
            }
            before != format!("{job:?}")
        })
    };
    if changed == Some(true) {
        published();
    }
}

pub fn fail(id: &str, error: String) {
    update(id, |job| {
        job.state = State::Failed;
        job.error = Some(error);
    });
}

/// This process's own program: on Linux the file it runs, even once a
/// reinstall replaced it; elsewhere the program at its path.
pub(crate) fn own_program() -> std::path::PathBuf {
    if cfg!(target_os = "linux") {
        return "/proc/self/exe".into();
    }
    std::env::current_exe().unwrap_or_else(|_| "vendetta".into())
}

/// The worker's own program, as it runs, and its configuration.
pub fn vendetta(arguments: &[&str]) -> Vec<OsString> {
    let mut argv: Vec<OsString> = vec![own_program().into()];
    if let Some(config) = vendetta_base::config::running() {
        argv.push("--config".into());
        argv.push(config.into());
    }
    argv.extend(arguments.iter().map(OsString::from));
    argv
}

fn command(argv: &[OsString]) -> Result<Command> {
    // `/proc/self/exe` is the worker's own image, so a newer install's
    // binary is never mixed into a run of this one.
    let (program, arguments) = argv.split_first().context("No program")?;
    let mut command = vendetta_instance::command(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// The step a `== TARGET: STEP` line names.
fn step_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("== ")?;
    let (_, step) = rest.rsplit_once(": ")?;
    let step = step.trim();
    (!step.is_empty() && step.len() <= 32 && !step.contains(' ')).then_some(step)
}

/// Keeps a line of the command's output, a URL in it without its login.
fn keep_tail(tail: &Mutex<String>, line: &str) {
    let line = vendetta_base::project_identity::without_login(line);
    let mut tail = tail.lock().unwrap();
    tail.push_str(&line);
    tail.push('\n');
    if tail.len() > TAIL {
        let mut cut = tail.len() - TAIL;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail.drain(..cut);
    }
}

/// Runs `argv` for job `id` in the background, its steps followed, ended
/// with all it started after `limit`, or alone with the worker; `done` then
/// runs with whether it succeeded.
pub fn run(
    id: &str,
    argv: Vec<OsString>,
    limit: Duration,
    done: impl FnOnce(bool) -> Option<JobResult> + Send + 'static,
) -> Result<()> {
    run_reading(id, argv, None, limit, done)
}

/// [`run`], the command reading `input`, a line at most, on its stdin: what
/// its arguments, which every process here can list, must not hold.
pub fn run_reading(
    id: &str,
    argv: Vec<OsString>,
    input: Option<String>,
    limit: Duration,
    done: impl FnOnce(bool) -> Option<JobResult> + Send + 'static,
) -> Result<()> {
    let mut command = command(&argv)?;
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    // The command ends with the worker: a job is the worker's, kept in its
    // memory, and run again from its checks. It ends alone: an image it was
    // building is finished. The death signal follows the thread that started
    // the process, so this one, which outlives it, does.
    let parent = std::process::id() as i32;
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(move || {
            // Linux's alone; elsewhere a job outlives a worker that dies.
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("The worker exited"));
            }
            Ok(())
        });
    }
    let id = id.to_owned();
    vendetta_instance::Builder::new()
        .name("job".into())
        .spawn(move || {
            let tail = Arc::new(Mutex::new(String::new()));
            let told = id.clone();
            let left = move |line: String| println!("Job {told}: {line}");
            let (mut child, readers) = match follow(&id, &mut command, input, &tail, left) {
                Ok(started) => started,
                Err(error) => return fail(&id, format!("{error:#}")),
            };
            let status = child.wait_until(Instant::now() + limit).ok().flatten();
            drop(child);
            for reader in readers {
                let _ = reader.join();
            }
            let ok = status.is_some_and(|status| status.success());
            let result = done(ok);
            let output = tail.lock().unwrap().trim().to_owned();
            update(&id, |job| {
                if ok {
                    job.state = State::Done;
                    job.result = result;
                    job.step = job.steps.last().cloned();
                } else {
                    job.state = State::Failed;
                    job.error = Some(match status {
                        None => format!("Stopped after {} minutes\n{output}", limit.as_secs() / 60),
                        Some(_) => output,
                    });
                }
            });
        })?;
    Ok(())
}

/// The most lines logged of what a job left undone.
const LEFT_MAX: usize = 256;

/// A line naming what a job left undone, for the worker's log as it comes: however the job ends,
/// and however much it prints after. A URL in it goes without its login.
fn left_line(line: &str) -> Option<String> {
    line.starts_with(crate::people::sandboxes::updates::LEFT)
        .then(|| vendetta_base::project_identity::without_login(line))
        .map(|line| line.chars().take(1024).collect())
}

/// Starts the command, with a reader of each of its outputs; `left` hears each [`left_line`].
fn follow(
    id: &str,
    command: &mut Command,
    input: Option<String>,
    tail: &Arc<Mutex<String>>,
    left: impl Fn(String) + Send + 'static,
) -> Result<(LastingChild, [thread::JoinHandle<()>; 2])> {
    let mut child = LastingChild::spawn(command).context("Start the job's command")?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // A command that ended without reading it says why itself.
        let _ = writeln!(stdin, "{input}");
    }
    let stdout = child.stdout.take().context("No stdout")?;
    let stderr = child.stderr.take().context("No stderr")?;
    let (out_id, out_tail) = (id.to_owned(), tail.clone());
    let out = vendetta_instance::Builder::new()
        .name("job-out".into())
        .spawn(move || {
            let mut logged = 0;
            for line in BufReader::new(stdout.take(64 << 20)).lines() {
                let Ok(line) = line else { break };
                if let Some(step) = step_of(&line) {
                    let step = step.to_owned();
                    update(&out_id, |job| job.step = Some(step));
                }
                if logged < LEFT_MAX
                    && let Some(line) = left_line(&line)
                {
                    logged += 1;
                    left(line);
                }
                keep_tail(&out_tail, &line);
            }
        })?;
    let err_tail = tail.clone();
    let err = vendetta_instance::Builder::new()
        .name("job-err".into())
        .spawn(move || {
            for line in BufReader::new(stderr.take(64 << 20)).lines() {
                let Ok(line) = line else { break };
                keep_tail(&err_tail, &line);
            }
        })?;
    Ok((child, [out, err]))
}

/// Runs `argv` to its end, for a quick command: its standard output, or
/// an error with what it said.
pub(crate) fn run_now(argv: &[OsString], limit: Duration) -> Result<String> {
    let output = crate::people::sandboxes::provisioner::bounded(command(argv)?, limit)?;
    let stdout = output.stdout.clone();
    if output.success() {
        return Ok(stdout);
    }
    let stderr = &output.stderr;
    let said = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it failed")
        .trim()
        .trim_start_matches("Error: ")
        .to_owned();
    anyhow::bail!("{said}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_read_from_their_lines() {
        assert_eq!(step_of("== ana: linger"), Some("linger"));
        assert_eq!(step_of("== groceries: image"), Some("image"));
        assert_eq!(step_of("$ sudo true"), None);
        assert_eq!(step_of("== ana: two words"), None);
    }

    #[test]
    fn a_job_that_fails_still_names_the_agents_it_did_not_resume() {
        // More follows than the tail its record keeps.
        let script = "echo 'Not resumed Notes (codex:1): no transcript of it was found'; \
                      i=0; while [ $i -lt 400 ]; do echo \"Pulled layer $i of the image\"; i=$((i+1)); done; exit 1";
        let mut command = command(&["sh".into(), "-c".into(), script.into()]).unwrap();
        let tail = Arc::default();
        let (told, left) = std::sync::mpsc::channel();
        let left_to = move |line| told.send(line).unwrap();
        let (mut child, readers) = follow("none", &mut command, None, &tail, left_to).unwrap();
        let ended = child.wait_until(Instant::now() + Duration::from_secs(20));
        assert!(!ended.unwrap().unwrap().success());
        for reader in readers {
            reader.join().unwrap();
        }
        assert!(!tail.lock().unwrap().contains("Notes"));
        assert_eq!(
            left.iter().collect::<Vec<_>>(),
            ["Not resumed Notes (codex:1): no transcript of it was found"]
        );
    }

    #[test]
    fn a_job_follows_its_command_and_keeps_its_error() {
        let job = begin(Kind::ProjectCreate, None, "g", &["config", "image"]).unwrap();
        run(
            &job.id,
            vec![
                "sh".into(),
                "-c".into(),
                "echo '== g: config'; echo '== g: image'; echo broke >&2; exit 3".into(),
            ],
            Duration::from_secs(10),
            |_| None,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let ended = loop {
            let current = get(&job.id).unwrap();
            if current.state != State::Running {
                break current;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(ended.state, State::Failed);
        assert_eq!(ended.step.as_deref(), Some("image"));
        assert!(ended.error.unwrap().contains("broke"));
        assert!(ended.ended_ms.is_some());

        let job = begin(Kind::ProjectCreate, None, "h", &["config", "ready"]).unwrap();
        run(
            &job.id,
            vec!["sh".into(), "-c".into(), "echo '== h: config'".into()],
            Duration::from_secs(10),
            |ok| {
                ok.then(|| {
                    JobResult::Made(vendetta_protocol::rpc::people::Made { name: "h".into() })
                })
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let ended = loop {
            let current = get(&job.id).unwrap();
            if current.state != State::Running {
                break current;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(ended.state, State::Done);
        assert_eq!(ended.step.as_deref(), Some("ready"));
        assert_eq!(
            ended.result,
            Some(JobResult::Made(vendetta_protocol::rpc::people::Made {
                name: "h".into()
            }))
        );
    }

    #[test]
    fn a_job_reads_its_input_and_keeps_no_user_info_of_a_url() {
        let job = begin(Kind::ProjectClone, None, "r", &["clone"]).unwrap();
        run_reading(
            &job.id,
            vec![
                "sh".into(),
                "-c".into(),
                "read url; echo \"cannot read $url\" >&2; exit 1".into(),
            ],
            Some("https://me:pw@h.dev/r".into()),
            Duration::from_secs(10),
            |_| None,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while get(&job.id).unwrap().state == State::Running {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(20));
        }
        let ended = get(&job.id).unwrap();
        assert_eq!(ended.error.as_deref(), Some("cannot read https://h.dev/r"));
        assert!(!format!("{ended:?}").contains("pw"));
    }

    #[test]
    fn only_the_newest_are_kept() {
        for index in 0..40 {
            let job = begin(Kind::PeopleUpdate, None, &format!("t{index}"), &["copy"]).unwrap();
            update(&job.id, |job| job.state = State::Done);
        }
        assert!(list().len() <= KEPT + 4);
        assert_eq!(list()[0].target, "t39");
    }
}
