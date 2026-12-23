//! Issues and pull requests from the owner's forges as a plugin page
//! (docs/dev/forges.md): the repos their projects' folders name as remotes,
//! read by a fetch thread on `vendetta_forge::poll`'s schedule, kept in
//! memory and a cache on disk (`cache`), and published as page `forges` beside the Overview, with a page
//! per item built on request.
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use vendetta_credentials::{SecretSource, TokenSource};
use vendetta_forge::{
    Detail, Forge, ForgeError, ForgeKind, Item, ListQuery, Listing, RepoId, fake::Fake,
    parse_remote, poll, web_link,
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};

mod cache;
mod forgejo;
mod github;
mod gitlab;
mod http;
mod page;
mod projects;

const ID: &str = "forges";
const CALL_TIME: Duration = Duration::from_secs(30);
/// Projects' remotes are read again this often, and on Refresh.
const REMAP: Duration = Duration::from_secs(10 * 60);
/// While no project has a repo, as when the plugin starts before the terminal
/// host lists any, they are read again this often.
const REMAP_EMPTY: Duration = Duration::from_secs(15);
/// At most this many item pages are kept; the least recently wanted goes.
const MAX_ITEM_PAGES: usize = 32;
/// A host whose login failed is asked again this often.
const ACCOUNT_RETRY_MS: u64 = 60 * 1000;
/// An item's description and comments are read again when its page is
/// opened this long after the last read (sooner when the item changed).
const DETAIL_FRESH_MS: u64 = 2 * 60 * 1000;
/// After a failed read, this long.
const DETAIL_RETRY_MS: u64 = 15 * 1000;

/// Issues and pull requests from GitHub, GitLab, and Forgejo for your projects' repositories.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// Sample items on a made-up host, for trying the page and for tests.
    fake: bool,
    /// The forges to read, one table each.
    hosts: Vec<HostSettings>,
}

/// One forge host to read issues and pull requests from.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct HostSettings {
    /// Which forge the host runs: `github`, `gitlab`, or `forgejo`.
    kind: ForgeKind,
    /// The forge's host name: `github.com` for GitHub and `gitlab.com` for GitLab
    /// when unset; a Forgejo host must name it.
    host: Option<String>,
    /// The API's base URL, when not the forge's usual one for the host.
    api: Option<String>,
    /// The token to read the forge with; for GitHub, your GitHub connection when unset.
    /// Required for GitLab and Forgejo.
    #[schemars(with = "Option<vendetta_credentials::TokenSource>")]
    token: Option<HostToken>,
    /// Repositories, as `OWNER/REPO`, to list besides those your projects' remotes name.
    #[serde(default)]
    repos: Vec<String>,
}

/// A host's `token`: `{command}`, `{env}`, or `{secret}`, read through the
/// worker's `secret_config` at its path in `[plugins.forges]`.
#[derive(Deserialize)]
#[serde(untagged)]
enum HostToken {
    Source(TokenSource),
    Secret(
        #[expect(
            dead_code,
            reason = "the worker reads the reference from the config itself"
        )]
        SecretSource,
    ),
}

impl HostSettings {
    fn host(&self) -> Result<String> {
        match (&self.host, self.kind) {
            (Some(host), _) => Ok(host.to_ascii_lowercase()),
            (None, ForgeKind::Github) => Ok("github.com".into()),
            (None, ForgeKind::Gitlab) => Ok("gitlab.com".into()),
            (None, kind) => anyhow::bail!("A {} host needs `host`", kind.as_str()),
        }
    }

    /// The API's base: `api`, else the kind's default for the host.
    fn api(&self, host: &str) -> String {
        self.api.clone().unwrap_or_else(|| match self.kind {
            ForgeKind::Github if host == "github.com" => "https://api.github.com".into(),
            ForgeKind::Github => format!("https://{host}/api/v3"),
            ForgeKind::Gitlab => format!("https://{host}/api/v4"),
            ForgeKind::Forgejo => format!("https://{host}/api/v1"),
        })
    }
}

use vendetta_protocol::now_ms;

/// What the fetch thread and the main loop share.
#[derive(Default)]
struct State {
    /// Each repo some project names, to that project.
    projects: BTreeMap<RepoId, String>,
    /// Configured repos, besides those.
    extra: Vec<RepoId>,
    repos: BTreeMap<RepoId, poll::Repo>,
    /// The login on each host, once it answered.
    accounts: BTreeMap<String, String>,
    /// The last login each host answered, kept from the cache: whose items
    /// are the owner's.
    logins: BTreeMap<String, String>,
    /// A host that cannot be read at all, and why.
    host_problems: BTreeMap<String, String>,
    changed: bool,
    /// When the owner last asked for a Refresh no pass has taken yet.
    hurry: Option<u64>,
    /// A change the cache on disk lacks.
    unsaved: bool,
    /// The terminal listed sessions at least once: until then the
    /// cache's repos are kept though no project names them yet.
    listed: bool,
    /// The item pages built, by id, least recently wanted first: at most
    /// `MAX_ITEM_PAGES`.
    item_pages: VecDeque<String>,
    /// Each item page's description and comments, once read.
    details: BTreeMap<String, Fetched>,
    /// Item pages whose detail the fetch thread is to read, in order.
    detail_wanted: Vec<(String, Item)>,
}

/// An item's detail as read at `at_ms`, when the item was `updated_ms`.
struct Fetched {
    at_ms: u64,
    updated_ms: u64,
    result: Result<Detail, ForgeError>,
}

impl State {
    /// The repos a pass reads those due of, a Refresh asked since the last one taken.
    fn next_pass(&mut self) -> Vec<RepoId> {
        let wanted = self.wanted();
        let hurry = self.hurry.take();
        if self.listed {
            let before = self.repos.len();
            self.repos.retain(|repo, _| wanted.contains(repo));
            if self.repos.len() != before {
                self.changed = true;
                self.unsaved = true;
            }
        }
        for repo in &wanted {
            let cache = self.repos.entry(repo.clone()).or_default();
            if let Some(asked) = hurry {
                cache.hurry(asked);
            }
        }
        wanted
    }

    /// The repos to read: mapped and configured, at most `poll::MAX_REPOS`.
    fn wanted(&self) -> Vec<RepoId> {
        let mut wanted: Vec<RepoId> = self.projects.keys().cloned().collect();
        for repo in &self.extra {
            if !wanted.contains(repo) {
                wanted.push(repo.clone());
            }
        }
        if wanted.len() > poll::MAX_REPOS {
            eprintln!(
                "vendetta-forges: {} repos; reading the first {}",
                wanted.len(),
                poll::MAX_REPOS
            );
            wanted.truncate(poll::MAX_REPOS);
        }
        wanted
    }

    /// Asks for `page`'s detail unless a fresh one is held or asked for:
    /// fresh is read since the item last changed, and, when `opened`,
    /// within `DETAIL_FRESH_MS` (`DETAIL_RETRY_MS` after a failure).
    fn want_detail(&mut self, page: &str, item: &Item, opened: bool, now: u64) {
        if self.detail_wanted.iter().any(|(id, _)| id == page) {
            return;
        }
        if let Some(fetched) = self.details.get(page) {
            let fresh_for = if fetched.result.is_ok() {
                DETAIL_FRESH_MS
            } else {
                DETAIL_RETRY_MS
            };
            let same = fetched.updated_ms == item.updated_ms;
            if same && (!opened || now.saturating_sub(fetched.at_ms) < fresh_for) {
                return;
            }
        }
        self.detail_wanted.push((page.to_owned(), item.clone()));
    }

    /// Item page `id`, with what is known of its detail.
    fn item_page(&self, id: &str) -> Option<Value> {
        let item = self.item(id)?;
        let shown = match self.details.get(id).map(|fetched| &fetched.result) {
            None => page::Shown::Loading,
            Some(Ok(detail)) => page::Shown::Detail(detail),
            Some(Err(error)) => page::Shown::Failed(detail_sentence(error)),
        };
        Some(page::item(item, self.projects.get(&item.repo), shown))
    }

    fn item(&self, page: &str) -> Option<&Item> {
        self.repos
            .values()
            .flat_map(|repo| &repo.items)
            .find(|item| page::item_page(item) == page)
    }

    fn view(&self) -> page::View<'_> {
        let mut problems: Vec<(String, String)> = self
            .host_problems
            .iter()
            .map(|(host, why)| (host.clone(), why.clone()))
            .collect();
        for (repo, cache) in &self.repos {
            if let Some(error) = &cache.error
                && !self.host_problems.contains_key(&repo.host)
            {
                problems.push((repo.to_string(), sentence(error)));
            }
        }
        page::View {
            items: self.repos.values().flat_map(|repo| &repo.items).collect(),
            projects: &self.projects,
            accounts: &self.logins,
            problems,
        }
    }
}

fn sentence(error: &ForgeError) -> String {
    match error {
        ForgeError::Unauthorized => "The token was refused: connect again or check it".into(),
        ForgeError::RateLimited { .. } => "Rate limited: trying again later".into(),
        ForgeError::NotFound => "Not found, or this account cannot see it".into(),
        ForgeError::Other(_) => "Couldn't read it: trying again later".into(),
    }
}

fn detail_sentence(error: &ForgeError) -> &'static str {
    match error {
        ForgeError::Unauthorized => "The token was refused.",
        ForgeError::RateLimited { .. } => "Rate limited: open it again later.",
        ForgeError::NotFound => "Not found, or this account cannot see it.",
        ForgeError::Other(_) => "Open it again to retry.",
    }
}

/// Reads the details wanted from `forge`'s host, one at a time.
fn serve_details(state: &Mutex<State>, forge: &mut dyn Forge, heartbeat: &Heartbeat) {
    loop {
        let wanted = {
            let mut state = state.lock().unwrap();
            let at = state
                .detail_wanted
                .iter()
                .position(|(_, item)| item.repo.host == forge.host());
            at.map(|at| state.detail_wanted.remove(at))
        };
        let Some((page, item)) = wanted else { return };
        heartbeat.beat();
        let result = forge.detail(&item);
        if let Err(error) = &result {
            eprintln!(
                "vendetta-forges: {} {}: {error}",
                item.repo,
                item.reference()
            );
        }
        let mut state = state.lock().unwrap();
        // A page dropped meanwhile keeps nothing.
        if state.item_pages.contains(&page) {
            state.details.insert(
                page,
                Fetched {
                    at_ms: now_ms(),
                    updated_ms: item.updated_ms,
                    result,
                },
            );
            state.changed = true;
        }
    }
}

/// How long a `{secret}` token waits for the worker (it waits 30 s for the
/// password manager).
const SECRET_TIME: Duration = Duration::from_secs(40);

/// What loads the `token` of `[[plugins.forges.hosts]]` number `index`.
fn token_loader(token: &HostToken, index: usize, client: &Arc<Client>) -> http::LoadToken {
    match token {
        HostToken::Source(source) => {
            let source = source.clone();
            Box::new(move || source.load(&AtomicBool::new(false)))
        }
        HostToken::Secret(_) => {
            let client = client.clone();
            Box::new(move || {
                let answer = client.call_timeout(
                    "secret_config",
                    json!({"path": ["hosts", index.to_string(), "token"]}),
                    SECRET_TIME,
                );
                // The worker's error names a code, never the value.
                let answer = answer.map_err(|_| anyhow::anyhow!("The secret is not available"))?;
                answer["value"]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .context("The secret is empty")
            })
        }
    }
}

/// The forge for configured host number `index`.
fn make(
    settings: &HostSettings,
    host: &str,
    index: usize,
    client: &Arc<Client>,
) -> Result<Box<dyn Forge>> {
    let name = match settings.kind {
        ForgeKind::Github => "GitHub",
        ForgeKind::Gitlab => "GitLab",
        ForgeKind::Forgejo => "Forgejo",
    };
    if settings.kind == ForgeKind::Github && settings.token.is_none() {
        // The github plugin's connection: its token, on request.
        let api = http::Api::new(&settings.api(host), github::plugin_token(host.to_owned()))
            .with_context(|| format!("{name} on {host}"))?;
        return Ok(Box::new(github::Github::new(host.to_owned(), api)));
    }
    let token = settings
        .token
        .as_ref()
        .with_context(|| format!("{name} on {host} needs `token`"))?;
    if let HostToken::Source(source) = token {
        source.validate()?;
    }
    let api = http::Api::new(&settings.api(host), token_loader(token, index, client))
        .with_context(|| format!("{name} on {host}"))?;
    Ok(match settings.kind {
        ForgeKind::Github => Box::new(github::Github::new(host.to_owned(), api)),
        ForgeKind::Gitlab => Box::new(gitlab::Gitlab::new(host.to_owned(), api)),
        ForgeKind::Forgejo => Box::new(forgejo::Forgejo::new(host.to_owned(), api)),
    })
}

/// Reads each forge's due repos, forever, one at a time.
fn fetch(state: Arc<Mutex<State>>, mut forges: Vec<Box<dyn Forge>>) {
    let heartbeat = Heartbeat::new("forges fetch", Duration::from_secs(120));
    let mut account_next: BTreeMap<String, u64> = BTreeMap::new();
    loop {
        heartbeat.beat();
        let now = now_ms();
        let query = ListQuery {
            closed_since_ms: now.saturating_sub(poll::CLOSED_DAYS * 24 * 3_600_000),
            limit: poll::LIMIT,
        };
        let wanted = state.lock().unwrap().next_pass();
        for forge in &mut forges {
            serve_details(&state, forge.as_mut(), &heartbeat);
            let host = forge.host().to_owned();
            let known = state.lock().unwrap().accounts.contains_key(&host);
            if !known {
                // Without a login nothing on the host reads: try it each
                // minute, and read its repos at once when it comes.
                if now < account_next.get(&host).copied().unwrap_or(0) {
                    continue;
                }
                match forge.account() {
                    Ok(account) => {
                        let mut state = state.lock().unwrap();
                        state.accounts.insert(host.clone(), account.clone());
                        if state.logins.insert(host.clone(), account.clone()) != Some(account) {
                            state.unsaved = true;
                        }
                        state.host_problems.remove(&host);
                        for (repo, cache) in &mut state.repos {
                            if repo.host == host && cache.failures > 0 {
                                cache.failures = 0;
                                cache.next_ms = now;
                            }
                        }
                        state.changed = true;
                    }
                    Err(error) => {
                        account_next.insert(host.clone(), now + ACCOUNT_RETRY_MS);
                        let mut state = state.lock().unwrap();
                        // Retried each minute: said once until it changes.
                        let problem = sentence(&error);
                        if state.host_problems.get(&host) != Some(&problem) {
                            eprintln!("vendetta-forges: {host}: {error}");
                            state.host_problems.insert(host.clone(), problem);
                            state.changed = true;
                        }
                        continue;
                    }
                }
            }
            for repo in wanted.iter().filter(|repo| repo.host == host) {
                // An opened item page waits for one repo's read at most.
                serve_details(&state, forge.as_mut(), &heartbeat);
                let etag = {
                    let state = state.lock().unwrap();
                    let cache = &state.repos[repo];
                    if !cache.due(now) {
                        continue;
                    }
                    cache.etag.clone()
                };
                // A link the apps would refuse never reaches the page.
                let outcome =
                    forge
                        .list(repo, &query, etag.as_deref())
                        .map(|listing| match listing {
                            Listing::Items { mut items, etag } => {
                                items.retain(|item| web_link(&item.url));
                                Listing::Items { items, etag }
                            }
                            other => other,
                        });
                if let Err(error) = &outcome {
                    eprintln!("vendetta-forges: {repo}: {error}");
                }
                let listed = outcome.is_ok();
                let open = {
                    let mut state = state.lock().unwrap();
                    let unauthorized = outcome == Err(ForgeError::Unauthorized);
                    let cache = state.repos.get_mut(repo).expect("wanted");
                    let had_error = cache.error.is_some();
                    let changed = cache.record(now_ms(), outcome);
                    let has_error = cache.error.is_some();
                    let open = cache.open_pulls();
                    if unauthorized {
                        // Asked again with the next token.
                        state.accounts.remove(&host);
                    }
                    state.changed |= changed || had_error != has_error;
                    state.unsaved = true;
                    open
                };
                if !listed {
                    continue;
                }
                // CI and review move without the listing: read them each time.
                let statuses = if open.is_empty() {
                    Ok(BTreeMap::new())
                } else {
                    forge.pulls(repo, &open)
                };
                if let Err(error) = &statuses {
                    eprintln!("vendetta-forges: {repo}: CI and reviews: {error}");
                }
                let mut state = state.lock().unwrap();
                let cache = state.repos.get_mut(repo).expect("wanted");
                let changed = cache.record_pulls(now_ms(), statuses);
                state.changed |= changed;
                state.unsaved = true;
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// The projects as `list_tmux_sessions` names them, `(tmux_session_name, cwd)`, asked
/// on a connection of their own: one opened before the tmux host started
/// never lists its sessions.
fn sessions() -> Result<Vec<(String, String)>> {
    let client = Client::from_env("forges-projects")?;
    let listed = client.call_timeout("list_tmux_sessions", json!({}), CALL_TIME)?;
    Ok(listed["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|session| {
            Some((
                session["tmux_session_name"].as_str()?.to_owned(),
                session["cwd"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// The fake's repos: one per project (`me/NAME`), else `me/app`.
fn fake_projects(sessions: &[(String, String)]) -> BTreeMap<RepoId, String> {
    sessions
        .iter()
        .take(4)
        .map(|(name, _)| {
            let path = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>();
            (
                RepoId {
                    host: "git.example.dev".into(),
                    path: format!("me/{path}"),
                },
                name.clone(),
            )
        })
        .collect()
}

/// Writes the cache when it lacks a change.
fn save(state: &Mutex<State>, path: &std::path::Path) {
    let snapshot = {
        let mut state = state.lock().unwrap();
        std::mem::take(&mut state.unsaved).then(|| (state.logins.clone(), state.repos.clone()))
    };
    if let Some((logins, repos)) = snapshot
        && let Err(error) = cache::save(path, &logins, &repos)
    {
        eprintln!("vendetta-forges: the cache: {error:#}");
    }
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-forges", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-forges",
        env!("CARGO_PKG_VERSION"),
        "Issues and pull requests from your forges; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "forges")?;
    let settings = config.settings.context("Configure [plugins.forges]")?;
    let client = Arc::new(Client::from_env(ID)?);
    client.subscribe(&[Topic::UiCalls, Topic::Resync])?;

    // The cache's items are published before the first read.
    let cache_path = cache::path();
    let loaded = cache::load(&cache_path).unwrap_or_default();
    let state = Arc::new(Mutex::new(State {
        changed: true,
        repos: loaded.repos,
        logins: loaded.accounts,
        ..State::default()
    }));
    let mut forges: Vec<Box<dyn Forge>> = Vec::new();
    for (index, host_settings) in settings.hosts.iter().enumerate() {
        let host = host_settings.host()?;
        for path in &host_settings.repos {
            let repo = parse_remote(&format!("https://{host}/{path}"))
                .with_context(|| format!("{host}: {path} is not OWNER/REPO"))?;
            state.lock().unwrap().extra.push(repo);
        }
        match make(host_settings, &host, index, &client) {
            Ok(forge) => forges.push(forge),
            Err(error) => {
                eprintln!("vendetta-forges: {error:#}");
                let mut state = state.lock().unwrap();
                state.host_problems.insert(host, format!("{error:#}"));
            }
        }
    }
    if settings.fake {
        let projects = fake_projects(&sessions()?);
        let mut repos: Vec<&str> = projects.keys().map(|repo| repo.path.as_str()).collect();
        if repos.is_empty() {
            repos.push("me/app");
            state.lock().unwrap().extra.push(RepoId {
                host: "git.example.dev".into(),
                path: "me/app".into(),
            });
        }
        forges.push(Box::new(Fake::sample(
            ForgeKind::Forgejo,
            "git.example.dev",
            "me",
            &repos,
            now_ms(),
        )));
    }
    let remap = |state: &Mutex<State>| -> Result<()> {
        let sessions = sessions()?;
        let projects = if settings.fake {
            fake_projects(&sessions)
        } else {
            projects::map(&sessions)
        };
        let mut state = state.lock().unwrap();
        state.listed |= !sessions.is_empty();
        if state.projects != projects {
            state.projects = projects;
            state.changed = true;
        }
        Ok(())
    };
    remap(&state)?;
    {
        // Off the main loop: a slow disk never holds up the page.
        let (state, path) = (state.clone(), cache_path.clone());
        thread::Builder::new()
            .name("forges-cache".into())
            .spawn(move || {
                loop {
                    thread::sleep(cache::save_every());
                    save(&state, &path);
                }
            })?;
    }
    {
        let state = state.clone();
        thread::Builder::new()
            .name("forges-fetch".into())
            .spawn(move || fetch(state, forges))?;
    }
    let mut last_remap = Instant::now();

    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("forges", Duration::from_secs(120));
    let mut badge = None;
    while heartbeat.running(&client)? {
        let empty = state.lock().unwrap().projects.is_empty();
        let mut remap_now = last_remap.elapsed() >= if empty { REMAP_EMPTY } else { REMAP };
        let built = {
            let mut state = state.lock().unwrap();
            std::mem::take(&mut state.changed).then(|| {
                let (page, mine) = page::build(&state.view());
                // An open item page whose item changed reads its detail again.
                let now = now_ms();
                for id in state.item_pages.clone() {
                    if let Some(item) = state.item(&id).cloned() {
                        state.want_detail(&id, &item, false, now);
                    }
                }
                let items: Vec<Value> = state
                    .item_pages
                    .iter()
                    .filter_map(|id| state.item_page(id))
                    .collect();
                (page, mine, items)
            })
        };
        if let Some((page, mine, items)) = built {
            client.call_timeout("ui_set_page", page, CALL_TIME)?;
            for item in items {
                client.call_timeout("ui_set_page", item, CALL_TIME)?;
            }
            if badge != Some(mine) {
                client.call_timeout(
                    "ui_set_contributions",
                    json!({"contributions": page::contributions(mine),
                        "on_demand": [page::ITEM_PREFIX]}),
                    CALL_TIME,
                )?;
                badge = Some(mine);
            }
        }
        match client.next_event(Duration::from_millis(250))? {
            Some(Event::UiCall { call, plugin }) if plugin == ID => {
                let taken = client.call_timeout("ui_take", json!({"call": call}), CALL_TIME)?;
                let reply = match taken["action"].as_str() {
                    Some("refresh") => {
                        state.lock().unwrap().hurry = Some(now_ms());
                        remap_now = true;
                        json!({"call": call, "result": {"notice": "Refreshing"}})
                    }
                    _ => json!({"call": call, "error": "Unknown action"}),
                };
                client.call_timeout("ui_reply", reply, CALL_TIME)?;
            }
            Some(Event::UiWanted { plugin, page }) if plugin == ID => {
                let (built, dropped) = {
                    let mut state = state.lock().unwrap();
                    match state.item(&page).cloned() {
                        Some(item) => {
                            state.item_pages.retain(|id| *id != page);
                            state.item_pages.push_back(page.clone());
                            let mut dropped = None;
                            if state.item_pages.len() > MAX_ITEM_PAGES {
                                dropped = state.item_pages.pop_front();
                            }
                            if let Some(old) = &dropped {
                                state.details.remove(old);
                                state.detail_wanted.retain(|(id, _)| id != old);
                            }
                            state.want_detail(&page, &item, true, now_ms());
                            (state.item_page(&page), dropped)
                        }
                        None => (None, None),
                    }
                };
                if let Some(old) = dropped {
                    client.call_timeout("ui_remove_page", json!({"page": old}), CALL_TIME)?;
                }
                if let Some(built) = built {
                    client.call_timeout("ui_set_page", built, CALL_TIME)?;
                }
            }
            Some(Event::Resync) => state.lock().unwrap().changed = true,
            _ => {}
        }
        if remap_now {
            last_remap = Instant::now();
            remap(&state)?;
        }
    }
    save(&state, &cache_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pass over many repos takes longer than the shortest time between two
    /// reads: a Refresh asked while it ran is judged by when it was asked.
    #[test]
    fn a_refresh_asked_during_a_long_pass_reads_no_repo_twice() {
        let now = now_ms();
        let asked = now - 3 * poll::MIN_REFRESH_MS;
        let repo = |path: &str| RepoId {
            host: "git.example.dev".into(),
            path: path.into(),
        };
        let mut state = State {
            extra: vec![repo("me/early"), repo("me/late")],
            hurry: Some(asked),
            ..State::default()
        };
        for (path, read) in [
            ("me/early", asked - 2 * poll::MIN_REFRESH_MS),
            ("me/late", asked + poll::MIN_REFRESH_MS),
        ] {
            let mut cache = poll::Repo::default();
            cache.record(read, Ok(Listing::NotModified));
            state.repos.insert(repo(path), cache);
        }
        state.next_pass();
        assert!(state.repos[&repo("me/early")].due(now));
        assert!(!state.repos[&repo("me/late")].due(now), "read since");
        assert!(state.hurry.is_none());
    }

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("forges");
    }
}
