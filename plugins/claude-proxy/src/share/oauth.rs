//! The admin's own sign-in to an HTTP MCP server, as Claude keeps it in its
//! credentials file (`mcpOAuth`): the access token sent to that server when
//! the bridge forwards to it, refreshed here with the stored refresh token
//! and client when it is about to expire, and written back the way Claude
//! writes it, under Claude's own locks, so the admin's Claude keeps working.
//! Tokens stay in this process: never sent to a target, logged, or put in an
//! error.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

/// A token this close to its expiry is refreshed first, as Claude does.
const EARLY_MS: u64 = 300_000;
/// Claude's lock on writes to its credentials file, and when it is stale.
const STORAGE_LOCK: &str = ".storage-write.lock";
const STORAGE_STALE: Duration = Duration::from_secs(15);
const STORAGE_WAIT: Duration = Duration::from_secs(10);
/// Claude's lock on one server's refresh, and when it is stale.
const REFRESH_STALE: Duration = Duration::from_secs(60);
const REFRESH_WAIT: Duration = Duration::from_secs(30);
/// Each request of a refresh: metadata, then the token. Both fit well inside
/// [`REFRESH_STALE`], so a held lock never looks stale to Claude.
const REQUEST: Duration = Duration::from_secs(15);
const MAX_BODY: u64 = 256 * 1024;
/// A refresh that failed is not tried again with the same refresh token for
/// this long, so the targets' bridges, each trying every half minute, never
/// hammer the token endpoint or this log; a new sign-in is tried at once.
const FAILED_FOR: Duration = Duration::from_secs(600);

/// Why the admin's sign-in can't be used now.
#[derive(Debug)]
pub struct SignIn;

/// The key Claude files a server's sign-in under: its name and the first 16
/// hex digits of the SHA-256 of `{type, url, headers}` as JavaScript prints it.
pub fn key(name: &str, definition: &Value) -> String {
    // In that order, as `JSON.stringify` keeps it; an absent field is left out.
    let mut text = String::from("{");
    for field in ["type", "url"] {
        if let Some(value) = definition.get(field).filter(|value| !value.is_null()) {
            text.push_str(&format!("{}:{value},", json!(field)));
        }
    }
    let headers = definition
        .get("headers")
        .filter(|headers| headers.is_object())
        // serde_json keeps keys sorted, so several headers match Claude's key
        // only when the config has them sorted; a signed-in server has none.
        .map_or_else(|| "{}".to_owned(), Value::to_string);
    text.push_str(&format!("\"headers\":{headers}}}"));
    let digest = super::inventory::hex(&Sha256::digest(text.as_bytes()));
    format!("{name}|{}", &digest[..16])
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn read(path: &Path) -> Result<Value> {
    match std::fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(error) => Err(error).context("Read Claude's credentials file"),
        Ok(raw) => serde_json::from_slice(&raw).context("Claude's credentials file is not JSON"),
    }
}

/// An entry's access token while it is good for [`EARLY_MS`] more.
fn fresh(entry: &Value) -> Option<String> {
    let token = entry["accessToken"]
        .as_str()
        .filter(|token| !token.is_empty())?;
    match entry["expiresAt"].as_u64() {
        Some(expires) if expires <= now_ms() + EARLY_MS => None,
        _ => Some(token.to_owned()),
    }
}

/// A lock as Claude's lockfile library takes it: a folder made beside the
/// file, taken over once its change time is older than `stale`.
struct Lock(PathBuf);

impl Lock {
    fn take(path: PathBuf, stale: Duration, wait: Duration) -> Result<Self> {
        let deadline = Instant::now() + wait;
        let mut pause = Duration::from_millis(100);
        loop {
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let old = std::fs::metadata(&path)
                        .and_then(|meta| meta.modified())
                        .ok()
                        .and_then(|at| at.elapsed().ok())
                        .is_some_and(|age| age > stale);
                    if old {
                        let _ = std::fs::remove_dir(&path);
                        continue;
                    }
                }
                Err(error) => return Err(error).context("Take Claude's lock"),
            }
            ensure!(Instant::now() < deadline, "Claude's lock stayed taken");
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(1));
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Claude's credentials file, shared by every bridge of this plugin.
pub struct Store {
    path: PathBuf,
    /// One refresh at a time here; Claude's lock covers other processes.
    refreshing: Mutex<()>,
    /// Each server's last failed refresh: its refresh token's digest, and when.
    failed: Mutex<std::collections::HashMap<String, (String, Instant)>>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            refreshing: Mutex::new(()),
            failed: Mutex::default(),
        }
    }

    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// Whether the admin has a sign-in stored for the server at all.
    pub fn signed_in(&self, key: &str) -> bool {
        read(&self.path).is_ok_and(|file| {
            let entry = &file["mcpOAuth"][key];
            entry["accessToken"].as_str().is_some_and(|t| !t.is_empty())
                || entry["refreshToken"]
                    .as_str()
                    .is_some_and(|t| !t.is_empty())
        })
    }

    /// The access token for the server: the stored one while fresh, else
    /// refreshed. `stale` is a token the server refused, refreshed even if
    /// its expiry says it is fresh.
    pub fn token(&self, key: &str, url: &str, stale: Option<&str>) -> Result<String, SignIn> {
        let usable = |entry: &Value| fresh(entry).filter(|token| Some(token.as_str()) != stale);
        let file = read(&self.path).map_err(|_| SignIn)?;
        if let Some(token) = usable(&file["mcpOAuth"][key]) {
            return Ok(token);
        }
        let _here = self
            .refreshing
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let name = key.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let _refresh = Lock::take(
            self.dir().join(format!("mcp-refresh-{name}.lock.lock")),
            REFRESH_STALE,
            REFRESH_WAIT,
        )
        .map_err(|error| {
            eprintln!("vendetta-claude-proxy: {}: {error:#}", server_name(key));
            SignIn
        })?;
        // Claude, or another bridge, may have refreshed it meanwhile.
        let file = read(&self.path).map_err(|_| SignIn)?;
        let entry = &file["mcpOAuth"][key];
        if let Some(token) = usable(entry) {
            return Ok(token);
        }
        let tried = super::inventory::hex(&Sha256::digest(
            entry["refreshToken"]
                .as_str()
                .unwrap_or_default()
                .as_bytes(),
        ));
        let mut failed = self
            .failed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if failed
            .get(key)
            .is_some_and(|(digest, at)| *digest == tried && at.elapsed() < FAILED_FOR)
        {
            return Err(SignIn);
        }
        failed.remove(key);
        drop(failed);
        let client_secret = entry["clientSecret"]
            .as_str()
            .or(file["mcpOAuthClientConfig"][key]["clientSecret"].as_str())
            .map(str::to_owned);
        let granted = refresh(entry, url, client_secret.as_deref()).map_err(|error| {
            self.failed
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(key.to_owned(), (tried.clone(), Instant::now()));
            eprintln!(
                "vendetta-claude-proxy: {}: refresh the sign-in: {error:#}",
                server_name(key)
            );
            SignIn
        })?;
        let access = granted.access.clone();
        self.save(key, granted).map_err(|error| {
            eprintln!(
                "vendetta-claude-proxy: {}: save the refreshed sign-in: {error:#}",
                server_name(key)
            );
            SignIn
        })?;
        Ok(access)
    }

    /// Writes a refreshed sign-in into the file as Claude does: under its
    /// lock, into what the file holds then, the rest left as it is.
    fn save(&self, key: &str, granted: Granted) -> Result<()> {
        let _lock = Lock::take(self.dir().join(STORAGE_LOCK), STORAGE_STALE, STORAGE_WAIT)?;
        let mut file = read(&self.path)?;
        ensure!(
            file.is_object(),
            "Claude's credentials file is not an object"
        );
        if !file["mcpOAuth"].is_object() {
            file["mcpOAuth"] = json!({});
        }
        let entry = &mut file["mcpOAuth"][key];
        ensure!(entry.is_object(), "The sign-in was removed meanwhile");
        entry["accessToken"] = json!(granted.access);
        if let Some(refresh) = granted.refresh {
            entry["refreshToken"] = json!(refresh);
        }
        entry["expiresAt"] = match granted.expires_in {
            Some(seconds) => json!(now_ms() + seconds * 1000),
            None => Value::Null,
        };
        if entry["expiresAt"].is_null() {
            entry.as_object_mut().unwrap().remove("expiresAt");
        }
        if let Some(scope) = granted.scope {
            entry["scope"] = json!(scope);
        }
        let text = serde_json::to_vec(&file)?;
        let temporary = self
            .dir()
            .join(format!(".credentials.json.vendetta-{}", std::process::id()));
        let written = (|| -> std::io::Result<()> {
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temporary)?;
            out.write_all(&text)?;
            out.sync_all()?;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
            std::fs::rename(&temporary, &self.path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written.context("Write Claude's credentials file")
    }
}

/// The server's name in a key, for this plugin's log.
fn server_name(key: &str) -> &str {
    key.split('|').next().unwrap_or(key)
}

struct Granted {
    access: String,
    refresh: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
}

/// http only to loopback, for tests; anything else is https.
fn checked(url: &str) -> Result<&str> {
    if let Some(rest) = url.strip_prefix("http://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once(':').map_or(host, |(host, _)| host);
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let loopback = host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        ensure!(loopback, "A sign-in URL is http:// off loopback");
        return Ok(url);
    }
    ensure!(url.starts_with("https://"), "A sign-in URL is not https://");
    Ok(url)
}

fn agent() -> ureq::Agent {
    ureq::Agent::new_with_config(vendetta_http::strict(REQUEST).build())
}

fn json_body(response: &mut ureq::http::Response<ureq::Body>) -> Result<Value> {
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_string()
        .map_err(|_| anyhow::anyhow!("The answer could not be read"))?;
    serde_json::from_str(&text).map_err(|_| anyhow::anyhow!("The answer is not JSON"))
}

/// The authorization server's metadata: from the URL Claude found it at,
/// else its well-known places under the authorization server.
fn metadata(agent: &ureq::Agent, entry: &Value) -> Result<Value> {
    let state = &entry["discoveryState"];
    let mut places = Vec::new();
    if let Some(url) = state["authServerMetadataUrl"].as_str() {
        places.push(url.to_owned());
    }
    if let Some(server) = state["authorizationServerUrl"].as_str() {
        let server = server.trim_end_matches('/');
        let (origin, path) = match server.split_once("://") {
            Some((scheme, rest)) => match rest.find('/') {
                Some(at) => (format!("{scheme}://{}", &rest[..at]), &rest[at..]),
                None => (server.to_owned(), ""),
            },
            None => bail!("The authorization server's URL"),
        };
        places.push(format!(
            "{origin}/.well-known/oauth-authorization-server{path}"
        ));
        places.push(format!("{origin}/.well-known/openid-configuration{path}"));
        places.push(format!("{server}/.well-known/openid-configuration"));
    }
    for place in places {
        let Ok(place) = checked(&place) else {
            continue;
        };
        let Ok(mut response) = agent.get(place).header("Accept", "application/json").call() else {
            continue;
        };
        if response.status().is_success()
            && let Ok(found) = json_body(&mut response)
            && found["token_endpoint"].is_string()
        {
            return Ok(found);
        }
    }
    bail!("The authorization server's metadata could not be found")
}

/// One refresh-token grant, as the MCP client Claude uses sends it: the
/// server's URL as `resource`, the client authenticated as the metadata
/// allows.
fn refresh(entry: &Value, url: &str, client_secret: Option<&str>) -> Result<Granted> {
    let refresh_token = entry["refreshToken"]
        .as_str()
        .filter(|token| !token.is_empty())
        .context("No refresh token is stored: the admin signs in again")?;
    let client_id = entry["clientId"]
        .as_str()
        .context("No client is stored for the sign-in")?;
    let agent = agent();
    let found = metadata(&agent, entry)?;
    let endpoint = checked(found["token_endpoint"].as_str().unwrap_or_default())?;
    let methods: Vec<&str> = found["token_endpoint_auth_methods_supported"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut form = vec![
        ("grant_type", "refresh_token".to_owned()),
        ("refresh_token", refresh_token.to_owned()),
        ("resource", url.to_owned()),
    ];
    let mut request = agent.post(endpoint).header("Accept", "application/json");
    match client_secret {
        Some(secret) if methods.is_empty() || methods.contains(&"client_secret_basic") => {
            use base64::Engine;
            let pair = format!("{}:{}", form_encode(client_id), form_encode(secret));
            let encoded = base64::engine::general_purpose::STANDARD.encode(pair);
            request = request.header("Authorization", format!("Basic {encoded}"));
        }
        Some(secret) => {
            form.push(("client_id", client_id.to_owned()));
            form.push(("client_secret", secret.to_owned()));
        }
        None => form.push(("client_id", client_id.to_owned())),
    }
    let mut response = request
        .send_form(form.iter().map(|(name, value)| (*name, value.as_str())))
        .map_err(|_| anyhow::anyhow!("The token endpoint could not be reached"))?;
    let status = response.status().as_u16();
    let answer = json_body(&mut response).unwrap_or_default();
    if !(200..300).contains(&status) {
        // Only the error's code: a description could echo what was sent.
        let code = answer["error"]
            .as_str()
            .filter(|code| code.len() <= 64 && code.bytes().all(|b| b.is_ascii_graphic()))
            .unwrap_or("no error code");
        bail!("The token endpoint refused the refresh (HTTP {status}, {code})");
    }
    let access = answer["access_token"]
        .as_str()
        .filter(|token| !token.is_empty() && !token.contains(['\r', '\n']))
        .context("The token endpoint gave no access token")?;
    Ok(Granted {
        access: access.to_owned(),
        refresh: answer["refresh_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_owned),
        expires_in: answer["expires_in"]
            .as_u64()
            .or_else(|| answer["expires_in"].as_str()?.parse().ok()),
        scope: answer["scope"].as_str().map(str::to_owned),
    })
}

/// `application/x-www-form-urlencoded`, as client credentials in Basic are.
fn form_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'*' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_claudes() {
        let definition = json!({"type": "http", "url": "https://shop.example/mcp"});
        assert_eq!(key("shop", &definition), "shop|218bacc2b93c7b26");
        let untyped = json!({"url": "https://shop.example/mcp", "headers": {"X-A": "1"}});
        assert_eq!(key("shop", &untyped), "shop|28cc81adbfe044b0");
    }

    #[test]
    fn a_token_near_its_expiry_is_not_fresh() {
        let soon = now_ms() + EARLY_MS / 2;
        assert_eq!(fresh(&json!({"accessToken": "A", "expiresAt": soon})), None);
        let later = now_ms() + EARLY_MS * 2;
        assert_eq!(
            fresh(&json!({"accessToken": "A", "expiresAt": later})).as_deref(),
            Some("A")
        );
        assert_eq!(fresh(&json!({"accessToken": "A"})).as_deref(), Some("A"));
        assert_eq!(fresh(&json!({"accessToken": ""})), None);
    }

    #[test]
    fn a_stale_lock_is_taken_over_and_a_held_one_waited_for() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("x.lock");
        let held = Lock::take(path.clone(), STORAGE_STALE, STORAGE_WAIT).unwrap();
        let started = Instant::now();
        assert!(Lock::take(path.clone(), STORAGE_STALE, Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
        std::mem::forget(held);
        // Left behind by a process that died: stale at once with a zero limit.
        let taken = Lock::take(path.clone(), Duration::ZERO, STORAGE_WAIT).unwrap();
        drop(taken);
        assert!(!path.exists());
    }

    #[test]
    fn a_save_writes_only_that_sign_in() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        std::fs::write(
            &path,
            json!({"claudeAiOauth": {"accessToken": "KEEP"},
                   "mcpOAuth": {"shop|k": {"clientId": "C", "accessToken": "OLD",
                                            "refreshToken": "R1", "expiresAt": 1, "scope": "s"},
                                "other|k": {"accessToken": "OTHER"}}})
            .to_string(),
        )
        .unwrap();
        let store = Store::new(path.clone());
        store
            .save(
                "shop|k",
                Granted {
                    access: "NEW".into(),
                    refresh: None,
                    expires_in: Some(3600),
                    scope: None,
                },
            )
            .unwrap();
        let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let entry = &file["mcpOAuth"]["shop|k"];
        assert_eq!(entry["accessToken"], "NEW");
        assert_eq!(entry["refreshToken"], "R1");
        assert_eq!(entry["clientId"], "C");
        assert_eq!(entry["scope"], "s");
        assert!(entry["expiresAt"].as_u64().unwrap() > now_ms() + 3_000_000);
        assert_eq!(file["mcpOAuth"]["other|k"]["accessToken"], "OTHER");
        assert_eq!(file["claudeAiOauth"]["accessToken"], "KEEP");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let left: Vec<_> = std::fs::read_dir(directory.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left, [".credentials.json"]);
        assert!(store.signed_in("shop|k") && !store.signed_in("none|k"));
    }

    #[test]
    fn sign_in_urls_are_https_or_loopback() {
        assert!(checked("https://auth.example/token").is_ok());
        assert!(checked("http://127.0.0.1:8/token").is_ok());
        assert!(checked("http://localhost/token").is_ok());
        assert!(checked("http://auth.example/token").is_err());
        assert!(checked("ftp://auth.example").is_err());
    }
}
