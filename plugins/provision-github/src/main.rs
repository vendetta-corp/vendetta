//! `vendetta-provision-github`: agents on GitHub Actions runners
//! (docs/hosts.md, "GitHub Actions"; docs/plugin-authoring.md, "Runs"). A run
//! is one of the project's workflow `vendetta.yml`, started, listed, and
//! cancelled through this user's own `gh`: no login is kept here. The action
//! in `integrations/github-action` is what runs on the machine.

mod check;
mod gh;
mod kept;
mod repository;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, anyhow, bail, ensure};
use gh::Gh;
use kept::{JOB_LONGEST, Kept, OVER_KEPT, Run, Runs};
use repository::Repository;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use vendetta_provision::{
    Call, Provisioner,
    host::{Created, HostCall, HostDescription, HostRequest, HostSpec, NOT_SUPPORTED, RunShown},
};

/// The project's workflow, on its default branch.
const WORKFLOW: &str = "vendetta.yml";
/// GitHub's mark, by Simple Icons (CC0).
const SVG: &str = include_str!("github.svg");

/// How long after a run was first seen over it is asked why, in seconds: who
/// waits for its worker looks more often.
const ASKED_WHY: i64 = 60;

struct GitHub {
    gh: Gh,
    kept: Kept,
    /// Between two looks at a run being cancelled.
    look: Duration,
}

fn main() {
    vendetta_provision::run(&GitHub {
        gh: Gh::default(),
        kept: Kept::default(),
        look: Duration::from_secs(3),
    })
}

impl Provisioner for GitHub {
    fn call(&self, call: Call) -> Result<Value> {
        bail!(
            "{NOT_SUPPORTED}: GitHub makes no sandboxes: {}",
            call.request.method()
        )
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        let until = Instant::now() + call.deadline();
        Ok(match call.request {
            HostRequest::Describe => json!(describe()),
            HostRequest::Check { repositories } => {
                json!(check::check(&self.gh, repositories, until))
            }
            HostRequest::Hosts => self.hosts(until)?,
            HostRequest::Create { spec } => {
                json!(self.create(&spec, until)?)
            }
            HostRequest::Destroy { name } => {
                self.destroy(&name, until)?;
                Value::Null
            }
            other => bail!("{NOT_SUPPORTED}: a GitHub run has no {}", other.method()),
        })
    }
}

fn describe() -> HostDescription {
    HostDescription {
        kinds: vec!["github".into()],
        support: Default::default(),
        run: Some(RunShown {
            name: "GitHub run".into(),
            glyph: "\u{f09b}".into(),
            svg: SVG.trim_end().into(),
        }),
        max_cpus: 0,
        max_memory: 0,
        budget: Default::default(),
    }
}

impl GitHub {
    /// Starts the project's workflow with `spec` and keeps the run's ID; the run's page.
    fn create(&self, spec: &HostSpec, until: Instant) -> Result<Created> {
        let url = spec.repository.as_deref().unwrap_or_default();
        let repository =
            Repository::parse(url).with_context(|| format!("{url} is no repository on GitHub"))?;
        ensure!(
            !repository::is_loopback(&spec.enroll.url),
            "A GitHub runner cannot reach this worker's [coordinator] url, which is on this \
             machine alone: give the coordinator an address on your tailnet"
        );
        let about = self.gh.get(&repository.api(), until)?.ok()?;
        // Its name now: GitHub redirects a renamed one's old name, which a POST may not follow.
        let repository = about["full_name"]
            .as_str()
            .and_then(Repository::named)
            .context("No name")?;
        let api = repository.api();
        let branch = about["default_branch"].as_str().context("No branch")?;
        // On stdin, never a command line: `run` holds the code.
        let body = json!({
            "ref": branch,
            "inputs": {"name": spec.name, "run": serde_json::to_string(spec)?},
            "return_run_details": true,
        });
        let path = format!("{api}/actions/workflows/{WORKFLOW}/dispatches");
        let started = self
            .gh
            .post(&path, &body, until)
            .and_then(gh::Answer::ok)
            .map_err(|error| {
                let said = format!("{error:#}").replace(&spec.enroll.code, "CODE");
                anyhow!("Starting {WORKFLOW} in {repository}: {said}")
            })?;
        let id = started["workflow_run_id"]
            .as_u64()
            .with_context(|| format!("GitHub did not say which run of {repository} it started"))?;
        let page = format!("https://github.com/{repository}/actions/runs/{id}");
        self.kept.update(|runs| {
            let run = Run {
                repository,
                id,
                created: chrono::Utc::now().timestamp(),
                over: None,
            };
            runs.insert(spec.name.clone(), run);
        })?;
        Ok(Created { page: Some(page) })
    }

    /// The runs kept here, one request per repository. One that ended is
    /// `stopped`, and kept for [`OVER_KEPT`]: GitHub is asked again, since one
    /// wrong answer must not end a run. One GitHub does not list may be too
    /// new for its list: it is not taken for ended.
    fn hosts(&self, until: Instant) -> Result<Value> {
        let runs = self.kept.read()?;
        let mut since: BTreeMap<&Repository, i64> = BTreeMap::new();
        for run in runs.values() {
            let oldest = since.entry(&run.repository).or_insert(run.created);
            *oldest = run.created.min(*oldest);
        }
        let asked: Vec<_> = since.into_iter().collect();
        let answers = gh::at_once(&asked, |(repository, since)| {
            self.ended(repository, *since, &runs, until)
        });
        let mut ended = BTreeMap::new();
        for answer in answers {
            ended.extend(answer?);
        }
        let now = chrono::Utc::now().timestamp();
        let failed: Vec<&Run> = runs
            .values()
            .filter(|run| ended.get(&run.id) == Some(&true))
            .filter(|run| run.over.is_none_or(|since| now - since < ASKED_WHY))
            .collect();
        // The listing itself never waits for a reason in vain.
        let soon = Instant::now() + until.saturating_duration_since(Instant::now()) / 2;
        let reasons: BTreeMap<u64, String> =
            gh::at_once(&failed, |run| Some((run.id, self.why(run, soon)?)))
                .into_iter()
                .flatten()
                .collect();
        if runs
            .values()
            .any(|run| run.over.is_some() || ended.contains_key(&run.id))
        {
            self.kept.update(|kept| {
                kept.retain(|name, run| {
                    // One started since was not asked about.
                    if runs.get(name).is_none_or(|asked| asked.id != run.id) {
                        return true;
                    }
                    run.over = ended.contains_key(&run.id).then(|| run.over.unwrap_or(now));
                    run.over.is_none_or(|since| now - since < OVER_KEPT)
                });
            })?;
        }
        let listed = runs.iter().map(|(name, run)| {
            let over = ended.contains_key(&run.id);
            let status = if over { "stopped" } else { "running" };
            let mut info = json!({"status": status});
            if let Some(reason) = reasons.get(&run.id) {
                info["reason"] = json!(reason);
            }
            (name.clone(), info)
        });
        Ok(listed.collect::<serde_json::Map<_, _>>().into())
    }

    /// Why `run`, which failed, did: the first error its job told of itself.
    /// None when GitHub does not say.
    fn why(&self, run: &Run, until: Instant) -> Option<String> {
        let ask = |path: &str| self.gh.get(path, until).and_then(gh::Answer::ok).ok();
        let jobs = ask(&format!("{}/jobs", run.api()))?;
        let mut jobs = jobs["jobs"].as_array()?.iter();
        let job = jobs.find(|job| job["conclusion"] == "failure")?["id"].as_u64()?;
        let api = run.repository.api();
        let told = ask(&format!("{api}/check-runs/{job}/annotations?per_page=100"))?;
        // GitHub lists the newest first.
        let mut errors = told
            .as_array()?
            .iter()
            .rev()
            .filter(|one| one["annotation_level"] == "failure")
            .filter_map(|one| one["message"].as_str());
        // What GitHub adds itself to each step that failed.
        errors
            .find(|said| !said.starts_with("Process completed with exit code"))
            .map(str::to_owned)
    }

    /// The IDs of `repository`'s runs that ended, and whether each failed, of
    /// those started after `since`. Of one GitHub does not show this login any more, those of
    /// `runs` that [`Self::is_over`] says are, once no job of them can go on.
    fn ended(
        &self,
        repository: &Repository,
        since: i64,
        runs: &Runs,
        until: Instant,
    ) -> Result<Vec<(u64, bool)>> {
        // This machine's clock may be ahead of GitHub's.
        let since = chrono::DateTime::from_timestamp(since - 3600, 0)
            .context("A run's time")?
            .format("%Y-%m-%dT%H:%M:%SZ");
        let path = format!(
            "{}/actions/runs?event=workflow_dispatch&per_page=100&created=%3E%3D{since}",
            repository.api()
        );
        let answer = self.gh.get(&path, until)?;
        if answer.status == 404 {
            let now = chrono::Utc::now().timestamp();
            let mut ended = Vec::new();
            for run in runs.values().filter(|run| run.repository == *repository) {
                if now - run.created > JOB_LONGEST && self.is_over(run, &run.api(), until)? {
                    ended.push((run.id, false));
                }
            }
            return Ok(ended);
        }
        let listed = answer.ok()?;
        let runs = listed["workflow_runs"]
            .as_array()
            .context("GitHub listed no runs")?;
        let ended = runs.iter().filter(|run| run["status"] == "completed");
        Ok(ended
            .filter_map(|run| Some((run["id"].as_u64()?, run["conclusion"] == "failure")))
            .collect())
    }

    /// Cancels run `name` and waits until it ended. GitHub may take a cancel
    /// and drop it, of a run just started above all: it is sent at every look.
    fn destroy(&self, name: &str, until: Instant) -> Result<()> {
        let Some(run) = self.kept.read()?.remove(name) else {
            return Ok(());
        };
        let api = run.api();
        let mut taken = false;
        while !self.is_over(&run, &api, until)? {
            let answer = self.gh.post(&format!("{api}/cancel"), &json!({}), until);
            // Once GitHub took one, what it says of another ends no wait.
            if !taken {
                let answer = answer?;
                // One that ends just now is a conflict.
                if answer.status != 409 {
                    answer.ok()?;
                }
                taken = true;
            }
            ensure!(
                Instant::now() + self.look < until,
                "GitHub has not ended {name} yet"
            );
            std::thread::sleep(self.look);
        }
        self.kept.update(|runs| {
            if runs.get(name).is_some_and(|kept| kept.id == run.id) {
                runs.remove(name);
            }
        })
    }

    /// Whether `run`, at `api`, ended or was deleted. One whose repository
    /// does not show either is over once no job of it can still go on.
    fn is_over(&self, run: &Run, api: &str, until: Instant) -> Result<bool> {
        let answer = self.gh.get(api, until)?;
        if answer.status == 404 {
            // Also what a login that lost the repository is told.
            let repository = self.gh.get(&run.repository.api(), until)?;
            let age = chrono::Utc::now().timestamp() - run.created;
            if repository.status != 404 || age <= JOB_LONGEST {
                repository.ok()?;
            }
            return Ok(true);
        }
        Ok(answer.ok()?["status"] == "completed")
    }
}
