//! What Codex's `/model` picker offers, from its models cache, which Codex
//! itself renews when asked for its models: it does so by itself only while it
//! runs, so on a host where no one starts it the cache would stay as it was.
//! On an API key, or signed out, Codex keeps no cache: there the list it
//! prints is kept here.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_harness::{
    listing::{self, Keeper, Listing, millis, now_ms},
    probe,
    usage::{label, read_json},
    wire::{ModelsRequest, SignIn},
};

const CACHE_BYTES: u64 = 4 * 1024 * 1024;

/// How long Codex may take to renew its cache.
const RUN: Duration = Duration::from_secs(30);
/// How long before its expiry a login is left to whoever refreshes it, as the
/// Claude proxy does an hour ahead; Codex itself does in the last minutes.
const REFRESHED_WITHIN: Duration = Duration::from_secs(60 * 60);
/// What a worker an agent started may hold of that agent's login.
const UNSET: [&str; 2] = ["CODEX_ACCESS_TOKEN", "CODEX_AUTHAPI_BASE_URL"];

static KEEPER: Keeper<Cache> = Keeper::new();

/// What a Codex started as `request` says lists.
pub(crate) fn offered(request: &ModelsRequest) -> Vec<String> {
    let Some(home) = vendetta_harness::config_folder(&request.environment, "CODEX_HOME", ".codex")
    else {
        return Vec::new();
    };
    let cache = Cache {
        home,
        printed: printed(),
        request: request.clone(),
    };
    // Only the owner's own worker runs their Codex unasked.
    if request.renewed && vendetta_harness::real_home::owners_own() {
        KEEPER.renew(&cache);
    }
    let (listed, _) = listed(&cache.home, &cache.printed);
    listed.into_iter().map(|model| model.slug).collect()
}

/// Where the list Codex printed is kept.
pub(crate) fn printed() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("codex-models.json")
}

/// Whether a Codex started as `request` says has a login: a token it is given, or
/// its `auth.json`, which signing out removes. With a provider of its own, or its
/// login kept elsewhere, that is not known here.
pub(crate) fn sign_in(request: &ModelsRequest) -> SignIn {
    let given = ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];
    if given.iter().any(|name| request.variable(name).is_some()) {
        return SignIn {
            signed_in: Some(true),
            files: Vec::new(),
        };
    }
    let Some(home) = vendetta_harness::config_folder(&request.environment, "CODEX_HOME", ".codex")
    else {
        return SignIn::default();
    };
    let files = [home.join("auth.json"), home.join("config.toml")];
    let elsewhere = || match std::fs::read_to_string(&files[1]) {
        Ok(config) => ["model_provider", "cli_auth_credentials_store"]
            .iter()
            .any(|key| config.contains(key)),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    };
    let signed_in = match files[0].try_exists() {
        Ok(true) => Some(true),
        Ok(false) if !elsewhere() => Some(false),
        _ => None,
    };
    SignIn {
        signed_in,
        files: files.into(),
    }
}

/// The models cache of Codex's home `home`, as a Codex started as `request`
/// says keeps it.
#[derive(Clone, Debug, PartialEq)]
struct Cache {
    home: PathBuf,
    printed: PathBuf,
    request: ModelsRequest,
}

impl Cache {
    /// Whether Codex asks for this login's models: a ChatGPT login's, or an
    /// access token's of its own kind (the coordinator's login). On an API
    /// key, and signed out, it lists what it shipped with and keeps nothing.
    /// One near its expiry, or not known to be far from it, waits until
    /// another Codex refreshed it.
    fn asks(&self) -> bool {
        if self.request.variable("CODEX_API_KEY").is_some() {
            return false;
        }
        if let Some(token) = self.request.variable("CODEX_ACCESS_TOKEN") {
            return token.starts_with("at-");
        }
        let Some(auth) = read_json(&self.home.join("auth.json"), CACHE_BYTES) else {
            return false;
        };
        let chatgpt = match auth["auth_mode"].as_str() {
            Some(mode) => mode == "chatgpt",
            None => auth["OPENAI_API_KEY"].is_null(),
        };
        chatgpt
            && expiry_ms(&auth["tokens"]["access_token"])
                .is_some_and(|expires| expires > now_ms() + millis(REFRESHED_WITHIN))
    }
}

impl Listing for Cache {
    fn stale_ms(&self) -> Option<i64> {
        let cached = self.home.join("models_cache.json");
        let fetched = if self.asks() {
            read_json(&cached, CACHE_BYTES).and_then(|cache| {
                let fetched = cache["fetched_at"].as_str()?;
                let fetched = chrono::DateTime::parse_from_rfc3339(fetched).ok()?;
                Some(fetched.timestamp_millis())
            })
        } else if cached.exists() {
            return None;
        } else {
            read_printed(&self.home, &self.printed).and_then(|list| list["fetched_ms"].as_i64())
        };
        let fetched = fetched
            // One from the future was written under a wrong clock.
            .filter(|fetched| *fetched <= now_ms());
        Some(fetched.map_or(0, |fetched| {
            fetched.saturating_add(millis(listing::fresh()))
        }))
    }

    /// `codex debug models` fetches the login's models into the cache, as a
    /// start does, and runs none. Should it refresh the login after all, its
    /// token goes nowhere: it is spent once, and another Codex may be at it.
    /// What it prints is kept where it leaves no cache.
    fn renew(&self) -> Result<()> {
        let mut command = self.request.command("codex", &["debug", "models"], &UNSET);
        command.env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", "vendetta:never");
        let printed =
            probe::output(command, "codex-models", RUN).context("`codex debug models` failed")?;
        if self.home.join("models_cache.json").exists() {
            return Ok(());
        }
        let mut list: Value = serde_json::from_str(&printed).context("Its list is no JSON")?;
        // Each model's instructions are most of a megabyte.
        for model in list["models"].as_array_mut().into_iter().flatten() {
            *model = KEPT
                .iter()
                .map(|key| ((*key).to_owned(), model[*key].take()))
                .collect();
        }
        ensure!(!shown_of(&list).is_empty(), "Codex lists no model");
        let list = json!({"home": self.home, "fetched_ms": now_ms(), "models": list["models"]});
        vendetta_protocol_rt::write_private(&self.printed, &serde_json::to_vec(&list)?)
    }
}

/// What is kept of each model Codex prints.
const KEPT: [&str; 4] = ["slug", "visibility", "priority", "default_reasoning_level"];

/// The list Codex last printed for its home `home`, kept in `printed`.
fn read_printed(home: &Path, printed: &Path) -> Option<Value> {
    let list = read_json(printed, CACHE_BYTES)?;
    (list["home"].as_str() == home.to_str()).then_some(list)
}

/// When access token `token` expires, as it says itself.
fn expiry_ms(token: &Value) -> Option<i64> {
    let claims = URL_SAFE_NO_PAD.decode(token.as_str()?.split('.').nth(1)?);
    let claims: Value = serde_json::from_slice(&claims.ok()?).ok()?;
    claims["exp"].as_i64()?.checked_mul(1000)
}

/// One model Codex's picker lists.
#[derive(Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) slug: String,
    /// The effort it runs at when none is set.
    pub(crate) effort: Option<String>,
}

/// What Codex's `/model` picker lists for its home `home`, the first being its
/// default, and whether Codex starts on that by itself: with no cache of its
/// own, the list is the one it last `printed`, and a start names its model.
pub(crate) fn listed(home: &Path, printed: &Path) -> (Vec<Listed>, bool) {
    let cached = read_json(&home.join("models_cache.json"), CACHE_BYTES);
    match cached.map(|cache| shown_of(&cache)) {
        Some(cached) if !cached.is_empty() => (cached, true),
        _ => {
            let printed = read_printed(home, printed);
            (printed.map_or_else(Vec::new, |list| shown_of(&list)), false)
        }
    }
}

/// The models of `cache` a picker shows, by priority.
fn shown_of(cache: &Value) -> Vec<Listed> {
    let mut listed: Vec<_> = cache["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["visibility"] == "list")
        .filter_map(|model| {
            Some((
                model["priority"].as_i64().unwrap_or(i64::MAX),
                Listed {
                    slug: label(&model["slug"])?,
                    effort: label(&model["default_reasoning_level"]),
                },
            ))
        })
        .collect();
    listed.sort_by_key(|(priority, _)| *priority);
    listed.into_iter().map(|(_, listed)| listed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn write(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    #[test]
    fn codex_offers_its_listed_models_by_priority() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert!(slugs(home).is_empty());
        fs::write(home.join("models_cache.json"), "[").unwrap();
        assert!(slugs(home).is_empty());
        write(&home.join("models_cache.json"), &json!({"models": []}));
        assert!(slugs(home).is_empty());
        write(
            &home.join("models_cache.json"),
            &json!({"models": [
                {"slug": "gpt-luna", "visibility": "list", "priority": 9},
                {"slug": "gpt-reserve", "visibility": "hide", "priority": 4},
                {"slug": "gpt-astra", "visibility": "list", "priority": 2},
                {"visibility": "list", "priority": 1},
            ]}),
        );
        assert_eq!(slugs(home), ["gpt-astra", "gpt-luna"]);
    }

    fn slugs(home: &Path) -> Vec<String> {
        let (listed, _) = listed(home, &home.join("printed.json"));
        listed.into_iter().map(|model| model.slug).collect()
    }

    /// A ChatGPT login whose access token has `minutes` left, none of it real.
    fn login(minutes: i64) -> Value {
        let claims = json!({"exp": now_ms() / 1000 + minutes * 60,
            "https://api.openai.com/auth": {"chatgpt_account_id": "a", "chatgpt_plan_type": "pro"}});
        let token = format!("e30.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()));
        json!({"auth_mode": "chatgpt", "last_refresh": "2026-12-21T00:00:00Z", "tokens":
            {"id_token": token, "access_token": token, "refresh_token": "spent once", "account_id": "a"}})
    }

    /// Another Codex may be spending the same refresh token.
    #[test]
    fn no_renewal_sends_a_refresh_token() {
        // The sign-in server and the models', telling what each was sent.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for client in server.incoming().flatten() {
                let mut sent = std::io::BufReader::new(&client);
                let mut line = String::new();
                std::io::BufRead::read_line(&mut sent, &mut line).unwrap();
                tell.send(line).unwrap();
                let _ = std::io::Write::write_all(
                    &mut &client,
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 13\r\nconnection: close\r\n\r\n{\"models\":[]}",
                );
            }
        });
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let cache = Cache {
            home: home.to_owned(),
            printed: home.join("printed.json"),
            request: ModelsRequest {
                environment: vec![
                    format!("CODEX_HOME={}", home.display()),
                    format!("CODEX_REFRESH_TOKEN_URL_OVERRIDE={origin}/oauth/token"),
                ],
                arguments: vec!["-c".into(), format!("openai_base_url=\"{origin}/v1\"")],
                ..ModelsRequest::default()
            },
        };
        // The real Codex, where there is one, with a refresh due and without.
        #[allow(clippy::disallowed_methods)]
        let codex = std::process::Command::new("codex")
            .arg("--version")
            .output();
        if codex.is_err() {
            return;
        }
        for minutes in [3, 600] {
            write(&home.join("auth.json"), &login(minutes));
            cache.renew().unwrap();
            let sent: Vec<String> = told.try_iter().collect();
            assert!(sent.iter().any(|line| line.starts_with("GET /v1/models")));
            assert!(
                !sent.iter().any(|line| line.starts_with("POST")),
                "{sent:?}"
            );
            // A fresh one is not asked for again.
            fs::remove_file(home.join("models_cache.json")).unwrap();
        }
    }

    #[test]
    fn codex_is_signed_out_only_when_nothing_gives_it_a_login() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let asked = |set: &[&str]| {
            let mut environment = vec![format!("CODEX_HOME={}", home.display())];
            environment.extend(set.iter().map(|&set| set.to_owned()));
            sign_in(&ModelsRequest {
                environment,
                ..ModelsRequest::default()
            })
            .signed_in
        };
        assert_eq!(asked(&[]), Some(false));
        assert_eq!(asked(&["CODEX_API_KEY=k"]), Some(true));
        let config = home.join("config.toml");
        std::fs::write(&config, "model = \"gpt-5.5\"\n").unwrap();
        assert_eq!(asked(&[]), Some(false));
        std::fs::write(&config, "cli_auth_credentials_store = \"keyring\"\n").unwrap();
        assert_eq!(asked(&[]), None);
        write(&home.join("auth.json"), &login(61));
        assert_eq!(asked(&[]), Some(true));
    }

    #[test]
    fn only_a_login_codex_asks_for_without_a_refresh_is_renewed() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(&home.join("models_cache.json"), &json!({}));
        let renews = |auth: &Value, set: &[&str]| {
            write(&home.join("auth.json"), auth);
            let request = ModelsRequest {
                environment: set.iter().map(|&set| set.to_owned()).collect(),
                ..ModelsRequest::default()
            };
            let cache = Cache {
                home: home.to_owned(),
                printed: home.join("printed.json"),
                request,
            };
            cache.stale_ms().is_some()
        };
        let with = |change: &[(&str, Value)]| {
            let mut auth = login(61);
            for (key, value) in change {
                auth[key] = value.clone();
            }
            auth
        };
        assert!(renews(&login(61), &[]));
        for minutes in [59, 3, -1] {
            assert!(!renews(&login(minutes), &[]), "{minutes} minutes left");
        }
        let opaque = json!({"access_token": "opaque", "refresh_token": "r"});
        assert!(!renews(&with(&[("tokens", opaque)]), &[]));
        // The mode decides, and without one, the key.
        assert!(renews(&with(&[("OPENAI_API_KEY", json!("k"))]), &[]));
        assert!(!renews(&with(&[("auth_mode", json!("apikey"))]), &[]));
        let unsaid = [("auth_mode", Value::Null), ("OPENAI_API_KEY", json!("k"))];
        assert!(renews(&with(&unsaid[..1]), &[]));
        assert!(!renews(&with(&unsaid), &[]));
        assert!(!renews(&login(61), &["CODEX_API_KEY=k"]));
        // The coordinator's login is a token with nothing to refresh.
        assert!(renews(&json!({}), &["CODEX_ACCESS_TOKEN=at-vendetta-x"]));
        assert!(!renews(&json!({}), &[]));
    }

    #[test]
    fn a_stale_cache_is_renewed_by_codex_behind_the_answer() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let home = directory.join("home");
        let cache = |fetched: i64, slug: &str| {
            json!({"fetched_at": chrono::DateTime::from_timestamp_millis(fetched).unwrap().to_rfc3339(),
                "models": [{"slug": slug, "visibility": "list", "priority": 1}]})
        };
        write(&home.join("models_cache.json"), &cache(1, "gpt-old"));
        write(&directory.join("next.json"), &cache(now_ms(), "gpt-new"));
        let program = directory.join("codex");
        let run = |script: &str| {
            fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
            let mut mode = fs::metadata(&program).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
            fs::set_permissions(&program, mode).unwrap();
        };
        let cached = Cache {
            home: home.clone(),
            printed: directory.join("printed.json"),
            request: ModelsRequest {
                environment: vec![
                    format!("CODEX_HOME={}", home.display()),
                    "CODEX_ACCESS_TOKEN=at-vendetta-x".into(),
                ],
                arguments: vec!["-c".into(), "openai_base_url=\"x\"".into()],
                program: vec![program.to_str().unwrap().into()],
                renewed: false,
            },
        };
        // Offline it prints what it shipped with, and leaves the cache.
        run("exit 1");
        assert!(cached.renew().is_err());
        assert_eq!(slugs(&home), ["gpt-old"]);

        run(&format!(
            "echo \"$@ $CODEX_REFRESH_TOKEN_URL_OVERRIDE\" > '{0}/args'; mv '{0}/next.json' \"$CODEX_HOME/models_cache.json\"",
            directory.display()
        ));
        Keeper::new().renew(&cached);
        assert_eq!(slugs(&home), ["gpt-new"]);
        assert!(cached.stale_ms().unwrap() > now_ms());
        assert_eq!(
            fs::read_to_string(directory.join("args")).unwrap(),
            "debug models -c openai_base_url=\"x\" vendetta:never\n"
        );
    }

    #[test]
    fn a_codex_that_keeps_no_cache_is_listed_by_what_it_prints() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let home = directory.join("home");
        fs::create_dir(&home).unwrap();
        let program = directory.join("codex");
        // As much as the real one prints.
        let model = |slug: &str, visibility: &str, priority: i64| {
            json!({"slug": slug, "visibility": visibility, "priority": priority,
                "default_reasoning_level": "low", "base_instructions": "x".repeat(600_000)})
        };
        let models = [
            model("gpt-luna", "list", 9),
            model("gpt-reserve", "hide", 1),
            model("gpt-astra", "list", 2),
        ];
        write(&directory.join("prints"), &json!({"models": models}));
        fs::write(
            &program,
            format!("#!/bin/sh\ncat '{}/prints'\n", directory.display()),
        )
        .unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&program, mode).unwrap();
        let cache = Cache {
            home: home.clone(),
            printed: directory.join("printed.json"),
            request: ModelsRequest {
                environment: vec![format!("CODEX_HOME={}", home.display())],
                program: vec![program.to_str().unwrap().into()],
                ..ModelsRequest::default()
            },
        };
        assert_eq!(cache.stale_ms(), Some(0));
        Keeper::new().renew(&cache);
        let (models, by_itself) = listed(&home, &cache.printed);
        let slugs: Vec<_> = models.iter().map(|model| model.slug.as_str()).collect();
        assert_eq!(slugs, ["gpt-astra", "gpt-luna"]);
        assert_eq!(models[0].effort.as_deref(), Some("low"));
        assert!(!by_itself);
        assert!(cache.stale_ms().unwrap() > now_ms());
        assert!(fs::metadata(&cache.printed).unwrap().len() < 1000);
        // Another home's Codex may list others.
        assert!(listed(directory, &cache.printed).0.is_empty());
    }
}
