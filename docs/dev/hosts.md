# Hosts

Hosts a worker makes, as VMs or runs (`hosts`, docs/hosts.md). Read with `sandboxes.md` and `coordinator.md`; design: `plans/vms.md`.

## Rules

- The enrollment code goes from the coordinator's answer into `HostSpec.enroll` and the provisioner's stdin only: never an argv, log, error, job step, or `made.json`.
- A create's record is written before the provisioner runs and removed when it fails with no VM left.
- One VM is made at a time, runs side by side, each with a code of its own at the coordinator. A link timeout (`VENDETTA_TEST_HOST_LINK_MS`) leaves the VM up.
- A call with `at` is checked as the owner's here, then forwarded through the coordinator, which passes on `route::HOST_CALLS` only.
- A provisioned worker is contained: left out of `seal_keys`, skipped when choosing the Master or relaying coordinator plugins; `lease_acquire` answers it the holder, so its plugins read standby; it has no part in the app's devices (`coordinator-apps.md`, Devices).
- A run (`hosts/runs.rs`) is a host of a kind an installed provisioner's `describe` marks with `run`: nothing outside a plugin names one. Its kind goes with the invite (`Record::run`): its maker's word, never its own worker's.
- A listing never waits on a run's provisioner: it shows its last `describe` and `check`. A launch asks `check` first, and only the provisioner its place begins with.
- A run is ended by `runs::remove` alone, its code first: no machine of it joins any more. `ending` marks one the sweep ends whatever its worker does: never set by the sweep's own removal, which asks the coordinator again first.
- The runs' sweep (`runs::tidy`) ends a run only when two sweeps over the same link find it gone: after an outage runs link after their maker. One over at its service is ended though linked: its token works on any machine.
- What a contained worker's link may ask is `coordinator::policy::CALLS`: it reaches no other worker, but for a team update to a manager of its agents, and changes nothing shared but its own agents' entries. A call is `For::Every` only when its answer to a contained worker is that worker's own; `serve::worker_call` passes `contained` on to narrow it. `policy::line` says it of each line; the receiving worker checks again (`refuse_linked`).
- A contained worker's text to another's agent is never the receiving worker's own words: `Router::team_update` checks the team and marks the host, and the receiver quotes every line under a heading of its own (`relay::from_host`).
- A join proves no key, and any worker can learn another's: a made host's code is refused for a key the coordinator knows or knew, but that host's own (`Registry::enroll`).
- What it makes the coordinator keep is bounded: a new store or field it fills needs a bound of its own, far under a link line and the store's limit, and an entry in `serve::remove_worker`.
- Its `shared_set` is checked by `Shared::beyond`, and its part's size by `Shared::crowded`; during an owner's `fleet_create` its agent may join the team (`Stores::joining`).
- Over its allowance (`Stores::serve_made`), `shared::update` waits there and makes the change again. One that a listing makes again anyway takes `update_now`, which never waits.
- A launch is asked again on the place an answer with a run's job names, so a contained worker's is refused (`serve::refuse_made_run`).
- Destroy and update are refused while its worker's agents run (`host_busy`), by the host's own word: stop it first. A run that `hosts` says is over goes.
- Seeded config: `[plugins.terminal-tmux]`, `[claude] login = "coordinator"`, its tags, and `[sandboxes] runtime` `podman` on a `vm`, `none` on a `microvm`.
- passt args: `vendetta_vm::net` only; `--no-map-gw`, and `--map-host-loopback` only with `host_loopback` (from `[coordinator] url`). Full VMs run their own passt unit (libvirt's can't drop the mapping).

## GitHub Actions

- `plugins/provision-github` calls GitHub through `gh` alone, what it sends on stdin.
- `integrations/github-action` runs on the machine, its output a public log: it prints states, never what a program it ran said once it knows the coordinator.
- The job's own files (`GITHUB_ENV` and the like) and OIDC variables stay out of tmux and the worker: every agent gets their environment.

## Tests

On real runners: `test/` in vendetta-corp/actions-sandbox, whose logs are public.

`tests/vms_host.py --kind vm|microvm` (`exclusive = "kvm"`) copies the parent's local sandbox image in by `podman save`/`load` (it matches no registry), holds libvirt's session open from the real folders so the worker starts none in the test's, and fails on any process left with the test's folders.
