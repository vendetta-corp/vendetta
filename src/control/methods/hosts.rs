//! The VM sandbox runtimes and the hosts this worker makes (docs/hosts.md):
//! the owner's (and supervised plugins'), each change a job. Another worker's
//! (`at`) go there before they come here (`worker::fleet`).

use super::*;
use vendetta_protocol::rpc::{
    hosts::{
        HostCreate, HostDestroy, HostList, HostOptions, HostStart, HostStop, HostUpdate,
        SandboxRuntimes,
    },
    people::JobStarted,
};

pub(super) const METHODS: &[Method] = &[
    ("sandbox_runtimes", sandbox_runtimes),
    ("host_options", host_options),
    ("host_list", host_list),
    ("host_create", host_create),
    ("host_start", host_start),
    ("host_stop", host_stop),
    ("host_update", host_update),
    ("host_destroy", host_destroy),
];

fn sandbox_runtimes(_: &mut Control, _: &str, arguments: Value) -> Result<Value> {
    let _: SandboxRuntimes = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(
        vendetta_people::people::sandboxes::runtimes::list()?,
    )?)
}

fn host_options(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let _: HostOptions = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(vendetta_people::hosts::options()?)?)
}

fn host_list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let _: HostList = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(vendetta_people::hosts::list()?)?)
}

fn started(job: vendetta_protocol::rpc::people::Job) -> Result<Value> {
    Ok(serde_json::to_value(JobStarted { job })?)
}

fn host_create(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    started(vendetta_people::hosts::create(serde_json::from_value(
        arguments,
    )?)?)
}

/// A made host's job.
macro_rules! host_job {
    ($method:ident, $args:ty, $job:path) => {
        fn $method(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
            control.require_owner_or_worker(name)?;
            let args: $args = serde_json::from_value(arguments)?;
            started($job(&args.name)?)
        }
    };
}

host_job!(host_start, HostStart, vendetta_people::hosts::start);
host_job!(host_stop, HostStop, vendetta_people::hosts::stop);
host_job!(host_update, HostUpdate, vendetta_people::hosts::update);
host_job!(host_destroy, HostDestroy, vendetta_people::hosts::destroy);
