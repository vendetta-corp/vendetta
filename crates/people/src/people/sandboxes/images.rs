//! What a sandbox's runtime calls this install's image, and how the image
//! gets there: this host's own runtime has it, an SSH host's gets a copy
//! (`ssh_hosts`), and a host whose runtime pulls gets it from a registry,
//! where this host pushes it with the login its own runtime has.

use super::{
    Sandbox,
    cli::Built,
    provisioner::Runtime,
    ssh_hosts::{self, same_image},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    fs::File,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long pushing the image may take, and waiting for another push: all of
/// it goes up the first time.
const PUSH_TIME: Duration = Duration::from_secs(30 * 60);
/// How many pushes one command makes: only an image built during each needs
/// another.
const PUSHES: usize = 3;
/// How long taking a tag off may take.
const UNTAG_TIME: Duration = Duration::from_secs(60);

/// How a runtime gets this install's image.
pub(crate) enum Via<'a> {
    /// It is this host's, which built or pulled it.
    Here,
    /// A copy loaded there: that runtime's own id of it, when it has one.
    Copy(Option<String>),
    /// This registry repository.
    Registry(&'a str),
}

/// What a runtime calls this install's image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    /// What a container is made from.
    pub run: String,
    /// What a container made from it says it runs; none when no copy is there.
    id: Option<String>,
}

impl Named {
    /// Whether a container that says it runs `image` runs this one.
    pub(crate) fn runs(&self, image: &str) -> bool {
        self.id.as_deref().is_some_and(|id| same_image(id, image))
    }
}

/// What a runtime that gets `built` by `via` calls it. In a registry it is
/// the tag here and 12 digits of the image's id: one name, one content.
pub(crate) fn named(built: &Built, via: Via<'_>) -> Named {
    let (run, id) = match via {
        Via::Here => (built.tag.clone(), Some(built.id.clone())),
        Via::Copy(id) => (built.tag.clone(), id),
        Via::Registry(repository) => {
            let tag = built.tag.rsplit(':').next().unwrap_or_default();
            let reference = format!("{repository}:{tag}-{}", short(&built.id));
            (reference.clone(), Some(reference))
        }
    };
    Named { run, id }
}

/// The first 12 digits of an image's id, as either runtime writes it.
fn short(id: &str) -> &str {
    let digits = super::layers::hex(id);
    digits.get(..12).unwrap_or(digits)
}

/// What `sandbox`'s runtime calls `built`, as a listing knows it without
/// asking anyone: `described` is what its host last said of itself. `None`
/// when that is not known yet.
pub(crate) fn known(
    state: &Path,
    sandbox: &Sandbox,
    described: Option<&vendetta_provision::Description>,
    built: &Built,
) -> Option<Named> {
    let Some((on, _)) = &sandbox.on_host else {
        return Some(named(built, Via::Here));
    };
    if let Some(repository) = described.and_then(|said| said.pulls.as_deref()) {
        return Some(named(built, Via::Registry(repository)));
    }
    let copied = ssh_hosts::recorded(state, on, &built.tag);
    (copied.is_some() || described.is_some()).then(|| named(built, Via::Copy(copied)))
}

/// What a command ends with, having changed nothing, where a host is to pull
/// an image that this process did not push yet ([`starting_over`]).
#[derive(Clone, Debug)]
pub(crate) struct NotPushed {
    /// The runtime here that has the image, and its id there.
    pub runtime: Runtime,
    pub id: String,
    /// What it is pulled as.
    pub reference: String,
    /// [`locks`]'s folder.
    pub locks: PathBuf,
}

impl std::error::Error for NotPushed {}

impl std::fmt::Display for NotPushed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The image {} was not pushed", self.reference)
    }
}

/// Runs `pass`, a command from its first line, told how many pushes came
/// before. One that ends as [`NotPushed`] holds nothing: the image is pushed
/// and all of it starts over, since a push can take half an hour and what was
/// read before it is old. So whatever changes something never waited for a push.
pub(crate) fn starting_over<T>(mut pass: impl FnMut(usize) -> Result<T>) -> Result<T> {
    for pushes in 0.. {
        let error = match pass(pushes) {
            Err(error) => error,
            done => return done,
        };
        let Some(needed) = error.downcast_ref::<NotPushed>() else {
            return Err(error);
        };
        ensure!(
            pushes < PUSHES,
            "Another image was built during each of {PUSHES} pushes, and nothing was changed: \
             try again once no image is being built"
        );
        push(
            &needed.locks,
            &needed.runtime,
            &needed.id,
            &needed.reference,
        )?;
    }
    unreachable!()
}

vendetta_instance::instance_local! {
    /// What this process pushed: an update of many sandboxes pushes once.
    static PUSHED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
}

/// Whether this process pushed `reference`.
pub(crate) fn pushed(reference: &str) -> bool {
    let pushed = PUSHED.lock().unwrap();
    pushed.as_ref().is_some_and(|all| all.contains(reference))
}

/// Pushes the image whose id here is `id` as `reference`, unless this process
/// did: by its id, as a build may be moving its tag to one not checked yet.
/// The registry takes only the layers it lacks, so an image that is there
/// already costs seconds, and one its registry deleted comes back. `locks` is
/// [`locks`]'s folder.
fn push(locks: &Path, local: &Runtime, id: &str, reference: &str) -> Result<()> {
    if pushed(reference) {
        return Ok(());
    }
    let (repository, _) = reference.rsplit_once(':').context("No tag to push")?;
    let _pushing = pushing(locks)?;
    untag_left(local, repository);
    println!("Pushing the image to {repository}: the first time takes minutes");
    local.image_tag(id, reference)?;
    let ended = local
        .push_command(reference)
        .and_then(|command| ssh_hosts::run_told(command, PUSH_TIME, "Pushing the image"));
    // The name was only for the push: with it the image would outlive its use here.
    if let Err(error) = local.image_remove(reference, UNTAG_TIME) {
        println!("The image keeps the name {reference} here for now: {error:#}");
    }
    let ended = ended?;
    if ended.code != 0 {
        let why = refused(ended.said(), &local.driver.name, repository);
        bail!("Pushing the image to {repository} failed: {why}");
    }
    PUSHED
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(reference.to_owned());
    Ok(())
}

/// Where a push's lock is: one for this user, as their runtime's tags are, and
/// two installs of theirs may push to one repository.
pub(crate) fn locks(state: &Path) -> PathBuf {
    vendetta_protocol_rt::runtime_directory()
        .map_or_else(|| state.join("sandboxes"), |folder| folder.join("vendetta"))
}

/// One push at a time: each takes the name it pushed under off again.
fn pushing(locks: &Path) -> Result<File> {
    vendetta_protocol_rt::private_state_directory(locks)?;
    let end = Instant::now() + PUSH_TIME;
    let mut told = false;
    loop {
        if let Some(lock) = vendetta_protocol_rt::lock_state_file(locks, ".image.pushing")? {
            return Ok(lock);
        }
        ensure!(
            Instant::now() < end,
            "Another push of the image did not end"
        );
        if !told {
            println!("Waiting for another push of the image to end");
            told = true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Takes off the names in `repository` that pushes cut off left here.
fn untag_left(local: &Runtime, repository: &str) {
    for image in local.images().unwrap_or_default() {
        for tag in ours(&image, repository) {
            let _ = local.image_remove(tag, UNTAG_TIME);
        }
    }
}

/// The tags of `image` a push to `repository` gave it, and no one else's:
/// they end in its own id.
fn ours<'a>(
    image: &'a vendetta_provision::ImageEntry,
    repository: &'a str,
) -> impl Iterator<Item = &'a String> {
    let end = format!("-{}", short(&image.id));
    image.tags.iter().filter(move |tag| {
        tag.rsplit_once(':')
            .is_some_and(|(name, tag)| plain(name) == plain(repository) && tag.ends_with(&end))
    })
}

/// An image's name as Docker lists it: its own registry's, short.
fn plain(name: &str) -> &str {
    let name = name
        .strip_prefix("docker.io/")
        .or_else(|| name.strip_prefix("index.docker.io/"))
        .unwrap_or(name);
    name.strip_prefix("library/").unwrap_or(name)
}

/// Why a push to `repository` failed, from what `runtime` said, and what to do
/// about it when its words say that for sure: advice for another failure is
/// worse than none.
fn refused(said: &str, runtime: &str, repository: &str) -> String {
    let said: Vec<&str> = said
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let Some(last) = said.last() else {
        return "no error output".to_owned();
    };
    // Podman's error may have more than one line; Docker's is the last. What
    // comes before is progress, and what it got over.
    let starts = |line: &&str| line.starts_with("Error: ") || line.starts_with("Error response");
    let error = &said[said.iter().rposition(starts).unwrap_or(said.len() - 1)..];
    let last = last.strip_prefix("Error: ").unwrap_or(last);
    let host = repository.split('/').next().unwrap_or(repository);
    let words = words(error, host);
    // A registry's own code stands alone between colons, as in
    // `denied: requested access…`; a phrase is whole wherever it is.
    let code = |codes: &[&str]| words.split(':').any(|part| codes.contains(&part.trim()));
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| words.contains(phrase));
    let no_project = words.split(':').any(|part| {
        let part: Vec<&str> = part.split_whitespace().collect();
        matches!(part[..], ["project", _, "not", "found"])
    });
    let advice = if says(&[
        "no space left on device",
        "storage quota",
        "quota exceeded",
        "insufficient storage",
        "insufficient_storage",
    ]) {
        "there is no space left, here or in the registry: free some, or delete old images there"
            .to_owned()
    } else if says(&[
        "server gave http response to https client",
        "certificate signed by unknown authority",
    ]) {
        format!(
            "{host} has no TLS certificate that {runtime} here trusts: give it one, or in \
             {runtime}'s own settings trust its CA or list the registry as insecure"
        )
    } else if no_project
        || code(&["name unknown", "name_unknown"])
        || says(&[
            "repository name not known to registry",
            "repository not found",
        ])
    {
        format!("{host} has no such repository: create it there, or give the host another")
    } else if code(&["unauthorized"])
        || says(&[
            "401 unauthorized",
            "authentication required",
            "no basic auth credentials",
        ])
    {
        format!(
            "{runtime} is not signed in to {host} here: run {runtime} login {host}, then try again"
        )
    } else if code(&["denied"])
        || says(&[
            "403 forbidden",
            "insufficient_scope",
            "push access denied",
            "requested access to the resource is denied",
        ])
    {
        format!(
            "{runtime}'s login to {host} may not push there, or there is none: run {runtime} \
             login {host} with one that may, and check that the repository exists"
        )
    } else {
        return last.to_owned();
    };
    format!("{advice} ({last})")
}

/// `error`'s own words, one space apart: no name, path, address or digest, any
/// of which may hold any word. The colon after one stays, as what is between
/// two is told by it.
fn words(error: &[&str], host: &str) -> String {
    let named = |word: &str| word.contains('/') || word.contains(host) || word.contains("sha256:");
    error
        .iter()
        .flat_map(|line| line.split_whitespace())
        .filter_map(|word| match named(word) {
            true => word.ends_with(':').then_some(":"),
            false => Some(word),
        })
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use vendetta_provision::{Description, Driver, ImageEntry};

    const REPOSITORY: &str = "registry.example:5000/me/sandbox";
    const ID: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn built() -> Built {
        Built {
            tag: "vendetta-sandbox:1.2.3-abc-token".into(),
            id: ID.into(),
            revision: None,
            sources: None,
            compiled: false,
            user: None,
        }
    }

    #[test]
    fn each_kind_of_runtime_names_the_image_its_own_way() {
        let built = built();
        let here = named(&built, Via::Here);
        assert_eq!(here.run, built.tag);
        // With or without the digest's name, as the socket and the CLI say it.
        assert!(here.runs(ID) && here.runs(ID.trim_start_matches("sha256:")));
        let copied = named(&built, Via::Copy(Some("feed".into())));
        assert_eq!(copied.run, built.tag);
        assert!(copied.runs("sha256:feed") && !copied.runs(ID));
        let absent = named(&built, Via::Copy(None));
        assert!(!absent.runs("") && !absent.runs(ID));
        let pulled = named(&built, Via::Registry(REPOSITORY));
        let reference = format!("{REPOSITORY}:1.2.3-abc-token-0123456789ab");
        assert_eq!(pulled.run, reference);
        assert!(pulled.runs(&reference) && !pulled.runs(ID));
        // Another content under the same tag here is another name there.
        let other = Built {
            id: "sha256:fedcba9876543210".into(),
            ..built
        };
        assert!(!named(&other, Via::Registry(REPOSITORY)).runs(&reference));
    }

    #[test]
    fn a_listing_names_it_by_what_the_host_said_and_calls_nothing_old_before() {
        let state = tempfile::tempdir().unwrap();
        let mut settings = super::super::Settings::default();
        settings.projects.insert(
            "groceries".into(),
            super::super::Project {
                repo: "/r".into(),
                ..Default::default()
            },
        );
        let mut sandbox = Sandbox::new(&settings, "groceries", state.path()).unwrap();
        let built = built();
        let known = |sandbox: &Sandbox, said: Option<&Description>| {
            super::known(state.path(), sandbox, said, &built)
        };
        assert!(known(&sandbox, None).unwrap().runs(ID));
        let on_host = toml::from_str("ssh = \"me@lab\"").unwrap();
        sandbox.on_host = Some(("lab".into(), on_host));
        assert_eq!(known(&sandbox, None), None);
        let copies = Description::default();
        assert!(!known(&sandbox, Some(&copies)).unwrap().runs(ID));
        std::fs::create_dir_all(state.path().join("sandboxes")).unwrap();
        std::fs::write(
            state.path().join("sandboxes/hosts.json"),
            format!(r#"{{"lab": {{"tag": "{}", "id": "feed"}}}}"#, built.tag),
        )
        .unwrap();
        for said in [None, Some(&copies)] {
            assert!(known(&sandbox, said).unwrap().runs("feed"));
        }
        let pulls = Description {
            pulls: Some(REPOSITORY.into()),
            ..Default::default()
        };
        assert_eq!(
            known(&sandbox, Some(&pulls)),
            Some(named(&built, Via::Registry(REPOSITORY)))
        );
    }

    #[test]
    fn only_names_a_push_gave_are_taken_off() {
        let image = ImageEntry {
            id: ID.into(),
            tags: [
                "registry.example:5000/me/sandbox:1-0123456789ab",
                "registry.example:5000/me/sandbox:latest",
                "registry.example:5000/me/other:1-0123456789ab",
                "localhost/vendetta-sandbox:1-0123456789ab",
            ]
            .map(str::to_owned)
            .to_vec(),
            layers: Vec::new(),
        };
        assert_eq!(
            ours(&image, REPOSITORY).collect::<Vec<_>>(),
            [&image.tags[0]]
        );
        // Docker lists its own registry's without its host.
        let image = ImageEntry {
            tags: vec!["me/sandbox:1-0123456789ab".into()],
            ..image
        };
        for (repository, found) in [
            ("docker.io/me/sandbox", 1),
            ("index.docker.io/me/sandbox", 1),
            (REPOSITORY, 0),
        ] {
            assert_eq!(ours(&image, repository).count(), found, "{repository}");
        }
    }

    /// What Docker, Podman and registries say, and what the owner is told.
    #[test]
    fn a_refused_push_says_what_to_do() {
        for (said, told) in [
            (
                "Copying blob a1\nError: trying to reuse blob sha256:a1 at destination: checking \
                 whether a blob exists in registry.example:5000/me/sandbox: authentication required\n",
                "podman login registry.example:5000,",
            ),
            (
                "no basic auth credentials",
                "podman login registry.example:5000,",
            ),
            (
                "push access denied, repository does not exist or may require authorization: \
                 authorization failed: no basic auth credentials",
                "podman login registry.example:5000,",
            ),
            (
                "push access denied, repository does not exist or may require authorization: \
                 server message: insufficient_scope: authorization failed",
                "may not push there, or there is none",
            ),
            (
                "denied: requested access to the resource is denied",
                "may not push there, or there is none",
            ),
            (
                "name unknown: The repository with name 'me/sandbox' does not exist in the registry",
                "has no such repository",
            ),
            (
                "unauthorized: project me not found: project me not found",
                "has no such repository",
            ),
            (
                "write /var/tmp/x: no space left on device",
                "there is no space left",
            ),
            (
                "Error: writing blob: initiating layer upload to /v2/me/sandbox/blobs/uploads/ in \
                 registry.example:5000: StatusCode: 403 Forbidden",
                "may not push there, or there is none",
            ),
            (
                "Error: unable to retrieve auth token: invalid username/password: unauthorized: \
                 access to the requested resource is not authorized",
                "podman login registry.example:5000,",
            ),
            (
                "Error: pinging container registry registry.example:5000: Get \
                 \"https://registry.example:5000/v2/\": http: server gave HTTP response to HTTPS client",
                "list the registry as insecure",
            ),
            (
                "Get \"https://registry.example:5000/v2/\": tls: failed to verify certificate: x509: \
                 certificate signed by unknown authority",
                "trust its CA",
            ),
            (
                "denied: adding 1.2 GiB of storage would exceed the storage quota",
                "there is no space left",
            ),
        ] {
            let error = refused(said, "podman", REPOSITORY);
            assert!(error.contains(told), "{said}: {error}");
            let last = said.trim().lines().last().unwrap();
            assert!(
                error.contains(last.trim_start_matches("Error: ")),
                "{error}"
            );
        }
        assert_eq!(refused(" \n", "podman", REPOSITORY), "no error output");
    }

    /// Digits of a digest, names, and progress say nothing of why it failed.
    #[test]
    fn a_push_that_failed_otherwise_gets_no_advice() {
        let refused_connection = "dial tcp 10.0.0.1:443: connect: connection refused";
        for (said, repository, last) in [
            (
                "Copying blob sha256:77440144f403\nError: dial tcp 10.0.0.1:443: connect: connection refused\n",
                REPOSITORY,
                refused_connection,
            ),
            (
                "a1403bc: Pushing\nread tcp 10.0.0.2:401->10.0.0.1:443: read: connection reset by peer",
                REPOSITORY,
                "read tcp 10.0.0.2:401->10.0.0.1:443: read: connection reset by peer",
            ),
            (
                "Error: Get \"https://denied.example/v2/storage/quota/sandbox\": \
                 lookup denied.example: no such host",
                "denied.example/storage/quota/sandbox",
                "Get \"https://denied.example/v2/storage/quota/sandbox\": \
                 lookup denied.example: no such host",
            ),
            (
                "time=\"1\" level=warning msg=\"Failed, retrying in 1s (1/3). Error: unauthorized\"\n\
                 Error: dial tcp 10.0.0.1:443: connect: connection refused",
                REPOSITORY,
                refused_connection,
            ),
            (
                "open /home/me/.docker/config.json: permission denied",
                REPOSITORY,
                "open /home/me/.docker/config.json: permission denied",
            ),
        ] {
            assert_eq!(refused(said, "podman", repository), last);
        }
    }

    /// A stand-in runtime that keeps the calls it gets and pushes as `push` does.
    fn stand_in(folder: &Path, push: &str) -> Runtime {
        let program = folder.join("vendetta-provision-stand");
        let calls = folder.join("calls");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho \"$2\" >> {calls}\ncase \"$2\" in\n\
                 *'\"push_command\"'*) echo '{{\"ok\":{{\"argv\":[\"/bin/sh\",\"-c\",\"{push}\"]}}}}' ;;\n\
                 *'\"images\"'*) echo '{{\"ok\":[]}}' ;;\n\
                 *) echo '{{\"ok\":null}}' ;;\nesac\n",
                calls = calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        stand_in_at(program)
    }

    fn stand_in_at(program: std::path::PathBuf) -> Runtime {
        Runtime {
            driver: Driver {
                name: "stand".into(),
                path: program,
                program: None,
                env: Vec::new(),
                settings: None,
            },
            host_image: false,
        }
    }

    /// What a host's runtime says it pulls from becomes an argument and a
    /// record, so it is a repository's name and nothing more.
    #[test]
    fn a_host_names_a_repository_and_nothing_more() {
        let folder = tempfile::tempdir().unwrap();
        for (number, (said, good)) in [
            (REPOSITORY, true),
            ("me:secret@registry.example/me/sandbox", false),
            ("https://registry.example/me/sandbox", false),
            ("registry.example/me/sandbox:latest", false),
            ("--creds=x", false),
            ("", false),
            ("localhost/me/sandbox", true),
            ("me/sandbox", false),
            ("registry.example/me/", false),
            ("registry.example/me//x", false),
            ("registry.example:/me", false),
            ("registry..example/me", false),
            ("registry.example/Me/sandbox", false),
        ]
        .into_iter()
        .enumerate()
        {
            let program = folder.path().join(format!("said-{number}"));
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\necho '{{\"ok\":{{\"os\":\"linux\",\"arch\":\"amd64\",\"pulls\":\"{said}\"}}}}'\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let runtime = on_a_host(stand_in_at(program), "other");
            match runtime.pulls() {
                Ok(repository) => assert!(good && repository.as_deref() == Some(said), "{said}"),
                Err(error) => {
                    let error = format!("{error:#}");
                    assert!(
                        !good && error.contains("lower-case name, with no tag and no login"),
                        "{error}"
                    );
                    assert!(!error.contains("secret"), "{error}");
                }
            }
        }
    }

    /// `runtime` as a host's, which calls its own `name`.
    fn on_a_host(mut runtime: Runtime, name: &str) -> Runtime {
        runtime.driver.name = super::super::provisioner::SSH_HOSTS.into();
        runtime.driver.settings = Some(serde_json::json!({"ssh": "lab", "runtime": name}));
        runtime
    }

    /// Docker's and Podman's `describe` can take minutes and fail: nobody asks
    /// them for a registry, here or on a host, nor any other of this host's
    /// that did not answer before.
    #[test]
    fn docker_and_podman_are_never_asked_for_a_registry() {
        let folder = tempfile::tempdir().unwrap();
        let named = |name: &str| {
            let mut runtime = stand_in(folder.path(), "");
            runtime.driver.name = name.into();
            runtime
        };
        for runtime in [
            named("docker"),
            named("podman"),
            named("never-answered"),
            on_a_host(named("ssh"), "docker"),
            on_a_host(named("ssh"), "podman"),
        ] {
            assert_eq!(runtime.pulls().unwrap(), None, "{runtime:?}");
        }
        assert!(!folder.path().join("calls").exists(), "one was asked");
        // Another's on a host is, and no answer is no "it does not".
        on_a_host(named("ssh"), "other").pulls().unwrap_err();
        assert!(folder.path().join("calls").exists());
    }

    #[test]
    fn a_push_leaves_no_name_behind_and_is_made_once() {
        let folder = tempfile::tempdir().unwrap();
        let calls = || {
            let text = std::fs::read_to_string(folder.path().join("calls")).unwrap();
            text.lines()
                .map(|line| {
                    let call: serde_json::Value = serde_json::from_str(line).unwrap();
                    call["method"].as_str().unwrap().to_owned()
                })
                .collect::<Vec<_>>()
        };
        let reference = format!("{REPOSITORY}:once-0123456789ab");
        let push = |runtime: &Runtime| super::push(folder.path(), runtime, ID, &reference);
        let refusing = stand_in(folder.path(), "echo unauthorized >&2; exit 1");
        let error = push(&refusing).unwrap_err().to_string();
        assert!(
            error.contains("stand login registry.example:5000"),
            "{error}"
        );
        let whole = ["images", "image_tag", "push_command", "image_remove"];
        assert_eq!(calls(), whole);
        // What is pushed is that image, wherever its tag is by now.
        let text = std::fs::read_to_string(folder.path().join("calls")).unwrap();
        let tagged: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
        assert_eq!(tagged["params"]["source"], ID);
        // One that failed is tried again; one that went is not.
        let taking = stand_in(
            folder.path(),
            "echo https://a.example/up?sig=secret; exit 0",
        );
        push(&taking).unwrap();
        push(&taking).unwrap();
        assert_eq!(calls(), [whole, whole].concat());
    }

    /// A command starts over after each push, and one whose image is another
    /// each time ends.
    #[test]
    fn a_command_starts_over_after_a_push_and_not_for_ever() {
        let folder = tempfile::tempdir().unwrap();
        let runtime = stand_in(folder.path(), "exit 0");
        let needs = |name: &str| {
            anyhow::Error::new(NotPushed {
                runtime: runtime.clone(),
                id: ID.into(),
                reference: format!("{REPOSITORY}:{name}"),
                locks: folder.path().into(),
            })
        };
        let passes = std::cell::Cell::new(0);
        let made = starting_over(|pushes| {
            passes.set(passes.get() + 1);
            if pushes == 0 {
                return Err(needs("over-0").context("Making it"));
            }
            assert!(super::pushed(&format!("{REPOSITORY}:over-0")));
            Ok(pushes)
        });
        assert_eq!((made.unwrap(), passes.get()), (1, 2));
        let error = starting_over(|pushes| -> Result<()> {
            passes.set(passes.get() + 1);
            Err(needs(&format!("over-new-{pushes}")))
        });
        let error = error.unwrap_err().to_string();
        assert!(error.contains("nothing was changed"), "{error}");
        assert_eq!(passes.get(), 2 + PUSHES + 1);
        // Any other error is the command's own.
        let error = starting_over(|_| -> Result<()> { bail!("no such sandbox") });
        assert_eq!(error.unwrap_err().to_string(), "no such sandbox");
    }

    /// Only a host's runtime may pull: this one's says so, and nothing is made.
    #[test]
    fn this_hosts_own_runtime_that_pulls_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        super::super::provisioner::set_pulls("stand", "me:secret@registry.example/me");
        let mut settings = super::super::Settings {
            runtime: "stand".into(),
            ..Default::default()
        };
        settings.projects.insert(
            "groceries".into(),
            super::super::Project {
                repo: "/r".into(),
                ..Default::default()
            },
        );
        let context = super::super::cli::Sandboxes {
            runtime: stand_in(folder.path(), ""),
            state: folder.path().into(),
            instance: "abc".into(),
            built: folder.path().join("image.json"),
            settings,
        };
        let sandbox = context.sandbox("groceries").unwrap();
        let error = context.pulled(&sandbox).unwrap_err().to_string();
        assert!(error.starts_with("sandbox_unsupported: "), "{error}");
        assert!(
            error.contains("stand") && error.contains("[hosts]"),
            "{error}"
        );
        assert!(!error.contains("secret"), "{error}");
        assert!(!folder.path().join("calls").exists(), "it was asked again");
    }
}
