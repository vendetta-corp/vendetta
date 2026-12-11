//! Where an agent takes each provider's login, as `[harnesses.ID] logins`
//! and Sharing name it: its own, or the coordinator's (`agents::logins`).

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vendetta_protocol::LoginProvider;

/// Where a target's Claude login comes from: this worker's own proxy (or,
/// for its own agents, their own login), or the coordinator's.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Login {
    Own,
    Coordinator,
}

impl Login {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "own" => Ok(Self::Own),
            "coordinator" => Ok(Self::Coordinator),
            _ => bail!("sharing_unknown: Claude's source is own or coordinator, not {text:?}"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Coordinator => "coordinator",
        }
    }
}

pub type Logins = BTreeMap<LoginProvider, Login>;

/// `[harnesses.ID] logins` as written: each a provider, then `own` or
/// `coordinator`.
pub fn parse(written: &BTreeMap<String, String>) -> Result<Logins> {
    written
        .iter()
        .map(|(provider, source)| {
            let Some(provider) = LoginProvider::parse(provider) else {
                bail!("{provider:?} is no login: claude, codex, google, or native");
            };
            let source = source_named(source)?;
            ensure!(
                provider != LoginProvider::Native || source == Login::Own,
                "native is always own: it is the harness's own login"
            );
            Ok((provider, source))
        })
        .collect()
}

pub fn source_named(text: &str) -> Result<Login> {
    match text {
        "own" => Ok(Login::Own),
        "coordinator" => Ok(Login::Coordinator),
        _ => bail!("a login is own or coordinator, not {text:?}"),
    }
}

/// A harness `harness`, using `uses`, names only logins it runs on.
pub fn check_uses(harness: &str, uses: &[LoginProvider], logins: &Logins) -> Result<()> {
    for provider in logins.keys() {
        ensure!(
            uses.contains(provider),
            "{harness} runs on no {} login{}",
            provider.name(),
            used(uses)
        );
    }
    Ok(())
}

pub fn used(uses: &[LoginProvider]) -> String {
    if uses.is_empty() {
        return String::new();
    }
    let names: Vec<_> = uses.iter().map(|provider| provider.name()).collect();
    format!("; it uses {}", names.join(", "))
}

impl From<Login> for vendetta_protocol::rpc::ui::LoginSource {
    fn from(login: Login) -> Self {
        match login {
            Login::Own => Self::Own,
            Login::Coordinator => Self::Coordinator,
        }
    }
}
