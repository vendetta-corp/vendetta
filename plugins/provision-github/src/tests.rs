//! Every call against a stand-in `gh`: what it is asked, on its command line
//! and on its stdin, and what its answers become.

use super::*;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use vendetta_provision::host::Enroll;

const URL: &str = "https://github.com/acme/shop.git";
const CODE: &str = "ABCDEFGHJKLMNPQRSTUV";
const API: &str = "repos/acme/shop";

/// Answers `METHOD PATH` with the file of that name, its first line the
/// status, the next one each time it is asked again (`NAME.2`), and 404 when
/// there is none; keeps each command line and each stdin.
const GH: &str = r#"#!/bin/sh
root=${0%/*}
printf '%s\n' "$*" >> "$root/argv"
env >> "$root/env"
case "$*" in *"--input -"*) cat >> "$root/stdin" ;; esac
[ ! -e "$root/fails" ] || { cat "$root/fails" >&2; exit "$(cat "$root/code")"; }
file="$root/$(printf '%s %s' "$6" "${7%%\?*}" | tr '/ ' '__')"
[ -e "$file" ] || { printf 'HTTP/2.0 404 Not Found\r\nA: b\r\n\r\n{"message":"Not Found"}'; exit 1; }
printf 'HTTP/2.0 %s X\r\nA: b\r\n\r\n' "$(head -n 1 "$file")"
tail -n +2 "$file"
[ ! -e "$file.2" ] || mv "$file.2" "$file"
"#;

struct Stand {
    root: tempfile::TempDir,
    github: GitHub,
}

impl Stand {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("gh");
        fs::write(&program, GH).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let github = GitHub {
            gh: Gh {
                program: Some(program),
            },
            kept: Kept {
                folder: root.path().join("state"),
            },
            look: Duration::from_millis(5),
        };
        Self { root, github }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    /// `asked` (`METHOD PATH`) is answered so from now on.
    fn answers(&self, asked: &str, status: u16, body: Value) {
        self.answer_in(&asked.replace(['/', ' '], "_"), status, body);
    }

    fn answer_in(&self, name: &str, status: u16, body: Value) {
        fs::write(self.file(name), format!("{status}\n{body}")).unwrap();
    }

    /// gh itself fails.
    fn fails(&self, code: i32, said: &str) {
        fs::write(self.file("code"), code.to_string()).unwrap();
        fs::write(self.file("fails"), said).unwrap();
    }

    /// One call, framed as the worker sends it.
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        let call = json!({"method": method, "params": params, "deadline_ms": 10_000});
        self.github.host(serde_json::from_value(call).unwrap())
    }

    fn hosts(&self) -> Result<Value> {
        let call = json!({"method": "hosts", "deadline_ms": 10_000});
        self.github.host(serde_json::from_value(call).unwrap())
    }

    fn started(&self, id: u64) {
        self.answers(
            &format!("GET {API}"),
            200,
            json!({"default_branch": "trunk", "full_name": "acme/shop"}),
        );
        let path = format!("POST {API}/actions/workflows/vendetta.yml/dispatches");
        self.answers(&path, 200, json!({"workflow_run_id": id}));
    }

    fn create(&self, name: &str) -> Result<Value> {
        self.call("create", json!({"spec": spec(name)}))
    }

    /// Why `url` cannot run; none when it can.
    fn reason(&self, url: &str) -> Option<String> {
        let answer = self.call("check", json!({"repositories": [url]})).unwrap();
        let support = &answer[url];
        assert_eq!(
            support["available"],
            support["reason"].is_null(),
            "{answer}"
        );
        support["reason"].as_str().map(str::to_owned)
    }
}

fn spec(name: &str) -> HostSpec {
    HostSpec {
        name: name.into(),
        repository: Some(URL.into()),
        version: Some("v1.2.3".into()),
        config: "[plugins.terminal-tmux]\n".into(),
        enroll: Enroll {
            url: "https://coordinator.example.ts.net".into(),
            code: CODE.into(),
            worker_name: name.into(),
            tags: vec![],
        },
        ..HostSpec::default()
    }
}

/// What GitHub says of a repository a run can start of.
fn ready() -> Value {
    json!({"isArchived": false, "viewerPermission": "WRITE",
        "defaultBranchRef": {"name": "trunk"}, "object": {"__typename": "Blob"}})
}

#[test]
fn it_makes_runs_and_no_sandboxes_or_vms() {
    let stand = Stand::new();
    let call = r#"{"method":"describe","deadline_ms":1000}"#;
    let described = stand
        .github
        .host(serde_json::from_str(call).unwrap())
        .unwrap();
    assert_eq!(described["kinds"], json!(["github"]));
    assert_eq!(described["run"]["name"], "GitHub run");
    assert_eq!(
        described["run"]["glyph"].as_str().unwrap().chars().count(),
        1
    );
    let svg = described["run"]["svg"].as_str().unwrap();
    assert!(svg.starts_with("<svg") && svg.len() < 8 << 10);
    let refused = stand.call("stop", json!({"name": "github-a"})).unwrap_err();
    assert!(refused.to_string().starts_with(NOT_SUPPORTED));
    assert_eq!(stand.read("argv"), "", "no network");
}

#[test]
fn a_run_is_started_with_its_spec_on_stdin_alone_and_kept_by_id() {
    let stand = Stand::new();
    stand.started(41);
    let page = "https://github.com/acme/shop/actions/runs/41";
    assert_eq!(stand.create("github-login").unwrap(), json!({"page": page}));
    let sent: Value = serde_json::from_str(&stand.read("stdin")).unwrap();
    assert_eq!(sent["ref"], "trunk");
    assert_eq!(sent["return_run_details"], true);
    assert_eq!(sent["inputs"]["name"], "github-login");
    let run: HostSpec = serde_json::from_str(sent["inputs"]["run"].as_str().unwrap()).unwrap();
    assert_eq!(run, spec("github-login"));
    for seen in ["argv", "env", "state/runs.json"] {
        assert!(
            !stand.read(seen).is_empty() && !stand.read(seen).contains(CODE),
            "{seen}"
        );
    }
    let mode = |name| fs::metadata(stand.file(name)).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode("state"), mode("state/runs.json")), (0o700, 0o600));
    assert_eq!(stand.github.kept.read().unwrap()["github-login"].id, 41);
}

#[test]
fn a_run_that_cannot_start_says_why_without_its_code() {
    let stand = Stand::new();
    stand.started(41);
    let path = format!("POST {API}/actions/workflows/vendetta.yml/dispatches");
    let said = format!("Unexpected inputs provided: {CODE}");
    stand.answers(&path, 422, json!({"message": said}));
    let error = format!("{:#}", stand.create("github-a").unwrap_err());
    assert!(
        error.contains("acme/shop: GitHub: Unexpected inputs") && !error.contains(CODE),
        "{error}"
    );
    assert_eq!(stand.hosts().unwrap(), json!({}));

    let asked = stand.read("argv");
    for url in [
        "http://127.0.0.1:8760",
        "http://localhost:8760",
        "https://[::1]",
    ] {
        let mut spec = spec("github-a");
        spec.enroll.url = url.into();
        let error = stand.call("create", json!({"spec": spec})).unwrap_err();
        assert!(
            error.to_string().contains("on this machine alone"),
            "{url}: {error}"
        );
    }
    assert_eq!(stand.read("argv"), asked, "nothing was asked for");
}

#[test]
fn runs_started_side_by_side_are_all_kept() {
    let stand = Stand::new();
    stand.started(7);
    std::thread::scope(|scope| {
        for name in ["github-a", "github-b", "github-c", "github-d"] {
            let stand = &stand;
            scope.spawn(move || stand.create(name).unwrap());
        }
    });
    assert_eq!(stand.github.kept.read().unwrap().len(), 4);
}

#[test]
fn a_listing_asks_once_per_repository_and_says_which_stopped() {
    let stand = Stand::new();
    for (name, id) in [("github-new", 1), ("github-on", 2), ("github-over", 3)] {
        stand.started(id);
        stand.create(name).unwrap();
    }
    let before = stand.read("argv").lines().count();
    let runs = json!({"workflow_runs": [
        {"id": 2, "status": "in_progress"}, {"id": 3, "status": "completed"},
        {"id": 9, "status": "completed"}]});
    let path = format!("GET {API}/actions/runs");
    stand.answers(&path, 200, runs);
    // One not listed yet has not ended.
    let listed = json!({"github-new": {"status": "running"}, "github-on": {"status": "running"},
        "github-over": {"status": "stopped"}});
    assert_eq!(stand.hosts().unwrap(), listed);
    assert_eq!(stand.read("argv").lines().count(), before + 1);

    // While GitHub does not answer, nothing is said of any.
    stand.answers(&path, 502, json!({}));
    stand.hosts().unwrap_err();
    stand.fails(
        1,
        "error connecting to api.github.com\ncheck your internet connection\n",
    );
    let error = stand.hosts().unwrap_err().to_string();
    assert_eq!(
        error,
        "GitHub did not answer: error connecting to api.github.com"
    );
    assert_eq!(stand.github.kept.read().unwrap().len(), 3);
}

#[test]
fn a_run_that_failed_says_what_its_job_told_first() {
    let stand = Stand::new();
    stand.started(41);
    stand.create("github-a").unwrap();
    let ended = |conclusion: &str| {
        let runs = json!({"workflow_runs": [
            {"id": 41, "status": "completed", "conclusion": conclusion}]});
        stand.answers(&format!("GET {API}/actions/runs"), 200, runs);
    };
    let plain = json!({"github-a": {"status": "stopped"}});
    ended("cancelled");
    let asked = stand.read("argv").lines().count();
    assert_eq!(stand.hosts().unwrap(), plain);
    assert_eq!(stand.read("argv").lines().count(), asked + 1);

    // GitHub does not say why: it is over all the same.
    ended("failure");
    assert_eq!(stand.hosts().unwrap(), plain);
    let jobs = json!({"jobs": [
        {"id": 8, "conclusion": "success"}, {"id": 9, "conclusion": "failure"}]});
    stand.answers(&format!("GET {API}/actions/runs/41/jobs"), 200, jobs);
    let told = |level: &str, message: &str| json!({"annotation_level": level, "message": message});
    let mut annotations = vec![
        told("failure", "Process completed with exit code 1."),
        told("warning", "Cache reservation failed"),
    ];
    let path = format!("GET {API}/check-runs/9/annotations");
    stand.answers(&path, 200, json!(annotations));
    assert_eq!(stand.hosts().unwrap(), plain);
    // As GitHub lists them: the newest first.
    let first = "fatal: Authentication failed for 'https://github.com/acme/shop/'";
    let next = "The process '/usr/bin/git' failed with exit code 128";
    annotations.extend([told("failure", next), told("failure", first)]);
    stand.answers(&path, 200, json!(annotations));
    let why = json!({"github-a": {"status": "stopped", "reason": first}});
    assert_eq!(stand.hosts().unwrap(), why);

    // Whoever waited for it has asked by then.
    let change = |runs: &mut Runs| {
        *runs.get_mut("github-a").unwrap().over.as_mut().unwrap() -= ASKED_WHY;
    };
    stand.github.kept.update(change).unwrap();
    assert_eq!(stand.hosts().unwrap(), plain);
}

#[test]
fn one_wrong_completed_ends_no_run_and_an_ended_one_is_not_kept_for_good() {
    let stand = Stand::new();
    stand.started(41);
    stand.create("github-a").unwrap();
    let says = |status: &str| {
        let runs = json!({"workflow_runs": [{"id": 41, "status": status}]});
        stand.answers(&format!("GET {API}/actions/runs"), 200, runs);
        stand.hosts().unwrap()["github-a"]["status"].clone()
    };
    let kept = || stand.github.kept.read().unwrap().remove("github-a");
    // It was first seen over so long ago.
    let seen = |ago: i64| {
        let change = |runs: &mut Runs| {
            *runs.get_mut("github-a").unwrap().over.as_mut().unwrap() -= ago;
        };
        stand.github.kept.update(change).unwrap();
    };
    let new = kept().unwrap();
    assert_eq!(says("completed"), "stopped");
    seen(OVER_KEPT);
    assert_eq!(says("in_progress"), "running");
    assert_eq!(kept().unwrap(), new);

    // `destroy` never comes: kept a while from when it was seen over again.
    assert_eq!(says("completed"), "stopped");
    seen(OVER_KEPT - 60);
    assert_eq!(says("completed"), "stopped");
    assert!(kept().is_some());
    seen(60);
    assert_eq!(says("completed"), "stopped");
    assert_eq!(kept(), None);
    assert_eq!(stand.hosts().unwrap(), json!({}));
}

#[test]
fn a_run_is_cancelled_by_its_id_and_waited_for() {
    let stand = Stand::new();
    stand.started(41);
    stand.create("github-a").unwrap();
    let run = format!("GET {API}/actions/runs/41");
    let file = run.replace(['/', ' '], "_");
    stand.answer_in(&file, 200, json!({"status": "in_progress"}));
    stand.answer_in(&format!("{file}.2"), 200, json!({"status": "in_progress"}));
    let cancel = format!("POST {API}/actions/runs/41/cancel");
    stand.answers(&cancel, 500, json!({"message": "Oops"}));
    let destroy = || stand.call("destroy", json!({"name": "github-a"}));
    destroy().unwrap_err();
    assert!(
        stand.github.kept.read().unwrap().contains_key("github-a"),
        "it is tried again"
    );

    // Still going as it is cancelled, then over.
    stand.answers(&cancel, 202, json!({}));
    let calls = stand.read("argv").lines().count();
    std::thread::scope(|scope| {
        let ending = scope.spawn(destroy);
        let deadline = Instant::now() + Duration::from_secs(5);
        while stand.read("argv").lines().count() < calls + 4 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(!ending.is_finished(), "it is waited for");
        let over = stand.file("over");
        fs::write(&over, format!("200\n{}", json!({"status": "completed"}))).unwrap();
        fs::rename(over, stand.file(&file)).unwrap();
        assert_eq!(ending.join().unwrap().unwrap(), Value::Null);
    });
    let asked = stand.read("argv");
    assert!(stand.github.kept.read().unwrap().is_empty());

    // Ended already, or never started: nothing is asked.
    destroy().unwrap();
    assert_eq!(stand.read("argv"), asked);
}

#[test]
fn a_cancel_github_took_and_dropped_is_sent_again() {
    let stand = Stand::new();
    stand.started(41);
    stand.create("github-a").unwrap();
    // The first is taken and does nothing, the next is refused, the third ends the run.
    let gh = r#"#!/bin/sh
root=${0%/*}
status=200 body='{"status":"queued"}'
case "$*" in
*/runs/41/cancel*)
  cat > /dev/null; echo >> "$root/cancels"; status=202 body='{}'
  [ "$(wc -l < "$root/cancels")" -ne 2 ] || status=500 ;;
*) [ "$(cat "$root/cancels" 2> /dev/null | wc -l)" -lt 3 ] || body='{"status":"completed"}' ;;
esac
printf 'HTTP/2.0 %s X\r\n\r\n%s' "$status" "$body"
"#;
    fs::write(stand.file("gh"), gh).unwrap();
    stand.call("destroy", json!({"name": "github-a"})).unwrap();
    assert_eq!(stand.read("cancels").lines().count(), 3);
    assert!(stand.github.kept.read().unwrap().is_empty());
}

#[test]
fn a_run_deleted_at_github_is_over_unless_its_repository_is_gone_too() {
    let stand = Stand::new();
    stand.started(41);
    stand.create("github-a").unwrap();
    let repository = stand.file(&format!("GET {API}").replace(['/', ' '], "_"));
    let hidden = stand.file("hidden");
    fs::rename(&repository, &hidden).unwrap();
    stand
        .call("destroy", json!({"name": "github-a"}))
        .unwrap_err();
    assert_eq!(
        stand.hosts().unwrap(),
        json!({"github-a": {"status": "running"}})
    );
    fs::rename(&hidden, &repository).unwrap();
    stand.call("destroy", json!({"name": "github-a"})).unwrap();
    assert_eq!(stand.hosts().unwrap(), json!({}));
}

#[test]
fn a_run_whose_repository_is_gone_is_over_once_no_job_can_go_on() {
    let stand = Stand::new();
    stand.started(41);
    stand.create("github-a").unwrap();
    let started = |ago: i64| {
        let created = chrono::Utc::now().timestamp() - ago;
        let change = |runs: &mut kept::Runs| runs.get_mut("github-a").unwrap().created = created;
        stand.github.kept.update(change).unwrap();
    };
    let destroy = || stand.call("destroy", json!({"name": "github-a"}));
    let running = json!({"github-a": {"status": "running"}});
    let repository = format!("GET {API}");
    let gone = || stand.answers(&repository, 404, json!({"message": "Not Found"}));
    gone();
    started(JOB_LONGEST - 60);
    destroy().unwrap_err();
    assert_eq!(stand.hosts().unwrap(), running);
    started(JOB_LONGEST + 60);
    stand.answers(&repository, 502, json!({}));
    destroy().unwrap_err();
    stand.hosts().unwrap_err();
    assert!(stand.github.kept.read().unwrap().contains_key("github-a"));
    gone();
    // The listing says so as ending it does.
    let stopped = json!({"github-a": {"status": "stopped"}});
    assert_eq!(stand.hosts().unwrap(), stopped);
    destroy().unwrap();
    assert!(stand.github.kept.read().unwrap().is_empty());
}

#[test]
fn a_renamed_repository_is_called_by_its_new_name() {
    let stand = Stand::new();
    let about = json!({"default_branch": "trunk", "full_name": "acme/store"});
    stand.answers(&format!("GET {API}"), 200, about);
    let path = "POST repos/acme/store/actions/workflows/vendetta.yml/dispatches";
    stand.answers(path, 200, json!({"workflow_run_id": 41}));
    stand.create("github-a").unwrap();
    assert!(stand.read("state/runs.json").contains("acme/store"));
}

#[test]
fn a_check_says_for_each_repository_why_no_run_can_start() {
    let stand = Stand::new();
    let about = |changed: Value| {
        let mut about = ready();
        about
            .as_object_mut()
            .unwrap()
            .extend(changed.as_object().unwrap().clone());
        let data = json!({"data": {"r0": about}});
        stand.answers("POST graphql", 200, data);
    };
    let workflow = format!("GET {API}/actions/workflows/vendetta.yml");
    stand.answers(&workflow, 200, json!({"state": "active"}));
    about(json!({}));
    assert_eq!(stand.reason(URL), None);

    let says = |words: &str| {
        let reason = stand.reason(URL).unwrap();
        assert!(reason.contains(words) && reason.len() <= 300, "{reason}");
    };
    about(json!({"object": null}));
    says("no .github/workflows/vendetta.yml on its default branch, trunk");
    about(json!({"viewerPermission": "READ"}));
    says("takes write access");
    about(json!({"isArchived": true}));
    says("acme/shop is archived");
    about(json!({}));
    stand.answers(&workflow, 200, json!({"state": "disabled_manually"}));
    says("vendetta.yml is switched off");
    stand.answers(&workflow, 404, json!({"message": "Not Found"}));
    says("Actions may be switched off there");
    stand.answers("POST graphql", 401, json!({"message": "Bad credentials"}));
    says("run `gh auth login`");
    stand.fails(
        4,
        "To get started with GitHub CLI, please run:  gh auth login\n",
    );
    says("gh is not logged in on this worker");
}

#[test]
fn a_check_answers_for_each_by_itself_and_leaves_out_other_services() {
    let mut stand = Stand::new();
    let data = json!({"data": {"r0": ready(), "r1": null},
        "errors": [{"type": "NOT_FOUND", "path": ["r1"], "message": "Could not resolve"}]});
    stand.answers("POST graphql", 200, data);
    let workflow = format!("GET {API}/actions/workflows/vendetta.yml");
    stand.answers(&workflow, 200, json!({"state": "active"}));
    let ssh = "git@github.com:acme/shop";
    let gone = "https://github.com/zed/gone";
    let urls = json!({"repositories": [URL, ssh, gone, "https://gitlab.com/acme/shop.git"]});
    let answer = stand.call("check", urls.clone()).unwrap();
    assert_eq!(answer[URL], json!({"available": true}));
    assert_eq!(answer[ssh], json!({"available": true}));
    assert_eq!(answer[gone]["available"], false);
    assert_eq!(answer.as_object().unwrap().len(), 3);
    let asked = stand.read("argv");
    assert_eq!(
        asked
            .lines()
            .filter(|line| line.contains("graphql"))
            .count(),
        1
    );

    stand.github.gh.program = Some(stand.file("nothing"));
    let answer = stand.call("check", urls).unwrap();
    assert_eq!(
        answer.as_object().unwrap().len(),
        3,
        "each says it, and none is an error"
    );
}

#[test]
fn a_repository_is_read_as_origin_writes_it() {
    for url in [
        "https://github.com/acme/shop",
        "https://github.com/acme/shop.git",
        "https://me@GitHub.com/acme/shop/",
        "git@github.com:acme/shop.git",
        "ssh://git@github.com/acme/shop.git",
        "ssh://git@ssh.github.com:443/acme/shop.git",
    ] {
        assert_eq!(
            Repository::parse(url).unwrap().to_string(),
            "acme/shop",
            "{url}"
        );
    }
    for url in [
        "https://github.com.example.com/acme/shop",
        "https://example.com/github.com/acme",
        "git@gitlab.com:acme/shop.git",
        "https://github.com/acme",
        "https://github.com/acme/shop/../../user",
        "/srv/git/shop.git",
        "",
    ] {
        assert_eq!(Repository::parse(url), None, "{url}");
    }
}
