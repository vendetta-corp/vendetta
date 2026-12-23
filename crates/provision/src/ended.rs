//! Telling a command's own exit code from its runtime's. A runtime, `ssh`, and
//! a VM's agent each exit with codes a command inside may exit with too, so a
//! command runs under a small shell that writes a one-time mark and the code
//! at the end of its stderr. A run whose mark is there ended by itself; one
//! without it, or whose code is not the runtime's, never did: an error.

use crate::Ran;
use anyhow::{Result, bail};
use std::hash::{BuildHasher, Hasher, RandomState};

/// Runs `"$@"` after the mark. No quote or backslash in it: over SSH the
/// host's login shell reads it too.
const SCRIPT: &str = r#"m=$1; shift; "$@"; c=$?; echo >&2; echo "$m $c" >&2; exit $c"#;

/// One run's mark.
pub struct Ended {
    mark: String,
}

impl Default for Ended {
    fn default() -> Self {
        Self::new()
    }
}

impl Ended {
    pub fn new() -> Self {
        // Each state is seeded by the system's randomness.
        let word = || RandomState::new().build_hasher().finish();
        Self {
            mark: format!("vendetta-ended-{:016x}{:016x}", word(), word()),
        }
    }

    /// `command` as the runtime is to run it.
    pub fn wrap(&self, command: &[String]) -> Vec<String> {
        let mut wrapped = crate::strings(&["/bin/sh", "-c", SCRIPT, "sh", &self.mark]);
        wrapped.extend(command.iter().cloned());
        wrapped
    }

    /// What the command itself printed and exited with; the runtime's own
    /// failure is the error, in its last words.
    pub fn read(&self, ran: Ran) -> Result<Ran> {
        let marked = ran.stderr.rfind(&self.mark).and_then(|at| {
            let line = ran.stderr[at + self.mark.len()..].lines().next()?;
            Some((at, line.trim().parse::<i32>().ok()?))
        });
        match marked {
            Some((at, code)) if code == ran.code => {
                let said = &ran.stderr[..at];
                Ok(Ran {
                    code,
                    stderr: said.strip_suffix('\n').unwrap_or(said).to_owned(),
                    stdout: ran.stdout,
                })
            }
            _ => bail!(
                "The command did not run to its end there: {}",
                ran.stderr
                    .lines()
                    .map(str::trim)
                    .rfind(|line| !line.is_empty() && !line.starts_with(&self.mark))
                    .map_or_else(
                        || format!("the runtime exited with code {}", ran.code),
                        str::to_owned
                    )
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bounded, strings};
    use std::{process::Command, time::Duration};

    fn run(ended: &Ended, command: &[&str]) -> Ran {
        let argv = ended.wrap(&strings(command));
        let mut process = Command::new(&argv[0]);
        process.args(&argv[1..]);
        bounded(process, Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn a_commands_own_code_and_output_are_its_own() {
        for (script, code, stdout, stderr) in [
            ("echo out; echo err >&2", 0, "out\n", "err\n"),
            ("printf cut >&2; exit 1", 1, "", "cut"),
            // Codes the runtimes use for their own failures.
            ("exit 125", 125, "", ""),
            ("exit 255", 255, "", ""),
        ] {
            let ended = Ended::new();
            let ran = run(&ended, &["/bin/sh", "-c", script]);
            assert_eq!(
                ended.read(ran).unwrap(),
                Ran {
                    code,
                    stdout: stdout.into(),
                    stderr: stderr.into(),
                },
                "{script}"
            );
        }
        let ended = Ended::new();
        let killed = run(&ended, &["/bin/sh", "-c", "kill -KILL $$"]);
        assert_eq!(ended.read(killed).unwrap().code, 137);
        // Past what is kept of stderr, its end still is.
        let ended = Ended::new();
        let ran = run(
            &ended,
            &["/bin/sh", "-c", "yes x | head -c 3000000 >&2; exit 3"],
        );
        assert_eq!(ended.read(ran).unwrap().code, 3);
    }

    #[test]
    fn a_runtimes_own_failure_is_an_error_not_a_code() {
        let ended = Ended::new();
        let ran = |code, stderr: &str| Ran {
            code,
            stdout: String::new(),
            stderr: stderr.into(),
        };
        for (code, stderr, said) in [
            (
                1,
                "Error: container x is not running\n",
                "container x is not running",
            ),
            (
                255,
                "client_loop: send disconnect: Broken pipe\r\n",
                "Broken pipe",
            ),
            (137, "", "the runtime exited with code 137"),
            (0, "", "the runtime exited with code 0"),
        ] {
            let error = ended.read(ran(code, stderr)).unwrap_err().to_string();
            assert!(error.contains(said), "{error}");
        }
        // Another run's mark, and one whose code the runtime does not repeat,
        // as a connection lost after it: its output may be cut.
        let other = Ended::new();
        assert!(
            ended
                .read(ran(0, &format!("\n{} 0\n", other.mark)))
                .is_err()
        );
        let cut = ended.read(ran(255, &format!("said\n{} 0\n", ended.mark)));
        assert!(cut.unwrap_err().to_string().ends_with("there: said"));
    }

    #[test]
    fn the_wrapped_command_reads_the_same_in_any_login_shell() {
        assert!(!SCRIPT.contains(['\'', '\\', '\n']));
    }
}
