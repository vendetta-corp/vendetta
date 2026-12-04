# Hosts

Hosts a worker makes as VMs (`src/hosts/`, docs/hosts.md; Forgejo #61, #62). Read with
docs/dev/sandboxes.md and docs/dev/coordinator.md. The design is docs/dev/plans/vms.md.

## Files

- `src/hosts/mod.rs`: `host_options`, `host_list`, and the jobs `host_create`, `host_start`,
  `host_stop`, `host_update`, `host_destroy` (`people::admin::jobs`, target the host's name),
  each a thread in the worker. A host is the host provisioner's (`Driver::host`,
  `vendetta-provision-{vm,microvm} host -`), its record `made.rs`.
- `src/hosts/made.rs`: `hosts/made.json` (0600, under its lock): name, kind, sizes, tags, the
  worker id once linked. A create's record is written before the provisioner runs and
  removed when it fails with no VM left.
- `src/hosts/vms.rs`: `[vms]` as each provisioner's settings, kinds, the budget, and
  `vendetta vm prune`.
- `src/hosts/cli.rs`: `vendetta host` and `vendetta vm`, through the worker's methods.
- `src/control/methods/hosts.rs`: the method table. A call with `at` is checked as the
  owner's here, then goes to that worker through the coordinator (`hosts::elsewhere`,
  `fleet_host`, which passes on `route::HOST_CALLS` only); `jobs {at}` likewise
  (`people/admin`).
- On the coordinator: `coordinator_invite_for`, `coordinator_provisioned`,
  `coordinator_remove_provisioned` (`src/coordinator/serve.rs` `hosts_call`, link calls
  only), `Record.provisioned_by` (`registry.rs`).

## Rules

- The enrollment code goes from the coordinator's answer into `HostSpec.enroll` and the
  provisioner's stdin only: never an argv, a log, an error, a job's step, or `made.json`.
  `Enroll`'s `Debug` hides it.
- A create needs this worker joined and linked (`host_needs_coordinator`); one at a time
  (the coordinator keeps one pending invite). It ends once `coordinator_provisioned`
  shows the host linked, within `LINK_WAIT` (`VENDETTA_TEST_HOST_LINK_MS`); a timeout
  leaves the VM up.
- A provisioned worker is contained: `seal_keys` leaves it out, `credential_put` refuses
  a holder key of its, `coordinator_invite_for` refuses it (`provisioned_host`), and
  `lease_acquire` answers it the holder, granting nothing, so its plugins read standby. Only its parent invites, lists, and removes it.
- Destroy is refused while any agent of its worker runs (`host_busy`, naming them, read
  through the fleet), then removes it from the coordinator, the VM, and the record.
- A host's seeded config: `[claude] login = "coordinator"`, its tags, and for `microvm`
  `[sandboxes] runtime = "none"` (`guest_config`).

## Tests

Unit tests in `src/hosts/tests.rs`, `made.rs`, and `src/coordinator/enroll.rs` (a host
invited for a worker is marked its and contained); the provisioner's stdin in
`crates/provision`. End to end: `tests/vms_host.py` (`exclusive = "kvm"`).
