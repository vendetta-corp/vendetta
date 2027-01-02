# Webhooks

A webhook runs one of your [schedules](scheduling.md) when a service calls its URL: a
deploy that finished, a pull request, a form. The schedule holds the job (its prompt,
project, provider, and whether each run gets a new agent or the same one), so its runs,
receipts, and failures show wherever schedules do.

The `webhooks` plugin serves the hooks over HTTP on a loopback address. Nothing outside
this host reaches it until you expose it yourself, as with
[Tailscale](#reaching-it-from-outside).

## Set one up

### Make the job a schedule

A schedule that runs on demand has no time of its own:

```sh
vendetta schedule add --id deploy-review --on-demand --reuse --provider claude \
  --cwd /abs/project --tmux-session project \
  --prompt 'A deploy just finished. Check that the site works and tell me.'
```

`--reuse` sends every run to the same agent; `--new` starts one each time. A hook can run
a cron schedule too, as **Run now** does, or a [workflow's](workflows.md#agents-and-schedules)
schedule as `workflow:NAME/ID`, in each trusted project that has it, or
`workflow:NAME/ID@PROJECT`.

### Give it a hook

```toml
[plugins.webhooks]
listen = "127.0.0.1:8787"    # the default; it must be a loopback address

[plugins.webhooks.hooks.deploy]   # served at /hooks/deploy
schedule = "deploy-review"
secret = { env = "DEPLOY_HOOK_SECRET" }   # or { command = [...] }, or { secret = "pass://…" }
auth = "github"     # "bearer" (the default), "github", or "hmac"
body = true         # pass the request body on to the agent
per_minute = 6      # runs it accepts a minute, 1 to 60
events = ["pull_request.opened", "pull_request.synchronize"]   # optional: see below
```

A hook's name is 1 to 64 lowercase letters, digits, `-`, or `_`. The secret comes from an
environment variable of the worker, a command's output, or your
[password manager](secrets.md#in-your-config), never from the file itself, and is at
least 16 bytes. It is read when the plugin starts and again, at most once a minute, while
it cannot be read or a request does not match it, so a rotated secret works without a
restart. Saving the config starts the plugin:

```sh
vendetta notify status   # plugins: webhooks=running
```

`events` keeps a forge's other events from running it: each entry is `EVENT` or
`EVENT.ACTION`, the event from `X-GitHub-Event` (Forgejo's and Gitea's headers too) and
the action from the body's `action`. A proven request for another event is answered
`202` with `{"skipped": true}`, runs nothing, and counts toward no rate.

### Call it

```sh
curl -X POST http://127.0.0.1:8787/hooks/deploy \
  -H "Authorization: Bearer $DEPLOY_HOOK_SECRET" -d '{"ref": "main"}'
# {"run":"3f0c…","hook":"deploy"}
```

## Proving a request

| `auth` | The request carries |
|---|---|
| `bearer` | `Authorization: Bearer SECRET` |
| `github` | GitHub's `X-Hub-Signature-256: sha256=HEX`, the HMAC-SHA256 of the exact body with the secret |
| `hmac` | The same signature, as `sha256=HEX` or bare `HEX`, in `X-Vendetta-Signature-256`, or the header `signature_header` names |

Forgejo and Gitea sign in a header of their own: use `auth = "hmac"` with
`signature_header = "X-Forgejo-Signature"` (or `X-Gitea-Signature`). To sign by hand:

```sh
body='{"ref": "main"}'
signature=$(printf %s "$body" | openssl dgst -sha256 -hmac "$DEPLOY_HOOK_SECRET" -hex | sed 's/^.* //')
curl -X POST http://127.0.0.1:8787/hooks/deploy \
  -H "X-Vendetta-Signature-256: sha256=$signature" --data-binary "$body"
```

## What happens

- The plugin answers `202` with the run's ID as soon as the run is queued, and never
  waits for the agent. The run goes through the scheduler as **Run now** does, and its
  history entry's occurrence is `webhook:HOOK:RUN`:
  `vendetta schedule history deploy-review` shows how it went, and the worker's log
  says it in a line.
- Pausing the schedule pauses its hooks: their runs end as `disabled`. A failed or
  uncertain run stops the schedule until you check it, as any schedule's does, and the
  hook's later runs wait for that too. Nothing is ever retried.
- With `body = true` the agent gets the schedule's prompt, then the request body, marked
  as untrusted data in a fence the body cannot close. Control characters become `�`. The
  prompt and body together are at most 64 KiB; a longer body is cut, and the prompt says
  so. As part of the prompt the body is in the agent's conversation, and in the message log where
  that keeps it; not in the schedule, its history, or the worker's log.

| Answer | Why |
|---|---|
| `202` | Queued; `{"run", "hook"}`, or `{"skipped": true}` for an event `events` leaves out |
| `400` | Malformed, or sent too slowly (10 seconds) |
| `401` | The secret or signature does not match |
| `404` | No such hook; hooks are only at `/hooks/NAME` |
| `405` | Not a `POST` |
| `411` | No `Content-Length`, or a chunked body |
| `413` | The body is over 64 KiB |
| `429` | Over the hook's `per_minute`, over 60 failed proofs a minute, or 16 runs already waiting; `Retry-After` says when |
| `503` | The hook's secret cannot be read (tried again at most once a minute), or 16 requests are already open |

## On a coordinator

With a [coordinator](coordinator.md), its `coordinator.toml` takes `[plugins.webhooks]`
too, so one address serves hooks for every worker. The coordinator runs the plugin, which
proves each request and keeps its rate as above, then runs the hook's schedule on the
worker that runs that schedule: the one it is placed on, the one with the project's file
for a workflow's, or the Master's. That worker's history has the run. Like the coordinator's app, it starts once a
first worker links.

```toml
# ~/.config/vendetta/coordinator.toml
[plugins.webhooks]
listen = "127.0.0.1:8788"

[plugins.webhooks.hooks.github-pr]
schedule = "workflow:vendetta/pull-request@shop"
secret = { command = ["cat", "/home/me/.config/vendetta/hooks/github-pr"] }
auth = "github"
body = true
```

A coordinator's hook reads its secret from an environment variable of the coordinator, a
command on its host, or a password manager reference (`{ secret = … }`), which the
Master's worker reads once you confirm it there
([Coordinator](coordinator.md#the-coordinators-config)).
A worker's own hooks keep working, and a schedule another worker runs goes there too.

To publish the coordinator's hooks on the internet, name `webhooks` in the
[Tailscale plugin's](plugins.md#public-paths) `public` on a worker on the coordinator's computer, with its
`coordinator` set: it publishes `/hooks` with Funnel at
`https://NODE.TAILNET.ts.net:8443/hooks/NAME`.

```toml
# ~/.config/vendetta/config.toml, of a worker on the coordinator's computer
[plugins.tailscale]
coordinator = "vendetta-coordinator"
public = ["webhooks"]
```

## Reaching it from outside

Expose the port with [Tailscale Serve](https://tailscale.com/kb/1312/serve), for your own
devices, or [Funnel](https://tailscale.com/kb/1223/funnel), for services on the internet:

```sh
tailscale serve --bg 8787    # https://HOST.TAILNET.ts.net/hooks/NAME, in your tailnet
tailscale funnel --bg 8787   # the same URL, from anywhere
tailscale serve status       # what is exposed; `tailscale serve reset` removes it
```

Only `/hooks/NAME` answers, and only to a request with the hook's secret. Use a signature
(`github` or `hmac`) when the sender supports one: a signature proves the body too, and
the secret never travels.
