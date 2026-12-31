# Secrets

Owner request, 2026-11-18: agents and Vendetta's own config get passwords and tokens from
the owner's password manager, with the owner approving, and values never in a transcript,
screen, log, or Vendetta's state. Proton Pass first; other managers are plugins. The wire
contract is [Secrets](../../protocol.md#secrets).

## Shape

```
agent CLI ─┐                      ┌─ secrets-pass  (plugins/proton-pass, wraps pass-cli)
config ────┼─ worker: policy, ────┼─ secrets-op    (later)
apps ──────┘  grants, approvals,  └─ ...
              audit
```

- A provider plugin serves `secrets-SCHEME` (`status`, `search`, `describe`, `reveal`,
  `save`), callable by the worker alone. It knows nothing of agents or grants.
- The worker holds everything else: which vaults agents see, grants, approval requests,
  the audit, and the owner gate. It names no provider: it finds `secrets-SCHEME` in
  `services {}` from a reference's scheme.
- Clients (the `vendetta secret` CLI, the chooser, messaging for the apps, Telegram and
  Discord) use the worker's `secret_*` methods.

## References

`SCHEME://VAULT/ITEM[/FIELD]`, Proton Pass's own `pass://` form, with the scheme picking
the provider: `pass://Agents/GitHub PAT/password`. FIELD defaults to `password`. Names or
the provider's ids both work; an ambiguous name is refused, never the first match. Agents
use references as `vendetta secret search` prints them. Grants, and allow entries the
owner adds with Always, are kept by the provider's ids, so renaming an item keeps them and
a new item of the same name gets none; config's allow entries name items by name or id.
An allow entry never widens what agents see.

No `[secrets] provider` setting: the scheme already says which, and two managers can run
side by side.

## Config

Wherever a `TokenSource` is accepted (Telegram, Discord, APNs key, webhooks' secrets,
the Claude proxy's git hosts, speech, ntfy):

```toml
[plugins.telegram]
token = { secret = "pass://Vendetta/Telegram bot" }
```

- The plugin's `TokenSource::load` calls `secret_config {reference}` on its own connection
  to the worker (`VENDETTA_CONTROL_SOCKET`). The worker looks for that reference in the
  caller's own `[plugins.NAME]` table on disk, so a plugin reads only what its own table
  names.
- A reference is used only once the owner confirmed the config that names it at that
  path, with `[secrets]` (Policy): `vendetta secret confirm` in a terminal, or Confirm in
  Settings. Until then `secret_config` answers `secrets_pending` and the owner gets an
  alert. Restarts and reloads of a confirmed config read silently. An agent that edits
  `config.toml` to point a plugin at another item only raises an alert. This needs no
  approval card, so phase 1 does without them.
- Provider not up yet: the worker holds the call until `secrets-SCHEME` appears (30 s),
  then `secrets_unavailable`. Locked or signed out: `secrets_locked`/`secrets_signed_out`.
  The plugin treats any of these as today's failed credential command: it fails and the
  supervisor restarts it with backoff. When the provider becomes ready the next start works.
- Caching: the plugin holds the value in memory as it holds a token today. The worker keeps
  none. The provider may hold a value in memory for 5 minutes, to spare `pass-cli` runs at
  startup; never on disk. A changed item reaches a plugin at its next start or config reload.

## Agents

```
vendetta secret search github
vendetta secret request pass://Agents/GitHub PAT --reason "publish v1.2"
vendetta secret exec --env GH_TOKEN=pass://Agents/GitHub PAT -- gh release create v1.2
vendetta secret exec --stdin pass://Agents/npm/token -- npm login --auth-type=legacy
vendetta secret exec --file KUBECONFIG=pass://Agents/k8s/config -- kubectl get pods
printf %s "$NEW" | vendetta secret save --vault Agents --title "Cloudflare deploy" --note "zone:read, expires 2027-01-01"
vendetta secret save --vault Agents --title "CI token" --from -- ./mint-token.sh
vendetta secret grants | revoke ID | status
```

- `request` asks for a grant and prints its state; it never prints a value. No safe way
  exists to hand an agent a value it can read back without the value entering its
  transcript, so there is no `get`.
- `exec` calls `secret_reveal`; the CLI process gets the values from the worker over the
  control socket (same user, in memory), and runs the command with them in its environment
  (`--env`), on its stdin (`--stdin`), or in a 0600 file (`--file`, the variable set to its
  path). Exits with the child's status. A value never appears in argv.
- `--file` writes into `$XDG_RUNTIME_DIR/vendetta/secrets/exec-PID-START/` (tmpfs, 0700,
  this user's, gone at logout or reboot), removed when the child exits. A SIGKILLed CLI
  leaves it: the worker removes each directory whose CLI (pid and start time) is gone, at
  start and every minute. Inside a sandbox the same holds under the container's runtime
  directory, swept by its worker.
- Redaction: the child's stdout and stderr pass through the CLI, which replaces each value
  and its standard and URL-safe base64 with `[secret]`. It is stream-safe: after each read
  the CLI writes everything except a tail that is a prefix of some pattern, holds that tail
  for the next read, and flushes it at EOF; a value split across reads is still caught.
  Output that cannot start a match goes out at once, so only a possible prefix (at most a
  value's length less one byte) is ever held. Cost: one Aho-Corasick pass over the output
  (linear in its bytes, a few patterns per value) and the pipe in place of a TTY, so the
  child sees no terminal. It catches accidents; a value transformed any other way passes.
- `save` reads the value from stdin, or with `--from -- CMD` from that command's stdout,
  which the CLI captures and never prints, so a freshly minted token never passes through
  the agent. `secret_save_check` settles the vault, its state, the title and note, and the
  owner's card first, so CMD runs only for a save that will be taken. A save that fails
  with a value in hand leaves it in the worker's memory, for its caller alone, as long as a
  request lives; `--request ID` saves it. Nothing saves again by itself: a provider that
  did not answer may have saved. A save whose connection failed while its card was open
  stays on that card. The owner may put it in another vault than `--vault` (below). It makes a new item; changing an existing one is not offered (pass-cli has no
  stdin update).
- Waiting: calls wait 90 s for the owner (`--wait`, up to 10 min). Undecided, the CLI
  prints the request id and exits 75; running it again with `--request ID` picks the
  decision up. The worker tells the agent when the owner decides (a one-line prompt
  through `send_message`'s guards, as team notices go), so it need not poll.
- The owner's terminal (owner gate) reads vaults agents see without a card, audited as
  `owner`; any other vault after a card, or with `--any-vault` (audited `any_vault`). Every
  reveal from the owner's terminal alerts the apps: items, vaults, program.
  A non-agent caller that is not the owner (cron, a script) is refused.

### Filling a page

brave-mcp's `type_secret` types a value into the owner's Brave for an agent, which never
sees it (issue #58; the owner's choices, 2026-12-02):

- Who asks: brave-mcp's header helper runs as the agent's child, so it gets a token with
  `vendetta secret caller` (`secret_caller`, agents only) and sends it as the
  `X-Vendetta-Caller` MCP header. The token signs the agent's process key, so it names
  that process alone and ends with it; the tab's `agent` name is never trusted.
- Through the tools gateway (a sandbox's agents, or any target the admin shares brave-mcp
  with), the helper runs once as the admin and names no one, so its `X-Vendetta-Caller`
  is dropped. The target's `vendetta mcp-bridge`, the agent's child, gets the agent's
  token instead (in a sandbox the host signs it, for the agent's sandbox-wrapped key)
  and hands it to the gateway, which has the worker check that it names a live agent
  of that target before the session's calls to a loopback HTTP server carry it. A
  forged token, or one naming another target's agent, is refused, and those calls carry
  none. Only the header crosses; the value goes from the worker to the filler alone.
- Who gets the value: `secret_fill` answers only a process inside a systemd user unit
  `[secrets] fillers` names, with no agent among its ancestors. Adding a filler loosens
  the policy, so it waits for the owner's confirmation.
- The page: its origin must be the host of an item URL, or an https page on the same
  registrable domain (public suffix list), checked before any card; the provider's
  `urls` reads them. The read is `secret_reveal`'s, for the agent the token names: the
  same grants, YOLO, and card, whose command reads `type_secret ORIGIN`. The audit keeps
  `program` `type_secret` and the page's `origin`.
- Fields: `password`, `username` (Proton Pass reads the login's email when the username
  is empty), and `totp`, which Proton Pass answers with the current code, never the seed.

## Grants

| Scope | Who | Ends |
|---|---|---|
| `session` (default) | the requesting conversation | its deletion, revoke, or 7 days |
| `once` | that one call | at the call |
| `project` | every agent of its project | after the chosen time (8 h default, at most 7 days) |
| `always` | an allow entry for the item and the project | when the owner removes it |

Grants are per item and field (a save grant per vault), kept in `secrets/grants.json`
(0600): subject, items by id with titles for display, scope, times. No value. Expired and
deleted conversations' grants are pruned each minute.

- Worker restart: grants are on disk and stay; open requests are memory only and end
  (their CLIs get `secrets_expired` and may ask again), as do saves' held values.
- Rekeying: a session grant follows its conversation the way teams do
  (`crates/agents/src/agents/teams.rs`): kept by process key until the provider names a conversation,
  then moved to it, and carried across resumes. Claude's `/clear` starts a new conversation
  in the same process; it gets no grant, since the owner approved the earlier task.

## Policy

Config `[secrets]` and the apps' settings (`secrets/policy.json`) have one shape and add up:

```toml
[secrets]
yolo = false
agent_vaults = ["pass://Agents"]        # what agents see; "pass://*" for all; none by default
save_vaults = ["pass://Agents"]         # saves there need no approval

[[secrets.allow]]
item = "pass://Agents/GitHub PAT"       # read without asking
projects = ["vendetta"]                 # every project when absent
```

- Visibility: agents search and request only in `agent_vaults`. Outside them, a request is
  refused without a card and answers as not found.
- YOLO: every read and every save an agent asks for is granted at once, audited as `yolo`,
  only in vaults `agent_vaults` names (saves only into those the provider's session
  writes). It widens no visibility and confirms no config reference; `pass://*` plus YOLO
  is everything. Values still go only through `exec`.
- Config's `[secrets]` loosening (YOLO on, a vault or allow entry added), and any new or
  changed `{ secret }` reference, applies only once the owner confirms it
  (`secret_policy_confirm`, an alert and a Confirm button in Settings), as a project file's
  trust does; tightening applies at once. An agent can write `config.toml`; it cannot turn
  YOLO on or point a plugin at an item through it.
- The apps show config's entries read-only, marked "in config", beside their own.

## Approval card

What the owner sees, in the agent's chat (apps), its topic (Telegram, Discord), and on its
chooser card, with an alert:

> **Release** (Claude, vendetta) asks for **GitHub PAT** · password, Agents · Proton Pass
> "publish v1.2"
> `gh release create v1.2`
> [This session] [Once] [Project, 8 h] [Always] [Deny]

A save: "asks to save **Cloudflare deploy** (password) to [Agents ▾]", the vault a picker
of those agents see that the provider's session writes, the agent's chosen first; the
owner's pick goes in `secret_decide {vault}`. The reason and command are the agent's,
shown as plain text and marked as its words; the command is memory only. Decisions are the
owner's: `secret_decide` from the owner's terminal or a plugin whose manifest has the
`approves_secrets` role (app, Telegram, Discord; messaging acting for a paired device);
no other plugin decides. Telegram and Discord show cards unless their table sets
`secret_approvals = false`. An undecided card expires in 10 minutes. One requester has at
most 16 open and all agents of its worker 64 (`requests.rs`); a repeat of an open request waits on its
card, unless a live call does: what the owner gives must not go to the wrong one.

With a coordinator each worker lists the others' open requests too, and passes a decision on to
the worker that asked (`worker::fleet::secret_requests`, `secret_decide`), which keeps the policy,
the grants, the audit, and the limits and joining of cards. A caller is checked where it calls, and
by the worker that asked, which hears who it is (`Passed`): Telegram's approvals off there hold for
every Telegram. A typed answer crosses sealed to that worker's key (`sealed::seal_answer`); a host
another worker made has no such key here, so its asks are answered on it.

### Asks and confirmations

Typed requests (issue #276), shown and decided only by the owner's terminal and the app
plugin (`asks.rs`, `visible`): Telegram and Discord would keep a typed value in chat
history, so they never list them.

- `secret_ask` (agents): a card with the agent's label (80 characters), reason and command
  and a masked field. The owner's `secret_decide {value}` settles it, and the value waits
  in the request's memory for the one call that takes it (`hand_answer`, `handed`), at most
  `ANSWER_KEPT_MS`; Deny, expiry, or that time drops it. It is never in a frame's
  echo, the audit (a Reveal with access `ask` and the label), state, logs, or chat
  history. `secret_fill {ask}` asks the same way for a page, the card naming its origin.
- `secret_confirm` (agents): a card listing `config_pending`'s changes
  (`page::confirm_changes`); its allow confirms that hash as `secret_policy_confirm` does.
  The same pending hash reuses its card; a hash that changed or was confirmed elsewhere
  ends it (`end_stale_confirmations`, from `check_pending`). The hash covers only what
  waits, and `pending.json` keeps what the coordinator, plugins and providers told last,
  so a restart or update leaves the card, its one alert and a denial as they were. With nothing pending it
  answers Granted with no request.

Approvals that stay off the agent's card: synced credentials' "Give to WORKER"
(`credential_approve`, the coordinator's, no agent asks) and turning on a provider
(`proton_pass_on`), a setting.

## Audit

`secrets/audit.jsonl` (0600), the newest 10,000: when, who (agent with its project and
title, plugin and path, owner), what (provider, vault, title, field), how (grant, allow,
yolo, owner, config), the program `exec` ran (file name only, never its arguments), the
agent's reason (at most 200 characters), and the outcome.
Reveals, saves, requests, decisions, expiries, revokes, and policy changes; not searches.
Shown in Settings → Secrets → Activity, the chooser's Secrets page, and `vendetta secret
audit`.

## Surfaces

The Secrets settings are a page the worker publishes as plugin `vendetta` in a `settings`
slot (the one [Plugin UI](../plugin-ui.md) reserves), so iOS, web, and the chooser draw it
as any plugin page: providers and their state; vaults with an "Agents see" switch; YOLO
(asks first); allow entries with remove; grants with Revoke; Activity. Actions refuse a
caller without `owner`. The approval card is new in each client, since it lives in a chat
and Telegram and Discord draw no pages.

## Sandboxes

A sandbox agent's `vendetta secret` talks to its sandbox's worker, which hands every
agent `secret_*` call to the host as a `host_call` and waits the owner's wait plus 40 s;
the owner's methods and `secret_config` never cross, and nothing in a sandbox is the owner.
The host decides for the agent's sandbox-wrapped key, project the sandbox project, as
for a host agent: the card names the sandbox, grants follow the same scopes under that
key, and the owner approves on the host. Values come back over the link into the sandbox,
where the CLI runs the command with them; `--file` writes under the container's runtime
directory, swept by its worker. The sandbox never reaches the provider or vault; it
holds only what was granted, for as long as the command runs.

An answer may find the link down (`handing.rs`). A typed value then stays on its card, no longer
than it would, and an item is not read, or is read again, until a link can take it: nothing holds a
value for a later try. It is audited `sent` before the first try, and `ok`, with a once grant used up, only when the
sandbox says the call has it. A call that went leaves both for `--request`, and its agent is told. When a link ends
as the answer crosses it and the sandbox cannot say whether it came, it counts as used, audited
`secrets_failed`.

`crates/people/src/people/sandboxes/secrets.rs` is both ends: the host names the agent from its own
listing of the sandbox, never the sandbox's word; `crates/people/src/people/secrets/seam.rs` holds the
calls into the core.

## People

- A person can run their own provider plugin on their worker, signed in to their own
  account: they are its owner; it works as above, and wins over the admin's for its scheme.
- What the admin gives comes from the sharing store (docs/dev/plans/sharing.md,
  "Passwords"), read through `sharing::resolve`: `vault:` entries give a whole vault,
  `item:` entries one item, by the provider's ids, to a person, a sandbox project, or
  Everyone. `people::secrets::Given` turns the resolved list into vaults and items.
- Who approves is the owner of the project the agent runs in. On the admin's worker an
  agent in one of the admin's sandbox projects (a person's through a share included)
  sees the admin's `agent_vaults` plus what `project:NAME` resolves to, and the admin
  decides on the host. In a person's own project, or for them, their worker decides.
- A person's worker with no plugin for a scheme uses the admin's provider over their link
  (`admin_secret_status/search/describe/reveal/save`), naming the asking agent's
  sandbox project (`project`, its sandbox), so the admin answers for
  `project:PERSON/NAME`, else for `person:PERSON`: those vaults, an item's vault showing
  that item alone, never the admin's account name. Its `secret_status` lists the
  provider as plugin `admin`; a local plugin for the scheme wins. The admin answers only
  from a provider it trusts itself. The person's own worker keeps the policy, cards,
  grants, and audit; what the admin gives, their agents see without a switch. Saves go
  only into a vault given whole, each after a card: their `save_vaults` and YOLO never
  save into the admin's.
- The admin's worker audits each reveal and save with the person's name (`person`) and their agent
  as their worker described it, and passes the provider `Shared with NAME: REASON`. The
  admin's provider session never leaves the admin; a value crosses only in the answer.
- Files: `crates/people/src/people/secrets/` (`admin.rs`, `person.rs`, `seam.rs`, `given_of` in `mod.rs`),
  `crates/secrets/src/sight.rs` (what a caller sees, and who asks a provider; `Given`).

## Proton Pass plugin

`plugins/proton-pass` (scheme `pass`) runs `pass-cli` with its own session directory and
a PAT read from the GNOME keyring (on macOS, the login keychain), as `pass-cli-agent`
does: keyring backend (over D-Bus on Linux), `info` before work, never another backend,
a logout, or a login of its own; a locked keyring is `locked`, a rejected PAT
`signed_out`. `PROTON_PASS_AGENT_REASON` carries the request's reason. Output is parsed
in memory; errors are mapped to codes, never passed on. Values pass through pipes only,
and none is kept past its call. `status` lists shares with role (Editor and above are
`writable`). `search` matches titles alone: pass-cli lists no usernames or URLs without
reading every value. `describe` reads no value; a missing field is `secrets_no_field` at
`reveal`, so Proton Pass logs only real reads.

## Decisions

The owner's, 2026-11-18:

- Only plugins with the `approves_secrets` manifest role (app, Telegram, Discord) call
  `secret_requests`, `secret_decide`, and the other owner-or-plugin methods.
- Telegram and Discord approve, each switchable (`secret_approvals`, on by default).
- Session grants end after 7 days at most.
- The audit keeps the agent's reason (200 characters), never a command's arguments.
- After phase 2 the `proton-pass` skill points agents at `vendetta secret`; revoking the
  shared agent PAT is the owner's step.
- People approve their own agents on vaults the admin shares; the admin gets audit
  entries and can unshare at any time.
- Updating an existing item: later. `--tty`: later, only if needed.
- Filling pages (2026-12-02): the caller by a signed token from the agent's own header
  helper; the value only to a confirmed filler unit.
- The owner's terminal: no card in vaults agents see; elsewhere a card or `--any-vault`;
  every reveal alerts the apps (replaces the first answer, after review finding 5).
- Telegram and Discord call requests, decide, grants, and revoke; policy set and confirm
  are the app plugin's and the terminal's.

## Threat model

- Approval is the boundary. Once a command has a value, a determined agent can leak it
  (`exec -- sh -c 'echo $T | rev'`); redaction catches accidents only. Scopes and the
  audit limit and show what was given.
- Same-user processes are not a boundary (protocol, "Who may call"): an agent could edit
  `secrets/*.json` or run `pass-cli` itself. This design keeps values out of Vendetta's
  interfaces and state, as trust and the owner gate do.
- Nothing in Vendetta's state holds a value; values travel only in a call's answer.

## Phases

1. **Core, plugin, config**: provider contract, `plugins/proton-pass`, the worker's store
   (grants, audit, policy, requests), `secret_config`, `TokenSource::Secret`, the
   `approves_secrets` role, `vendetta secret
   status/search/requests/decide/grants/revoke/audit/confirm`. Approvals from the owner's
   terminal only. Config references are confirmed with the config, so no card is needed yet.
2. **Agents**: `request`, `exec`, `save`, decision notices; cards in the chooser and
   messaging (app plugin frames, Telegram and Discord buttons); the `vendetta` skill, and
   the `proton-pass` skill pointing agents at `vendetta secret`. Revoking the shared agent
   PAT agents use today is the owner's step afterwards; no agent does it.
3. **Settings**: the Secrets page in the `settings` slot; iOS first (the reference), then
   web, then the chooser.
4. **Sandboxes and people**: `host_call` forwarding, `admin_secret_*`, the sharing store's vaults and items.

## Files

`crates/secrets/src/`: `lib.rs` (the methods' work, upkeep, hooks), `store.rs` (files),
`policy.rs` (config, confirmation, visibility), `requests.rs` (approval requests in memory),
`methods.rs` (who may call each method), `asks.rs` (asks and confirmations), `page.rs` (the Secrets page), `cli.rs` and `ask_cli.rs` (`vendetta secret`);
`crates/people/src/secrets/` (the worker's `Secrets`, and `providers.rs`, routing to `secrets-SCHEME`); `TokenSource::Secret` in
`crates/credentials/src/worker.rs`; `plugins/proton-pass`. Contract: `crates/protocol/src/secrets.rs`,
`crates/credentials/src/secret_ref.rs`.
