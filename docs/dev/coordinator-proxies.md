# Coordinator: proxies

The Claude proxy and the git proxy beside the coordinator (Forgejo #53): the owner's logins
live on the coordinator's computer, and every enrolled worker reaches them over its link.
The coordinator itself, its link, and its routing: `coordinator.md`, read first. The
proxies themselves: `plugins/claude-proxy/AGENTS.md`, `plugins/git-proxy/AGENTS.md`.

## Behavior to preserve

These rules are the owner's (2026-11-29): change them only when asked.

- The proxies run beside the coordinator, which holds the logins; no worker needs a login of
  its own, and only the coordinator's proxy refreshes the Claude login. A worker joined to no
  coordinator, or to one that runs no proxy, keeps its own proxies as before.
- Each worker is one target on the coordinator (`worker:ID`, its folder
  `proxies/ID/`), and a pipe a worker opens joins that worker's own socket only, never
  another's or a path the worker names.
- A worker serves `coordinator/proxies/claude.sock`, `git.sock`, and the `gitconfig` naming
  it (0600 in a 0700 folder, this account only) while the coordinator's last welcome says it
  runs them, kept in `coordinator/proxies.json`; across link drops and restarts the sockets
  stay, and a connection while unlinked ends at once. Leaving removes them.
- Its machines reach them through their links, at the names its own proxies would have
  (`claude/claude.sock`, `git/git.sock`), and its own proxies serve those machines what is
  shared only; people's machines keep the worker's own proxies.
- Agents it starts on its host get Claude's socket mode and an include of the `gitconfig`
  in their launch environment, added at launch and never kept in the saved launch.
- Only bytes cross: a worker never holds a token; the coordinator's proxy adds it.

## Files

- `src/coordinator/proxies.rs`: what `coordinator.toml` runs (`offered`), each worker's
  target folder and the socket a pipe joins (`socket`), and `serve`, the coordinator's own
  answers to the proxy plugins' control calls.
- `src/coordinator/link.rs`: pipes on the link (`open_pipe`, `join_pipe`, at most `PIPES`)
  and `drive`'s wait on the socket and a wake fd, so a queued line goes out at once.
- `src/worker/proxies.rs`: the coordinator's word, the local sockets and their accept
  threads (`sync`, from the link's thread), a machine's sockets and `gitconfig`
  (`machine_sockets`), and a host launch's environment (`launch_environment`).
- `plugins/claude-proxy`, `plugins/git-proxy`: on a coordinator
  (`VENDETTA_COORDINATOR_PLUGIN`), larger limits per target, since each is a whole worker.

## Validation

`python3 tests/coordinator_proxies.py`: an owned coordinator with the real proxies on a
synthetic Claude login and git token, stand-in API and git host, and an owned worker with no
login: its sockets and their modes, a request with the coordinator's token, git clone and
push through the `gitconfig`, many connections past a pipe's window, the coordinator down
and back, leaving, and no token on the worker or in a log. It prints CPU and memory.
