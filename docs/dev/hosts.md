# Hosts

Hosts a worker makes, as VMs or runs (`hosts`, docs/hosts.md). Read with `sandboxes.md` and `coordinator.md`; design: `plans/vms.md`.

## Rules

- The enrollment code goes from the coordinator's answer into `HostSpec.enroll` and the provisioner's stdin only: never an argv, log, error, job step, or `made.json`.
- A create's record is written before the provisioner runs and removed when it fails with no VM left.
- A create needs this worker joined and linked; one VM at a time. Runs are made side by side, each with a code of its own at the coordinator. A link timeout (`VENDETTA_TEST_HOST_LINK_MS`) leaves the VM up.
- A call with `at` is checked as the owner's here, then forwarded through the coordinator, which passes on `route::HOST_CALLS` only.
- A provisioned worker is contained: left out of `seal_keys`, refused by `credential_put` for holder keys and by `coordinator_invite_for`, skipped when choosing the Master or relaying coordinator plugins; `lease_acquire` answers it the holder, so its plugins read standby; it has no part in the app's devices (`coordinator-apps.md`, Devices). Only its parent invites, lists, and removes it.
- A run (`hosts/runs.rs`) is a host of a kind an installed provisioner's `describe` marks with `run`: nothing outside a plugin names one. Its kind goes with the invite, so the coordinator knows a run's worker (`Record::run`): no git proxy, no part in a rollout, never a project's file or a declared agent, and not remembered once it left.
- A listing never waits on a run's provisioner: it shows its last `describe` and `check`, renews them behind (each minute; a repository's every 10), and publishes `projects` on a change. A launch asks `check` first, and only the provisioner its place begins with. Its words are shown cut and cleaned (`runs::words`).
- A schedule's launch makes no run.
- A run is ended in one way (`runs::remove`): its code first, so that no machine of it joins any more, then itself, its worker at the coordinator, and its record. Whatever fails leaves the record. A failed create and the owner's destroy mark it `ending`: the sweep goes on whatever its worker does. The sweep's own removal never does, and asks the coordinator again first.
- Only the owner's `host destroy` clears a run whose provisioner is gone: it stays at its service.
- The runs' sweep (`runs::tidy`, each minute while linked) acts only while the coordinator answers. A worker gone from it is forgotten. One unlinked for 10 minutes (`VENDETTA_TEST_RUN_GONE_MS`), or whose run `hosts` says is over, linked or not (its token works on any machine), is ended once a sweep a minute (`VENDETTA_TEST_RUN_TIDY_MS`) later finds the same over the same link, `hosts` answering both times: after an outage runs link after their maker.
- What a contained worker's link may ask is `coordinator::policy::CALLS`: it reaches no other worker, but for a team update to a manager of its agents, and changes nothing shared but its own agents' entries. A call is `For::Every` only when its answer to a contained worker is that worker's own; `serve::worker_call` passes `contained` on to narrow it. `policy::line` says the same of each line on a link.
- A contained worker's text to another's agent is never the receiving worker's own words: `Router::team_update` checks the team and marks the host, and the receiver quotes every line under a heading of its own (`relay::from_host`). It picks no name, request, or method.
- A contained worker is told only the schedules that target it (`Told::tick`).
- A join proves no key, and any worker can learn another's: a made host's code is refused for a key the coordinator knows or knew, but that host's own (`Registry::enroll`).
- A contained worker's `projects_sync` files its places only and answers no trust or bindings, so it is never one of the workers that choose who runs a project's file.
- What it makes the coordinator keep is bounded: a new store or field it fills needs a bound of its own, far under a link line and the store's limit for all, and an entry in `serve::remove_worker`.
- Its `shared_set` is checked by `Shared::beyond`, and its part's size by `Shared::crowded`. A team with another worker's agent changes only as its own agents there end, or a process key becomes its conversation's, or while an owner's `fleet_create` for that team runs (`Stores::joining`).
- Its changes are spent from an allowance (`Stores::serve_made`), and over it `shared::update` waits there and makes the change again. One that a listing makes again anyway takes `update_now`, which never waits.
- The receiving worker checks again (`control::server::auth::refuse_linked`): `secret_*` is refused over the coordinator's link whoever asks, and `host_*` needs an owner's worker.
- A contained worker makes no runs: those its `list_projects` offers are left out, and its answer to a launch that it makes one is refused (`serve::refuse_made_run`), since the launch is asked again on the place such an answer names.
- A run's kind in its record (`Record::run`) is its maker's word, and no part of what its own worker may say of itself.
- Destroy and update are refused while its worker's agents run (`host_busy`), by the host's own word: stopping it first is the owner's way past. A run's destroy is not, once `hosts` says it is over.
- Seeded config: `[plugins.terminal-tmux]`, `[claude] login = "coordinator"`, its tags, and `[sandboxes] runtime` `podman` on a `vm`, `none` on a `microvm`.
- passt args: `vendetta_vm::net` only; `--no-map-gw`, and `--map-host-loopback` only with `host_loopback` (from `[coordinator] url`). Full VMs run their own passt unit (libvirt's can't drop the mapping).

## GitHub Actions

- `plugins/provision-github` calls GitHub through `gh` alone, what it sends on stdin. When a run is over is `is_over`'s and `ended`'s to say.
- `integrations/github-action` is what runs on the machine, and a public log its output: it prints states, never what a program it ran said once it knows the coordinator. `install.sh` starts the worker; the action stops it until it joined.
- The first agent's exit code is tmux's: hooks set `remain-on-exit` on each pane as it opens, until one has `@vendetta_launch`. The harness has no wrapper.
- The job's own files (`GITHUB_ENV` and the like) and OIDC variables stay out of tmux and the worker, whose environment every agent gets.
- GitHub writes a job's event file anew for each step: a live test changes what the action reads through a `jq` on `PATH`.

## Tests

`tests/github_action.py` runs the action's script here. On real runners: `test/` in vendetta-corp/actions-sandbox, whose logs are public.

`tests/vms_host.py --kind vm|microvm` (`exclusive = "kvm"`) copies the parent's local sandbox image in by `podman save`/`load` (it matches no registry), holds libvirt's session open from the real folders so the worker starts none in the test's, and fails on any process left with the test's folders.
