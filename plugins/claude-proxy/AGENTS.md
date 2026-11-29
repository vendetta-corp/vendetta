# Claude proxy, shared tools

Rules for `plugins/claude-proxy` (the admin's Claude login), `src/claude_proxy.rs`, and the admin's shared skills and MCP servers (`src/claude_proxy/shared_tools.rs`, `plugins/claude-proxy/src/share/`, `plugins/claude-proxy/src/mcp_bridge.rs`, and the reloads in `plugins/harness-claude/src/shared.rs`).

## Files

- `plugins/claude-proxy`: the `vendetta-claude-proxy` plugin, on the admin only: one Unix socket per target (each of the admin's machines and each person's) that the worker names in `src/claude_proxy.rs`; `forward.rs` checks the allow list, swaps in the admin's token, and streams to the API; `token.rs` reads the login from Claude's credentials file and runs the admin's `claude auth status` to refresh it; `login.rs` draws its report as Settings' Claude Login page (`claude-login`). `status.rs` is `vendetta claude-proxy status`, the plugin's command, reading the worker's `claude_login`; it and `vendetta git-proxy status` share `crates/git-proxy`'s `status.rs`. Its sockets (`listen.rs`) and HTTP relay (`http.rs`) are `crates/git-proxy`'s, shared with the git proxy (`plugins/git-proxy/AGENTS.md`), which serves the admin's git login on its own. `src/people/machines/proxy_check.rs` is the image build's check of Claude's socket mode.
- `src/claude_proxy/shared_tools.rs`: the plugin's report of the admin's skills and MCP servers, and what
  of them each target may take; who gets which is the sharing store's (`src/people/sharing/`,
  `docs/dev/people.md`), each target's from its resolver. `plugins/claude-proxy/src/share/` reads them
  as the admin (`inventory.rs`), refuses secret-shaped skills (`scan.rs`), keeps each target's sideloaded
  plugin (`deliver.rs`), the admin's own sign-in to a shared HTTP server (`oauth.rs`), and runs shared servers as the admin for `vendetta mcp-bridge` (`bridge.rs`,
  and `plugins/claude-proxy/src/mcp_bridge.rs` on the target's side, which `vendetta mcp-bridge` runs since machines carry only `vendetta`). `share/reload.rs` asks for the reload after a
  target's servers change and looks every 15 s at own names (`share_clash_names`,
  `share_clashes_report`), both through the `claude-shared` service. That service is
  `plugins/harness-claude/src/shared.rs`: in a machine, its sessions' reloads
  (`shared/reloader.rs`, kept in `harness-claude/shared-reload.json`) and own names
  (`shared/clashes.rs`); on a host, the hand-off to every machine and their notes.
  `reload_pending` is its annotation (`docs/protocol.md`, "Annotations and notes").

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The admin's Claude login never leaves `vendetta-claude-proxy`: it reads only the access
  token and expiry from Claude's credentials file, keeps it in memory, never writes the
  file, logs a header value or body, or sends the token anywhere but the API. Each target
  has its own socket in a private folder, served into that machine alone by its link
  (`src/people/machines/sockets.rs`, at `/run/vendetta-link/claude`), accepting only
  this account (`SO_PEERCRED`), connections limited per target and per person, and forwards only the allow
  list (`/v1/messages`, `count_tokens`, `/v1/models`, `policy_limits`). Only Claude
  refreshes the login (`claude auth status`, once per expiry). One exception, the owner's in #39 ("the coordinator leases refresh to one
  machine, which pushes the new sealed token back; the others pick it up"): only once the
  owner has synced the `claude` credential (`vendetta secret sync add claude`, off by
  default; without it nothing here changes), the access token and expiry leave the plugin
  as a C13 sealed version only, never in plaintext on a link, in a log, or in a file other
  than Claude's own credentials file; only the worker holding the strict `refresh:claude`
  lease, with a login of its own, refreshes, then pushes the token back (`claude_push`);
  every other worker never refreshes and takes the token from the version synced to it
  (`claude_sync`, over the worker's control socket only). Claude's refresh token is never
  synced. Every target's Claude runs
  socket mode with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and holds no credentials
  file; machines keep their own network for the agents' work.
- On a coordinator (owner, #53, #54, `docs/dev/coordinator-proxies.md`) the plugin runs as
  shipped, the login and shared MCP servers on the coordinator's computer, with each
  worker's targets as that worker gives them (its host, machines, and people's machines,
  what is shared resolved there); each worker mirrors its targets' folders and carries
  their sockets over its link as bytes only, and runs no Claude proxy of its own while
  joined. Only the coordinator's proxy refreshes the login.
- The Claude proxy carries no git: it runs, and each target gets `claude.sock`, without the git
  proxy, and the git proxy without it.
- The admin's skills and MCP servers are shared one by one: none is shared until the sharing
  store gives it to Everyone, a person, or a container project. A shared MCP server runs as the
  admin, on the admin's side, reached only through the target's socket;
  its command, arguments, environment, URL, and headers never leave `vendetta-claude-proxy`.
  An HTTP server the admin signed in to with Claude's own sign-in is reached with the admin's
  stored `mcpOAuth` token for it, the one exception to never writing Claude's credentials
  file: `oauth.rs` renews it when due with the stored refresh token and client, under
  Claude's own locks (`mcp-refresh-KEY.lock.lock`, then `.storage-write.lock`), re-reading
  first so a token Claude renewed meanwhile wins, and writes back only that entry, the rest
  of the file as it is. The token never leaves the plugin: not to a target, a log, or an
  error. Not signed in, or a renewal refused, is "Needs sign-in on your side" in the picker
  and "couldn't start on ADMIN's side" for the target, never a sign-in it can't complete.
  A server's `headersHelper` runs once at a time, its whole process group ended at its
  30 s limit, and after a failure pauses (15 s, doubling to 5 min) with the target told the
  server couldn't start, so a slow password manager is never asked once per connection.
  A skill with a credential-named file or secret-shaped content is never shared. A person's
  own skill or server of the same name wins in each machine of theirs (the admin's container
  projects' too); the host's Claude folders are the admin's, never a person's own. The admin's changes reach people with no
  restart: skills by an idle session's plain plugin reload, a changed server by the bridge's
  reconnect and `list_changed`. Claude lists new skills to the model only with a typed prompt,
  so the Mod tells a running session the shared skills that came or went at a reload once,
  as a row the model reads (`$.session.append`), never the owner's input, before its next
  Vendetta prompt, unless Claude listed them first. An item the admin deleted serves nothing and shows gone;
  the store keeps it until turned off; a config caught half-written reads as it last parsed, never as empty. A newly shared server reaches a running session only by the
  admin's reload, which the admin's Claude proxy asks on its own once it delivered a change to a target's servers: `/reload-plugins --force` in that person's sessions that predate
  it, each once idle, never one working, asking, or awaiting approval, confirmed by the Mod
  registering again, then one note in its chat; never sent again on its own, and never
  another person's session. A session it cannot reach (no Mod connection, refused, or never
  confirmed) is told once in its chat to restart for the new tools, never again, and never
  one that reloaded.

## Validation

Claude proxy changes also run `python3 tests/claude_proxy.py`, which has an owned worker supervise
the real plugin on synthetic credentials, a stand-in `claude`, and a loopback stand-in API: the
allow list, the token swap, real Claude in socket mode with the Mod in its own network
namespace, refresh, a failed refresh, the plugin's restart, a target's removal, and no token in
any log; machine changes run `tests/machines.py`, whose machines reach a host model only through
the proxy, after the image build's check.

Changes to what a coordinator's proxy answers or serves also run
`python3 tests/coordinator_proxies.py`.

Shared skill and MCP server changes also run `python3 tests/shared_tools.py`, which has the
admin's owned worker and a person added through `tests/people.py`, the real plugin reading fixture skills and
stand-in stdio and HTTP MCP servers: nothing shared until picked, the bridge running servers as
the admin with nothing of theirs on the person's side, the admin's changes with no restart, own
names winning, Everyone's entries, a deleted item gone, and turning off; and `python3 tests/claude_shared.py`, which has
real Claude in the person's environment on a synthetic model take a shared skill, reload for an
edit and for a new server in place, a busy session only once idle, a session with no Mod told
once to restart, a new or unshared skill told once before a Vendetta prompt, and leave another's alone.
`python3 tests/shared_mcp_oauth.py` has a stand-in OAuth MCP server with its own token endpoint and an
expired admin sign-in: renewed, sent, written back in Claude's format, reused, a failed renewal told
as couldn't start, and no token on the person's side or in a log.
`tests/machines.py` checks a machine gets what is shared with it and keeps its own across recreate.
