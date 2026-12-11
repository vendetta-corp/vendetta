//! Jobs, the People overview, and a connect burst through the whole plugin
//! against the sandbox stand-in worker with people, shares, and one
//! `people_add` job just started on the admin's own sandbox.

use super::plugin::*;
use super::sandbox::*;
use super::*;

const STEPS: [&str; 4] = ["user", "home", "worker", "endpoint"];
/// What a worker busy enough that a connect burst overlaps answers slowly.
const SLOW: [&str; 10] = [
    "people",
    "people_overview",
    "shares",
    "jobs",
    "sandbox_projects",
    "list_projects",
    "launch_options",
    "list_history",
    "scheduler_status",
    "project_files",
];
/// What the web client and the app ask as they connect, and the admin's devices more.
const BURST: [(&str, &str); 14] = [
    ("agents", "history"),
    ("agents", "projects"),
    ("agents", "options"),
    ("agents", "project_files"),
    ("people", "list"),
    ("people", "overview"),
    ("shares", "list"),
    ("jobs", "list"),
    ("projects", "list"),
    ("schedule", "list"),
    ("agents", "history"),
    ("projects", "list"),
    ("jobs", "list"),
    ("people", "list"),
];

struct Jobs {
    /// Answering [`SLOW`] slowly: through the connect burst.
    slow: bool,
    job: Value,
    broken: Option<Value>,
    line: String,
}

fn answer(jobs: &Mutex<Jobs>, method: &str) -> Option<Reply> {
    if SLOW.contains(&method) && jobs.lock().unwrap().slow {
        // sleep-ok: the stand-in worker answers slowly, so the burst overlaps
        thread::sleep(Duration::from_millis(50));
    }
    let jobs = jobs.lock().unwrap();
    Some(Reply::Ok(match method {
        "list_projects" => json!({"projects": []}),
        "launch_options" => json!({"default_provider": "claude", "ephemeral_after_ms": 1_800_000,
                                   "providers": []}),
        "sandbox_projects" => json!({"projects": [{"name": "groceries", "state": "running",
            "repo": "/home/x/projects/groceries", "origin": "new", "image_current": true,
            "memory": "1g", "agents": 0}]}),
        "scheduler_status" => json!({"running": true, "schedules": []}),
        "people_overview" => json!({
            "me": {"name": "georgi", "display_name": "Georgi", "admin": true, "line": "",
                   "projects": []},
            "everyone": {"sharing": [], "line": jobs.line}, "people": [], "projects": {},
            "available": {"claude": true, "git": true, "voice": true, "skills": true,
                          "passwords": false},
            "jobs": []}),
        "project_files" => json!({"files": []}),
        "people" => json!({"me": {"name": "georgi", "display_name": "Georgi", "admin": true},
                           "people": []}),
        "shares" => json!({"given": [], "received": []}),
        "jobs" => {
            let mut listed = vec![jobs.job.clone()];
            listed.extend(jobs.broken.clone());
            json!({ "jobs": listed })
        }
        _ => return None,
    }))
}

/// A connect burst of reads, more than run at once against a slow worker,
/// all get their replies; a job with no person or step yet is listed and
/// followed through its steps to done; a sharing event pushes the People
/// overview, never twice the same; a sandbox's change reaches devices; and a
/// job the app cannot read leaves the rest.
#[test]
fn jobs_and_the_people_overview_reach_devices_as_the_worker_changes_them() {
    let jobs = Arc::new(Mutex::new(Jobs {
        slow: true,
        job: json!({"id": "job-1", "kind": "people_add", "person": null, "target": "mira",
                    "step": null, "steps": STEPS, "state": "running",
                    "started_ms": 1_700_000_000_000_i64}),
        broken: None,
        line: String::new(),
    }));
    let served = jobs.clone();
    let (plugin, worker) = sandbox_plugin(
        Arc::new(Mutex::new(Sandbox::default())),
        move |_, method, _| answer(&served, method),
        None,
    );
    let (mut socket, _, _) = pair(&plugin.fixture);
    let mut seen = Vec::new();

    for (index, (kind, action)) in BURST.iter().enumerate() {
        write(
            &mut socket,
            json!({"type": kind, "request": format!("burst-{index}"), "action": action}),
        );
    }
    let mut replies = HashMap::new();
    while replies.len() < BURST.len() {
        let reply = socket.until(&mut seen, "the connect burst's replies", |f| {
            [&f["request"], &f["id"]]
                .iter()
                .any(|id| id.as_str().is_some_and(|id| id.starts_with("burst-")))
        });
        let id = if reply["type"] == "error" {
            &reply["id"]
        } else {
            &reply["request"]
        };
        replies.insert(id.as_str().unwrap().to_owned(), reply);
    }
    for (id, reply) in &replies {
        assert!(
            reply["type"] != "error" && reply["ok"] == true,
            "{id}: {reply}"
        );
    }
    jobs.lock().unwrap().slow = false;
    let index = |wanted| BURST.iter().position(|pair| *pair == wanted).unwrap();
    assert_eq!(
        replies[&format!("burst-{}", index(("projects", "list")))]["value"]["projects"][0]["name"],
        "groceries"
    );
    assert_eq!(
        replies[&format!("burst-{}", index(("jobs", "list")))]["value"]["jobs"][0]["id"],
        "job-1"
    );

    write(
        &mut socket,
        json!({"type": "jobs", "request": "j", "action": "list"}),
    );
    let listed = socket.until(&mut seen, "the jobs", |f| f["request"] == "j");
    assert!(
        listed["type"] == "jobs_result" && listed["ok"] == true,
        "{listed}"
    );
    let job = &listed["value"]["jobs"][0];
    assert_eq!(
        (&job["id"], &job["kind"]),
        (&json!("job-1"), &json!("people_add"))
    );
    assert!(
        job.get("person").is_none() && job.get("step").is_none(),
        "{job}"
    );

    // The sharing store changed: the overview comes again, and an unchanged
    // one does not: the next it gets is the next change's.
    jobs.lock().unwrap().line = "writing-plans".into();
    worker.emit("sharing");
    let pushed = socket.until(&mut seen, "the overview", |f| {
        f["type"] == "people_overview" && f["value"]["everyone"]["line"] == "writing-plans"
    });
    assert_eq!(pushed["value"]["me"]["name"], "georgi");
    worker.emit("sharing");
    jobs.lock().unwrap().line = "reviewing".into();
    worker.emit("sharing");
    let next = socket.until(&mut seen, "the next overview", |f| {
        f["type"] == "people_overview"
    });
    assert_eq!(
        next["value"]["everyone"]["line"], "reviewing",
        "the same overview came again"
    );

    let event = |socket: &mut Client, seen: &mut Vec<Value>, matches: &dyn Fn(&Value) -> bool| {
        socket.until(seen, "a jobs event", |f| {
            f["type"] == "jobs" && matches(&f["jobs"])
        })["jobs"]
            .clone()
    };
    for step in STEPS {
        jobs.lock().unwrap().job["step"] = json!(step);
        worker.emit("jobs");
        event(&mut socket, &mut seen, &|jobs| jobs[0]["step"] == step);
    }
    {
        let job = &mut jobs.lock().unwrap().job;
        job["state"] = json!("done");
        job["ended_ms"] = json!(1_700_000_060_000_i64);
        job["result"] = json!({"web_url": "http://127.0.0.1:1/"});
    }
    worker.emit("jobs");
    let done = event(&mut socket, &mut seen, &|jobs| jobs[0]["state"] == "done");
    assert!(
        done[0].get("person").is_none() && done[0]["step"] == "endpoint",
        "{done}"
    );

    // A sandbox changing state, as a recreated one comes back: devices hear it.
    worker.emit("sandboxes");
    socket.until(&mut seen, "the sandboxes event", |f| {
        f["type"] == "sandboxes"
    });

    {
        let mut jobs = jobs.lock().unwrap();
        jobs.broken = Some(json!({"id": "job-2", "kind": "not_a_kind", "target": "x",
                                  "steps": [], "state": "running", "started_ms": 0}));
        jobs.job["target"] = json!("mira2");
    }
    worker.emit("jobs");
    let kept = event(&mut socket, &mut seen, &|jobs| jobs[0]["target"] == "mira2");
    assert_eq!(kept.as_array().unwrap().len(), 1, "{kept}");
    assert_eq!(kept[0]["id"], "job-1");
}

use std::collections::HashMap;
