# Coordinator: proxies

`shared-logins` (the Claude proxy's code) and `git-proxy` each run on the one computer holding
its grant and serve every worker's agents and sandboxes; the coordinator keeps the targets and
folders and passes connections on unread (`coordinator/proxies.rs`, `worker/proxies/holder.rs`).
Shared skills and MCP tools are each worker's own tools plugin's (`plugins/tools/AGENTS.md`).
Read `coordinator.md` and `plugins/{claude-proxy,git-proxy}/AGENTS.md` first.

## Behavior to preserve

- Security: only the holder at its grant's epoch gets targets, reports to anyone, or a pipe, told
  by the link's identity; a stale holder gets nothing. No worker of a person or a made host holds
  one. The holder joins a pipe only to a socket of the target's own folder.
- A joined computer runs `git-proxy` only under its grant, and its own agents' git goes through
  the coordinator as everybody's. Its Claude proxy runs, table or not, for targets on its own
  login and as the reserve; `shared-logins` serves the fleet's targets alone.
- A `shared-logins` with no login to lend ends, so another computer gets the grant.
- Reserve (`proxies/reserve.rs`): only a connection nobody took is handed over, so no request is
  sent twice. Only for targets that get the owner's login and don't name `claude@coordinator`.
- Who gets what is each worker's, never the coordinator's or the holder's to decide: the
  coordinator asks (`proxy_call`).
- Each worker target is one of the holder's (`worker:ID`, `worker:ID/INNER`), folder `p/KEY`. A
  pipe names one of the worker's own targets and a socket of it; the coordinator wraps it with that
  worker's id, never another's. No holder linked: the pipe is refused, and the worker goes on as it
  does while the coordinator does not answer (reserve, waiting, an error saying why).
- The coordinator keeps the holder's last word on the folders for a worker that links later; a new
  holder's replaces it.
- A coordinator restart keeps requests under way (both pipes are suspended and resumed).
- The worker mirrors each target's folder: `gitconfig` copied whole, sockets 0600 in 0700 folders,
  this account only; the tools plugin's `shared/` is never the mirror's. Git sockets stay across
  link drops and restarts; a connection while unlinked ends at once. Leaving removes them.
- The worker keeps the coordinator's whole word (`Word`), said once a link, for targets it does
  not know yet too; `refresh` serves those
  it has. A listener handed over waits for its target while the word names it, or none came yet.
- Unreadable config: your own sandboxes stay as last read; people, sharing, and logins are read
  live, so one taken away goes at once. Unreadable people or sharing: no person's sandbox is
  served, yours git alone, the host as before. An unreadable `gitconfig` is told once it reads.
- `claude.sock` is bound only for targets whose login is the coordinator's, linked or not. A
  connection waits 1.5 s (`PROXY_RESERVE`) for the coordinator, then takes the reserve; without
  one it waits 30 s (`PROXY_TOLD`), then gets an API error saying why.
- A socket is removed only if still the one bound (by inode): a proxy taking over keeps its own.
- A worker keeps a proxy's reports only from the side serving it, the Claude logins' two apart.
- Codex and agy are TCP-only: they go through the worker's loopback bridge (`people::login_bridge`).
- `people::proxies::launch_environment` is never kept in the saved launch.
- The holder's login's limits, account marks and email are told to the owner's workers only, never a person's.
- Only bytes and the proxies' own files cross: a worker never holds a token or a shared server's
  definition; the holder's proxy adds them.
