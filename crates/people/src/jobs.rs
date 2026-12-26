//! A job as the command that follows it asks for it: one of this worker's, or
//! of another of the fleet's, named by `--at`.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use vendetta_protocol::{
    WORKER_STARTING,
    rpc::{
        coordinator::{COORDINATOR_UNREACHABLE, WORKER_UNCERTAIN},
        projects::refusals::WORKER_UNREACHABLE,
    },
};
use vendetta_protocol_rt::{Client, uncertain};

/// How long another worker is asked again for its job while it cannot be
/// reached, as while the coordinator or this worker restarts.
fn away() -> Duration {
    vendetta_protocol::deadline("JOB_AWAY", Duration::from_secs(120))
}

/// Job `id` as this worker lists it, or worker `at`. Neither a link that is
/// down nor this worker's own restart ends a job of that worker's: it is asked
/// again for a while, over a `client` connected again when it lost this worker.
pub(crate) fn job(client: &mut Client, id: &str, at: Option<&str>) -> Result<Value> {
    let Some(at) = at else {
        return listed(&client.call("jobs", json!({}))?, id);
    };
    let until = Instant::now() + away();
    loop {
        let error = match jobs_at(client, at) {
            Ok(jobs) => return listed(&jobs, id),
            Err(error) => error,
        };
        if !client.closed() && !unreached(&error) {
            return Err(error);
        }
        if Instant::now() >= until {
            bail!("{error:#}. Job {id} on {at} may still be running");
        }
        std::thread::sleep(vendetta_protocol::timer(
            "JOB_AGAIN",
            Duration::from_secs(1),
        ));
    }
}

/// Worker `at`'s jobs, asked of this worker: on a new connection when it left
/// `client`'s, which stays closed until it is back.
fn jobs_at(client: &mut Client, at: &str) -> Result<Value> {
    if client.closed() {
        *client = vendetta_protocol_rt::worker("cli")?;
    }
    client.call("jobs", json!({"at": at}))
}

fn listed(jobs: &Value, id: &str) -> Result<Value> {
    let mut jobs = jobs["jobs"].as_array().into_iter().flatten();
    jobs.find(|job| job["id"] == id)
        .cloned()
        .with_context(|| format!("The job {id} is gone: its worker restarted"))
}

/// Whether `error` is only that no answer came from the other worker.
fn unreached(error: &anyhow::Error) -> bool {
    let said = error.to_string();
    let code = said.split(':').next().unwrap_or_default();
    uncertain(error)
        || [
            COORDINATOR_UNREACHABLE,
            WORKER_STARTING,
            WORKER_UNREACHABLE,
            WORKER_UNCERTAIN,
        ]
        .contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufReader, os::unix::net::UnixListener, sync::mpsc};
    use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

    /// This worker, played: `answers` to the calls it is asked for jobs, in
    /// turn, none of them ending its caller's connection. With the last given
    /// it is gone. What it was asked.
    fn worker(answers: Vec<Option<Result<Value, &'static str>>>) -> mpsc::Receiver<Value> {
        let path = vendetta_protocol_rt::socket_path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let (asked, hears) = mpsc::channel();
        vendetta_instance::spawn(move || {
            let mut answers = answers.into_iter();
            for stream in listener.incoming() {
                let mut writer = stream.unwrap();
                let mut reader = BufReader::new(writer.try_clone().unwrap());
                while let Ok(Some(frame)) = read_frame(&mut reader) {
                    let Frame::Request { id, method, params } = frame else {
                        panic!("{frame:?}");
                    };
                    let answer = match &*method {
                        "hello" => Some(Ok(json!({"protocol": PROTOCOL, "tmux_socket": ""}))),
                        _ => {
                            asked.send(params).unwrap();
                            answers.next().unwrap()
                        }
                    };
                    let Some(answer) = answer else {
                        break;
                    };
                    let (result, error) = match answer {
                        Ok(result) => (Some(result), None),
                        Err(error) => (None, Some(error.to_owned())),
                    };
                    write_frame(&mut writer, &Frame::Response { id, result, error }).unwrap();
                    if answers.len() == 0 {
                        break;
                    }
                }
                if answers.len() == 0 {
                    std::fs::remove_file(&path).unwrap();
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    return;
                }
                let _ = writer.shutdown(std::net::Shutdown::Both);
            }
        });
        hears
    }

    fn instance(
        name: &str,
    ) -> (
        tempfile::TempDir,
        std::sync::Arc<vendetta_instance::Instance>,
    ) {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new(name);
        for folder in ["XDG_STATE_HOME", "XDG_RUNTIME_DIR", "HOME"] {
            instance.set_var(folder, directory.path());
        }
        instance.set_var("VENDETTA_TEST_JOB_AGAIN_MS", "1");
        (directory, instance)
    }

    #[test]
    fn another_workers_job_is_followed_through_a_link_that_is_down() {
        let (_directory, instance) = instance("job followed");
        let _entered = instance.enter();
        let running = json!({"id": "j1", "state": "running"});
        let asked = worker(vec![
            Some(Err("coordinator_unreachable: the link is down")),
            Some(Err("worker_unreachable: no worker studio is linked")),
            Some(Err("worker_uncertain: the link ended; it may have run")),
            // This worker's own link ended with the call on its way.
            None,
            Some(Ok(json!({"jobs": [{"id": "j2"}, running]}))),
            Some(Err("owner_only: jobs is only for the owner")),
            Some(Ok(json!({"jobs": []}))),
        ]);
        let mut client = vendetta_protocol_rt::worker("cli").unwrap();
        assert_eq!(job(&mut client, "j1", Some("studio")).unwrap(), running);
        assert_eq!(asked.try_iter().count(), 5);
        // Any other refusal ends it, as does a worker that lost the job.
        let mut refused = || format!("{:#}", job(&mut client, "j1", Some("studio")).unwrap_err());
        assert!(refused().starts_with("owner_only: "));
        assert!(refused().contains("The job j1 is gone"));
        let asked: Vec<Value> = asked.try_iter().collect();
        assert_eq!(asked, [json!({"at": "studio"}), json!({"at": "studio"})]);
    }

    #[test]
    fn a_worker_out_of_reach_for_long_ends_the_command_and_not_its_job() {
        let (_directory, instance) = instance("job away");
        let _entered = instance.enter();
        instance.set_var("VENDETTA_TEST_JOB_AWAY_MS", "0");
        let down = || Some(Err("worker_unreachable: no worker studio is linked"));
        let asked = worker(vec![down(), down()]);
        let mut client = vendetta_protocol_rt::worker("cli").unwrap();
        let said = format!("{:#}", job(&mut client, "j1", Some("studio")).unwrap_err());
        assert_eq!(
            said,
            "worker_unreachable: no worker studio is linked. Job j1 on studio may still be running"
        );
        // This worker's own is asked for once.
        job(&mut client, "j1", None).unwrap_err();
        assert_eq!(asked.try_iter().count(), 2);
    }

    #[test]
    fn this_workers_own_restart_ends_no_job_of_anothers() {
        let (_directory, instance) = instance("job over a restart");
        let _entered = instance.enter();
        let running = || Some(Ok(json!({"jobs": [{"id": "j1", "state": "running"}]})));
        let _asked = worker(vec![running()]);
        let mut client = vendetta_protocol_rt::worker("cli").unwrap();
        job(&mut client, "j1", Some("studio")).unwrap();
        // Gone between two looks, and for longer than one waits.
        while !client.closed() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut follow = |at| job(&mut client, "j1", at).map_err(|error| format!("{error:#}"));
        instance.set_var("VENDETTA_TEST_JOB_AWAY_MS", "0");
        assert_eq!(
            follow(Some("studio")).unwrap_err(),
            format!(
                "{}. Job j1 on studio may still be running",
                vendetta_protocol_rt::WORKER_STOPPED
            )
        );
        // Its own jobs went with it.
        assert!(!follow(None).unwrap_err().contains("may still be running"));
        instance.remove_var("VENDETTA_TEST_JOB_AWAY_MS");
        std::thread::scope(|scope| {
            let followed = vendetta_instance::scoped(scope, || follow(Some("studio")));
            let asked = worker(vec![
                Some(Err("worker_unreachable: no worker studio is linked")),
                running(),
            ]);
            assert_eq!(followed.join().unwrap().unwrap()["id"], "j1");
            assert_eq!(asked.try_iter().count(), 2);
        });
    }
}
