# Forges

Issues and pull requests from GitHub, GitLab, and Forgejo as a [plugin page](plugin-ui.md),
with open pulls' CI and review. Config: [plugins](../plugins.md#forges),
[keys](../configuration-keys.md).

- `crates/forge`: `Item`, `PullStatus`, the `Forge` trait, `parse_remote`, the refresh
  policy (`poll`), `fake`. No HTTP.
- `plugins/forges`: one module per forge (`github.rs`, `gitlab.rs`, `forgejo.rs`), made in
  `main.rs`'s `make`; shared HTTP in `http.rs`; `projects.rs`, `cache.rs`, `page.rs`.
- `plugins/github` keeps the github.com login and serves `github.token`
  (`{token, host, account}`) to plugin `forges` only.

## Tokens

- GitLab and Forgejo tokens come from the host's `token` (`{command}`, `{env}`, or
  `{secret}` read with `secret_config` at `["hosts", N, "token"]`) and live in memory only:
  loaded on first use and again after a `401`. A host without `token` is not read.
- GitHub without `token` asks the github plugin's `token` service on its own connection,
  on first use and after a `401` (each minute while failing), and never stores it. That
  plugin must serve the same host; its `api` is not followed (set the forges host's `api`
  for a stand-in).
- No token, header, or response body reaches a log, the page, the cache, or state.
- Each person's worker runs its own copy with their own connections.

## HTTP

GitLab and Forgejo can't sort closed after open, so each kind is two lists (`read_chains`).

## Projects and repos

Projects are `list_tmux_sessions`' `{tmux_session_name, cwd}`, asked on a new connection
each time: a connection opened before the tmux terminal plugin started never lists its
sessions. A repo two projects name goes to the first by name. Only repos on a configured
host are read; `repos` adds more with no project.

## Pages

[Forges: pages](forges-pages.md).

## Tests

`tests/forges.py` runs the real plugin against a loopback stand-in per forge (`FORGES`,
one `StandIn` subclass each). Timers: `VENDETTA_TEST_FORGE_MIN_REFRESH_MS`,
`VENDETTA_TEST_FORGE_SAVE_EVERY_MS`.
