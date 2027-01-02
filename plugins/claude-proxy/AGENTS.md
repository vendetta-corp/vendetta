# Claude proxy

`plugins/claude-proxy` (the admin's Claude, Codex, and Antigravity logins) and
`claude_proxy`.

## Where things live

- Sockets and the HTTP relay are `crates/socket-proxy`'s (`listen.rs`, `http.rs`), shared with
  the git proxy (`plugins/git-proxy/AGENTS.md`). `codex/` and `agy/` serve `codex.sock` and
  `agy.sock`; `login_proxy.rs` is both's connection loop.
- Coordinators: `docs/dev/coordinator-proxies.md`.

## Behavior to preserve

### Claude login

- The login never leaves `vendetta-claude-proxy`: it reads only the access token and expiry from
  Claude's credentials file or Mac keychain item, keeps them in memory, never writes either, never
  logs a header value or body, and sends the token only to the API. Of the answers' headers it keeps
  the plan's limits (`limits.rs`), only while `.claude.json` names the same account and organization
  (their ids are all that is read there).
- Each target has its own socket in a private folder, served into that sandbox alone
  (`/run/vendetta-link/claude`), accepting only this account (`SO_PEERCRED`), connections
  limited per target and per person. It forwards only `forward::ALLOWED`.
- Only Claude refreshes the login: one minimal `claude -p` (`token::REFRESH_ARGS`; `claude auth
  status` no longer refreshes), once a minute while due: Claude may keep a token minutes from
  expiry.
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
  is served at once, even while the login has lapsed, and refreshed behind it. Only content type and body are kept,
  saved to `claude-proxy-policy.json` (0600) and read back at start.

### Login sources

- Each target's login has one source, this worker's or the coordinator's, never another
  worker's, so one place refreshes it. The target's `claude@own` or `claude@coordinator` entry
  names it (a project's, else its person's, else Everyone's; the admin's projects and `host`
  only their own), else `[claude] login` (`auto`: the coordinator's while joined to one that
  runs the proxy). Under `auto` the host's agents take a login of their own where the
  coordinator has none (`people::proxies::falls_back`), unless a placement rule denies it.
- "Has none" means it looked: the report's `refresh` is `signed_out`. A locked keychain or
  keyring (`secret-tool search` lists its item, `lookup` just fails) or a file half written
  is `present: false` alone, and the worker keeps what it last knew, over its restart too.
- A joined worker's own plugin serves targets on its login, and is the reserve for the
  coordinator's: renewed though idle, one request a connection. The host's agents on this
  worker's login use its `claude` login directly.

### Codex and Antigravity

- Each follows the host's Claude login source, as set, and falls back on its own (above):
  only while `host` takes the coordinator's login does the worker launch them on the bridge, added at launch, never kept. The bridge binds
  127.0.0.1 only and drops a connection whose first request lacks its key.
- Codex: placeholder `CODEX_ACCESS_TOKEN` (`at-vendetta-…`, kept 0600) and `-c` base URLs. The
  proxy reads only token, account, and plan from `auth.json`, never writes it (Codex's
  `app-server` refreshes it, only on the coordinator), answers `whoami` itself, declines the
  WebSocket, and forwards only `codex::ALLOWED`.
- agy: `CLOUD_CODE_URL`, `USER_INFO_OVERRIDE_URL`, `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, and the
  key (`vendetta-agy-…`) in agy's token file with a far expiry, so agy never refreshes it. A
  token file holding another login is never touched (agy then runs on it, unbridged); the key
  leaves once the host is set to its own login, or an agy starts on its own (also one that fell
  back), which could not sign in beside it; the coordinator's sign-out alone leaves it. The proxy
  reads only token and expiry, never writes the keyring or file, and forwards only `agy::METHODS` and
  `/userinfo`.
- A target gets Codex and agy only where its `codex` and `agy` flags say: the host's agents
  always, a sandbox only by its own sharing entry, never by being shared Claude. The plugin
  binds those sockets and reads those logins only while some target gets them, and refreshes
  one only while its socket is in use.

### Two plugins

- `vendetta-shared-logins` is the same code lending this computer's logins to the fleet
  (`run::Serving`): its own state, policy, and handover files, the fleet's limits. Both may refresh
  one login: each refresh holds that login's lock (`token::refresh_lock`) and reads it again
  first, as a refresh token may be used once only.

### Independence

- It carries no git, skills, or MCP tools (`plugins/tools/AGENTS.md`): it runs, and targets get
  `claude.sock`, without the git proxy or tools plugin, and they without it.

## Validation

`tests/coordinator_logins.py --harness omp-claude|codex|omp-codex|agy` runs one harness.
