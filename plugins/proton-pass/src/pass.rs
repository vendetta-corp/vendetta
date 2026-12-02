//! The `secrets-pass` service's methods over pass-cli: vaults are the vault
//! shares the session reaches (by share id), items are found by id or exact
//! title, never a first match, and a value is read one field at a time.
//! Vault and item lists are kept in memory for five minutes. A value is read
//! from pass-cli for each reveal, after the session is checked, and zeroed
//! once answered; nothing is written anywhere.

use crate::{
    fault::{self, Fault},
    session::{Command, Session},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    DESCRIBE, DescribeArgs, Described, ErrorCode, Item, ItemUrls, MAX_REFERENCES, MAX_SEARCH,
    MAX_VALUE, ProviderState, ProviderStatus, REVEAL, RevealArgs, Revealed, SAVE, SEARCH, STATUS,
    SaveArgs, Saved, SearchArgs, SearchResult, SecretValue, URLS, UrlsArgs, Vault, VaultName,
};
use zeroize::Zeroize;
use zeroize::Zeroizing;

pub const SCHEME: &str = "pass";
pub const NAME: &str = "Proton Pass";
/// How long a vault or item list is kept.
pub const KEPT: Duration = Duration::from_secs(5 * 60);
const LIST_LIMIT: usize = 16 * 1024 * 1024;
/// A share role's permission bit for creating items (pass-cli's `Create`).
const CREATE: u64 = 1 << 2;
/// Field names a saved login keeps for itself.
const RESERVED: [&str; 8] = [
    "title", "note", "username", "email", "url", "urls", "totp", "totp_uri",
];
const MAX_URLS: usize = 16;
const UNKNOWN_SAVE: Fault =
    Fault::failed("the save's outcome is unknown; search before saving again");
const MAX_TEXT: usize = 1024;

#[derive(Clone)]
struct Share {
    id: String,
    name: String,
    writable: bool,
}

#[derive(Clone)]
struct Summary {
    id: String,
    title: String,
    kind: String,
}

pub struct Provider {
    session: Session,
    kept: Duration,
    vaults: Option<(Instant, Vec<Share>)>,
    items: HashMap<String, (Instant, Vec<Summary>)>,
}

fn args<T: DeserializeOwned>(value: Value) -> Result<T, Fault> {
    serde_json::from_value(value).map_err(|_| Fault::failed("bad arguments"))
}

fn answer(value: impl serde::Serialize) -> Result<Value, Fault> {
    serde_json::to_value(value).map_err(|_| Fault::failed("the answer could not be written"))
}

fn arg(text: impl Into<OsString>) -> OsString {
    text.into()
}

/// `--name=value`, so a value starting with `-` is never read as an option.
fn option(name: &str, value: &str) -> OsString {
    format!("--{name}={value}").into()
}

/// An id or name as a reference or the worker gives it: plain text.
fn plain(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control)
}

/// Every string in a `urls` list anywhere in an item's JSON.
fn collect_urls(value: &Value, urls: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                if key == "urls"
                    && let Value::Array(list) = inner
                {
                    urls.extend(
                        list.iter()
                            .filter_map(|url| url.as_str().map(str::to_owned)),
                    );
                } else {
                    collect_urls(inner, urls);
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|inner| collect_urls(inner, urls)),
        _ => {}
    }
}

/// Every TOTP-code-shaped string (6 to 10 digits) in `item totp`'s JSON.
fn collect_codes(value: &Value, codes: &mut Vec<String>) {
    match value {
        Value::String(text)
            if (6..=10).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            codes.push(text.clone());
        }
        Value::Object(map) => map.values().for_each(|inner| collect_codes(inner, codes)),
        Value::Array(list) => list.iter().for_each(|inner| collect_codes(inner, codes)),
        _ => {}
    }
}

/// Zeroes every string in `value`: an item's JSON holds its password.
fn scrub(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Object(map) => map.values_mut().for_each(scrub),
        Value::Array(list) => list.iter_mut().for_each(scrub),
        _ => {}
    }
}

/// The contract's kind for pass-cli's `item_type`.
fn kind(item_type: &str) -> String {
    match item_type {
        "credit_card" => "card".into(),
        other => other.into(),
    }
}

/// The field each kind keeps its secret in, as search lists it.
fn main_fields(kind: &str) -> Vec<String> {
    match kind {
        "login" | "wifi" => vec!["password".into()],
        "note" => vec!["note".into()],
        "card" => vec!["number".into()],
        "ssh_key" => vec!["private_key".into()],
        _ => Vec::new(),
    }
}

fn writable(role: &Value) -> bool {
    match role {
        Value::String(role) => matches!(role.as_str(), "Owner" | "Manager" | "Editor"),
        Value::Object(custom) => custom
            .get("Custom")
            .and_then(|custom| custom.get("permission"))
            .and_then(Value::as_u64)
            .is_some_and(|permission| permission & CREATE != 0),
        _ => false,
    }
}

/// One of `named`, by id first, then by an exact name, never a first match.
fn one<'a, T>(
    all: &'a [T],
    wanted: &str,
    id: impl Fn(&T) -> &str,
    name: impl Fn(&T) -> &str,
) -> Result<&'a T, Fault> {
    if let Some(found) = all.iter().find(|entry| id(entry) == wanted) {
        return Ok(found);
    }
    let mut named = all.iter().filter(|entry| name(entry) == wanted);
    match (named.next(), named.next()) {
        (Some(found), None) => Ok(found),
        (Some(_), Some(_)) => Err(fault::AMBIGUOUS),
        (None, _) => Err(fault::NOT_FOUND),
    }
}

/// pass-cli's login template, borrowing the values it carries.
#[derive(Serialize)]
struct Template<'a> {
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<&'a str>,
    urls: &'a [String],
    extra_fields: Vec<Extra<'a>>,
}

#[derive(Serialize)]
struct Extra<'a> {
    kind: &'static str,
    title: &'a str,
    value: &'a str,
}

impl Provider {
    pub fn new(session: Session) -> Self {
        Self::with_lifetime(session, KEPT)
    }

    /// As [`Provider::new`], keeping lists for `kept`.
    pub fn with_lifetime(session: Session, kept: Duration) -> Self {
        Self {
            session,
            kept,
            vaults: None,
            items: HashMap::new(),
        }
    }

    pub fn handle(
        &mut self,
        method: &str,
        value: Value,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Value, Fault> {
        self.forget_old();
        match method {
            STATUS => answer(self.status(deadline, stop)),
            SEARCH => answer(self.search(args(value)?, deadline, stop)?),
            DESCRIBE => answer(self.describe(args(value)?, deadline, stop)?),
            REVEAL => {
                let revealed = self.reveal(args(value)?, deadline, stop)?;
                let answered = answer(&revealed);
                drop(Zeroizing::new(revealed.value.into_inner()));
                answered
            }
            URLS => answer(self.urls(args(value)?, deadline, stop)?),
            SAVE => {
                let mut saving: SaveArgs = args(value)?;
                let fields = std::mem::take(&mut saving.fields);
                let saved = self.save(saving, &fields, deadline, stop);
                for (_, value) in fields {
                    drop(Zeroizing::new(value.into_inner()));
                }
                answer(saved?)
            }
            _ => Err(Fault::failed("unknown method")),
        }
    }

    fn fresh(&self, at: Instant) -> bool {
        at.elapsed() < self.kept
    }

    fn forget_old(&mut self) {
        let kept = self.kept;
        self.items.retain(|_, (at, _)| at.elapsed() < kept);
        if self
            .vaults
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() >= kept)
        {
            self.vaults = None;
        }
    }

    /// Forgets every list, as when the session changes.
    fn forget_all(&mut self) {
        self.vaults = None;
        self.items.clear();
    }

    /// A read-only pass-cli command's stdout; a session that ended since it
    /// was checked is renewed and the command run once more.
    fn read(
        &mut self,
        args: &[OsString],
        reason: Option<&str>,
        limit: usize,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Vec<u8>, Fault> {
        let command = Command {
            args,
            reason,
            stdin: None,
            stdout_limit: limit,
        };
        let dir = self.session.ensure(false, deadline, stop)?;
        let mut output = self.session.pass(&dir, &command, deadline, stop)?;
        if output.success {
            return Ok(std::mem::take(&mut output.stdout));
        }
        let diagnostic = output.diagnostic();
        if !fault::signed_out_marker(&diagnostic) {
            return Err(fault::classify(&diagnostic, false));
        }
        self.forget_all();
        let dir = self.session.ensure(true, deadline, stop)?;
        let mut output = self.session.pass(&dir, &command, deadline, stop)?;
        if output.success {
            Ok(std::mem::take(&mut output.stdout))
        } else {
            Err(fault::classify(&output.diagnostic(), false))
        }
    }

    fn parse<T: DeserializeOwned>(stdout: &[u8]) -> Result<T, Fault> {
        serde_json::from_slice(stdout)
            .map_err(|_| Fault::failed("pass-cli answered in an unknown shape"))
    }

    fn shares(
        &mut self,
        refresh: bool,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Vec<Share>, Fault> {
        if !refresh
            && let Some((at, shares)) = &self.vaults
            && self.fresh(*at)
        {
            return Ok(shares.clone());
        }
        #[derive(Deserialize)]
        struct Listed {
            shares: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            name: String,
            #[serde(default)]
            share_type: Option<String>,
            #[serde(default)]
            share_role: Value,
        }
        let stdout = self.read(
            &[
                arg("share"),
                arg("list"),
                option("only-vaults", "true"),
                option("output", "json"),
            ],
            None,
            LIST_LIMIT,
            deadline,
            stop,
        )?;
        let listed: Listed = Self::parse(&stdout)?;
        let shares: Vec<Share> = listed
            .shares
            .into_iter()
            .filter(|entry| {
                entry
                    .share_type
                    .as_deref()
                    .is_none_or(|kind| kind == "Vault")
            })
            .map(|entry| Share {
                writable: writable(&entry.share_role),
                id: entry.id,
                name: entry.name,
            })
            .collect();
        self.vaults = Some((Instant::now(), shares.clone()));
        Ok(shares)
    }

    fn summaries(
        &mut self,
        share: &str,
        refresh: bool,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Vec<Summary>, Fault> {
        if !refresh
            && let Some((at, items)) = self.items.get(share)
            && self.fresh(*at)
        {
            return Ok(items.clone());
        }
        #[derive(Deserialize)]
        struct Listed {
            items: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            title: String,
            item_type: String,
        }
        let stdout = self.read(
            &[
                arg("item"),
                arg("list"),
                option("share-id", share),
                option("filter-state", "active"),
                option("output", "json"),
            ],
            None,
            LIST_LIMIT,
            deadline,
            stop,
        )?;
        let listed: Listed = Self::parse(&stdout)?;
        let items: Vec<Summary> = listed
            .items
            .into_iter()
            .map(|entry| Summary {
                id: entry.id,
                title: entry.title,
                kind: kind(&entry.item_type),
            })
            .collect();
        self.items
            .insert(share.to_owned(), (Instant::now(), items.clone()));
        Ok(items)
    }

    fn item(share: &Share, summary: &Summary, fields: Vec<String>) -> Item {
        Item {
            id: summary.id.clone(),
            vault: VaultName {
                id: share.id.clone(),
                name: share.name.clone(),
            },
            title: summary.title.clone(),
            kind: summary.kind.clone(),
            fields,
            username: None,
            urls: Vec::new(),
        }
    }

    /// `status {}`: never an error; a session that is not ready says why in
    /// `state` and lists no vaults.
    fn status(&mut self, deadline: Instant, stop: &AtomicBool) -> ProviderStatus {
        let found = self
            .session
            .ensure(false, deadline, stop)
            .and_then(|_| self.shares(false, deadline, stop));
        let (state, vaults) = match found {
            Ok(shares) => (
                ProviderState::Ready,
                shares
                    .into_iter()
                    .map(|share| Vault {
                        id: share.id,
                        name: share.name,
                        writable: share.writable,
                    })
                    .collect(),
            ),
            Err(fault) => {
                self.forget_all();
                let state = match fault.code {
                    ErrorCode::Locked => ProviderState::Locked,
                    ErrorCode::SignedOut => ProviderState::SignedOut,
                    _ => ProviderState::Error,
                };
                eprintln!("vendetta-proton-pass: status: {fault}");
                (state, Vec::new())
            }
        };
        ProviderStatus {
            name: NAME.into(),
            state,
            account: self.session.account().map(str::to_owned),
            vaults,
        }
    }

    /// `search`: items whose title holds the query, any case, in the vaults
    /// named (every one when `vaults` is absent; none when it is empty).
    fn search(
        &mut self,
        args: SearchArgs,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<SearchResult, Fault> {
        let limit = args.limit.min(MAX_SEARCH);
        let mut found = Vec::new();
        if limit == 0 || args.vaults.as_ref().is_some_and(Vec::is_empty) {
            return Ok(SearchResult { items: found });
        }
        let query = args.query.to_lowercase();
        let shares = self.shares(false, deadline, stop)?;
        let chosen = shares.iter().filter(|share| {
            args.vaults
                .as_ref()
                .is_none_or(|ids| ids.contains(&share.id))
        });
        for share in chosen {
            for summary in self.summaries(&share.id, false, deadline, stop)? {
                if summary.title.to_lowercase().contains(&query) {
                    let fields = main_fields(&summary.kind);
                    found.push(Self::item(share, &summary, fields));
                    if found.len() == limit {
                        return Ok(SearchResult { items: found });
                    }
                }
            }
        }
        Ok(SearchResult { items: found })
    }

    fn find_share(
        &mut self,
        wanted: &str,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Share, Fault> {
        let mut refreshed = self.vaults.is_none();
        let mut shares = self.shares(false, deadline, stop)?;
        loop {
            match one(&shares, wanted, |share| &share.id, |share| &share.name) {
                Err(fault) if fault == fault::NOT_FOUND && !refreshed => {
                    refreshed = true;
                    shares = self.shares(true, deadline, stop)?;
                }
                found => return found.cloned(),
            }
        }
    }

    fn find_item(
        &mut self,
        share: &str,
        wanted: &str,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Summary, Fault> {
        let mut refreshed = !self.items.contains_key(share);
        let mut items = self.summaries(share, false, deadline, stop)?;
        loop {
            match one(&items, wanted, |item| &item.id, |item| &item.title) {
                Err(fault) if fault == fault::NOT_FOUND && !refreshed => {
                    refreshed = true;
                    items = self.summaries(share, true, deadline, stop)?;
                }
                found => return found.cloned(),
            }
        }
    }

    /// One field's value, as `item view --field` prints it, less the line
    /// end it adds.
    fn view(
        &mut self,
        share: &str,
        item: &str,
        field: &str,
        reason: &str,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<SecretValue, Fault> {
        let mut stdout = Zeroizing::new(self.read(
            &[
                arg("item"),
                arg("view"),
                option("share-id", share),
                option("item-id", item),
                option("field", field),
            ],
            Some(reason),
            MAX_VALUE + 1,
            deadline,
            stop,
        )?);
        if stdout.last() == Some(&b'\n') {
            stdout.pop();
        }
        if stdout.len() > MAX_VALUE {
            return Err(fault::TOO_LARGE);
        }
        String::from_utf8(std::mem::take(&mut *stdout))
            .map(SecretValue::new)
            .map_err(|error| {
                drop(Zeroizing::new(error.into_bytes()));
                Fault::failed("the value is not text")
            })
    }

    /// `describe {reference}`: the vault and item it names, one each, and the
    /// field as named. It reads no value: a field the item lacks is
    /// `secrets_no_field` at `reveal`, so Proton Pass logs only real reads.
    fn describe(
        &mut self,
        args: DescribeArgs,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Described, Fault> {
        let reference = args.reference;
        if reference.scheme() != SCHEME {
            return Err(fault::NOT_FOUND);
        }
        let share = self.find_share(reference.vault(), deadline, stop)?;
        let summary = self.find_item(&share.id, reference.item(), deadline, stop)?;
        let fields = main_fields(&summary.kind);
        Ok(Described {
            item: Self::item(&share, &summary, fields),
            field: reference.field_or_default().to_owned(),
        })
    }

    /// `reveal {vault, item, field, reason}`, by the ids `describe` gave and
    /// the field as named, read anew each time with the call's reason.
    fn reveal(
        &mut self,
        args: RevealArgs,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Revealed, Fault> {
        if ![&args.vault, &args.item, &args.field]
            .iter()
            .all(|text| plain(text))
        {
            return Err(fault::NOT_FOUND);
        }
        let value = match args.field.to_lowercase().as_str() {
            // The current code, never the seed.
            "totp" => self.totp(&args.vault, &args.item, &args.reason, deadline, stop)?,
            // A login keeps its sign-in name as a username or an email.
            "username" => match self.view(
                &args.vault,
                &args.item,
                "username",
                &args.reason,
                deadline,
                stop,
            ) {
                Ok(value) if !value.expose().is_empty() => value,
                Ok(_) | Err(fault::NO_FIELD) => self.view(
                    &args.vault,
                    &args.item,
                    "email",
                    &args.reason,
                    deadline,
                    stop,
                )?,
                Err(other) => return Err(other),
            },
            _ => self.view(
                &args.vault,
                &args.item,
                &args.field,
                &args.reason,
                deadline,
                stop,
            )?,
        };
        if value.expose().is_empty() {
            return Err(fault::NO_FIELD);
        }
        Ok(Revealed { value })
    }

    /// `urls {vault, item}`: the login URLs, read from the item's JSON, every
    /// other text in it zeroed before it is dropped.
    fn urls(
        &mut self,
        args: UrlsArgs,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<ItemUrls, Fault> {
        if ![&args.vault, &args.item].iter().all(|text| plain(text)) {
            return Err(fault::NOT_FOUND);
        }
        let mut item = self.item_json(
            &[
                arg("item"),
                arg("view"),
                option("share-id", &args.vault),
                option("item-id", &args.item),
                option("output", "json"),
            ],
            &args.reason,
            deadline,
            stop,
        )?;
        let mut urls = Vec::new();
        collect_urls(&item, &mut urls);
        scrub(&mut item);
        urls.retain(|url| plain(url));
        urls.truncate(MAX_URLS);
        Ok(ItemUrls { urls })
    }

    /// The item's current TOTP code, from `item totp`.
    fn totp(
        &mut self,
        share: &str,
        item: &str,
        reason: &str,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<SecretValue, Fault> {
        let mut answer = self.item_json(
            &[
                arg("item"),
                arg("totp"),
                option("share-id", share),
                option("item-id", item),
                option("output", "json"),
            ],
            reason,
            deadline,
            stop,
        )?;
        let mut codes = Vec::new();
        collect_codes(&answer, &mut codes);
        scrub(&mut answer);
        codes.dedup();
        match codes.len() {
            1 => Ok(SecretValue::new(codes.remove(0))),
            0 => Err(fault::NO_FIELD),
            _ => {
                codes.iter_mut().for_each(Zeroize::zeroize);
                Err(Fault::failed("the item has more than one TOTP code"))
            }
        }
    }

    /// pass-cli's JSON answer to `args`, read with `reason`; the raw output
    /// zeroed.
    fn item_json(
        &mut self,
        args: &[OsString],
        reason: &str,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Value, Fault> {
        let stdout = Zeroizing::new(self.read(args, Some(reason), LIST_LIMIT, deadline, stop)?);
        serde_json::from_slice(&stdout)
            .map_err(|_| Fault::failed("pass-cli answered in an unknown shape"))
    }

    /// `save`: a new login in vault `vault`, its values on pass-cli's stdin.
    /// `password` is the login's password, any other field a hidden field of
    /// that name; `note` is set afterwards. Never retried.
    fn save(
        &mut self,
        args: SaveArgs,
        fields: &BTreeMap<String, SecretValue>,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Saved, Fault> {
        if !plain(&args.title) || args.title.trim().is_empty() {
            return Err(Fault::failed("an item needs a title of plain text"));
        }
        if fields.is_empty() || fields.len() > MAX_REFERENCES {
            return Err(Fault::failed("an item needs between one and eight values"));
        }
        if args.urls.len() > MAX_URLS
            || !args.urls.iter().all(|url| plain(url))
            || args.username.as_deref().is_some_and(|name| !plain(name))
        {
            return Err(Fault::failed("a username or URL is not plain text"));
        }
        let mut password = None;
        let mut extra = Vec::new();
        for (name, value) in fields {
            if !plain(name) || name.contains('.') {
                return Err(Fault::failed("a field's name is not plain text"));
            }
            if value.expose().len() > MAX_VALUE {
                return Err(fault::TOO_LARGE);
            }
            if value.expose().is_empty() {
                return Err(Fault::failed("a field has no value"));
            }
            let lower = name.to_lowercase();
            if lower == "password" {
                password = Some(value.expose());
            } else if RESERVED.contains(&lower.as_str()) {
                return Err(Fault::failed(
                    "a field's name is one the login keeps for itself",
                ));
            } else {
                extra.push(Extra {
                    kind: "hidden",
                    title: name,
                    value: value.expose(),
                });
            }
        }
        let share = self.find_share(&args.vault, deadline, stop)?;
        if share.id != args.vault {
            return Err(fault::NOT_FOUND);
        }
        if !share.writable {
            return Err(fault::READ_ONLY);
        }
        let template = Template {
            title: &args.title,
            username: args.username.as_deref(),
            password,
            urls: &args.urls,
            extra_fields: extra,
        };
        // Sized up front, so no grown copy of the values is left behind unzeroed.
        let room = fields
            .values()
            .map(|value| value.expose().len() * 6)
            .sum::<usize>()
            + 64 * 1024;
        let mut payload = Zeroizing::new(Vec::with_capacity(room));
        serde_json::to_writer(&mut *payload, &template)
            .map_err(|_| Fault::failed("the item could not be written"))?;
        drop(template);
        // A save checks its session first and is never run twice.
        let dir = self.session.ensure(true, deadline, stop)?;
        let output = self.session.pass(
            &dir,
            &Command {
                args: &[
                    arg("item"),
                    arg("create"),
                    arg("login"),
                    option("share-id", &share.id),
                    option("from-template", "-"),
                ],
                reason: Some(&args.reason),
                stdin: Some(&payload),
                stdout_limit: 4096,
            },
            deadline,
            stop,
        );
        drop(payload);
        self.items.remove(&share.id);
        // Started, a create may have happened whatever came back.
        let mut output = output.map_err(|fault| {
            if fault == fault::NOT_INSTALLED {
                fault
            } else {
                UNKNOWN_SAVE
            }
        })?;
        if !output.success {
            return Err(fault::classify(&output.diagnostic(), true));
        }
        let id = String::from_utf8(std::mem::take(&mut output.stdout)).unwrap_or_default();
        let id = id.trim();
        if !plain(id) || id.chars().any(char::is_whitespace) {
            return Err(UNKNOWN_SAVE);
        }
        if let Some(note) = args.note.as_deref().filter(|note| !note.trim().is_empty()) {
            let noted = self.session.pass(
                &dir,
                &Command {
                    args: &[
                        arg("item"),
                        arg("update"),
                        option("share-id", &share.id),
                        option("item-id", id),
                        arg("--field"),
                        format!("note={note}").into(),
                    ],
                    reason: Some(&args.reason),
                    stdin: None,
                    stdout_limit: 64 * 1024,
                },
                deadline,
                stop,
            );
            if !noted.is_ok_and(|output| output.success) {
                eprintln!("vendetta-proton-pass: a saved item's note was not recorded");
            }
        }
        let mut fields: Vec<String> = fields
            .keys()
            .map(|name| {
                if name.eq_ignore_ascii_case("password") {
                    "password".into()
                } else {
                    name.clone()
                }
            })
            .collect();
        fields.sort();
        Ok(Saved {
            item: Item {
                id: id.to_owned(),
                vault: VaultName {
                    id: share.id,
                    name: share.name,
                },
                title: args.title,
                kind: "login".into(),
                fields,
                username: args.username,
                urls: args.urls,
            },
        })
    }
}
