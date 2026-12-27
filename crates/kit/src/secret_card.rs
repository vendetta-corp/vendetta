//! A secret request's card as both apps word it (docs/app-protocol.md,
//! "Secret requests"): which agent asks for what, how long a yes lasts, how
//! the request ended, and how long it stays open. Never a value: the request
//! holds none. Its cases are `fixtures/kit/secret_cards.json`.
//!
//! One text rule for secret cards: whatever an agent or a password manager
//! wrote loses every character that changes direction or shows nothing
//! ([`hidden`], which the server's cards use too), and inline it is set in its
//! own direction between U+2068 and U+2069 ([`isolated`]); a block of its own
//! (a reason, a command) is [`plain`].

use serde::Serialize;
use vendetta_app_wire::{
    Harness, SecretAccess, SecretCard, SecretDecision, SecretItem, SecretRequester, SecretSave,
    SecretScope, SecretState,
};

/// Unicode's format characters (general category Cf, Unicode 16).
fn is_format(c: char) -> bool {
    matches!(
        c as u32,
        0xAD | 0x600..=0x605
            | 0x61C
            | 0x6DD
            | 0x70F
            | 0x890..=0x891
            | 0x8E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Characters that change direction or show nothing: Unicode's format
/// characters, and the fillers and selectors that draw as nothing.
pub fn hidden(c: char) -> bool {
    is_format(c)
        || matches!(
            c as u32,
            0x034F
                | 0x115F
                | 0x1160
                | 0x17B4
                | 0x17B5
                | 0x180B..=0x180F
                | 0x2060..=0x206F
                | 0x2800
                | 0x3164
                | 0xFFA0
                | 0xE0000..=0xE0FFF
        )
}

/// A picture, which a selector after it shapes and a joiner puts together with the next.
fn emoji(c: char) -> bool {
    matches!(
        c as u32,
        0xA9 | 0xAE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x21AA
            | 0x231A..=0x23FA
            | 0x24C2
            | 0x25AA..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934
            | 0x2935
            | 0x2B05..=0x2B55
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

/// Text without its hidden characters, for a block of its own whose
/// direction is its own anyway.
pub fn plain(text: &str) -> String {
    text.chars().filter(|c| !hidden(*c)).collect()
}

/// Text with each hidden character as its code, and each that breaks a line but isn't a line
/// break: what the owner allows is what they read. One that only shapes a picture, or joins two,
/// stays.
pub fn visible(text: &str) -> String {
    let unseen = |c| hidden(c) || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FE00}'..='\u{FE0F}');
    let mut out = String::with_capacity(text.len());
    // The last character that shows.
    let mut before = None;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let (picture, next) = (before.is_some_and(emoji), rest.peek().copied());
        let shapes = match c {
            '\u{200D}' => picture && next.is_some_and(emoji),
            '\u{FE0F}' => {
                let key = before.is_some_and(|c: char| c.is_ascii_digit() || "#*".contains(c));
                picture || (key && next == Some('\u{20E3}'))
            }
            _ => false,
        };
        if !unseen(c) {
            before = Some(c);
            out.push(c);
        } else if shapes {
            out.push(c);
        } else {
            before = None;
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        }
    }
    out
}

/// Text without its hidden characters, set in its own direction: it can
/// neither hide characters nor reorder the words around it.
pub fn isolated(text: &str) -> String {
    format!("\u{2068}{}\u{2069}", plain(text))
}

/// Text in quotes, isolated, its own double quotes made single.
pub fn quoted(text: &str) -> String {
    format!("“{}”", isolated(&single_quotes(text)))
}

/// Text with its double quotes, and the marks that read as them, made single, and each run of
/// quote marks one, as two single ones read as a double: the quotes put around it stay the only
/// ones.
pub fn single_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quoting = false;
    for c in text.chars() {
        let single = match c {
            '“' | '„' | '‟' | '«' | '❝' | '\u{301D}' | '\u{1F676}' => Some('‘'),
            '”' | '»' | '❞' | '\u{2E42}' | '\u{301E}' | '\u{301F}' | '\u{1F677}' | '\u{1F678}' => {
                Some('’')
            }
            '"' | '\u{FF02}' | '\u{2BA}' | '\u{2DD}' | '\u{2EE}' | '\u{2F5}' | '\u{2F6}'
            | '\u{5F4}' | '″' | '‴' | '‶' | '‷' | '⁗' | '\u{3003}' => Some('\''),
            '\''
            | '`'
            | '´'
            | '‘'
            | '’'
            | '‚'
            | '‛'
            | '′'
            | '‵'
            | '❛'
            | '❜'
            | '❟'
            | '\u{FF07}'
            | '\u{2B9}'
            | '\u{2BB}'..='\u{2BD}'
            | '\u{2C8}'
            | '\u{2CA}'
            | '\u{2CB}'
            | '\u{2F4}'
            | '\u{5F3}' => Some(c),
            _ => None,
        };
        if !(quoting && single.is_some()) {
            out.push(single.unwrap_or(c));
        }
        quoting = single.is_some();
    }
    out
}

fn scope(scope: SecretScope) -> &'static str {
    match scope {
        SecretScope::Session => "this session",
        SecretScope::Once => "once",
        SecretScope::Project => "project",
        SecretScope::Always => "always",
    }
}

/// One item a read asks for: its title and its field, vault, and manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SecretItemWords {
    pub title: String,
    pub words: String,
}

/// One change a confirmation applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SecretChangeWords {
    pub title: String,
    pub detail: String,
}

/// A vault a save may go to, by id, with its name as shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SecretVaultWords {
    pub id: String,
    pub name: String,
}

/// Everything a secret card shows in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SecretCardWords {
    /// What `agent` is, before it: "Agent", or nothing for a computer's own card.
    pub lead: String,
    /// The agent's title quoted as its own words, so one titled "You"
    /// never reads as the owner; the computers that raised the card themselves.
    pub agent: String,
    /// Between who asks and what.
    pub verb: String,
    /// An ask's label, what a confirmation confirms, a save's new item, a
    /// read's one item, or how many.
    pub what: String,
    /// The password manager the card is about.
    pub provider: String,
    /// Who asks, beyond its name: harness, project, sandbox, worker, person; may be empty.
    pub requester: String,
    pub items: Vec<SecretItemWords>,
    /// A save's fields and manager.
    pub save: Option<String>,
    pub vaults: Vec<SecretVaultWords>,
    /// The vault an allowed save went to, by name.
    pub decided_vault: Option<String>,
    /// Where an ask's value goes.
    pub origin: Option<String>,
    /// An ask's label, for its field.
    pub ask_label: Option<String>,
    /// Over the agent's reason and command, when it gave either.
    pub words_label: Option<String>,
    pub reason: Option<String>,
    pub command: Option<String>,
    pub changes: Vec<SecretChangeWords>,
    /// Asked before Always: an allow entry outlives the request.
    pub always_title: String,
    pub always_message: String,
    /// How it ended, as the folded line says; none while open.
    pub outcome: Option<String>,
}

fn what(card: &SecretCard) -> String {
    if let Some(ask) = &card.ask {
        return quoted(&ask.label);
    }
    if let Some(confirm) = &card.confirm {
        return isolated(&confirm.title);
    }
    if let Some(save) = &card.save {
        return isolated(&save.title);
    }
    let titles: Vec<String> = card.items.iter().map(|item| plain(&item.title)).collect();
    match titles.first() {
        Some(first) if titles.iter().all(|title| title == first) => isolated(first),
        Some(_) => format!("{} secrets", titles.len()),
        None => "a secret".into(),
    }
}

/// The computers a card stands for, as one name: "mac, box and vm".
pub fn computers(names: &[String]) -> String {
    match names {
        [] => "Vendetta".into(),
        [one] => one.clone(),
        [others @ .., last] => format!("{} and {last}", others.join(", ")),
    }
}

/// Every open card a computer raised itself: it waits for the owner outside
/// every agent's chat, so the apps' Needs you holds it, oldest first, and
/// counts it.
pub fn waiting(root: &[crate::models::Message]) -> Vec<&crate::models::Message> {
    root.iter()
        .filter(|message| {
            message
                .secret
                .as_ref()
                .is_some_and(|card| card.requester.computers.is_some() && card.decision.is_none())
        })
        .collect()
}

fn verb(access: SecretAccess) -> &'static str {
    match access {
        SecretAccess::Save => "asks to save",
        SecretAccess::Ask => "asks you for",
        SecretAccess::Confirm => "asks you to confirm",
        SecretAccess::Read => "asks for",
    }
}

fn provider(card: &SecretCard) -> String {
    if card.access == SecretAccess::Confirm {
        return match card.confirm.as_ref().is_some_and(|confirm| confirm.command) {
            true => "Command".into(),
            false => "Config".into(),
        };
    }
    card.save
        .as_ref()
        .map(|save| save.provider.as_str())
        .or_else(|| card.items.first().map(|item| item.provider.as_str()))
        .map(isolated)
        .unwrap_or_else(|| "Secret".into())
}

fn some(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
}

fn requester(requester: &SecretRequester, harnesses: &[Harness]) -> String {
    let mut parts = Vec::new();
    if let Some(provider) = some(&requester.provider) {
        parts.push(isolated(&crate::words::provider_name(harnesses, provider)));
    }
    if let Some(project) = some(&requester.project) {
        parts.push(isolated(project));
    }
    if let Some(sandbox) = some(&requester.sandbox) {
        parts.push(format!("in {}", isolated(sandbox)));
    }
    if let Some(worker) = some(&requester.worker) {
        parts.push(format!("on {}", isolated(worker)));
    }
    if let Some(person) = some(&requester.person) {
        parts.push(format!("{}'s agent", isolated(person)));
    }
    parts.join(" · ")
}

fn item(item: &SecretItem) -> String {
    [&item.field, &item.vault, &item.provider]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(|part| isolated(part))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn save(save: &SecretSave) -> String {
    let fields = save
        .fields
        .iter()
        .map(|field| isolated(field))
        .collect::<Vec<_>>()
        .join(", ");
    let provider = (!save.provider.is_empty()).then(|| isolated(&save.provider));
    [Some(fields).filter(|fields| !fields.is_empty()), provider]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// How it ended: an ask's yes is "Sent", a confirmation's "Confirmed".
pub fn outcome(decision: &SecretDecision, access: SecretAccess, command: bool) -> String {
    match decision.state {
        SecretState::Allowed if access == SecretAccess::Ask => "Sent".into(),
        SecretState::Allowed if access == SecretAccess::Confirm && command => "Allowed".into(),
        SecretState::Allowed if access == SecretAccess::Confirm => "Confirmed".into(),
        SecretState::Allowed => std::iter::once("Allowed".to_owned())
            .chain(decision.scope.map(|s| scope(s).to_owned()))
            .chain(
                decision
                    .vault
                    .as_deref()
                    .map(|vault| format!("to {}", isolated(vault))),
            )
            .collect::<Vec<_>>()
            .join(" · "),
        SecretState::Denied => "Denied".into(),
        SecretState::Expired => "Expired".into(),
        SecretState::Closed => "Closed".into(),
    }
}

/// The card's words; `harnesses` name the requester's harness.
pub fn words(card: &SecretCard, harnesses: &[Harness]) -> SecretCardWords {
    let what = what(card);
    let project = some(&card.requester.project)
        .map(isolated)
        .unwrap_or_else(|| "its project".into());
    let raised = card.requester.computers.as_ref();
    let several = raised.is_some_and(|names| names.len() > 1);
    SecretCardWords {
        lead: if raised.is_some() { "" } else { "Agent" }.into(),
        agent: match raised {
            Some(names) => {
                let names: Vec<String> = names.iter().map(|name| isolated(name)).collect();
                computers(&names)
            }
            None => quoted(&card.requester.name),
        },
        verb: match several {
            true => "ask you to confirm".into(),
            false => verb(card.access).into(),
        },
        provider: provider(card),
        requester: requester(&card.requester, harnesses),
        items: card
            .items
            .iter()
            .map(|one| SecretItemWords {
                title: isolated(&one.title),
                words: item(one),
            })
            .collect(),
        save: card.save.as_ref().map(save),
        vaults: card
            .save
            .iter()
            .flat_map(|save| &save.vaults)
            .map(|vault| SecretVaultWords {
                id: vault.id.clone(),
                name: isolated(&vault.name),
            })
            .collect(),
        decided_vault: card
            .decision
            .as_ref()
            .and_then(|decision| decision.vault.as_deref())
            .map(isolated),
        origin: card
            .ask
            .as_ref()
            .and_then(|ask| some(&ask.origin))
            .map(|origin| format!("To type into {}", isolated(origin))),
        ask_label: card.ask.as_ref().map(|ask| plain(&ask.label)),
        words_label: (card.reason.is_some() || card.command.is_some())
            .then(|| "In the agent's words".into()),
        reason: card.reason.as_deref().map(plain),
        command: card.command.as_deref().map(plain),
        changes: card
            .confirm
            .iter()
            .flat_map(|confirm| &confirm.changes)
            .map(|change| SecretChangeWords {
                title: plain(&change.title),
                detail: plain(&change.detail),
            })
            .collect(),
        always_title: format!("Always allow {what}?"),
        always_message: format!(
            "Every agent of {project} reads it without asking until you revoke it with vendetta secret."
        ),
        outcome: card.decision.as_ref().map(|decision| {
            let command = card.confirm.as_ref().is_some_and(|confirm| confirm.command);
            outcome(decision, card.access, command)
        }),
        what,
    }
}

/// How long an open card waits for the owner: whole minutes, rounded up;
/// "expiring" once due, until the server ends it; nothing for one that waits
/// until it is decided.
pub fn time_left(expires_ms: Option<i64>, now_ms: i64) -> String {
    let Some(expires_ms) = expires_ms else {
        return String::new();
    };
    let ms = expires_ms - now_ms;
    if ms <= 0 {
        return "expiring".into();
    }
    format!("{} min left", (ms + 59_999) / 60_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        card: SecretCard,
        #[serde(default)]
        harnesses: Vec<Harness>,
        words: serde_json::Value,
    }

    #[derive(Deserialize)]
    struct Left {
        expires_ms: Option<i64>,
        now_ms: i64,
        left: String,
    }

    #[derive(Deserialize)]
    struct Fixture {
        cards: Vec<Case>,
        plain: Vec<[String; 2]>,
        left: Vec<Left>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../fixtures/kit/secret_cards.json")).unwrap()
    }

    #[test]
    fn cards_read_as_the_fixture_says() {
        for case in fixture().cards {
            let got = serde_json::to_value(words(&case.card, &case.harnesses)).unwrap();
            // A case names only the fields it checks.
            for (key, want) in case.words.as_object().unwrap() {
                assert_eq!(&got[key], want, "{}: {key}", case.name);
            }
        }
    }

    #[test]
    fn agent_text_loses_every_format_character() {
        for [text, want] in fixture().plain {
            assert_eq!(plain(&text), want, "{text:?}");
            assert_eq!(isolated(&text), format!("\u{2068}{want}\u{2069}"));
        }
    }

    #[test]
    fn the_format_table_is_category_cf() {
        // Spot checks across the table's ranges, and neighbours that stay.
        for c in [
            '\u{AD}',
            '\u{200D}',
            '\u{202E}',
            '\u{2066}',
            '\u{FEFF}',
            '\u{E0041}',
        ] {
            assert!(is_format(c), "{c:?}");
        }
        for c in ['a', ' ', '\u{200A}', '\u{2010}', '\u{FE0F}', 'ש'] {
            assert!(!is_format(c), "{c:?}");
        }
    }

    #[test]
    fn fillers_and_selectors_that_draw_nothing_are_hidden_too() {
        for c in [
            '\u{34F}',
            '\u{115F}',
            '\u{17B4}',
            '\u{180B}',
            '\u{3164}',
            '\u{FFA0}',
            '\u{E0100}',
            '\u{200D}',
        ] {
            assert!(hidden(c), "{c:?}");
        }
        for c in ['a', ' ', '\u{FE0F}', 'ש', '…'] {
            assert!(!hidden(c), "{c:?}");
        }
        assert_eq!(plain("\u{3164}Deploy\u{E0100}"), "Deploy");
    }

    #[test]
    fn what_the_owner_allows_shows_every_character_that_draws_nothing() {
        for (text, want) in [
            ("to: Ana\u{2028}cc: Bo", "to: Ana\\u{2028}cc: Bo"),
            (
                "a\u{2029}b\u{2800}c\u{FE00}",
                "a\\u{2029}b\\u{2800}c\\u{fe00}",
            ),
            ("rm\u{200B} -rf\u{202E}", "rm\\u{200b} -rf\\u{202e}"),
            // Between two letters a joiner is hidden, whatever their script.
            ("中\u{200D}文 a\u{FE0F}", "中\\u{200d}文 a\\u{fe0f}"),
            // A selector and a joiner only shape a picture.
            (
                "❤\u{FE0F}\u{200D}🔥 👩\u{200D}💻 1\u{FE0F}\u{20E3}",
                "❤\u{FE0F}\u{200D}🔥 👩\u{200D}💻 1\u{FE0F}\u{20E3}",
            ),
            ("❤\u{FE0F}\u{FE0E}\u{200D}", "❤\u{FE0F}\\u{fe0e}\\u{200d}"),
        ] {
            assert_eq!(visible(text), want, "{text:?}");
        }
    }

    #[test]
    fn time_left_rounds_minutes_up() {
        for case in fixture().left {
            assert_eq!(time_left(case.expires_ms, case.now_ms), case.left);
        }
    }
}
