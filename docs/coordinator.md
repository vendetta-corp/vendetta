# Coordinator

A **coordinator** links your workers: one per computer, each running its own agents.
Each worker joins once with a single-use code and then stays linked, relinking on its
own after a restart or a dropped connection. A worker that has joined no coordinator
works exactly as it does without one.

This round, a coordinator enrolls and lists workers. Seeing every worker's agents from
one app, and jobs that run once for all of them, come later.

## Run one

The coordinator is the same `vendetta` binary, with its own config and state, so it can
share a computer with a worker:

```toml
# ~/.config/vendetta/coordinator.toml
[coordinator]
listen = "127.0.0.1:8760"     # loopback only
# public_url = "https://coordinator.example.ts.net"
```

```sh
vendetta coordinator run
```

To keep it running, use the systemd user unit:

```sh
install -m 644 integrations/vendetta-coordinator.service ~/.config/systemd/user/
systemctl --user enable --now vendetta-coordinator.service
```

`listen` takes loopback addresses only. To reach the coordinator from other
computers, put TLS in front of it, with `tailscale serve --https=443 http://127.0.0.1:8760`
or your own reverse proxy. Workers then join with the `https://` URL.

`coordinator.toml` takes `[coordinator]` and `[plugins.app]`, `[plugins.ntfy]`, and
`[plugins.tailscale]`; any other section is refused.

| Key | Default | |
|---|---|---|
| `listen` | `127.0.0.1:8760` | Where workers dial. |
| `public_url` | none | The URL workers join with. |
| `master_worker` | none | The worker that runs the Master. |
| `updates` | `notify` | `notify` or `auto`. |

State is in `~/.local/state/vendetta-coordinator`: `workers.json` keeps each worker's
name, public keys, and a digest of its token, never the token.

## Add a worker

On the coordinator:

```sh
vendetta coordinator invite            # or: invite desk, to name the worker
```

It prints a code that works once, for 10 minutes; five wrong tries end it. On the worker:

```sh
vendetta coordinator join https://coordinator.example.ts.net CODE
```

`join` takes `--name` (the host name by default) and `--tag` (the `[worker] tags` by
default). It makes the worker's keys in `~/.local/state/vendetta/coordinator/`, saves
its id and token in `enrollment.json` there, and adds this to its config:

```toml
[coordinator]
url = "https://coordinator.example.ts.net"
```

The running worker links within a few seconds; no restart is needed.

## See and remove workers

```sh
vendetta coordinator workers           # name, id, linked or unreachable, version, build
vendetta coordinator remove desk       # on the coordinator: its token is refused from now on
vendetta coordinator leave             # on the worker: revoke its token and work alone
```

`leave` removes the `[coordinator]` table and the enrollment and keeps the rest of the
config. When the coordinator can't be reached, the worker still leaves, and `leave`
tells you to run `remove` on the coordinator.

A worker's link reads `linked`, `linking`, `unreachable`, or `off` (no coordinator) in
`coordinator_status`. A worker that stops answering for 30 seconds reads `unreachable`
on the coordinator.

## Jobs that run once

Telegram, Discord, forges, and the Personal Hub run on one worker at a time, the one
holding the job's lease ([Plugins](plugins.md#leases)). The Master's worker
(`master_worker`, else the first enrolled) gets each job first; on the others the plugin
reads `standby`. `vendetta coordinator workers --json` and `coordinator_status` show who
holds what.

- A worker that stops answering keeps its jobs for a minute; then another worker that
  runs the plugin takes them.
- While the coordinator is down, Telegram, Discord, and forges keep running where they
  were; the Personal Hub stops within a minute and resumes once the coordinator is back.
- A restarted coordinator gives its holders a minute to renew before it moves any job.

The coordinator keeps the grants in `leases.json` in its state.
