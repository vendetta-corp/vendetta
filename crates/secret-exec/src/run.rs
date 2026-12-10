//! Running the command: [`Exec`] for `vendetta secret exec`, [`Capture`] for
//! `vendetta secret save --from`.

use crate::{
    Error, Secret,
    dir::PrivateDir,
    redact::{Patterns, Redactor, trim_line_breaks},
    signals::{Forwarding, protect},
    valid_name,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, process::ExitStatusExt},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
};
use vendetta_protocol::secrets::MAX_VALUE;
use zeroize::Zeroizing;

/// What one read of the command's output takes.
const READ: usize = 16 * 1024;
/// The most of a captured command's stderr held to print.
const MAX_STDERR: usize = 64 * 1024;

type Sink = Box<dyn Write + Send>;

/// A command and the values it gets. Values go in its environment, on its stdin, or in
/// files, never in its arguments; its stdout and stderr are redacted.
pub struct Exec {
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(String, Secret)>,
    stdin: Vec<Secret>,
    files: Vec<(String, Secret)>,
    root: Option<PathBuf>,
    stdout: Option<Sink>,
    stderr: Option<Sink>,
}

impl Exec {
    /// `program` found on `PATH` as a shell would, with `args`.
    pub fn new<A: Into<OsString>>(
        program: impl Into<OsString>,
        args: impl IntoIterator<Item = A>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            env: Vec::new(),
            stdin: Vec::new(),
            files: Vec::new(),
            root: None,
            stdout: None,
            stderr: None,
        }
    }

    /// `--env NAME=REF`: the variable `name` holds the value.
    pub fn env(mut self, name: impl Into<String>, value: Secret) -> Self {
        self.env.push((name.into(), value));
        self
    }

    /// `--stdin REF`: the command reads the value, exactly, then end of file. At most one.
    pub fn stdin(mut self, value: Secret) -> Self {
        self.stdin.push(value);
        self
    }

    /// `--file NAME=REF`: the value is in a 0600 file `name` in [`PrivateDir`], and the
    /// variable `name` holds its path. The directory is removed when the command exits.
    pub fn file(mut self, name: impl Into<String>, value: Secret) -> Self {
        self.files.push((name.into(), value));
        self
    }

    /// The private directory's root, in place of [`crate::secrets_root`].
    pub fn files_in(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = Some(root.into());
        self
    }

    /// Where the redacted output goes, in place of this process's stdout and stderr.
    pub fn output(
        mut self,
        stdout: impl Write + Send + 'static,
        stderr: impl Write + Send + 'static,
    ) -> Self {
        self.stdout = Some(Box::new(stdout));
        self.stderr = Some(Box::new(stderr));
        self
    }

    /// Runs the command and waits for it and for its output to end (as a pipeline would:
    /// a background process it leaves holding the output keeps this waiting). Returns its
    /// status; [`crate::exit_with`] passes it on. Nothing runs when a name or value is
    /// refused. A signal that comes before the command starts stops it from starting and
    /// is returned as its status.
    ///
    /// First this process is made safe to hold values: no core dump and, on Linux, not
    /// dumpable; it stays so (the command gets its own core limit back).
    ///
    /// Call it from a thread that lives until it returns, such as the CLI's main thread: on
    /// Linux the command gets SIGTERM when the thread that started it exits
    /// (`PR_SET_PDEATHSIG` follows the thread, not the process). `run` itself waits on that
    /// thread, so only this process dying ends the command early.
    ///
    /// Output that ends in what could be the start of a value or its base64 is held until
    /// more output or the end, so an interactive prompt that ends that way shows late; a
    /// partial match is never let out early.
    pub fn run(self) -> Result<ExitStatus, Error> {
        let core = protect();
        self.check()?;
        let values = self.env.iter().chain(&self.files).map(|(_, value)| value);
        let patterns = Patterns::new(values.chain(&self.stdin).map(Secret::expose));
        let mut forwarding = Forwarding::install().map_err(Error::Io)?;
        let dir = match (&self.files[..], &self.root) {
            ([], _) => None,
            (_, Some(root)) => Some(PrivateDir::create_in(root)?),
            (_, None) => Some(PrivateDir::create()?),
        };
        let mut command = command(&self.program, &self.args, core);
        for (name, value) in &self.env {
            command.env(name, OsStr::from_bytes(value.expose()));
        }
        if let Some(dir) = &dir {
            for (name, value) in &self.files {
                command.env(name, dir.write(name, value)?);
            }
        }
        if let Some(signal) = forwarding.pending() {
            return Ok(ExitStatus::from_raw(signal));
        }
        let stdin_value = self.stdin.first();
        command
            .stdin(match stdin_value {
                Some(_) => Stdio::piped(),
                None => Stdio::inherit(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(Error::Spawn)?;
        drop(command);
        forwarding.started(child.id());
        let (stdout, stderr, stdin) =
            (child.stdout.take(), child.stderr.take(), child.stdin.take());
        let sinks = (
            self.stdout.unwrap_or_else(|| Box::new(io::stdout())),
            self.stderr.unwrap_or_else(|| Box::new(io::stderr())),
        );
        thread::scope(|scope| {
            let patterns = &patterns;
            let (out_sink, err_sink) = sinks;
            vendetta_instance::scoped(scope, move || pump(stdout, out_sink, patterns));
            vendetta_instance::scoped(scope, move || pump(stderr, err_sink, patterns));
            if let (Some(mut pipe), Some(value)) = (stdin, stdin_value) {
                // Fails when the command exits without reading it all, which is its choice.
                vendetta_instance::scoped(scope, move || {
                    let _ = pipe.write_all(value.expose());
                });
            }
            let status = wait(&mut child, &mut forwarding);
            drop(dir);
            status
        })
    }

    fn check(&self) -> Result<(), Error> {
        if self.stdin.len() > 1 {
            return Err(Error::Stdin);
        }
        let mut names: Vec<&str> = Vec::new();
        for (name, value) in self.env.iter().chain(&self.files) {
            if !valid_name(name) {
                return Err(Error::Name(name.clone()));
            }
            if names.contains(&name.as_str()) {
                return Err(Error::Duplicate(name.clone()));
            }
            names.push(name);
            if value.len() > MAX_VALUE {
                return Err(Error::TooLarge(name.clone()));
            }
        }
        if let Some((name, _)) = self
            .env
            .iter()
            .find(|(_, value)| value.expose().contains(&0))
        {
            return Err(Error::Nul(name.clone()));
        }
        if self.stdin.iter().any(|value| value.len() > MAX_VALUE) {
            return Err(Error::TooLarge("stdin".to_owned()));
        }
        Ok(())
    }
}

/// A command whose stdout becomes a value, for `save --from`: never printed, at most
/// [`MAX_VALUE`] bytes, its trailing line breaks dropped. Its stderr is held (the first
/// 64 KiB) and printed once it exits, with the value redacted, so a script that echoes or
/// traces what it minted does not show it. Its stdin is this process's.
pub struct Capture {
    program: OsString,
    args: Vec<OsString>,
    stderr: Option<Sink>,
}

impl Capture {
    pub fn new<A: Into<OsString>>(
        program: impl Into<OsString>,
        args: impl IntoIterator<Item = A>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            stderr: None,
        }
    }

    /// Where its redacted stderr goes, in place of this process's stderr.
    pub fn stderr(mut self, sink: impl Write + Send + 'static) -> Self {
        self.stderr = Some(Box::new(sink));
        self
    }

    /// The value, once the command exits successfully: [`Error::Exited`] otherwise,
    /// [`Error::TooLarge`] past [`MAX_VALUE`] (its stdout is then closed early), and
    /// [`Error::Empty`] for no output. As [`Exec::run`], it first makes this process safe
    /// to hold values, and must be called from a thread that lives until it returns.
    pub fn run(self) -> Result<Secret, Error> {
        let core = protect();
        let mut forwarding = Forwarding::install().map_err(Error::Io)?;
        let mut command = command(&self.program, &self.args, core);
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(signal) = forwarding.pending() {
            return Err(Error::Exited(ExitStatus::from_raw(signal)));
        }
        let mut child = command.spawn().map_err(Error::Spawn)?;
        forwarding.started(child.id());
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let (value, status, held) = thread::scope(|scope| {
            let held = vendetta_instance::scoped(scope, move || hold(stderr));
            let value = read_value(stdout);
            let status = wait(&mut child, &mut forwarding);
            let held = held
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (value, status, held)
        });
        let (mut value, too_large) = value;
        let mut sink = self.stderr.unwrap_or_else(|| Box::new(io::stderr()));
        let (text, cut) = held;
        if !text.is_empty() {
            let patterns = Patterns::new([&value[..]]);
            let mut redactor = Redactor::new(&patterns);
            let mut out = Vec::new();
            redactor.feed(&text, &mut out);
            redactor.finish(&mut out);
            if cut {
                out.extend_from_slice(b"\n[more output cut]\n");
            }
            let _ = sink.write_all(&out).and_then(|()| sink.flush());
        }
        let status = status?;
        if too_large {
            return Err(Error::TooLarge("output".to_owned()));
        }
        if !status.success() {
            return Err(Error::Exited(status));
        }
        let kept = trim_line_breaks(&value).len();
        value.truncate(kept);
        if value.is_empty() {
            return Err(Error::Empty);
        }
        Ok(Secret(value))
    }
}

/// The command, given back the core limit this process had before [`protect`], and on
/// Linux ended with this process.
fn command(program: &OsStr, args: &[OsString], core: Option<libc::rlimit>) -> Command {
    use std::os::unix::process::CommandExt;
    let mut command = vendetta_instance::command(program);
    command.args(args);
    #[cfg(target_os = "linux")]
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: setrlimit, prctl, and getppid are async-signal-safe and the errors allocate
    // nothing.
    unsafe {
        command.pre_exec(move || {
            if let Some(core) = core
                && libc::setrlimit(libc::RLIMIT_CORE, &core) != 0
            {
                return Err(io::Error::last_os_error());
            }
            // The command ends with this process even when it is SIGKILLed. Linux sends
            // it when the thread that started the command exits; `run` waits for the
            // command on that thread, so only this process's death comes first.
            #[cfg(target_os = "linux")]
            {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
            }
            Ok(())
        })
    };
    command
}

/// Waits for the command without reaping it, stops forwarding while its pid is still its
/// own, then reaps it.
fn wait(child: &mut Child, forwarding: &mut Forwarding) -> Result<ExitStatus, Error> {
    let exited = loop {
        // SAFETY: siginfo_t is plain data, filled by waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: waits on our own unreaped child.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if result == 0 {
            break Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            break Err(error);
        }
    };
    forwarding.finished();
    if let Err(error) = exited {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Io(error));
    }
    child.wait().map_err(Error::Io)
}

/// Copies one of the command's outputs through a redactor. A write that fails (this
/// process's stdout closed) closes the pipe, so the command gets SIGPIPE as in a pipeline.
fn pump(from: Option<impl Read>, mut to: Sink, patterns: &Patterns) {
    let Some(mut from) = from else {
        return;
    };
    let mut redactor = Redactor::new(patterns);
    let mut chunk = Zeroizing::new(vec![0u8; READ]);
    let mut out = Vec::new();
    loop {
        let read = match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        redactor.feed(&chunk[..read], &mut out);
        if !out.is_empty() {
            if to.write_all(&out).and_then(|()| to.flush()).is_err() {
                return;
            }
            out.clear();
        }
    }
    redactor.finish(&mut out);
    let _ = to.write_all(&out).and_then(|()| to.flush());
}

/// Reads a captured value into one buffer that never grows, so no copy is left behind.
/// Past [`MAX_VALUE`] it stops and closes the pipe.
fn read_value(from: Option<impl Read>) -> (Zeroizing<Vec<u8>>, bool) {
    let mut value = Zeroizing::new(vec![0u8; MAX_VALUE + 1]);
    let mut len = 0;
    if let Some(mut from) = from {
        while len < value.len() {
            match from.read(&mut value[len..]) {
                Ok(0) => break,
                Ok(read) => len += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }
    value.truncate(len);
    let too_large = len > MAX_VALUE;
    (value, too_large)
}

/// A value read from `from` (`save` without `--from`: its stdin) to its end: at most
/// [`MAX_VALUE`] bytes, trailing line breaks dropped, never echoed. [`Error::TooLarge`]
/// past that, [`Error::Empty`] for nothing.
pub fn read_secret(from: impl Read) -> Result<Secret, Error> {
    let (mut value, too_large) = read_value(Some(from));
    if too_large {
        return Err(Error::TooLarge("the value".to_owned()));
    }
    let kept = trim_line_breaks(&value).len();
    value.truncate(kept);
    if value.is_empty() {
        return Err(Error::Empty);
    }
    Ok(Secret(value))
}

/// Reads a captured command's stderr to its end, keeping the first [`MAX_STDERR`] bytes.
fn hold(from: Option<impl Read>) -> (Zeroizing<Vec<u8>>, bool) {
    let mut kept = Zeroizing::new(Vec::with_capacity(MAX_STDERR));
    let mut cut = false;
    let Some(mut from) = from else {
        return (kept, cut);
    };
    let mut chunk = Zeroizing::new(vec![0u8; READ]);
    loop {
        match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let room = MAX_STDERR - kept.len();
                kept.extend_from_slice(&chunk[..read.min(room)]);
                cut |= read > room;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, cut)
}
