//! With the `testing` feature: the router's methods the platforms' own router
//! tests call, under their own names, through traits the harness brings into
//! scope. The methods stay `pub(crate)`; only tests reach them this way.

pub mod http;

/// What a platform's router tests start from: `use
/// vendetta_chat_router::testing::prelude::*;`.
pub mod prelude {
    pub use crate::router::harness::*;
    pub use crate::router::*;
    pub use crate::{
        Destination, Format, HistoryCursor, Incoming, InputOutcome, RenameOutcome, Transport,
        backend::Backend,
    };
    pub use anyhow::{Context, Result, bail, ensure};
    pub use base64::{Engine as _, engine::general_purpose::STANDARD};
    pub use parking_lot::Mutex;
    pub use serde_json::{Value, json};
    pub use std::{
        collections::{BTreeMap, HashMap, HashSet},
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    };
    pub use tempfile::TempDir;
    pub use vendetta_media::Image;
    pub use vendetta_protocol::{Deletion, DeletionState};
}

use crate::{
    IdleTimeoutSettings, Incoming, StyledText, Transport,
    backend::Backend,
    inbox::Inbox,
    questions::{Action, Draft},
    router::{Agent, Router},
};
use anyhow::Result;
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};
use vendetta_protocol::{Event, Harnesses, ProviderId};

pub trait RouterTesting: Sized {
    fn open(
        path: PathBuf,
        control: Backend,
        transport: Box<dyn Transport>,
        has_master: bool,
        stop: Arc<AtomicBool>,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    ) -> Result<Self>;
    fn tick(&mut self) -> Result<()>;
    fn handle(&mut self, update: &Incoming) -> Result<()>;
    fn save(&mut self) -> Result<()>;
    fn call(&mut self, name: &str, args: Value) -> Result<Value>;
    fn discover(&mut self) -> Result<Vec<Agent>>;
    fn target(&mut self, key: &str, root: bool) -> Result<Agent>;
    fn adopt(&mut self, agent: &Agent, master: bool) -> Result<()>;
    fn drain(&mut self, index: usize, agent: &Agent) -> Result<bool>;
    fn sync_question(&mut self, index: usize, agent: &Agent, announce: bool) -> Result<bool>;
    fn sync_status(&mut self, agents: Option<&[Agent]>) -> Result<()>;
    fn status_callback(&mut self, update: &Incoming) -> Result<()>;
    fn expire_pending_deliveries(&mut self, now_ms: i64) -> Result<()>;
    fn set_inbox(&mut self, inbox: Arc<Inbox>);
    fn configure_master_start(&mut self, startable: bool);
    fn configure_default_provider(&mut self, provider: Option<ProviderId>);
    fn configure_harnesses(&mut self, harnesses: Harnesses);
    fn configure_progress(&mut self, content: vendetta_protocol::ProgressContent);
    fn configure_idle_timeout(&mut self, settings: IdleTimeoutSettings);
    fn configure_sessions(&mut self, settings: vendetta_protocol::SessionSettings);
    fn configure_launch_providers(&mut self, providers: Vec<ProviderId>);
    fn offer_worker_transcription(
        &mut self,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    );
}

impl RouterTesting for Router {
    fn open(
        path: PathBuf,
        control: Backend,
        transport: Box<dyn Transport>,
        has_master: bool,
        stop: Arc<AtomicBool>,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    ) -> Result<Self> {
        Router::open(path, control, transport, has_master, stop, transcriber)
    }
    fn tick(&mut self) -> Result<()> {
        Router::tick(self)
    }
    fn handle(&mut self, update: &Incoming) -> Result<()> {
        Router::handle(self, update)
    }
    fn save(&mut self) -> Result<()> {
        Router::save(self)
    }
    fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        Router::call(self, name, args)
    }
    fn discover(&mut self) -> Result<Vec<Agent>> {
        Router::discover(self)
    }
    fn target(&mut self, key: &str, root: bool) -> Result<Agent> {
        Router::target(self, key, root)
    }
    fn adopt(&mut self, agent: &Agent, master: bool) -> Result<()> {
        Router::adopt(self, agent, master)
    }
    fn drain(&mut self, index: usize, agent: &Agent) -> Result<bool> {
        Router::drain(self, index, agent)
    }
    fn sync_question(&mut self, index: usize, agent: &Agent, announce: bool) -> Result<bool> {
        Router::sync_question(self, index, agent, announce)
    }
    fn sync_status(&mut self, agents: Option<&[Agent]>) -> Result<()> {
        Router::sync_status(self, agents)
    }
    fn status_callback(&mut self, update: &Incoming) -> Result<()> {
        Router::status_callback(self, update)
    }
    fn expire_pending_deliveries(&mut self, now_ms: i64) -> Result<()> {
        Router::expire_pending_deliveries(self, now_ms)
    }
    fn set_inbox(&mut self, inbox: Arc<Inbox>) {
        Router::set_inbox(self, inbox)
    }
    fn configure_master_start(&mut self, startable: bool) {
        Router::configure_master_start(self, startable)
    }
    fn configure_default_provider(&mut self, provider: Option<ProviderId>) {
        Router::configure_default_provider(self, provider)
    }
    fn configure_harnesses(&mut self, harnesses: Harnesses) {
        Router::configure_harnesses(self, harnesses)
    }
    fn configure_progress(&mut self, content: vendetta_protocol::ProgressContent) {
        Router::configure_progress(self, content)
    }
    fn configure_idle_timeout(&mut self, settings: IdleTimeoutSettings) {
        Router::configure_idle_timeout(self, settings)
    }
    fn configure_sessions(&mut self, settings: vendetta_protocol::SessionSettings) {
        Router::configure_sessions(self, settings)
    }
    fn configure_launch_providers(&mut self, providers: Vec<ProviderId>) {
        Router::configure_launch_providers(self, providers)
    }
    fn offer_worker_transcription(
        &mut self,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    ) {
        Router::offer_worker_transcription(self, transcriber)
    }
}

pub trait BackendTesting: Sized {
    fn script(script: impl FnMut(&str, Value) -> Result<Value> + Send + 'static) -> Self;
    fn call(&self, name: &str, args: Value) -> Result<Value>;
}

impl BackendTesting for Backend {
    fn script(script: impl FnMut(&str, Value) -> Result<Value> + Send + 'static) -> Self {
        Backend::script(script)
    }
    fn call(&self, name: &str, args: Value) -> Result<Value> {
        Backend::call(self, name, args)
    }
}

pub trait InboxTesting {
    fn push(&self, event: Event);
    fn take(&self) -> Vec<Event>;
}

impl InboxTesting for Inbox {
    fn push(&self, event: Event) {
        Inbox::push(self, event)
    }
    fn take(&self) -> Vec<Event> {
        Inbox::take(self)
    }
}

pub trait DraftTesting: Sized {
    fn new(question: vendetta_protocol::Question, provider: &str) -> Result<Self>;
    fn render(&self) -> Result<(String, Value)>;
    fn card(&self) -> Result<crate::app_wire::Question>;
    fn callback(&mut self, data: &str) -> Result<Action>;
}

impl DraftTesting for Draft {
    fn new(question: vendetta_protocol::Question, provider: &str) -> Result<Self> {
        Draft::new(
            question,
            crate::router::harness::fixture_harnesses().get(provider),
        )
    }
    fn render(&self) -> Result<(String, Value)> {
        Draft::render(self)
    }
    fn card(&self) -> Result<crate::app_wire::Question> {
        Draft::card(self)
    }
    fn callback(&mut self, data: &str) -> Result<Action> {
        Draft::callback(self, data)
    }
}

pub trait StyledTextTesting {
    fn push(&mut self, text: &str);
    fn push_bold(&mut self, text: &str);
    fn push_code(&mut self, text: &str);
}

impl StyledTextTesting for StyledText {
    fn push(&mut self, text: &str) {
        StyledText::push(self, text)
    }
    fn push_bold(&mut self, text: &str) {
        StyledText::push_bold(self, text)
    }
    fn push_code(&mut self, text: &str) {
        StyledText::push_code(self, text)
    }
}

/// The router's tick bound on topics, for tests that count ticks.
pub const TOPICS_PER_TICK: usize = crate::router::TOPICS_PER_TICK;
/// How long an agent may read unknown before the router says so.
pub const UNKNOWN_GRACE: std::time::Duration = crate::router::UNKNOWN_GRACE;

pub fn personal_projection(snapshot: Result<Value>) -> StyledText {
    crate::router::personal_projection(snapshot)
}

pub fn topic_name(agent: &Agent, master: bool) -> String {
    crate::router::topic_name(agent, master)
}

pub fn stable_topic_name(agent: &Agent, master: bool) -> String {
    crate::router::stable_topic_name(agent, master)
}

pub fn default_provider(options: &Value) -> Option<ProviderId> {
    crate::run::default_provider(options)
}

pub fn launch_providers(options: &Value) -> Vec<ProviderId> {
    crate::run::launch_providers(options)
}

pub fn diagnostic(error: &anyhow::Error) -> String {
    crate::diagnostic(error)
}

pub fn oversized_voice(error: &anyhow::Error) -> bool {
    crate::oversized_voice(error)
}

pub fn clock(ms: u32) -> String {
    crate::marks::clock(ms)
}
