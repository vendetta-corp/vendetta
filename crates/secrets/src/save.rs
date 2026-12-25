//! Secret saving (`save`), held-value handoff (`saved_after`), and what becomes of
//! a value whose save failed (`kept`).

use crate::requests::{Held, Open};
use crate::save_target::{name_of, until};
use crate::sight::Asker;
use crate::{SaveAsk, Secrets, Who, actor_of, cut, error, new_id, requester_is};
use anyhow::{Result, bail, ensure};
use std::{sync::atomic::AtomicBool, time::Instant};
use vendetta_protocol::{
    now_ms,
    secrets::{
        Access, Actor, AuditAction, AuditItem, Changed, ErrorCode, GrantedBy, Item, KEPT,
        MAX_REASON, MAX_REFERENCES, MAX_SEARCH, MAX_VALUE, RequestState, SaveArgs, SaveTarget,
        Saved, SearchArgs, SecretRef, VaultName,
    },
};

/// Most login URLs a save lists.
const MAX_URLS: usize = 16;

/// A save let through: where it goes, and its values.
struct Placed {
    scheme: String,
    vault: VaultName,
    title: String,
    held: Held,
    granted: GrantedBy,
}

/// What a failure would lose: a save's values, and the request that is theirs, a
/// card's or an earlier failed save's.
struct Unsaved {
    held: Held,
    id: Option<String>,
}

impl Secrets {
    /// `secret_save`: a new item, at once for the owner's terminal, in a
    /// `save_vaults` vault, or with YOLO; else once the owner allows it, into
    /// the vault the owner picks. The values wait in memory meanwhile, and
    /// after a save that failed ([`Self::kept`]).
    pub(crate) fn save(
        &self,
        who: &Who,
        mut ask: SaveAsk,
        stop: &AtomicBool,
    ) -> Result<(SecretRef, Saved, GrantedBy)> {
        if matches!(who, Who::Plugin { .. }) {
            bail!("owner_only: secret_save is for agents and the owner");
        }
        let valued = |held: &Held| held.fields.values().any(|value| !value.expose().is_empty());
        // Whether the caller has the value too, and not the worker alone.
        let sent = valued(&ask.held);
        if !sent && ask.request.is_some() {
            ask.named = std::mem::take(&mut ask.held.fields).into_keys().collect();
        }
        let mut unsaved = sent.then(|| Unsaved {
            held: ask.held.clone(),
            id: None,
        });
        let mut again = None;
        let outcome = if ask.hold {
            Err(self.unknown(who, &ask, &mut unsaved))
        } else {
            self.take_again(who, &mut ask, sent).and_then(|()| {
                if !sent && valued(&ask.held) {
                    again = ask.request.take();
                    unsaved = Some(Unsaved {
                        held: ask.held.clone(),
                        id: again.clone(),
                    });
                }
                self.save_values(who, ask, &mut unsaved, stop)
            })
        };
        // Saved, on a card, or kept under that card's id from here on.
        if let Some(again) = &again
            && unsaved.as_ref().and_then(|left| left.id.as_ref()) != Some(again)
        {
            self.requests.forget_kept(again);
        }
        outcome.map_err(|failed| match unsaved {
            Some(left) => self.kept(who, left, sent, failed),
            None => failed,
        })
    }

    /// What a value handed over (`hold`) is answered: its card, when an earlier
    /// call left one open that holds it, so that no second is opened; else that
    /// what became of the save is unknown, and it is kept.
    fn unknown(&self, who: &Who, ask: &SaveAsk, unsaved: &mut Option<Unsaved>) -> anyhow::Error {
        let theirs = |open: &Open| {
            is_mine(who, &open.request.requester)
                && open.request.save.as_ref().is_some_and(|save| {
                    save.title == ask.title
                        && (save.vault.id == ask.vault || save.vault.name == ask.vault)
                        && ask
                            .scheme
                            .as_ref()
                            .is_none_or(|scheme| *scheme == save.scheme)
                })
        };
        let mut cards = self.requests.holding(now_ms());
        cards.retain(theirs);
        let same = |open: &&Open| {
            let held = open.held.as_ref();
            held.is_some_and(|held| held.fields == ask.held.fields)
        };
        // A stopping worker's cards end with it.
        if let Some(card) = cards.iter().find(same)
            && !self.is_stopping()
        {
            *unsaved = None;
            return error(ErrorCode::Pending, &format!("request {}", card.request.id));
        }
        let other = cards.last().map_or(String::new(), |card| {
            format!(
                ". Request {} saves another value under this title, not this one",
                card.request.id
            )
        });
        error(
            ErrorCode::Failed,
            &format!("what became of the save is unknown: search before saving it again{other}"),
        )
    }

    /// Puts a failed save's values in the call that names their request, to be
    /// saved as it says.
    fn take_again(&self, who: &Who, ask: &mut SaveAsk, sent: bool) -> Result<()> {
        let now = now_ms();
        let Some(request) = &ask.request else {
            return Ok(());
        };
        let Some((requester, fields)) = self.requests.kept_for(request, now) else {
            return Ok(());
        };
        if !is_mine(who, &requester) {
            return Err(error(ErrorCode::NotFound, "no such request"));
        }
        ensure!(!sent, "{}", holds_already(request));
        let names = kept_as(fields, &ask.named)?;
        // Refused while the value still waits: what this call gives of its own.
        check_fields(names.iter().map(String::as_str), &ask.held)?;
        check_details(&ask.held)?;
        // Another call may have taken them just now.
        let Some(kept) = self.requests.take_kept(request, now) else {
            return Ok(());
        };
        let given = std::mem::take(&mut ask.held);
        ask.held = Held {
            fields: names.into_iter().zip(kept.fields.into_values()).collect(),
            username: given.username.or(kept.username),
            urls: if given.urls.is_empty() {
                kept.urls
            } else {
                given.urls
            },
            note: given.note.or(kept.note),
        };
        Ok(())
    }

    fn is_stopping(&self) -> bool {
        self.stopping
            .lock()
            .unwrap()
            .is_some_and(|stopping| stopping())
    }

    /// `failed` with the request its values wait under, so a save that failed
    /// loses none: in memory only, for the same caller, as long as a request
    /// lives. `sent`: the caller has them too.
    fn kept(
        &self,
        who: &Who,
        Unsaved { held, id }: Unsaved,
        sent: bool,
        failed: anyhow::Error,
    ) -> anyhow::Error {
        let text = format!("{failed:#}");
        if self.is_stopping() {
            // No code: the caller hands the value it sent to the next worker (`hold`).
            let lost = if sent {
                ""
            } else {
                "; the value it kept is lost, unless the vault has it"
            };
            return anyhow::anyhow!("worker_stopping: the worker is restarting ({text}){lost}");
        }
        let Some((held, dropped)) = keepable(held) else {
            return anyhow::anyhow!("{text}; the value is lost: no vault takes it");
        };
        let text = if dropped.is_empty() {
            text
        } else {
            format!(
                "{text}; not kept, as it does not fit: the {}",
                dropped.join(", the ")
            )
        };
        let id = id.unwrap_or_else(|| new_id("r-"));
        if self.requests.keep(&id, actor_of(who), held, now_ms()) {
            anyhow::anyhow!("{text}; {KEPT}{id}")
        } else {
            anyhow::anyhow!(
                "{text}; the worker does not keep the value: too many failed saves are kept already"
            )
        }
    }

    /// Settles where the save goes and that it may. `unsaved` is the values a
    /// failure would lose.
    fn place(
        &self,
        who: &Who,
        ask: SaveAsk,
        unsaved: &mut Option<Unsaved>,
        stop: &AtomicBool,
    ) -> Result<Placed> {
        let until = until(ask.wait_ms);
        if let Some(id) = &ask.request {
            // Asked again: the held values, or the ones made since, in the
            // owner's pick.
            let open = self.own_request(id, |requester| is_mine(who, requester))?;
            let save = saves(&open)?;
            match &open.held {
                Some(held) if held.fields.is_empty() => {
                    same_save(&save, &ask.title, ask.held.fields.keys())?;
                }
                Some(_) if !ask.held.fields.is_empty() => {
                    bail!("{}", holds_already(id));
                }
                // A field named for the value held is the one the owner was asked for.
                Some(_) if !ask.named.is_empty() => {
                    same_save(&save, &save.title, ask.named.iter())?;
                }
                _ => {}
            }
            let (vault, held, granted) =
                self.saved_after(open, ask.held.fields, until, unsaved, stop)?;
            return Ok(Placed {
                vault: vault.unwrap_or(save.vault),
                scheme: save.scheme,
                title: save.title,
                held,
                granted,
            });
        }
        check_save(
            &ask.title,
            ask.held.fields.keys().map(String::as_str),
            &ask.held,
        )?;
        let effective = self.effective()?;
        let target = self.save_target(
            who,
            &effective,
            ask.scheme.as_deref(),
            &ask.vault,
            &ask.title,
            stop,
        )?;
        let fields: Vec<String> = ask.held.fields.keys().cloned().collect();
        self.provider_takes(who, &target, &ask.title, &fields, stop)?;
        let chosen = name_of(&target.vault);
        if let Some(granted) = self.save_at_once(who, &effective, &target) {
            return Ok(Placed {
                scheme: target.scheme,
                vault: chosen,
                title: ask.title,
                held: ask.held,
                granted,
            });
        }
        let Who::Agent(agent) = who else {
            bail!("The owner's terminal saves at once");
        };
        let open = self.open_save(
            agent,
            &target,
            &ask.title,
            fields,
            ask.held,
            ask.reason.as_deref(),
        )?;
        if let Some(left) = unsaved
            && let Some(from) = left.id.replace(open.request.id.clone())
        {
            self.requests.moved(from, &open.request.id);
        }
        let (vault, held, granted) =
            self.saved_after(open, Default::default(), until, unsaved, stop)?;
        Ok(Placed {
            scheme: target.scheme,
            vault: vault.unwrap_or(chosen),
            title: ask.title,
            held,
            granted,
        })
    }

    fn save_values(
        &self,
        who: &Who,
        ask: SaveAsk,
        unsaved: &mut Option<Unsaved>,
        stop: &AtomicBool,
    ) -> Result<(SecretRef, Saved, GrantedBy)> {
        let reason = ask
            .reason
            .as_deref()
            .map(|reason| cut(reason, MAX_REASON))
            .filter(|reason| !reason.is_empty());
        let asker = Asker::of(who);
        let Placed {
            scheme,
            vault,
            title,
            held,
            granted,
        } = self.place(who, ask, unsaved, stop)?;
        // Before the item exists: from then on the answer names it, and never fails.
        let sure = sure_reference(&scheme, &vault, &title)?;
        let outcome = self.providers.save(
            &scheme,
            &SaveArgs {
                vault: vault.id.clone(),
                title: title.clone(),
                username: held.username.clone(),
                urls: held.urls.clone(),
                fields: held.fields,
                note: held.note.clone(),
                reason: reason.clone().unwrap_or_else(|| "Vendetta".to_owned()),
            },
            &Asker::of(who).granted(Some(granted.clone()), None),
            stop,
        );
        if outcome.is_ok() {
            *unsaved = None;
        }
        let code = match &outcome {
            Ok(_) => "ok".to_owned(),
            Err(failed) => ErrorCode::of(&format!("{failed:#}"))
                .unwrap_or(ErrorCode::Failed)
                .as_str()
                .to_owned(),
        };
        let recorded = self.with_store(|store| {
            // The once grant a decision gave is used up.
            if let GrantedBy::Grant { grant, .. } = &granted {
                store.grants.retain(|found| found.id != *grant);
                store.save_grants()?;
            }
            let mut entry = Self::entry(AuditAction::Save, actor_of(who), &code);
            entry.items = vec![AuditItem {
                scheme: scheme.clone(),
                vault: vault.name.clone(),
                title: title.clone(),
                field: None,
            }];
            entry.granted = Some(granted.clone());
            entry.reason = reason;
            self.audit(store, entry);
            Ok(())
        });
        // The save's own outcome is the answer, recorded or not.
        if let Err(error) = recorded {
            eprintln!("Secrets: a save was not recorded: {error:#}");
        }
        self.changed(&[Changed::Audit, Changed::Grants]);
        let saved = outcome?;
        Ok((
            self.reference_to(sure, &vault, &saved.item, &asker, stop),
            saved,
            granted,
        ))
    }

    /// The reference to a saved item, by names where they are unique, else by the
    /// provider's ids, so it is never ambiguous; `sure` when those cannot be
    /// written.
    fn reference_to(
        &self,
        sure: SecretRef,
        vault: &VaultName,
        item: &Item,
        asker: &Asker,
        stop: &AtomicBool,
    ) -> SecretRef {
        let (scheme, title) = (sure.scheme(), sure.item());
        let vault_alone = self
            .providers
            .status(scheme, asker, stop)
            .is_ok_and(|status| {
                let alike = status.vaults.iter().filter(|one| one.name == vault.name);
                alike.count() == 1
            });
        let alike = SearchArgs {
            query: title.to_owned(),
            vaults: Some(vec![vault.id.clone()]),
            limit: MAX_SEARCH,
        };
        let title_alone = self
            .providers
            .search(scheme, &alike, asker, stop)
            .is_ok_and(|found| found.items.iter().filter(|one| one.title == title).count() <= 1);
        let titles = [title_alone.then_some(title), Some(&item.id)];
        let vaults = [vault_alone.then_some(&vault.name), Some(&vault.id)];
        let named = titles.into_iter().flatten().find_map(|title| {
            let mut vaults = vaults.into_iter().flatten();
            vaults.find_map(|vault| SecretRef::new(scheme, vault, title, None).ok())
        });
        named.unwrap_or(sure)
    }

    /// Waits for the owner on a save request: the vault picked, and how it was
    /// granted.
    pub(crate) fn save_decided(
        &self,
        open: Open,
        until: Instant,
        stop: &AtomicBool,
    ) -> Result<(Option<VaultName>, GrantedBy)> {
        let id = open.request.id.clone();
        let asked = self.await_decision(open, until, stop);
        match asked.state {
            RequestState::Granted => {}
            RequestState::Pending => {
                return Err(error(ErrorCode::Pending, &format!("request {id}")));
            }
            RequestState::Denied => return Err(error(ErrorCode::Denied, "")),
            RequestState::Expired => return Err(error(ErrorCode::Expired, "")),
        }
        let settled = self
            .requests
            .get(&id)
            .ok_or_else(|| error(ErrorCode::Expired, ""))?;
        Ok((settled.vault, asked.granted.unwrap_or(GrantedBy::Owner)))
    }

    /// Refuses once the save grant a decision gave is revoked, expired, or
    /// used; `using` uses it up.
    pub(crate) fn save_stands(&self, granted: &GrantedBy, using: bool) -> Result<()> {
        let GrantedBy::Grant { grant, .. } = granted else {
            return Ok(());
        };
        let now = now_ms();
        let stood = self.with_store(|store| {
            let stands = store.grants.iter().any(|found| {
                found.id == *grant
                    && found.access == Access::Save
                    && found.expires_ms.is_none_or(|end| end > now)
            });
            if stands && using {
                store.grants.retain(|found| found.id != *grant);
                store.save_grants()?;
            }
            Ok(stands)
        })?;
        if stood {
            Ok(())
        } else {
            Err(error(ErrorCode::Expired, ""))
        }
    }

    /// Waits for the owner on a save request: the vault picked, the values
    /// (the held ones, taken so they are saved once, else `made` since the
    /// owner was asked), and how it was granted.
    fn saved_after(
        &self,
        open: Open,
        made: std::collections::BTreeMap<String, vendetta_protocol::secrets::SecretValue>,
        until: Instant,
        unsaved: &mut Option<Unsaved>,
        stop: &AtomicBool,
    ) -> Result<(Option<VaultName>, Held, GrantedBy)> {
        let id = open.request.id.clone();
        let sent = !made.is_empty();
        let (vault, granted) = match self.save_decided(open, until, stop) {
            Ok(decided) => decided,
            Err(failed) => {
                match ErrorCode::of(&failed.to_string()) {
                    // The owner's word, unlike a provider's: the values go.
                    Some(ErrorCode::Denied) => {
                        *unsaved = None;
                        return Err(error(
                            ErrorCode::Denied,
                            "the owner said no; the value is dropped",
                        ));
                    }
                    // A card asked ahead of its value takes none before it is decided.
                    Some(ErrorCode::Pending) if sent => {
                        return Err(error(
                            ErrorCode::Failed,
                            &format!("the owner has not decided request {id} yet"),
                        ));
                    }
                    // They wait on the card, as long as this worker runs.
                    Some(ErrorCode::Pending) if !self.is_stopping() => *unsaved = None,
                    _ => {}
                }
                return Err(failed);
            }
        };
        // The grant is used up here, before the provider is called.
        let stands = self.save_stands(&granted, true);
        let Some(mut held) = self.requests.take_held(&id) else {
            // The call that took them answers for them; one made since is this call's.
            if !sent {
                *unsaved = None;
            }
            return Err(spent());
        };
        if held.fields.is_empty() {
            held.fields = made;
        }
        *unsaved = Some(Unsaved {
            held: held.clone(),
            id: Some(id),
        });
        stands?;
        Ok((vault, held, granted))
    }
}

/// A reference that names `title` in `vault`, by its id when that can be written:
/// `save_target` let through no vault without one.
fn sure_reference(scheme: &str, vault: &VaultName, title: &str) -> Result<SecretRef> {
    SecretRef::new(scheme, &vault.id, title, None)
        .or_else(|_| SecretRef::new(scheme, &vault.name, title, None))
        .map_err(|_| error(ErrorCode::Failed, "no reference can name the item"))
}

/// A save's request whose values are gone from it: a call took them, such as the
/// one that opened the card, or its time is over.
pub(crate) fn spent() -> anyhow::Error {
    error(
        ErrorCode::Expired,
        "the request ended, and its value may be saved: search, then try the request again, before making another",
    )
}

/// Whether `requester` is `who`.
pub(crate) fn is_mine(who: &Who, requester: &Actor) -> bool {
    match who {
        Who::Agent(agent) => requester_is(requester, agent),
        _ => *requester == actor_of(who),
    }
}

/// The save a request asks for.
pub(crate) fn saves(open: &Open) -> Result<SaveTarget> {
    let save = open.request.save.clone();
    save.ok_or_else(|| error(ErrorCode::NotFound, "no such save request"))
}

/// Refuses a value for another save than the one the owner was asked for.
pub(crate) fn same_save<'a>(
    save: &SaveTarget,
    title: &str,
    fields: impl Iterator<Item = &'a String>,
) -> Result<()> {
    let fields: std::collections::BTreeSet<&String> = fields.collect();
    ensure!(
        save.title == title && fields == save.fields.iter().collect(),
        "secrets_failed: the owner was asked to save “{}”, field {}: give the same --title and --field, or leave --request out to ask for another save",
        save.title,
        save.fields.join(", ")
    );
    Ok(())
}

/// The names a kept value's `fields` are saved under: their own, or the one
/// `named` for a single field.
pub(crate) fn kept_as(fields: Vec<String>, named: &[String]) -> Result<Vec<String>> {
    if named.is_empty()
        || named.iter().all(|name| fields.contains(name)) && named.len() == fields.len()
    {
        return Ok(fields);
    }
    ensure!(
        named.len() == 1 && fields.len() == 1,
        "secrets_failed: the request keeps the fields {}; only a single one can be saved under another name",
        fields.join(", ")
    );
    Ok(named.to_vec())
}

fn holds_already(request: &str) -> String {
    format!(
        "secrets_failed: request {request} holds a value already; leave --request out to save another"
    )
}

/// What is kept of a failed save, within a save's bounds: `None` when a field is not;
/// else without the parts that do not fit, which are named.
fn keepable(mut held: Held) -> Option<(Held, Vec<&'static str>)> {
    check_fields(held.fields.keys().map(String::as_str), &held).ok()?;
    let mut dropped = Vec::new();
    if !note_fits(&held) {
        held.note = None;
        dropped.push("note");
    }
    if !held.username.iter().all(|name| line_fits(name)) {
        held.username = None;
        dropped.push("username");
    }
    if !urls_fit(&held) {
        held.urls = Vec::new();
        dropped.push("URLs");
    }
    Some((held, dropped))
}

/// The longest note, username, and URL a save lists.
const MAX_DETAIL: usize = 1024;

fn note_fits(held: &Held) -> bool {
    held.note
        .as_ref()
        .is_none_or(|note| note.len() <= MAX_DETAIL)
}

/// Whether a username or a URL fits.
fn line_fits(text: &str) -> bool {
    text.len() <= MAX_DETAIL && plain(text)
}

fn urls_fit(held: &Held) -> bool {
    held.urls.len() <= MAX_URLS && held.urls.iter().all(|url| line_fits(url))
}

/// A save's own bounds: a title, 1 to 8 fields of at most 16 KiB each, and what
/// is kept with them.
pub(crate) fn check_save<'a>(
    title: &str,
    fields: impl Iterator<Item = &'a str>,
    held: &Held,
) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.len() <= 256 && plain(title),
        "secrets_failed: a save's title is 1 to 256 bytes, no control characters"
    );
    check_fields(fields, held)?;
    check_details(held)
}

/// No control characters, and not empty.
fn plain(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

fn check_fields<'a>(fields: impl Iterator<Item = &'a str>, held: &Held) -> Result<()> {
    let fields: Vec<&str> = fields.collect();
    ensure!(
        (1..=MAX_REFERENCES).contains(&fields.len()),
        "secrets_failed: a save names 1 to {MAX_REFERENCES} fields"
    );
    ensure!(
        fields.iter().all(|name| name.len() <= 64 && plain(name)),
        "secrets_failed: a field's name is 1 to 64 bytes, no control characters"
    );
    if held
        .fields
        .values()
        .any(|value| value.expose().len() > MAX_VALUE)
    {
        return Err(error(ErrorCode::TooLarge, ""));
    }
    Ok(())
}

fn check_details(held: &Held) -> Result<()> {
    ensure!(
        note_fits(held),
        "secrets_failed: a note is at most 1,024 bytes"
    );
    ensure!(
        held.username.iter().all(|name| line_fits(name)) && urls_fit(held),
        "secrets_failed: a username or URL is 1 to {MAX_DETAIL} bytes, no control characters, and at most {MAX_URLS} URLs"
    );
    Ok(())
}
