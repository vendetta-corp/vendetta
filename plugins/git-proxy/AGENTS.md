# Git proxy

Rules for `plugins/git-proxy` (the admin's git login), `git_proxy`, and `crates/git-proxy`;
their sockets and HTTP relay live in `crates/socket-proxy` (shared with the Claude proxy,
GitHub, and tools plugins).

A target's folder is `sandboxes/NAME/git` (admin's sandboxes) or
`people/NAME/targets/git/M` (a person's), mounted at `/run/vendetta-git`; its `git.sock` is
served by the sandbox's link at `/run/vendetta-link/git`, and the image's `/etc/gitconfig`
includes `/run/vendetta-git/gitconfig`. `people::sandboxes::cli` (`proxies_ready`) makes it
before the container starts.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

- The login never leaves `vendetta-git-proxy`: its token comes from the configured
  `TokenSource` (run as the admin, with the host's `env` and session bus), is held in memory
  only, never written or logged, and goes only to `https://HOST` for a configured host.
- A target reaches it only through its own `git.sock` in a private folder, served into that
  sandbox alone, accepting only this account (`SO_PEERCRED`), connections limited per target
  and per person.
- It forwards only smart-HTTP clone, fetch, and push for `OWNER/REPO` (no push with
  `push = false`), drops the client's credentials and the host's cookies, and never answers
  `401`. A person with `--git own` gets no gitconfig.
- The `gitconfig` is written after the socket is served.
- On a coordinator (`docs/dev/coordinator-proxies.md`) it serves each worker's targets as that
  worker gives them, the token on the coordinator's host only; a joined worker mirrors each
  `git.sock` and `gitconfig` as bytes over its link and runs no git proxy of its own.
- The git and Claude proxies are independent: each runs, and targets get its folder and
  socket, without the other. A person's sandbox never fails to start because the git proxy is
  off: its folder is made empty and served once the plugin runs.
