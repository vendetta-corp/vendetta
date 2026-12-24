# GitHub Actions: an agent on a runner

GitHub #861. GitHub Actions is a place a new agent can start on: you or a manager picks it, Vendetta
starts a workflow run, the run's runner joins the coordinator as a temporary worker, and the agent
starts there. The worker and the runner are gone when the agent is done.

Status: proposed 2026-12-24. Decisions marked *owner* are the owner's answers of that day; the rest
are proposals. Not built.

## What the owner sees

```sh
vendetta agent create --place github --project shop --prompt "Find why the arm build is slow"
```

New agent in the apps and the chooser offers **GitHub Actions** among the project's places. Creating
shows a job (`dispatch`, `runner`, `setup`, `linked`), as making a project's sandbox does, and the
agent starts once it ends. The chat is like any other, marked with its run and when that ends.

A project offers the place once its default branch holds the workflow:

```yaml
# .github/workflows/vendetta.yml
name: Vendetta agent
on: workflow_dispatch
permissions:
  contents: read
  id-token: write          # proves the run to Tailscale and to the coordinator
jobs:
  agent:
    runs-on: ubuntu-latest
    timeout-minutes: 120
    steps:
      - uses: actions/checkout@v5
      # the project's own setup: toolchains, caches
      - uses: tailscale/github-action@VERSION
        with:
          oauth-client-id: ${{ vars.TS_CLIENT_ID }}
          audience: ${{ vars.TS_AUDIENCE }}
          tags: tag:vendetta-run
      - uses: vendetta-corp/vendetta/integrations/github-action@VERSION
        with:
          coordinator: ${{ vars.VENDETTA_COORDINATOR }}
```

Otherwise the place shows why not: no GitHub remote, GitHub not connected, no workflow on the
default branch, no coordinator, or a [placement rule](placement-rules.md).

## Decisions

### 1. A place Vendetta makes, not an action that joins (*owner*)

The issue suggested the action alone. The owner wants to pick it like any place, managers too, so
Vendetta starts the run; the action is only the runner's side. `Decision::CreateContainer`
(`projects/placing.rs`) is the model: a place not made yet is made as a job, then the launch is asked
again.

One run holds one agent. A run is never stopped and started, so it is not a `vendetta host`: the host
provisioner's `start`, `stop`, `update` and disks have no meaning for it.

### 2. The workflow is the project's (*owner*)

It sets the runner, its setup steps and its caches. A run is started on the default branch only, so a
branch cannot change what a run does before it is merged. The agent makes its own branch from there.

### 3. The coordinator expects one exact run

GitHub's API returns the run's ID when it starts one (`return_run_details`). The worker that started
it tells the coordinator, which then admits one join for it. The runner proves itself with GitHub's
OIDC token; nothing is stored in the repository. The coordinator checks:

- the signature (RS256) against GitHub's published keys, the issuer, and the times
- `aud` is this coordinator's URL
- `repository_id`, `run_id` and `workflow_ref` are the expected ones, `event_name` is
  `workflow_dispatch`, and `run_attempt` is 1
- the run was started in the last 30 minutes and has not joined

Every other run is refused, a fork's pull request included, with no list of events or repositories to
keep. A re-run is refused: start a new agent. The join carries a signature by the worker's new identity
key, so a copied public key joins nothing.

Turned down: an invite code as a workflow input, which anyone who can read the run sees, and of which
the coordinator keeps one at a time; a stored join secret.

### 4. What a run's worker may do (*owner*: three levels, none by default)

| Level | The run's agents may |
|---|---|
| `none` | Nothing beyond their runner. Others list, read and message them, and they answer. |
| `team` | Also message and read their manager and their team's members. |
| `fleet` | Also list, read, message and start agents on your workers. |

```toml
# ~/.config/vendetta/coordinator.toml
[runs]
max_access = "none"        # the most a run may be given
max_runs = 4               # at once
max_time = "2h"            # each

[runs.repos."me/shop"]     # any of the three, for one repository
max_access = "team"
```

A create may ask for a level up to the maximum (`--access team`, a choice in New agent once the
maximum is above `none`), and gets `none` when it asks for nothing. An agent may not ask for more than
it has itself.

- The coordinator enforces it on the link, never the runner. The rule is an allow-list matched over
  every link call and fleet method: one it does not name is refused, and a test fails on a method
  nobody classified.
- At every level, never: secrets, synced credentials, approvals, project trust, project files,
  schedules, shared settings, plugin installs, releases, leases, the Master, hosts, devices, other
  runs.
- It is told only its own: no leases, schedules, shared stores or worker list it has no use for.

### 5. Git goes through the coordinator, for one repository (*owner*)

The git proxy gets a repository list per target, checked where it routes a request
(`git_proxy::git::route`). The coordinator sets it from the expected run, never from what the runner
says. Pushes are the owner's and start CI. The token stays on the coordinator.

The workflow's own `GITHUB_TOKEN` is read-only. The proxy carries git only, so the agent pushes its
branch and reports it; who started it opens the pull request.

### 6. Done is reported (*owner*)

```sh
vendetta agent finish --ok "Arm build down to 4 min on branch arm-cache"
vendetta agent finish --failed "The arm runner has no KVM"
```

New for every agent, not only a run's: a result (`ok`, `failed`, a summary) on the agent, shown in the
chat and given to its manager or the owner. On a run it also ends the run:

- Refused while the checkout has uncommitted or unpushed work, unless `--discard`.
- The runner stays 10 minutes for a follow-up; a prompt in that time clears the result.
- Then the worker leaves, and the job passes or fails as reported.
- Idle for 10 minutes with nothing reported: reminded once. Idle 10 more: failed.
- An open question or approval is not idle: it waits for an answer until the run's time is up. 15 and
  5 minutes before that the agent is told to push and finish.
- Stopping or deleting the agent ends the run as cancelled.

The agent's system prompt says it is on a temporary machine, until when, and how to finish.

### 7. The coordinator removes it, whatever happens

The first of these removes the worker: it leaves; it has been unlinked for 10 minutes; GitHub says the
run is over (asked once a minute while unlinked); its time is up, when the run is also cancelled. The
action's post step leaves too, but a killed runner never gets there.

A run's worker is not one of the fleet's: no rollout waits for it, it does not count toward the 64
workers, it is never the one that runs a project's file, and its name (`shop-run-4183`) is free
afterwards.

### 8. The chat stays readable (*owner*)

The worker that started the run copies the agent's transcript after every turn, so a runner that dies
loses at most the turn it was in. Once the run is over, that worker lists the chat as ended and serves
it from the copy; its link and key stay. Sending to it says the run is over. Deleting the chat deletes
the copy, and auto-delete covers it.

This is a new exception to "never persist messages" in `AGENTS.md`, and is written there. The
coordinator still keeps none.

Later: resuming, as a new run given the copy. The copy keeps the harness's own session file for that.

### 9. Network: Tailscale (*owner*)

The runner joins the tailnet as a temporary node with its OIDC token. The docs give the tag, the
federated identity, and a policy letting `tag:vendetta-run` reach the coordinator's port and nothing
else. The coordinator stays private. The action takes any URL; a public coordinator is out of scope.

### 10. What the runner installs

- **Vendetta:** the coordinator's own build, so versions never differ. It serves its newest release for
  the runner's platform to an expected run, on a new `GET /v1/run/install` that takes the same OIDC
  token. With no release for that platform, the place is refused and says to publish one.
- **tmux**, which agents Vendetta starts need today (#878 would lift that).
- **The harness:** the one the agent uses, at the sandbox image's pinned version, through GitHub's
  cache.

Turned down: the sandbox image, which is 2.1 GiB compressed and built for x86-64 only.

Agents run without permission prompts, as in a sandbox. Claude, Codex and Antigravity go through the
coordinator's proxies.

## Risks that stay

- Code on the runner can use the coordinator's Claude, Codex and Google logins, and push to any branch
  of its repository, for as long as the run lasts. No token leaves the coordinator. Protect the default
  branch.
- A public repository's logs are public: the action prints states only, never a prompt, a reply or
  the report.
- Hosted runners last at most 6 hours. Private repositories pay for minutes; `max_runs` and `max_time`
  bound what a manager can spend.

## To check first, on a scratch repository

1. The `github` plugin's token (`repo` scope) can start a run and cancel it, and the answer has its ID.
2. A runner reaches the coordinator through its Tailscale Service with that tag.
3. The OIDC token's claims and lifetime are as decision 3 needs.
4. A worker runs there with tmux and no login, and takes a prompt.

## Changes, in order

Each is a pull request with its tests. 1 to 3 do not depend on each other.

1. **Coordinator: runs.** Expected runs, the OIDC check, a run's record with its end time and level,
   the allow-list, removal, `[runs]`, and what leaves runs out (rollouts, limits, project files).
   `crates/coordinator`, `crates/protocol`, `docs/protocol.md`.
2. **Git proxy:** repositories per target. `crates/git-proxy`, `plugins/git-proxy`,
   `coordinator::proxies`.
3. **`vendetta agent finish`** and the result in the protocol, the apps, the chooser and team updates.
4. **The action:** install, join, run the worker, wait, leave. `integrations/github-action`,
   `GET /v1/run/install`. After 1.
5. **The place:** `github` starts, watches and cancels runs; `placing.rs`, `create_agent`, the job;
   the CLI, the chooser, web and iOS. After 1 and 4.
6. **Ended chats:** the copy, listing and reading from it, deletion. After 5.
7. **Docs:** setup with the workflow and the Tailscale policy, what a run may do, the example config,
   the `vendetta` and `vendetta-teams` skills. With 5.

## Tests

No test needs a login or GitHub.

- **Rust, in-process** (`src/fleet_tests`): a local issuer signs tokens. A run joins; a wrong
  repository, run, attempt, event, audience, key or time is refused, as is a second join. Each level
  against each class of method. Removal by leaving, by silence, and by time. A rollout and a project
  file go on without it.
- **Python, nightly:** a stand-in GitHub API and a process playing the runner through the real action
  script: create by place, prompt, finish, ended chat; then killed halfway.
- **Live, by hand:** one run on the scratch repository, before 5 merges.

## Out of scope

Workflows that start agents by themselves (on a push, a label, a schedule), several agents on a run,
picking among several workflows of a project, resuming an ended chat, other CI services.
