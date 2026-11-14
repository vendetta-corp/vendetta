//! GitHub's device flow and the few API calls the provider needs. Tokens
//! pass through here and are never logged; an error names a status, never a
//! body that could echo one.

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: u64 = 4 * 1024 * 1024;
/// Repositories listed: three pages of a hundred.
const PAGES: usize = 3;

/// `https://`, or `http://` to loopback for tests only.
pub fn checked_base(url: &str, what: &str) -> Result<String> {
    let loopback = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|prefix| url.starts_with(prefix));
    ensure!(
        url.starts_with("https://") || loopback,
        "plugins.github.{what} must be https://, or http:// to loopback for tests"
    );
    Ok(url.trim_end_matches('/').to_owned())
}

pub struct Api {
    agent: ureq::Agent,
    web: String,
    api: String,
    client_id: String,
}

pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

pub struct Token {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
    pub scope: String,
}

pub enum Poll {
    Token(Token),
    Pending,
    SlowDown,
    Expired,
    Denied,
}

#[derive(Clone, Debug)]
pub struct Repo {
    pub full_name: String,
    pub private: bool,
    pub description: Option<String>,
    pub pushed_ms: Option<u64>,
    pub clone_url: String,
}

/// A refusal of the token itself, as opposed to the service failing.
#[derive(Debug)]
pub struct Unauthorized;

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GitHub refused the token")
    }
}

impl std::error::Error for Unauthorized {}

impl Api {
    /// The OAuth App's public client ID, which people's copies of the plugin take.
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn new(web: &str, api: &str, client_id: &str) -> Result<Self> {
        ensure!(
            !client_id.is_empty()
                && client_id.len() <= 64
                && client_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.'),
            "plugins.github.client_id is the OAuth App's client ID"
        );
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(32 * 1024)
            .timeout_global(Some(TIMEOUT))
            .build();
        Ok(Self {
            agent: ureq::Agent::new_with_config(config),
            web: checked_base(web, "web")?,
            api: checked_base(api, "api")?,
            client_id: client_id.to_owned(),
        })
    }

    fn json(response: &mut ureq::http::Response<ureq::Body>) -> Result<Value> {
        let text = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_string()
            .map_err(|_| anyhow!("GitHub's answer could not be read"))?;
        serde_json::from_str(&text).map_err(|_| anyhow!("GitHub's answer is not JSON"))
    }

    fn post_form(&self, path: &str, form: &[(&str, &str)]) -> Result<Value> {
        let mut response = self
            .agent
            .post(format!("{}{path}", self.web))
            .header("Accept", "application/json")
            .send_form(form.iter().copied())
            .map_err(|_| anyhow!("GitHub could not be reached"))?;
        ensure!(
            response.status().is_success(),
            "GitHub refused the request (HTTP {})",
            response.status().as_u16()
        );
        Self::json(&mut response)
    }

    pub fn device_code(&self) -> Result<DeviceCode> {
        let value = self.post_form(
            "/login/device/code",
            &[("client_id", &self.client_id), ("scope", "repo")],
        )?;
        if let Some(error) = value["error"].as_str() {
            bail!("GitHub refused to start: {error} (is Device Flow enabled on the OAuth App?)");
        }
        let text = |field: &str| {
            value[field]
                .as_str()
                .filter(|text| !text.is_empty() && text.len() <= 512)
                .map(str::to_owned)
                .with_context(|| format!("GitHub sent no {field}"))
        };
        Ok(DeviceCode {
            device_code: text("device_code")?,
            user_code: text("user_code")?,
            verification_uri: text("verification_uri")?,
            expires_in: value["expires_in"].as_u64().unwrap_or(900).min(3600),
            interval: value["interval"].as_u64().unwrap_or(5).clamp(1, 60),
        })
    }

    fn token(value: &Value) -> Option<Token> {
        Some(Token {
            access_token: value["access_token"]
                .as_str()
                .filter(|token| !token.is_empty() && token.len() <= 1024)?
                .to_owned(),
            refresh_token: value["refresh_token"].as_str().map(str::to_owned),
            expires_in: value["expires_in"].as_u64(),
            scope: value["scope"].as_str().unwrap_or_default().to_owned(),
        })
    }

    pub fn poll(&self, device_code: &str) -> Result<Poll> {
        let value = self.post_form(
            "/login/oauth/access_token",
            &[
                ("client_id", &self.client_id),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )?;
        Ok(match value["error"].as_str() {
            None => Poll::Token(Self::token(&value).context("GitHub sent no token")?),
            Some("authorization_pending") => Poll::Pending,
            Some("slow_down") => Poll::SlowDown,
            Some("expired_token") => Poll::Expired,
            Some("access_denied") => Poll::Denied,
            Some(other) => bail!("GitHub: {other}"),
        })
    }

    pub fn refresh(&self, refresh_token: &str) -> Result<Token> {
        let value = self.post_form(
            "/login/oauth/access_token",
            &[
                ("client_id", &self.client_id),
                ("refresh_token", refresh_token),
                ("grant_type", "refresh_token"),
            ],
        )?;
        Self::token(&value).context("GitHub did not refresh the token")
    }

    fn get(&self, path: &str, token: &str) -> Result<ureq::http::Response<ureq::Body>> {
        let response = self
            .agent
            .get(format!("{}{path}", self.api))
            .header("Accept", "application/vnd.github+json")
            .header("Authorization", format!("Bearer {token}"))
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "muxscope-github")
            .call()
            .map_err(|_| anyhow!("GitHub could not be reached"))?;
        if response.status().as_u16() == 401 {
            return Err(Unauthorized.into());
        }
        ensure!(
            response.status().is_success(),
            "GitHub refused the request (HTTP {})",
            response.status().as_u16()
        );
        Ok(response)
    }

    /// The account's login.
    pub fn user(&self, token: &str) -> Result<String> {
        let value = Self::json(&mut self.get("/user", token)?)?;
        value["login"]
            .as_str()
            .filter(|login| !login.is_empty() && login.len() <= 64)
            .map(str::to_owned)
            .context("GitHub sent no login")
    }

    /// The account's repositories, newest pushed first: up to three pages.
    pub fn repos(&self, token: &str) -> Result<Vec<Repo>> {
        let mut repos = Vec::new();
        for page in 1..=PAGES {
            let path = format!(
                "/user/repos?per_page=100&page={page}&sort=pushed&affiliation=owner,collaborator,organization_member"
            );
            let value = Self::json(&mut self.get(&path, token)?)?;
            let listed = value.as_array().cloned().unwrap_or_default();
            let full = listed.len() == 100;
            repos.extend(listed.iter().filter_map(|repo| {
                Some(Repo {
                    full_name: repo["full_name"].as_str()?.to_owned(),
                    private: repo["private"].as_bool().unwrap_or(false),
                    description: repo["description"]
                        .as_str()
                        .map(|text| text.chars().take(200).collect()),
                    pushed_ms: repo["pushed_at"].as_str().and_then(parse_time),
                    clone_url: repo["clone_url"].as_str()?.to_owned(),
                })
            }));
            if !full {
                break;
            }
        }
        Ok(repos)
    }
}

/// A pull request as a change links it.
#[derive(Debug, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub url: String,
    /// `open`, `closed`, or `merged`.
    pub state: &'static str,
}

/// Whether `text` is a repository's `OWNER/NAME` or a branch name the API may
/// be asked about as is.
pub fn plain_name(text: &str, slashes: usize) -> bool {
    !text.is_empty()
        && text.len() <= 200
        && text.matches('/').count() <= slashes
        && !text.starts_with(['-', '.', '/'])
        && !text.contains("..")
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_.-".contains(&byte))
}

impl Api {
    /// The newest pull requests from `branch` of `repo` (`OWNER/NAME`).
    pub fn pulls(&self, token: &str, repo: &str, branch: &str) -> Result<Vec<Pull>> {
        ensure!(
            plain_name(repo, 1) && repo.contains('/'),
            "Not a repository: {repo}"
        );
        ensure!(plain_name(branch, 20), "Not a branch: {branch}");
        let owner = repo.split('/').next().unwrap_or_default();
        let path = format!("/repos/{repo}/pulls?state=all&per_page=5&head={owner}:{branch}");
        let value = Self::json(&mut self.get(&path, token)?)?;
        Ok(value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pull| {
                let url = pull["html_url"].as_str()?;
                (url.starts_with("https://") && url.len() <= 2000).then_some(())?;
                Some(Pull {
                    number: pull["number"].as_u64()?,
                    url: url.to_owned(),
                    state: if !pull["merged_at"].is_null() {
                        "merged"
                    } else if pull["state"] == "open" {
                        "open"
                    } else {
                        "closed"
                    },
                })
            })
            .collect())
    }
}

/// `2026-11-10T12:00:00Z` as milliseconds.
fn parse_time(text: &str) -> Option<u64> {
    let (date, time) = text.trim_end_matches('Z').split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    // Days from the civil date (Howard Hinnant's algorithm).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    u64::try_from(seconds).ok().map(|seconds| seconds * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_lookups_name_only_plain_repos_and_branches() {
        assert!(plain_name("me/app", 1));
        assert!(plain_name("feature/retry-2", 20));
        assert!(!plain_name("me/app/x", 1));
        assert!(!plain_name("../x", 20));
        assert!(!plain_name("a b", 20));
        assert!(!plain_name("a&state=x", 20));
        assert!(!plain_name("-x", 20));
    }

    #[test]
    fn times_and_bases() {
        assert_eq!(parse_time("1970-01-02T00:00:01Z"), Some(86_401_000));
        assert_eq!(parse_time("2026-11-10T00:00:00Z"), Some(1_794_268_800_000));
        assert!(parse_time("yesterday").is_none());
        assert!(checked_base("http://example.com", "web").is_err());
        assert_eq!(
            checked_base("http://127.0.0.1:9/", "web").unwrap(),
            "http://127.0.0.1:9"
        );
        assert!(Api::new("https://github.com", "https://api.github.com", "bad id!").is_err());
    }
}
