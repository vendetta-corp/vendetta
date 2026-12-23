//! The sandbox's provisioner, `vendetta-provision-NAME` for `[sandboxes]
//! runtime = "NAME"` (docs/plugins.md, "Writing a provisioner"): the core
//! decides what a sandbox is (its spec, labels, and ownership checks) and the
//! provisioner how it is made. Each call runs the provisioner once.

use super::{ATTACH_ENV, HOME, LABEL_INSTANCE, LABEL_PERSON, LABEL_SANDBOX, Sandbox, TMUX_NAME};
use anyhow::Result;
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_provision::{
    Bind, Driver, ImageInfo, ImageUser, Request, Spec, Terminal, Volume, VolumeInfo,
};
pub use vendetta_provision::{Ran as Output, Status, bounded, strings};

/// Arguments for a throwaway container run via [`Runtime::run_once`].
pub struct RunOnce<'a> {
    /// The image's.
    pub user: ImageUser,
    pub image: &'a str,
    pub entrypoint: &'a str,
    pub args: &'a [&'a str],
    pub binds: Vec<Bind>,
    pub volumes: Vec<Volume>,
    pub network: bool,
    pub deadline: Duration,
}

/// An image as a container is made of it: its name where it runs, and its user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Image {
    pub reference: String,
    pub user: ImageUser,
}

/// The architecture of every image here, in Go's names: each is built or
/// pulled for this host.
fn image_arch() -> String {
    vendetta_provision::arch_name(std::env::consts::ARCH)
}

/// The image's programs, by absolute path: root's, so nothing an agent
/// wrote stands in for them in an exec from the host.
pub const VENDETTA: &str = "/usr/local/bin/vendetta";
pub const CLAUDE: &str = "/usr/local/bin/claude";
pub const TMUX: &str = "/usr/bin/tmux";
pub const GIT: &str = "/usr/bin/git";
pub(crate) const BASH: &str = "/bin/bash";

/// The provisioner people's sandboxes always use: the admin's rootless Podman.
#[cfg(not(feature = "test-hooks"))]
pub(crate) fn people() -> String {
    "podman".to_owned()
}

/// The provisioner people's sandboxes use: Podman, or in the tests' build
/// another, the fake, named in `VENDETTA_TEST_PEOPLE_RUNTIME`.
#[cfg(feature = "test-hooks")]
pub(crate) fn people() -> String {
    vendetta_instance::var("VENDETTA_TEST_PEOPLE_RUNTIME")
        .ok()
        .filter(|runtime| !runtime.is_empty())
        .unwrap_or_else(|| "podman".to_owned())
}

/// The provisioner of sandboxes on hosts.
pub(crate) const SSH_HOSTS: &str = "ssh";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub status: Status,
    pub image: String,
    pub instance: String,
    pub sandbox: String,
    /// Read stopped, though its runtime calls it running: its process is
    /// proven gone (`vendetta_provision::Container::lost`).
    pub lost: bool,
}

impl From<vendetta_provision::Container> for Container {
    fn from(container: vendetta_provision::Container) -> Self {
        let label = |name: &str| container.labels.get(name).cloned().unwrap_or_default();
        Self {
            status: container.status,
            instance: label(LABEL_INSTANCE),
            sandbox: label(LABEL_SANDBOX),
            image: container.image,
            lost: container.lost,
        }
    }
}

/// How long a provisioner call may take before it is killed: below the
/// worker's heartbeat limit, except image builds, which the CLI runs.
pub const DEADLINE: Duration = Duration::from_secs(30);

/// How long stopping a container may take: the runtime's own grace of
/// 10 s before it kills, and on a loaded host a runtime whose lock other
/// calls hold. Only the CLI and its jobs stop one.
const STOP_DEADLINE: Duration = Duration::from_secs(90);

/// How long reading or removing a volume may take: a runtime whose lock
/// another call holds (an image build committing gigabytes) answers nothing
/// until it is free. Only the CLI reads and removes volumes.
const VOLUME_DEADLINE: Duration = STOP_DEADLINE;

/// How long a first container of an image may take: a rootless runtime maps
/// all its files first (about 35 s for the sandbox image on a small host).
pub(crate) const CREATE_DEADLINE: Duration = Duration::from_secs(300);

/// How long making a sandbox's container may take, its volumes given to the
/// image's user first, file by file: only the CLI makes one.
const MAKE_DEADLINE: Duration = Duration::from_secs(900);

#[derive(Clone, Debug)]
pub struct Runtime {
    pub driver: Driver,
    /// Builds the image a host boots (the host contract's `build_command`),
    /// not a sandbox's; its other image calls are the sandbox ones.
    pub host_image: bool,
}

type Users = HashMap<(String, Option<PathBuf>), ImageUser>;

vendetta_instance::instance_local! {
    /// Each provisioner's image user, asked once per process.
    static USERS: Mutex<Option<Users>> = Mutex::new(None);
}

/// Each provisioner's Engine API socket and when it was asked: a socket
/// that fails is let go for [`ENGINE_SOCKET_FOR`], the CLI serving meanwhile.
type EngineSockets = HashMap<String, (Option<PathBuf>, Instant)>;
vendetta_instance::instance_local! {
    static ENGINE_SOCKETS: Mutex<Option<EngineSockets>> = Mutex::new(None);
}
const ENGINE_SOCKET_FOR: Duration = Duration::from_secs(60);

/// What a provisioner here said of itself (`describe`), as far as the core
/// goes by it.
#[derive(Clone, Debug, Default)]
struct Said {
    no_binds: bool,
    pulls: Option<String>,
}

vendetta_instance::instance_local! {
    /// What each provisioner here said, asked once per process ([`no_binds`]).
    static SAID: Mutex<Option<HashMap<String, Said>>> = Mutex::new(None);
}

/// The runtimes whose images are always this host's own or copied from it:
/// not asked, as their `describe` (`podman info`) can take minutes.
const NEVER_PULL: [&str; 2] = ["docker", "podman"];

vendetta_instance::instance_local! {
    /// What each host's runtime pulls its images from ([`Runtime::pulls`]).
    static PULLS: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
}

/// Whether provisioner `runtime`'s sandboxes mount nothing of this host's
/// (`describe`'s `no_binds`); false for one that cannot say, whose sandboxes
/// then fail to be made rather than mount what they must not.
pub fn no_binds(settings: &super::Settings, runtime: &str) -> bool {
    if let Some(known) = said(runtime) {
        return known.no_binds;
    }
    let described = Runtime::named(settings, runtime).and_then(|runtime| runtime.describe());
    // One that cannot say is asked again next time: it may be installed by then.
    let Ok(described) = described else {
        return false;
    };
    let no_binds = described.no_binds;
    say(
        runtime,
        Said {
            no_binds,
            pulls: described.pulls,
        },
    );
    no_binds
}

/// What provisioner `runtime` here said, if [`no_binds`] got an answer.
fn said(runtime: &str) -> Option<Said> {
    let said = SAID.lock().unwrap();
    said.as_ref()?.get(runtime).cloned()
}

fn say(runtime: &str, said: Said) {
    SAID.lock()
        .unwrap()
        .get_or_insert_default()
        .insert(runtime.to_owned(), said);
}

/// What a test says `runtime`'s `describe` answers about binds.
#[cfg(test)]
pub(crate) fn set_no_binds(runtime: &str, no_binds: bool) {
    let pulls = None;
    say(runtime, Said { no_binds, pulls });
}

/// What a test says `runtime`'s `describe` answers about pulls.
#[cfg(test)]
pub(crate) fn set_pulls(runtime: &str, repository: &str) {
    let pulls = Some(repository.to_owned());
    say(
        runtime,
        Said {
            no_binds: false,
            pulls,
        },
    );
}

impl Runtime {
    pub fn new(settings: &super::Settings) -> Result<Self> {
        Self::named(settings, &settings.runtime)
    }

    /// Provisioner `name` on this host: `[sandboxes] runtime_path` for the
    /// configured one, and `[vms]` as a VM runtime's settings.
    pub fn named(settings: &super::Settings, name: &str) -> Result<Self> {
        anyhow::ensure!(
            name != super::NO_RUNTIME,
            "sandbox_unsupported: this worker runs no sandboxes ([sandboxes] runtime = \"none\")"
        );
        let beside = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let program = (name == settings.runtime)
            .then(|| settings.runtime_path.clone())
            .flatten();
        let mut driver = Driver::find(name, beside.as_deref(), program)?;
        driver.env = environment();
        if super::is_vm(name) {
            driver.settings = Some(serde_json::to_value(&settings.vms)?);
        }
        Ok(Self {
            driver,
            host_image: false,
        })
    }

    /// This runtime with `[vms] disk` as `disk`: what one VM sandbox's
    /// `create` is given, its OS disk being its project's.
    pub fn with_disk(&self, disk: Option<&str>) -> Self {
        let mut runtime = self.clone();
        if let (Some(disk), Some(serde_json::Value::Object(settings))) =
            (disk, runtime.driver.settings.as_mut())
        {
            settings.insert("disk".into(), disk.into());
        }
        runtime
    }

    /// A runtime whose provisioner is not installed: every call fails.
    pub fn absent(settings: &super::Settings) -> Self {
        Self {
            driver: Driver {
                name: settings.runtime.clone(),
                path: PathBuf::from("/nonexistent")
                    .join(vendetta_provision::program_name(&settings.runtime)),
                program: settings.runtime_path.clone(),
                env: Vec::new(),
                settings: None,
            },
            host_image: false,
        }
    }

    /// A runtime named `name` whose provisioner is not installed.
    pub(crate) fn absent_named(name: &str) -> Self {
        Self {
            driver: Driver {
                name: name.to_owned(),
                path: PathBuf::from("/nonexistent").join(vendetta_provision::program_name(name)),
                program: None,
                env: Vec::new(),
                settings: None,
            },
            host_image: false,
        }
    }

    /// The runtime `sandbox` runs on: a host's `ssh` provisioner, or its
    /// project's on this host.
    pub(crate) fn for_sandbox(settings: &super::Settings, sandbox: &Sandbox) -> Result<Self> {
        let Some((_, on_host)) = &sandbox.on_host else {
            return Self::named(settings, &sandbox.runtime);
        };
        let beside = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let mut driver = Driver::find(SSH_HOSTS, beside.as_deref(), None)?;
        driver.env = environment();
        driver.settings = Some(serde_json::to_value(on_host)?);
        Ok(Self {
            driver,
            host_image: false,
        })
    }

    /// Whether two runtimes are one: the same provisioner, program, and host.
    pub fn same(&self, other: &Self) -> bool {
        self.driver.name == other.driver.name
            && self.driver.program == other.driver.program
            && self.driver.settings == other.driver.settings
    }

    /// A runtime whose provisioner is never run: its image user known.
    #[cfg(test)]
    pub fn stand_in(name: &str, (uid, gid): (u32, u32)) -> Self {
        let program = Some(PathBuf::from(format!("/nonexistent/stand-in-{name}")));
        USERS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .insert((name.to_owned(), program.clone()), ImageUser { uid, gid });
        Self {
            driver: Driver {
                name: name.into(),
                path: "/nonexistent".into(),
                program,
                env: Vec::new(),
                settings: None,
            },
            host_image: false,
        }
    }

    fn call<T: serde::de::DeserializeOwned>(&self, request: Request) -> Result<T> {
        self.driver.call(request, DEADLINE)
    }

    fn unit(&self, request: Request) -> Result<()> {
        self.call::<serde_json::Value>(request).map(|_| ())
    }

    /// What the runtime needs once per project.
    pub fn setup(&self) -> Result<()> {
        self.unit(Request::Setup {
            person: vendetta_base::settings::person::is_person(),
        })
    }

    /// The user of the images made here.
    pub fn image_user(&self) -> Result<ImageUser> {
        let key = (self.driver.name.clone(), self.driver.program.clone());
        if let Some(user) = USERS
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|users| users.get(&key))
        {
            return Ok(*user);
        }
        let user: ImageUser = self.call(Request::ImageUser)?;
        USERS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .insert(key, user);
        Ok(user)
    }

    /// What its sandboxes run: their OS and architecture, the image's where
    /// the runtime cannot say.
    pub fn describe(&self) -> Result<vendetta_provision::Description> {
        let mut described: vendetta_provision::Description = self.call(Request::Describe)?;
        if described.arch.is_empty() {
            described.arch = image_arch();
        }
        Ok(described)
    }

    /// The registry repository its images are pulled from (`describe`'s
    /// `pulls`), for one that has them no other way. Docker and Podman are
    /// never asked; another of this host's says what it said when its sandbox
    /// was looked up, and one that did not answer then pulls nothing; a host's
    /// is asked once per process, and no answer is an error.
    pub(crate) fn pulls(&self) -> Result<Option<String>> {
        let host = self.driver.settings.as_ref();
        let host = host.filter(|_| self.driver.name == SSH_HOSTS);
        let runtime = match host {
            Some(host) => host["runtime"].as_str().unwrap_or_default(),
            None => &self.driver.name,
        };
        if NEVER_PULL.contains(&runtime) {
            return Ok(None);
        }
        if host.is_none() {
            return Ok(said(runtime).and_then(|said| said.pulls));
        }
        let key = self.engine_key();
        if let Some(known) = PULLS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .get(&key)
            .cloned()
        {
            return Ok(known);
        }
        let pulls = self.describe()?.pulls;
        if let Some(repository) = &pulls {
            // It becomes an argument and a record; what is wrong is not repeated, as
            // it may be a login.
            anyhow::ensure!(
                vendetta_base::settings::sandboxes::valid_repository(repository),
                "The host's registry must be the registry's host and a lower-case name, with no \
                 tag and no login, as registry.example/me/sandbox"
            );
        }
        PULLS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .insert(key, pulls.clone());
        Ok(pulls)
    }

    /// The container, or `None` when there is none by that name.
    pub fn inspect(&self, container: &str) -> Result<Option<Container>> {
        Ok(self.inspect_all(&[container.to_owned()])?.remove(container))
    }

    /// Each running container's CPU and memory, and each sized one's
    /// writable layer (`Request::Stats`), by container name.
    pub fn stats(
        &self,
        running: &[String],
        sized: &[String],
    ) -> Result<HashMap<String, vendetta_provision::Stats>> {
        if running.is_empty() && sized.is_empty() {
            return Ok(HashMap::new());
        }
        self.call(Request::Stats {
            running: running.to_vec(),
            sized: sized.to_vec(),
        })
    }

    /// Every named container that exists: through the runtime's Engine API
    /// socket when it serves one, as the reporter runs, so a poll starts no
    /// provisioner and runtime CLI process; else in one provisioner call.
    pub(crate) fn inspect_all(&self, names: &[String]) -> Result<HashMap<String, Container>> {
        if names.is_empty() {
            return Ok(HashMap::new());
        }
        let through_socket = self.known_engine_socket().and_then(|socket| {
            super::engine::containers(&socket, names)
                .inspect_err(|error| {
                    eprintln!(
                        "Sandboxes: the runtime's socket did not answer, so its provisioner does: {error:#}"
                    );
                    self.forget_engine_socket();
                })
                .ok()
        });
        let found: HashMap<String, vendetta_provision::Container> = match through_socket {
            Some(found) => found,
            None => self.call(Request::Containers {
                names: names.to_vec(),
            })?,
        };
        Ok(found
            .into_iter()
            .filter(|(name, _)| names.contains(name))
            .map(|(name, container)| (name, container.into()))
            .collect())
    }

    /// What a container `name` of `image` needs that can be made before it, a
    /// VM's base disk, and room for it once an earlier one is gone: `create`
    /// then does not fail for want of either.
    pub fn prepare(&self, image: &str, name: &str) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(
                Request::Prepare {
                    image: image.into(),
                    name: name.into(),
                },
                CREATE_DEADLINE,
            )
            .map(|_| ())
    }

    pub fn create(&self, spec: Spec) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(Request::Create { spec }, MAKE_DEADLINE)
            .map(|_| ())
    }

    pub fn start(&self, container: &str) -> Result<()> {
        self.unit(Request::Start {
            name: container.into(),
        })
    }

    pub fn stop(&self, container: &str) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(
                Request::Stop {
                    name: container.into(),
                },
                STOP_DEADLINE,
            )
            .map(drop)
    }

    pub fn remove(&self, container: &str, force: bool) -> Result<()> {
        self.unit(Request::Remove {
            name: container.into(),
            force,
        })
    }

    /// Makes `sandbox`'s volume `volume`, the image's `user`'s, of the size
    /// its project says.
    pub(crate) fn volume_create(
        &self,
        volume: &str,
        sandbox: &Sandbox,
        instance: &str,
        user: ImageUser,
    ) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(
                Request::VolumeCreate {
                    name: volume.into(),
                    labels: vec![
                        (LABEL_SANDBOX.into(), sandbox.name.clone()),
                        (LABEL_INSTANCE.into(), instance.into()),
                    ],
                    group: sandbox.container.clone(),
                    size: sandbox.volume_size()?,
                    user,
                },
                VOLUME_DEADLINE,
            )
            .map(drop)
    }

    /// Makes the disk of a volume larger.
    pub(crate) fn volume_grow(&self, volume: &str, size: u64) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(
                Request::VolumeGrow {
                    name: volume.into(),
                    size,
                },
                VOLUME_DEADLINE,
            )
            .map(drop)
    }

    /// A volume's labels and whose it is, or `None` when there is none.
    pub(crate) fn volume(&self, volume: &str) -> Result<Option<VolumeInfo>> {
        self.driver.call(
            Request::Volume {
                name: volume.into(),
            },
            VOLUME_DEADLINE,
        )
    }

    pub fn volume_remove(&self, volume: &str) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(
                Request::VolumeRemove {
                    name: volume.into(),
                },
                VOLUME_DEADLINE,
            )
            .map(drop)
    }

    /// The image's id, or `None` when no image has that reference.
    pub fn image_id(&self, reference: &str) -> Result<Option<String>> {
        let found: Option<ImageInfo> = self.call(Request::Image {
            reference: reference.into(),
        })?;
        Ok(found.map(|image| image.id))
    }

    /// An image's label, empty when it has none.
    pub fn image_label(&self, reference: &str, label: &str) -> Result<String> {
        self.call(Request::ImageLabel {
            reference: reference.into(),
            label: label.into(),
        })
    }

    pub fn image_tag(&self, source: &str, target: &str) -> Result<()> {
        self.unit(Request::ImageTag {
            source: source.into(),
            target: target.into(),
        })
    }

    pub fn image_remove(&self, reference: &str, deadline: Duration) -> Result<()> {
        self.driver
            .call::<serde_json::Value>(
                Request::ImageRemove {
                    reference: reference.into(),
                },
                deadline,
            )
            .map(|_| ())
    }

    /// Every image the runtime holds, with its tags and layers.
    pub fn images(&self) -> Result<Vec<vendetta_provision::ImageEntry>> {
        self.call(Request::Images)
    }

    /// A throwaway container from `run.image`, removed after.
    pub fn run_once(&self, run: RunOnce<'_>) -> Result<Output> {
        self.driver.call(
            Request::RunOnce {
                image: run.image.into(),
                entrypoint: run.entrypoint.into(),
                args: strings(run.args),
                binds: run.binds,
                volumes: run.volumes,
                network: run.network,
                user: run.user,
                arch: image_arch(),
            },
            run.deadline,
        )
    }

    /// A command in the sandbox, no terminal, its output read.
    pub fn exec(
        &self,
        container: &str,
        workdir: Option<&Path>,
        command: &[&str],
    ) -> Result<Output> {
        self.call(Request::Exec {
            name: container.into(),
            user: None,
            workdir: workdir.map(Path::to_path_buf),
            command: strings(command),
        })
    }

    /// A command in the sandbox whose stdin and stdout the caller joins: a
    /// binary-safe pipe, no terminal. `root` is whoever may write the copied
    /// folders, which its agents must not change.
    pub(crate) fn pipe_command(
        &self,
        container: &str,
        root: bool,
        command: &[&str],
    ) -> Result<Command> {
        self.driver.command(
            Request::ExecCommand {
                name: container.into(),
                user: root.then(|| "root".to_owned()),
                workdir: None,
                command: strings(command),
                terminal: None,
                long_lived: false,
            },
            DEADLINE,
        )
    }

    /// An image as a tar stream on stdout, in a scope of its own.
    pub fn save_command(&self, reference: &str) -> Result<Command> {
        let command = self.driver.command(
            Request::SaveCommand {
                reference: reference.into(),
            },
            DEADLINE,
        )?;
        Ok(vendetta_instance::own_unit(command, "image-save"))
    }

    /// Pushes the image tagged `reference` here to its registry, in a scope
    /// of its own.
    pub fn push_command(&self, reference: &str) -> Result<Command> {
        let command = self.driver.command(
            Request::PushCommand {
                reference: reference.into(),
            },
            DEADLINE,
        )?;
        Ok(vendetta_instance::own_unit(command, "image-push"))
    }

    /// Loads an image's tar stream from stdin, in a scope of its own.
    pub fn load_command(&self) -> Result<Command> {
        let command = self.driver.command(Request::LoadCommand, DEADLINE)?;
        Ok(vendetta_instance::own_unit(command, "image-load"))
    }

    /// Builds an image, in a scope of its own: a build compiles, and its
    /// layers' page cache is no service's.
    pub fn build_command(
        &self,
        tag: &str,
        context: &Path,
        args: Vec<(String, String)>,
    ) -> Result<Command> {
        let command = self.build_argv(tag, context, args)?;
        Ok(vendetta_instance::own_unit(command, "image-build"))
    }

    fn build_argv(
        &self,
        tag: &str,
        context: &Path,
        args: Vec<(String, String)>,
    ) -> Result<Command> {
        if self.host_image {
            let vendetta_provision::Argv { argv } = self.driver.host(
                vendetta_provision::host::HostRequest::BuildCommand {
                    tag: tag.into(),
                    context: context.into(),
                    args,
                },
                DEADLINE,
            )?;
            let (program, arguments) = argv
                .split_first()
                .ok_or_else(|| anyhow::anyhow!("An empty command"))?;
            let mut command = vendetta_instance::command(program);
            command.args(arguments);
            return Ok(self.driver.prepare(command));
        }
        self.driver.command(
            Request::BuildCommand {
                tag: tag.into(),
                context: context.into(),
                args,
            },
            DEADLINE,
        )
    }

    /// Pulls an image, in a scope of its own.
    pub fn pull_command(&self, reference: &str) -> Result<Command> {
        let command = self.driver.command(
            Request::PullCommand {
                reference: reference.into(),
            },
            DEADLINE,
        )?;
        Ok(vendetta_instance::own_unit(command, "image-pull"))
    }

    /// The runtime's Engine API socket here, for a reporter with no CLI
    /// process; none from a provisioner that serves none or knows no
    /// `endpoint`.
    pub(crate) fn engine_socket(&self) -> Option<std::path::PathBuf> {
        let socket = self
            .driver
            .call::<vendetta_provision::Endpoint>(Request::Endpoint, DEADLINE)
            .ok()
            .and_then(|endpoint| endpoint.socket);
        ENGINE_SOCKETS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .insert(self.engine_key(), (socket.clone(), Instant::now()));
        socket
    }

    /// [`Self::engine_socket`] as last asked, within [`ENGINE_SOCKET_FOR`]:
    /// each ask starts the provisioner.
    fn known_engine_socket(&self) -> Option<std::path::PathBuf> {
        let key = self.engine_key();
        if let Some((socket, at)) = ENGINE_SOCKETS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .get(&key)
            && at.elapsed() < ENGINE_SOCKET_FOR
        {
            return socket.clone();
        }
        self.engine_socket()
    }

    fn forget_engine_socket(&self) {
        if let Some(sockets) = ENGINE_SOCKETS.lock().unwrap().as_mut() {
            sockets.insert(self.engine_key(), (None, Instant::now()));
        }
    }

    fn engine_key(&self) -> String {
        format!(
            "{}\0{}\0{:?}\0{}",
            self.driver.name,
            self.driver.path.display(),
            self.driver.program,
            self.driver
                .settings
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
        )
    }

    /// The reporter: a long-lived, binary-safe stdio pipe, no terminal.
    pub(crate) fn reporter_command(&self, container: &str) -> Result<Command> {
        self.driver
            .command(Self::reporter_request(container), DEADLINE)
    }

    /// The reporter as one stream, from an in-process provisioner.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn reporter_stream(
        &self,
        container: &str,
    ) -> Option<Result<std::os::unix::net::UnixStream>> {
        self.driver.stream(Self::reporter_request(container))
    }

    fn reporter_request(container: &str) -> Request {
        Request::ExecCommand {
            name: container.into(),
            user: None,
            workdir: None,
            command: strings(&[VENDETTA, "sandbox-report"]),
            terminal: None,
            long_lived: true,
        }
    }

    /// The whole argv of an attach pane, which runs in a host terminal: the
    /// sandbox's tmux, tagged so the reporter can tell which in-sandbox
    /// clients still have a pane.
    pub fn attach_command(&self, container: &str, tag: &str, session: &str) -> Result<Vec<String>> {
        self.driver.argv(
            Request::ExecCommand {
                name: container.into(),
                user: None,
                workdir: None,
                command: strings(&[TMUX, "-L", TMUX_NAME, "attach-session", "-t", session]),
                terminal: Some(Terminal {
                    env: attach_env(tag),
                }),
                long_lived: false,
            },
            DEADLINE,
        )
    }

    /// A command in the clone, on this terminal.
    pub(crate) fn interactive_command(
        &self,
        container: &str,
        workdir: &Path,
        command: &[&str],
    ) -> Result<Command> {
        self.driver.command(
            Request::ExecCommand {
                name: container.into(),
                user: None,
                workdir: Some(workdir.into()),
                command: strings(command),
                terminal: Some(Terminal {
                    env: vec![("LANG".into(), "C.UTF-8".into())],
                }),
                long_lived: false,
            },
            DEADLINE,
        )
    }
}

fn attach_env(tag: &str) -> Vec<(String, String)> {
    [
        ("LANG", "C.UTF-8"),
        ("TERM", "tmux-256color"),
        ("COLORTERM", "truecolor"),
        (ATTACH_ENV, tag),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .to_vec()
}

/// A person's worker runs with their own `XDG_CONFIG_HOME`; the runtime is
/// the admin's, with the admin's configuration and storage.
fn environment() -> Vec<(OsString, Option<OsString>)> {
    if !vendetta_base::settings::person::is_person() {
        return Vec::new();
    }
    match vendetta_instance::var_os(crate::people::person::ADMIN_CONFIG_HOME) {
        Some(admin) if admin.is_empty() => vec![("XDG_CONFIG_HOME".into(), None)],
        Some(admin) => vec![("XDG_CONFIG_HOME".into(), Some(admin))],
        None => Vec::new(),
    }
}

fn bind(source: &Path, path: &str, read_only: bool) -> Bind {
    Bind {
        source: source.into(),
        path: path.into(),
        read_only,
    }
}

/// An owned test's `VENDETTA_TEST_*_MS` timers, for the sandbox's own worker
/// to keep the test's windows; never set outside tests.
fn test_timers(vars: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut timers: Vec<_> = vars
        .filter(|(name, _)| name.starts_with("VENDETTA_TEST_") && name.ends_with("_MS"))
        .collect();
    timers.sort();
    timers
}

/// A sandbox's container: no ports, no extra networks, no secrets in its
/// environment.
pub fn spec(sandbox: &Sandbox, image: &Image, instance: &str) -> Spec {
    let mut labels = vec![
        (LABEL_SANDBOX.to_owned(), sandbox.name.clone()),
        (LABEL_INSTANCE.to_owned(), instance.to_owned()),
    ];
    if let Some(person) = vendetta_base::settings::person::current() {
        labels.push((LABEL_PERSON.into(), person.name.clone()));
    }
    let volumes = [
        (&sandbox.claude_volume, ".claude"),
        (&sandbox.state_volume, ".local/state"),
        (&sandbox.tools_volume, ".local/share"),
    ]
    .map(|(volume, path)| Volume {
        volume: volume.clone(),
        path: format!("{HOME}/{path}"),
    })
    .to_vec();
    let clone = sandbox.clone.display().to_string();
    let mut env = vec![
        ("VENDETTA_PROJECT_DIR".to_owned(), clone.clone()),
        (super::INSIDE_ENV.to_owned(), sandbox.name.clone()),
    ];
    env.extend(test_timers(vendetta_instance::vars().into_iter()));
    match &sandbox.claude_dir {
        Some(_) if !sandbox.own_claude => {}
        _ => {
            env.extend(
                [
                    "ANTHROPIC_UNIX_SOCKET",
                    "ANTHROPIC_BASE_URL",
                    "CLAUDE_CODE_OAUTH_TOKEN",
                ]
                .map(|name| (name.to_owned(), String::new())),
            );
            env.push(("VENDETTA_CLAUDE_PROXY".into(), "own".into()));
        }
    }
    // A host's sandbox, or a VM's, has nothing of this host's: its clone is
    // a volume there, and what would be mounted is copied in (`ssh_hosts`).
    if !sandbox.mounts() {
        let mut volumes = volumes;
        volumes.push(Volume {
            volume: sandbox.clone_volume.clone(),
            path: clone,
        });
        return Spec {
            name: sandbox.container.clone(),
            image: image.reference.clone(),
            labels,
            memory: sandbox.memory.clone(),
            cpus: sandbox.cpus,
            pids: sandbox.pids,
            volumes,
            binds: Vec::new(),
            env,
            workdir: sandbox.clone.clone(),
            copied: strings(&super::ssh_hosts::COPIED),
            user: image.user,
            arch: image_arch(),
        };
    }
    let mut binds = vec![
        bind(&sandbox.clone, &clone, false),
        bind(&sandbox.inbox, &sandbox.inbox.display().to_string(), true),
        bind(&sandbox.instructions_dir(), super::INSTRUCTIONS_MOUNT, true),
        // Git through the person's own providers (GitHub and the like).
        bind(
            &sandbox.directory.join("providers"),
            crate::people::connections::MOUNT,
            true,
        ),
    ];
    // Git to the admin's git hosts goes through the admin's git proxy.
    if let Some(dir) = &sandbox.git_dir {
        binds.push(bind(dir, crate::git_proxy::MOUNT, true));
    }
    // Claude's own traffic goes through the admin's proxy on this socket;
    // without one, or for a person with their own login (the folder then
    // carries only what the admin shares), Claude runs as the image would
    // without the proxy.
    if let Some(dir) = &sandbox.claude_dir {
        binds.push(bind(dir, crate::claude_proxy::MOUNT, true));
        // What the admin shares, which the container's own harnesses register.
        binds.push(bind(
            &dir.join(crate::claude_proxy::TOOLS_TOP),
            crate::claude_proxy::TOOLS_MOUNT,
            true,
        ));
    }
    Spec {
        name: sandbox.container.clone(),
        image: image.reference.clone(),
        labels,
        memory: sandbox.memory.clone(),
        cpus: sandbox.cpus,
        pids: sandbox.pids,
        volumes,
        binds,
        env,
        workdir: sandbox.clone.clone(),
        copied: Vec::new(),
        user: image.user,
        arch: image_arch(),
    }
}

/// The Claude proxy check's mount: its socket folder `scratch` where a
/// sandbox's link serves the Claude socket.
pub(crate) fn check_binds(scratch: &Path) -> Vec<Bind> {
    vec![bind(scratch, vendetta_base::proxies::LINK, true)]
}

/// The image's build arguments beyond its user: a pinned Claude, and token mode.
pub(crate) fn build_args(claude: Option<&str>, proxy: super::ProxyMode) -> Vec<(String, String)> {
    let mut args = Vec::new();
    if let Some(version) = claude {
        args.push(("CLAUDE_VERSION".to_owned(), version.to_owned()));
    }
    if proxy == super::ProxyMode::Token {
        args.extend([
            ("CLAUDE_PROXY".to_owned(), "token".to_owned()),
            ("CLAUDE_PROXY_SOCKET".into(), String::new()),
            (
                "CLAUDE_PROXY_BASE".into(),
                format!("http://{}", crate::claude_proxy::FORWARD),
            ),
            (
                "CLAUDE_PROXY_TOKEN".into(),
                crate::claude_proxy::TOKEN_MODE_TOKEN.into(),
            ),
        ]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> Sandbox {
        let mut settings = super::super::Settings::default();
        settings.projects.insert(
            "groceries".into(),
            super::super::Project {
                repo: "/r/groceries".into(),
                memory: Some("1g".into()),
                on_host: None,
                tags: Vec::new(),
                attached: None,
                ..Default::default()
            },
        );
        Sandbox::new(&settings, "groceries", Path::new("/state")).unwrap()
    }

    /// Only the link's command runs as long as the sandbox does.
    #[test]
    fn the_links_command_alone_is_marked_long_lived() {
        let Request::ExecCommand {
            long_lived,
            terminal,
            ..
        } = Runtime::reporter_request("vendetta-groceries")
        else {
            panic!("the link is an exec_command");
        };
        assert!(long_lived && terminal.is_none());
    }

    /// One that mounts nothing says what is copied in; one that mounts, nothing.
    #[test]
    fn a_spec_says_what_is_copied_and_whose_the_image_is() {
        let mut sandbox = sandbox();
        let mounted = spec(&sandbox, &image(), "abc");
        assert!(mounted.copied.is_empty());
        sandbox.no_binds = true;
        let copied = spec(&sandbox, &image(), "abc");
        assert!(copied.binds.is_empty());
        assert_eq!(copied.copied, super::super::ssh_hosts::COPIED);
        assert_eq!(copied.user, image().user);
        assert!(!copied.arch.is_empty());
    }

    fn image() -> Image {
        Image {
            reference: "img:1".into(),
            user: ImageUser {
                uid: 1000,
                gid: 1000,
            },
        }
    }

    fn binds(spec: &Spec) -> Vec<(String, String, bool)> {
        spec.binds
            .iter()
            .map(|bind| {
                (
                    bind.source.display().to_string(),
                    bind.path.display().to_string(),
                    bind.read_only,
                )
            })
            .collect()
    }

    #[test]
    fn the_proxy_check_mounts_its_socket_where_a_sandboxes_link_serves_it() {
        let binds = check_binds(Path::new("/s/.check"));
        assert_eq!(binds.len(), 1);
        assert_eq!(binds[0].path, Path::new(vendetta_base::proxies::LINK));
        assert!(binds[0].read_only);
    }

    #[test]
    fn a_sandbox_mounts_its_clone_volumes_and_target_folders_and_nothing_else() {
        let mut sandbox = sandbox();
        sandbox.claude_dir = Some(PathBuf::from("/state/sandboxes/groceries/claude"));
        sandbox.git_dir = Some(PathBuf::from("/state/sandboxes/groceries/git"));
        let spec = spec(&sandbox, &image(), "abc");
        assert_eq!(spec.name, "vendetta-groceries");
        assert_eq!(spec.memory, "1g");
        assert_eq!(
            spec.labels,
            [
                ("dev.vendetta.machine".into(), "groceries".into()),
                ("dev.vendetta.instance".into(), "abc".into())
            ]
        );
        let volumes: Vec<_> = spec
            .volumes
            .iter()
            .map(|volume| format!("{}:{}", volume.volume, volume.path))
            .collect();
        assert_eq!(
            volumes,
            [
                "vendetta-groceries-claude:/home/agent/.claude",
                "vendetta-groceries-state:/home/agent/.local/state",
                "vendetta-groceries-tools:/home/agent/.local/share",
            ]
        );
        let clone = "/state/sandboxes/groceries/groceries".to_owned();
        assert_eq!(
            binds(&spec),
            [
                (clone.clone(), clone.clone(), false),
                (
                    "/state/sandboxes/groceries/inbox".into(),
                    "/state/sandboxes/groceries/inbox".into(),
                    true
                ),
                (
                    "/state/sandboxes/groceries/instructions".into(),
                    "/etc/claude-code".into(),
                    true
                ),
                (
                    "/state/sandboxes/groceries/providers".into(),
                    "/run/vendetta-providers".into(),
                    true
                ),
                (
                    "/state/sandboxes/groceries/git".into(),
                    "/run/vendetta-git".into(),
                    true
                ),
                (
                    "/state/sandboxes/groceries/claude".into(),
                    "/run/vendetta-claude".into(),
                    true
                ),
                (
                    "/state/sandboxes/groceries/claude/vendetta-tools".into(),
                    "/run/vendetta-tools".into(),
                    true
                ),
            ]
        );
        assert_eq!(spec.workdir.display().to_string(), clone);
        assert_eq!(
            spec.env[..2],
            [
                ("VENDETTA_PROJECT_DIR".into(), clone),
                ("VENDETTA_SANDBOX".into(), "groceries".into())
            ]
        );
        // An instance with its own Claude account: no proxy, its own /login.
        sandbox.claude_dir = None;
        let own = super::spec(&sandbox, &image(), "abc");
        assert!(
            !binds(&own)
                .iter()
                .any(|(_, path, _)| path.contains("vendetta-claude"))
        );
        for blank in [
            "ANTHROPIC_UNIX_SOCKET",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ] {
            assert!(own.env.contains(&(blank.into(), String::new())), "{blank}");
        }
        assert!(
            own.env
                .contains(&("VENDETTA_CLAUDE_PROXY".into(), "own".into()))
        );
        // Git through the admin's git proxy needs no Claude proxy, nor Claude git.
        assert!(
            binds(&own)
                .iter()
                .any(|(_, path, _)| path == "/run/vendetta-git")
        );
        sandbox.git_dir = None;
        sandbox.claude_dir = Some(PathBuf::from("/state/sandboxes/groceries/claude"));
        let claude_only = super::spec(&sandbox, &image(), "abc");
        assert!(
            !binds(&claude_only)
                .iter()
                .any(|(_, path, _)| path.contains("vendetta-git"))
        );
    }

    #[test]
    fn an_owned_tests_timers_reach_its_sandboxes_and_nothing_else_does() {
        let vars = [
            ("VENDETTA_TEST_ALERT_REPEAT_MS", "3000"),
            ("VENDETTA_TEST_TMP", "/tmp/x"),
            ("VENDETTA_STATE_DIR", "/state"),
            ("VENDETTA_TEST_SANDBOX_BUSY_MS", "50"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(
            super::test_timers(vars.into_iter()),
            [
                ("VENDETTA_TEST_ALERT_REPEAT_MS".into(), "3000".into()),
                ("VENDETTA_TEST_SANDBOX_BUSY_MS".into(), "50".into()),
            ]
        );
    }

    #[test]
    fn a_hosts_sandbox_mounts_nothing_of_this_hosts() {
        let mut sandbox = sandbox();
        sandbox.claude_dir = Some(PathBuf::from("/state/sandboxes/groceries/claude"));
        sandbox.git_dir = Some(PathBuf::from("/state/sandboxes/groceries/git"));
        sandbox.on_host = Some((
            "lab".into(),
            super::super::HostSettings {
                ssh: "me@lab".into(),
                runtime: "podman".into(),
                runtime_path: None,
                ssh_config: None,
                vendetta: false,
                vendetta_path: None,
                tags: Vec::new(),
            },
        ));
        let spec = spec(&sandbox, &image(), "abc");
        assert!(spec.binds.is_empty());
        let clone = spec.volumes.last().unwrap();
        assert_eq!(clone.volume, "vendetta-groceries-clone");
        assert_eq!(clone.path, "/state/sandboxes/groceries/groceries");
        assert_eq!(spec.workdir, sandbox.clone);
        assert_eq!(sandbox.volumes().len(), 4);
    }

    fn vm_settings(runtime: &str) -> super::super::Settings {
        let mut settings = super::super::Settings::default();
        settings.projects.insert(
            "groceries".into(),
            super::super::Project {
                repo: "/r/groceries".into(),
                runtime: Some(runtime.into()),
                cpus: Some(4),
                disk: Some("40G".into()),
                ..Default::default()
            },
        );
        settings
    }

    #[test]
    fn a_no_binds_sandbox_mounts_nothing_and_takes_the_vms_sizes() {
        set_no_binds("vm", true);
        let settings = vm_settings("vm");
        super::super::validate(&settings).unwrap();
        let mut sandbox = Sandbox::new(&settings, "groceries", Path::new("/state")).unwrap();
        sandbox.claude_dir = Some(PathBuf::from("/state/sandboxes/groceries/claude"));
        sandbox.git_dir = Some(PathBuf::from("/state/sandboxes/groceries/git"));
        assert_eq!(sandbox.runtime, "vm");
        assert!(!sandbox.remote() && !sandbox.mounts());
        assert_eq!(sandbox.cpus, Some(4.0));
        assert_eq!(sandbox.memory, settings.vms.memory);
        assert_eq!(sandbox.disk.as_deref(), Some("40G"));
        // The clone is a volume made inside, as on an SSH host.
        let spec = spec(&sandbox, &image(), "abc");
        assert!(spec.binds.is_empty());
        assert_eq!(
            spec.volumes.last().unwrap().volume,
            "vendetta-groceries-clone"
        );
        assert_eq!(sandbox.volumes().len(), 4);
        // A VM's create gets its own OS disk; the rest of [vms] stays.
        let runtime = Runtime::stand_in("vm", (1000, 1000));
        let mut with_vms = runtime.clone();
        with_vms.driver.settings = Some(serde_json::to_value(&settings.vms).unwrap());
        let sized = with_vms.with_disk(sandbox.disk.as_deref());
        let sized = sized.driver.settings.unwrap();
        assert_eq!(sized["disk"], "40G");
        assert_eq!(sized["budget"], "40G");
        assert!(runtime.with_disk(Some("40G")).driver.settings.is_none());
    }

    #[test]
    fn a_projects_runtime_picks_its_provisioner_and_sizes_are_a_vms() {
        set_no_binds("podman", false);
        let mut settings = vm_settings("podman");
        assert!(
            super::super::validate(&settings).is_err(),
            "cpus on a container"
        );
        let project = settings.projects.get_mut("groceries").unwrap();
        project.cpus = None;
        project.disk = None;
        super::super::validate(&settings).unwrap();
        let sandbox = Sandbox::new(&settings, "groceries", Path::new("/state")).unwrap();
        assert_eq!(sandbox.runtime, "podman");
        assert!(sandbox.mounts());
        assert_eq!(sandbox.disk, None);
        // A project without one takes [sandboxes] runtime.
        settings.projects.get_mut("groceries").unwrap().runtime = None;
        let sandbox = Sandbox::new(&settings, "groceries", Path::new("/state")).unwrap();
        assert_eq!(sandbox.runtime, settings.runtime);
        // A VM runs on this host only, and "none" is no project's runtime.
        for bad in ["none", "Bad Name"] {
            settings.projects.get_mut("groceries").unwrap().runtime = Some(bad.into());
            assert!(super::super::validate(&settings).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_runtime_runs_no_sandboxes() {
        let settings = super::super::Settings {
            runtime: super::super::NO_RUNTIME.into(),
            ..Default::default()
        };
        super::super::validate(&settings).unwrap();
        let refused = Runtime::new(&settings).unwrap_err().to_string();
        assert!(refused.starts_with("sandbox_unsupported:"), "{refused}");
    }

    #[test]
    fn token_mode_builds_with_the_forwarder() {
        let args = build_args(Some("2.1.318"), super::super::ProxyMode::Token);
        assert!(args.contains(&("CLAUDE_VERSION".into(), "2.1.318".into())));
        assert!(args.contains(&("CLAUDE_PROXY".into(), "token".into())));
        assert!(args.contains(&("CLAUDE_PROXY_BASE".into(), "http://127.0.0.1:47111".into())));
        assert!(build_args(None, super::super::ProxyMode::Socket).is_empty());
    }

    #[test]
    fn attach_panes_carry_their_tag_and_the_sandboxes_terminal() {
        let env = attach_env("%4:99");
        assert!(env.contains(&("VENDETTA_ATTACH".into(), "%4:99".into())));
        assert!(env.contains(&("TERM".into(), "tmux-256color".into())));
    }

    #[test]
    fn a_host_image_is_built_through_the_host_contract() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("vendetta-provision-stand");
        let seen = root.path().join("seen");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nread -r line\nprintf '%s | %s\\n' \"$*\" \"$line\" >> {}\n\
                 echo '{{\"ok\":{{\"argv\":[\"stand-build\",\"--target\",\"host\"]}}}}'\n",
                seen.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let runtime = Runtime {
            driver: Driver {
                name: "stand".into(),
                path: program,
                program: None,
                env: Vec::new(),
                settings: None,
            },
            host_image: true,
        };
        // The argv the host gave; `build_command` runs it in a scope of its own.
        let command = runtime
            .build_argv("vendetta-sandbox-host:x", Path::new("/ctx"), Vec::new())
            .unwrap();
        assert_eq!(command.get_program(), "stand-build");
        let seen = std::fs::read_to_string(&seen).unwrap();
        assert!(seen.starts_with("host - | "), "{seen}");
        assert!(seen.contains("\"method\":\"build_command\""), "{seen}");
    }
}
