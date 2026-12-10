# People and sharing

Owner request, 2026-11-22: sharing is confusing; make it straightforward. Three concepts:
a **person** (one address and a pairing code), a **project** (whoever made it owns it; it
runs in a sandbox; shared whole, either way), and **sharing** (one list: Claude, Git,
Voice, Skills, MCP servers, Passwords). The design page (`2026-11-22-sharing-redesign`)
holds the screens; this is the contract the core, passwords, web, iOS, and chooser/docs
work builds against. The wire is [People and sharing](../../protocol.md#people-and-sharing).

## The sharing store

`sharing.json` (0600) in the admin's state directory, beside its own `sharing.lock`,
written only by `crates/people/src/people/sharing/store.rs`: from the admin's worker (`sharing_set`) and
from the `vendetta people` steps (`add`'s defaults, `remove`'s forget). A change takes the
lock (waits at most 3 s, else `sharing_busy`), reads, applies, and writes through a
temporary and rename. Readers read the file, cached by mtime and size, never the lock; the
worker checks it every 2 s and publishes `sharing` when it changed, whoever wrote it. Not
`instances.json`: an update holds that lock for minutes. Removing a person removes their
`person:` and `project:PERSON/…` entries; removing a sandbox project, its `project:`
entries. A project share ending changes nothing in the store.

```json
{"entries": [
  {"to": "everyone", "what": "skill:writing-plans"},
  {"to": "person:ana", "what": "claude"},
  {"to": "project:vendetta", "what": "mcp:gateway"},
  {"to": "project:ana/pinebox", "what": "mcp:gateway"},
  {"to": "person:ana", "what": "vault:pass://k9Hq2"},
  {"to": "person:ana", "what": "item:pass://k9Hq2/Zx81"}
]}
```

An entry grants; nothing takes away. At most 4,096 entries; a duplicate is one entry.

**`to`**

| Target | Means |
|---|---|
| `everyone` | Every person, those added later too, and every sandbox project, the admin's included. |
| `person:NAME` | Every sandbox project NAME made, their Master's included, and their worker (Voice). NAME is in `instances.json`. |
| `project:NAME` | The admin's sandbox project NAME (`[sandboxes.projects]`, `valid_sandbox_name`). |
| `project:PERSON/NAME` | PERSON's sandbox project NAME, as their link lists it. Never their Chats (`sharing_chats`). |

A project is its sandbox's name: the admin's `NAME`, a person's `PERSON/NAME`, the same
pair the proxies' target ids carry (`sandbox:NAME`, `instance:PERSON/sandbox:NAME`).
A host project is no target (`not_sandbox`).

**`what`**

| Kind | On | Means |
|---|---|---|
| `claude` | everyone, person, a person's project | The admin's Claude login, through the Claude proxy. `claude@own` / `claude@coordinator`: from that source (also on `host` and the admin's projects, which always have Claude); one Claude entry per target. |
| `codex`, `agy` | everyone, person, any project | The admin's Codex and Antigravity logins, through the Claude proxy, from the target's Claude source; never implied by `claude`. `host` always has them. |
| `git` | everyone, person, a person's project | The admin's git login for `[plugins.git-proxy.hosts]`. |
| `voice` | everyone, person | Transcription and reading aloud for that person's apps, through the admin's worker (every service method that declares `people`). |
| `skill:NAME` | any | One of the admin's skills, as the Claude proxy reports it. |
| `mcp:NAME` | any | One of the admin's MCP servers; it runs on the admin's side, as the admin. |
| `vault:SCHEME://VAULT_ID` | any | A whole vault, by the provider's id. |
| `item:SCHEME://VAULT_ID/ITEM_ID` | any | One item, every field, by the provider's ids. |

The admin's own projects always have the admin's Claude and Git: `claude` and `git` on
`project:NAME` are refused (`sharing_not_here`), as is `voice` on any project (a project
has no apps). `sharing_set` takes names for vaults and items and stores ids, so renaming
keeps them; a name matching two is `secrets_ambiguous`. `SCHEME://*` is refused.

**A new person** gets `person:NAME` entries for `claude`, `git`, and `voice`, written in
`people add`'s `record` step, before their worker or Master's sandbox starts. Their own Master is a person setting
(`instances.json` `master`, as today), not an entry.

## The resolver

`sharing::resolve(target) -> Vec<Resolved>` in the admin's worker: for a sandbox,
Everyone's entries, then its owner person's (a person's project), then the project's own;
for a person (Voice, their People screen), Everyone's and theirs. A project's list never
holds `voice`. Lists are ordered by kind (Claude, Git, Voice, skills, servers, vaults,
items), then title. Each item keeps every
source it came from, in that order: `{what, sources: ["everyone"|"person"|"project"]}`.
An item the admin no longer has (a skill gone from the proxy's report past its grace, a
vault the provider no longer lists) resolves with `state: "gone"` and serves nothing; the
store keeps it until the admin turns it off or the carry-over prunes (no automatic prune:
a provider that is locked lists no vaults).

Who reads it, and what it replaces:

| Reader | Uses | Replaces |
|---|---|---|
| Claude proxy targets (`proxy_targets`) | `claude` per target; `shared: {skills, mcp}` per target, clashes removed as today | `instances.json` `claude`; `shared-items.json` (person, `everyone`, `_sandboxes`) |
| Git proxy targets (`git_targets`) | `git` per target | `instances.json` `git` |
| Services for people (`admin_service_call`) | `voice` per person | `instances.json` `services` and the person's `shared.json` |
| Secrets (`admin_secret_*`, host calls from the admin's sandboxes) | `vault:` and `item:` per target | `--secret-vaults`, `--secret-save-vaults`, `secrets/people.json` |

Removed outright: the `Mode`/`Capability` flags in `instances.json` (`claude`, `git`,
`services`, `applied`); `shared.json` in a person's state; `shared-items.json`;
`--claude-login`, `--git`, `--services`, `--secret-vaults`, `--secret-save-vaults`;
`share_items`, `share_picker`, `instance_share_item`, `instance_reload`, `capabilities`,
`instances`, `instance_*`; the worker's `connections` pages for people (`people-NAME`, the
"Takes from you" switches, the `given` provider nodes on a person's worker); the Claude
proxy's `people` slot pages (`share-NAME`); the Settings → Sharing screen on web and iOS.

### Claude and git per sandbox

Every person's sandbox gets both target folders mounted, always: `proxy_target` makes
them whatever is shared. The proxies serve a socket in a folder only while the resolver
says so for that target, so Git and Claude switch at once. A sandbox's environment picks
the proxy or the sandbox's own Claude login when its sandbox is made (`own_claude`): on
a person's side `proxy_target {sandbox}` answers `claude_login: bool` from the resolver,
asked at each create and recreate (`own_claude` is its negation). Turning Claude on or off for a running sandbox applies when it
is next recreated; the resolved item carries `restart: ["PROJECT", …]`, the running
sandboxes it waits for, and the apps say "Applies when PROJECT restarts".

### Voice

A person's worker always asks the admin (`admin_services`, every 10 s as now); the admin
answers only people the resolver gives `voice`, else `service_refused`, which their side
treats as none. No restart; no `shared.json`.

### Skills and MCP servers, and reload

The Claude proxy keeps its folder per target as today, from `shared` in `proxy_targets`.
After a change to a target's resolved `mcp` set, the admin's worker reloads on its own:
for each person whose targets changed, `reload_sessions` over their link; for the
admin's sandboxes, `shared_reload::request` (on `shared-reload-machines`'s fix, which arms
a request that comes before the sandbox's pass). Each chat reloads once idle and gets its
note; no button, no `--reload`. A change of skills alone needs none (idle sessions run
`/reload-plugins` on their own, as now). An unreachable person reloads when their link
comes back: the admin keeps `pending_reload` per person in memory and asks at the next
link, once.

## Passwords

What a `vault:` or `item:` entry gives a sandbox's agents, in policy terms:

- **Visible**: the vault (every item in it) or the item is in the agents' visible set,
  as `agent_vaults` makes a vault visible to the admin's own agents. `secret_search` and
  `secret_status` show it; nothing else of the admin's vaults.
- **Read**: every read is a `secret_request` that the approver decides, with the scopes of
  [Secrets](../../protocol.md#secrets) (`session`, `once`, `project`, `always`). YOLO and
  allow entries are the approver's own.
- **Save**: into a shared vault only (never an item), when the provider's session writes
  it, each save a card the approver decides (bounds: 1 to 8 fields, 16 KiB each). No
  `save_vaults` for people or projects: nothing saves without a card.

**Who approves**: the owner of the project the agent runs in. In a person's own project
(their Master's included), that person, on their worker, through `admin_secret_*` over
their link. In the admin's project, whoever started the agent (a person through a share
included), the admin, on the admin's worker, through the sandbox's `host_call`. The admin
audits every read and save of what they share, with `person` and `project`.

Visibility for an agent in a person's project: their own provider's vaults (theirs, as
any owner's), plus the admin's resolved `vault:`/`item:` for `project:PERSON/NAME`. In
the admin's project: the admin's `agent_vaults`, plus the resolved entries for
`project:NAME` (Everyone's included).

## Address

Each person's address state, from the Tailscale plugin's target `instance:NAME` and their
endpoint:

| `state` | When | Shown |
|---|---|---|
| `live` | the name answers, or no Tailscale plugin and their endpoint is up | `url`: the name's address, else their `public_url` |
| `fix` | served but `waiting`, or `unavailable` | `url`: the name's address (the one it will be); `fix` steps |
| `offline` | their endpoint is down, or their worker stopped | `url` as `live` would show |

One address is shown, never the port address. The port address is in `connect`'s answer
only, as `fallback_url`, while the state is `fix`.

`fix`: `{title, steps: [{label, detail?, url?, copy?}], note?}`, worded by the worker from
the Tailscale report:

```json
{"title": "Fix Boris's address",
 "steps": [
  {"label": "Define the service in Tailscale", "detail": "Opens the admin console with the name filled in", "url": "https://login.tailscale.com/admin/services/new?name=vendetta-boris"},
  {"label": "Approve this computer as its host", "url": "https://login.tailscale.com/admin/services"},
  {"label": "Or approve every name at once", "detail": "Copies a policy snippet", "copy": "{\"autoApprovers\": …}"}],
 "note": "Boris can use host.example.ts.net:8745 until then; Connect a device shows it."}
```

`unavailable` gives one step, its error as `detail`, no url. The apps draw `fix` as a
list, never numbered.

## App methods

All are the admin's worker's. Callers: owner callers (the apps through the app plugin, the
chooser, the owner's terminal) may call every one. The admin's host agents may:

- read everything: `people_overview`, `sharing_sources`, `sharing_search`, `shares`, `jobs`;
- run `vendetta people` (`people_add`, `people_connect`, `people_rename`, `people_master`,
  `people_update`, `people_remove_plan`, `people_remove`), as today's `instance` rule allows;
- share and unshare projects (`share`, `unshare`, `leave_share`);
- `sharing_set` for `skill:` only.

`sharing_set` for `claude`, `git`, `voice`, `mcp:`, `vault:`, and `item:` is the owner's
(`owner_only` for an agent): each acts with the owner's credentials (their Claude login,
git login, voice service, a server running as them, their password manager), which is what
the old rule, only the owner changes what people take, meant. A sandbox's agents get
`sandbox_unsupported`. On a person's worker, `people_overview` and
`share`/`unshare`/`leave_share` work (their own view and projects); the rest answer
`admin_only`. Errors start with a code and `: ` as elsewhere.

### `people_overview {}`

One read for People, a person, and each project screen.

```json
{"me": {"name": "georgi", "display_name": "Georgi", "admin": true,
        "line": "3 projects · 1 shared with Ana",
        "projects": [
          {"name": "vendetta", "sandbox": true, "state": "running",
           "shared_with": [{"person": "ana", "display_name": "Ana", "share": "s-vendetta-ana"}]},
          {"name": "xdealer", "sandbox": true, "state": "stopped", "shared_with": []},
          {"name": "dotfiles", "sandbox": false, "folder": "~/projects/dotfiles", "shared_with": []}]},
 "everyone": {"sharing": [ITEM, …], "line": "writing-plans"},
 "people": [PERSON, …],
 "projects": {"vendetta": [ITEM, …], "xdealer": [ITEM, …]},
 "available": {"claude": true, "git": true, "voice": true, "skills": true, "passwords": true},
 "jobs": [JOB, …]}
```

PERSON:

```json
{"name": "ana", "display_name": "Ana",
 "status": "online",
 "setup": null,
 "outdated": false,
 "master": true,
 "master_off_confirm": "Their Master stops and goes from their chats. …",
 "address": {"state": "live", "url": "https://vendetta-ana.example.ts.net/"},
 "fix": null,
 "account": "GitHub ana-k",
 "line": "Claude · Git · Voice · 3 more · 2 projects",
 "projects": [
   {"name": "pinebox", "owner": "ana", "shared_with_me": true, "share": "r-ana-pinebox", "state": "running"},
   {"name": "groceries", "owner": "ana", "shared_with_me": false, "state": "stopped"},
   {"name": "vendetta", "owner": "me", "share": "s-vendetta-ana", "state": "running"}],
 "project_sharing": {"pinebox": [ITEM, …], "groceries": [ITEM, …]},
 "sharing": [ITEM, …]}
```

- `status`: `online` (linked), `offline` (workers stopped or unreachable), `setting_up`
  (an add job runs or failed: `setup` is that job's `{job, step, state, error?}`), or
  `removing`.
- `outdated`: their worker runs another build than the admin's (`peer_hello` gains
  `build`, a hash of the running executable); Update shows only then.
- `master`: "Their own Master", the person setting; `master_off_confirm` the text the
  apps ask before turning it off (today's `confirm_off`).
- `account`: their own providers' connected accounts in one line ("GitHub ana-k"), `null`
  when none is connected. Never "not connected".
- `line`: what People prints under the name: the first three titles of `sharing` (in
  its order), `N more` for the rest, then `N project(s)` they own when any (the Master's
  never counted), joined by " · ".
- `projects`: theirs (`owner` their name; `shared_with_me` and `share`, the received
  share's id, when shared with the admin), then the admin's shared with them
  (`owner: "me"`, `share` the given share's id). Their Master's
  project is never listed. `state` as `list_sandboxes`, or `absent`.
- `project_sharing`: each of their projects' resolved list.
- `sharing`: the resolved person list (Everyone and theirs).

ITEM, one resolved entry:

```json
{"what": "skill:humanizer", "kind": "skill", "title": "humanizer",
 "detail": "Remove signs of AI writing", "sources": ["person"], "here": true,
 "state": "ok", "restart": []}
```

- `kind`: `claude`, `codex`, `agy`, `git`, `voice`, `skill`, `mcp`, `vault`, `item`.
- `title`: Claude, Git, Voice; a skill's or server's name; a vault's name; an item's title.
  `detail`: the skill's description, "Acts as you" for a server, a vault's "12 items", an
  item's vault name; Claude "Your login, through you", Git the served hosts, Voice
  "Transcription and reading aloud".
- `sources`: where it comes from (`everyone`, `person`, `project`), widest first. `here`:
  set on the target this list belongs to, so its switch turns it off; an item that is not
  `here` is dimmed ("From Everyone", "From Ana").
- `state`: `ok`, `own` (their sandbox has its own of that name, which wins; `detail` says
  where), `unavailable` (the admin's side has none now: no Claude proxy report, a server
  that would not start, a locked provider), or `gone`.
- `restart`: Claude's running sandboxes that take it at their next recreate. Known gap: what
  each sandbox was given at create is kept in memory, so after the admin's worker restarts
  `restart` stays empty until that sandbox asks `proxy_target` again.

`projects`: each of the admin's sandbox projects' resolved list. `everyone.line` and
`me.line` ("3 projects · 1 shared with Ana") follow the same rules. `me.projects`: every project of the admin's,
sandboxes first; a host project carries `folder`, which "Move into a sandbox" passes to
`sandbox_project_create {from: {existing}}`; the Master's is never listed. `available` says which rows a
Sharing list shows at all (no Claude proxy, no row). JOB as `jobs` gives it.

### Writes

| Method | Args | Result |
|---|---|---|
| `sharing_set` | `{to, what, on}`; `to` and `what` as the store; for a vault or item `what` may name it by name (`vault:pass://Team`, `item:pass://Team/GitHub PAT`) | `{entry: {to, what}, on, reloads: [{name, sessions}]}`. At once, no job. Refuses `sharing_not_here`, `sharing_chats`, `sharing_unknown` (no such person, project, skill, server, vault, or item), `sharing_busy`, `secrets_ambiguous`, `not_sandbox`. Turning on what the admin has not got (`state` not `ok`) is `sharing_unknown`; turning anything off always works. |
| `people_add` | `{name, display_name?}` | A job (`people_add`): today's `instance add` steps, then the defaults. Done once their worker links; `result: {name, connect}`, `connect` as `people_connect`, or `null` when it did not link in time. `exists`, invalid names refused. |
| `people_connect` | `{name}` | `{url, code, qr, expires_ms, invite, fallback_url?}`: `url` the one address, `code` a new pairing code made by their worker, `qr` the text the QR encodes (`url` with the code), `invite` the text Copy invite copies ("Open URL and enter CODE."), `fallback_url` only in `fix`. |
| `people_rename` | `{name, display_name}` | `{name, display_name}`. |
| `people_master` | `{name, on}` | A job (`people_update`). Off asks first in the apps: the text is `master_off_confirm` in the overview's person. |
| `people_update` | `{name?}` | A job: restarts them on the admin's install (Update). |
| `people_remove_plan` | `{name}` | `{plan, lines}` as `instance_remove_plan`. |
| `people_remove` | `{plan}` | A job, only while the plan is unchanged; ends their entries in the store. |
| `share` | `{project, person}` | As now (sandbox projects; refuses the Master's). On a person's worker: their own projects. |
| `unshare` | `{id}` | As now. |
| `leave_share` | `{id}` | As now. |

Job kinds rename: `instance_add` → `people_add`, `instance_update` → `people_update`,
`instance_remove` → `people_remove`; a job's `instance` field and the sandbox project
methods' `instance` argument become `person`; `jobs {}` otherwise unchanged.

### Pickers' sources

| Method | Args | Result |
|---|---|---|
| `sharing_sources` | `{kind: "skill"\|"mcp"\|"vault", to}` | `{plugin: "running"\|"unavailable", items: [{what, title, detail, state, reason?, on, sources}]}`: every skill (or server, or vault) the admin has, `on` when resolved for `to`, `sources` where from. `state` `ok`, `refused` (with `reason`, the Claude proxy's words), `failed`, `own` (that target has its own of the name; `detail` says where). Vaults: `detail` "12 items", `state` `ok` or `locked`. |
| `sharing_search` | `{query, to, limit?}` | `{items: [{what, title, detail, on}]}`: items of the admin's provider by title, at most 50 (`limit`, default 20). `what` is `item:SCHEME://VAULT_ID/ITEM_ID`; `detail` the vault's name. Never a value. |

Search is the apps' only way to find a single item; a picker shows the items already
shared from the overview.

### Events

`sharing`: the store or anything a resolved list shows changed (the proxy's report, a
vault list, a clash, a sandbox starting); reread `people_overview`. `people`, `shares`,
and `jobs` stay and also mean reread it. The app plugin passes `sharing` to devices as it
passes `people`.

### On the app wire

The app plugin (`plugins/app/src/app_server/sharing.rs`, types in `crates/app-wire`, which
generate `web/src/kit/wire.ts` and `Wire.swift`) maps requests to these methods:

| Request kind | Action | Method |
|---|---|---|
| `people` | `list` (every device) | `people` (unchanged: whom a share names) |
| `people` | `overview` (every device) | `people_overview` |
| `people` | `add`, `connect`, `rename`, `master`, `update`, `remove_plan`, `remove` | `people_*` (admin devices) |
| `sharing` (new) | `set`, `sources`, `search` | `sharing_set`, `sharing_sources`, `sharing_search` (admin devices) |
| `projects` | as now, `args.person` for another person's | `sandbox_project_*`, `sandbox_*` |
| `shares` | `list`, `share`, `unshare`, `leave` | as now |
| `jobs` | `list` | `jobs` |

Gone: `people` `instances` and `pair`. The plugin pushes `{type: "people_overview",
value}` after a worker `sharing`, `people`, `shares`, `jobs`, or `sandboxes` event (an
identical value is not resent), and every 60 s as `people` and `shares` are now; a device
asks `people {action: "overview"}` when it connects. `people`, `shares`, and `jobs`
frames stay.

## On a person's worker

`people_overview` there: `me` (their own projects, each with `shared_with`), `admin`
`{name, display_name, sharing: [ITEM], project_sharing: {PROJECT: [ITEM]}}` (what the
admin gives them, read over the link with `sharing_for {}`, read-only, nothing `here`),
and `people` (`{name, display_name, status, projects}`: the admin and everyone else, with
the projects shared each way); no `everyone`, `address`, `fix`, `available`, or `jobs`.
Their apps show it as the admin's row on People ("From Georgi"), never a switch. Link method
`sharing_for {}` (to people, from the admin): their resolved person list and each of
their projects', titles and states only.

## CLI

`vendetta instance` goes. `vendetta people` and `vendetta share` call the methods above.

```sh
vendetta people list [--json]                 # people_overview, one block per person
vendetta people add NAME [--display-name TEXT] [--port N] [--tailnet-host HOST] [--dry-run]
vendetta people connect NAME                  # address, code, QR in the terminal, invite
vendetta people rename NAME DISPLAY
vendetta people update [NAME] [--master on|off] [--dry-run]
vendetta people remove NAME [--keep-state] [--confirm NAME] [--plan] [--expect PLAN] [--dry-run]

vendetta share TARGET                         # its resolved list, with sources
vendetta share TARGET [--claude] [--git] [--voice] [--skill N]… [--mcp N]… \
                      [--vault REF]… [--item REF]… [--off]
vendetta share PROJECT --with PERSON [--off]  # share a project with a person, or stop
vendetta share PERSON/PROJECT --leave         # leave a project shared with you
vendetta share --list                         # shares given and received, as JSON
```

TARGET is `everyone`, a person, the admin's project, or `PERSON/PROJECT`; a word naming
both a person and a project of the admin's is refused (`sharing_ambiguous: say
person:NAME or project:NAME`), and those prefixed forms always work. Each item flag is one
`sharing_set`; they run in order and stop at the first refusal, printing what was done.
`--vault` and `--item` take `SCHEME://VAULT` and `SCHEME://VAULT/ITEM` by name or id.
`--with` takes no item flags. `people add`, `update`, and `remove` run `instance`'s steps
in the terminal's process, unchanged (`--dry-run`, checks, reruns finish), as the worker's
jobs run them; `connect`, `rename`, and `list` call the worker. `vendetta share` on a person's worker:
`PROJECT --with`, `--leave`, `--list`, and `TARGET` alone (what the admin gives).

## Chooser

Read-only, from `people_overview`: a People list (Everyone, then each person: status dot,
name, `line`; a `fix` person shows "Address not live yet"), and a person's or project's
resolved list with sources. No switches. One hint: "Change sharing in the app", with the
admin's web URL. `apps/tui` reads it through the worker socket only.

## Carry-over

Once, at deploy, a throwaway script (not in the repo) writes `sharing.json` from today's
state and removes the old files. Run with the worker stopped.

| Today | Becomes |
|---|---|
| `instances.json` person with `claude: proxy` (or absent) | `person:NAME claude` |
| `git: proxy` | `person:NAME git` |
| `services: proxy` | `person:NAME voice` |
| `master` | stays in `instances.json` |
| `shared-items.json` `people.NAME.skills[i]` / `.mcp[i]` | `person:NAME skill:i` / `mcp:i` |
| `everyone.skills` / `.mcp` | `everyone skill:` / `mcp:` (now also on the admin's projects) |
| `sandboxes.skills` / `.mcp` (`_sandboxes`) | `project:P skill:` / `mcp:` for each of the admin's sandbox projects now |
| `secrets/people.json` `NAME: [{vault}]` | `person:NAME vault:SCHEME://ID` (names resolved to ids by `pass-cli`; `*` expanded to each vault now); `save` dropped |

Then remove `shared-items.json`, `secrets/people.json`, each `people/NAME/state/shared.json`,
and the `claude`, `git`, `services`, `applied` keys of `instances.json`; start the worker;
`vendetta people update` restarts people on the new build.

## Work split

Each member works on its own branch from `sharing-redesign-plan`, files as below; anything
else is asked of its owner.

| Member | Branch | Owns |
|---|---|---|
| Core | `sharing-core` | `crates/people/src/people/sharing/` (new: `store.rs`, `resolve.rs`, `overview.rs`, `address.rs`, `cli.rs`), `crates/people/src/people/instances/` (→ `crates/people/src/people/people/`, the CLI `people`), `crates/people/src/people/admin/`, `crates/people/src/people/capabilities.rs` (removed), `crates/people/src/people/connections.rs` (people pages removed), `crates/people/src/people/shared_services.rs`, `crates/people/src/people/peers/{cli,route,serve,link}.rs`, `crates/people/src/claude_proxy.rs`, `crates/people/src/claude_proxy.rs{shared_tools,shared_reload}.rs`, `crates/people/src/git_proxy.rs`, `crates/people/src/proxies.rs`, `crates/people/src/people/tailnet.rs`, `crates/people/src/people/sandboxes/{cli,mod,runtime}.rs` (own_claude per sandbox), `plugins/claude-proxy/src/people.rs` (removed), `plugins/app/src/app_server/sharing.rs` (request mapping, `people_overview` frames), `crates/app-wire` and the files it generates (`web/src/kit/wire.ts`, `ios/Packages/VendettaKit/Sources/VendettaKit/Wire.swift`), `crates/protocol` (event `Sharing`), `fixtures/kit/people_overview.json` (changes by agreement with web and iOS), `docs/app-protocol.md` (People), `docs/protocol.md`, `docs/dev/people.md`; tests below. |
| Passwords | `sharing-passwords` | `crates/people/src/people/secrets/`, `crates/people/src/people/sandboxes/secrets.rs`, `crates/secrets/` and `crates/people/src/secrets/` (visibility and approver per target), `docs/secrets.md`, `docs/dev/plans/secrets.md`, `tests/secrets_people.py`, `tests/secrets_sandboxes.py`. Reads the store through `sharing::resolve` (core's), never the file. |
| Web | `sharing-web` | `web/src/ui/People*.tsx` (new), `web/src/ui/Sidebar.tsx` (People next to the layout toggle in `.sidebar__nav`, and the phone `Dock`), `web/src/ui/Sharing.tsx`, `Settings.tsx` (its People and Sharing rows go), `Connections.tsx` (`PeoplePickerLink` and the `people` slot go), `web/src/model/slices/sharing.ts`, `web/src/kit/sharing.ts`, `web/src/model/store.ts` routes (`#/people`, `#/people/NAME`, `#/project/NAME/sharing`; `#/sharing` goes), `web/mock/sharing.ts`, `web/e2e/{people,sharing,shared-tools,providers,qa-ui}.spec.ts`, `web/e2e/impact.jsonl`. |
| iOS | `sharing-ios` | `ios/App/Sources/Views/{PeopleViews,SharingViews,SettingsView,ProviderViews}.swift` (`peoplePages` goes), new `ios/App/Sources/Views/People/`, `ios/App/Sources/Model/{SharingModel,MockSharing,AppModel}.swift` (routes), `ios/Packages/VendettaKit/Sources/VendettaKit/Sharing.swift` (`SharingRequest` cases), `VendettaKitTests/{SharingTests,PeopleFixturesTests}.swift`, isim checks. |
| Chooser, docs | `sharing-docs` | `apps/tui` (people list), `docs/instances.md` → `docs/people.md` (and links to it), `docs/sandboxes.md`, `docs/voice.md`, `docs/plugins.md`, README, `integrations/skills/vendetta` (`vendetta share`, `vendetta people`), the carry-over script (in `~/projects/vendetta-wt/`, never the repo). |

Order: web and iOS start at once on the fixture below, with hand-written types until the
core's first commit, which lands `crates/app-wire`'s types, their generated files, and the
app plugin's mapping (answering `people_overview` from the store, the rest stubbed); web
and iOS rebase on it. Then the core does the resolver behind the proxies, reload, and the
removals. The core takes `shared-reload-machines` by rebasing on main once the owner merges it there.
Passwords lands its transport now and switches to
`sharing::resolve` once the core's store is on `sharing-core` (rebase on it then). The
chooser waits for `people_overview` from the core. Merge order into
`sharing-redesign-plan`: core, passwords, web, iOS, chooser/docs; one deploy, after the
carry-over, a live check on a throwaway person first.

## Tests

Existing, changed:

- `tests/people.py` (helper): `vendetta people add` instead of `instance add`.
- `tests/instances.py` → `tests/people_cli.py`: every `vendetta people` command, failing
  steps and reruns, as now; `people add` writes the three defaults.
- `tests/sharing.py`: plus `sharing_set` on each target and kind, `people_overview`'s
  shape against the fixture's keys, a project shared with a person resolving to the
  project's list, the Master's project refused.
- `tests/sandboxes.py --runtime podman --people`: Claude and Git per project (a person's
  project with Claude while the person has none, and none from a person's list taken away),
  the target folders always mounted.
- `tests/shared_tools.py`, `tests/claude_shared.py`: picks from the store; Everyone reaching
  the admin's sandboxes; auto reload after `sharing_set mcp:` with no `instance_reload`.
- `tests/voice_people.py`: Voice from the store, off refuses at once, no restart.
- `tests/providers.py`: no `given` nodes on a person's worker.
- `tests/app_jobs.py`, `tests/sharing_app.py`: job kinds renamed, `sharing` event passed on.

New (map entries in `tests/map.toml`, People section):

```toml
[[test]]
run = "python3 tests/sharing_store.py"
paths = ["crates/people/src/people/sharing/**", "crates/people/src/people/sharing/reported.rs", "crates/people/src/git_proxy.rs", "crates/people/src/people/shared_services.rs", "tests/sharing_store.py"]
before = ["itest"]

[[test]]
run = "python3 tests/people_overview.py"
paths = ["crates/people/src/people/sharing/**", "crates/people/src/people/peers/**", "crates/people/src/people/tailnet.rs", "tests/people_overview.py"]
before = ["itest"]

[[test]]
run = "python3 tests/secrets_sandboxes.py"
paths = ["crates/people/src/people/sandboxes/secrets.rs", "crates/people/src/people/secrets/**", "crates/people/src/secrets/**", "crates/secrets/**", "tests/secrets_sandboxes.py"]
before = ["itest", "sandbox"]
needs = "Docker or Podman"
```

- `sharing_store.py`: an owned worker with a stand-in Claude proxy report and a stand-in
  people link: store writes, refusals, the resolver per target, lock contention, the
  carry-over's output shape read back.
- `people_overview.py`: the overview's every field for a live, a `fix`, and an offline
  person (stand-in Tailscale report), `connect`'s answer, `outdated`.
- Web: `web/e2e/people.spec.ts` (People list, Everyone, a person, Connect, Fix sheet, add
  flow), `web/e2e/sharing.spec.ts` (switches, skill/MCP/password pickers, project screens,
  share and leave), desktop and narrow, in `impact.jsonl`.
- iOS: `PeopleScreensTests` on isim against the same fixture.
- Unit tests in each new module: the store's bounds and refusals, the resolver's sources,
  address states from Tailscale reports, `line`.

## Mock fixture

`fixtures/kit/people_overview.json`, which the web mock (`web/mock/sharing.ts`) and the
iOS mock (`MockSharing.swift`, bundled as the kit fixtures are) both read; the shapes
above, filled as the design page's screens with neutral names:

| Key | Holds |
|---|---|
| `entries` | The store. |
| `overview` | `people_overview` on the admin's worker: `ana` live with a project shared each way and extras on `pinebox`; `boris` in `fix`; `cleo` offline and `outdated`; `dana` setting up (job `job-1`). |
| `sources` | `sharing_sources` by `to`, then `kind`: refused, failed, and `own` entries included. |
| `search` | What `sharing_search` matches by title. |
| `connect` | `people_connect` by name; `boris` has `fallback_url`. |
| `person_view` | `people_overview` on Ana's worker. |

The mocks answer from it and apply `sharing_set` to `entries`, then recompute every
resolved list, `line`, and `on` with the resolver's rules, and push `people_overview`.
A Claude change on a person or project with a running project sets that item's `restart`
to those projects. `sharing_set` on `cleo` with `what: "mcp:brave"` and `on: true` is
refused (`sharing_busy`), so the error path can be tested.
