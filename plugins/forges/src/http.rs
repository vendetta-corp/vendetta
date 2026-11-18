//! What the providers share: one host's API client (`Api`), with its token,
//! the 20 s deadline, the User-Agent, statuses mapped to `ForgeError`s, and
//! paged, conditional listings (`read_chains`). No token, header, or body
//! reaches an error or a log.

use anyhow::{Result, bail};
use serde::de::DeserializeOwned;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use vendetta_forge::{ForgeError, Item, ItemState, ListQuery};

pub const TIMEOUT: Duration = Duration::from_secs(20);
pub const USER_AGENT: &str = "vendetta-forges";
/// A page's body at most.
const MAX_BODY: u64 = 16 * 1024 * 1024;
/// After the account could not be read, it is not asked again for this long.
const ACCOUNT_RETRY: Duration = Duration::from_secs(60);

/// Loads the host's token, from its `token` setting.
pub type LoadToken = Box<dyn FnMut() -> Result<String> + Send>;

/// One host's API.
pub struct Api {
    agent: ureq::Agent,
    /// No trailing slash.
    base: String,
    load: LoadToken,
    token: Option<String>,
    account_failed: Option<(Instant, ForgeError)>,
}

/// One answer to a GET.
pub enum Got {
    Body { text: String, etag: Option<String> },
    NotModified,
}

/// An API base: `https`, or `http` on loopback for tests.
pub fn checked_base(base: &str) -> Result<String> {
    let base = base.trim_end_matches('/');
    let rest = if let Some(rest) = base.strip_prefix("https://") {
        rest
    } else if let Some(rest) = base.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or_default();
        let host = match authority.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => authority.split(':').next().unwrap_or_default(),
        };
        if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
            bail!("An API address must be https (http only on loopback)");
        }
        rest
    } else {
        bail!("An API address must be https (http only on loopback)");
    };
    if rest.is_empty() || rest.starts_with('/') || rest.contains(['@', '?', '#', ' ']) {
        bail!("The API address is not a URL");
    }
    Ok(base.to_owned())
}

impl Api {
    pub fn new(base: &str, load: LoadToken) -> Result<Self> {
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(64 * 1024)
            .timeout_global(Some(TIMEOUT))
            .build();
        Ok(Self {
            agent: ureq::Agent::new_with_config(config),
            base: checked_base(base)?,
            load,
            token: None,
            account_failed: None,
        })
    }

    fn token(&mut self) -> Result<String, ForgeError> {
        if let Some(token) = &self.token {
            return Ok(token.clone());
        }
        let token =
            (self.load)().map_err(|_| ForgeError::Other("the token could not be loaded".into()))?;
        self.token = Some(token.clone());
        Ok(token)
    }

    /// GET `path` (from the base, with its query), conditional on `etag`.
    pub fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Got, ForgeError> {
        let token = self.token()?;
        let mut request = self
            .agent
            .get(format!("{}{path}", self.base))
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .header("Authorization", format!("Bearer {token}"));
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request.call();
        self.answer(response)
    }

    /// A GraphQL query to `url` (`/api/graphql` beside the REST base, which
    /// must share its origin): its `data`. An answer with `errors` and no
    /// `data` fails.
    pub fn graphql(
        &mut self,
        url: &str,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value, ForgeError> {
        if origin(url) != origin(&self.base) {
            return Err(ForgeError::Other(
                "the GraphQL address is on another host".into(),
            ));
        }
        let token = self.token()?;
        let response = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("User-Agent", USER_AGENT)
            .header("Authorization", format!("Bearer {token}"))
            .send(serde_json::json!({"query": query, "variables": variables}).to_string());
        let Got::Body { text, .. } = self.answer(response)? else {
            return Err(ForgeError::Other("HTTP 304 to a query".into()));
        };
        let mut value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| ForgeError::Other("the answer is not JSON".into()))?;
        let data = value["data"].take();
        if data.is_null()
            || data
                .as_object()
                .is_some_and(|data| data.values().all(|v| v.is_null()))
        {
            let limited = value["errors"].as_array().is_some_and(|errors| {
                errors
                    .iter()
                    .any(|error| error["type"].as_str() == Some("RATE_LIMITED"))
            });
            return Err(if limited {
                ForgeError::RateLimited { retry_at_ms: None }
            } else {
                ForgeError::Other("the query was refused".into())
            });
        }
        Ok(data)
    }

    /// The base's sibling `/api/graphql` when the base ends in `/api/vN`
    /// (GitLab, GitHub Enterprise), else `BASE/graphql` (api.github.com).
    pub fn graphql_url(&self) -> String {
        let base = &self.base;
        match base.rsplit_once('/') {
            Some((root, version))
                if root.ends_with("/api")
                    && version.starts_with('v')
                    && version[1..].bytes().all(|b| b.is_ascii_digit()) =>
            {
                format!("{root}/graphql")
            }
            _ => format!("{base}/graphql"),
        }
    }

    fn answer(
        &mut self,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Got, ForgeError> {
        let mut response = response.map_err(|error| ForgeError::Other(transport(&error)))?;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        match status {
            200..=299 => {
                let etag = header("etag").filter(|tag| tag.len() <= 256);
                let text = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_BODY)
                    .read_to_string()
                    .map_err(|_| ForgeError::Other("the answer could not be read".into()))?;
                Ok(Got::Body { text, etag })
            }
            304 => Ok(Got::NotModified),
            401 => {
                self.token = None;
                Err(ForgeError::Unauthorized)
            }
            403 | 429 => {
                let limits = Limits {
                    retry_after: header("retry-after"),
                    reset: header("x-ratelimit-reset").or_else(|| header("ratelimit-reset")),
                    remaining: header("x-ratelimit-remaining")
                        .or_else(|| header("ratelimit-remaining")),
                };
                Err(limits.error(status, now_ms()))
            }
            404 | 410 => Err(ForgeError::NotFound),
            _ => Err(ForgeError::Other(format!("HTTP {status}"))),
        }
    }

    /// The token's login, read from `path`'s JSON `field`; after a failure,
    /// the same failure for a minute, so a broken token is not asked for
    /// every second.
    pub fn account(&mut self, path: &str, field: &str) -> Result<String, ForgeError> {
        if let Some((at, error)) = &self.account_failed
            && at.elapsed() < ACCOUNT_RETRY
        {
            return Err(error.clone());
        }
        let result = (|| {
            let Got::Body { text, .. } = self.get(path, None)? else {
                return Err(ForgeError::Other("no account in the answer".into()));
            };
            let value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|_| ForgeError::Other("the answer is not JSON".into()))?;
            value[field]
                .as_str()
                .filter(|login| !login.is_empty() && login.len() <= 255)
                .map(str::to_owned)
                .ok_or_else(|| ForgeError::Other("no account in the answer".into()))
        })();
        match &result {
            Ok(_) => self.account_failed = None,
            Err(error) => self.account_failed = Some((Instant::now(), error.clone())),
        }
        result
    }
}

/// `scheme://authority` of a URL.
fn origin(url: &str) -> &str {
    let after = url.find("://").map_or(0, |at| at + 3);
    let end = url[after..].find('/').map_or(url.len(), |at| after + at);
    &url[..end]
}

fn transport(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "timed out".into(),
        ureq::Error::HostNotFound => "the host was not found".into(),
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed => "could not connect".into(),
        _ => "the request failed".into(),
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

/// A 403 or 429's rate-limit headers.
#[derive(Default)]
pub struct Limits {
    pub retry_after: Option<String>,
    /// `X-RateLimit-Reset` or `RateLimit-Reset`: epoch seconds, or seconds
    /// from now when it is too small to be a time.
    pub reset: Option<String>,
    pub remaining: Option<String>,
}

impl Limits {
    pub fn error(&self, status: u16, now_ms: u64) -> ForgeError {
        let seconds = |text: &Option<String>| text.as_deref().and_then(|t| t.parse::<u64>().ok());
        let retry_at_ms = if let Some(after) = seconds(&self.retry_after) {
            Some(now_ms + after.min(86_400) * 1000)
        } else {
            seconds(&self.reset).map(|reset| {
                if reset >= 1_000_000_000 {
                    (reset * 1000).min(now_ms + 86_400_000)
                } else {
                    now_ms + reset.min(86_400) * 1000
                }
            })
        };
        let limited =
            status == 429 || self.retry_after.is_some() || self.remaining.as_deref() == Some("0");
        if limited {
            ForgeError::RateLimited { retry_at_ms }
        } else {
            ForgeError::NotFound
        }
    }
}

/// Each chain's items, and the listing's joined ETag.
pub type Lists<T> = (Vec<Vec<T>>, Option<String>);

/// One paged listing: `path` with its query (without `page`).
pub struct Chain {
    pub path: String,
}

/// Reads each chain's pages, `per_page` items each, until a short page or
/// `want` items, conditional on the joined ETag of a previous read: `None`
/// when every chain answered 304. A chain's ETag is kept only when it fit in
/// one page (a later page can change alone), and the listing's only when
/// every chain's was: the chains' ETags joined by newlines.
pub fn read_chains<T: DeserializeOwned>(
    api: &mut Api,
    chains: &[Chain],
    per_page: usize,
    want: usize,
    etag: Option<&str>,
) -> Result<Option<Lists<T>>, ForgeError> {
    let tags: Vec<Option<&str>> = match etag.map(|tag| tag.split('\n').collect::<Vec<_>>()) {
        Some(tags) if tags.len() == chains.len() => tags.into_iter().map(Some).collect(),
        _ => vec![None; chains.len()],
    };
    let page_path = |chain: &Chain, page: usize| {
        let sep = if chain.path.contains('?') { '&' } else { '?' };
        format!("{}{sep}page={page}", chain.path)
    };
    let mut firsts = Vec::with_capacity(chains.len());
    for (chain, tag) in chains.iter().zip(&tags) {
        firsts.push(api.get(&page_path(chain, 1), *tag)?);
    }
    if firsts.iter().all(|got| matches!(got, Got::NotModified)) {
        return Ok(None);
    }
    let pages = want.div_ceil(per_page.max(1)).max(1);
    let mut lists = Vec::with_capacity(chains.len());
    let mut chain_tags = Vec::with_capacity(chains.len());
    for (chain, first) in chains.iter().zip(firsts) {
        let first = match first {
            Got::NotModified => api.get(&page_path(chain, 1), None)?,
            got => got,
        };
        let Got::Body { text, etag } = first else {
            return Err(ForgeError::Other("HTTP 304 without a validator".into()));
        };
        let mut items: Vec<T> = parse(&text)?;
        let mut more = items.len() >= per_page;
        let mut tag = etag;
        let mut page = 1;
        while more && items.len() < want && page < pages {
            page += 1;
            tag = None;
            let Got::Body { text, .. } = api.get(&page_path(chain, page), None)? else {
                return Err(ForgeError::Other("HTTP 304 without a validator".into()));
            };
            let next: Vec<T> = parse(&text)?;
            more = next.len() >= per_page;
            items.extend(next);
        }
        if more {
            tag = None;
        }
        lists.push(items);
        chain_tags.push(tag);
    }
    let joined = chain_tags
        .into_iter()
        .collect::<Option<Vec<String>>>()
        .map(|tags| tags.join("\n"));
    Ok(Some((lists, joined)))
}

/// GET `path` and read its JSON as `T`, unconditionally.
pub fn get_json<T: DeserializeOwned>(api: &mut Api, path: &str) -> Result<T, ForgeError> {
    let Got::Body { text, .. } = api.get(path, None)? else {
        return Err(ForgeError::Other("HTTP 304 without a validator".into()));
    };
    serde_json::from_str(&text).map_err(|_| ForgeError::Other("the answer is not JSON".into()))
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<Vec<T>, ForgeError> {
    serde_json::from_str(text).map_err(|_| ForgeError::Other("the answer is not a list".into()))
}

/// RFC 3339 (`2026-11-18T10:20:30.123+02:00`, `…Z`) as epoch milliseconds.
pub fn parse_time(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[13] != b':' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let mut rest = &text[19..];
    let mut millis = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        let first: String = fraction[..digits]
            .chars()
            .chain("000".chars())
            .take(3)
            .collect();
        millis = first.parse::<i64>().ok()?;
        rest = &fraction[digits..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hours = rest.get(1..3)?.parse::<i64>().ok()?;
            let minutes = rest.get(4..6)?.parse::<i64>().ok()?;
            sign * (hours * 3600 + minutes * 60)
        }
    };
    let seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds * 1000 + millis).ok()
}

/// The start of the UTC day of `ms`: a `since` that stays the same all day
/// keeps a list's URL, so its ETag can answer 304.
pub fn day_start(ms: u64) -> u64 {
    ms - ms % 86_400_000
}

/// Epoch milliseconds as `2026-11-18T10:20:30Z`.
pub fn format_time(ms: u64) -> String {
    let seconds = (ms / 1000) as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// A path segment, percent-encoded.
pub fn segment(text: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(text, SET).to_string()
}

/// One kind's items for a listing: the open ones, then those closed since
/// `query.closed_since_ms` to fill `query.limit`, each once, newest first.
pub fn assemble(open: Vec<Item>, closed: Vec<Item>, query: &ListQuery) -> Vec<Item> {
    let mut seen = std::collections::HashSet::new();
    let mut items: Vec<Item> = Vec::new();
    for item in open
        .into_iter()
        .filter(|item| item.state == ItemState::Open)
    {
        if items.len() < query.limit && seen.insert(item.number) {
            items.push(item);
        }
    }
    let mut closed: Vec<Item> = closed
        .into_iter()
        .filter(|item| item.state != ItemState::Open && item.updated_ms >= query.closed_since_ms)
        .collect();
    closed.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
    for item in closed {
        if items.len() < query.limit && seen.insert(item.number) {
            items.push(item);
        }
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_with_offsets_and_fractions_and_print_back() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2026-11-18T10:20:30Z"), Some(1_794_997_230_000));
        assert_eq!(
            parse_time("2026-11-18T12:20:30.25+02:00"),
            Some(1_794_997_230_250)
        );
        assert_eq!(
            parse_time("2026-11-18T05:20:30.123456-05:00"),
            Some(1_794_997_230_123)
        );
        assert_eq!(parse_time("yesterday"), None);
        assert_eq!(format_time(1_794_997_230_999), "2026-11-18T10:20:30Z");
        assert_eq!(format_time(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(
            format_time(day_start(1_794_997_230_999)),
            "2026-11-18T00:00:00Z"
        );
    }

    #[test]
    fn bases_are_https_or_loopback_http() {
        assert_eq!(
            checked_base("https://git.example.dev/api/v1/").unwrap(),
            "https://git.example.dev/api/v1"
        );
        assert!(checked_base("http://127.0.0.1:8080/api/v4").is_ok());
        assert!(checked_base("http://[::1]:80/api").is_ok());
        assert!(checked_base("http://git.example.dev/api").is_err());
        assert!(checked_base("http://127.0.0.1.evil.dev/api").is_err());
        assert!(checked_base("https://user@host/api").is_err());
        assert!(checked_base("ftp://host").is_err());
    }

    #[test]
    fn rate_limits_name_their_reset() {
        let now = 1_000_000_000_000;
        let limits = |retry: Option<&str>, reset: Option<&str>, remaining: Option<&str>| Limits {
            retry_after: retry.map(Into::into),
            reset: reset.map(Into::into),
            remaining: remaining.map(Into::into),
        };
        assert_eq!(
            limits(Some("30"), None, None).error(429, now),
            ForgeError::RateLimited {
                retry_at_ms: Some(now + 30_000)
            }
        );
        assert_eq!(
            limits(None, Some("1000000600"), Some("0")).error(403, now),
            ForgeError::RateLimited {
                retry_at_ms: Some(1_000_000_600_000)
            }
        );
        assert_eq!(
            limits(None, Some("60"), None).error(429, now),
            ForgeError::RateLimited {
                retry_at_ms: Some(now + 60_000)
            }
        );
        assert_eq!(
            limits(None, None, None).error(429, now),
            ForgeError::RateLimited { retry_at_ms: None }
        );
        assert_eq!(
            limits(None, None, Some("12")).error(403, now),
            ForgeError::NotFound
        );
    }

    #[test]
    fn graphql_sits_beside_the_rest_base_on_its_origin() {
        let api = |base: &str| Api::new(base, Box::new(|| Ok(String::new()))).unwrap();
        assert_eq!(
            api("https://api.github.com").graphql_url(),
            "https://api.github.com/graphql"
        );
        assert_eq!(
            api("https://ghe.example.dev/api/v3").graphql_url(),
            "https://ghe.example.dev/api/graphql"
        );
        assert_eq!(
            api("http://127.0.0.1:8080/api/v4").graphql_url(),
            "http://127.0.0.1:8080/api/graphql"
        );
        assert_eq!(origin("https://a.dev:8/x/y"), "https://a.dev:8");
        let mut other = api("https://a.dev/api/v4");
        assert!(matches!(
            other.graphql("https://b.dev/api/graphql", "{}", serde_json::Value::Null),
            Err(ForgeError::Other(_))
        ));
    }

    #[test]
    fn segments_encode_slashes() {
        assert_eq!(segment("group/sub/app"), "group%2Fsub%2Fapp");
        assert_eq!(segment("me.app_x-1 b"), "me.app_x-1%20b");
    }
}
