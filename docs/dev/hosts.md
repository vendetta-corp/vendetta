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
- A host's seeded config: `[plugins.terminal-tmux]`, `[claude] login = "coordinator"`, its
  tags, and `[sandboxes] runtime`: `podman` on a `vm`, the only runtime its image has, `none`
  on a `microvm` (`guest_config`). Its worker's unit
  installs the Claude Mod before each start.
- A loopback `[coordinator] url` reaches the VM as this host's default gateway, which passt
  maps to this host's loopback (`guest_url`); other URLs as they are.

## Tests

Unit tests in `src/hosts/tests.rs`, `made.rs`, and `src/coordinator/enroll.rs` (a host
invited for a worker is marked its and contained); the provisioner's stdin in
`crates/provision`. End to end: `tests/vms_host.py --kind vm|microvm` (`exclusive =
"kvm"`): an owned coordinator on loopback, the host image built here, an agent on the host
answering through the coordinator's proxy, and on a `vm` a container sandbox's agent too,
the parent's sandbox image copied in with `podman save` and `load`, since a local build
matches no registry's. It holds libvirt's session open from the real
folders, so the worker never starts one in the test's, and fails on any process left with
the test's folders.
