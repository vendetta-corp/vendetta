//! The VM sandbox runtimes and the hosts this worker makes (docs/hosts.md):
//! the owner's (and supervised plugins'), each change a job.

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
        crate::people::sandboxes::runtimes::list()?,
    )?)
}

fn host_options(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let _: HostOptions = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::hosts::options()?)?)
}

fn host_list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let _: HostList = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::hosts::list()?)?)
}

fn started(job: vendetta_protocol::rpc::people::Job) -> Result<Value> {
    Ok(serde_json::to_value(JobStarted { job })?)
}

fn host_create(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let args: HostCreate = serde_json::from_value(arguments)?;
    started(crate::hosts::create(args)?)
}

fn host_start(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let args: HostStart = serde_json::from_value(arguments)?;
    started(crate::hosts::start(&args.name)?)
}

fn host_stop(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let args: HostStop = serde_json::from_value(arguments)?;
    started(crate::hosts::stop(&args.name)?)
}

fn host_update(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let args: HostUpdate = serde_json::from_value(arguments)?;
    started(crate::hosts::update(&args.name)?)
}

fn host_destroy(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let args: HostDestroy = serde_json::from_value(arguments)?;
    started(crate::hosts::destroy(&args.name)?)
}
