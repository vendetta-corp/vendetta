//! What Codex's `/model` picker offers, from its models cache, which Codex
//! itself renews when asked for its models: it does so by itself only while it
//! runs, so on a host where no one starts it the cache would stay as it was.

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_harness::{
    listing::{self, Keeper, Listing, millis, now_ms},
    probe,
    usage::{label, read_json},
    wire::ModelsRequest,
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
        request: request.clone(),
    };
    // Only the owner's own worker runs their Codex unasked.
    if request.renewed && vendetta_harness::real_home::owners_own() {
        KEEPER.renew(&cache);
    }
    listed(&cache.home)
}

/// The models cache of Codex's home `home`, as a Codex started as `request`
/// says keeps it.
#[derive(Clone, Debug, PartialEq)]
struct Cache {
    home: PathBuf,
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
        if !self.asks() {
            return None;
        }
        let fetched = read_json(&self.home.join("models_cache.json"), CACHE_BYTES)
            .and_then(|cache| {
                chrono::DateTime::parse_from_rfc3339(cache["fetched_at"].as_str()?).ok()
            })
            .map(|fetched| fetched.timestamp_millis())
            // One from the future was written under a wrong clock.
            .filter(|fetched| *fetched <= now_ms());
        Some(fetched.map_or(0, |fetched| {
            fetched.saturating_add(millis(listing::fresh()))
        }))
    }

    /// `codex debug models` fetches the login's models into the cache, as a
    /// start does, and runs none. Should it refresh the login after all, its
    /// token goes nowhere: it is spent once, and another Codex may be at it.
    fn renew(&self) -> Result<()> {
        let mut command = self.request.command("codex", &["debug", "models"], &UNSET);
        command.env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", "vendetta:never");
        probe::output(command, "codex-models", RUN).context("`codex debug models` failed")?;
        Ok(())
    }
}

/// Whether a Codex started as `request` says has no login of its own, as its
/// home says: `codex logout` removes the file a sign-in writes. Not where it
/// may run on something else: a key, which `inherited` says it is started
/// with too, another store or another provider.
pub(crate) fn signed_out(request: &ModelsRequest, inherited: &dyn Fn(&str) -> bool) -> bool {
    const TOKENS: [&str; 3] = ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY"];
    const ELSEWHERE: [&str; 6] = [
        "cli_auth_credentials_store",
        "model_provider",
        "profile",
        "--oss",
        "--local-provider",
        "-p",
    ];
    let elsewhere = |argument: &String| ELSEWHERE.iter().any(|name| argument.contains(name));
    let Some(home) = vendetta_harness::config_folder(&request.environment, "CODEX_HOME", ".codex")
    else {
        return false;
    };
    let config = match std::fs::read_to_string(home.join("config.toml")) {
        Ok(text) => text.parse::<toml_edit::DocumentMut>().ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Default::default()),
        Err(_) => None,
    };
    !TOKENS
        .iter()
        .any(|name| request.variable(name).is_some() || inherited(name))
        && !request.arguments.iter().any(elsewhere)
        && config.is_some_and(|config| !ELSEWHERE.iter().any(|key| config.contains_key(key)))
        && matches!(home.join("auth.json").try_exists(), Ok(false))
}

/// When access token `token` expires, as it says itself.
fn expiry_ms(token: &Value) -> Option<i64> {
    let claims = URL_SAFE_NO_PAD.decode(token.as_str()?.split('.').nth(1)?);
    let claims: Value = serde_json::from_slice(&claims.ok()?).ok()?;
    claims["exp"].as_i64()?.checked_mul(1000)
}

/// What Codex's `/model` picker lists for its home `home`: the cached models
/// it shows, by priority.
pub(crate) fn listed(home: &Path) -> Vec<String> {
    let Some(cache) = read_json(&home.join("models_cache.json"), CACHE_BYTES) else {
        return Vec::new();
    };
    let mut listed: Vec<_> = cache["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["visibility"] == "list")
        .filter_map(|model| {
            Some((
                model["priority"].as_i64().unwrap_or(i64::MAX),
                label(&model["slug"])?,
            ))
        })
        .collect();
    listed.sort_by_key(|(priority, _)| *priority);
    listed.into_iter().map(|(_, slug)| slug).collect()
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
        assert!(listed(home).is_empty());
        fs::write(home.join("models_cache.json"), "[").unwrap();
        assert!(listed(home).is_empty());
        write(&home.join("models_cache.json"), &json!({"models": []}));
        assert!(listed(home).is_empty());
        write(
            &home.join("models_cache.json"),
            &json!({"models": [
                {"slug": "gpt-luna", "visibility": "list", "priority": 9},
                {"slug": "gpt-reserve", "visibility": "hide", "priority": 4},
                {"slug": "gpt-astra", "visibility": "list", "priority": 2},
                {"visibility": "list", "priority": 1},
            ]}),
        );
        assert_eq!(listed(home), ["gpt-astra", "gpt-luna"]);
    }

    /// A ChatGPT login whose access token has `minutes` left, none of it real.
    fn login(minutes: i64) -> Value {
        let claims = json!({"exp": now_ms() / 1000 + minutes * 60,
            "https://api.openai.com/auth": {"chatgpt_account_id": "a", "chatgpt_plan_type": "pro"}});
        let token = format!("e30.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()));
        json!({"auth_mode": "chatgpt", "last_refresh": "2026-12-21T00:00:00Z", "tokens":
            {"id_token": token, "access_token": token, "refresh_token": "spent once", "account_id": "a"}})
    }

    #[test]
    fn only_a_home_without_a_login_or_another_way_in_is_signed_out() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let started = |set: &[&str], arguments: &[&str], inherited: &[&str]| {
            let mut environment = vec![format!("CODEX_HOME={}", home.display())];
            environment.extend(set.iter().map(|&set| set.to_owned()));
            let request = ModelsRequest {
                environment,
                arguments: arguments.iter().map(|&argument| argument.into()).collect(),
                ..ModelsRequest::default()
            };
            signed_out(&request, &|name| inherited.contains(&name))
        };
        let out = |set: &[&str], arguments: &[&str]| started(set, arguments, &[]);
        assert!(out(&[], &["--search"]));
        assert!(!out(&["CODEX_API_KEY=k"], &[]));
        assert!(!started(&[], &[], &["OPENAI_API_KEY"]));
        assert!(!out(&[], &["-c", "model_provider=\"local\""]));
        let config = home.join("config.toml");
        fs::write(&config, "model = \"gpt-6\"\n").unwrap();
        assert!(out(&[], &[]));
        for other in [
            "cli_auth_credentials_store = \"keyring\"",
            "model_provider = \"local\"",
            "not toml",
        ] {
            fs::write(&config, other).unwrap();
            assert!(!out(&[], &[]), "{other}");
        }
        fs::write(&config, "").unwrap();
        write(&home.join("auth.json"), &login(61));
        assert!(!out(&[], &[]));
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
    fn only_a_login_codex_asks_for_without_a_refresh_is_renewed() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let renews = |auth: &Value, set: &[&str]| {
            write(&home.join("auth.json"), auth);
            let request = ModelsRequest {
                environment: set.iter().map(|&set| set.to_owned()).collect(),
                ..ModelsRequest::default()
            };
            let home = home.to_owned();
            Cache { home, request }.stale_ms().is_some()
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
        assert_eq!(listed(&home), ["gpt-old"]);

        run(&format!(
            "echo \"$@ $CODEX_REFRESH_TOKEN_URL_OVERRIDE\" > '{0}/args'; mv '{0}/next.json' \"$CODEX_HOME/models_cache.json\"",
            directory.display()
        ));
        Keeper::new().renew(&cached);
        assert_eq!(listed(&home), ["gpt-new"]);
        assert!(cached.stale_ms().unwrap() > now_ms());
        assert_eq!(
            fs::read_to_string(directory.join("args")).unwrap(),
            "debug models -c openai_base_url=\"x\" vendetta:never\n"
        );
    }
}
