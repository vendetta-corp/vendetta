//! Servers the owner added to the gateway by hand (`[plugins.tools.upstreams.NAME]`,
//! from the MCP gateway page or the config): an HTTP server by its URL, its
//! token read from the password manager (`token = { secret = "pass://…" }`,
//! once the owner confirmed it in Settings → Secrets) or a command; or a
//! stdio server by its command. The token stays in this plugin's memory,
//! sent only to that server.
use super::inventory::{Server, State, server};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_credentials::TokenSource;

/// How often a token read is tried again after it failed, and read again after it worked.
const RETRY: Duration = Duration::from_secs(30);
const REFRESH: Duration = Duration::from_secs(10 * 60);

/// One MCP server added by hand: an HTTP server by `url`, or a stdio server by `command`.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Added {
    /// An HTTP server's address; it wins over `command`.
    pub url: Option<String>,
    /// A stdio server's command and arguments.
    pub command: Option<Vec<String>>,
    /// Environment variables a stdio server starts with.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The token an HTTP server takes: `{ secret = "pass://Vault/Item" }`,
    /// `{ env = "..." }`, or `{ command = [...] }`.
    pub token: Option<TokenSource>,
    /// The header the token goes in; in `Authorization` it is sent as `Bearer TOKEN`.
    #[schemars(extend("default" = "Authorization"))]
    pub header: Option<String>,
}

/// Each added server's token as last read: the token, or why not.
#[derive(Clone, Default)]
pub struct Tokens(Arc<Mutex<BTreeMap<String, Result<String, String>>>>);

impl Tokens {
    /// Reads each added server's token now and again, in a thread of its own.
    pub fn start(added: &BTreeMap<String, Added>, stop: Arc<AtomicBool>) -> Self {
        let tokens = Self::default();
        let wanted: Vec<(String, TokenSource)> = added
            .iter()
            .filter_map(|(name, added)| Some((name.clone(), added.token.clone()?)))
            .collect();
        if wanted.is_empty() {
            return tokens;
        }
        let kept = tokens.clone();
        let _ = thread::Builder::new()
            .name("added tokens".into())
            .spawn(move || {
                let mut due: BTreeMap<String, Instant> = BTreeMap::new();
                while !stop.load(Ordering::Acquire) {
                    for (name, source) in &wanted {
                        if due.get(name).is_some_and(|at| *at > Instant::now()) {
                            continue;
                        }
                        let read = source.load(&stop).map_err(|error| format!("{error:#}"));
                        let next = if read.is_ok() { REFRESH } else { RETRY };
                        if let Err(error) = &read {
                            eprintln!("vendetta-tools: {name}'s token: {error}");
                        }
                        kept.0.lock().unwrap().insert(name.clone(), read);
                        due.insert(name.clone(), Instant::now() + next);
                    }
                    thread::sleep(Duration::from_secs(1));
                }
            });
        tokens
    }

    fn get(&self, name: &str) -> Option<Result<String, String>> {
        self.0.lock().unwrap().get(name).cloned()
    }
}

/// The added servers as the gateway serves them: each one's definition,
/// its token in its header once read.
pub fn servers(added: &BTreeMap<String, Added>, tokens: &Tokens) -> Vec<Server> {
    let mut servers = Vec::new();
    for (name, entry) in added {
        let mut definition = Map::new();
        if let Some(url) = &entry.url {
            definition.insert("type".into(), json!("http"));
            definition.insert("url".into(), json!(url));
        } else if let Some(command) = entry.command.as_ref().filter(|command| !command.is_empty()) {
            definition.insert("command".into(), json!(command[0]));
            definition.insert("args".into(), json!(command[1..]));
            definition.insert("env".into(), json!(entry.env));
        } else {
            continue;
        }
        let mut waiting = None;
        if entry.token.is_some() {
            match tokens.get(name) {
                Some(Ok(token)) => {
                    let header = entry.header.as_deref().unwrap_or("Authorization");
                    let value = if header.eq_ignore_ascii_case("authorization") {
                        format!("Bearer {token}")
                    } else {
                        token
                    };
                    definition.insert("headers".into(), json!({ header: value }));
                }
                Some(Err(_)) => {
                    waiting = Some(
                        "Its token isn't readable: confirm it in Settings → Secrets, then check its item",
                    )
                }
                None => waiting = Some("Reading its token"),
            }
        }
        let Some(mut server) = server(name, &Value::Object(definition), "added", None) else {
            continue;
        };
        if let Some(why) = waiting {
            server.state = State::Refused;
            server.reason = Some(why.to_owned());
        }
        servers.push(server);
    }
    servers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_added_server_waits_for_its_token_and_never_shows_it() {
        let added: BTreeMap<String, Added> = toml::from_str::<toml::Table>(
            "[homelab]\nurl = \"https://gateway.example/mcp\"\ntoken = { env = \"VENDETTA_TEST_NO_SUCH_TOKEN\" }\n\n[local]\ncommand = [\"/bin/true\", \"-x\"]\n",
        )
        .unwrap()
        .into_iter()
        .map(|(name, value)| (name, value.try_into().unwrap()))
        .collect();
        let tokens = Tokens::default();
        let servers = servers(&added, &tokens);
        let homelab = servers
            .iter()
            .find(|server| server.name == "homelab")
            .unwrap();
        assert_eq!(homelab.state, State::Refused);
        assert_eq!(homelab.source, "added");
        tokens
            .0
            .lock()
            .unwrap()
            .insert("homelab".into(), Ok("T0KEN".into()));
        let servers = super::servers(&added, &tokens);
        let homelab = servers
            .iter()
            .find(|server| server.name == "homelab")
            .unwrap();
        assert_eq!(homelab.state, State::Ok);
        assert_eq!(
            homelab.definition["headers"]["Authorization"],
            "Bearer T0KEN"
        );
        let local = servers
            .iter()
            .find(|server| server.name == "local")
            .unwrap();
        assert_eq!(local.definition["args"], json!(["-x"]));
    }
}
