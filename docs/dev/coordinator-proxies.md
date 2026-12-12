# Coordinator: proxies

The Claude proxy and the git proxy beside the coordinator (Forgejo #53, #54): the owner's
logins live on the coordinator's host, and every enrolled worker's agents, sandboxes,
and people's sandboxes reach them over its link. Shared skills and MCP tools are each
worker's own tools plugin's (`plugins/tools/AGENTS.md`), which runs joined or not. The
coordinator itself, its link, and its routing: `coordinator.md`, read first. The
proxies themselves: `plugins/claude-proxy/AGENTS.md`, `plugins/git-proxy/AGENTS.md`.

## Behavior to preserve

These rules are the owner's (2026-11-29): change them only when asked.

- The proxies run beside the coordinator, which holds the logins; no worker needs a login of
  its own, and only the coordinator's proxy refreshes
  the coordinator's Claude login. A worker joined to a coordinator that runs a proxy runs
  none of its own (its plugin waits in `standby`, whatever its config says), except the
  Claude proxy while any of its targets takes this worker's own login (owner, 2026-12-01:
  `[claude] login`, `claude@own`; `plugins/claude-proxy/AGENTS.md`), which then serves
  those alone; joined to no coordinator, or to one that runs no proxy, it keeps its own as
  before.
- Code that runs on both is one copy (owner, 2026-11-29). Who gets what is each worker's:
  its people, sharing store, resolver, and sandboxes never move. The coordinator asks each
  linked worker what its own proxy would ask (`proxy_call`), answered by the same
  handlers, and passes the answer on with ids, people, and folders wrapped as that
  worker's; reports, own names, and reloads go back to the worker they are of.
- Each worker's target is one on the coordinator (`worker:ID` for its host,
  `worker:ID/INNER` for each sandbox and person's sandbox; person `worker:ID` or
  `worker:ID/NAME`, limited on its own), its folder `p/KEY`. A pipe a worker opens names
  one of its own targets and a socket of it (`claude.sock`, `codex.sock`, `agy.sock`, `git.sock`), and joins that folder's socket only, never another worker's or
  a path the worker names.
- A worker mirrors each of its targets' folders into the one its own proxy would use
  (host: `coordinator/proxies/`; sandboxes and people's sandboxes as before): the
  `gitconfig` copied whole, sockets bound 0600 in 0700 folders, this account only; the
  tools plugin's `shared/` there is never the mirror's. Across link drops and restarts
  the git sockets stay (`coordinator/proxy-sockets.json`), and a connection while unlinked
  ends at once. Leaving removes them. `claude.sock` is bound only for targets whose login
  is the coordinator's, from the worker's own targets every 2 s (`watch`), at once and
  linked or not, so an agent started just after the link finds it (#417). Linked to a
  coordinator that runs the proxy, a connection is piped there once its folder there has
  the socket, waiting up to 10 s for that (`PROXY_TOLD`); else, and while it cannot serve
  (not joined, unlinked, no proxy), it is answered with an API error saying why. A socket is removed only if it is
  still the one bound (by inode), so the worker's own proxy taking a target over keeps its
  own.
- A worker keeps a proxy's reports only from the side that runs it for it now, and forgets
  them when it moves either way; the Claude proxy's two sides' reports are kept apart, each
  for its own targets.
- `codex.sock` and `agy.sock` are bound beside `claude.sock` for the targets whose `codex`
  and `agy` flags are set (`host` alone for now), and Codex and agy reach them through the
  worker's loopback bridge (`people::login_bridge`), which their TCP-only clients
  need; started once the host is listed, its port and keys kept for agents already running.
- The fleet's Antigravity login may be a worker's own (owner, 2026-12-12): with
  `[plugins.claude-proxy] agy_worker = "NAME"` in `coordinator.toml`, the coordinator's
  plugin gets no target's `agy` and never reads a Google login on its host; each worker's
  `agy.sock` pipe (told as served for every target with `agy`) is piped on to that worker's
  link (`AGY_FLEET`), whose own Claude proxy serves it on its own login from the
  `fleet-agy` target, reading and refreshing that login there alone.
- Agents it starts on its host get Claude's socket mode, or omp's routed base URLs, its
  Antigravity models on `agy.sock` (`plugins/harness-omp/AGENTS.md`), or Codex's placeholder and base URLs to the bridge, or
  agy's Cloud Code URL on it and its key in agy's token file,
  while `host` takes the coordinator's login, and an
  include of the `gitconfig` in their launch environment, added at launch and never kept
  in the saved launch.
- Only bytes and the proxies' own files cross: a worker never holds a token or a shared
  server's definition; the coordinator's proxy adds them.

## Files

- `coordinator::proxies`: what `coordinator.toml` runs (`offered`), the plugins'
  calls (`answer`: targets, reports, own names, `service_call`, `people`, each from the
  workers), the wrapping, the socket a pipe joins (`socket`), and the folders each link
  tells its worker (`Told`, `proxy_folders`, scanned every second).
- `base::link`: pipes on the link (`open_pipe`, `join_pipe`, at most `PIPES`)
  and `drive`'s wait on the socket and a wake fd, so a queued line goes out at once.
- `base::proxies`: the coordinator's word (`told`) and the mirror's folder (`dir`);
  `src/worker/proxies.rs`: `proxy_call`, `elsewhere` (the supervisor's standby), the mirror (`folders`, `mirror`), the sockets and their accept
  threads (`sync`, from the link's thread), and a host launch's environment
  (`launch_environment`).
- `claude_proxy`, `git_proxy`: the worker's targets, with its host's while
  the coordinator runs that proxy.
- `plugins/claude-proxy`, `plugins/git-proxy`: on a coordinator
  (`VENDETTA_COORDINATOR_PLUGIN`), larger limits per target.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`fleet_tests::proxies`: a joined worker's login sockets before the coordinator's word on them.
`python3 tests/coordinator_proxies.py`: an owned coordinator with the real proxies on a
synthetic Claude login and git token, stand-in API and git host, and an owned worker with
proxy tables of its own on other logins: alone it runs them, joined they stand by; its
sockets and their modes, a request with the coordinator's token, git clone and push
through the `gitconfig`, two people's sandboxes taking Claude and git as its sharing gives
them, many connections past a pipe's window, the coordinator down and back, leaving (its
own proxies serve its people's sandboxes again), and no token on the worker or in a log.
Each target's source: ana's on the worker's own login while joined (its own Claude proxy
running for her alone, bo's and the host's on the coordinator's, `claude-proxy status`
naming each), the coordinator down answering its targets with an API error while ana's
keeps working, back on the default, and, left, the host set to the coordinator's refused
as not joined. It prints CPU and memory. `python3 tests/shared_tools.py --coordinator`: every shared
skill and MCP tool check on a worker joined to an owned coordinator that runs the Claude
proxy, its own tools plugin serving them.
