//! The image check for the Claude proxy: a fresh image's Claude, then its omp
//! with Vendetta's extension, then its Codex on the base URLs a sandbox's
//! login bridge gives it, with no network, ask a stand-in on a socket like
//! the proxy's and must get its reply. It needs no runtime network and no
//! credentials. A Claude version whose socket mode changed, an omp the
//! extension no longer routes, or a Codex that no longer takes the bridge's
//! base URLs fails here, not in a sandbox.

use super::{ProxyMode, provisioner::Runtime};
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

/// The stand-in's answer, which Claude prints.
pub const REPLY: &str = "VENDETTA PROXY CHECK OK";

/// What the stand-in saw: method, path, and the credential, if any.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
}

fn event(name: &str, data: serde_json::Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn answer(method: &str, path: &str, body: &[u8]) -> (u16, &'static str, String) {
    let path = path.split('?').next().unwrap_or_default();
    match (method, path) {
        ("HEAD", "/api/hello") => (200, "application/json", String::new()),
        ("GET", "/api/claude_code/policy_limits") => {
            (200, "application/json", r#"{"restrictions":{}}"#.into())
        }
        ("POST", "/v1/messages/count_tokens") => {
            (200, "application/json", r#"{"input_tokens":1}"#.into())
        }
        ("POST", "/v1/messages") => {
            let stream = serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .and_then(|request| request["stream"].as_bool())
                .unwrap_or(false);
            let message = serde_json::json!({"id": "msg_check", "type": "message", "role": "assistant",
                "model": "claude-sonnet-4-5", "stop_sequence": null,
                "usage": {"input_tokens": 1, "output_tokens": 1}});
            if !stream {
                let mut whole = message.clone();
                whole["content"] = serde_json::json!([{"type": "text", "text": REPLY}]);
                whole["stop_reason"] = "end_turn".into();
                return (200, "application/json", whole.to_string());
            }
            let mut start = message;
            start["content"] = serde_json::json!([]);
            start["stop_reason"] = serde_json::Value::Null;
            let body = [
                event("message_start", serde_json::json!({"type": "message_start", "message": start})),
                event("content_block_start", serde_json::json!({"type": "content_block_start", "index": 0,
                    "content_block": {"type": "text", "text": ""}})),
                event("content_block_delta", serde_json::json!({"type": "content_block_delta", "index": 0,
                    "delta": {"type": "text_delta", "text": REPLY}})),
                event("content_block_stop", serde_json::json!({"type": "content_block_stop", "index": 0})),
                event("message_delta", serde_json::json!({"type": "message_delta",
                    "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 1}})),
                event("message_stop", serde_json::json!({"type": "message_stop"})),
            ]
            .concat();
            (200, "text/event-stream", body)
        }
        ("POST", "/backend-api/codex/responses") => {
            let text = serde_json::json!({"type": "output_text", "text": REPLY, "annotations": []});
            let item = serde_json::json!({"type": "message", "role": "assistant", "id": "m1",
                "status": "completed", "content": [text]});
            let usage = serde_json::json!({"input_tokens": 1, "input_tokens_details": null,
                "output_tokens": 1, "output_tokens_details": null, "total_tokens": 2});
            let body = [
                event(
                    "response.created",
                    serde_json::json!({"type": "response.created",
                    "response": {"id": "r1"}}),
                ),
                event(
                    "response.output_item.done",
                    serde_json::json!({"type": "response.output_item.done",
                    "item": item}),
                ),
                event(
                    "response.completed",
                    serde_json::json!({"type": "response.completed",
                    "response": {"id": "r1", "usage": usage}}),
                ),
            ]
            .concat();
            (200, "text/event-stream", body)
        }
        _ => (
            404,
            "application/json",
            r#"{"type":"error","error":{"type":"not_found_error","message":"check"}}"#.into(),
        ),
    }
}

/// Serves one connection's requests, noting each.
fn serve(stream: UnixStream, seen: &Mutex<Vec<Seen>>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(90)))?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let (method, path) = (
            parts.next().unwrap_or_default().to_owned(),
            parts.next().unwrap_or_default().to_owned(),
        );
        let mut length = 0usize;
        let mut authorization = None;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header)?;
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':') {
                match name.trim().to_ascii_lowercase().as_str() {
                    "content-length" => length = value.trim().parse().unwrap_or(0),
                    "authorization" | "x-api-key" => authorization = Some(value.trim().to_owned()),
                    _ => {}
                }
            }
        }
        ensure!(length <= 64 * 1024 * 1024, "Too large");
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        seen.lock().unwrap().push(Seen {
            method: method.clone(),
            path: path.clone(),
            authorization,
        });
        let (status, kind, text) = answer(&method, &path, &body);
        let out = reader.get_mut();
        write!(
            out,
            "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\r\n{text}",
            text.len()
        )?;
        out.flush()?;
    }
}

/// Whether what the stand-in saw is Claude's proxy mode working: the reply's
/// request, the policy fetch in socket mode, and no credential but the
/// placeholder.
pub fn judge(mode: ProxyMode, seen: &[Seen], output: &str) -> Result<()> {
    let expected = match mode {
        ProxyMode::Socket => crate::claude_proxy::PLACEHOLDER,
        ProxyMode::Token => crate::claude_proxy::TOKEN_MODE_TOKEN,
    };
    for request in seen {
        if let Some(credential) = &request.authorization {
            ensure!(
                credential == &format!("Bearer {expected}") || credential == expected,
                "Claude sent a credential other than its placeholder on {} {}",
                request.method,
                request.path
            );
        }
    }
    let path = |prefix: &str| seen.iter().any(|request| request.path.starts_with(prefix));
    ensure!(
        path("/v1/messages"),
        "Claude sent no /v1/messages request on the socket"
    );
    if mode == ProxyMode::Socket {
        ensure!(
            path("/api/claude_code/policy_limits"),
            "Claude did not fetch policy_limits on the socket"
        );
    }
    ensure!(
        output.contains(REPLY),
        "Claude did not print the stand-in's reply"
    );
    Ok(())
}

/// Whether what the stand-in saw is omp on the shared login: its turn's
/// request, with no credential but the extension's placeholder, and the reply
/// printed.
pub(crate) fn judge_omp(seen: &[Seen], output: &str) -> Result<()> {
    let placeholder = crate::claude_proxy::OMP_PLACEHOLDER;
    for request in seen {
        if let Some(credential) = &request.authorization {
            ensure!(
                credential == &format!("Bearer {placeholder}") || credential == placeholder,
                "omp sent a credential other than its placeholder on {} {}",
                request.method,
                request.path
            );
        }
    }
    ensure!(
        seen.iter()
            .any(|request| request.method == "POST" && request.path.starts_with("/v1/messages")),
        "omp sent no /v1/messages request on the socket"
    );
    ensure!(
        output.contains(REPLY),
        "omp did not print the stand-in's reply"
    );
    Ok(())
}

/// The stand-in, listening in `scratch` (a private folder, removed after).
pub struct Stand {
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Stand {
    pub fn start(scratch: &Path) -> Result<Self> {
        std::fs::create_dir_all(scratch)?;
        std::fs::set_permissions(scratch, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        // Claude's socket, and Codex's that a sandbox's login bridge pipes to.
        for name in [
            crate::claude_proxy::SOCKET,
            vendetta_base::proxies::CODEX_SOCKET,
        ] {
            let socket = scratch.join(name);
            let _ = std::fs::remove_file(&socket);
            let listener = UnixListener::bind(&socket)
                .with_context(|| format!("The Claude proxy check's socket {}", socket.display()))?;
            let seen = seen.clone();
            vendetta_instance::Builder::new()
                .name("proxy check".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let seen = seen.clone();
                        vendetta_instance::spawn(move || {
                            let _ = serve(stream, &seen);
                        });
                    }
                })?;
        }
        Ok(Self { seen })
    }

    /// Runs image `tag`'s Claude against the stand-in in `scratch`.
    pub fn check(
        &self,
        runtime: &Runtime,
        tag: &str,
        mode: ProxyMode,
        scratch: &Path,
    ) -> Result<()> {
        use super::provisioner::{CLAUDE, VENDETTA, check_binds};
        let forward = format!("{VENDETTA} claude-forward & sleep 1; exec {CLAUDE} -p ok");
        let (entrypoint, args): (&str, Vec<&str>) = match mode {
            ProxyMode::Socket => (CLAUDE, vec!["-p", "ok"]),
            ProxyMode::Token => ("/bin/sh", vec!["-c", &forward]),
        };
        let output = runtime.run_once(super::provisioner::RunOnce {
            user: runtime.image_user()?,
            image: tag,
            entrypoint,
            args: &args,
            binds: check_binds(scratch),
            volumes: Vec::new(),
            network: false,
            deadline: Duration::from_secs(120),
        })?;
        let text = format!("{}{}", output.stdout, output.stderr);
        let seen = self.seen.lock().unwrap().clone();
        let judged = judge(mode, &seen, &output.stdout);
        ensure!(
            output.success() || judged.is_ok(),
            "Claude exited with code {} in the check: {}",
            output.code,
            last(&text)
        );
        judged
    }
}

impl Stand {
    /// Runs image `tag`'s omp, its extension installed as a sandbox's start
    /// installs it and launched as a sandbox's worker launches it
    /// (`claude_login_environment`), against the stand-in in `scratch`.
    pub(crate) fn check_omp(&self, runtime: &Runtime, tag: &str, scratch: &Path) -> Result<()> {
        use super::provisioner::{VENDETTA, check_binds};
        let socket = Path::new(vendetta_base::proxies::LINK).join(crate::claude_proxy::SOCKET);
        let environment = crate::claude_proxy::claude_login_environment("omp", &socket);
        let script = format!(
            "{VENDETTA} install omp >/dev/null && exec env {} omp --model {OMP_MODEL} -p ok",
            environment.join(" ")
        );
        self.seen.lock().unwrap().clear();
        let output = runtime.run_once(super::provisioner::RunOnce {
            user: runtime.image_user()?,
            image: tag,
            entrypoint: "/bin/sh",
            args: &["-c", &script],
            binds: check_binds(scratch),
            volumes: Vec::new(),
            network: false,
            deadline: Duration::from_secs(120),
        })?;
        let seen = self.seen.lock().unwrap().clone();
        let judged = judge_omp(&seen, &output.stdout);
        ensure!(
            output.success() || judged.is_ok(),
            "omp exited with code {} in the check: {}",
            output.code,
            last(&format!("{}{}", output.stdout, output.stderr))
        );
        judged
    }
}

impl Stand {
    /// Runs image `tag`'s Codex, launched as a sandbox's worker launches it
    /// on its login bridge (`codex_login_environment`, `codex_login_arguments`),
    /// against the stand-in in `scratch`: a relay in the check stands in for
    /// the bridge, piping loopback to the link's `codex.sock`.
    pub(crate) fn check_codex(&self, runtime: &Runtime, tag: &str, scratch: &Path) -> Result<()> {
        use super::provisioner::check_binds;
        let bridge = crate::login_bridge::Bridge {
            port: CODEX_PORT,
            codex_key: CODEX_KEY.into(),
            agy_key: String::new(),
        };
        let socket =
            Path::new(vendetta_base::proxies::LINK).join(vendetta_base::proxies::CODEX_SOCKET);
        let relay = format!(
            "import socket, threading\n\
             def pipe(a, b):\n\
             \x20   try:\n\
             \x20       while data := a.recv(65536): b.sendall(data)\n\
             \x20   except OSError: pass\n\
             \x20   try: b.shutdown(socket.SHUT_WR)\n\
             \x20   except OSError: pass\n\
             server = socket.create_server((\"127.0.0.1\", {CODEX_PORT}))\n\
             while True:\n\
             \x20   client, _ = server.accept()\n\
             \x20   upstream = socket.socket(socket.AF_UNIX)\n\
             \x20   upstream.connect(\"{}\")\n\
             \x20   for ends in ((client, upstream), (upstream, client)):\n\
             \x20       threading.Thread(target=pipe, args=ends, daemon=True).start()\n",
            socket.display()
        );
        let quote = |words: &[String]| {
            words
                .iter()
                .map(|word| format!("'{}'", word.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let script = format!(
            "python3 -c {} & sleep 1; export CODEX_HOME=$(mktemp -d); exec env {} codex exec --ephemeral \
             --skip-git-repo-check -c 'otel.metrics_exporter=\"none\"' {} ok",
            quote(&[relay]),
            quote(&crate::login_bridge::codex_login_environment(&bridge)),
            quote(&crate::login_bridge::codex_login_arguments(&bridge)),
        );
        self.seen.lock().unwrap().clear();
        let output = runtime.run_once(super::provisioner::RunOnce {
            user: runtime.image_user()?,
            image: tag,
            entrypoint: "/bin/sh",
            args: &["-c", &script],
            binds: check_binds(scratch),
            volumes: Vec::new(),
            network: false,
            deadline: Duration::from_secs(120),
        })?;
        let seen = self.seen.lock().unwrap().clone();
        let judged = judge_codex(&seen, &output.stdout);
        ensure!(
            output.success() || judged.is_ok(),
            "Codex exited with code {} in the check: {}",
            output.code,
            last(&format!("{}{}", output.stdout, output.stderr))
        );
        judged
    }
}

/// Codex's check: its key on the relay standing in for a sandbox's bridge.
const CODEX_PORT: u16 = 41455;
const CODEX_KEY: &str = "at-vendetta-check";

/// Whether what the stand-in saw is Codex on the bridge's base URLs: its turn,
/// only the key it was given, and the reply printed.
pub(crate) fn judge_codex(seen: &[Seen], output: &str) -> Result<()> {
    for request in seen {
        if let Some(credential) = &request.authorization {
            ensure!(
                credential == &format!("Bearer {CODEX_KEY}"),
                "Codex sent a credential other than its key on {} {}",
                request.method,
                request.path
            );
        }
    }
    ensure!(
        seen.iter()
            .any(|request| request.method == "POST"
                && request.path == "/backend-api/codex/responses"),
        "Codex sent no /backend-api/codex/responses request on the socket"
    );
    ensure!(
        output.contains(REPLY),
        "Codex did not print the stand-in's reply"
    );
    Ok(())
}

/// The model omp's check asks for: one omp's bundled catalog has.
const OMP_MODEL: &str = "anthropic/claude-haiku-4-5";

/// A short private folder for the check's socket: Unix socket paths are
/// short, and the state folder may be deep.
pub fn scratch() -> std::path::PathBuf {
    let base = vendetta_protocol_rt::runtime_directory().unwrap_or_else(std::env::temp_dir);
    base.join(format!("mxcheck-{}", std::process::id()))
}

/// A check's output for its error: whole up to 2000 characters, else its first
/// 500 and its last 1500, where the error is.
fn last(text: &str) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= 2000 {
        return text.to_owned();
    }
    let head: String = text.chars().take(500).collect();
    let tail: String = text.chars().skip(count - 1500).collect();
    format!("{head}\n…\n{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(path: &str, authorization: Option<&str>) -> Seen {
        Seen {
            method: "GET".into(),
            path: path.into(),
            authorization: authorization.map(str::to_owned),
        }
    }

    #[test]
    fn the_judge_wants_the_reply_the_policy_and_only_the_placeholder() {
        let good = [
            seen("/api/claude_code/policy_limits", None),
            seen("/v1/messages?beta=true", Some("Bearer ssh-placeholder")),
        ];
        judge(ProxyMode::Socket, &good, REPLY).unwrap();
        assert!(judge(ProxyMode::Socket, &good, "nothing").is_err());
        assert!(judge(ProxyMode::Socket, &good[1..], REPLY).is_err());
        judge(
            ProxyMode::Token,
            &good[1..2]
                .iter()
                .map(|s| Seen {
                    authorization: Some("Bearer vendetta-proxy".into()),
                    ..s.clone()
                })
                .collect::<Vec<_>>(),
            REPLY,
        )
        .unwrap();
        let leaked = [
            good[0].clone(),
            seen("/v1/messages", Some("Bearer sk-ant-oat01-x")),
        ];
        assert!(judge(ProxyMode::Socket, &leaked, REPLY).is_err());
    }

    #[test]
    fn omps_judge_wants_its_turn_and_only_its_placeholder() {
        let placeholder = format!("Bearer {}", crate::claude_proxy::OMP_PLACEHOLDER);
        let turn = Seen {
            method: "POST".into(),
            path: "/v1/messages?beta=true".into(),
            authorization: Some(placeholder.clone()),
        };
        judge_omp(
            &[seen("/v1/models", Some(&placeholder)), turn.clone()],
            REPLY,
        )
        .unwrap();
        assert!(judge_omp(std::slice::from_ref(&turn), "nothing").is_err());
        assert!(judge_omp(&[seen("/v1/models", Some(&placeholder))], REPLY).is_err());
        let leaked = Seen {
            authorization: Some("Bearer sk-ant-oat01-own".into()),
            ..turn
        };
        assert!(judge_omp(&[leaked], REPLY).is_err());
    }

    #[test]
    fn codexs_judge_wants_its_turn_and_only_its_key() {
        let turn = Seen {
            method: "POST".into(),
            path: "/backend-api/codex/responses".into(),
            authorization: Some(format!("Bearer {CODEX_KEY}")),
        };
        judge_codex(std::slice::from_ref(&turn), REPLY).unwrap();
        assert!(judge_codex(std::slice::from_ref(&turn), "nothing").is_err());
        assert!(judge_codex(&[], REPLY).is_err());
        let leaked = Seen {
            authorization: Some("Bearer other".into()),
            ..turn
        };
        assert!(judge_codex(&[leaked], REPLY).is_err());
    }

    #[test]
    fn the_stand_in_streams_when_asked() {
        let (_, kind, body) = answer("POST", "/v1/messages?beta=true", br#"{"stream":true}"#);
        assert_eq!(kind, "text/event-stream");
        assert!(body.contains(REPLY) && body.contains("message_stop"));
        let (_, kind, body) = answer("POST", "/v1/messages", b"{}");
        assert_eq!(kind, "application/json");
        assert!(body.contains(REPLY));
        assert_eq!(answer("GET", "/api/oauth/profile", b"").0, 404);
    }
}
