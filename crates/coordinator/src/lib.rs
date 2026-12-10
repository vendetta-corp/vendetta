//! The coordinator layer of the `vendetta` binary: the coordinator that links
//! an owner's workers, and updates. It builds on `vendetta-projects`; what
//! updating asks of the worker is `update::above`, which the binary registers.

pub mod coordinator;
pub mod update;

use vendetta_agents::agents;
use vendetta_base as base;
use vendetta_base::config;
use vendetta_people::people;
use vendetta_projects::{projects, scheduling, workflows};
