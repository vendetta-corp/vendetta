# Coordinator: proxies

The Claude and git proxies beside the coordinator: the owner's logins live on the coordinator's
host, and every enrolled worker's agents and sandboxes reach them over its link. Shared skills and
MCP tools are each worker's own tools plugin's (`plugins/tools/AGENTS.md`). Read `coordinator.md`
and `plugins/{claude-proxy,git-proxy}/AGENTS.md` first.

## Behavior to preserve

These rules are the owner's: change them only when asked.

- Only the coordinator's proxy refreshes the coordinator's Claude login. A worker joined to a
  coordinator that runs a proxy runs none of its own (its plugin waits in `standby`), except the
  Claude proxy while any of its targets takes this worker's own login (`[claude] login`), which
  then serves those alone.
- Code that runs on both is one copy. Who gets what is each worker's: its people, sharing store,
  resolver, and sandboxes never move. The coordinator asks the worker (`proxy_call`, the same
  handlers) and wraps ids, people, and folders as that worker's.
- Each worker target is one on the coordinator (`worker:ID`, `worker:ID/INNER`), folder `p/KEY`. A
  pipe names one of the worker's own targets and a socket of it, and joins that folder's socket
  only, never another worker's or a path the worker names. Until that proxy has asked the worker
  its targets (a coordinator just started), any target of its own joins, waiting for the proxy to
  bind there (`PIPE_CONNECT`).
- The worker mirrors each target's folder: `gitconfig` copied whole, sockets 0600 in 0700 folders,
  this account only; the tools plugin's `shared/` is never the mirror's. Git sockets stay across
  link drops and restarts; a connection while unlinked ends at once. Leaving removes them.
- The worker keeps the coordinator's whole word (`Word`), said once a link, for targets it does
  not know yet too (a person's sandboxes, until their worker lists them); `refresh` serves those
  it has. A listener handed over waits for its target while the word names it, or none came yet.
- Unreadable config: your own sandboxes stay as last read; people, sharing, and logins are read
  live, so one taken away goes at once. Unreadable people or sharing: no person's sandbox is
  served, yours git alone, the host as before; the worker's own proxy runs or not as it did.
  An unreadable `gitconfig` is told once it reads.
- `claude.sock` is bound only for targets whose login is the coordinator's, linked or not. A
  connection waits up to 30 s (`PROXY_TOLD`) for the link and the coordinator's folder to have the
  socket, then is answered with an API error saying why.
- Only the socket bound is removed (`SocketFile`): a proxy taking over keeps its own and `gitconfig`.
- A worker keeps a proxy's reports only from the side running it now, the Claude proxy's two apart.
- Codex and agy are TCP-only: they go through the worker's loopback bridge (`people::login_bridge`).
- `people::proxies::launch_environment` is never kept in the saved launch.
- Only bytes and the proxies' own files cross: a worker never holds a token or a shared server's
  definition; the coordinator's proxy adds them.

## Where things live

- `coordinator::proxies`: what `coordinator.toml` runs, its plugins' calls.
- `src/worker/proxies.rs`: `proxy_call`, standby, the mirror, the sockets.
