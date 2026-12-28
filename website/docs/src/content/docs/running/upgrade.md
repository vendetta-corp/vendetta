---
title: Upgrade
description: Move an install to a newer Vendetta and restart what still runs the old code.
---

How to bring an existing install up to date. An upgrade is a pull and a rerun of the installer, then a restart of the processes that keep old code in memory. [Changelog](/reference/changelog/) says what each release contains.

::::path
### Pull and reinstall

In your checkout:

```sh
git pull
bash install.sh
```

`install.sh` rebuilds and replaces the binaries in `~/.local/bin`, reinstalls the agent skills and each provider's integration, and restarts the scheduler. On macOS it restarts the worker too. Your `config.toml` and prompt files are left as they are.

### Restart the worker on Linux

```sh
vendetta notify stop && vendetta notify start
```

If a systemd user unit runs the worker, restart that instead, since a stopped worker would be started again by the unit:

```sh
systemctl --user restart vendetta-notify.service
```

Plugins restart with the worker. Agents keep running.

### Reload the provider integrations

| Provider | After an upgrade |
| --- | --- |
| Claude Code | Restart Claude and resume. Idle sessions may also reload the Mod by themselves. |
| omp | Nothing. The worker restarts each idle omp session onto the new extension, resuming its conversation, never one mid-turn or with a question open. |
| OpenCode | Open terminals load the new plugin. Restart one that shows no state. |
| Codex | Approve the rewritten hooks under `/hooks` in Codex. `install.sh` points them at the new binary. |
| Antigravity CLI | Nothing. Its hooks use the new binary on their next event. |

### People and sandboxes

After you deploy, write people's config again and restart their workers:

```sh
vendetta people update
```

A sandbox uses the image that matches your install. `install.sh` records which one from a clean checkout; if the published image is not that one yet, Vendetta says which commit it is and stops. Then either wait and refresh, or build it locally:

```sh
vendetta sandbox image refresh
vendetta sandbox image build --local
```

An install from an unpushed commit or with uncommitted changes always needs the local build.

Once the image is there, the worker moves every sandbox onto it by itself, each when none of its agents is working or waiting on you, and resumes their conversations. `vendetta sandbox update-all --wait` starts that now and waits for it. See [Updates](/running/sandboxes/#updates).

### Several hosts

With a [coordinator](/running/coordinator/), upgrade one host, publish its install, and roll it out to the rest:

```sh
vendetta release publish
vendetta coordinator rollout REVISION
```

Every worker installs it and restarts at once, and all go back to what they ran if one is not healthy in time. A [host you made](/running/hosts/) is left out: run `vendetta host update NAME` for it afterwards. Without a coordinator, `vendetta release publish --to DIR` and `vendetta update apply` do the same one host at a time; see [Releases](#releases).

### Check it

```sh
vendetta --version
vendetta config check
vendetta notify status
```

`notify status` lists each plugin's state, and says when the worker still runs a binary the install has since replaced: restart it then. Until you do, your apps and the chooser show "Restart the worker: it runs the old build" above the chats. A plugin that stays `unavailable` logs why; see [Troubleshooting](/running/troubleshooting/#a-plugin-is-stuck).
::::

## Releases

A release is an install packed and signed by the worker that made it, so other hosts can install it without a checkout or a build. `vendetta --version` names the version; `install.sh` from a clean checkout stamps the revision.

```sh
vendetta release publish --to ~/releases   # packs ~/.local into ~/releases/REVISION-PLATFORM, signed
vendetta release key                        # the key that signs it
```

Without `--to`, `publish` uploads it to this worker's [coordinator](/running/coordinator/#update-every-host), which updates every worker together. A build `install.sh` did not stamp needs `--revision NAME`. A release is for one platform: `x86_64-linux` or `aarch64-macos`.

On each other host, trust the key once:

```toml
[updates]
release_keys = ["KEY"]   # releases this host installs, beside its own
```

Then install it:

```sh
vendetta update apply ~/releases/REVISION-PLATFORM
vendetta update rollback   # back to what the last apply replaced
```

`update apply` refuses a release whose key is not trusted, whose signature does not check, or whose files differ from what was signed, before changing anything. It replaces what `install.sh` installed (the binaries and the apps), runs the harness installs, and restarts the scheduler and the worker, through their systemd or launchd units when they have one. If they do not run healthy within a minute, it puts the previous install back, restarts them again, and fails with `update_failed`. Once they run healthy, the host's sandboxes move to the new image, as [`sandbox update-all`](/running/sandboxes/#updates) does.

:::note
Vendetta makes no compatibility promises between versions: after an upgrade, update the iPhone app and reload open web clients too.
:::
