# Claude proxy

Rules for `plugins/claude-proxy` (the admin's Claude, Codex, and Antigravity logins) and
`claude_proxy`. Skills and MCP tools are the tools plugin's (`plugins/tools/AGENTS.md`).

## Where things live

- Sockets and the HTTP relay are `crates/socket-proxy`'s (`listen.rs`, `http.rs`), shared with
  the git proxy (`plugins/git-proxy/AGENTS.md`). `codex/` and `agy/` serve `codex.sock` and
  `agy.sock`; `login_proxy.rs` is both's connection loop.
- `claude_proxy`: every target and its login source; `claude_login`: the Settings Logins page.
- `people::login_bridge`: the worker's loopback port for its host's Codex and agy agents.
- `people::sandboxes::proxy_check`: the image build's check of Claude's socket mode.
- Coordinators: `docs/dev/coordinator-proxies.md`.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

### Claude login

- The login never leaves `vendetta-claude-proxy`: it reads only the access token and expiry
  from Claude's credentials file, keeps them in memory, never writes the file, never logs a
  header value or body, and sends the token only to the API.
- Each target has its own socket in a private folder, served into that sandbox alone
  (`/run/vendetta-link/claude`), accepting only this account (`SO_PEERCRED`), connections
  limited per target and per person. It forwards only the allow list: `/v1/messages`,
  `count_tokens`, `/v1/models`, `policy_limits`, and `GET /api/oauth/usage` (omp's meter).
- Only Claude refreshes the login: one minimal `claude -p` (`token::REFRESH_ARGS`; `claude
  auth status` no longer refreshes), once a minute while due, not once per expiry: Claude may
  keep a token minutes from expiry.
- Syncing: only once the owner syncs the `claude` credential (`vendetta secret sync add
  claude`, off by default) do the access token and expiry leave the plugin, as a C13 sealed
  version only, never plaintext on a link, in a log, or a file other than Claude's own. Only
  the worker holding the strict `refresh:claude` lease, with its own login, refreshes and
  pushes back (`claude_push`); others never refresh and take the synced version (`claude_sync`,
  control socket only). The refresh token is never synced.
- Every target's Claude runs socket mode with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and
  holds no credentials file. Nothing is copied into a sandbox.
- `policy_limits`: until it loads, Claude refuses its plugins' fetches (the Mod's posts to its
  helper fail, the agent reads unknown), and Claude asks only once per session. So a kept 200
  is served at once, even while the login has lapsed: as is for 10 minutes, then served and
  refreshed behind it on one thread, for up to a day. Only content type and body are kept,
  saved to `claude-proxy-policy.json` (0600) and read back at start.

### Login sources

- Each target's login has one source, this worker's or the coordinator's, never another
  worker's, so one place refreshes it. The target's `claude@own` or `claude@coordinator` entry
  names it (a project's, else its person's, else Everyone's; the admin's projects and `host`
  only their own), else `[claude] login` (`auto`: the coordinator's while joined to one that
  runs the proxy).
- A joined worker's own plugin runs only for targets taking its login. The host's agents on
  this worker's login use its `claude` login directly. A coordinator-sourced target the
  coordinator cannot serve now gets an API error naming why (503, which Claude retries).
- On a coordinator only its proxy refreshes; workers carry their targets' sockets over the
  link as bytes only.

### Codex and Antigravity

- Each follows the host's Claude login source, but `auto` gives an agent this worker's own of a
  login the coordinator said it has none of (`claude_proxy::coordinator_has`, kept in
  `coordinator/proxy-logins.json`; null in its report says nothing). The `host` target still
  asks for all three, or a later sign-in there would never be told. Only while `host` takes the coordinator's login
  does the worker launch them on the bridge, added at launch, never kept. The bridge binds
  127.0.0.1 only and drops a connection whose first request lacks its key.
- Codex: placeholder `CODEX_ACCESS_TOKEN` (`at-vendetta-…`, kept 0600) and `-c` base URLs. The
  proxy reads only token, account, and plan from `auth.json`, never writes it (Codex's
  `app-server` refreshes it, only on the coordinator), answers `whoami` itself, declines the
  WebSocket (426), and forwards only `POST /backend-api/codex/responses` and
  `responses/compact`, `GET /backend-api/codex/models`, `GET /backend-api/wham/usage`.
- agy: `CLOUD_CODE_URL`, `USER_INFO_OVERRIDE_URL`, `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, and the
  key (`vendetta-agy-…`) in agy's token file with a far expiry, so agy never refreshes it. A
  token file holding another login is never touched (agy then runs on it, unbridged); the key
  leaves once the host takes its own login. The proxy reads only token and expiry, never
  writes the keyring or file, and forwards only `POST /v1internal:METHOD` for `agy::METHODS`
  and `GET /userinfo`.
- A target gets Codex and agy only where its `codex` and `agy` flags say: the host's agents
  always, a sandbox only by its own sharing entry, never by being shared Claude. The plugin
  binds those sockets and reads those logins only while some target gets them, and refreshes
  one only while its socket is in use, so tests and coordinators that need neither never read
  the admin's Codex or Google login.

### Independence

- The Claude proxy carries no git, skills, or MCP tools: it runs, and targets get
  `claude.sock`, without the git proxy or tools plugin, and they without it.

## Validation

Integration tests run at Deploy, not in the gate: `python3 tests/run.py --tier deploy
FILE...` lists those a change needs; run them by hand through `tests/slot --integration`.
`tests/coordinator_logins.py --harness omp-claude|codex|omp-codex|agy` runs one harness.
