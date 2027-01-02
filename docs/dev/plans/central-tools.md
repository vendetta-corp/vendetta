# Central skills and MCP servers

Goal: the owner installs a skill or an MCP server with Vendetta, once, and every agent of
theirs has it: every harness (Claude, omp, Codex, OpenCode, Antigravity), on every host
joined to the coordinator, whether Vendetta started the agent or the owner did by hand.
People and sandbox projects get what the owner picks for them.

Vendetta owns the library. Harness configs are never read as sources; what is already in
them comes in once, through an explicit `import`.

The coordinator keeps the library (skills and MCP servers) and the sign-ins, and is the
gateway; every agent reaches every server through it. On a single host with no
coordinator, the worker takes that role.

## The library

One library for the owner's fleet, held by the coordinator. Skills are synced to every
worker; MCP servers stay on the coordinator, which serves their tools. Each entry is a
skill or an MCP server.

### Skills

```sh
vendetta skill review OWNER/REPO/FOLDER     # print it whole; installs nothing
vendetta skill install OWNER/REPO/FOLDER    # review, confirm, install at that commit
vendetta skill install ~/my-skill --live    # a folder of yours, read as you edit it
vendetta skill update NAME                  # fetch, show what changed, move once confirmed
vendetta skill list                         # name, source, commit, who gets it
vendetta skill remove NAME
vendetta skill import [--from claude|codex|opencode|omp|agents] [NAME…]
```

- Sources as workflows take them: `OWNER/REPO[/FOLDER]` on GitHub, `HOST/OWNER/REPO[/FOLDER]`,
  any git URL or path with `//FOLDER`, `--ref` for a branch or tag. One repository folder
  may hold several skills; `install` lists them and installs the ones named, or all.
- Trust as workflows: nothing applies before the owner has seen that commit; install and
  update are refused if the source moved since the review. Only the owner installs,
  updates, imports, or removes (`require_owner_decision`); agents may `list` and `review`.
- The existing secret scan and size limits apply at install and update. A flagged file is
  shown and must be confirmed by its path and SHA-256.
- `import` copies skills from a harness's own folders into the library, then removes them
  there (after the owner confirms the list), so no harness sees a skill twice. A `--live`
  import keeps the folder where it is and reads it live.
- The worker the owner runs `install` or `update` on fetches the source (its git login,
  through the git proxy if set) and sends the files with their commit to the coordinator.
  A `--live` folder is read on the worker that holds it, which sends each change.
- `import` moves a skill out of a harness folder into Vendetta's library; `--live` is only
  for folders no harness scans. Paths that pointed into the old folder (the owner's
  `~/AGENTS.md` names `~/.agents/skills/agent-browser/SKILL.md` and
  `~/.agents/skills/proton-pass/SKILL.md`) are printed by `import` with their new
  location, for the owner to update.
- Stored as read-only copies by content hash. An update makes a new copy and swaps it in
  atomically, so a session never reads a half-written skill.

### MCP servers

A server is a URL every agent's gateway can reach from the coordinator: a hosted service,
or one of the owner's on the tailnet (`brave` by its tailnet address). Vendetta runs no
server processes; a stdio server is put behind HTTP by the owner first.

```sh
vendetta mcp add NAME URL                                   # no auth
vendetta mcp add NAME URL --header 'Authorization=Bearer {pass://Vault/Item}'
vendetta mcp add NAME URL --oauth                           # then: vendetta mcp login NAME
vendetta mcp login NAME                                     # sign in, again when refused
vendetta mcp list                                           # URL, auth, state, tools, who gets it
vendetta mcp remove NAME
vendetta mcp import [--from claude|codex|opencode|omp] [NAME…]
```

- A real gateway: agents never see a URL's credentials. Header values are `vendetta
  secret` references, resolved by the gateway on the coordinator. `mcp login` runs the
  server's OAuth flow (discovery, dynamic client registration, PKCE) with the owner's
  browser, and saves the tokens through Vendetta's secrets in the vault set by
  `[plugins.tools] tokens` (default `local://Library`, below); the gateway renews them and
  writes the new ones back the same way. A token never reaches an
  agent, a log, or an error. Use an established crate for OAuth and the MCP client.
- A server that needs sign-in or refuses its token shows as such in `mcp list`; its
  tools stay listed and a call says "NAME needs sign-in: `vendetta mcp login NAME`".
- `import` reads a harness's MCP config through that harness's plugin, adds each HTTP
  server to the library, and removes it from the harness's config once the owner confirms.
  A stdio wrapper around a URL (`mcp-remote URL --header …`, as in the Codex config)
  imports as that URL. A literal secret or a `${VAR}` in a header stops that server's import
  with a hint: save it with `vendetta secret save` and add the server with the reference.
  Other stdio servers are listed as not importable.
- A name is unique in the library; adding one that exists is refused.
- The gateway keeps what works today: one `vendetta` server per target listing only its
  allowed tools, names kept stable with a prefix only on a clash, `list_changed`, last
  listing kept while a server is unreachable, one upstream session per agent session, and
  `X-Vendetta-Caller` naming the confirmed calling agent, sent only to servers the owner
  added with `--caller`, on the coordinator's loopback or the tailnet.
- `mcp login` runs on whichever host the owner types it, with a loopback redirect there;
  the tokens go to the coordinator over an owner-only method and are never printed.

### Secrets: a sealed local provider

Secret providers are per host (a plugin per scheme, `secrets-SCHEME`, as Proton Pass serves
`pass://`). Add one more, and let the coordinator run providers too.

- New provider plugin `local-secrets`, scheme `local://VAULT/ITEM[/FIELD]`: items in a
  private file per vault on its host (0600 in a 0700 folder), encrypted at rest with an
  established crate, its key from `systemd-creds` (TPM-bound) where available, otherwise
  a 0600 key file. It serves the provider methods (`describe`, `reveal`, `search`, `save`)
  plus a new `update` that rewrites an item's fields. `update` is for the worker or
  coordinator to call on behalf of the plugin that saved the item, and refused for anything else.
- The coordinator runs provider plugins from `coordinator.toml` (`[plugins.local-secrets]`)
  and resolves their schemes itself. Other schemes still go through the Master's worker, as
  today. References are still confirmed by the owner on the Master's worker
  (`vendetta secret confirm`). This replaces "The coordinator holds no vault" in
  `docs/coordinator.md` for providers it runs.
- `[plugins.tools] tokens` is configurable: any scheme whose provider can save and update
  (`local://Library` by default; `pass://Vault` works, at a vault write per renewal).
- Header references in `mcp add` resolve the same way: `local://` on the coordinator, others
  through the Master's worker.
- `docs/secrets.md` gets the new provider; `docs/protocol.md` gets `update` and the
  coordinator's providers.

### Vendetta's own skills

`vendetta`, `vendetta-teams`, `vendetta-alerts`, and `vendetta-pages` are built-in library
entries: always present, updated with Vendetta, and delivered the same way. The per-harness
copies (Claude's `install.rs`, the copies in `~/.codex/skills`) go.

### Removed

With no dual path:
- Harvesting: reading `~/.claude/skills`, `~/.agents/skills`, Claude plugins' skills, and
  `~/.claude.json` as sources, and the `NOT_LISTED` list. `import` is the only way in.
- Running stdio servers as the owner (`share/bridge.rs`), `headersHelper`.
- Reusing Claude's MCP sign-ins (`share/oauth.rs`), and with it the one exception to never
  writing Claude's credentials file.
- Fleet chaining between workers' gateways (`mcp:SERVER@WORKER`, `offer`,
  `src/tools/fleet.rs`, `gateway/fleet.rs`): the coordinator is the one gateway.
- `[plugins.tools.upstreams]`: servers are library entries.

## Who gets what

- The owner's own agents, on every host and harness: the whole library, later entries too,
  minus the skips kept in the library (`library.json`): `skill:NAME`, `mcp:NAME`,
  `tool:SERVER/TOOL`, set with `vendetta share host --skip/--unskip`; fleet-wide.
- People, sandbox projects, and Everyone: explicit picks with `vendetta share` from the
  library, as today.

## Delivery: no plugin depends on another

- Each target has one folder (`tools/TARGET/shared/`, as today) with `skills/` and the
  gateway's MCP entry (`vendetta mcp-bridge SOCKET`). The socket is the worker's; the
  worker relays to the coordinator's gateway, naming the target and the confirmed agent.
  With the coordinator unreachable, tools stay listed and calls say so. Every harness on that target uses the
  same folder; nothing is filtered per harness.
- The `tools` plugin and the harness plugins meet only through the harness contract
  (`crates/harness`), with the worker in between. New harness call `tools_register {dir}`:
  the worker gives each harness plugin its target's folder, and the plugin registers it in
  its harness, or removes the registration when the folder is gone. The `tools` plugin
  never touches a harness's files. A harness plugin never knows where the `tools` plugin
  keeps things. `import` reads harness configs through a second harness call,
  `tools_import`, which returns the harness's skills and servers and removes the ones the
  owner confirmed.
- Today's coupling moves onto this contract: `harness-agy`'s hard-coded
  `tools/host/shared/plugin`, and `crates/people/src/proxies.rs` setting
  `CLAUDE_CODE_PLUGIN_DIRS` and omp's `--plugin-dir`.
- Registration covers sessions the owner starts by hand, so it lives in the harness's user
  config or Vendetta's extension for it, not in launch arguments. Skills are never written
  into a folder another harness also scans (`~/.claude/skills`, `~/.codex/skills`,
  `~/.config/opencode/skills`, `~/.agents/skills`: omp reads all four, OpenCode two).
  Check each against the installed version before building:
  - Claude: the folder as a plugin every session loads, read in place (not a copy Claude
    caches at install, as marketplace installs do, or updates would not reach it). Skills
    show as `shared:NAME`.
  - omp: a plugin folder, through its config or `omp.ts`.
  - Codex: its plugin mechanism or `skills.config` paths, whichever loads a folder of
    skills; else `CODEX_HOME` at launch (the owner allows it), with transcript and session
    lookups still working, which covers only sessions Vendetta starts: say so in the docs. MCP as `[mcp_servers.vendetta]`, edited with `toml_edit`.
  - OpenCode: Vendetta's OpenCode plugin adds the folder and the `mcp` entry at load.
  - Antigravity: links, as today.
- Config edits keep every other entry and the file's formatting; removal touches only
  what Vendetta added. A broken gateway never breaks the harness's own UI or its other
  servers. Installing is idempotent.
- Changes without a restart: tools through `list_changed` where the harness honors it;
  skills by Claude's idle-session plugin reload (today); elsewhere, the harness's own
  rescan or the next session. The docs say which harness does which.
- Fetches, OAuth exchanges, and upstream calls run in a method's connection thread or a
  job, bounded below the heartbeat limit, never in a watched loop.
- Sandboxes and person containers: the same folder and registrations inside, so omp,
  Codex and OpenCode there get their picks, not only Claude.

## Data flow

Each worker starts its own tools plugin, and the coordinator starts its own from
`coordinator.toml`, as today. They talk over the worker's link: a pipe the worker's plugin
opens to the coordinator's (`coordinator/tools.sock`, `{"to": "coordinator"}`; the
coordinator only joins bytes). Two kinds of traffic go over it.

Library, coordinator → worker. A manifest, pushed again on every change:

```json
{"revision": 42,
 "skills": [{"name": "proton-pass", "hash": "sha256:…", "bytes": 18234}],
 "mcp": ["brave", "plane", "brevo"],
 "skip": ["mcp:brevo"]}
```

The worker fetches only skill hashes it does not have (`{"skill": "sha256:…"}` → the
files), keeps them content-addressed in `tools/store/`, keeps the last manifest while the
coordinator is away, and never receives a server's URL, headers, or tokens.

Tools, agent → coordinator. `vendetta mcp-bridge` → the worker's plugin → the pipe → the
coordinator's gateway, plain MCP after one first line from the worker:
`{"target": "host" | "sandbox:NAME" | "person:NAME", "agent": KEY, "allow": [picks]}`.
`allow` is the target's picks from the worker's sharing store (the host target's is
everything minus skips). The agent is confirmed live by the worker before the line is sent.
The coordinator lists and calls only allowed tools.

On the worker, after a manifest: file operations only. Each target's
`shared/skills/NAME` links to its copy in the store, swapped atomically. The gateway entry
(`vendetta mcp-bridge SOCKET`) is written once per target and changes only if the socket
does. Then the plugin reports each target's folder to the worker (`tools_report`, as
today), and the worker calls `tools_register {dir}` on each harness plugin. New and removed
tools reach sessions by `list_changed` from the coordinator, with no file change.

## CLI only

No app UI: the apps' admin Settings were removed in #542. `skill list`, `mcp list`, and
`vendetta tools status` (each harness's registration on this host) take `--json`. Remove
the stale "Settings → MCP gateway" and picker passages from `docs/plugins.md`.

## Phases

1. Library on the coordinator, skills: `vendetta skill …`, storage, trust, sync to
   workers; harvesting removed; Vendetta's own skills as built-ins.
2. MCP: the `local-secrets` provider and providers on the coordinator;
   `vendetta mcp add/remove/list`, secret-reference headers, `mcp login` with OAuth tokens
   in the `tokens` vault; the gateway on the coordinator, workers relaying; stdio
   running, Claude sign-in reuse, fleet chaining and upstreams removed.
3. Harness contract (`tools_register`, `tools_import`) and every harness's registration;
   today's coupling removed; `import` for skills and servers.
4. The host target takes everything with skips; sandboxes and people on every harness.

## Docs, rules, tests

- Docs: a new `docs/skills-and-tools.md` (install, import, who gets what, per-harness
  notes) replacing the tools section of `docs/plugins.md`; `docs/people.md` sharing;
  `docs/protocol.md` for new methods and harness calls; `docs/configuration-keys.md`; the
  example config; website docs; `integrations/skills` where agents are told about skills.
- Rules in `plugins/tools/AGENTS.md` and `crates/harness`: no plugin reads another's files;
  only the owner installs; nothing applies before its commit was seen; removal by marker
  only.
- Tests: install, update, and refusal when the source moved; secret scan at install;
  import moving entries out of each harness's config while keeping foreign entries and
  formatting; the mcp-remote import; OAuth login and renewal writing to `local://`
  against a local test server; `local-secrets` encryption at rest, `update` refused to
  other callers, and the coordinator resolving `local://` with no worker up; the harness conformance tests for both calls; an
  integration test (`nightly`) where a local test server added with `vendetta mcp add` is listed to a
  Claude and a Codex session through the gateway, and a skipped one disappears. No test
  needs a login.
