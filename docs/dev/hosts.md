# Hosts

Hosts a worker makes as VMs (`hosts`, docs/hosts.md). Read with `sandboxes.md` and `coordinator.md`; design: `plans/vms.md`.

## Rules

- The enrollment code goes from the coordinator's answer into `HostSpec.enroll` and the provisioner's stdin only: never an argv, log, error, job step, or `made.json`.
- A create's record is written before the provisioner runs and removed when it fails with no VM left.
- A create needs this worker joined and linked; one at a time (the coordinator keeps one pending invite). A link timeout (`VENDETTA_TEST_HOST_LINK_MS`) leaves the VM up.
- A call with `at` is checked as the owner's here, then forwarded through the coordinator, which passes on `route::HOST_CALLS` only.
- A provisioned worker is contained: left out of `seal_keys`, refused by `credential_put` for holder keys and by `coordinator_invite_for`, skipped when choosing the Master or relaying coordinator plugins; `lease_acquire` answers it the holder, so its plugins read standby; it has no part in the app's devices (`coordinator-apps.md`, Devices). Only its parent invites, lists, and removes it.
- What a contained worker's link may ask is `coordinator::policy::CALLS`: it reaches no other worker, but for a team update to a manager of its agents, and changes nothing shared but its own agents' entries. A call is `For::Every` only when its answer to a contained worker is that worker's own; `serve::worker_call` passes `contained` on to narrow it. `policy::line` says the same of each line on a link.
- A contained worker's text to another's agent is never the receiving worker's own words: `Router::team_update` checks the team and marks the host, and the receiver quotes every line under a heading of its own (`relay::from_host`). It picks no name, request, or method.
- A contained worker is told only the schedules that target it (`Told::tick`).
- A join proves no key, and any worker can learn another's: a made host's code is refused for a key the coordinator knows or knew, but that host's own (`Registry::enroll`).
- A contained worker's `projects_sync` files its places only and answers no trust or bindings, so it is never one of the workers that choose who runs a project's file.
- What it makes the coordinator keep is bounded: a new store or field it fills needs a bound of its own, far under a link line and the store's limit for all, and an entry in `serve::remove_worker`.
- Its `shared_set` is checked by `Shared::beyond`, and its part's size by `Shared::crowded`. A team with another worker's agent changes only as its own agents there end, or a process key becomes its conversation's, or while an owner's `fleet_create` for that team runs (`Stores::joining`).
- Its changes are spent from an allowance (`Stores::serve_made`), and over it `shared::update` waits there and makes the change again. One that a listing makes again anyway takes `update_now`, which never waits.
- The receiving worker checks again (`control::server::auth::refuse_linked`): `secret_*` is refused over the coordinator's link whoever asks, and `host_*` needs an owner's worker.
- Destroy and update are refused while any agent of its worker runs (`host_busy`), by the host's own word: stopping it first is the owner's way past.
- Seeded config: `[plugins.terminal-tmux]`, `[claude] login = "coordinator"`, its tags, and `[sandboxes] runtime` `podman` on a `vm`, `none` on a `microvm`.
- passt args: `vendetta_vm::net` only; `--no-map-gw`, and `--map-host-loopback` only with `host_loopback` (from `[coordinator] url`). Full VMs run their own passt unit (libvirt's can't drop the mapping).

## Tests

`tests/vms_host.py --kind vm|microvm` (`exclusive = "kvm"`) copies the parent's local sandbox image in by `podman save`/`load` (it matches no registry), holds libvirt's session open from the real folders so the worker starts none in the test's, and fails on any process left with the test's folders.
