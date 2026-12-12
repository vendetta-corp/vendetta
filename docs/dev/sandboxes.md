# Sandboxes

Read with people.md, which points here. File notes for sandboxes (`people::sandboxes`, `crates/provision`, `plugins/provision-*`, `crates/link`). Their rules and tests are in [people.md](people.md) and [people-tests.md](people-tests.md).

## Files

- `people::sandboxes::provisioner`: the sandbox's provisioner as the core calls it
  (`[sandboxes] runtime`): each sandbox's spec (mounts, labels, limits), the image's
  programs, and the argvs of the link, attach panes, shells, and builds. Nothing else in
  the core names Docker or Podman. `crates/provision` is the contract (docs/plugins.md,
  "Writing a provisioner"): its wire types, `Driver` (one run per call, its process group
  killed past the deadline), and `run`, a provisioner's `main`. `plugins/provision-docker`
  is Docker and rootless Podman both, through the CLI subset they share;
  `plugins/provision-podman` is its Podman binary, and `plugins/provision-ssh` an SSH host's, over
  SSH (`provision-docker/src/ssh.rs`: the owner's agent and known hosts, a master connection in
  the runtime folder, nothing written to `~/.ssh`). `plugins/provision-fake` is the tests'
  (`runtime = "fake"`, not shipped): a sandbox is the image's entrypoint run by bwrap in its own
  namespaces over this host's read-only root, its image the build context's programs and the
  Dockerfile's `sandbox` stage's environment, `exec` a `setns` through a pidfd; it passes on
  every `VENDETTA_TEST_*` variable; people's sandboxes run on it when `VENDETTA_TEST_PEOPLE_RUNTIME=fake`
  (`provisioner::people`). Only the `test-hooks` features take either, and only the itest build
  (`tests/fixtures/build.py`) enables them and builds the fake. `tests/sandbox_logic.py` runs on it; image, network,
  ownership, and limits stay with `tests/sandboxes.py` on a real runtime.
- `people::sandboxes` `Sandbox`: `remote()` is an SSH host (the image lives
  there), `mounts()` whether anything of this host is mounted: false on an SSH host and for a
  runtime whose `describe` says `no_binds` (the VMs; `provisioner::no_binds`, cached per
  runtime). Every copy-in, clone-volume, and fetch path asks `mounts()`; image copies and
  `save`/`load` ask `remote()`. A project keeps its `runtime` (`projects.json`), else
  `[sandboxes] runtime`'s when made; `Runtime::for_sandbox` reads it, and a VM runtime gets
  `[vms]` as its `settings`. Image families: `sandboxes/image.json` (the container image),
  `sandboxes/image-guest.json` (VM sandboxes, the Dockerfile's `guest` target), and
  `hosts/image.json` (`host`), each with its own tags and registry suffix, built
  from the whole Dockerfile: a container runtime builds its default stage (`sandbox`), a VM
  provisioner's `build_command` the `guest` stage, and a host image goes through the host
  contract's `build_command` (`Runtime::host_image`), its other image calls the sandbox ones. A local build's context and install hash follow its `cli::Target`: `guest` adds the
  installed `vendetta-guest`, `host` also `vendetta-provision-podman`; the sandbox's files are
  unchanged, so are its tags. Currency is the install's, never the running worker's: once an
  install replaces the worker's binary, a pulled image is judged by the installed `vendetta`'s
  sources (its hidden `sandbox image sources`), and a person's build by the installed file's
  hash (`sharing::installed_build`). `runtimes.rs`: `sandbox_runtimes`.
- A clone and inbox are bound at their paths here. Where this host's home is the image's
  (`/home/agent`, a host VM's), they land in the sandbox's state volume: `cli.rs`
  `make_mount_points` makes them there as the image's user first, since the runtime would
  make the folders as root. Inside, `refuse_clone` lets through the sandbox's own clone
  (`VENDETTA_PROJECT_DIR`, resolved, no `..`) and nothing else under its state's `sandboxes`.
- `people::sandboxes::ssh_hosts`: sandboxes on an SSH host (`[hosts]`, a project's `host`):
  nothing of this host is mounted there; before each container is made, its volumes are
  given back to the image's user as root in a throwaway run (an earlier one may have written
  them in another user mapping). The image is copied (`save` into the SSH host's
  `load`) and the host's id of it recorded (`sandboxes/hosts.json`), the clone is a volume made
  inside from a bundle, the folders a sandbox on this host mounts read-only are copied in as root
  whenever their fingerprint changes (the link supervisor checks), and branches move as
  bundles. Sockets never: the link carries them. `layers.rs` empties, in the save's tar
  stream as it passes, each layer file the host's `images` already hold (both runtimes name an
  uncompressed layer's file by its digest: `HEX.tar`, `blobs/sha256/HEX`; one named otherwise
  crosses whole), so an SSH host gets only what it lacks from one save; one that refuses that
  stream gets the whole image.
- `people::sandboxes::attached`: sandboxes of a host running its own Vendetta
  (`vendetta = true`; Forgejo #42): `sandbox attach` records one (`origin: attached`, its
  clone as the host names it), `detach` forgets it, and `sandbox attached …` is the host's
  side, which `provision-ssh`'s attached mode (`plugins/provision-ssh/src/attached.rs`)
  runs over SSH: only that Vendetta's own sandboxes, through its own provisioner. Here an
  attached sandbox's container name is its project's; its link serves no sockets (the
  host's link does), copies nothing in, skips the ownership labels, never reaps (the host
  renames an attach pane's `VENDETTA_ATTACH` to `VENDETTA_ATTACHED` inside, so its
  reaper leaves ours alone), and reads its records by its own ids; proxies, sharing,
  project files, and `update-all` leave it out, and the CLI refuses what only its host does.
- `people::sandboxes::attach`: the host's attach pane (`vendetta sandbox attach-pane NAME --
  ARGV`): the runtime's attach run again whenever the sandbox runs again, a placeholder
  meanwhile; it never ends on its own, so a session it is the only pane of, and the
  owner's client, survive a stop (tmux's `detach-on-destroy`). Its argv keeps the attach's
  arguments, by which `route.rs` finds it. Every 2 s it checks for an install that replaced
  its binary and execs the installed one in place (same pid, pty, argv), handing over the
  running attach, its child still, or the placeholder (`VENDETTA_ATTACH_PANE_CHILD`); a
  failed exec keeps the old image. `stale_panes` finds the panes of this state directory
  still on a replaced binary (builds before this, `machine attach-pane` too) for `notify
  status`. Test: `tests/attach_pane_install.py`.
- `people::sandboxes::updates`: moving every sandbox onto this install's image, the
  one entry point for it: `vendetta sandbox update-all` (the worker's `sandboxes_update_all`,
  a `sandboxes_update` job running `update-all --run`). Whatever updates a worker (the
  coordinator's release apply) calls it after; the worker also starts it itself after an
  install and while a sandbox is behind; a failed job starts again only when it failed at
  its image step waiting for CI's image (`NOT_PUBLISHED`, `starts_again`). Stopped sandboxes are recreated at once, running
  ones one at a time once none of their agents is mid-turn (asked of the worker), their open
  conversations resumed after; then images nothing uses go, here and on SSH hosts. `sandbox
  recreate --stop` resumes the same way. Each is resumed inside, by `vendetta agent resume`
  in the container: its worker reads its own history, which the host's copy trails. An agent with no transcript yet (no
  turn taken) is not history, so it is named as not restored. Declared agents are resumed too: the reconciler
  starts nothing of a file the host does not trust, and one it resumed first reads as back. A recreate
  writes `.updating` (its pid and start time) in the sandbox's folder; while that process
  lives the link reads the sandbox `updating`, whatever the runtime says, and refuses
  writes and starts (`sandbox_updating`).
- `people::sandboxes::link` and `report.rs`: a host's link to each sandbox, `vendetta
  sandbox-report` inside, run through the runtime's Engine API socket the provisioner's
  `endpoint` names (`engine.rs`, the worker holding the exec's stream, no CLI process per
  sandbox) or else its `exec_command` argv, JSON lines (`LINK_PROTOCOL`) on `crates/link`'s
  envelope, the host its dialer: channels to its worker, tmux ops, and its proxy sockets
  (`sockets.rs`): the host scans each target folder's sockets (top
  and `shared/mcp`) and each provider's, and tells the reporter, which serves them under `/run/vendetta-link`; each connection is a pipe
  (`crates/link`) joined on the host to the socket of that name only, never a path the sandbox names.
  Each direction of a pipe holds at most its window unacked, so no side buffers more.
  Any change to these lines or to how either end numbers channels or pipes bumps
  `LINK_PROTOCOL`: the host refuses another at its hello, and a reporter numbering pipes
  in the host's range at its first `connect`, then waits `BACKOFF_MOST` before it tries
  again. A relink's backoff resets only once its events are subscribed, so a reporter that
  says hello and dies backs off as any other. The reporter takes at most 256 connections a
  second per served socket, and `vendetta mcp-bridge` waits, 250 ms doubling to 2 s, after
  a connection that ended before the server said anything: a refused pipe never spins.
  An SSH host's runtime answers slowly while it makes one sandbox: when its status call times out,
  a sandbox whose link still answers stays running, and while another sandbox on that host
  is being recreated the rest keep their last state; only then does a sandbox read
  `unavailable`.
- `people::sandboxes::stats`: `sandbox_stats` for the Resources page: one provisioner
  `stats` call per runtime and SSH host, side by side; a sandbox's CPU as a share of its
  `cpus`, else of this host's cores.
- `crates/link`: either end opens channels and pipes (`Side`); payloads stay opaque to it.
