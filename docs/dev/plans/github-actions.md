# GitHub Actions: an agent on a runner

GitHub #861. Pick GitHub Actions as a new agent's place and it runs on a GitHub runner instead of
your own machine: 4 cores and 16 GB, free for public repositories (private ones: 2 cores and 8 GB). In
everything else it is an agent like any other. The job lives as long as it has agents.

Status: the owner's answers of 2026-12-24, simplified the same day. The core, the plugin, the action
and the clients are built.

## What the owner sees

```sh
vendetta agent create --place github --project shop --prompt "Find why the arm build is slow"
vendetta agent create --place github-login --project shop --prompt "Fix the login test"
```

**GitHub Actions** is among the project's places in New agent, for you and for managers. The runner
is made first, as a project's sandbox is, and the agent starts once it links. Reading, prompting and
stopping it work as now.

A run is a worker, and so a place of its own, named `KIND-NAME` after the plugin's kind:
`github-login`. Another provider's would be `gitlab-login`, with nothing else to change.

- `--place github` makes a new run, named after the agent's `--name`, else the project.
- `--place github-login` is the run of that name, made if there is none. More agents started with it
  share the run, and an agent on it starts its own there.

One run per feature can hold a manager and its team, each member in its own worktree.

In the place picker of web, iOS and the chooser (`crates/kit/src/launch.rs` words it for all three):

- **New GitHub run**, with a field for its name, empty for the project's. Greyed with the reason when it
  can't start, such as no workflow on the default branch.
- Each run going, by its name, as any worker.

While a run is being made, New agent shows its steps. Its chats carry its name and a GitHub icon where
others show their computer's.

The project holds one workflow on its default branch:

```yaml
# .github/workflows/vendetta.yml
name: Vendetta agent
run-name: ${{ inputs.name }}
on:
  workflow_dispatch:
    inputs: { name: {}, run: {} }             # Vendetta fills these in
permissions:
  contents: read
  id-token: write                             # for Tailscale
cache-mode: read                              # an agent saves none that your other workflows restore
jobs:
  agent:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
        with: { token: "${{ secrets.VENDETTA_GH_TOKEN }}" }
      # the project's own setup: toolchains, caches
      - uses: tailscale/github-action@064b10558093f38325e838ddea35486bdc6b1d5c # v4.4.0
        with:
          oauth-client-id: ${{ vars.TS_CLIENT_ID }}
          audience: ${{ vars.TS_AUDIENCE }}
          tags: tag:vendetta-run
          log-mode: quiet
      - uses: vendetta-corp/vendetta/integrations/github-action@VERSION
        env: { GH_TOKEN: "${{ secrets.VENDETTA_GH_TOKEN }}" }
```

## How it works

1. **A plugin**, `vendetta-provision-github`, answers the host provisioner contract
   (docs/plugin-authoring.md) beside `provision-vm` and `provision-microvm`, for the kind `github`.
   `create` starts the workflow, `hosts` lists its runs with one request per repository, `destroy`
   cancels one. `start`, `stop` and `update` answer `not_supported`. It calls GitHub through `gh`,
   logged in on that worker, with the workflow's inputs on its stdin, never on its command line.
2. **Joining** is a made host's: `coordinator_invite_for` gives a single-use code for 10 minutes, and
   the runner runs `vendetta coordinator join URL -`, the code on stdin. `join` tries for 45 seconds by
   itself; when it fails the job ends. The workflow has two inputs, so that a project's file never
   changes when more is needed: `name` titles the run, and `run` is the create's whole spec as JSON, the
   code in it. The action reads `run` from the event file and masks the code and the whole value before
   anything prints them.
3. **The action** installs tmux, the harness and Vendetta, joins, starts the worker, and waits. The
   spec's `version` is the release of the worker that asks, and the runner installs that one; a worker
   that is no release sends its `commit`, and the runner takes GitHub's build of that, else the newest green
   one of main. It has
   tmux keep the first agent's pane (`remain-on-exit`), and so the exit code (`pane_dead_status`) for it
   to read. tmux and the worker start without the job's own files (`GITHUB_ENV` and the like), whose
   content the log shows, and without what gets its OIDC token. A wrapper around the harness does not work: Vendetta takes the wrapper for the agent.
4. **The end:** when no agent has run for 10 seconds, or none at all in the first 5 minutes, the action
   stops the worker, leaves once, and ends the job. It counts the runner's own agents: those
   `list_agents` gives a `worker` are the fleet's. A leave that did not get through is as 5. The first
   agent's exit code decides: 0 passes, and so does 143, which is what stopping an agent from Vendetta
   gives. Anything else fails, and so does a job that had no agent. A restarted first agent counts as
   stopped, so the job passes whatever its new process does.
5. **A runner that died** never leaves. The worker that made it removes it once it has been unlinked for
   10 minutes and still is a minute later, as `host destroy` does; an unlinked worker would hold up
   every rollout. A run that is over at GitHub in two sweeps a minute apart is removed too, linked or
   not: its worker's token works from any machine that kept it.

Git and pull requests use the token in the repository's secrets: a fine-grained one for that
repository alone, with Contents and Pull requests. Its pushes start CI. The coordinator's git proxy is
not offered to a run, since it reaches every repository of its login.

Claude, Codex and Antigravity go through the coordinator's proxies, so no login is on the runner.
Agents run without permission prompts, as in a sandbox.

A run's agents can be reached by the rest of the fleet, and reach none of it. They do reach each other:
teams are kept on the coordinator, so it takes a run's changes to teams made only of its own agents.

## Left out on purpose

- **Limits on runs or time:** GitHub has its own (6 hours a job, 20 jobs at once on the free plan), and
  a workflow can set `timeout-minutes`.
- **A finish command, idle rules, checks for unpushed work:** the agent and its manager decide, as now.
- **Keeping the chat:** it goes with the worker, as any worker's does when it leaves.
- **A proof of identity from GitHub (OIDC):** the single-use code and the private network do.

Later, if wanted: choosing what a run's agents may reach, resuming a chat on a new run, macOS runners.

## What the core needs

- Host kinds beyond the two VMs (`hosts::vms::KINDS`), without image, disks or sizes, and the
  repository in the create's spec.
- The place: `placing.rs` offers `github` for a project with a GitHub remote, makes the host, then
  launches there, as `Decision::CreateContainer` does for a sandbox. It takes the kinds from the
  installed plugins and reads `KIND` and `KIND-NAME` for any of them; it names no provider itself. A
  worker already called that wins.
- For a run's worker: no git proxy, no part in rollouts, never the worker that runs a project's file.
- Removing one that stays unlinked, or is over at its service (5 above).

## Checked on a runner

In [actions-sandbox](https://github.com/vendetta-corp/actions-sandbox), with v0.1.0, no login and no
secret, 2026-12-24:

| | |
|---|---|
| Starting a run | the API's answer has its ID (`return_run_details`) |
| A masked input | shows as `***` in the log |
| Installing tmux, Claude Code and Vendetta | 29 s |
| A worker, with the runner's own systemd user session | joins, links, leaves; the coordinator forgets it |
| An agent created by Vendetta in tmux | starts, reads idle, is stopped |
| Claude's exit code | `/exit` 0, stopped from Vendetta 143, killed 137 |
| Cancelling the run | interrupts the waiting step; the cleanup step still runs; 16 s in all |
| The machine | 4 cores, 15 GB, 86 GB of disk free |

The plugin and the action, 2026-12-25, the coordinator still on the runner: a run made, listed, and
cancelled in 20 s; installed in 9 to 16 s; the job passes on 0 and 143 and fails on 137; the
coordinator forgets it each time.

Still to check: Tailscale from a runner to the coordinator, an agent on the coordinator's login, and a
release that knows runs. With no working login at all, Claude loads no Mod and its agent reads unknown.

## Know before using it

- An idle agent holds its runner until it is stopped or 6 hours pass. GitHub may restrict accounts for
  excessive use, and its terms allow hosted runners only for work on the repository they run in: use
  this for that project's own work.
- A public repository's logs are public. The action prints states only, never prompts or replies.
- Code on the runner can use that token, and the coordinator's model logins while the run lasts. It can
  add machines with the Tailscale tag, also after the run.
- Debug logging shows the whole `run` input.

## Changes, in order

1. The plugin and the action, driven by the plugin's own binary (its calls on stdin), with the core's share
   for made hosts. Tested by a stand-in `gh` and the action's script run locally; then live in
   actions-sandbox.
2. The place in New agent: `create_agent`, the CLI, the chooser, web and iOS.
3. Docs: `docs/hosts.md`, `docs/projects.md`, the workflow to copy, the Tailscale policy, the skills.
