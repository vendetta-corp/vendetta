//! The container runtime's CLI, Docker or Podman, through the subset both
//! share. Every difference between them is in this file.

use super::{ATTACH_ENV, HOME, LABEL_INSTANCE, LABEL_MACHINE, LABEL_PERSON, Machine, TMUX_NAME};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Rootful Docker: the owner's, whose group is root-equivalent.
    #[default]
    Docker,
    /// Rootless Podman, for an instance under another Linux user.
    Podman,
}

impl Kind {
    pub fn program(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

/// The image's user id inside. Docker has no user namespace here, so the
/// image's user is the owner's own uid; Podman maps the owner to 1000.
pub fn image_uid(kind: Kind) -> (u32, u32) {
    match kind {
        // SAFETY: getuid and getgid have no failure mode and read no memory.
        Kind::Docker => unsafe { (libc::getuid(), libc::getgid()) },
        Kind::Podman => (1000, 1000),
    }
}

/// The image's programs, by absolute path: root's, so nothing an agent
/// wrote stands in for them in an exec from the host.
pub const VENDETTA: &str = "/usr/local/bin/vendetta";
pub const CLAUDE: &str = "/usr/local/bin/claude";
pub const TMUX: &str = "/usr/bin/tmux";
pub const GIT: &str = "/usr/bin/git";
pub const BASH: &str = "/bin/bash";

/// What a container is doing, normalized across runtimes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Stopped,
    /// Starting, restarting, paused, or removing: not usable yet.
    Busy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub status: Status,
    pub image: String,
    pub instance: String,
    pub machine: String,
}

fn status(text: &str) -> Status {
    match text {
        "running" => Status::Running,
        "created" | "exited" | "stopped" | "configured" | "dead" => Status::Stopped,
        _ => Status::Busy,
    }
}

const INSPECT_FORMAT: &str = concat!(
    "{{.Name}}\t{{.State.Status}}\t{{.Image}}\t",
    "{{index .Config.Labels \"dev.vendetta.instance\"}}\t",
    "{{index .Config.Labels \"dev.vendetta.machine\"}}"
);

/// One inspect line: the container's name (Docker writes it with a leading
/// slash) and what it is doing.
fn parse_inspect(text: &str) -> Option<(String, Container)> {
    let mut fields = text.trim_end_matches('\n').split('\t');
    let name = fields.next()?.trim_start_matches('/').to_owned();
    let container = Container {
        status: status(fields.next()?),
        image: fields.next()?.to_owned(),
        instance: fields.next()?.replace("<no value>", ""),
        machine: fields.next()?.replace("<no value>", ""),
    };
    fields.next().is_none().then_some((name, container))
}

#[derive(Clone, Debug)]
pub struct Runtime {
    pub kind: Kind,
    pub program: PathBuf,
}

pub struct Output {
    pub status: std::process::ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    fn checked(self, what: &str) -> Result<String> {
        ensure!(
            self.status.success(),
            "{what} failed: {}",
            self.stderr
                .trim()
                .lines()
                .last()
                .unwrap_or("no error output")
        );
        Ok(self.stdout)
    }
}

/// How long a runtime call may take before it is killed: below the worker's
/// heartbeat limit, except image builds, which the CLI runs.
pub const DEADLINE: Duration = Duration::from_secs(30);

impl Runtime {
    pub fn new(settings: &super::Settings) -> Result<Self> {
        let program = match &settings.runtime_path {
            Some(path) => path.clone(),
            None => find(settings.runtime.program())
                .with_context(|| format!("{} is not on PATH", settings.runtime.program()))?,
        };
        Ok(Self {
            kind: settings.runtime,
            program,
        })
    }

    pub fn command(&self, arguments: &[String]) -> Command {
        let mut command = Command::new(&self.program);
        command.args(arguments);
        if let Some(directory) = self.session_runtime() {
            command.env("XDG_RUNTIME_DIR", directory);
        }
        // A person's worker runs with their own XDG_CONFIG_HOME; Podman is the
        // admin's, with the admin's configuration and storage.
        if crate::people::person::is_person()
            && let Some(admin) = std::env::var_os(crate::people::person::ADMIN_CONFIG_HOME)
        {
            if admin.is_empty() {
                command.env_remove("XDG_CONFIG_HOME");
            } else {
                command.env("XDG_CONFIG_HOME", admin);
            }
        }
        command
    }

    /// Rootless Podman keeps its containers' state (runc's included) under
    /// `XDG_RUNTIME_DIR`: always the login session's, whatever the caller's
    /// says, or a container started from one environment is lost to another.
    fn session_runtime(&self) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        if self.kind != Kind::Podman {
            return None;
        }
        // SAFETY: getuid has no failure mode and reads no memory.
        let uid = unsafe { libc::getuid() };
        let directory = PathBuf::from(format!("/run/user/{uid}"));
        std::fs::metadata(&directory)
            .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid)
            .then_some(directory)
    }

    /// The whole argv of an attach pane, which runs in a host terminal.
    pub fn attach_command(&self, container: &str, tag: &str, session: &str) -> Vec<String> {
        let mut command = Vec::new();
        if let Some(directory) = self.session_runtime() {
            command.extend([
                "/usr/bin/env".to_owned(),
                format!("XDG_RUNTIME_DIR={}", directory.display()),
            ]);
        }
        command.push(self.program.display().to_string());
        command.extend(self.attach_arguments(container, tag, session));
        command
    }

    /// Runs one runtime call, killing it past `deadline`.
    pub fn output(&self, arguments: &[String], deadline: Duration) -> Result<Output> {
        bounded(self.command(arguments), deadline).with_context(|| {
            format!(
                "{} {}",
                self.kind.program(),
                arguments.first().map(String::as_str).unwrap_or("")
            )
        })
    }

    pub fn checked(&self, arguments: &[String], what: &str) -> Result<String> {
        self.output(arguments, DEADLINE)?.checked(what)
    }

    /// The container, or `None` when there is none by that name.
    pub fn inspect(&self, container: &str) -> Result<Option<Container>> {
        let output = self.output(
            &strings(&[
                "container",
                "inspect",
                "--format",
                INSPECT_FORMAT,
                container,
            ]),
            DEADLINE,
        )?;
        if !output.status.success() {
            let error = output.stderr.to_ascii_lowercase();
            if error.contains("no such") || error.contains("not found") {
                return Ok(None);
            }
            bail!(
                "{} inspect failed: {}",
                self.kind.program(),
                output.stderr.trim()
            );
        }
        parse_inspect(&output.stdout)
            .map(|(_, container)| Some(container))
            .context("Unexpected inspect output")
    }

    /// Every named container that exists, in one call.
    pub fn inspect_all(&self, names: &[String]) -> Result<HashMap<String, Container>> {
        if names.is_empty() {
            return Ok(HashMap::new());
        }
        let mut arguments = strings(&["container", "inspect", "--format", INSPECT_FORMAT]);
        arguments.extend(names.iter().cloned());
        let output = self.output(&arguments, DEADLINE)?;
        let found: HashMap<String, Container> = output
            .stdout
            .lines()
            .filter_map(parse_inspect)
            .filter(|(name, _)| names.contains(name))
            .collect();
        if !output.status.success() {
            let error = output.stderr.to_ascii_lowercase();
            // Missing containers are not a failure; anything else is.
            let missing = error
                .lines()
                .filter(|line| !line.trim().is_empty())
                .all(|line| line.contains("no such") || line.contains("not found"));
            ensure!(
                missing,
                "{} inspect failed: {}",
                self.kind.program(),
                output.stderr.trim()
            );
        }
        Ok(found)
    }

    /// A volume's instance and machine labels, or `None` when there is none.
    pub fn volume_owner(&self, volume: &str) -> Result<Option<(String, String)>> {
        let output = self.output(
            &strings(&[
                "volume",
                "inspect",
                "--format",
                "{{index .Labels \"dev.vendetta.instance\"}}\t{{index .Labels \"dev.vendetta.machine\"}}",
                volume,
            ]),
            DEADLINE,
        )?;
        if !output.status.success() {
            return Ok(None);
        }
        let line = output.stdout.trim_end().replace("<no value>", "");
        let (instance, machine) = line.split_once('\t').unwrap_or((&line, ""));
        Ok(Some((instance.to_owned(), machine.to_owned())))
    }

    pub fn volume_exists(&self, volume: &str) -> Result<bool> {
        let output = self.output(&strings(&["volume", "inspect", volume]), DEADLINE)?;
        Ok(output.status.success())
    }

    /// The image's id, or `None` when no image has that reference.
    pub fn image_id(&self, reference: &str) -> Result<Option<String>> {
        let output = self.output(
            &strings(&["image", "inspect", "--format", "{{.Id}}", reference]),
            DEADLINE,
        )?;
        Ok(output
            .status
            .success()
            .then(|| output.stdout.trim().to_owned()))
    }

    /// An image's label, empty when it has none.
    pub fn image_label(&self, reference: &str, label: &str) -> Result<String> {
        Ok(self
            .checked(
                &strings(&[
                    "image",
                    "inspect",
                    "--format",
                    &format!("{{{{index .Config.Labels \"{label}\"}}}}"),
                    reference,
                ]),
                "Reading the image's labels",
            )?
            .trim()
            .trim_start_matches("<no value>")
            .to_owned())
    }

    pub fn build_arguments(
        &self,
        tag: &str,
        context: &Path,
        claude: Option<&str>,
        proxy: super::ProxyMode,
    ) -> Vec<String> {
        let (uid, gid) = image_uid(self.kind);
        let mut arguments = strings(&["build", "--tag", tag]);
        for (name, value) in [("UID", uid.to_string()), ("GID", gid.to_string())] {
            arguments.extend(["--build-arg".into(), format!("{name}={value}")]);
        }
        if let Some(version) = claude {
            arguments.extend(["--build-arg".into(), format!("CLAUDE_VERSION={version}")]);
        }
        if proxy == super::ProxyMode::Token {
            for argument in [
                "CLAUDE_PROXY=token".to_owned(),
                "CLAUDE_PROXY_SOCKET=".into(),
                format!("CLAUDE_PROXY_BASE=http://{}", crate::claude_proxy::FORWARD),
                format!(
                    "CLAUDE_PROXY_TOKEN={}",
                    crate::claude_proxy::TOKEN_MODE_TOKEN
                ),
            ] {
                arguments.extend(["--build-arg".into(), argument]);
            }
        }
        arguments.push(context.display().to_string());
        arguments
    }

    /// `run -d` for a machine's container: no ports, no extra networks, no
    /// secrets in its environment.
    pub fn run_arguments(&self, machine: &Machine, image: &str, instance: &str) -> Vec<String> {
        let clone = machine.clone.display().to_string();
        let inbox = machine.inbox.display().to_string();
        let mut arguments = strings(&["run", "--detach", "--init"]);
        arguments.extend([
            format!("--name={}", machine.container),
            format!("--hostname={}", machine.container),
            "--restart=unless-stopped".into(),
            format!("--memory={}", machine.memory),
            "--security-opt=no-new-privileges".into(),
            format!("--label={LABEL_MACHINE}={}", machine.name),
            format!("--label={LABEL_INSTANCE}={instance}"),
            format!("--volume={}:{HOME}/.claude", machine.claude_volume),
            format!("--volume={}:{HOME}/.local/state", machine.state_volume),
            format!("--volume={}:{HOME}/.local/share", machine.tools_volume),
            format!("--volume={clone}:{clone}"),
            format!("--volume={inbox}:{inbox}:ro"),
            format!(
                "--volume={}:{}:ro",
                machine.instructions_dir().display(),
                super::INSTRUCTIONS_MOUNT
            ),
            format!("--workdir={clone}"),
            format!("--env=VENDETTA_PROJECT_DIR={clone}"),
            format!("--env={}={}", super::INSIDE_ENV, machine.name),
            // Git through the person's own providers (GitHub and the like).
            format!(
                "--volume={}:{}:ro",
                machine.directory.join("providers").display(),
                crate::people::connections::MOUNT
            ),
        ]);
        // Git to the admin's git hosts goes through the admin's git proxy.
        if let Some(dir) = &machine.git_dir {
            arguments.push(format!(
                "--volume={}:{}:ro",
                dir.display(),
                crate::git_proxy::MOUNT
            ));
        }
        // Claude's own traffic goes through the admin's proxy on this socket;
        // without one, or for a person with their own login (the folder then
        // carries only what the admin shares), Claude runs as the image would
        // without the proxy.
        if let Some(dir) = &machine.claude_dir {
            arguments.push(format!(
                "--volume={}:{}:ro",
                dir.display(),
                crate::claude_proxy::MOUNT
            ));
        }
        match &machine.claude_dir {
            Some(_) if !machine.own_claude => {}
            _ => {
                arguments.extend(
                    [
                        "ANTHROPIC_UNIX_SOCKET",
                        "ANTHROPIC_BASE_URL",
                        "CLAUDE_CODE_OAUTH_TOKEN",
                    ]
                    .map(|name| format!("--env={name}=")),
                );
                arguments.push("--env=VENDETTA_CLAUDE_PROXY=own".into());
            }
        }
        if let Some(cpus) = machine.cpus {
            arguments.push(format!("--cpus={cpus}"));
        }
        if let Some(pids) = machine.pids {
            arguments.push(format!("--pids-limit={pids}"));
        }
        if let Some(person) = crate::people::person::current() {
            arguments.push(format!("--label={LABEL_PERSON}={}", person.name));
        }
        if self.kind == Kind::Podman {
            // The owner is uid 1000 inside, so the clone's files stay theirs.
            arguments.push("--userns=keep-id:uid=1000,gid=1000".into());
        }
        arguments.push(image.into());
        arguments
    }

    /// The Claude proxy check: the image's Claude with no network, its
    /// socket folder `scratch` mounted where a machine's is, asked once.
    pub fn check_arguments(
        &self,
        tag: &str,
        scratch: &Path,
        mode: super::ProxyMode,
    ) -> Vec<String> {
        let mut arguments = strings(&["run", "--rm", "--network=none"]);
        arguments.push(format!(
            "--volume={}:{}:ro",
            scratch.display(),
            crate::claude_proxy::MOUNT
        ));
        if self.kind == Kind::Podman {
            arguments.push("--userns=keep-id:uid=1000,gid=1000".into());
        }
        match mode {
            super::ProxyMode::Socket => {
                arguments.extend([
                    "--entrypoint".into(),
                    CLAUDE.into(),
                    tag.into(),
                    "-p".into(),
                    "ok".into(),
                ]);
            }
            super::ProxyMode::Token => {
                arguments.extend([
                    "--entrypoint".into(),
                    "/bin/sh".into(),
                    tag.into(),
                    "-c".into(),
                    format!("{VENDETTA} claude-forward & sleep 1; exec {CLAUDE} -p ok"),
                ]);
            }
        }
        arguments
    }

    /// The reporter: a long-lived, binary-safe stdio pipe, no terminal.
    pub fn reporter_arguments(&self, container: &str) -> Vec<String> {
        strings(&[
            "exec",
            "--interactive",
            container,
            VENDETTA,
            "machine-report",
        ])
    }

    /// What Ctrl+P must reach: both runtimes take Ctrl+P Ctrl+Q to detach by default.
    fn detach_keys(&self) -> &'static str {
        match self.kind {
            Kind::Podman => "--detach-keys=",
            // Docker reads an empty value as its default; this one nobody types.
            Kind::Docker => "--detach-keys=ctrl-@,ctrl-@,ctrl-@,ctrl-@",
        }
    }

    /// An attach pane's command: the machine's tmux in a terminal, tagged so
    /// the reporter can tell which in-machine clients still have a pane.
    pub fn attach_arguments(&self, container: &str, tag: &str, session: &str) -> Vec<String> {
        let mut arguments = strings(&["exec", "--interactive", "--tty"]);
        arguments.extend([
            self.detach_keys().into(),
            "--env=LANG=C.UTF-8".into(),
            "--env=TERM=tmux-256color".into(),
            "--env=COLORTERM=truecolor".into(),
            format!("--env={ATTACH_ENV}={tag}"),
            container.into(),
            TMUX.into(),
            "-L".into(),
            TMUX_NAME.into(),
            "attach-session".into(),
            "-t".into(),
            session.into(),
        ]);
        arguments
    }

    /// A command in the clone, with a terminal for a person.
    pub fn exec_arguments(
        &self,
        container: &str,
        workdir: &Path,
        tty: bool,
        command: &[&str],
    ) -> Vec<String> {
        let mut arguments = strings(&["exec", "--interactive"]);
        if tty {
            arguments.extend([
                "--tty".into(),
                self.detach_keys().into(),
                "--env=LANG=C.UTF-8".into(),
            ]);
        }
        arguments.push(format!("--workdir={}", workdir.display()));
        arguments.push(container.into());
        arguments.extend(command.iter().map(|part| part.to_string()));
        arguments
    }
}

/// Runs `command` with no input, killing it past `deadline`; its output is
/// bounded too.
pub fn bounded(mut command: Command, deadline: Duration) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Run {}", command.get_program().to_string_lossy()))?;
    let mut stdout = child.stdout.take().context("No stdout")?;
    let mut stderr = child.stderr.take().context("No stderr")?;
    let out = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = (&mut stdout).take(16 << 20).read_to_end(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = (&mut stderr).take(1 << 20).read_to_end(&mut text);
        text
    });
    let end = Instant::now() + deadline;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        status,
        stdout: String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned(),
    })
}

pub fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

fn find(program: &str) -> Option<PathBuf> {
    let path: OsString = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|candidate| {
            use std::os::unix::fs::PermissionsExt;
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        let mut settings = super::super::Settings::default();
        settings.projects.insert(
            "groceries".into(),
            super::super::Project {
                repo: "/r/groceries".into(),
                memory: Some("1g".into()),
            },
        );
        Machine::new(&settings, "groceries", Path::new("/state")).unwrap()
    }

    fn runtime(kind: Kind) -> Runtime {
        Runtime {
            kind,
            program: kind.program().into(),
        }
    }

    #[test]
    fn run_arguments_differ_only_in_the_user_namespace() {
        let mut machine = machine();
        machine.claude_dir = Some(PathBuf::from("/state/machines/groceries/claude"));
        machine.git_dir = Some(PathBuf::from("/state/machines/groceries/git"));
        let docker = runtime(Kind::Docker).run_arguments(&machine, "img:1", "abc");
        assert_eq!(
            docker,
            [
                "run",
                "--detach",
                "--init",
                "--name=vendetta-groceries",
                "--hostname=vendetta-groceries",
                "--restart=unless-stopped",
                "--memory=1g",
                "--security-opt=no-new-privileges",
                "--label=dev.vendetta.machine=groceries",
                "--label=dev.vendetta.instance=abc",
                "--volume=vendetta-groceries-claude:/home/agent/.claude",
                "--volume=vendetta-groceries-state:/home/agent/.local/state",
                "--volume=vendetta-groceries-tools:/home/agent/.local/share",
                "--volume=/state/machines/groceries/groceries:/state/machines/groceries/groceries",
                "--volume=/state/machines/groceries/inbox:/state/machines/groceries/inbox:ro",
                "--volume=/state/machines/groceries/instructions:/etc/claude-code:ro",
                "--workdir=/state/machines/groceries/groceries",
                "--env=VENDETTA_PROJECT_DIR=/state/machines/groceries/groceries",
                "--env=VENDETTA_MACHINE=groceries",
                "--volume=/state/machines/groceries/providers:/run/vendetta-providers:ro",
                "--volume=/state/machines/groceries/git:/run/vendetta-git:ro",
                "--volume=/state/machines/groceries/claude:/run/vendetta-claude:ro",
                "img:1",
            ]
        );
        let podman = runtime(Kind::Podman).run_arguments(&machine, "img:1", "abc");
        let mut expected = docker.clone();
        expected.insert(
            expected.len() - 1,
            "--userns=keep-id:uid=1000,gid=1000".into(),
        );
        assert_eq!(podman, expected);
        assert!(
            !docker
                .iter()
                .any(|argument| argument.starts_with("--publish")
                    || argument.starts_with("-p")
                    || argument.contains("docker.sock")
                    || argument.starts_with("--network")
                    || argument.starts_with("--net="))
        );
        // An instance with its own Claude account: no proxy, its own /login.
        machine.claude_dir = None;
        let own = runtime(Kind::Docker).run_arguments(&machine, "img:1", "abc");
        assert!(
            !own.iter()
                .any(|argument| argument.contains("vendetta-claude"))
        );
        for blank in [
            "--env=ANTHROPIC_UNIX_SOCKET=",
            "--env=ANTHROPIC_BASE_URL=",
            "--env=CLAUDE_CODE_OAUTH_TOKEN=",
            "--env=VENDETTA_CLAUDE_PROXY=own",
        ] {
            assert!(own.contains(&blank.to_owned()), "{blank}");
        }
        // Git through the admin's git proxy needs no Claude proxy, nor Claude git.
        assert!(
            own.contains(&"--volume=/state/machines/groceries/git:/run/vendetta-git:ro".into())
        );
        machine.git_dir = None;
        machine.claude_dir = Some(PathBuf::from("/state/machines/groceries/claude"));
        let claude_only = runtime(Kind::Docker).run_arguments(&machine, "img:1", "abc");
        assert!(
            !claude_only
                .iter()
                .any(|argument| argument.contains("vendetta-git"))
        );
    }

    #[test]
    fn the_proxy_check_runs_claude_with_no_network_on_the_mounted_socket() {
        let socket = runtime(Kind::Docker).check_arguments(
            "t:1",
            Path::new("/s/.check"),
            super::super::ProxyMode::Socket,
        );
        assert_eq!(
            socket,
            [
                "run",
                "--rm",
                "--network=none",
                "--volume=/s/.check:/run/vendetta-claude:ro",
                "--entrypoint",
                "/usr/local/bin/claude",
                "t:1",
                "-p",
                "ok"
            ]
        );
        let token = runtime(Kind::Podman).check_arguments(
            "t:1",
            Path::new("/s/.check"),
            super::super::ProxyMode::Token,
        );
        assert!(token.contains(&"--userns=keep-id:uid=1000,gid=1000".to_owned()));
        assert!(token.last().unwrap().contains("claude-forward"));
        let build = runtime(Kind::Docker).build_arguments(
            "t:1",
            Path::new("/ctx"),
            None,
            super::super::ProxyMode::Token,
        );
        assert!(build.contains(&"CLAUDE_PROXY=token".to_owned()));
        assert!(build.contains(&"CLAUDE_PROXY_BASE=http://127.0.0.1:47111".to_owned()));
    }

    #[test]
    fn attach_and_reporter_commands() {
        let attach = runtime(Kind::Docker).attach_arguments("c", "%4:99", "groceries");
        assert_eq!(attach[..3], ["exec", "--interactive", "--tty"]);
        assert!(attach.contains(&"--env=VENDETTA_ATTACH=%4:99".to_owned()));
        assert_eq!(
            attach[attach.len() - 6..],
            [
                "/usr/bin/tmux",
                "-L",
                "vendetta",
                "attach-session",
                "-t",
                "groceries"
            ]
        );
        let podman = runtime(Kind::Podman).attach_arguments("c", "t", "s");
        assert!(podman.contains(&"--detach-keys=".to_owned()));
        assert_eq!(
            runtime(Kind::Podman).reporter_arguments("c"),
            [
                "exec",
                "--interactive",
                "c",
                "/usr/local/bin/vendetta",
                "machine-report"
            ]
        );
        let build = runtime(Kind::Podman).build_arguments(
            "t:1",
            Path::new("/ctx"),
            Some("2.1.318"),
            super::super::ProxyMode::Socket,
        );
        assert_eq!(
            build,
            [
                "build",
                "--tag",
                "t:1",
                "--build-arg",
                "UID=1000",
                "--build-arg",
                "GID=1000",
                "--build-arg",
                "CLAUDE_VERSION=2.1.318",
                "/ctx"
            ]
        );
    }

    #[test]
    fn inspect_output_is_normalized() {
        let (name, parsed) = parse_inspect("/m\trunning\tsha256:1\tabc\tgroceries\n").unwrap();
        assert_eq!(name, "m");
        assert_eq!(parsed.status, Status::Running);
        assert_eq!(parsed.machine, "groceries");
        for (text, expected) in [
            ("exited", Status::Stopped),
            ("stopped", Status::Stopped),
            ("created", Status::Stopped),
            ("restarting", Status::Busy),
            ("paused", Status::Busy),
        ] {
            assert_eq!(status(text), expected);
        }
        let (_, unlabeled) = parse_inspect("m\texited\tsha256:1\t<no value>\t<no value>").unwrap();
        assert_eq!(unlabeled.instance, "");
        assert_eq!(parse_inspect("m\trunning\tx"), None);
    }

    #[test]
    fn calls_past_their_deadline_are_killed() {
        let sleeper = Runtime {
            kind: Kind::Docker,
            program: "/bin/sleep".into(),
        };
        let started = Instant::now();
        assert!(
            sleeper
                .output(&strings(&["30"]), Duration::from_millis(100))
                .is_err()
        );
        // Unkilled, the call would last the sleeper's 30 s.
        assert!(started.elapsed() < Duration::from_secs(10));
        let quick = sleeper.output(&strings(&["0"]), DEADLINE).unwrap();
        assert!(quick.status.success());
    }
}
