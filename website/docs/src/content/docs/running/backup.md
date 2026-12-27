---
title: Back up and move
description: What Vendetta keeps in its config and state folders, what to back up, and how to move an install to another host.
---

What Vendetta keeps on disk and what is worth keeping a copy of. Two folders hold everything that is yours: the config folder and the state folder.

## Back up

Stop the worker and the scheduler so files are not written while you copy, then archive both folders:

```sh
vendetta notify stop
vendetta schedule stop
tar -czf vendetta-backup.tar.gz -C ~ .config/vendetta .local/state/vendetta
vendetta notify start
vendetta schedule start
```

If systemd or launchd runs them, stop and start them there instead ([Run at login](/running/run-at-login/)).

:::caution
The state folder holds this worker's identity key, a GitHub token if you connected GitHub, your Claude conversations, people's folders with theirs, and the clones of your sandboxes. Keep the archive as private as the folder itself.
:::

## Where things are

| Folder | Default | Moved by |
| --- | --- | --- |
| Config | `~/.config/vendetta` | `XDG_CONFIG_HOME`, or `--config PATH` for the file |
| State | `~/.local/state/vendetta` | `XDG_STATE_HOME` |
| A coordinator's config and state | `~/.config/vendetta/coordinator.toml`, `~/.local/state/vendetta-coordinator` | `XDG_CONFIG_HOME`, `XDG_STATE_HOME` |
| Web client | `~/.local/share/vendetta/web` | `[plugins.app] web` |
| Binaries | `~/.local/bin` | |

## The config folder

| File | Holds |
| --- | --- |
| `config.toml` | Every setting. Tokens belong in your password manager (`{ secret = "pass://…" }`), an environment variable, or a command the file names, never in the file. |
| `master-prompt.md` | The Master's instructions |

`install.sh` creates these when absent and never overwrites them.

## The state folder

Worth backing up:

| Path | Holds |
| --- | --- |
| `schedules/` | Your schedules and their state (`state.json`) |
| `history/` | Seven days of activity journals: states and metadata, never prompts, messages, or tool arguments. Delete the folder to clear history. |
| `log/` | The message log: Claude's conversations, with their pictures, until each is deleted, and copies of the transcripts in your sandboxes. 200 MB of it is room set aside for deleting on a full disk. |
| `names.json`, `teams.json`, `mutes.json`, `ephemeral.json` | Names you gave conversations, teams and their managers, muted agents, ephemeral chats |
| `project-trust.json`, `project-agents.json` | Which project files you trusted and what they declared |
| `notifications/` | Messaging: paired devices as digests of their tokens (`app-devices.json`), the Web Push key (`web-push.json`), Telegram and Discord checkpoints of IDs, cursors, and receipts, and the kept copies of photos, videos, and audio agents sent (`media/`) |
| `pages/` | Pages agents wrote for you, each with its saved state beside it |
| `diff/` | Changes: `changes.json`, and `mirrors/`, a bare copy of each repo with every revision pinned |
| `dictation/` | Dictations kept to send again: the newest 20, up to 1 GiB, for a week |
| `sandboxes/` | `projects.json`, the list of sandbox projects, and each sandbox's clone at `sandboxes/NAME/NAME` with its proxy sockets |
| `people/NAME/` | Each person's own state, config, and projects (`home/projects`) |
| `instances.json`, `shares.json`, `shared-items.json` | The people you added, what is shared with whom, and the skills and MCP servers you picked for them |
| `github/account.json` | Your GitHub token, if connected |
| `app-address.json` | The address devices are given, when the Tailscale plugin moved it to a name |
| `projects.json`, `project-agents.json` | Your projects and their places; with a coordinator, a copy of its list |
| `coordinator/` | This worker's identity key, which also signs its releases, and its enrollment at a coordinator |
| `secrets/` | Which secret references you confirmed, the rules for reading them, and the log of reads. Never the values. |
| `forges/` | Forge accounts you connected |

Not worth backing up:

| Path | Why |
| --- | --- |
| Per-agent status records | They count only while their process lives |
| `notifications/worker.log`, `schedules/scheduler.log`, and each `.old` | Logs |
| `tmux/vendetta.conf`, `kitty/vendetta.conf` | Written again from your `keys` tables |
| `tailscale/owned.json` | What the Tailscale plugin serves on this host |
| `requests.json` | Results of recent commands, kept a day so a command asked again is not run twice |
| `*.lock` | Locks |

## What is not in these folders

- **Conversations.** Each provider keeps its own transcripts in its own folder. Vendetta reads them in place. Back those up with the provider's files.
- **Messages in the apps.** The apps read conversations from the providers' transcripts; each device keeps its own copy. Pins, chat pictures, and media agents sent persist in the state folder.
- **Pending alerts and timers, and plans.** They live in the worker's memory and go when it restarts.
- **Provider integrations.** The hooks, the extension, and the Mod live in each provider's folder. `install.sh` or `vendetta install ID` (`claude`, `codex`, `omp`, `opencode`, `agy`) puts them back.
- **Sandboxes' volumes.** Docker or Podman keeps each sandbox's Claude config, Vendetta state, and installed tools.
- **VMs.** Sandboxes and hosts in a VM keep their disks in `~/.local/share/vendetta/vms` (`[vms] dir`).
- **Service units.** `~/.config/systemd/user/vendetta-*.service` on Linux, `~/Library/LaunchAgents/dev.vendetta.*.plist` on macOS.

## Move to another host

::::path
### On the old host

Stop the worker and scheduler and make the archive, as above. Leave them stopped, so only one host runs your schedules and bots.

### On the new host

Install Vendetta and the providers ([Install](/start/install/)), then, before starting the worker:

```sh
tar -xzf vendetta-backup.tar.gz -C ~
vendetta config check
```

### Fix what names the old host

| What | Do |
| --- | --- |
| Absolute paths in `config.toml` (plugin and harness commands, a vault) | Edit them, or keep the same user name and layout |
| `[plugins.app] public_url` | Set it to the new host's address and publish the port again ([Publish](/running/publish/)) |
| Schedules | Each names a folder (`--cwd`) and a project; put the projects at the same paths, or update them with `vendetta schedule update` |
| Paired devices | Their tokens came across. A device connects to the address it paired at, so with a new address, pair it again. |
| Conversations to restore | Copy the providers' own folders and the project folders to the same paths |
| Sandboxes | The clones came across with the state folder; the containers and their volumes did not. See [Sandboxes](/running/sandboxes/) to make them again. |
| People | `vendetta people update` writes their config again and restarts their workers |

### Start and check

```sh
vendetta notify start
vendetta notify status
vendetta schedule status
```
::::
