//! Webhooks, supervised by the notification worker: an HTTP server on a
//! loopback address whose hooks each run one Vendetta schedule. A request
//! proves itself with its hook's secret, as a bearer token or an HMAC-SHA256
//! signature of its body, and is answered 202 with a run ID once the run is
//! queued. The run goes through the worker's scheduler, as Run now does, only
//! while the schedule is enabled; it is never retried.
mod auth;
mod http;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_credentials::TokenSource;
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::rpc::coordinator::{COORDINATOR_UNREACHABLE, WORKER_UNCERTAIN};
use vendetta_protocol::rpc::schedules::TriggerSchedule;
use vendetta_protocol_rt::{Heartbeat, Kept, control_socket};

/// The largest request body; larger ones are refused unread.
const MAX_BODY: usize = 64 * 1024;
/// Connections served at once; more are refused.
const MAX_CONNECTIONS: usize = 16;
/// Runs waiting for the scheduler; more are refused.
const QUEUE: usize = 16;
/// How long a sender has to deliver its request.
const READ_LIMIT: Duration = Duration::from_secs(10);
/// How long one run may take in the scheduler, startup included.
const RUN_LIMIT: Duration = Duration::from_secs(180);
/// Requests that fail to prove themselves, per minute, across every hook.
const ATTEMPTS_PER_MINUTE: u32 = 60;
/// The shortest secret a hook takes.
const MIN_SECRET: usize = 16;
/// How long after a hook's secret was read it may be read again: when it could
/// not be read, or a request fails with it, as after the secret was rotated.
const REREAD: Duration = Duration::from_secs(60);

#[derive(Parser)]
#[command(
    name = "vendetta-webhooks",
    version,
    about = "Webhooks that run Vendetta schedules; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// URLs that run a schedule when a service calls them, such as a forge's webhook.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// The loopback address and port the hooks are served on; expose it with
    /// `tailscale serve` or Funnel.
    listen: SocketAddr,
    /// Each hook by its name, the last part of its path, `/hooks/NAME`: 1 to 64
    /// lowercase letters, digits, `-`, or `_`.
    hooks: BTreeMap<String, HookSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: None,
            listen: SocketAddr::from(([127, 0, 0, 1], 8787)),
            hooks: BTreeMap::new(),
        }
    }
}

/// A hook: the schedule it runs and how a request proves it comes from the service.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct HookSettings {
    /// The schedule a request runs, by name.
    schedule: String,
    /// The shared secret, at least 16 bytes: from an environment variable, a
    /// command, or the password manager.
    secret: TokenSource,
    /// How a request proves it knows the secret.
    #[serde(default)]
    #[schemars(extend("default" = "bearer"))]
    auth: auth::Kind,
    /// For `auth = "hmac"`: the header carrying the signature; unset,
    /// `X-Vendetta-Signature-256`.
    signature_header: Option<String>,
    /// Pass the request body on to the agent, after the schedule's prompt.
    #[serde(default)]
    body: bool,
    /// Runs accepted per minute, 1 to 60.
    #[serde(default = "default_per_minute")]
    per_minute: u32,
    /// The forge events that run it, at most 32, as `EVENT` or `EVENT.ACTION`
    /// (`pull_request.opened`): the event from `X-GitHub-Event` (or Forgejo's,
    /// Gitea's), the action from the body's `action`. Empty: every request.
    #[serde(default)]
    events: Vec<String>,
}

fn default_per_minute() -> u32 {
    6
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        settings.listen.ip().is_loopback(),
        "plugins.webhooks.listen must be a loopback address, such as 127.0.0.1:8787; expose it with tailscale serve"
    );
    for (name, hook) in &settings.hooks {
        ensure!(
            valid_name(name),
            "plugins.webhooks.hooks names hooks with 1–64 lowercase letters, digits, '-', or '_', not {name}"
        );
        ensure!(
            !hook.schedule.trim().is_empty() && hook.schedule.len() <= 256,
            "plugins.webhooks.hooks.{name}.schedule names a schedule"
        );
        ensure!(
            (1..=60).contains(&hook.per_minute),
            "plugins.webhooks.hooks.{name}.per_minute is 1 to 60"
        );
        ensure!(
            hook.signature_header.is_none() || hook.auth == auth::Kind::Hmac,
            "plugins.webhooks.hooks.{name}.signature_header is for auth = \"hmac\""
        );
        ensure!(
            hook.signature_header.as_deref().is_none_or(|header| {
                !header.is_empty()
                    && header
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            }),
            "plugins.webhooks.hooks.{name}.signature_header is a header name"
        );
        ensure!(
            hook.events.len() <= 32 && hook.events.iter().all(|event| valid_event(event)),
            "plugins.webhooks.hooks.{name}.events lists at most 32 events, as EVENT or EVENT.ACTION, such as pull_request.opened"
        );
        hook.secret
            .validate()
            .with_context(|| format!("plugins.webhooks.hooks.{name}.secret"))?;
    }
    Ok(())
}

/// `EVENT` or `EVENT.ACTION`, each lowercase letters and `_`.
fn valid_event(event: &str) -> bool {
    let word = |word: &str| {
        (1..=64).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    };
    match event.split_once('.') {
        Some((event, action)) => word(event) && word(action),
        None => word(event),
    }
}

/// Whether a request is one of `events`: its forge's event header, and its body's
/// `action` where an entry names one.
fn wanted(events: &[String], request: &http::Request) -> bool {
    if events.is_empty() {
        return true;
    }
    let Some(event) = ["X-GitHub-Event", "X-Forgejo-Event", "X-Gitea-Event"]
        .iter()
        .find_map(|name| http::header(&request.headers, name))
    else {
        return false;
    };
    let action = serde_json::from_slice::<serde_json::Value>(&request.body)
        .ok()
        .and_then(|body| body["action"].as_str().map(str::to_owned));
    events.iter().any(|wanted| match wanted.split_once('.') {
        Some((name, wanted_action)) => name == event && action.as_deref() == Some(wanted_action),
        None => wanted == event,
    })
}

/// A token bucket: `capacity` at once, refilled over a minute.
struct Bucket {
    capacity: f64,
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn new(per_minute: u32, now: Instant) -> Self {
        Self {
            capacity: f64::from(per_minute),
            tokens: f64::from(per_minute),
            last: now,
        }
    }

    /// Takes a token, or says in how many seconds one is due.
    fn take(&mut self, now: Instant) -> Result<(), u64> {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.capacity / 60.0).min(self.capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            Err(((1.0 - self.tokens) * 60.0 / self.capacity).ceil() as u64)
        }
    }
}

struct Hook {
    schedule: String,
    /// The events that run it; empty, every request.
    events: Vec<String>,
    /// None while its secret could not be read.
    auth: Mutex<Option<Arc<auth::Auth>>>,
    /// Where the secret comes from, read again as [`REREAD`] allows.
    source: Option<Source>,
    body: bool,
    bucket: Mutex<Bucket>,
}

/// A hook's secret, as its settings name it.
struct Source {
    name: String,
    secret: TokenSource,
    kind: auth::Kind,
    signature_header: Option<String>,
    /// When it was last read.
    read: Mutex<Instant>,
}

impl Source {
    /// The secret as a check of requests, or None when it is unavailable or too
    /// short, which the log says.
    fn load(&self) -> Option<auth::Auth> {
        static STOP: AtomicBool = AtomicBool::new(false);
        let name = &self.name;
        match self.secret.load(&STOP) {
            Ok(secret) if secret.len() >= MIN_SECRET => Some(auth::Auth::new(
                self.kind,
                self.signature_header.as_deref(),
                &secret,
            )),
            Ok(_) => {
                eprintln!(
                    "vendetta-webhooks: {name}'s secret is shorter than {MIN_SECRET} bytes; it answers 503"
                );
                None
            }
            Err(error) => {
                eprintln!("vendetta-webhooks: {name}'s secret: {error:#}; it answers 503");
                None
            }
        }
    }
}

impl Hook {
    fn auth(&self) -> Option<Arc<auth::Auth>> {
        self.auth.lock().unwrap().clone()
    }

    /// The secret read again, unless it was read within [`REREAD`]. A secret
    /// that cannot be read now leaves the one read before in place.
    fn reread(&self, now: Instant) -> Option<Arc<auth::Auth>> {
        let source = self.source.as_ref()?;
        {
            let mut read = source.read.lock().unwrap();
            if now.saturating_duration_since(*read)
                < vendetta_protocol::timer("WEBHOOKS_REREAD", REREAD)
            {
                return None;
            }
            *read = now;
        }
        let auth = Arc::new(source.load()?);
        *self.auth.lock().unwrap() = Some(auth.clone());
        Some(auth)
    }
}

/// One accepted request, waiting for the scheduler.
struct Job {
    hook: String,
    schedule: String,
    run: String,
    data: Option<String>,
}

struct Shared {
    hooks: BTreeMap<String, Hook>,
    attempts: Mutex<Bucket>,
    jobs: SyncSender<Job>,
}

/// The hooks with their secrets read. A hook whose secret is unavailable or too
/// short answers 503 until it can be read, and the others still run.
fn hooks(settings: &Settings, now: Instant) -> BTreeMap<String, Hook> {
    settings
        .hooks
        .iter()
        .map(|(name, hook)| {
            let source = Source {
                name: name.clone(),
                secret: hook.secret.clone(),
                kind: hook.auth,
                signature_header: hook.signature_header.clone(),
                read: Mutex::new(now),
            };
            (
                name.clone(),
                Hook {
                    schedule: hook.schedule.clone(),
                    events: hook.events.clone(),
                    auth: Mutex::new(source.load().map(Arc::new)),
                    source: Some(source),
                    body: hook.body,
                    bucket: Mutex::new(Bucket::new(hook.per_minute, now)),
                },
            )
        })
        .collect()
}

/// The answer to one request, queuing its run when it is one.
fn answer(
    shared: &Shared,
    request: Result<http::Request, http::Refusal>,
    now: Instant,
) -> http::Response {
    use http::Response;
    let request = match request {
        Ok(request) => request,
        Err(refusal) => {
            let (status, reason) = refusal.status();
            return Response::error(status, reason);
        }
    };
    let Some((name, hook)) = request
        .path
        .strip_prefix("/hooks/")
        .and_then(|name| shared.hooks.get_key_value(name))
    else {
        return Response::error(404, "Not Found");
    };
    if request.method != "POST" {
        return Response::error(405, "Method Not Allowed");
    }
    let Some(auth) = hook.auth().or_else(|| hook.reread(now)) else {
        return Response::error(503, "Service Unavailable");
    };
    if !auth.verify(&request.headers, &request.body) {
        if shared.attempts.lock().unwrap().take(now).is_err() {
            return Response::error(429, "Too Many Requests");
        }
        // The secret may have been rotated since it was read.
        let rotated = hook
            .reread(now)
            .is_some_and(|fresh| fresh.verify(&request.headers, &request.body));
        if !rotated {
            return Response::error(401, "Unauthorized");
        }
    }
    // A proven request for another event runs nothing and takes none of the rate; the
    // forge still reads it as delivered.
    if !wanted(&hook.events, &request) {
        return Response::new(202, "Accepted", json!({"skipped": true, "hook": name}));
    }
    if let Err(seconds) = hook.bucket.lock().unwrap().take(now) {
        let mut response = Response::error(429, "Too Many Requests");
        response.retry_after = Some(seconds);
        return response;
    }
    let run = match vendetta_protocol_rt::process::uuid() {
        Ok(run) => run,
        Err(_) => return Response::error(500, "Internal Server Error"),
    };
    let job = Job {
        hook: name.clone(),
        schedule: hook.schedule.clone(),
        run: run.clone(),
        data: hook.body.then(|| text(&request.body)),
    };
    match shared.jobs.try_send(job) {
        Ok(()) => Response::new(202, "Accepted", json!({"run": run, "hook": name})),
        Err(TrySendError::Full(_)) => {
            // A run turned away keeps its place in the hook's rate.
            let mut bucket = hook.bucket.lock().unwrap();
            bucket.tokens = (bucket.tokens + 1.0).min(bucket.capacity);
            drop(bucket);
            let mut response = Response::error(429, "Too Many Requests");
            response.retry_after = Some(60);
            response
        }
        Err(TrySendError::Disconnected(_)) => Response::error(503, "Service Unavailable"),
    }
}

/// A body as text: invalid UTF-8 becomes U+FFFD, kept within the body's bound.
fn text(body: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(body).into_owned();
    let mut end = text.len().min(MAX_BODY);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

/// Serves one connection's request, then closes it. What the sender is still
/// sending, as a body refused unread, is drained for a moment first, so that
/// closing does not reset the connection before the answer is read.
fn serve(mut stream: TcpStream, shared: &Shared) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let request = http::read(&mut stream, MAX_BODY, Instant::now() + READ_LIMIT);
    let response = answer(shared, request, Instant::now());
    let _ = response.write(&mut stream);
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut drained = 0;
    let mut chunk = [0u8; 8192];
    while drained < 4 * MAX_BODY && Instant::now() < deadline {
        match std::io::Read::read(&mut stream, &mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(count) => drained += count,
        }
    }
}

fn said(error: &anyhow::Error, code: &str) -> bool {
    format!("{error:#}").starts_with(code)
}

/// Hands each queued run to the worker's scheduler on a connection of its own,
/// one at a time. An answer that never came is reported, never retried.
fn runs(queue: Receiver<Job>) -> Result<()> {
    let mut control = Kept::start(control_socket()?, "webhooks-runs", |_| Ok(()))?;
    let heartbeat = Heartbeat::new("Webhook runs", RUN_LIMIT + Duration::from_secs(60));
    while control.running(&heartbeat)? {
        let job = match queue.recv_timeout(Duration::from_secs(1)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let prefix = format!("vendetta-webhooks: {} run {}", job.hook, job.run);
        let trigger = TriggerSchedule {
            id: job.schedule,
            source: "webhook".into(),
            name: job.hook,
            run: job.run,
            data: job.data,
        };
        // Given to no worker yet, it waits for the coordinator to reach one again.
        let given_up = Instant::now() + RUN_LIMIT;
        let answer = loop {
            let closed = control.client().closed();
            let answer = control.client().request_timeout(&trigger, RUN_LIMIT);
            // Given to none by the coordinator; a worker's own has its link's word
            // for it, and is not asked again.
            let waits = closed
                || answer.as_ref().is_err_and(|error| {
                    vendetta_protocol_rt::on_coordinator() && said(error, COORDINATOR_UNREACHABLE)
                });
            if !waits || Instant::now() >= given_up {
                break answer;
            }
            if !control.running(&heartbeat)? {
                return Ok(());
            }
            thread::sleep(Duration::from_secs(1));
        };
        match answer {
            Ok(value) => {
                let status = value
                    .outcomes
                    .first()
                    .map_or("unknown", |outcome| outcome.status.as_str());
                eprintln!("{prefix}: {status}");
            }
            Err(error)
                if vendetta_protocol_rt::uncertain(&error) || said(&error, WORKER_UNCERTAIN) =>
            {
                eprintln!("{prefix}: outcome unknown, so it is not retried: {error:#}");
            }
            Err(error) => eprintln!("{prefix}: refused: {error:#}"),
        }
    }
    Ok(())
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-webhooks", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(cli.config.as_deref(), "webhooks")?;
    let settings = config.settings.unwrap_or_default();
    validate(&settings)?;
    let listener = TcpListener::bind(settings.listen)
        .with_context(|| format!("Listen on {}", settings.listen))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let mut control = Kept::start(control_socket()?, "webhooks", move |client| {
        // Held while this connection lives; the exposing plugin serves it where its
        // `public` names `webhooks`.
        let path = json!({"name": "hooks", "port": port, "path": "/hooks"});
        if let Err(error) = client.call("expose_public", path) {
            eprintln!("vendetta-webhooks: no public address: {error:#}");
        }
        client.call("report_health", json!({"state": "running"}))?;
        Ok(())
    })?;
    let now = Instant::now();
    let hooks = hooks(&settings, now);
    let (jobs, queue) = mpsc::sync_channel(QUEUE);
    let shared = Arc::new(Shared {
        hooks,
        attempts: Mutex::new(Bucket::new(ATTEMPTS_PER_MINUTE, now)),
        jobs,
    });
    thread::Builder::new()
        .name("webhook-runs".into())
        .spawn(move || {
            if let Err(error) = runs(queue) {
                eprintln!("vendetta-webhooks: {error:#}");
                std::process::exit(1);
            }
        })?;
    eprintln!(
        "vendetta-webhooks: listening on {} for {} hooks",
        listener.local_addr()?,
        shared.hooks.len()
    );
    let active = Arc::new(AtomicUsize::new(0));
    let heartbeat = Heartbeat::new("Webhooks", Duration::from_secs(120));
    while control.running(&heartbeat)? {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    active.fetch_sub(1, Ordering::AcqRel);
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    let _ = http::Response::error(503, "Service Unavailable").write(&mut stream);
                    continue;
                }
                let shared = shared.clone();
                let served = active.clone();
                let spawned = thread::Builder::new()
                    .name("webhook".into())
                    .spawn(move || {
                        serve(stream, &shared);
                        served.fetch_sub(1, Ordering::AcqRel);
                    });
                if spawned.is_err() {
                    active.fetch_sub(1, Ordering::AcqRel);
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                eprintln!("vendetta-webhooks: accept: {error}");
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("webhooks");
    }

    fn shared(body: bool, per_minute: u32) -> (Shared, Receiver<Job>) {
        let now = Instant::now();
        let (jobs, queue) = mpsc::sync_channel(2);
        let hook = |auth: Option<auth::Auth>| Hook {
            schedule: "deploy-review".into(),
            events: Vec::new(),
            auth: Mutex::new(auth.map(Arc::new)),
            source: None,
            body,
            bucket: Mutex::new(Bucket::new(per_minute, now)),
        };
        let hooks = BTreeMap::from([
            (
                "deploy".to_owned(),
                hook(Some(auth::Auth::new(
                    auth::Kind::Bearer,
                    None,
                    "a long enough secret",
                ))),
            ),
            ("broken".to_owned(), hook(None)),
        ]);
        (
            Shared {
                hooks,
                attempts: Mutex::new(Bucket::new(2, now)),
                jobs,
            },
            queue,
        )
    }

    fn post(path: &str, token: &str, body: &str) -> Result<http::Request, http::Refusal> {
        Ok(http::Request {
            method: "POST".into(),
            path: path.into(),
            headers: vec![(
                "Authorization".into(),
                format!("Bearer {token}").into_bytes(),
            )],
            body: body.as_bytes().to_vec(),
        })
    }

    #[test]
    fn a_proven_request_queues_one_run_and_answers_its_id() {
        let (shared, queue) = shared(true, 6);
        let response = answer(
            &shared,
            post(
                "/hooks/deploy",
                "a long enough secret",
                "{\"ref\":\"main\"}",
            ),
            Instant::now(),
        );
        assert_eq!(response.status, 202);
        let job = queue.try_recv().unwrap();
        assert_eq!(response.body["run"], job.run);
        assert_eq!(response.body["hook"], "deploy");
        assert_eq!(
            (
                job.hook.as_str(),
                job.schedule.as_str(),
                job.data.as_deref()
            ),
            ("deploy", "deploy-review", Some("{\"ref\":\"main\"}"))
        );
        assert!(queue.try_recv().is_err());
        let (shared, queue) = shared_without_body();
        answer(
            &shared,
            post("/hooks/deploy", "a long enough secret", "x"),
            Instant::now(),
        );
        assert_eq!(queue.try_recv().unwrap().data, None);
    }

    #[test]
    fn only_the_events_named_run_and_others_are_answered_as_skipped() {
        let events: Vec<String> = ["pull_request.opened", "pull_request.synchronize", "push"]
            .map(str::to_owned)
            .into();
        assert!(events.iter().all(|event| valid_event(event)));
        assert!(!valid_event("pull_request.") && !valid_event("Push") && !valid_event("a.b.c"));
        let (mut shared, queue) = shared(true, 6);
        shared.hooks.get_mut("deploy").unwrap().events = events;
        let sent = |event: &str, body: &str| {
            let mut request = post("/hooks/deploy", "a long enough secret", body).unwrap();
            request
                .headers
                .push(("x-github-event".into(), event.as_bytes().to_vec()));
            answer(&shared, Ok(request), Instant::now())
        };
        let opened = sent("pull_request", r#"{"action":"opened","number":7}"#);
        assert_eq!(
            (opened.status, opened.body["skipped"].is_null()),
            (202, true)
        );
        assert!(queue.try_recv().is_ok());
        let labeled = sent("pull_request", r#"{"action":"labeled"}"#);
        assert_eq!(
            (labeled.status, labeled.body["skipped"].as_bool()),
            (202, Some(true))
        );
        assert_eq!(sent("ping", "{}").body["skipped"].as_bool(), Some(true));
        assert!(sent("push", "not json").body["skipped"].is_null());
        assert!(queue.try_recv().is_ok());
        assert!(queue.try_recv().is_err());
        // Unproven, it is refused before its event is read.
        let mut forged = post("/hooks/deploy", "wrong", "{}").unwrap();
        forged
            .headers
            .push(("X-GitHub-Event".into(), b"ping".to_vec()));
        assert_eq!(answer(&shared, Ok(forged), Instant::now()).status, 401);
    }

    fn shared_without_body() -> (Shared, Receiver<Job>) {
        shared(false, 6)
    }

    #[test]
    fn a_secret_is_read_again_once_a_minute_after_it_failed_or_changed() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("secret");
        let settings: Settings = vendetta_plugin_rt::parse_plugin_table::<Settings>(&format!(
            "[plugins.webhooks.hooks.deploy]\nschedule = 's'\nsecret = {{ command = ['cat', '{}'] }}\n",
            file.display()
        ), "webhooks")
        .unwrap()
        .settings.unwrap_or_default();
        let start = Instant::now();
        let (jobs, queue) = mpsc::sync_channel(8);
        let shared = Shared {
            hooks: hooks(&settings, start),
            attempts: Mutex::new(Bucket::new(60, start)),
            jobs,
        };
        let status = |token: &str, at| answer(&shared, post("/hooks/deploy", token, ""), at).status;
        // Unreadable at start: 503, and read again only after a minute.
        std::fs::write(&file, "the first long secret").unwrap();
        assert_eq!(status("the first long secret", start), 503);
        let minute = start + REREAD;
        assert_eq!(status("the first long secret", minute), 202);
        // Rotated: the old secret holds until a failing request reads it again.
        std::fs::write(&file, "the second long secret").unwrap();
        assert_eq!(status("the second long secret", minute), 401);
        let later = minute + REREAD;
        assert_eq!(status("the second long secret", later), 202);
        assert_eq!(status("the first long secret", later), 401);
        assert_eq!(queue.try_iter().count(), 2);
        // A secret that cannot be read keeps the one read before.
        std::fs::remove_file(&file).unwrap();
        let last = later + REREAD;
        assert_eq!(status("wrong", last), 401);
        assert_eq!(status("the second long secret", last), 202);
    }

    #[test]
    fn bodies_become_bounded_text() {
        assert_eq!(text(b"{\"a\": 1}"), "{\"a\": 1}");
        assert_eq!(text(b"a\xffb"), "a\u{fffd}b");
        let invalid = text(&vec![0xff; MAX_BODY]);
        assert!(invalid.len() <= MAX_BODY && invalid.chars().all(|c| c == '\u{fffd}'));
    }

    #[test]
    fn refusals_queue_nothing() {
        let (shared, queue) = shared(true, 6);
        let now = Instant::now();
        let status = |request| answer(&shared, request, now).status;
        assert_eq!(
            status(post("/hooks/missing", "a long enough secret", "")),
            404
        );
        assert_eq!(status(post("/other", "a long enough secret", "")), 404);
        assert_eq!(
            status(post("/hooks/broken", "a long enough secret", "")),
            503
        );
        let mut get = post("/hooks/deploy", "a long enough secret", "").unwrap();
        get.method = "GET".into();
        assert_eq!(status(Ok(get)), 405);
        assert_eq!(status(Err(http::Refusal::TooLarge)), 413);
        assert_eq!(status(post("/hooks/deploy", "wrong", "")), 401);
        assert_eq!(status(post("/hooks/deploy", "wrong", "")), 401);
        // Failed attempts beyond the limit are refused as too many.
        assert_eq!(status(post("/hooks/deploy", "wrong", "")), 429);
        assert!(queue.try_recv().is_err());
    }

    #[test]
    fn each_hook_runs_at_most_its_rate_and_the_queue_bounds_waiting_runs() {
        let (shared, queue) = shared(false, 2);
        let now = Instant::now();
        let send = |at| {
            answer(
                &shared,
                post("/hooks/deploy", "a long enough secret", ""),
                at,
            )
        };
        assert_eq!(send(now).status, 202);
        assert_eq!(send(now).status, 202);
        let limited = send(now);
        assert_eq!((limited.status, limited.retry_after), (429, Some(30)));
        // A token returns after half a minute at two a minute; the queue holds two.
        let full = send(now + Duration::from_secs(31));
        assert_eq!((full.status, full.retry_after), (429, Some(60)));
        queue.try_recv().unwrap();
        assert_eq!(send(now + Duration::from_secs(62)).status, 202);
    }

    #[test]
    fn settings_need_loopback_named_hooks_and_bounded_rates() {
        let parse = |text: &str| -> Result<Settings> {
            let settings = vendetta_plugin_rt::parse_plugin_table::<Settings>(text, "webhooks")?
                .settings
                .unwrap_or_default();
            validate(&settings)?;
            Ok(settings)
        };
        let settings = parse(
            "[plugins.webhooks]\n[plugins.webhooks.hooks.deploy]\nschedule = 'deploy-review'\n\
             secret = { env = 'DEPLOY_HOOK_SECRET' }\nauth = 'github'\nbody = true\n",
        )
        .unwrap();
        assert_eq!(settings.listen, SocketAddr::from(([127, 0, 0, 1], 8787)));
        let hook = &settings.hooks["deploy"];
        assert_eq!(
            (hook.auth, hook.body, hook.per_minute),
            (auth::Kind::Github, true, 6)
        );
        let hook = "[plugins.webhooks.hooks.deploy]\nschedule = 's'\nsecret = { env = 'S' }\n";
        assert!(
            parse(&format!(
                "[plugins.webhooks]\nlisten = '0.0.0.0:8787'\n{hook}"
            ))
            .is_err()
        );
        assert!(
            parse(&format!(
                "[plugins.webhooks]\nlisten = '[::1]:8787'\n{hook}"
            ))
            .is_ok()
        );
        assert!(parse(&format!("{hook}per_minute = 0\n")).is_err());
        assert!(parse(&format!("{hook}signature_header = 'X-Sig'\n")).is_err());
        assert!(
            parse(&format!(
                "{hook}auth = 'hmac'\nsignature_header = 'X-Forgejo-Signature'\n"
            ))
            .is_ok()
        );
        assert!(parse(&format!("{hook}token = 'plain'\n")).is_err());
        assert!(parse(&hook.replace("hooks.deploy", "hooks.Deploy")).is_err());
        assert!(parse(&hook.replace("{ env = 'S' }", "'plain text'")).is_err());
    }
}
