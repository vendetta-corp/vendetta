//! Agents (docs/dev/agents.md): discovery, providers, launches, status and native
//! interaction, transcripts, prompts, teams and mutes, keeping and deletion, and
//! the `vendetta agent` CLI.

pub(crate) mod agent_cli;
pub(crate) mod annotations;
pub(crate) mod auto_delete;
pub(crate) mod builds;
pub(crate) mod chats;
pub(crate) mod command_feed;
pub(crate) mod declared;
pub(crate) mod deletion;
pub(crate) mod dialogs;
pub(crate) mod discovery;
pub(crate) mod harness;
pub(crate) mod harness_link;
pub(crate) mod harness_plugins;
pub(crate) mod harnesses;
pub(crate) mod held;
pub(crate) mod hooks;
pub(crate) mod idle_members;
pub(crate) mod interactive;
pub(crate) mod joining;
pub(crate) mod kept;
pub(crate) mod launch;
pub(crate) mod lifecycle;
pub(crate) mod limit_resume;
pub(crate) mod logins;
pub(crate) mod logos;
pub(crate) mod master_start;
pub(crate) mod mutes;
pub(crate) mod names;
pub(crate) mod native;
pub(crate) mod overview;
pub(crate) mod pages;
pub(crate) mod plans;
pub(crate) mod programs;
pub(crate) mod prompts;
pub(crate) mod relay;
pub(crate) mod restarts;
pub(crate) mod screen_prompts;
pub(crate) mod session_profiles;
pub(crate) mod shared;
pub(crate) mod stopping;
pub(crate) mod teams;
pub(crate) mod terminal;
pub(crate) mod transcripts;
