//! GitHub's API through `gh`, logged in as this user: one `gh api` per
//! request, what is sent on its stdin.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use vendetta_provision::{Ran, bounded_given, find_on_path};

/// How many requests go out side by side.
const AT_ONCE: usize = 8;

#[derive(Default)]
pub struct Gh {
    /// The program; none, the one on `PATH`.
    pub program: Option<PathBuf>,
}

/// What GitHub answered.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

impl Answer {
    /// Its body, or why GitHub refused, for people.
    pub fn ok(self) -> Result<Value> {
        match self.status {
            200..=299 => Ok(self.body),
            401 => bail!("GitHub refused gh's login on this worker: run `gh auth login`"),
            404 => bail!("GitHub has no such thing, or does not show it to gh's login"),
            status => match self.body["message"].as_str() {
                Some(message) => bail!("GitHub: {message}"),
                None => bail!("GitHub answered {status}"),
            },
        }
    }
}

impl Gh {
    pub fn get(&self, path: &str, until: Instant) -> Result<Answer> {
        self.ask(&["--method", "GET", path], Vec::new(), until)
    }

    pub fn post(&self, path: &str, body: &Value, until: Instant) -> Result<Answer> {
        let arguments = ["--method", "POST", path, "--input", "-"];
        self.ask(&arguments, serde_json::to_vec(body)?, until)
    }

    fn ask(&self, arguments: &[&str], input: Vec<u8>, until: Instant) -> Result<Answer> {
        let program = self
            .program
            .clone()
            .or_else(|| find_on_path("gh"))
            .context("GitHub's command line, gh, is not installed on this worker")?;
        let mut command = Command::new(program);
        command
            .args(["api", "--hostname", "github.com", "--include"])
            .args(arguments)
            // These print what is sent, the code in it, or colour the answer.
            .env_remove("GH_DEBUG")
            .env_remove("DEBUG")
            .env_remove("GH_FORCE_TTY")
            .env_remove("CLICOLOR_FORCE");
        let left = until.saturating_duration_since(Instant::now());
        let ran = bounded_given(command, input, left.max(Duration::from_millis(1)))
            .context("GitHub did not answer")?;
        read(&ran)
    }
}

/// `--include`'s output: the status line, the headers, an empty line, the body.
fn read(ran: &Ran) -> Result<Answer> {
    let text = ran.stdout.replace("\r\n", "\n");
    let status = text
        .strip_prefix("HTTP/")
        .and_then(|rest| rest.split_whitespace().nth(1)?.parse().ok());
    let Some(status) = status else {
        // gh's own exit code for having no login.
        if ran.code == 4 {
            bail!("gh is not logged in on this worker: run `gh auth login`");
        }
        let why = ran.stderr.trim().lines().next().unwrap_or("no answer");
        bail!("GitHub did not answer: {why}");
    };
    let body = text.split_once("\n\n").map_or("", |(_, body)| body).trim();
    let body = match body {
        "" => Value::Null,
        body => serde_json::from_str(body).context("GitHub's answer")?,
    };
    Ok(Answer { status, body })
}

/// `work` on each of `items`, a few side by side, in their order.
pub fn at_once<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut done = Vec::with_capacity(items.len());
    for some in items.chunks(AT_ONCE) {
        std::thread::scope(|scope| {
            let work = &work;
            let working: Vec<_> = some
                .iter()
                .map(|item| scope.spawn(move || work(item)))
                .collect();
            done.extend(
                working
                    .into_iter()
                    .map(|one| one.join().expect("a request")),
            );
        });
    }
    done
}
