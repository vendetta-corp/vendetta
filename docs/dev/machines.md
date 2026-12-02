# Machines

Read with people.md, which points here. File notes for container machines (`src/people/machines/`, `crates/provision`, `plugins/provision-*`, `crates/link`). Their rules and tests are in [people.md](people.md) and [people-tests.md](people-tests.md).

## Files

- `src/people/machines/provisioner.rs`: the machine's provisioner as the core calls it
  (`[machines] runtime`): each machine's spec (mounts, labels, limits), the image's
  programs, and the argvs of the link, attach panes, shells, and builds. Nothing else in
  the core names Docker or Podman. `crates/provision` is the contract (docs/plugins.md,
  "Writing a provisioner"): its wire types, `Driver` (one run per call, its process group
  killed past the deadline), and `run`, a provisioner's `main`. `plugins/provision-docker`
  is Docker and rootless Podman both, through the CLI subset they share;
  `plugins/provision-podman` is its Podman binary, and `plugins/provision-ssh` a box's, over
  SSH (`provision-docker/src/ssh.rs`: the owner's agent and known hosts, a master connection in
  the runtime folder, nothing written to `~/.ssh`).
- `src/people/machines/boxes.rs`: machines on a box (`[machines.boxes]`, a project's `box`):
  nothing of this computer is mounted there; before each container is made, its volumes are
  given back to the image's user as root in a throwaway run (an earlier one may have written
  them in another user mapping). The image is copied (`save` into the box's
  `load`) and the box's id of it recorded (`machines/boxes.json`), the clone is a volume made
  inside from a bundle, the folders a local machine mounts read-only are copied in as root
  whenever their fingerprint changes (the link supervisor checks), and branches move as
  bundles. Sockets never: the link carries them. `layers.rs` empties, in the save's tar
  stream, each layer file the box's `images` already hold (the archive's `manifest.json`
  and config say which file is which layer), so a box gets only what it lacks; a box that
  refuses that stream gets the whole image.
- `src/people/machines/attached.rs`: machines of a box running its own Vendetta
  (`vendetta = true`; Forgejo #42): `machine attach` records one (`origin: attached`, its
  clone as the box names it), `detach` forgets it, and `machine attached …` is the box's
  side, which `provision-ssh`'s attached mode (`plugins/provision-ssh/src/attached.rs`)
  runs over SSH: only that Vendetta's own machines, through its own provisioner. Here an
  attached machine's container name is its project's; its link serves no sockets (the
  box's link does), copies nothing in, skips the ownership labels, never reaps (the box
  renames an attach pane's `VENDETTA_ATTACH` to `VENDETTA_ATTACHED` inside, so its
  reaper leaves ours alone), and reads its records by its own ids; proxies, sharing,
  project files, and `update-all` leave it out, and the CLI refuses what only its box does.
- `src/people/machines/attach.rs`: the host's attach pane (`vendetta machine attach-pane NAME --
  ARGV`): the runtime's attach run again whenever the machine runs again, a placeholder
  meanwhile; it never ends on its own, so a session it is the only pane of, and the
  owner's client, survive a stop (tmux's `detach-on-destroy`). Its argv keeps the attach's
  arguments, by which `route.rs` finds it.
- `src/people/machines/updates.rs`: moving every machine onto this install's image, the
  one entry point for it: `vendetta machine update-all` (the worker's `machines_update_all`,
  a `machines_update` job running `update-all --run`). Whatever updates a worker (the
  coordinator's release apply) calls it after; the worker also starts it itself after an
  install and while a machine is behind. Stopped machines are recreated at once, running
  ones one at a time once none of their agents is mid-turn (asked of the worker), their open
  conversations resumed after; then images nothing uses go, here and on boxes. A recreate
  writes `.updating` (its pid and start time) in the machine's folder; while that process
  lives the link reads the machine `updating`, whatever the runtime says, and refuses
  writes and starts (`machine_updating`).
- `src/people/machines/link.rs` and `report.rs`: a host's link to each machine, `vendetta
  machine-report` inside, run through the runtime's Engine API socket the provisioner's
  `endpoint` names (`engine.rs`, the worker holding the exec's stream, no CLI process per
  machine) or else its `exec_command` argv, JSON lines (`LINK_PROTOCOL`) on `crates/link`'s
  envelope, the host its dialer: channels to its worker, tmux ops, and its proxy sockets
  (`sockets.rs`): the host scans each target folder's sockets (top
  and `shared/mcp`) and each provider's, and tells the reporter, which serves them under `/run/vendetta-link`; each connection is a pipe
  (`crates/link`) joined on the host to the socket of that name only, never a path the machine names.
  Each direction of a pipe holds at most its window unacked, so no side buffers more.
  Any change to these lines or to how either end numbers channels or pipes bumps
  `LINK_PROTOCOL`: the host refuses another at its hello, and a reporter numbering pipes
  in the host's range at its first `connect`, then waits `BACKOFF_MOST` before it tries
  again. A relink's backoff resets only once its events are subscribed, so a reporter that
  says hello and dies backs off as any other. The reporter takes at most 256 connections a
  second per served socket, and `vendetta mcp-bridge` waits, 250 ms doubling to 2 s, after
  a connection that ended before the server said anything: a refused pipe never spins.
  A box's runtime answers slowly while it makes one machine: when its status call times out,
  a machine whose link still answers stays running, and while another machine on that box
  is being recreated the rest keep their last state; only then does a machine read
  `unavailable`.
- `src/people/machines/stats.rs`: `machine_stats` for the Resources page: one provisioner
  `stats` call per runtime and box, side by side; a machine's CPU as a share of its
  `cpus`, else of this computer's cores.
- `crates/link`: either end opens channels and pipes (`Side`); payloads stay opaque to it.
