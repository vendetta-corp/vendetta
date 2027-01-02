//! The owner's sign-in to an HTTP MCP server (`vendetta mcp login`): found
//! from the server's own metadata (RFC 9728, RFC 8414), registered as a client
//! (RFC 7591), signed in with PKCE, and kept as an item of the `[plugins.tools]
//! tokens` vault, `VAULT/NAME`, through the host's plugin-secret methods
//! ([`Vault`]). A token is renewed here when due. Tokens stay in this
//! process: never sent to a target, logged, or put in an error.

use super::reach::{self, Class, Reach};
use super::vault::{Vault, VaultError};
use anyhow::{Context, Result, ensure};
use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, RefreshToken, TokenResponse, TokenUrl, basic::BasicClient,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_protocol::now_ms;

/// A token this close to its expiry is renewed first.
const EARLY_MS: u64 = 300_000;
/// Each request of discovery, registration and exchange.
const REQUEST: Duration = Duration::from_secs(15);
const MAX_BODY: u64 = 256 * 1024;
/// A renewal that failed is not tried again with the same refresh token for
/// this long, so sessions trying every half minute never hammer the token
/// endpoint; a new sign-in is tried at once.
const FAILED_FOR: Duration = Duration::from_secs(600);
/// A sign-in the owner started waits this long for the browser's answer.
pub const LOGIN_WAIT: Duration = Duration::from_secs(5 * 60);

/// Why the owner's sign-in can't be used now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// None is kept, or it ran out and holds nothing to renew it with.
    Missing,
    /// The server, or its token endpoint, turned it down.
    Refused,
    /// Its vault or its token endpoint did not answer.
    Failed,
}

/// The token endpoint turned a renewal down.
#[derive(Debug)]
struct TurnedDown;

impl std::fmt::Display for TurnedDown {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("it refused the renewal")
    }
}

impl std::error::Error for TurnedDown {}

/// Whether a token endpoint's answer that gave no token turns the renewal
/// down, rather than telling of trouble of its own (5xx, too many requests,
/// `temporarily_unavailable`) or saying nothing that can be read.
fn turns_down(status: u16, body: &[u8]) -> bool {
    if status >= 500 || status == 429 {
        return false;
    }
    let error_status = (400..500).contains(&status);
    if body.trim_ascii().is_empty() {
        return error_status;
    }
    let Ok(answer) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let error = &answer["error"];
    let its_own = matches!(
        error.as_str(),
        Some("temporarily_unavailable" | "server_error" | "slow_down")
    );
    // Some answer 200 with an `error`.
    !its_own && (error_status || !error.is_null())
}

/// The item fields a sign-in is kept in.
const ACCESS: &str = "access_token";
const REFRESH: &str = "refresh_token";
const EXPIRES: &str = "expires_at";
const CLIENT: &str = "client_id";
const SECRET: &str = "client_secret";
const ENDPOINT: &str = "token_endpoint";
const RESOURCE: &str = "resource";
/// How private an address the sign-in's server was at ([`Class::name`]).
const REACH: &str = "reach";

/// A request that did not get an answer.
#[derive(Debug)]
pub struct SendError(String);

impl std::fmt::Display for SendError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for SendError {}

/// One HTTP exchange for the `oauth2` crate: no redirects, a bounded body,
/// nothing more private than `ceiling`.
fn send(
    reach: &Reach,
    request: oauth2::HttpRequest,
) -> std::result::Result<oauth2::HttpResponse, SendError> {
    let agent = reach::agent(reach, REQUEST);
    let response = agent
        .run(request)
        .map_err(|error| SendError(error.to_string()))?;
    let (parts, body) = response.into_parts();
    let bytes = body
        .into_with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(|error| SendError(error.to_string()))?;
    Ok(oauth2::HttpResponse::from_parts(parts, bytes))
}

fn get_json(reach: &Reach, url: &str) -> Result<Value> {
    let agent = reach::agent(reach, REQUEST);
    let mut response = agent
        .get(url)
        .header("accept", "application/json")
        .call()
        .with_context(|| format!("{url} did not answer"))?;
    ensure!(
        response.status().is_success(),
        "{url} answered {}",
        response.status()
    );
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()?;
    serde_json::from_slice(&bytes).with_context(|| format!("{url} is not JSON"))
}

/// An endpoint the sign-in may use: https, or plain http only to this
/// machine or the tailnet, as `mcp add` takes a server.
fn checked(what: &str, url: &str) -> Result<String> {
    vendetta_library::mcp::server_url(url)
        .with_context(|| format!("The {what} {url} is refused"))?;
    Ok(url.to_owned())
}

fn origin(url: &str) -> Result<(String, String)> {
    let (scheme, rest) = url.split_once("://").context("The server's URL")?;
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    Ok((format!("{scheme}://{authority}"), path.to_owned()))
}

/// What a server's authorization server says of itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Discovered {
    pub authorize: String,
    pub token: String,
    pub register: Option<String>,
    /// What they may reach: nothing more private than the server's own
    /// address, the server at the address it was looked up at.
    pub reach: Reach,
}

/// The authorization server of the MCP server at `url`: its protected
/// resource metadata names one (RFC 9728), else it is the server itself; its
/// metadata (RFC 8414, else OpenID's) gives the endpoints.
pub fn discover(url: &str) -> Result<Discovered> {
    discover_within(url, Reach::of_server(url)?)
}

fn discover_within(url: &str, reach: Reach) -> Result<Discovered> {
    let (origin, path) = origin(url)?;
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let resource = [
        format!("{origin}/.well-known/oauth-protected-resource{path}"),
        format!("{origin}/.well-known/oauth-protected-resource"),
    ]
    .iter()
    .find_map(|url| get_json(&reach, url).ok());
    let server = resource
        .as_ref()
        .and_then(|meta| meta["authorization_servers"][0].as_str())
        .unwrap_or(&origin)
        .trim_end_matches('/')
        .to_owned();
    let server = checked("authorization server", &server)?;
    let (issuer, issuer_path) = origin_of(&server)?;
    let found = [
        format!("{issuer}/.well-known/oauth-authorization-server{issuer_path}"),
        format!("{issuer}/.well-known/openid-configuration{issuer_path}"),
        format!("{server}/.well-known/openid-configuration"),
    ]
    .iter()
    .find_map(|url| get_json(&reach, url).ok())
    .with_context(|| format!("{server} publishes no authorization server metadata"))?;
    let endpoint = |field: &str| found[field].as_str().map(str::to_owned);
    let authorize =
        endpoint("authorization_endpoint").context("It names no authorization endpoint")?;
    let token = endpoint("token_endpoint").context("It names no token endpoint")?;
    Ok(Discovered {
        authorize: checked("authorization endpoint", &authorize)?,
        token: checked("token endpoint", &token)?,
        register: endpoint("registration_endpoint")
            .map(|register| checked("registration endpoint", &register))
            .transpose()?,
        reach,
    })
}

fn origin_of(url: &str) -> Result<(String, String)> {
    let (origin, path) = origin(url)?;
    Ok((origin, path.trim_end_matches('/').to_owned()))
}

/// A client registered with the authorization server.
#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub id: String,
    pub secret: Option<String>,
}

/// Registers Vendetta as a public client (RFC 7591) that redirects to `redirect`.
pub fn register(found: &Discovered, redirect: &str) -> Result<Client> {
    let endpoint = found
        .register
        .as_deref()
        .context("The server takes no client registration: add it with `--oauth --client-id ID`")?;
    let body = json!({
        "client_name": "Vendetta",
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    let agent = reach::agent(&found.reach, REQUEST);
    let mut response = agent
        .post(endpoint)
        .header("accept", "application/json")
        .send_json(&body)
        .context("Client registration did not answer")?;
    ensure!(
        response.status().is_success(),
        "Client registration answered {}",
        response.status()
    );
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()?;
    let answer: Value =
        serde_json::from_slice(&bytes).context("Client registration answered no JSON")?;
    Ok(Client {
        id: answer["client_id"]
            .as_str()
            .context("Client registration gave no client_id")?
            .to_owned(),
        secret: answer["client_secret"].as_str().map(str::to_owned),
    })
}

fn client(
    id: &str,
    secret: Option<&str>,
    token_url: &str,
) -> Result<
    oauth2::basic::BasicClient<
        oauth2::EndpointNotSet,
        oauth2::EndpointNotSet,
        oauth2::EndpointNotSet,
        oauth2::EndpointNotSet,
        oauth2::EndpointSet,
    >,
> {
    let mut client = BasicClient::new(ClientId::new(id.to_owned()))
        .set_token_uri(TokenUrl::new(token_url.to_owned()).context("The token endpoint")?)
        .set_auth_type(AuthType::RequestBody);
    if let Some(secret) = secret {
        client = client.set_client_secret(ClientSecret::new(secret.to_owned()));
    }
    Ok(client)
}

/// A sign-in begun and waiting for the browser's code.
pub struct Pending {
    pub name: String,
    pub url: String,
    found: Discovered,
    client: Client,
    redirect: String,
    verifier: PkceCodeVerifier,
    pub state: String,
    began: Instant,
}

/// Begins a sign-in to `url` that redirects to `redirect`: the address the
/// owner opens, and what finishes it.
///
/// With `given`, the client the owner named is used, with no registration.
pub fn begin(
    name: &str,
    url: &str,
    redirect: &str,
    given: Option<Client>,
) -> Result<(String, Pending)> {
    let found = discover(url)?;
    let client = match given {
        Some(client) => client,
        None => register(&found, redirect)?,
    };
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let oauth = BasicClient::new(ClientId::new(client.id.clone()))
        .set_auth_uri(AuthUrl::new(found.authorize.clone()).context("The authorization endpoint")?)
        .set_redirect_uri(RedirectUrl::new(redirect.to_owned()).context("The redirect address")?);
    let (address, state) = oauth
        .authorize_url(CsrfToken::new_random)
        .set_pkce_challenge(challenge)
        .add_extra_param("resource", url.to_owned())
        .url();
    Ok((
        address.to_string(),
        Pending {
            name: name.to_owned(),
            url: url.to_owned(),
            found,
            client,
            redirect: redirect.to_owned(),
            verifier,
            state: state.secret().to_owned(),
            began: Instant::now(),
        },
    ))
}

impl Pending {
    /// Whether it waited longer than the owner has.
    pub fn expired(&self) -> bool {
        self.began.elapsed() >= LOGIN_WAIT
    }

    /// Exchanges the browser's `code` and keeps the sign-in in `vault` as
    /// `NAME` of `tokens` (`SCHEME://VAULT`).
    pub fn finish(self, code: &str, state: &str, tokens: &Tokens) -> Result<()> {
        ensure!(
            self.began.elapsed() < LOGIN_WAIT,
            "The sign-in took too long: begin again"
        );
        ensure!(
            state == self.state,
            "The sign-in's state does not match: begin again"
        );
        let oauth = client(
            &self.client.id,
            self.client.secret.as_deref(),
            &self.found.token,
        )?
        .set_redirect_uri(RedirectUrl::new(self.redirect.clone())?);
        let reach = self.found.reach.clone();
        let response = oauth
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .set_pkce_verifier(self.verifier)
            .add_extra_param("resource", self.url.clone())
            .request(&|request| send(&reach, request))
            .map_err(|error| {
                anyhow::anyhow!("The server refused the sign-in: {}", brief(&error))
            })?;
        let mut fields = BTreeMap::new();
        fields.insert(ACCESS.to_owned(), response.access_token().secret().clone());
        // Every field is written, empty when this sign-in has none, so a
        // sign-in again over an old item keeps nothing of the old one.
        fields.insert(
            REFRESH.to_owned(),
            response
                .refresh_token()
                .map(|refresh| refresh.secret().clone())
                .unwrap_or_default(),
        );
        fields.insert(
            EXPIRES.to_owned(),
            expires(response.expires_in()).to_string(),
        );
        fields.insert(CLIENT.to_owned(), self.client.id.clone());
        fields.insert(
            SECRET.to_owned(),
            self.client.secret.clone().unwrap_or_default(),
        );
        fields.insert(ENDPOINT.to_owned(), self.found.token.clone());
        // What a renewal may reach is what the sign-in reached, never looked up again.
        fields.insert(REACH.to_owned(), self.found.reach.ceiling.name().to_owned());
        fields.insert(RESOURCE.to_owned(), self.url.clone());
        tokens.keep(&self.name, &fields)
    }
}

/// An error as text without the server's own words, which may quote a token.
fn brief(error: &oauth2::basic::BasicRequestTokenError<SendError>) -> &'static str {
    match error {
        oauth2::RequestTokenError::ServerResponse(_) => "it answered with an error",
        oauth2::RequestTokenError::Request(_) => "it could not be reached",
        _ => "its answer was not understood",
    }
}

/// When a token of `expires_in` seconds ends, in epoch milliseconds; an hour when not said.
fn expires(expires_in: Option<Duration>) -> u64 {
    let within = expires_in.unwrap_or(Duration::from_secs(3600)).as_millis();
    now_ms().saturating_add(u64::try_from(within).unwrap_or(u64::MAX))
}

/// One server's renewal: held while it runs, with the refresh token that
/// last failed, until when it is not tried again, and why.
type Renewal = Arc<Mutex<Option<(String, Instant, SignIn)>>>;

/// The owner's sign-ins, by server name.
pub struct Tokens {
    vault: Arc<dyn Vault>,
    /// `SCHEME://VAULT`, the `tokens` setting.
    root: String,
    /// Per server, a renewal runs one at a time and a failed one waits; one
    /// server's renewal never holds up another's.
    renewing: Mutex<HashMap<String, Renewal>>,
}

impl Tokens {
    pub fn new(vault: Arc<dyn Vault>, root: &str) -> Self {
        Self {
            vault,
            root: root.trim_end_matches('/').to_owned(),
            renewing: Mutex::default(),
        }
    }

    /// The vault must be one that can keep an owner's items: `local://`.
    pub fn check_root(root: &str) -> Result<()> {
        let scheme = root.split_once("://").map(|(scheme, _)| scheme);
        ensure!(
            scheme == Some("local"),
            "tokens = {root}: only a local:// vault keeps sign-ins this round (Proton Pass cannot be updated yet)"
        );
        Ok(())
    }

    fn reference(&self, name: &str, field: &str) -> String {
        format!("{}/{name}/{field}", self.root)
    }

    fn read(&self, name: &str, field: &str) -> Result<String, VaultError> {
        self.vault.resolve(&self.reference(name, field))
    }

    /// Keeps `fields` as the item `NAME`: a new one, or the old one updated.
    pub fn keep(&self, name: &str, fields: &BTreeMap<String, String>) -> Result<()> {
        // A failed renewal of the old sign-in says nothing of this one.
        self.renewing.lock().unwrap().remove(name);
        let reason = format!("The sign-in to the MCP server {name}");
        match self.vault.save(&self.root, name, fields, &reason) {
            Ok(_) => Ok(()),
            Err(VaultError::Exists) => self
                .vault
                .update(&format!("{}/{name}", self.root), fields, &reason)
                .map_err(Into::into),
            Err(error) => Err(error.into()),
        }
    }

    /// A token good for a while: the kept one, or one renewed now. `refused`
    /// is the token a server just turned down, which is not returned again.
    pub fn token(&self, name: &str, url: &str, refused: Option<&str>) -> Result<String, SignIn> {
        let unread = |error: VaultError| {
            eprintln!("vendetta-library: {name}'s sign-in could not be read: {error}");
            SignIn::Failed
        };
        let access = self.read(name, ACCESS).map_err(|error| match error {
            VaultError::NotFound(_) => SignIn::Missing,
            error => unread(error),
        })?;
        let expiry = self
            .read(name, EXPIRES)
            .ok()
            .and_then(|text| text.parse::<u64>().ok());
        let due = expiry.is_some_and(|at| at <= now_ms() + EARLY_MS);
        if !due && Some(access.as_str()) != refused {
            return Ok(access);
        }
        let slot = self
            .renewing
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_default()
            .clone();
        let mut failed = slot.lock().unwrap();
        // Another session may have renewed while this one waited.
        if let Ok(now) = self.read(name, ACCESS)
            && now != access
        {
            return Ok(now);
        }
        // Nothing to renew it with: the server refused it, or it ran out.
        let ended = if refused.is_some() {
            SignIn::Refused
        } else {
            SignIn::Missing
        };
        let refresh = match self.read(name, REFRESH) {
            Ok(refresh) if !refresh.is_empty() => refresh,
            Ok(_) | Err(VaultError::NotFound(_)) => return Err(ended),
            Err(error) => return Err(unread(error)),
        };
        if let Some((tried, until, why)) = failed.as_ref()
            && *tried == refresh
            && Instant::now() < *until
        {
            return Err(*why);
        }
        match self.renew(name, url, &refresh) {
            Ok(token) => {
                *failed = None;
                Ok(token)
            }
            Err(error) => {
                eprintln!("vendetta-library: {name}'s sign-in could not be renewed: {error:#}");
                let why = if error.is::<TurnedDown>() {
                    SignIn::Refused
                } else {
                    SignIn::Failed
                };
                *failed = Some((refresh, Instant::now() + FAILED_FOR, why));
                Err(why)
            }
        }
    }

    fn renew(&self, name: &str, url: &str, refresh: &str) -> Result<String> {
        let endpoint = self.read(name, ENDPOINT)?;
        let id = self.read(name, CLIENT)?;
        let secret = self
            .read(name, SECRET)
            .ok()
            .filter(|secret| !secret.is_empty());
        let resource = self.read(name, RESOURCE).unwrap_or_else(|_| url.to_owned());
        let endpoint = checked("token endpoint", &endpoint)?;
        let reach = Reach::kept(Class::named(&self.read(name, REACH).unwrap_or_default()));
        // The answer's status, and whether it turns the renewal down.
        let answered = std::cell::Cell::new(None);
        let response = client(&id, secret.as_deref(), &endpoint)?
            .exchange_refresh_token(&RefreshToken::new(refresh.to_owned()))
            .add_extra_param("resource", resource)
            .request(&|request| {
                let response = send(&reach, request)?;
                let status = response.status().as_u16();
                answered.set(Some((status, turns_down(status, response.body()))));
                Ok::<_, SendError>(response)
            })
            .map_err(|error| match answered.get() {
                Some((_, true)) => TurnedDown.into(),
                Some((status, false)) => anyhow::anyhow!("{} ({status})", brief(&error)),
                None => anyhow::anyhow!("{}", brief(&error)),
            })?;
        let token = response.access_token().secret().clone();
        let mut fields = BTreeMap::new();
        fields.insert(ACCESS.to_owned(), token.clone());
        fields.insert(
            EXPIRES.to_owned(),
            expires(response.expires_in()).to_string(),
        );
        if let Some(next) = response.refresh_token() {
            fields.insert(REFRESH.to_owned(), next.secret().clone());
        }
        self.vault.update(
            &format!("{}/{name}", self.root),
            &fields,
            &format!("The sign-in to the MCP server {name}, renewed"),
        )?;
        Ok(token)
    }

    /// Whether a sign-in is kept for `name`.
    pub fn signed_in(&self, name: &str) -> bool {
        self.read(name, ACCESS).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::vault::fake::Fake;
    use std::io::{BufRead, BufReader, Read, Write};

    /// An authorization server on a loopback port: metadata, registration,
    /// and a token endpoint that grants `access-N` for a code or a refresh.
    fn server() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let bodies: Arc<Mutex<Vec<String>>> = Arc::default();
        let (seen, root) = (bodies.clone(), base.clone());
        std::thread::spawn(move || {
            let mut grants = 0;
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap().to_owned();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                seen.lock()
                    .unwrap()
                    .push(format!("{path} {}", String::from_utf8_lossy(&body)));
                let (status, answer) = match path.as_str() {
                    "/.well-known/oauth-authorization-server" => (
                        200,
                        json!({"authorization_endpoint": format!("{root}/authorize"),
                               "token_endpoint": format!("{root}/token"),
                               "registration_endpoint": format!("{root}/register")}),
                    ),
                    "/register" => (201, json!({"client_id": "vendetta-client"})),
                    "/token" => {
                        grants += 1;
                        (
                            200,
                            json!({"access_token": format!("access-{grants}"),
                                   "refresh_token": format!("refresh-{grants}"),
                                   "token_type": "Bearer", "expires_in": 3600}),
                        )
                    }
                    _ => (404, json!({})),
                };
                let text = answer.to_string();
                let mut out = stream;
                let _ = write!(
                    out,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        (base, bodies)
    }

    /// A server whose metadata names `endpoints`, for every path.
    fn naming(endpoints: Value) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                    line.clear();
                }
                let text = endpoints.to_string();
                let mut out = stream;
                let _ = write!(
                    out,
                    "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        base
    }

    /// Each endpoint discovery names is https, or plain http to this machine
    /// or the tailnet; the issuer a resource names, too.
    #[test]
    fn discovered_endpoints_must_be_https_off_this_machine() {
        let good = json!({"authorization_endpoint": "https://auth.example.com/authorize",
            "token_endpoint": "https://auth.example.com/token",
            "registration_endpoint": "https://auth.example.com/register"});
        let base = naming(good.clone());
        assert!(discover(&format!("{base}/mcp")).is_ok());
        for (field, bad) in [
            (
                "authorization_endpoint",
                "http://auth.example.com/authorize",
            ),
            ("authorization_endpoint", "file:///etc/passwd"),
            ("token_endpoint", "http://auth.example.com/token"),
            (
                "registration_endpoint",
                "http://127.0.0.1.example.com/register",
            ),
        ] {
            let mut answer = good.clone();
            answer[field] = json!(bad);
            let base = naming(answer);
            assert!(discover(&format!("{base}/mcp")).is_err(), "{field} {bad}");
        }
        let mut issuer = good.clone();
        issuer["authorization_servers"] = json!(["http://auth.example.com"]);
        let base = naming(issuer);
        assert!(discover(&format!("{base}/mcp")).is_err());
    }

    #[test]
    fn an_origin_ends_where_the_authority_does() {
        for (url, origin_is, path_is) in [
            ("https://a.example/mcp?x=1", "https://a.example", "/mcp?x=1"),
            ("https://a.example?x=/y", "https://a.example", "?x=/y"),
            ("https://a.example#/y", "https://a.example", "#/y"),
            ("https://a.example", "https://a.example", ""),
        ] {
            assert_eq!(
                origin(url).unwrap(),
                (origin_is.to_owned(), path_is.to_owned()),
                "{url}"
            );
        }
    }

    /// A server reached on the internet may name no endpoint on this machine
    /// or a private network: its metadata is never fetched from one, nor a
    /// client registered or a token asked there.
    #[test]
    fn a_public_server_reaches_nothing_more_private_than_itself() {
        let (base, bodies) = server();
        let url = format!("{base}/mcp");
        assert!(discover_within(&url, Reach::kept(Class::Public)).is_err());
        assert!(discover_within(&url, Reach::kept(Class::Private)).is_err());
        assert!(bodies.lock().unwrap().is_empty(), "a request was made");
        let mut found = discover_within(&url, Reach::of_server(&url).unwrap()).unwrap();
        assert_eq!(found.reach.ceiling, Class::Loopback);
        found.reach = Reach::kept(Class::Public);
        assert!(register(&found, "http://127.0.0.1:1/callback").is_err());
        let pending = Pending {
            name: "shop".into(),
            url: url.clone(),
            client: Client {
                id: "c".into(),
                secret: None,
            },
            redirect: "http://127.0.0.1:1/callback".into(),
            verifier: PkceCodeVerifier::new("v".repeat(43)),
            state: "s".into(),
            began: Instant::now(),
            found,
        };
        let tokens = Tokens::new(Arc::new(Fake::default()), "local://Library");
        assert!(pending.finish("code", "s", &tokens).is_err());
        assert!(
            !bodies
                .lock()
                .unwrap()
                .iter()
                .any(|seen| seen.starts_with("/register") || seen.starts_with("/token")),
            "{:?}",
            bodies.lock().unwrap()
        );
    }

    /// A renewal reaches only what the sign-in did: its kept class, never the
    /// server's name looked up again; a sign-in that kept none is the strictest.
    #[test]
    fn a_renewal_reaches_no_more_than_the_sign_in_did() {
        let (base, bodies) = server();
        for (kept, renews) in [
            (Some("loopback"), true),
            (Some("public"), false),
            (None, false),
        ] {
            let vault = Arc::new(Fake::default());
            let tokens = Tokens::new(vault.clone(), "local://Library");
            let mut fields: BTreeMap<String, String> = [
                (ACCESS, "old"),
                (REFRESH, "refresh-0"),
                (EXPIRES, "0"),
                (CLIENT, "c"),
                (ENDPOINT, &format!("{base}/token")),
                (RESOURCE, "https://mcp.example.com/mcp"),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
            if let Some(kept) = kept {
                fields.insert(REACH.to_owned(), kept.to_owned());
            }
            tokens.keep("shop", &fields).unwrap();
            bodies.lock().unwrap().clear();
            let renewed = tokens.token("shop", "https://mcp.example.com/mcp", None);
            assert_eq!(renewed.is_ok(), renews, "{kept:?}");
            assert_eq!(
                bodies
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|seen| seen.starts_with("/token")),
                renews,
                "{kept:?}"
            );
        }
    }

    /// Signing in again replaces the whole sign-in: no client secret of the
    /// old one stays behind.
    #[test]
    fn a_sign_in_again_keeps_nothing_of_the_old_one() {
        let (base, _) = server();
        let vault = Arc::new(Fake::default());
        let tokens = Tokens::new(vault.clone(), "local://Library");
        let sign_in = |given: Option<Client>| {
            let (_, pending) = begin(
                "shop",
                &format!("{base}/mcp"),
                "http://127.0.0.1:1/callback",
                given,
            )
            .unwrap();
            let state = pending.state.clone();
            pending.finish("code", &state, &tokens).unwrap();
        };
        sign_in(Some(Client {
            id: "owners-client".into(),
            secret: Some("owners-secret".into()),
        }));
        assert_eq!(
            vault.resolve("local://Library/shop/client_secret").unwrap(),
            "owners-secret"
        );
        sign_in(None);
        assert_eq!(
            vault.resolve("local://Library/shop/client_secret").unwrap(),
            ""
        );
        assert_eq!(
            vault.resolve("local://Library/shop/client_id").unwrap(),
            "vendetta-client"
        );
        // A renewal sends no secret then.
        vault.put("local://Library/shop/expires_at", "1");
        assert!(tokens.token("shop", &base, None).is_ok());
    }

    #[test]
    fn an_expiry_far_off_saturates() {
        assert_eq!(expires(Some(Duration::MAX)), u64::MAX);
    }

    #[test]
    fn a_client_the_owner_gave_is_used_with_no_registration() {
        let (base, seen) = server();
        let (address, pending) = begin(
            "shop",
            &format!("{base}/mcp"),
            "http://127.0.0.1:1/callback",
            Some(Client {
                id: "owners-client".into(),
                secret: Some("owners-secret".into()),
            }),
        )
        .unwrap();
        assert!(address.contains("client_id=owners-client"), "{address}");
        assert_eq!(pending.client.secret.as_deref(), Some("owners-secret"));
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.starts_with("/register"))
        );
    }

    #[test]
    fn a_sign_in_is_kept_in_the_vault_and_renewed_when_due() {
        let (base, seen) = server();
        let vault = Arc::new(Fake::default());
        let tokens = Tokens::new(vault.clone(), "local://Library");
        let (address, pending) = begin(
            "shop",
            &format!("{base}/mcp"),
            "http://127.0.0.1:1/callback",
            None,
        )
        .unwrap();
        assert!(address.contains("code_challenge=") && address.contains("state="));
        assert!(address.contains("resource="));
        let state = pending.state.clone();
        // A wrong state is refused and nothing is kept.
        let wrong = begin(
            "shop",
            &format!("{base}/mcp"),
            "http://127.0.0.1:1/callback",
            None,
        )
        .unwrap()
        .1;
        assert!(wrong.finish("code", "other", &tokens).is_err());
        assert!(!tokens.signed_in("shop"));
        pending.finish("the-code", &state, &tokens).unwrap();
        assert!(tokens.signed_in("shop"));
        assert_eq!(tokens.token("shop", &base, None).unwrap(), "access-1");
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|body| body.starts_with("/token") && body.contains("code_verifier="))
        );
        // A token the server refused is renewed from the refresh token, and
        // the item is updated, not saved again.
        let renewed = tokens.token("shop", &base, Some("access-1")).unwrap();
        assert_eq!(renewed, "access-2");
        assert_eq!(
            vault.resolve("local://Library/shop/refresh_token").unwrap(),
            "refresh-2"
        );
        // One that is about to end is renewed first.
        vault.put("local://Library/shop/expires_at", "1");
        assert_eq!(tokens.token("shop", &base, None).unwrap(), "access-3");
        // Signing in again updates the item.
        let (_, again) = begin(
            "shop",
            &format!("{base}/mcp"),
            "http://127.0.0.1:1/callback",
            None,
        )
        .unwrap();
        let state = again.state.clone();
        again.finish("c", &state, &tokens).unwrap();
        assert_eq!(tokens.token("shop", &base, None).unwrap(), "access-4");
    }

    /// Why a sign-in can't be used: none or run out, turned down, or no answer.
    #[test]
    fn a_sign_in_that_cannot_be_used_says_why() {
        let answering = |status: u16, text: &'static str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let (mut line, mut length) = (String::new(), 0);
                    while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                        if let Some(value) =
                            line.to_ascii_lowercase().strip_prefix("content-length: ")
                        {
                            length = value.trim().parse().unwrap();
                        }
                        line.clear();
                    }
                    let mut body = vec![0u8; length];
                    reader.read_exact(&mut body).unwrap();
                    let mut out = stream;
                    let _ = write!(
                        out,
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                        text.len()
                    );
                }
            });
            base
        };
        let silent = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port())
        };
        let url = "http://127.0.0.1:1/mcp";
        let kept = |endpoint: &str, refresh: &str| {
            let vault = Arc::new(Fake::default());
            for (field, value) in [
                (ACCESS, "old"),
                (REFRESH, refresh),
                (EXPIRES, "1"),
                (CLIENT, "c"),
                (ENDPOINT, &format!("{endpoint}/token")),
                (REACH, "loopback"),
            ] {
                vault.put(&format!("local://Library/shop/{field}"), value);
            }
            Tokens::new(vault, "local://Library")
        };
        let none = Tokens::new(Arc::new(Fake::default()), "local://Library");
        assert_eq!(none.token("shop", url, None), Err(SignIn::Missing));
        let ran_out = kept(&silent, "");
        assert_eq!(ran_out.token("shop", url, None), Err(SignIn::Missing));
        assert_eq!(
            ran_out.token("shop", url, Some("old")),
            Err(SignIn::Refused)
        );
        // A vault that does not answer is not a missing sign-in.
        let vault = Arc::new(Fake::default());
        vault
            .pending
            .lock()
            .unwrap()
            .push("local://Library/shop/access_token".into());
        let unread = Tokens::new(vault, "local://Library");
        assert_eq!(unread.token("shop", url, None), Err(SignIn::Failed));
        for (endpoint, why) in [
            (
                &answering(400, r#"{"error":"invalid_grant"}"#),
                SignIn::Refused,
            ),
            (
                &answering(401, r#"{"error":"invalid_client"}"#),
                SignIn::Refused,
            ),
            (
                &answering(400, r#"{"error":"invalid_request"}"#),
                SignIn::Refused,
            ),
            (
                &answering(400, r#"{"error":"invalid_refresh_token"}"#),
                SignIn::Refused,
            ),
            (
                &answering(401, r#"{"error":"invalid_token"}"#),
                SignIn::Refused,
            ),
            (
                &answering(403, r#"{"error":"access_denied"}"#),
                SignIn::Refused,
            ),
            (
                &answering(200, r#"{"error":"bad_refresh_token"}"#),
                SignIn::Refused,
            ),
            (&answering(401, r#""#), SignIn::Refused),
            (&answering(400, r#"{"message":"no"}"#), SignIn::Refused),
            (
                &answering(503, r#"{"error":"invalid_grant"}"#),
                SignIn::Failed,
            ),
            (&answering(500, r#""#), SignIn::Failed),
            (
                &answering(429, r#"{"error":"rate_limited"}"#),
                SignIn::Failed,
            ),
            (
                &answering(400, r#"{"error":"temporarily_unavailable"}"#),
                SignIn::Failed,
            ),
            (
                &answering(400, r#"{"error":"server_error"}"#),
                SignIn::Failed,
            ),
            (&answering(400, r#"{"error":"slow_down"}"#), SignIn::Failed),
            (&answering(403, r#"<html>blocked</html>"#), SignIn::Failed),
            (&answering(200, r#"{}"#), SignIn::Failed),
            (&silent, SignIn::Failed),
        ] {
            let tokens = kept(endpoint, "refresh-0");
            // The second time it is not tried again, and says the same.
            for _ in 0..2 {
                assert_eq!(
                    tokens.token("shop", url, None),
                    Err(why),
                    "{endpoint} {why:?}"
                );
            }
        }
    }

    #[test]
    fn only_a_local_vault_keeps_sign_ins() {
        assert!(Tokens::check_root("local://Library").is_ok());
        let refused = Tokens::check_root("pass://Vendetta")
            .unwrap_err()
            .to_string();
        assert!(refused.contains("local://"), "{refused}");
    }
}
