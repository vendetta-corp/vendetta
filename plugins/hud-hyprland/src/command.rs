//! Command sections: a program prints its section as JSON lines, each
//! replacing what its card shows, and runs again a while after it exits. A
//! script can print once and exit, or stay and print on every change.
use crate::section::Section;
use anyhow::{Context, Result};
use std::{
    io::{BufRead, BufReader, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Room for 50 full rows.
const MAX_LINE: u64 = 256 * 1024;
/// The environment variable that names the section to its program.
const SECTION_ENV: &str = "MUXSCOPE_HUD_SECTION";

/// A section program, run again and again until dropped.
pub struct Runner {
    sections: Receiver<Result<Section, String>>,
    running: Arc<Mutex<Option<u32>>>,
    stop: Arc<AtomicBool>,
}

impl Runner {
    pub fn start(name: &str, argv: &[String], interval: Duration) -> Result<Self> {
        let (sender, sections) = mpsc::channel();
        let running = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (name, argv) = (name.to_owned(), argv.to_vec());
            let (running, stop) = (running.clone(), stop.clone());
            thread::Builder::new()
                .name(format!("hud-{name}"))
                .spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        if !run(&name, &argv, &running, &sender) {
                            return;
                        }
                        let deadline = Instant::now() + interval;
                        while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
                            thread::sleep(Duration::from_millis(50));
                        }
                    }
                })
                .context("could not start a section program")?;
        }
        Ok(Self {
            sections,
            running,
            stop,
        })
    }

    /// The newest section the program printed, or why it has none.
    pub fn poll(&self) -> Option<Result<Section, String>> {
        self.sections.try_iter().last()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(pid) = self.running.lock().unwrap().take() {
            terminate(pid);
        }
    }
}

/// End a program and whatever it started: each leads its own process group.
fn terminate(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if let Ok(pid) = i32::try_from(pid) {
        // SAFETY: kill takes plain integers and reads no memory.
        unsafe { kill(-pid, 15) };
    }
}

/// One run: forward each line until the program exits. `false` once nobody
/// listens any more.
fn run(
    name: &str,
    argv: &[String],
    running: &Mutex<Option<u32>>,
    sections: &Sender<Result<Section, String>>,
) -> bool {
    let program = &argv[0];
    let mut child = match spawn(name, argv) {
        Ok(child) => child,
        Err(error) => return sections.send(Err(format!("{error:#}"))).is_ok(),
    };
    *running.lock().unwrap() = Some(child.id());
    let mut printed = false;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        loop {
            let section = match line(&mut reader) {
                Ok(None) => break,
                Ok(Some(line)) => serde_json::from_slice::<Section>(&line)
                    .map_err(|error| format!("{program} printed an invalid section: {error}")),
                Err(error) => {
                    terminate(child.id());
                    Err(format!("{program}: {error:#}"))
                }
            };
            // A bad line shows until a good one replaces it; reading goes
            // on, so a running program never blocks on a full pipe.
            printed |= section.is_ok();
            if sections.send(section).is_err() {
                terminate(child.id());
                let _ = child.wait();
                return false;
            }
        }
    }
    let status = child.wait();
    running.lock().unwrap().take();
    match status {
        Ok(status) if !status.success() && !printed => sections
            .send(Err(format!("{program} failed ({status})")))
            .is_ok(),
        _ => true,
    }
}

fn spawn(name: &str, argv: &[String]) -> Result<Child> {
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .env(SECTION_ENV, name)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .process_group(0);
    // SAFETY: prctl takes plain integers; the closure allocates nothing.
    unsafe {
        command.pre_exec(|| {
            unsafe extern "C" {
                fn prctl(option: i32, argument: u64, ...) -> i32;
            }
            // PR_SET_PDEATHSIG: the program ends with the HUD, however it ends.
            prctl(1, 15);
            Ok(())
        });
    }
    command
        .spawn()
        .with_context(|| format!("Could not run {}", argv[0]))
}

/// The next line, or `None` at the end.
fn line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    reader.take(MAX_LINE + 1).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        line.len() as u64 <= MAX_LINE,
        "a section line is longer than 256 KiB"
    );
    Ok(Some(line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(body: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), body.into()]
    }

    fn next(runner: &Runner) -> Result<Section, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(section) = runner.sections.recv_timeout(Duration::from_millis(50)) {
                return section;
            }
            assert!(Instant::now() < deadline, "no section arrived");
        }
    }

    #[test]
    fn each_line_is_a_section_and_the_program_runs_again() {
        let runner = Runner::start(
            "ci",
            &script(r#"echo "{\"title\": \"$MUXSCOPE_HUD_SECTION\"}"; echo '{"title": "second"}'"#),
            Duration::from_millis(100),
        )
        .unwrap();
        assert_eq!(next(&runner).unwrap().title, "ci");
        assert_eq!(next(&runner).unwrap().title, "second");
        // Run again after the interval.
        assert_eq!(next(&runner).unwrap().title, "ci");
    }

    #[test]
    fn bad_lines_and_failures_are_errors() {
        let runner =
            Runner::start("bad", &script("echo 'not json'"), Duration::from_secs(60)).unwrap();
        assert!(
            next(&runner)
                .unwrap_err()
                .contains("printed an invalid section")
        );
        let runner = Runner::start("fails", &script("exit 3"), Duration::from_secs(60)).unwrap();
        assert!(next(&runner).unwrap_err().contains("failed"));
        let runner = Runner::start(
            "missing",
            &["/nonexistent/section".into()],
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(next(&runner).unwrap_err().contains("Could not run"));
    }

    #[test]
    fn dropping_the_runner_ends_a_running_program() {
        let directory = tempfile::tempdir().unwrap();
        let pid_file = directory.path().join("pid");
        let runner = Runner::start(
            "stays",
            &script(&format!(
                "echo $$ > {}; echo '{{}}'; exec sleep 30",
                pid_file.display()
            )),
            Duration::from_secs(60),
        )
        .unwrap();
        next(&runner).unwrap();
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        drop(runner);
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::path::Path::new(&format!("/proc/{pid}")).exists()
            && std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|stat| !stat.contains(") Z "))
        {
            assert!(Instant::now() < deadline, "the program outlived its runner");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
