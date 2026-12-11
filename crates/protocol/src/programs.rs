//! The programs Vendetta runs on its host (`runs` in `integrations/plugins.txt`): whether
//! each is here as Vendetta needs it, and the command that installs it.

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

/// Why a program Vendetta runs is not usable here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not on PATH.
    Missing,
    /// ffmpeg without its `fd` protocol (before 6.0), which decoding from memory needs.
    NoFdProtocol,
}

/// What is wrong with PROGRAM here, if anything: on PATH, and ffmpeg with its fd protocol.
pub fn problem(program: &str) -> Option<Problem> {
    let found = match on_path(program) {
        Ok(found) => found,
        Err(problem) => return Some(problem),
    };
    if program == "ffmpeg" && !has_fd_protocol(&found) {
        return Some(Problem::NoFdProtocol);
    }
    None
}

/// PROGRAM on PATH; `None` names it missing, as `problem` returns it.
fn on_path(program: &str) -> Result<PathBuf, Problem> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| executable(candidate))
        .ok_or(Problem::Missing)
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Whether FFMPEG lists `fd` among its input protocols, asked within 5 s.
fn has_fd_protocol(ffmpeg: &Path) -> bool {
    let Ok(mut child) = vendetta_instance::command(ffmpeg)
        .args(["-hide_banner", "-protocols"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    // The list is a few hundred bytes, well within a pipe's buffer: it exits unread.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
    let mut listed = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut listed);
    }
    fd_listed(&listed)
}

/// Whether `ffmpeg -protocols` output LISTED has `fd` under `Input:`.
fn fd_listed(listed: &str) -> bool {
    let mut input = false;
    for line in listed.lines() {
        match line.trim() {
            "Input:" => input = true,
            "Output:" => input = false,
            "fd" if input => return true,
            _ => {}
        }
    }
    false
}

/// The package manager here, by the name `runs` lines key packages with:
/// `apt`, `pacman`, `dnf`, or `brew`.
pub fn package_manager() -> Option<&'static str> {
    [
        ("apt-get", "apt"),
        ("pacman", "pacman"),
        ("dnf", "dnf"),
        ("brew", "brew"),
    ]
    .into_iter()
    .find(|(program, _)| on_path(program).is_ok())
    .map(|(_, key)| key)
}

/// The command that installs PACKAGES with MANAGER (`package_manager`'s), as one line.
pub fn install_command(manager: &str, packages: &[&str]) -> String {
    let packages = packages.join(" ");
    match manager {
        "apt" => format!("sudo apt-get install -y {packages}"),
        "pacman" => format!("sudo pacman -S --needed {packages}"),
        "dnf" => format!("sudo dnf install -y {packages}"),
        "brew" => format!("brew install {packages}"),
        _ => format!("install {packages} with your package manager"),
    }
}

const LIST: &str = include_str!("../../../integrations/plugins.txt");

/// PROGRAM's package for MANAGER, as its `runs` line in `integrations/plugins.txt` says
/// (`dnf=ffmpeg-free`); PROGRAM itself when it names none.
pub fn package(program: &str, manager: &str) -> String {
    package_in(LIST, program, manager)
}

fn package_in(list: &str, program: &str, manager: &str) -> String {
    list.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("runs") && words.next() == Some(program)).then_some(words)
        })
        .flatten()
        .find_map(|word| word.strip_prefix(manager)?.strip_prefix('='))
        .unwrap_or(program)
        .to_owned()
}

/// The command that installs PROGRAM here, or what to do without a package manager.
pub fn install_hint(program: &str) -> String {
    match package_manager() {
        Some(manager) => install_command(manager, &[&package(program, manager)]),
        None => format!("install {program} with your package manager"),
    }
}

impl Problem {
    /// What is wrong, after the program's name: "is not installed".
    pub fn says(&self) -> &'static str {
        match self {
            Problem::Missing => "is not installed",
            Problem::NoFdProtocol => "lacks the fd protocol (ffmpeg 6.0 or newer has it)",
        }
    }
}

/// PROGRAM's PROBLEM and how to fix it here, for a person: "ffmpeg is not installed:
/// sudo apt-get install -y ffmpeg".
pub fn advice(program: &str, problem: &Problem) -> String {
    format!("{program} {}: {}", problem.says(), install_hint(program))
}

/// This host's name, for saying which host lacks a program.
pub fn host_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: gethostname writes at most the buffer's length into it.
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return "this host".into();
    }
    let end = buffer
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(buffer.len());
    match String::from_utf8_lossy(&buffer[..end]).trim() {
        "" => "this host".into(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fd_counts_only_as_input() {
        let listed = "Supported file protocols:\nInput:\n  file\n  fd\n  pipe\nOutput:\n  fd\n";
        assert!(fd_listed(listed));
        assert!(!fd_listed(
            "Supported file protocols:\nInput:\n  file\n  pipe\nOutput:\n  fd\n"
        ));
        assert!(!fd_listed(""));
    }

    #[test]
    fn packages_by_manager() {
        let list = "group app on Apps\nbin vendetta-app\nruns ffmpeg dnf=ffmpeg-free\nruns curl\n";
        assert_eq!(package_in(list, "ffmpeg", "dnf"), "ffmpeg-free");
        assert_eq!(package_in(list, "ffmpeg", "apt"), "ffmpeg");
        assert_eq!(package_in(list, "curl", "dnf"), "curl");
        assert_eq!(package("ffmpeg", "dnf"), "ffmpeg-free");
    }

    #[test]
    fn install_commands() {
        assert_eq!(
            install_command("apt", &["ffmpeg"]),
            "sudo apt-get install -y ffmpeg"
        );
        assert_eq!(
            install_command("dnf", &["ffmpeg-free", "git"]),
            "sudo dnf install -y ffmpeg-free git"
        );
        assert_eq!(install_command("brew", &["ffmpeg"]), "brew install ffmpeg");
    }
}
