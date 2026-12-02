# Tools: skills and the MCP gateway

Rules for `plugins/tools` (the admin's skills and MCP tools for machines and people),
`src/tools/`, and the reloads in `plugins/harness-claude/src/shared.rs`. The Claude login is
the Claude proxy's (`plugins/claude-proxy/AGENTS.md`); a worker's tools plugin runs whether or
not a coordinator runs the login.

## Files

- `src/tools/mod.rs`: the plugin's targets (`tools_targets`, the Claude proxy's targets from
  `src/claude_proxy.rs` that take tools, and `agents`, the worker's own agents', in
  `tools/host`, which `worker::proxies::launch_environment` gives the Claude agents it
  starts) and its report (`tools_report`, `tools_status`: the picks each target is served, which `vendetta share` waits on, each
  target's state and each server's sessions, counts only).
- `src/tools/shared.rs`: the plugin's report of the admin's skills and MCP servers (names,
  states, each server's tool names), and what of them each target may take; who gets which is
  the sharing store's (`src/people/sharing/`, `docs/dev/people.md`), each target's from its
  resolver: skills, servers whole (`mcp:NAME`, every tool it lists, later ones too), and tools
  one by one (`tool:SERVER/TOOL`).
- `plugins/tools/src/share/`: reads the admin's skills and servers as the admin
  (`inventory.rs`), refuses secret-shaped skills (`scan.rs`), keeps each target's sideloaded
  plugin (`deliver.rs`: its skills and one MCP entry, `vendetta`, while any server's tools are
  picked), the admin's own sign-in to a shared HTTP server (`oauth.rs`), and runs a server as
  the admin on one end of a socket (`bridge.rs`). `share/reload.rs` asks for the reload after a
  target's MCP entry comes or goes, and looks every 15 s at own names (`share_clash_names`,
  `share_clashes_report`), both through the `claude-shared` service. That service is
  `plugins/harness-claude/src/shared.rs`: in a machine, its sessions' reloads
  (`shared/reloader.rs`, kept in `harness-claude/shared-reload.json`) and own names
  (`shared/clashes.rs`); on a host, the hand-off to every machine and their notes.
  `reload_pending` is its annotation (`docs/protocol.md`, "Annotations and notes").
- `plugins/tools/src/gateway/`: the MCP gateway. `mod.rs` keeps each upstream's tools as last
  listed (one listing session per upstream a target allows, listed again on its
  `list_changed`, a changed definition, and every 60 s; kept in `tools/catalog/`) and works
  out what each target sees; `names.rs` names each target's tools (`tools/names/`);
  `session.rs` serves one Claude session's connection: `initialize`, `tools/list`,
  `tools/call` on a session of its own to the upstream, started at its first call;
  `upstream.rs` is the MCP client to an upstream. `plugins/tools/src/mcp_bridge.rs` is
  what `vendetta mcp-bridge` runs on the target's side, since machines carry only `vendetta`.
- Gateways chained across the fleet: `plugins/tools/src/gateway/fleet.rs` (the consumer's
  connection through `coordinator/tools.sock`, the provider's `tools/provide.sock`, skills
  handed over and kept in `tools/fleet/PROVIDER/`); `src/tools/fleet.rs` (the worker's
  `coordinator/tools.sock` and the coordinator's pipes joined to `tools/provide.sock`);
  `src/coordinator/tools.rs` (the coordinator joining a worker's pipe to another worker's,
  or to its own tools plugin's socket).
- `src/tools/page.rs`: the MCP gateway page in Settings and the tool pickers, which the worker
  publishes and answers (`docs/dev/plugin-ui-tools.md`); `share/added.rs` serves the servers
  added there (`[plugins.tools.upstreams.NAME]`), their tokens read from the password manager.
- `src/tools/migrate.rs`: `vendetta tools migrate`, the move onto this plugin, run once at a
  worker's or coordinator's start on an earlier install, and by the deploy.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Each target sees one MCP server, `vendetta`, its gateway, listing only the tools allowed for
  it: every tool of a server shared whole, and each tool shared alone (owner, 2026-12-01).
  A tool keeps its own name; only a clash prefixes it (`SERVER__TOOL`), and a name once given
  to a tool for a target sticks while the tool stays allowed there: a later clash prefixes the
  newcomer, never the tool already named, so nothing is renamed under a running session.
  A change in what a target sees is told to its sessions as `notifications/tools/list_changed`,
  never a reload. An upstream that cannot be reached keeps its tools listed, as last listed;
  a call to one is answered "SERVER couldn't start on ADMIN's side". Tools only: resources and
  prompts are not passed through.
- Each Claude session's gateway connection starts its own session to an upstream at its first
  call to it and ends it with itself, so a server that keeps state keeps it per session.
- Gateways chain across the fleet (owner, 2026-12-01): another worker's gateway, or the
  coordinator's, is an upstream: `mcp:SERVER@WORKER` (`@coordinator`),
  `tool:SERVER@WORKER/TOOL`, `skill:NAME@WORKER`, picked on the consumer's side, which alone
  decides what each of its targets gets. A gateway offers the fleet its own servers and skills
  (all of them unless `offer = false`), never what it chains from others. A server runs on the
  side that holds its definition and sign-in; another gateway sees only tool lists, arguments,
  results, and a skill's files. The coordinator joins a worker's pipe only to another enrolled
  worker's gateway or its own, writing the consumer's name first. A provider out of reach keeps
  its tools listed as last listed, a call answered "TOOL: WORKER is offline", and its skills'
  last copies. On a clash another gateway's tool takes `WORKER__SERVER__TOOL`. A worker's own
  agents (`host`) take only their own entries, never Everyone's.
- The admin's skills and MCP servers are shared one by one: none is shared until the sharing
  store gives it to Everyone, a person, or a container project. A shared MCP server runs as the
  admin, on the admin's side, reached only through the target's gateway socket;
  its command, arguments, environment, URL, and headers never leave `vendetta-tools`.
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
  Whom a call is for is the gateway's word alone (owner, 2026-12-02, #58): the target's bridge
  names its agent with that agent's `secret_caller` token (a machine's signed by its host),
  the worker confirms it names a live agent of that very target (`tools_caller`), and only
  then do the session's calls to an HTTP server on loopback carry it as `X-Vendetta-Caller`;
  the admin's headers never carry one, nor does a call to another gateway or off this
  computer. A token the worker refuses leaves the session's calls with none.
  A skill with a credential-named file or secret-shaped content is never shared. A person's
  own skill or server of the same name wins in each machine of theirs (the admin's container
  projects' too); the host's Claude folders are the admin's, never a person's own. The admin's changes reach people with no
  restart: skills by an idle session's plain plugin reload, a server's tools by the gateway's
  `list_changed`. Claude lists new skills to the model only with a typed prompt,
  so the Mod tells a running session the shared skills that came or went at a reload once,
  as a row the model reads (`$.session.append`), never the owner's input, before its next
  Vendetta prompt, unless Claude listed them first. An item the admin deleted serves nothing and shows gone;
  the store keeps it until turned off; a config caught half-written reads as it last parsed, never as empty. A target's gateway reaches a running session only by the
  admin's reload, which the tools plugin asks on its own once it delivered the gateway to a target or took it away: `/reload-plugins --force` in that person's sessions that predate
  it, each once idle, never one working, asking, or awaiting approval, confirmed by the Mod
  registering again, then one note in its chat; never sent again on its own, and never
  another person's session. A session it cannot reach (no Mod connection, refused, or never
  confirmed) is told once in its chat to restart for the new tools, never again, and never
  one that reloaded.

## Validation

Changes here run `python3 tests/shared_tools.py` (and `--coordinator`), which has the
admin's owned worker and a person added through `tests/people.py`, the real plugin reading fixture skills and
stand-in stdio and HTTP MCP servers: nothing shared until picked, the gateway running servers as
the admin with nothing of theirs on the person's side, a tool picked alone, a clash prefixed,
the admin's changes with no restart, own names winning, Everyone's entries, a deleted item gone,
and turning off; with `--coordinator` the same on a worker joined to a coordinator that runs the
Claude proxy. `python3 tests/claude_shared.py` has
real Claude in the person's environment on a synthetic model take a shared skill, reload for an
edit and for its gateway in place, a busy session only once idle, a session with no Mod told
once to restart, a new or unshared skill told once before a Vendetta prompt, a server's new tool
reaching a running session with no reload, and leave another's alone.
`python3 tests/shared_mcp_oauth.py` has a stand-in OAuth MCP server with its own token endpoint and an
expired admin sign-in: renewed, sent, written back in Claude's format, reused, a failed renewal told
as couldn't start, and no token on the person's side or in a log.
`tests/machines.py` checks a machine gets what is shared with it through its gateway.
`python3 tests/fleet_tools.py` has an owned coordinator and two owned workers: a worker's own
agents take one tool of the other's, every tool of the coordinator's, and the other's skill;
calls run on each provider's side, a new tool travels the chain, a provider stopped stays
listed and is told offline, and no provider's mark reaches the consumer.
`python3 tests/gateway_caller.py` has an owned machine's Claude agent call a stand-in browser
server's `type_secret` through its gateway: the server, in a confirmed filler unit, hears a
host-signed caller naming that agent and fills after the owner's card; a forged caller from
inside is refused and no header reaches the server.
`python3 tests/tools_pages.py` has the real pages on an owned worker: listed, a switch sharing
a tool, All, Add and Remove in the config, and a caller not the owner refused; the apps' checks
are `docs/dev/plugin-ui-tools.md`'s.
`python3 tests/tools_migrate.py` runs the migration on owned copies of a real install's
configs: dry run, the run, a second run, the coordinator's, and a coordinator's start.
The gateway's unit tests (`cargo nextest run -p vendetta-tools`) run it against
`tests/stand_in_mcp.py`.
