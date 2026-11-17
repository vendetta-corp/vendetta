# Claude and git proxy, shared tools

Rules for `plugins/claude-proxy` (the admin's Claude and git logins), `src/claude_proxy.rs`, and the admin's shared skills and MCP servers (`src/claude_proxy/shared_tools.rs`, `src/claude_proxy/shared_reload.rs`, `src/claude_proxy/mcp_bridge.rs`).

## Files

- `plugins/claude-proxy`: the `vendetta-claude-proxy` plugin, on the admin only: one Unix socket per target (each of the admin's machines and each person's) that the worker names in `src/claude_proxy.rs`; `forward.rs` checks the allow list, swaps in the admin's token, and streams to the API; `token.rs` reads the login from Claude's credentials file and runs the admin's `claude auth status` to refresh it. `crates/git-proxy` (`git.rs`, its sockets in `listen.rs`, the HTTP relay both proxies use in `http.rs`; the GitHub plugin serves each person's login with it too) is the admin's git login beside it: `git.sock`, a SOCKS5 proxy git reaches by the target's `gitconfig`, forwarding only smart-HTTP clone, fetch, and push to `[plugins.claude-proxy.git.hosts]` with a token from a `TokenSource` held in memory. `src/people/machines/proxy_check.rs` is the image build's check of Claude's socket mode.
- `src/claude_proxy/shared_tools.rs`: the admin's skills and MCP servers picked one by one (`shared-items.json`), the
  picker (`share_picker`), and each target's picks; `plugins/claude-proxy/src/people.rs` draws each
  person's picker as a `people` page (`share-NAME`) and refuses callers who aren't the owner;
  `plugins/claude-proxy/src/share/` reads them
  as the admin (`inventory.rs`), refuses secret-shaped skills (`scan.rs`), keeps each target's sideloaded
  plugin (`deliver.rs`), and runs shared servers as the admin for `vendetta mcp-bridge` (`bridge.rs`,
  and `src/claude_proxy/mcp_bridge.rs` on the target's side). `src/claude_proxy/shared_reload.rs` is a person's (or machine's) side:
  plugin reloads, the admin's reload request, own names that win, and `agent_notes`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The admin's Claude login never leaves `vendetta-claude-proxy`: it reads only the access
  token and expiry from Claude's credentials file, keeps it in memory, never writes the
  file, logs a header value or body, or sends the token anywhere but the API. Each target
  has its own socket in a private folder mounted into that machine alone, accepting only
  this account (`SO_PEERCRED`), connections limited per target and per person, and forwards only the allow
  list (`/v1/messages`, `count_tokens`, `/v1/models`, `policy_limits`). Only Claude
  refreshes the login (`claude auth status`, once per expiry). Every target's Claude runs
  socket mode with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and holds no credentials
  file; machines keep their own network for the agents' work.
- The admin's git login never leaves `vendetta-claude-proxy` either: its token comes from the
  configured `TokenSource` (run as the admin, with the host's `env` and the session bus), is held
  in memory only, and goes only to `https://HOST` for a configured host. A target reaches it only
  through its own `git.sock`, which forwards only git's smart-HTTP clone, fetch, and
  push for `OWNER/REPO` (no push with `push = false`), drops the client's credentials and the
  host's cookies, and never answers `401`. A machine's `/etc/gitconfig` includes the mounted
  one; a person with `--git own` gets none.
- The admin's skills and MCP servers are the exception to a person having the admin's
  capabilities by default: none is shared until the admin picks it for that person, for
  everyone, or for the admin's own container projects. A shared MCP server runs as the
  admin, on the admin's side, reached only through the target's socket;
  its command, arguments, environment, URL, and headers never leave `vendetta-claude-proxy`.
  A skill with a credential-named file or secret-shaped content is never shared. A person's
  own skill or server of the same name wins in each machine of theirs (the admin's container
  projects' too); the host's Claude folders are the admin's, never a person's own. The admin's changes reach people with no
  restart: skills by an idle session's plain plugin reload, a changed server by the bridge's
  reconnect and `list_changed`. Claude lists new skills to the model only with a typed prompt,
  so the Mod tells a running session the shared skills that came or went at a reload once,
  as a row the model reads (`$.session.append`), never the owner's input, before its next
  Vendetta prompt, unless Claude listed them first. An item the admin deleted is unpicked everywhere once gone a
  minute; a config caught half-written reads as it last parsed, never as empty. A newly shared server reaches a running session only by the
  admin's reload request: `/reload-plugins --force` in that person's sessions that predate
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
Git proxy changes also run `python3 tests/git_proxy.py`, which has an owned worker supervise the
real plugin on a synthetic token command and a loopback stand-in git host (`git http-backend` behind
a Basic login check): real git clones, lists, and pushes through a target's `git.sock` by https and
ssh remotes, a `push = false` host, refusals that never reach the host, the host's cookies kept back,
a rotated token loaded again, a failing token command, the status, the target's removal, and no
token in any log; `tests/machines.py` pushes from inside a machine, and `tests/instances.py`
checks the git step.

Shared skill and MCP server changes also run `python3 tests/shared_tools.py`, which has the
admin's owned worker and a person added through `tests/people.py`, the real plugin reading fixture skills and
stand-in stdio and HTTP MCP servers: nothing shared until picked, the bridge running servers as
the admin with nothing of theirs on the person's side, the admin's changes with no restart, own
names winning, everyone's picks, a deleted item unpicked, and unsharing; and `python3 tests/claude_shared.py`, which has
real Claude in the person's environment on a synthetic model take a shared skill, reload for an
edit and for a new server in place, a busy session only once idle, a session with no Mod told
once to restart, a new or unshared skill told once before a Vendetta prompt, and leave another's alone.
`tests/machines.py` checks a machine gets what is picked for it and keeps its own across recreate.
