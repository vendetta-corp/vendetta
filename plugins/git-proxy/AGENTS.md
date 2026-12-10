# Git proxy

Rules for `plugins/git-proxy` (the admin's git login), `git_proxy`, and `crates/git-proxy`,
which the Claude proxy and the GitHub plugin also use.

## Files

- `plugins/git-proxy`: the `vendetta-git-proxy` plugin, on the admin only: one `git.sock` per target
  (each of the admin's sandboxes and each sandbox of a person who takes the admin's git login) that
  the worker names in `git_proxy` (`git_targets`), and the `gitconfig` beside it, written
  after the socket is served. It reports the hosts it serves and each target's counts
  (`git_report`), which `capabilities` and `vendetta git-proxy status` read, the plugin's
  command (`status.rs`), through the worker's `git_login`.
- `crates/git-proxy`: `git.rs`, a SOCKS5 proxy git reaches by the target's `gitconfig`, forwarding
  only smart-HTTP clone, fetch, and push to `[plugins.git-proxy.hosts]` with a token from a
  `TokenSource` held in memory; `listen.rs`, the per-target sockets (private folder,
  `SO_PEERCRED`, per-target and per-person limits) all three plugins serve on; `http.rs`, the
  HTTP relay under both proxies. The GitHub plugin serves each person's own login with it.
- A target's folder: `sandboxes/NAME/git` for the admin's sandboxes, `people/NAME/targets/git/M` for
  a person's, mounted at `/run/vendetta-git` in that sandbox alone, its `git.sock` served by the
  sandbox's link at `/run/vendetta-link/git`; the image's `/etc/gitconfig`
  includes `/run/vendetta-git/gitconfig`. `people::sandboxes::cli` (`proxies_ready`) makes it
  before the container starts, and the peer method `proxy_target` asks the admin for a person's.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The admin's git login never leaves `vendetta-git-proxy`: its token comes from the configured
  `TokenSource` (run as the admin, with the host's `env` and the session bus), is held in memory
  only, never written or logged, and goes only to `https://HOST` for a configured host. A target
  reaches it only through its own `git.sock`, in a private folder, served into that sandbox alone
  by its link (at `/run/vendetta-link/git`),
  accepting only this account (`SO_PEERCRED`), connections limited per target and per person. It
  forwards only git's smart-HTTP clone, fetch, and push for `OWNER/REPO` (no push with
  `push = false`), drops the client's credentials and the host's cookies, and never answers
  `401`. A sandbox's `/etc/gitconfig` includes the mounted one; a person with `--git own` gets
  none.
- On a coordinator (owner, #53, #54, `docs/dev/coordinator-proxies.md`) it serves each
  worker's targets as that worker gives them (its host, sandboxes, and the people's
  sandboxes its sharing gives Git), the token on the coordinator's host only; a joined
  worker mirrors each target's `git.sock` and `gitconfig`, carrying bytes over its link,
  and runs no git proxy of its own.
- The git proxy and the Claude proxy are independent: each runs, and each target gets its folder
  and socket, without the other. A person's sandbox never fails to start because the admin's git
  proxy is off: its folder is made empty and served once the plugin runs.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Git proxy changes also run `python3 tests/git_proxy.py`, which has an owned worker supervise the
real plugin, without the Claude proxy, on a synthetic token command and a loopback stand-in git
host (`git http-backend` behind a Basic login check): real git clones, lists, and pushes through a
target's `git.sock` by https and ssh remotes, a `push = false` host, refusals that never reach the
host, the host's cookies kept back, a rotated token loaded again, a failing token command, the
status, the target's removal, and no token in any log; `tests/sandbox_logic.py` pushes from inside a
sandbox, `tests/sharing.py` makes a person's sandbox a target, and `tests/instances.py` checks the
git step. `crates/git-proxy` changes also run `python3 tests/github.py` and
`python3 tests/claude_proxy.py`, whose plugins serve on it, and
`python3 tests/coordinator_proxies.py`, a coordinator's.
