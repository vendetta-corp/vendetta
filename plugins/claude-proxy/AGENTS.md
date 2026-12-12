# Claude proxy

Rules for `plugins/claude-proxy` (the admin's Claude login) and `claude_proxy`. The admin's skills and MCP tools are the tools plugin's: `plugins/tools/AGENTS.md`.

## Files

- `plugins/claude-proxy`: the `vendetta-claude-proxy` plugin, on the admin only: one Unix socket per target (each of the admin's sandboxes and each person's) that the worker names in `claude_proxy`; `forward.rs` checks the allow list, swaps in the admin's token, and streams to the API; `policy.rs` keeps the login's `policy_limits` answer; `token.rs` reads the login from Claude's credentials file and runs the admin's `claude auth status` to refresh it. `status.rs` is `vendetta claude-proxy status`, the plugin's command, reading the worker's `claude_login`; it and `vendetta git-proxy status` share `crates/git-proxy`'s `status.rs`. Its sockets (`listen.rs`) and HTTP relay (`http.rs`) are `crates/git-proxy`'s, shared with the git proxy (`plugins/git-proxy/AGENTS.md`), which serves the admin's git login on its own. `people::sandboxes::proxy_check` is the image build's check of Claude's socket mode. `codex/` serves the admin's Codex login (#298) on `codex.sock`: `login.rs` reads `~/.codex/auth.json` and runs `codex app-server` to refresh it, `mod.rs` answers `whoami`, declines the WebSocket, and holds the allow list. `agy/` serves the Antigravity login (#299) on `agy.sock`: `login.rs` reads it from the keyring (`secret-tool`) or agy's token file and runs `agy usage --json` to refresh it, `mod.rs` holds the allow list and its two upstreams. `login_proxy.rs` is both's connection loop: the plan per request, the token swap, the relay.
- `claude_proxy`: every target (the admin's sandboxes, people's sandboxes, and the
  host's agents while they take the coordinator's login), with what the resolver gives each
  and where its login comes from (`login`: the entry's source, else `[claude] login`); the
  Claude proxy serves the login to those of its side that get it and makes their folders,
  which a sandbox mounts. It keeps each side's report apart and merges them in
  `claude_login`. The tools plugin takes the same targets (`tools_targets`).
- `claude_login`: Settings' Logins page (`claude-login`), which the worker
  publishes as plugin `vendetta` from `claude_login`: the default, both sides' Claude and
  Codex and Antigravity logins, and each target with its source.
- `people::login_bridge`: the worker's loopback port for its host's Codex and agy
  agents, admitting only its kept placeholder keys and piping each to the socket its key
  names (`coordinator/proxies/codex.sock`, `agy.sock`); and agy's token file, which holds
  agy's key while the host takes the coordinator's login.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The admin's Claude login never leaves `vendetta-claude-proxy`: it reads only the access
  token and expiry from Claude's credentials file, keeps it in memory, never writes the
  file, logs a header value or body, or sends the token anywhere but the API. Each target
  has its own socket in a private folder, served into that sandbox alone by its link
  (`people::sandboxes::sockets`, at `/run/vendetta-link/claude`), accepting only
  this account (`SO_PEERCRED`), connections limited per target and per person, and forwards only the allow
  list (`/v1/messages`, `count_tokens`, `/v1/models`, `policy_limits`, and, for omp's usage
  meter (owner, #310), `GET /api/oauth/usage`, read-only). Only Claude
  refreshes the login (one minimal `claude -p` request, `token::REFRESH_ARGS`: `claude auth status` stopped refreshing in 2.1.341), once a minute while it is due, never just
  once per expiry: Claude may keep a token minutes from expiry, and the login would lapse. One exception, the owner's in #39 ("the coordinator leases refresh to one
  sandbox, which pushes the new sealed token back; the others pick it up"): only once the
  owner has synced the `claude` credential (`vendetta secret sync add claude`, off by
  default; without it nothing here changes), the access token and expiry leave the plugin
  as a C13 sealed version only, never in plaintext on a link, in a log, or in a file other
  than Claude's own credentials file; only the worker holding the strict `refresh:claude`
  lease, with a login of its own, refreshes, then pushes the token back (`claude_push`);
  every other worker never refreshes and takes the token from the version synced to it
  (`claude_sync`, over the worker's control socket only). Claude's refresh token is never
  synced. Every target's Claude runs
  socket mode with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and holds no credentials
  file; sandboxes keep their own network for the agents' work.
- On a coordinator (owner, #53, #54, `docs/dev/coordinator-proxies.md`) the plugin runs as
  shipped, the login on the coordinator's host, with each
  worker's targets that take the coordinator's login as that worker gives them (its host,
  sandboxes, and people's sandboxes, what is shared resolved there); each worker carries
  their sockets over its link as bytes only. Only the coordinator's proxy refreshes its
  login.
- Each target's login has one source (owner, 2026-12-01): this worker's or the
  coordinator's, never another worker's, so one place refreshes each login. The target's
  `claude@own` or `claude@coordinator` entry names it (a project's, else its person's, else
  Everyone's; the admin's projects and `host` only their own), else `[claude] login`
  (`auto`: the coordinator's while joined to one that runs the proxy, else this worker's).
  A joined worker's own plugin runs while any target takes its login, for those alone, and
  stands by otherwise. The host's agents on this worker's login use its `claude` login
  directly, with no proxy. A coordinator-sourced target the coordinator cannot serve now
  (not joined, link down, no proxy there) is answered by the worker with an API error
  naming why (503, which Claude retries); this worker's targets keep working. Nothing is
  copied into a sandbox: it reaches either login only through its socket.
- The `policy_limits` answer is kept in memory for the admin's login (#252): until it loads,
  Claude refuses its plugins' fetches, so the Mod's posts to its helper fail and the agent
  reads unknown. A kept 200 is served at once, as is for 10 minutes, then served and
  refreshed behind it on one thread, for up to a day; with none the request goes upstream.
  The kept answer is saved (`claude-proxy-policy.json` in the plugin's state, 0600, content type
  and body only) and read back at start, so a restart while the login lapses still answers.
  A kept answer is served even while the login has lapsed: Claude asks once at its start and,
  refused, refuses its plugins' fetches for the whole session, so the agent would stay
  unknown, refusing the owner's messages, after the login is back.
  Only its content type and body are kept, never a header of the request or another of the
  answer's.
- The Codex login (owner, #298) follows the host's Claude login source: only while `host`
  takes the coordinator's login does the worker start Codex with its bridge's placeholder
  (`CODEX_ACCESS_TOKEN`, `at-vendetta-…`, kept 0600 with the port) and `-c` base URLs to
  it, added at launch and never kept. The bridge binds 127.0.0.1 only and drops any
  connection whose first request lacks the key. The proxy reads only the access token,
  account, and plan from Codex's `auth.json`, never writes it (Codex's `app-server`
  refreshes it, near expiry, only on the coordinator), answers `whoami` itself, declines
  Codex's WebSocket (426, so it posts over HTTP), and forwards only `POST
  /backend-api/codex/responses` and `responses/compact`, `GET /backend-api/codex/models`,
  and `GET /backend-api/wham/usage`, swapping the placeholder for the token and the
  account header.
- The Antigravity login (owner, #299) goes the same way: only while `host` takes the
  coordinator's login does the worker start agy with `CLOUD_CODE_URL` and
  `USER_INFO_OVERRIDE_URL` on the bridge and `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, its key
  (`vendetta-agy-…`) in agy's token file (`~/.gemini/antigravity-cli/antigravity-oauth-token`)
  with a far expiry, so agy never refreshes it. A token file holding any other login is
  never touched, and agy then runs on it without the bridge; the key leaves the file once
  the host takes its own login again. The harness's own `agy usage` and `agy models` go to
  the bridge while the file holds the key (`plugins/harness-agy/src/cached.rs`). The proxy
  reads only the access token and expiry, never writes the keyring or file (agy refreshes
  it, within 4 minutes of expiry, only on the coordinator, or on the worker `agy_worker`
  names, whose login then serves the fleet: `docs/dev/coordinator-proxies.md`), and forwards only `POST
  /v1internal:METHOD` for `agy::METHODS` to Cloud Code (`daily-cloudcode-pa`) and `GET
  /userinfo` to Google's user info.
- A target gets the Codex and Antigravity logins only where its `codex` and `agy` flags
  say (owner, 12-09): the host's own agents always; a sandbox only by its own `codex` or
  `agy` sharing entry (#341), never by being shared Claude, each socket apart from
  `claude.sock` and from its Claude source. The plugin binds those
  sockets, and reads and refreshes those logins, only while some target gets them, and
  refreshes one only while its own socket is in use: so tests and coordinators whose
  targets take neither never read the admin's Codex or Google login.
- The Claude proxy carries no git: it runs, and each target gets `claude.sock`, without the git
  proxy, and the git proxy without it. It carries no skills or MCP tools either: those are
  each worker's own tools plugin's, which runs whether or not a coordinator runs the login.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Claude proxy changes also run `python3 tests/claude_proxy.py`, which has an owned worker supervise
the real plugin on synthetic credentials, a stand-in `claude`, and a loopback stand-in API: the
allow list, the token swap, real Claude in socket mode with the Mod in its own network
namespace, refresh, a failed refresh, the plugin's restart, a target's removal, and no token in
any log; sandbox changes run `tests/sandbox_logic.py`, whose sandboxes reach a host model only
through the proxy, and image changes `tests/sandboxes.py`, which runs the image build's check.

Changes to what a coordinator's proxy answers or serves also run
`python3 tests/coordinator_proxies.py`; login changes run `python3 tests/coordinator_logins.py`
(`--harness omp-claude|codex|omp-codex|agy` for one): each real harness through an owned
coordinator on a synthetic login and a stand-in, agy in its own mount and network namespace so
the admin's agy login is neither read nor written.

`tests/sandbox_logic.py` checks a sandbox keeps its own login across recreate.
