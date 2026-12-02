//! The worker's methods as types (docs/protocol.md): each request names its
//! method and what it answers. The worker reads a request strictly, refusing a
//! field it does not know; a client reads an answer leniently, so a field it
//! cannot read, from a worker of another build, is left out.

pub mod activity;
pub mod agents;
pub mod alerts;
pub mod control;
pub mod conversation;
pub mod coordinator;
pub mod deletions;
pub mod desktop;
pub mod harnesses;
pub mod launch;
pub mod overview;
pub mod people;
pub mod plugins;
pub mod projects;
pub mod schedules;
pub mod teams;
pub mod ui;

use anyhow::Result;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

/// One worker method's arguments.
pub trait Request: Serialize {
    /// The method's name on the control socket.
    const METHOD: &'static str;
    /// What it answers: a typed reply, or [`Value`] where callers read it as JSON.
    type Reply: DeserializeOwned;

    /// The arguments as the control socket carries them.
    fn params(&self) -> Result<Value> {
        Ok(serde_json::to_value(self)?)
    }
}

/// A field a client cannot read is left out, as its default.
pub fn lenient<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = <Value as serde::Deserialize>::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The arguments of every method that takes only an agent's or an entry's
/// handle, as the worker reads them.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Id {
    pub id: String,
}

/// Request types for methods that take no arguments, or only a handle.
macro_rules! requests {
    ($($(#[$doc:meta])* $name:ident = $method:literal {$($field:ident)?};)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(pub $field: String,)?
        }

        $crate::rpc::request!($name = $method);
    )*};
}
pub(crate) use requests;

/// A request type's method and what it answers, [`Value`] when not named.
macro_rules! request {
    ($name:ident = $method:literal) => {
        $crate::rpc::request!($name = $method => serde_json::Value);
    };
    ($name:ident = $method:literal => $reply:ty) => {
        impl $crate::rpc::Request for $name {
            const METHOD: &'static str = $method;
            type Reply = $reply;
        }
    };
}
pub(crate) use request;

/// Whether a flag is off, so a client leaves it out as the worker's default.
pub(crate) fn off(flag: &bool) -> bool {
    !*flag
}
