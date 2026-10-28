//! The ChatGPT subscription's dictation endpoint, as Codex Desktop calls it,
//! with an explicit subscription token source and never paid API credentials.
use crate::{Audio, Transcriber, http};
use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use muxscope_credentials::TokenSource;
use serde::Deserialize;
use std::{
    sync::atomic::AtomicBool,
    time::{SystemTime, UNIX_EPOCH},
};

const ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
const MAX_TOKEN_BYTES: usize = 16 * 1024;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Resolved for each upload; no implicit Codex auth-file lookup.
    pub token: TokenSource,
    pub language: Option<String>,
    #[serde(default = "crate::default_timeout")]
    pub timeout_seconds: u64,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        crate::validate_timeout(self.timeout_seconds)?;
        crate::validate_language(self.language.as_deref())?;
        self.token.validate()
    }
}

pub(crate) struct ChatGpt {
    settings: Settings,
    agent: ureq::Agent,
    endpoint: String,
}

impl ChatGpt {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            agent: http::agent(settings.timeout_seconds, true),
            endpoint: ENDPOINT.into(),
        }
    }

    fn upload(
        &self,
        wav: &[u8],
        stop: &AtomicBool,
        deadline: std::time::Instant,
    ) -> Result<String> {
        crate::check_running(stop, deadline)?;
        let token = self
            .settings
            .token
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)?;
        let account = account_from_jwt(&token)?;
        let mut fields = Vec::new();
        if let Some(language) = &self.settings.language {
            fields.push(("language", language.as_str()));
        }
        http::upload(
            &self.agent,
            http::Upload {
                endpoint: &self.endpoint,
                headers: vec![
                    (
                        "Authorization",
                        http::secret(
                            &format!("Bearer {token}"),
                            "ChatGPT subscription access token",
                        )?,
                    ),
                    ("originator", "Codex Desktop".try_into()?),
                    (
                        "User-Agent",
                        "Codex Desktop/26.721 (Windows; x64)".try_into()?,
                    ),
                    (
                        "ChatGPT-Account-Id",
                        http::secret(&account, "ChatGPT account identity")?,
                    ),
                ],
                fields,
            },
            wav,
            stop,
            deadline,
        )
    }

    #[cfg(test)]
    fn for_test(settings: &Settings, address: std::net::SocketAddr) -> Result<Self> {
        ensure!(
            address.ip().is_loopback(),
            "Transcription test endpoint must be loopback"
        );
        settings.validate()?;
        Ok(Self {
            settings: settings.clone(),
            agent: http::agent(settings.timeout_seconds, false),
            endpoint: format!("http://{address}/backend-api/transcribe"),
        })
    }
}

impl Transcriber for ChatGpt {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        let deadline = crate::deadline(self.settings.timeout_seconds);
        let wav = audio.into_wav(stop, deadline)?;
        self.upload(&wav, stop, deadline)
    }
}

#[derive(Deserialize)]
struct Claims {
    exp: u64,
    #[serde(rename = "https://api.openai.com/auth")]
    auth: Option<AccountClaim>,
}
#[derive(Deserialize)]
struct AccountClaim {
    chatgpt_account_id: Option<String>,
}

fn account_from_jwt(token: &str) -> Result<String> {
    ensure!(
        !token.is_empty()
            && token.len() <= MAX_TOKEN_BYTES
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "ChatGPT subscription access token is invalid"
    );
    let mut parts = token.split('.');
    let header = parts.next().unwrap_or_default();
    let payload = parts.next().unwrap_or_default();
    let signature = parts.next().unwrap_or_default();
    ensure!(
        !header.is_empty()
            && !payload.is_empty()
            && !signature.is_empty()
            && parts.next().is_none(),
        "ChatGPT subscription access token is invalid"
    );
    let header_bytes = URL_SAFE_NO_PAD
        .decode(header)
        .map_err(|_| anyhow!("ChatGPT subscription access token is invalid"))?;
    let header: serde_json::Value = serde_json::from_slice(&header_bytes)
        .map_err(|_| anyhow!("ChatGPT subscription access token is invalid"))?;
    ensure!(
        header.is_object(),
        "ChatGPT subscription access token is invalid"
    );
    URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| anyhow!("ChatGPT subscription access token is invalid"))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| anyhow!("ChatGPT subscription token claims are invalid"))?;
    let claims: Claims = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow!("ChatGPT subscription token claims are invalid"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| anyhow!("Could not check subscription token expiration"))?
        .as_secs();
    ensure!(
        claims.exp > now,
        "ChatGPT subscription access token has expired"
    );
    let account = claims
        .auth
        .and_then(|auth| auth.chatgpt_account_id)
        .ok_or_else(|| anyhow!("ChatGPT account identity is missing"))?;
    ensure!(
        !account.is_empty()
            && account.len() <= 256
            && account.bytes().all(|b| b.is_ascii_graphic()),
        "ChatGPT account identity is invalid"
    );
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tests::fixture_wav;
    use crate::http::tests::{accept, fields, read_request, serve};
    use std::{
        io::{ErrorKind, Write},
        net::TcpListener,
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    fn fixture_source(file: &Path) -> TokenSource {
        TokenSource::Command {
            command: vec!["cat".into(), file.to_str().unwrap().into()],
        }
    }

    fn fixture_claims(claims: serde_json::Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let signature = URL_SAFE_NO_PAD.encode(b"synthetic-signature");
        format!("{header}.{payload}.{signature}")
    }

    fn fixture_token(account: &str) -> String {
        fixture_claims(serde_json::json!({
            "exp": 4_102_444_800u64,
            "https://api.openai.com/auth": {"chatgpt_account_id": account}
        }))
    }

    fn settings(token: TokenSource) -> Settings {
        Settings {
            token,
            language: None,
            timeout_seconds: 60,
        }
    }

    fn upload(backend: &ChatGpt, stop: bool, within: Duration) -> Result<String> {
        backend.upload(
            &fixture_wav(),
            &AtomicBool::new(stop),
            Instant::now() + within,
        )
    }

    #[test]
    fn native_protocol_streams_audio_and_reloads_credentials() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        let (address, server) = serve(
            2,
            200,
            r#"{"text":"  /cancel as literal dictation  "}"#.into(),
        );
        let backend = ChatGpt::for_test(
            &Settings {
                language: Some("en".into()),
                ..settings(fixture_source(&path))
            },
            address,
        )
        .unwrap();
        let credentials = [
            (fixture_token("account-first"), "account-first"),
            (fixture_token("account-second"), "account-second"),
        ];
        for (token, _) in &credentials {
            std::fs::write(&path, token).unwrap();
            assert_eq!(
                upload(&backend, false, Duration::from_secs(3)).unwrap(),
                "/cancel as literal dictation"
            );
        }
        let requests = server.join().unwrap();
        for ((headers, body), (token, account)) in requests.iter().zip(&credentials) {
            let lower = headers.to_ascii_lowercase();
            assert!(headers.starts_with("POST /backend-api/transcribe HTTP/1.1\r\n"));
            assert!(headers.contains(&format!("Bearer {token}\r\n")));
            assert!(lower.contains(&format!("chatgpt-account-id: {account}\r\n")));
            assert!(lower.contains("originator: codex desktop\r\n"));
            assert!(lower.contains("user-agent: codex desktop/26.721 (windows; x64)\r\n"));
            assert_eq!(
                fields(headers, body, &fixture_wav()),
                [("language".to_owned(), "en".to_owned())]
            );
        }
    }

    #[test]
    fn redirects_errors_and_large_responses_do_not_leak_or_retry() {
        for status in [302, 401, 429, 500, 200] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("token");
            let token = fixture_token("private-account");
            std::fs::write(&path, &token).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
            redirect.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            let location = redirect.local_addr().unwrap();
            let server = thread::spawn(move || {
                let mut stream = accept(&listener);
                read_request(&mut stream);
                // A valid oversized success body must fail because of the byte
                // limit, not merely because a short or malformed body fails JSON.
                let body = if status == 200 {
                    serde_json::json!({"text":"ok","padding":"x".repeat(512 * 1024)}).to_string()
                } else {
                    "private-provider-detail".into()
                };
                write!(stream, "HTTP/1.1 {status} Response\r\nLocation: http://{location}/secret\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                let _ = stream.write_all(body.as_bytes());
                listener.set_nonblocking(true).unwrap();
                listener
            });
            let backend = ChatGpt::for_test(&settings(fixture_source(&path)), address).unwrap();
            let error = upload(&backend, false, Duration::from_secs(3)).unwrap_err();
            let rendered = format!("{error:#}");
            assert!(!rendered.contains(&token) && !rendered.contains("private-provider-detail"));
            assert_eq!(redirect.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
            assert_eq!(
                server.join().unwrap().accept().unwrap_err().kind(),
                ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn stalled_service_is_bounded_by_the_operation_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        std::fs::write(&path, fixture_token("account")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let backend = ChatGpt::for_test(
            &settings(fixture_source(&path)),
            listener.local_addr().unwrap(),
        )
        .unwrap();
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let mut stream = accept(&listener);
            read_request(&mut stream);
            let _ = hold.recv_timeout(Duration::from_secs(5));
        });
        let start = Instant::now();
        // The deadline covers running the token command, which a Mac may
        // check before its first run.
        let result = upload(&backend, false, Duration::from_secs(1));
        let elapsed = start.elapsed();
        let _ = release.send(());
        server.join().unwrap();
        assert!(result.is_err());
        assert!(elapsed < Duration::from_secs(3));
    }

    #[test]
    fn invalid_subscription_tokens_never_upload_or_leak() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let backend = ChatGpt::for_test(
            &settings(fixture_source(&path)),
            listener.local_addr().unwrap(),
        )
        .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut tokens = vec![
            "sk-private-api-key".into(),
            "header.invalid-json.signature".into(),
            fixture_claims(serde_json::json!({"exp": 4_102_444_800u64})),
            fixture_claims(serde_json::json!({
                "https://api.openai.com/auth": {"chatgpt_account_id": "private-account"}
            })),
        ];
        for exp in [0, now] {
            tokens.push(fixture_claims(serde_json::json!({
                "exp": exp,
                "https://api.openai.com/auth": {"chatgpt_account_id": "private-account"}
            })));
        }
        for account in [
            "".to_owned(),
            " ".into(),
            "private-account\r\nInjected: yes".into(),
            "private-é".into(),
            "a".repeat(257),
        ] {
            tokens.push(fixture_token(&account));
        }
        let valid = fixture_token("private-account");
        tokens.push(format!(
            "eA.{}.c2ln",
            URL_SAFE_NO_PAD.encode(
                serde_json::json!({
                    "exp": 4_102_444_800u64,
                    "https://api.openai.com/auth": {"chatgpt_account_id": "private-account"}
                })
                .to_string()
            )
        ));
        tokens.extend([
            format!("{valid}.extra"),
            format!(".{valid}"),
            format!("{valid}\nInjected: yes"),
            "x".repeat(MAX_TOKEN_BYTES + 1),
        ]);
        for token in tokens {
            std::fs::write(&path, &token).unwrap();
            let error = upload(&backend, false, Duration::from_secs(3)).unwrap_err();
            let rendered = format!("{error:#}");
            assert!(!rendered.contains(&token) && !rendered.contains("private-"));
            assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        }
    }

    #[test]
    fn failed_or_late_token_lookup_never_uploads() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private-token");
        std::fs::write(&path, fixture_token("account")).unwrap();
        let script = directory.path().join("lookup.sh");
        std::fs::write(&script, "sleep 1\ncat \"$1\"\n").unwrap();
        let failure = directory.path().join("failure.sh");
        std::fs::write(&failure, "cat \"$1\"\nprintf private-detail >&2\nexit 1\n").unwrap();
        let sources = [
            fixture_source(&directory.path().join("private-missing-token")),
            TokenSource::Command {
                command: vec![
                    "sh".into(),
                    failure.to_str().unwrap().into(),
                    path.to_str().unwrap().into(),
                ],
            },
            TokenSource::Command {
                command: vec![
                    "sh".into(),
                    script.to_str().unwrap().into(),
                    path.to_str().unwrap().into(),
                ],
            },
        ];
        for source in sources {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let backend =
                ChatGpt::for_test(&settings(source), listener.local_addr().unwrap()).unwrap();
            let start = Instant::now();
            let error = upload(&backend, false, Duration::from_millis(100)).unwrap_err();
            assert!(start.elapsed() < Duration::from_secs(1));
            assert!(!format!("{error:#}").contains("private-"));
            assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        }
    }

    #[test]
    fn account_identity_accepts_its_exact_size_limit() {
        let account = "a".repeat(256);
        assert_eq!(account_from_jwt(&fixture_token(&account)).unwrap(), account);
    }

    #[test]
    fn config_cannot_redirect_credentials_or_inject_multipart_fields() {
        let valid = settings(TokenSource::Command {
            command: vec!["cat".into()],
        });
        valid.validate().unwrap();
        for timeout_seconds in [0, 301] {
            assert!(
                Settings {
                    timeout_seconds,
                    ..valid.clone()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Settings {
                language: Some("en\r\n--boundary".into()),
                ..valid.clone()
            }
            .validate()
            .is_err()
        );
        assert!(ChatGpt::for_test(&valid, "192.0.2.1:80".parse().unwrap()).is_err());
    }

    #[test]
    fn cancellation_prevents_audio_upload() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        std::fs::write(&path, fixture_token("account")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let backend = ChatGpt::for_test(
            &settings(fixture_source(&path)),
            listener.local_addr().unwrap(),
        )
        .unwrap();
        assert!(upload(&backend, true, Duration::from_secs(1)).is_err());
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}
