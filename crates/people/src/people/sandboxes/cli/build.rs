//! Building and verifying sandbox Docker/Podman images locally, including
//! compiling image binaries inside the Rust build stage when needed.

use super::Sandboxes;
use super::image::{
    Built, REVISION, SOURCES, Target, context_files, context_files_of, context_hash, tag_prefix,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
pub(super) const DOCKERFILE: &str =
    include_str!("../../../../../../integrations/sandbox/Dockerfile");
pub(super) const ENTRYPOINT: &str =
    include_str!("../../../../../../integrations/sandbox/entrypoint.sh");

/// Writes the build context's files for `target`, and returns a tag naming
/// them: the install's for that target.
pub(super) fn build_context(
    directory: &Path,
    target: Target,
    compiled: Option<&Path>,
) -> Result<String> {
    let files = match compiled {
        Some(vendetta) => context_files_of(vendetta, target)?,
        None => context_files(target)?,
    };
    private_directory(directory)?;
    for (name, bytes) in &files {
        let path = directory.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        if *name != "Dockerfile" {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(context_hash(&files))
}

pub fn build(context: &Sandboxes, claude: Option<&str>) -> Result<()> {
    if vendetta_base::settings::person::is_person() {
        bail!("image_unavailable: the admin builds people's sandbox image: vendetta people update");
    }
    let error = match build_with(context, claude, None) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    // A host with a newer glibc than the image's Fedora builds binaries the image cannot run.
    if !format!("{error:#}").contains(DOES_NOT_RUN) {
        return Err(error);
    }
    let Some(source) = install_source()? else {
        return Err(error.context(
            "No clean checkout of this install's commit to compile them from (install.sh's install.toml)",
        ));
    };
    println!(
        "{error:#}\nCompiling them from {} in the image's Rust base instead.",
        source.display()
    );
    let compiled = compile(context, &source)?;
    build_with(context, claude, Some(&compiled))
}

const DOES_NOT_RUN: &str = "vendetta does not run in the image";

/// The cargo home and target a compile keeps between builds, so the next is incremental.
const CARGO_VOLUME: &str = "vendetta-sandbox-cargo";

/// The install's own checkout at this build's commit, unchanged, as install.sh
/// recorded it: what the image's binaries can be compiled from.
fn install_source() -> Result<Option<PathBuf>> {
    let Some(revision) = REVISION else {
        return Ok(None);
    };
    let record = vendetta_base::install::record::read_record(
        &vendetta_base::install::record::record_path(),
    )?;
    let Some(source) = record
        .source
        .filter(|_| record.revision.as_deref() == Some(revision))
    else {
        return Ok(None);
    };
    let git = |args: &[&str]| {
        vendetta_instance::command("git")
            .arg("-C")
            .arg(&source)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let ours = git(&["rev-parse", "HEAD"]).as_deref() == Some(revision)
        && git(&["status", "--porcelain"]).is_some_and(|status| status.is_empty());
    Ok(ours.then_some(source))
}

/// The Dockerfile's `build` stage: the Rust image it compiles in and the packages it builds.
pub(super) fn build_stage(dockerfile: &str) -> Result<(String, Vec<String>)> {
    let stage = dockerfile
        .split("\nFROM ")
        .skip(1)
        .find(|stage| {
            stage
                .lines()
                .next()
                .is_some_and(|line| line.ends_with(" AS build"))
        })
        .context("The Dockerfile has no build stage")?;
    let words: Vec<&str> = stage.split_whitespace().collect();
    let image = words
        .first()
        .context("The build stage names no image")?
        .to_string();
    let packages: Vec<String> = words
        .windows(2)
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1].to_owned())
        .collect();
    ensure!(
        packages.iter().any(|package| package == "vendetta"),
        "The build stage builds no vendetta"
    );
    Ok((image, packages))
}

/// Compiles the image's binaries from `source` in the Dockerfile's Rust image
/// with the container runtime, its cargo cache in a volume, and returns the
/// folder's `vendetta`. `CARGO_BUILD_JOBS` caps the compile's jobs and CPUs.
fn compile(context: &Sandboxes, source: &Path) -> Result<PathBuf> {
    let name = context.runtime.driver.name.as_str();
    ensure!(
        matches!(name, "podman" | "docker"),
        "Compiling the image's binaries needs Podman or Docker, not {name}"
    );
    let program = context
        .runtime
        .driver
        .program
        .clone()
        .unwrap_or_else(|| PathBuf::from(name));
    let (image, packages) = build_stage(DOCKERFILE)?;
    let out = context.state.join("sandboxes/.compiled");
    let _ = std::fs::remove_dir_all(&out);
    private_directory(&out)?;
    let mut script = String::from("cargo build --release --locked");
    for package in &packages {
        script.push_str(&format!(" -p {package}"));
    }
    script.push_str(" && cp");
    for binary in std::iter::once("vendetta").chain(context.target().binaries().iter().copied()) {
        script.push_str(&format!(" /cache/target/release/{binary}"));
    }
    script.push_str(" /out/");
    if name == "docker" {
        let (uid, gid) = (vendetta_protocol_rt::process::uid(), unsafe {
            libc::getgid()
        });
        script.push_str(&format!(" && chown -R {uid}:{gid} /out"));
    }
    let mut command = vendetta_instance::command(program);
    command.args(["run", "--rm", "--workdir", "/src"]);
    for (flag, value) in [
        ("--volume", format!("{CARGO_VOLUME}:/cache")),
        ("--volume", format!("{}:/src:ro", source.display())),
        ("--volume", format!("{}:/out", out.display())),
        ("--env", "CARGO_HOME=/cache/home".into()),
        ("--env", "CARGO_TARGET_DIR=/cache/target".into()),
        (
            "--env",
            format!("VENDETTA_REVISION={}", REVISION.unwrap_or_default()),
        ),
        (
            "--env",
            format!("VENDETTA_IMAGE_SOURCES={}", SOURCES.unwrap_or_default()),
        ),
    ] {
        command.arg(flag).arg(value);
    }
    if let Ok(jobs) = vendetta_instance::var("CARGO_BUILD_JOBS")
        && jobs.parse::<u32>().is_ok_and(|jobs| jobs > 0)
    {
        command.arg("--env").arg(format!("CARGO_BUILD_JOBS={jobs}"));
        command.arg("--cpus").arg(&jobs);
    }
    command.arg(&image).args(["sh", "-c", &script]);
    let status = command.status()?;
    ensure!(status.success(), "Compiling the image's binaries failed");
    Ok(out.join("vendetta"))
}

/// Builds the image from the installed binaries, or `compiled` (a folder's
/// `vendetta` and the binaries beside it), and records it.
fn build_with(context: &Sandboxes, claude: Option<&str>, compiled: Option<&Path>) -> Result<()> {
    let directory = context
        .state
        .join(format!("sandboxes/.build-{}", std::process::id()));
    let result = (|| {
        let hash = build_context(&directory, context.target(), compiled)?;
        let mode = context.settings.claude_proxy;
        let tag = format!(
            "{}{}{}",
            tag_prefix(context, &hash),
            claude
                .map(|version| format!("-claude{version}"))
                .unwrap_or_default(),
            if mode == super::super::ProxyMode::Token {
                "-token"
            } else {
                ""
            }
        );
        let status = context
            .runtime
            .build_command(
                &tag,
                &directory,
                super::super::provisioner::build_args(claude, mode),
            )?
            .status()?;
        ensure!(status.success(), "The image build failed");
        verify(context, &tag, claude)?;
        let labels = compiled
            .and(REVISION.zip(SOURCES))
            .map(|(revision, sources)| (revision.to_owned(), sources.to_owned()));
        record(context, &tag, labels, compiled.is_some())?;
        println!("Built {tag}");
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

/// Removes an image that failed a check.
fn reject(context: &Sandboxes, tag: &str) {
    let _ = context.runtime.image_remove(tag, Duration::from_secs(60));
}

/// Checks that vendetta runs in the image and that its Claude reaches the
/// proxy; an image that fails is removed. A container refused its own files
/// (`OCI permission denied`), as rootless Podman sometimes does on a fresh
/// image's first runs, is checked again before the image is given up.
pub(super) fn verify(context: &Sandboxes, tag: &str, claude: Option<&str>) -> Result<()> {
    const TRIES: u32 = 3;
    let mut attempt = 1;
    loop {
        match checks(context, tag, claude) {
            Err(error) if attempt < TRIES && refused_own_files(&error) => {
                println!("{error:#}\nThe runtime refused the image's own files: checking again");
                std::thread::sleep(Duration::from_secs(2 * u64::from(attempt)));
                attempt += 1;
            }
            Err(error) => {
                reject(context, tag);
                return Err(error);
            }
            Ok(()) => return Ok(()),
        }
    }
}

/// Whether a check failed because the runtime could not reach a file in the
/// image, not because of what the image holds.
pub(super) fn refused_own_files(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("OCI permission denied")
}

/// [`verify`]'s checks, once.
fn checks(context: &Sandboxes, tag: &str, claude: Option<&str>) -> Result<()> {
    let mode = context.settings.claude_proxy;
    // A host glibc newer than the image's shows here, not in a sandbox. The
    // image's first container: a rootless runtime maps all its files first.
    let check = context
        .runtime
        .run_once(super::super::provisioner::RunOnce {
            user: context.runtime.image_user()?,
            image: tag,
            entrypoint: super::super::provisioner::VENDETTA,
            args: &["--version"],
            binds: Vec::new(),
            volumes: Vec::new(),
            network: true,
            deadline: super::super::provisioner::CREATE_DEADLINE,
        })?;
    if !check.success() {
        bail!(
            "vendetta does not run in the image: {}",
            check.stderr.trim()
        );
    }
    // A test that is not about these checks leaves them to those that are
    // (tests/sandboxes.py, sandbox_omp.py, sandbox_codex_agy.py): each runs
    // Claude, omp, and Codex in the image, some 10 s a build.
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("VENDETTA_TEST_SKIP_IMAGE_CHECKS").is_some() {
        return Ok(());
    }
    // Or the one its test is about (`claude`, `omp`, or `codex`), each some
    // 3 s a build.
    #[cfg(feature = "test-hooks")]
    let only = std::env::var("VENDETTA_TEST_IMAGE_CHECK").ok();
    #[cfg(not(feature = "test-hooks"))]
    let only: Option<String> = None;
    let wanted = |name: &str| only.as_deref().is_none_or(|only| only == name);
    // Claude's socket mode (or token mode) must still reach the proxy.
    let scratch = super::super::proxy_check::scratch();
    let stand = super::super::proxy_check::Stand::start(&scratch);
    let checked = stand.map(|stand| {
        let socket_mode = if wanted("claude") {
            stand.check(&context.runtime, tag, mode, &scratch)
        } else {
            Ok(())
        };
        let omp = (socket_mode.is_ok() && wanted("omp"))
            .then(|| stand.check_omp(&context.runtime, tag, &scratch));
        let codex = (socket_mode.is_ok() && wanted("codex"))
            .then(|| stand.check_codex(&context.runtime, tag, &scratch));
        (socket_mode, omp, codex)
    });
    let _ = std::fs::remove_dir_all(&scratch);
    let (checked, omp, codex) = match checked {
        Ok(checked) => checked,
        Err(error) => return Err(error.context("The Claude proxy check could not run")),
    };
    if let Err(error) = checked {
        bail!(
            "Claude {} no longer works with Vendetta's Claude proxy in {} mode ({error:#}): \
             build with vendetta sandbox image build --local --claude <the last version that worked>, \
             or set [sandboxes] claude_proxy = \"{}\"",
            claude.unwrap_or("(the image's default)"),
            mode.name(),
            if mode == super::super::ProxyMode::Socket {
                "token"
            } else {
                "socket"
            }
        );
    }
    if wanted("claude") {
        println!("Checked the Claude proxy's {} mode", mode.name());
    }
    // omp, through the same socket, on the shared login.
    match omp {
        Some(Err(error)) => {
            bail!("omp in the image does not reach Vendetta's Claude proxy: {error:#}")
        }
        Some(Ok(())) => println!("Checked omp on the Claude proxy"),
        None => {}
    }
    // Codex, on the base URLs a sandbox's login bridge gives it (#342).
    match codex {
        Some(Err(error)) => {
            reject(context, tag);
            bail!("Codex in the image does not take Vendetta's login bridge: {error:#}");
        }
        Some(Ok(())) => println!("Checked Codex on the login bridge"),
        None => {}
    }
    Ok(())
}

/// Records the image new and recreated sandboxes run.
pub(super) fn record(
    context: &Sandboxes,
    tag: &str,
    pulled: Option<(String, String)>,
    compiled: bool,
) -> Result<()> {
    let id = context
        .runtime
        .image_id(tag)?
        .context("The image is missing")?;
    let (revision, sources) = pulled.unzip();
    let built = Built {
        tag: tag.to_owned(),
        id,
        revision,
        sources,
        compiled,
        user: Some(context.runtime.image_user()?),
    };
    let built_path = context.built_path();
    private_directory(built_path.parent().context("No parent")?)?;
    vendetta_safe_fs::write_private(&built_path, &serde_json::to_vec_pretty(&built)?)?;
    Ok(())
}

/// A folder of sandboxes' files, private to this user, as the state is: one
/// made open before is closed.
pub(super) fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.uid() == vendetta_protocol_rt::process::uid(),
        "{} is not this user's own folder",
        path.display()
    );
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
