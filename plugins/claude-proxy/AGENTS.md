# Claude proxy

Rules for `plugins/claude-proxy` (the admin's Claude login) and `src/claude_proxy.rs`. The admin's skills and MCP tools are the tools plugin's: `plugins/tools/AGENTS.md`.

## Files

- `plugins/claude-proxy`: the `vendetta-claude-proxy` plugin, on the admin only: one Unix socket per target (each of the admin's machines and each person's) that the worker names in `src/claude_proxy.rs`; `forward.rs` checks the allow list, swaps in the admin's token, and streams to the API; `token.rs` reads the login from Claude's credentials file and runs the admin's `claude auth status` to refresh it; `login.rs` draws its report as Settings' Claude Login page (`claude-login`). `status.rs` is `vendetta claude-proxy status`, the plugin's command, reading the worker's `claude_login`; it and `vendetta git-proxy status` share `crates/git-proxy`'s `status.rs`. Its sockets (`listen.rs`) and HTTP relay (`http.rs`) are `crates/git-proxy`'s, shared with the git proxy (`plugins/git-proxy/AGENTS.md`), which serves the admin's git login on its own. `src/people/machines/proxy_check.rs` is the image build's check of Claude's socket mode.
- `src/claude_proxy.rs`: every target (the admin's machines, people's machines, and a joined
  worker's host), with what the resolver gives each; the Claude proxy serves the login to
  those that get it and makes every target's folder, which a machine mounts. The tools
  plugin takes the same targets (`tools_targets`).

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
  shipped, the login on the coordinator's computer, with each
  worker's targets as that worker gives them (its host, machines, and people's machines,
  what is shared resolved there); each worker mirrors its targets' folders and carries
  their sockets over its link as bytes only, and runs no Claude proxy of its own while
  joined. Only the coordinator's proxy refreshes the login.
- The Claude proxy carries no git: it runs, and each target gets `claude.sock`, without the git
  proxy, and the git proxy without it. It carries no skills or MCP tools either: those are
  each worker's own tools plugin's, which runs whether or not a coordinator runs the login.

## Validation

Claude proxy changes also run `python3 tests/claude_proxy.py`, which has an owned worker supervise
the real plugin on synthetic credentials, a stand-in `claude`, and a loopback stand-in API: the
allow list, the token swap, real Claude in socket mode with the Mod in its own network
namespace, refresh, a failed refresh, the plugin's restart, a target's removal, and no token in
any log; machine changes run `tests/machines.py`, whose machines reach a host model only through
the proxy, after the image build's check.

Changes to what a coordinator's proxy answers or serves also run
`python3 tests/coordinator_proxies.py`.

`tests/machines.py` checks a machine keeps its own login across recreate.
