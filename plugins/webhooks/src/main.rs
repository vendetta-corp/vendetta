//! Webhooks, supervised by the notification worker: an HTTP server on a
//! loopback address whose hooks each run one Muxscope schedule. A request
//! proves itself with its hook's secret, as a bearer token or an HMAC-SHA256
//! signature of its body, and is answered 202 with a run ID once the run is
//! queued. The run goes through the worker's scheduler, as Run now does, only
//! while the schedule is enabled; it is never retried.
mod auth;
mod http;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use muxscope_credentials::TokenSource;
use muxscope_protocol::rpc::schedules::TriggerSchedule;
use muxscope_protocol::{Client, Heartbeat};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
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

#[derive(Parser)]
#[command(
    name = "muxscope-webhooks",
    version,
    about = "Webhooks that run Muxscope schedules; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.webhooks]`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// A loopback address and port.
    listen: SocketAddr,
    /// Each hook by its name, the last part of its path, `/hooks/NAME`.
    hooks: BTreeMap<String, HookSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: None,
            _command: None,
            listen: SocketAddr::from(([127, 0, 0, 1], 8787)),
            hooks: BTreeMap::new(),
        }
    }
}

/// `[plugins.webhooks.hooks.NAME]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HookSettings {
    /// The schedule a request runs.
    schedule: String,
    /// The shared secret, from a command or the environment.
    secret: TokenSource,
    #[serde(default)]
    auth: auth::Kind,
    /// For `auth = "hmac"`: the header carrying the signature.
    signature_header: Option<String>,
    /// Pass the request body on to the agent, after the prompt.
    #[serde(default)]
    body: bool,
    /// Runs accepted per minute.
    #[serde(default = "default_per_minute")]
    per_minute: u32,
}

fn default_per_minute() -> u32 {
    6
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    webhooks: Settings,
    #[serde(flatten)]
    _others: toml::Table,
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
        hook.secret
            .validate()
            .with_context(|| format!("plugins.webhooks.hooks.{name}.secret"))?;
    }
    Ok(())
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
    /// None when its secret could not be read.
    auth: Option<auth::Auth>,
    body: bool,
    bucket: Mutex<Bucket>,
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
/// short answers 503, and the others still run.
fn hooks(settings: &Settings, now: Instant) -> BTreeMap<String, Hook> {
    static STOP: AtomicBool = AtomicBool::new(false);
    settings
        .hooks
        .iter()
        .map(|(name, hook)| {
            let auth = match hook.secret.load(&STOP) {
                Ok(secret) if secret.len() >= MIN_SECRET => Some(auth::Auth::new(
                    hook.auth,
                    hook.signature_header.as_deref(),
                    &secret,
                )),
                Ok(_) => {
                    eprintln!(
                        "muxscope-webhooks: {name}'s secret is shorter than {MIN_SECRET} bytes; it answers 503"
                    );
                    None
                }
                Err(error) => {
                    eprintln!("muxscope-webhooks: {name}'s secret: {error:#}; it answers 503");
                    None
                }
            };
            (
                name.clone(),
                Hook {
                    schedule: hook.schedule.clone(),
                    auth,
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
    let Some(auth) = &hook.auth else {
        return Response::error(503, "Service Unavailable");
    };
    if !auth.verify(&request.headers, &request.body) {
        return match shared.attempts.lock().unwrap().take(now) {
            Ok(()) => Response::error(401, "Unauthorized"),
            Err(_) => Response::error(429, "Too Many Requests"),
        };
    }
    if let Err(seconds) = hook.bucket.lock().unwrap().take(now) {
        let mut response = Response::error(429, "Too Many Requests");
        response.retry_after = Some(seconds);
        return response;
    }
    let run = match muxscope_protocol::process::uuid() {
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

/// Hands each queued run to the worker's scheduler on a connection of its own,
/// one at a time. An answer that never came is reported, never retried.
fn runs(queue: Receiver<Job>) -> Result<()> {
    let client = Client::from_env("webhooks-runs")?;
    let heartbeat = Heartbeat::new("Webhook runs", RUN_LIMIT + Duration::from_secs(60));
    while !terminating() {
        heartbeat.beat();
        let job = match queue.recv_timeout(Duration::from_secs(1)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let prefix = format!("muxscope-webhooks: {} run {}", job.hook, job.run);
        let trigger = TriggerSchedule {
            id: job.schedule,
            hook: job.hook,
            run: job.run,
            data: job.data,
        };
        match client.request_timeout(&trigger, RUN_LIMIT) {
            Ok(value) => {
                let status = value["outcomes"][0]["status"].as_str().unwrap_or("unknown");
                eprintln!("{prefix}: {status}");
            }
            Err(error) if muxscope_protocol::uncertain(&error) => {
                eprintln!("{prefix}: outcome unknown, so it is not retried: {error:#}");
            }
            Err(error) => eprintln!("{prefix}: refused: {error:#}"),
        }
        ensure!(!client.closed(), "Control connection closed");
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-webhooks: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let settings = config.plugins.webhooks;
    validate(&settings)?;
    let client = Client::from_env("webhooks")?;
    let now = Instant::now();
    let hooks = hooks(&settings, now);
    let listener = TcpListener::bind(settings.listen)
        .with_context(|| format!("Listen on {}", settings.listen))?;
    listener.set_nonblocking(true)?;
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
                eprintln!("muxscope-webhooks: {error:#}");
                std::process::exit(1);
            }
        })?;
    client.call("report_health", json!({"state": "running"}))?;
    eprintln!(
        "muxscope-webhooks: listening on {} for {} hooks",
        listener.local_addr()?,
        shared.hooks.len()
    );
    let active = Arc::new(AtomicUsize::new(0));
    let heartbeat = Heartbeat::new("Webhooks", Duration::from_secs(120));
    while !terminating() {
        heartbeat.beat();
        ensure!(!client.closed(), "Control connection closed");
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
                eprintln!("muxscope-webhooks: accept: {error}");
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(body: bool, per_minute: u32) -> (Shared, Receiver<Job>) {
        let now = Instant::now();
        let (jobs, queue) = mpsc::sync_channel(2);
        let hook = |auth| Hook {
            schedule: "deploy-review".into(),
            auth,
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

    fn shared_without_body() -> (Shared, Receiver<Job>) {
        shared(false, 6)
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
            let config: Config = toml::from_str(text)?;
            validate(&config.plugins.webhooks)?;
            Ok(config.plugins.webhooks)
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
