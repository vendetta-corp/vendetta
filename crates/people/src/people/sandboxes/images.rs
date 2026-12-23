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
    path::Path,
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long pushing the image may take, and waiting for another push: all of
/// it goes up the first time.
const PUSH_TIME: Duration = Duration::from_secs(30 * 60);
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

    /// Whether the runtime has it, or knows where to get it.
    pub(crate) fn there(&self) -> bool {
        self.id.is_some()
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

vendetta_instance::instance_local! {
    /// What this process pushed: an update of many sandboxes pushes once.
    static PUSHED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
}

/// Pushes the image `tag` here as `reference`, unless this process did. The
/// registry takes only the layers it lacks, so an image that is there already
/// costs seconds, and one its registry deleted comes back.
pub(crate) fn push(state: &Path, local: &Runtime, tag: &str, reference: &str) -> Result<()> {
    if PUSHED
        .lock()
        .unwrap()
        .get_or_insert_default()
        .contains(reference)
    {
        return Ok(());
    }
    let (repository, _) = reference.rsplit_once(':').context("No tag to push")?;
    let _pushing = pushing(state)?;
    untag_left(local, repository);
    println!("Pushing the image {tag} to {repository}: the first time takes minutes");
    local.image_tag(tag, reference)?;
    let ended = local.push_command(reference).and_then(|command| {
        ssh_hosts::run_told(
            command,
            Stdio::null(),
            Stdio::inherit(),
            PUSH_TIME,
            "Pushing the image",
        )
    });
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

/// One push at a time: each takes the name it pushed under off again.
fn pushing(state: &Path) -> Result<File> {
    let folder = super::projects::directory(state)?;
    let end = Instant::now() + PUSH_TIME;
    let mut told = false;
    loop {
        // No sandbox's lock has this name.
        if let Some(lock) = vendetta_protocol_rt::lock_state_file(&folder, ".image.pushing")? {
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
            .is_some_and(|(name, tag)| name == repository && tag.ends_with(&end))
    })
}

/// Why a push to `repository` failed and what to do about it, from what
/// `runtime` said: the error codes of registries, as both runtimes pass them on.
fn refused(said: &str, runtime: &str, repository: &str) -> String {
    let last = said
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no error output");
    let last = last.strip_prefix("Error: ").unwrap_or(last);
    let host = repository.split('/').next().unwrap_or(repository);
    // Docker's words for any refusal: they tell the one from the other no more than "denied".
    let lower = said
        .to_ascii_lowercase()
        .replace("repository does not exist or may require authorization", "");
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let advice = if says(&[
        "no space left",
        "quota",
        "insufficient storage",
        "insufficient_storage",
    ]) {
        "there is no space left, here or in the registry: free some, or delete old images there"
            .to_owned()
    } else if says(&[
        "name unknown",
        "name_unknown",
        "repository name not known",
        "repository not found",
        "repository does not exist",
    ]) || (says(&["project"]) && says(&["not found"]))
    {
        format!("{host} has no such repository: create it there, or give the host another")
    } else if says(&[
        "unauthorized",
        "authentication required",
        "no basic auth",
        "401",
    ]) {
        format!(
            "{runtime} is not signed in to {host} here: run {runtime} login {host}, then try again"
        )
    } else if says(&["denied", "forbidden", "403"]) {
        format!(
            "{runtime}'s login to {host} may not push there, or there is none: run {runtime} \
             login {host} with one that may, and check that the repository exists"
        )
    } else {
        return last.to_owned();
    };
    format!("{advice} ({last})")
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
        assert!(!absent.there() && !absent.runs("") && !absent.runs(ID));
        let pulled = named(&built, Via::Registry(REPOSITORY));
        let reference = format!("{REPOSITORY}:1.2.3-abc-token-0123456789ab");
        assert_eq!(pulled.run, reference);
        assert!(pulled.there() && pulled.runs(&reference) && !pulled.runs(ID));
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
        assert!(!known(&sandbox, Some(&copies)).unwrap().there());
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
        let other = "Error: dial tcp 10.0.0.1:443: connect: connection refused\n";
        assert_eq!(
            refused(other, "podman", REPOSITORY),
            "dial tcp 10.0.0.1:443: connect: connection refused"
        );
        assert_eq!(refused(" \n", "podman", REPOSITORY), "no error output");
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
            let runtime = stand_in_at(program);
            match runtime.pulls() {
                Ok(repository) => assert!(good && repository.as_deref() == Some(said), "{said}"),
                Err(error) => {
                    let error = format!("{error:#}");
                    assert!(
                        !good && error.contains("without a tag or a login"),
                        "{error}"
                    );
                    assert!(!error.contains("secret"), "{error}");
                }
            }
        }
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
        let push = |runtime: &Runtime| super::push(folder.path(), runtime, "vs:1", &reference);
        let refusing = stand_in(folder.path(), "echo unauthorized >&2; exit 1");
        let error = push(&refusing).unwrap_err().to_string();
        assert!(
            error.contains("stand login registry.example:5000"),
            "{error}"
        );
        let whole = ["images", "image_tag", "push_command", "image_remove"];
        assert_eq!(calls(), whole);
        // One that failed is tried again; one that went is not.
        let taking = stand_in(folder.path(), "exit 0");
        push(&taking).unwrap();
        push(&taking).unwrap();
        assert_eq!(calls(), [whole, whole].concat());
    }
}
