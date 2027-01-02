# Deploy

```sh
scripts/deploy/deploy.py --dry-run     # what would be installed where; changes nothing
scripts/deploy/deploy.py --look        # what runs, an open deploy, and the services' faults; also printed after each deploy
scripts/deploy/deploy.py               # the newest commit of main that GitHub built and found good
scripts/deploy/deploy.py COMMIT --host desk
scripts/deploy/deploy.py COMMIT --download   # only downloads and checks its build, and prints the folder
```

Run it in a checkout, on any of your machines, with `gh` logged in. It takes a commit whose
`after-merge` run on main is green and that `build.yml` built (`gh workflow run build.yml --ref main -f commit=SHA`,
kept 30 days), downloads its programs, and checks them.
Every machine gets them beside its install, which nothing touches until all of them are ready. Then the
computers install at the same time, their sandboxes move to the new image, and the coordinator comes last. Running agents
are not waited for, except people's: they go on through the worker's restart.

```toml
# ~/.config/vendetta/config.toml
[deploy]
# ssh_command = "tailscale ssh"        # in place of ssh

[deploy.hosts.desk]                     # no ssh: this machine

[deploy.hosts.coordinator]
ssh = "me@coordinator.example"
```

`--host NAME` takes only that machine; `--host NAME=SSH` one the config does not have, `--host NAME=` this one. `--ssh COMMAND` takes the place of `ssh_command`.

- **Only forward:** without COMMIT, a machine whose version did not come before the chosen one is left alone.
- **Checked after the install:** the programs and what runs are the commit's, the worker, the scheduler, the
  coordinator and people's workers run if they did before, plugins run and the worker is linked as before, its
  agents are listed, the coordinator sees each worker it saw before, and the web app at an address of its own answers.
- **What restarts:** those services alone. Agents and open panes go on, those in micro VMs too.
- **A check fails:** that machine goes back to what it ran. By hand: `deploy.py --back COMMIT`, the last one
  deployed there; the coordinator goes back first.
- **Nobody is left to check:** a machine goes back by itself when the deploy has not said within 15 minutes of the
  install that all is well: `deploy.py` was stopped, or its machine sleeps or is offline. A restart of the machine ends that watch.
- **Is going back free?** `deploy.py --back COMMIT --dry-run` says so and changes nothing. It names the chats with
  messages on their way or not read by their agents yet: let them go out, or cancel them, first. It also counts the
  updates that wait for a manager on another computer: once the coordinator is new they go out by themselves.
- **What the version before cannot read** is taken out on going back, with the services stopped, by `scripts/deploy/repair.py`,
  which every deploy copies along: messages on their way to their computer, the mark that a stop or deletion under way
  was of a kept agent, open cards that stand for several computers (a change to `agents_may` then waits for `vendetta
  owner confirm` on each, and shared launch settings are not known there), the marks of questions, approvals and dialogs
  that may not have arrived (the version before asks them anew), the note that a computer was removed
  for good, whose chats show again, which library of skills and MCP servers is the fleet's, and the group chats in the apps (they show again once the newer version is back). A new chat's first message that its agent never got is marked as not sent. It says which chats (of a person's, how many), and leaves each file as it was
  beside it, `NAME.before-back-DATE`. The version before says in each chat that a message may not have arrived. A
  repair that fails or takes over 2 minutes keeps nothing stopped: `deploy.py --look` says what failed, and `--back
  COMMIT` does it again.
  `--repair PROGRAM` takes its place; `PROGRAM --try`, run before the install, must change nothing.
- **A deploy cut short** is finished or undone before another commit: run it again, which checks everything
  against what ran before it, or `--back`.
- **Chats** are never put back; a copy of before is in `~/.cache/vendetta-deploy/COMMIT/before/chats`, with the
  message log's database only when the new version may use another format: that copy stops the worker for a moment.
- **A machine is off:** it is left out and named, and the deploy ends with an error; run it again later.
- **The coordinator** is found by itself. It stays as it is, and is named, while a computer it knows is older or off, or a
  sandbox still runs the old image because its agents are at work: those would refuse the messages a newer one sends.
  Run the deploy again later. For a computer that won't come back and whose chats you want to keep in the apps, add
  `--gone NAME`: the coordinator doesn't wait for it while it is unreachable. Where a version's calls between computers need a newer coordinator, nothing is
  installed unless the run has the coordinator and every older computer it knows (update the one it names, or remove it
  from the coordinator), all answer, and no agent in a sandbox is at work. A deploy that ends without the coordinator
  says that the updated computers cannot call each other until it is run again, or put back.
- **Sandboxes in micro VMs** are not looked at, only those in containers: see yourself that agents in a micro VM rest.
- **People** on a machine are updated after it (`vendetta people update`), once the commit's `sandbox-image`
  run has ended. While one of their agents is at work, nothing is installed anywhere.
- **A coordinator's machine** gets only the programs it already has in `~/.local/bin`: to serve the
  [web app](apps.md#web-app) there, copy `vendetta-web` in once, then `vendetta web setup`.
- **Plugins:** `vendetta plugin install` builds from the checkout the install came from, which a deploy moves to
  the commit when it is clean and on no branch; else it says so. Without a checkout, add the plugin to `plugins`
  in `~/.config/vendetta/install.toml`, and the next deploy installs it.

## The iPhone app

```sh
scripts/deploy/iphone.py [COMMIT]      # to TestFlight; --dry-run says which commit, and whether GitHub built its app
```

GitHub builds the app unsigned when asked, which can wait long for a Mac; when it finds none, run it again later. The
machine that holds the App Store files signs and uploads it; the files stay there. An app built with another Xcode than
`ios-app.yml` names is not signed.

```toml
[deploy.testflight]
sign_ssh = "me@signing.example"         # none: this machine
signing_dir = "~/appstore/signing"      # these three are paths there, described below
asc_key_json = "~/appstore/key.json"
asc_key_file = "~/appstore/AuthKey.p8"
```

It needs `rcodesign`, `openssl`, `zip` and `python3` there.

## Rounds built on your own machine

`scripts/deploy/round.sh` runs a release round from a clean worktree using `[deploy]` in `~/.config/vendetta/config.toml` (or `--config PATH`). The worker does not read `[deploy]`. Each round runs from a copy of `scripts/deploy` taken when it starts, so a checkout that moves during the round, or a detached step that runs later, keeps the scripts the round began with.

Worktrees (`deploy`, `deploy-ios`, `deploy-agent`, `testflight`) are derived as siblings of `repo` (`<repo>-wt/...` or `VENDETTA_WORKTREES`). The local install directory (`~/.local/bin`), worker unit (`vendetta-notify.service`), target branch (`refs/heads/main`), and app URL (`[plugins.app]`) are derived automatically. Logs, rollback snapshots, and TestFlight staging live under `${XDG_STATE_HOME:-~/.local/state}/vendetta/deploy`.

## Configuration

```toml
# config.toml
[deploy]
# repo = "~/src/vendetta"                  # optional: defaults to the repository holding scripts/deploy
# quiet_wait_secs = 300                    # the switch waits this long for a moment with no active Claude request,
# busy_max_active = 4                      # then takes the first with at most this many (0: only a quiet one),
# busy_wait_secs = 1800                    # for this long more; then the round fails and switches nothing

[deploy.hosts.primary]
role = "local"                             # primary host running the round
build = true
install = true

# Optional: remote SSH host (e.g. a coordinator host).
# Active-request gating, binary swaps, their verification and rollbacks stream scripts/deploy/remote_*.sh over SSH.
# [deploy.hosts.coordinator]
# role = "ssh"
# ssh = "me@coordinator.example"
# target = "aarch64-unknown-linux-gnu"     # optional cross-compile target (uses cargo-zigbuild)
# glibc = "2.41"                           # optional glibc version suffix for cargo-zigbuild
# packages = ["vendetta", "vendetta-app", "vendetta-claude-proxy", "vendetta-git-proxy-plugin", "vendetta-tools", "vendetta-local-secrets"]
# remote_stage_dir = "~/src/vendetta-remote"
# unit = "vendetta-coordinator.service"
# unit_file = "integrations/vendetta-coordinator.service"

# Optional: a remote worker that installs from its own checkout (`./install.sh`), over SSH
# when `ssh` is set, else through an ephemeral Vendetta agent on `place`.
# [deploy.hosts.remote_builder]
# role = "agent"
# ssh = "build-mac"                        # optional SSH destination; the script runs in `bash -s`
# place = "build-mac"                      # Vendetta place name for the remote host; required with
#                                          # `ssh` too, where it only names the logs and the step
# worker_id = "<worker-id>"                # worker ID in `vendetta coordinator workers --json`
# provider = "<provider>"                  # harness provider to launch the update agent with
# login = "<login>"                        # provider login name
#                                          # (provider and login are unused with `ssh`)
# cwd = "/Users/me/src/vendetta"           # absolute repository path on the remote host
# coordinator_ssh = "me@coordinator.example"  # optional SSH host to query coordinator workers; omit for local
# launchd_labels = ["dev.vendetta.notify", "dev.vendetta.schedule"]

[deploy.probes]
provider = "claude"
# sockets = ["~/.local/state/vendetta/coordinator/proxies/claude.sock"]  # Claude proxy sockets:
#                                          # one request each, in turn, from the switch until
#                                          # 20 s after the last restart; failures are listed
# request_model = "claude-haiku-4-5"
# targets = [
#   { name = "host", project = "vendetta", cwd = "~/src/vendetta" },
#   { name = "sandbox", cwd = "~/src/sandbox-project" },
# ]

[deploy.people]
enabled = false
# ci_workflow_url = "https://api.github.com/repos/OWNER/REPO/actions/workflows/sandbox-image.yml/runs?head_sha={commit}"

[deploy.testflight]
enabled = false
# build_ssh = "build-mac"                  # SSH destination that builds the unsigned IPA, or:
# build_place = "build-mac"                # Vendetta place that builds it through an agent
# build_cwd = "/Users/me/src/vendetta"     # absolute repository path on the build host
# upload_ssh = "me@deploy-host"            # how the build host reaches this one with scp (default user@hostname)
# app_id = "<app-store-connect-app-id>"
# signing_dir = "/path/to/appstore-signing"  # folder on this host, read by ios/scripts/sign-ipa.sh
# App Store Connect API key: secret references (preferred when set)...
# asc_key_id_secret = "pass://Deploy/ASC/key_id"
# asc_issuer_id_secret = "pass://Deploy/ASC/issuer_id"
# asc_key_secret = "pass://Deploy/ASC/key"
# ...or two files on this host:
# asc_key_json = "/path/to/asc-key.json"
# asc_key_file = "/path/to/AuthKey.p8"
# ios_after_checks = true
```

## Running a round

```sh
scripts/deploy/round.sh COMMIT_OR_REF TAG [--config PATH] [--dry-run] [--skip-tier] [--tier-only] [--rollback TAG]
```

Secrets are referenced through `vendetta secret` (`pass://...`) or as paths to files on the deploy host, never paths into the repo. The signing folder and key files stay on the deploy host: the build host only builds the unsigned IPA.

- `signing_dir`: the distribution signing set `ios/scripts/sign-ipa.sh` reads: `adhoc.p12` and `adhoc.password` (certificate and its password), `adhoc.mobileprovision` (the app's App Store profile), optionally `share.mobileprovision` and `widget.mobileprovision` (the share and Live Activities extensions') and `display_name`.
- `asc_key_*_secret`: the App Store Connect API key's ID, issuer ID and `.p8` text. Used when `asc_key_secret` is set.
- `asc_key_json` and `asc_key_file`: otherwise, a JSON file `{"key_id": "...", "issuer_id": "..."}` and the key's `.p8` file.

## Remote hosts and TestFlight

These steps go on after the round ends. Each log under `deploy/logs` ends with its result: `agent-<place>-<tag>.log` with `agent-done 0` or `agent-done 1`, `tf-<tag>.log` with `tf-done 0` or `tf-done 1`. The people update (`people-<tag>.log`) and the iOS checks (`ios-<tag>.log`) do the same. A failed step sounds an alert in the chat of the agent that ran the round, or in the root chat when none did, and the round prints one that could not start.

- An update succeeds when `install.sh` ended with status 0, the `launchd_labels` are loaded, and the worker is linked at the commit.
- An update waits up to an hour for the host's agents to end their turns, and goes ahead without their answer only after about a minute in which the service manager there (systemd or launchd) shows no process for a worker service that is enabled or active. A worker that keeps crashing takes a few minutes. Otherwise nothing is installed, and the log says why.
- After a failed update, running a round again at the same commit installs again: over SSH also when it left the worker down, through an agent only while the worker is linked.
- A TestFlight build covers every `ios/` change since the last one App Store Connect accepted, so the round after a failed build makes up for it.
- One round's TestFlight step runs at a time, from choosing the build number to the upload; the next waits for up to 2 hours, then fails. With `build_place` the round itself waits, and says so, as only its session can start the agent.
- One update runs on a host at a time. Another round's fails with `another deploy is using ...: nothing done`.
- `the script may still be running` means the connection dropped, or no exit status came within 90 minutes. Until the script ends there, a new run is refused.
- The remote host needs `git` and `python3`, and key access to `origin`; a build host also needs `scp` access to `upload_ssh`. With `ssh` or `build_ssh`, this host needs key access to the remote one, from a key file or this session's SSH agent.
- On a Mac, the workers keep the PATH in `dev.vendetta.notify.plist`; folders only the installing session has are added after it.
