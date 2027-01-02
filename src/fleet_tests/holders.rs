//! The proxies served by a computer for the fleet (docs/dev/coordinator-proxies.md),
//! end to end with the git proxy's: this process's workers, one of which holds
//! its grant by its plugin's lease, and the coordinator between them.

use super::*;
use std::os::unix::net::{UnixListener, UnixStream};

const GIT: &str = "git-proxy";
/// A worker set to serve git: its proxy says nothing, so the test says for it.
const SERVES: &str = "[plugins.git-proxy]\ncommand = [\"/bin/sh\", \"-c\", \"exec cat >/dev/null\"]\n\
     [plugins.git-proxy.hosts.\"git.example.dev\"]\ntoken = [\"true\"]\n";

fn git_epoch(worker: &Worker) -> Option<u64> {
    worker.0.run(|| crate::worker::leases::epoch(GIT))
}

/// Whether `worker` is told git's holder is not linked.
fn away(worker: &Worker) -> bool {
    let away = worker.status()["proxies"]["away"].clone();
    away.as_array()
        .is_some_and(|away| away.iter().any(|one| one == GIT))
}

/// What `holder`'s proxy would do: asks for the fleet's targets, binds a
/// socket in the folder of `worker`'s host, and reports.
fn serve(holder: &Worker, worker: &str) -> UnixListener {
    let target = format!("worker:{worker}");
    let dir = wait(
        || format!("{worker}'s host is no target of the holder's"),
        || {
            let targets = holder
                .0
                .run(|| crate::worker::proxies::holder::targets(GIT));
            let found = targets.iter().find(|one| one["id"] == target.as_str())?;
            Some(PathBuf::from(found["dir"].as_str()?))
        },
    );
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("git.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let report = json!({"source": {"hosts": []}, "targets": []});
    holder
        .0
        .run(|| crate::worker::proxies::holder::report(GIT, report))
        .unwrap();
    listener
}

/// A connection to `worker`'s git socket, and the other end `served` accepts.
fn open(worker: &Worker, served: &UnixListener) -> (UnixStream, UnixStream) {
    let socket = worker.state().join("coordinator/proxies/git.sock");
    wait(
        || format!("it has no {}", socket.display()),
        || socket.exists().then_some(()),
    );
    let asks = UnixStream::connect(&socket).unwrap();
    asks.set_read_timeout(Some(WAIT)).unwrap();
    let (answers, _) = served.accept().unwrap();
    answers.set_read_timeout(Some(WAIT)).unwrap();
    (asks, answers)
}

fn says(from: &mut UnixStream, to: &mut UnixStream, text: &[u8]) {
    from.write_all(text).unwrap();
    let mut heard = vec![0; text.len()];
    to.read_exact(&mut heard).unwrap();
    assert_eq!(heard, text);
}

#[test]
fn a_git_proxy_with_no_hosts_is_never_granted() {
    timers(&[("COORDINATOR_POLL", "200"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    // The logins' grant tells that grants are given by now.
    let worker = Worker::start(
        "w",
        "[plugins.git-proxy]\ncommand = [\"/bin/cat\"]\n\
         [plugins.shared-logins]\ncommand = [\"/bin/cat\"]\n",
    );
    worker.join(&coordinator, "w");
    let git = wait(
        || format!("said {}", worker.owner("plugin_runs", json!({}))),
        || {
            let runs = worker.owner("plugin_runs", json!({}));
            let job = |plugin: &str| {
                let jobs = runs["jobs"].as_array()?;
                jobs.iter().find(|job| job["plugin"] == plugin).cloned()
            };
            job("shared-logins")?.get("runs_on")?;
            job(GIT)
        },
    );
    assert_eq!(git.get("runs_on"), None, "{git}");
    assert_eq!(git["cannot"][0]["why"], "it needs hosts", "{git}");
    assert_eq!(git_epoch(&worker), None);
}

#[test]
fn a_connection_is_served_by_the_holders_proxy_and_outlasts_the_links() {
    timers(&[("COORDINATOR_POLL", "200"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    let holder = Worker::start("holder", SERVES);
    holder.join(&coordinator, "holder");
    wait(|| "no git grant".into(), || git_epoch(&holder));
    let worker = Worker::start("w", "");
    let id = worker.join(&coordinator, "w");
    let served = serve(&holder, &id);

    let (mut asks, mut answers) = open(&worker, &served);
    says(&mut asks, &mut answers, b"question");
    says(&mut answers, &mut asks, b"first,");

    // The coordinator is gone for a moment, and both links with it.
    coordinator.cut();
    wait(
        || "still linked".into(),
        || (worker.status()["state"] != "linked").then_some(()),
    );
    answers.write_all(b"second").unwrap();
    coordinator.restore();
    let mut rest = [0; 6];
    asks.read_exact(&mut rest).unwrap();
    assert_eq!(&rest, b"second");
    says(&mut asks, &mut answers, b"and on");
}

#[test]
fn only_the_holder_at_its_epoch_is_answered() {
    timers(&[("COORDINATOR_POLL", "200"), ("LEASE_TTL", "500")]);
    let coordinator = Coordinator::start("");
    let holder = holder(
        &coordinator,
        "h",
        &["git.example.dev"],
        Arc::new(|_, _| None),
    );
    let other = StandIn::join(&coordinator, "x");
    let other = other.link(&coordinator, refuse_all());
    let targets = |epoch: u64| json!({"method": "git_targets", "epoch": epoch, "hosts": []});
    for (linked, epoch) in [(&*holder.linked, holder.git + 1), (&other, holder.git)] {
        let error = linked.call("fleet_proxy", targets(epoch)).unwrap_err();
        assert!(format!("{error:#}").contains("lease_stale"), "{error:#}");
    }
    let report = json!({"method": "git_report", "epoch": holder.git,
        "params": {"source": {}, "targets": []}});
    assert!(other.call("fleet_proxy", report).is_err());
    let none = json!({"method": "list_agents", "epoch": holder.git});
    assert!(holder.linked.call("fleet_proxy", none).is_err());
    assert!(
        holder
            .linked
            .call("fleet_proxy", targets(holder.git))
            .is_ok()
    );
    assert!(!holder.standin.id.is_empty() && holder.claude > 0);
}

#[test]
fn a_holder_gone_is_said_away_and_another_takes_over_at_a_higher_epoch() {
    timers(&[("COORDINATOR_POLL", "200"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    let first = holder(
        &coordinator,
        "first",
        &["git.example.dev"],
        Arc::new(|_, _| None),
    );
    let worker = Worker::start("w", "");
    let id = worker.join(&coordinator, "w");
    wait(
        || format!("git is not offered: {}", worker.status()),
        || (worker.status()["proxies"]["git"][0] == "git.example.dev").then_some(()),
    );
    first.linked.close();
    wait(
        || format!("not away: {}", worker.status()),
        || away(&worker).then_some(()),
    );

    let second = Worker::start("second", SERVES);
    second.join(&coordinator, "second");
    let next = wait(|| "not taken over".into(), || git_epoch(&second));
    assert!(next > first.git, "{next} after {}", first.git);
    let served = serve(&second, &id);
    wait(
        || format!("still away: {}", worker.status()),
        || (!away(&worker)).then_some(()),
    );
    let (mut asks, mut answers) = open(&worker, &served);
    says(&mut asks, &mut answers, b"question");
}

#[test]
fn a_worker_too_old_to_know_of_a_holder_away_is_not_told() {
    use vendetta_protocol::rpc::coordinator::{HOLDERS_PROTOCOL, LINK_PROTOCOL};
    timers(&[("COORDINATOR_POLL", "200"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    let holder = holder(
        &coordinator,
        "h",
        &["git.example.dev"],
        Arc::new(|_, _| None),
    );
    holder.linked.close();
    let asks = StandIn::join(&coordinator, "x");
    let told = |protocol| match asks.welcome(&coordinator, protocol) {
        Own::Welcome { proxies, .. } => proxies,
        other => panic!("no welcome: {other:?}"),
    };
    wait(
        || format!("the holder is not away: {:?}", told(LINK_PROTOCOL)),
        || (!told(LINK_PROTOCOL).away.is_empty()).then_some(()),
    );
    let old = told(HOLDERS_PROTOCOL - 1);
    assert_eq!(
        serde_json::to_value(&old).unwrap().get("away"),
        None,
        "{old:?}"
    );
    assert_eq!(old.git, ["git.example.dev"]);
}

/// A real worker answers the coordinator's question about its targets for the
/// computer that lends the logins.
#[test]
fn the_logins_holder_is_told_of_a_workers_targets() {
    timers(&[("COORDINATOR_POLL", "200"), ("LEASE_TTL", "1000")]);
    let coordinator = Coordinator::start("");
    let holder = Worker::start(
        "holder",
        "[plugins.shared-logins]\ncommand = [\"/bin/sh\", \"-c\", \"exec cat >/dev/null\"]\n",
    );
    holder.join(&coordinator, "holder");
    let epoch = || {
        holder
            .0
            .run(|| crate::worker::leases::epoch("shared-logins"))
    };
    wait(|| "no logins grant".into(), epoch);
    let worker = Worker::start("w", "[claude]\nlogin = \"coordinator\"\n");
    let target = format!("worker:{}", worker.join(&coordinator, "w"));
    wait(
        || format!("{target} is no target of the holder's"),
        || {
            let targets = holder
                .0
                .run(|| crate::worker::proxies::holder::targets("shared-logins"));
            targets
                .iter()
                .any(|one| one["id"] == target.as_str())
                .then_some(())
        },
    );
}
