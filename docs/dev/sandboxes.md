# Sandboxes

Notes for `people::sandboxes`, `crates/provision`, `plugins/provision-*`, `crates/link`. Rules: [people.md](people.md); tests: [people-tests.md](people-tests.md).

## Provisioners

- Only `people::sandboxes::provisioner` in the core names Docker or Podman. The contract is `crates/provision` (docs/plugins.md, "Writing a provisioner").
- `plugins/provision-fake` (`runtime = "fake"`) is tests only: bwrap namespaces over this host's read-only root. Only the `test-hooks` features take it, and only the itest build (`tests/fixtures/build.py`) enables them. Image, network, ownership, and limits are checked only on a real runtime. `VENDETTA_PROVISION_FAKE_PULLS` makes it one that pulls, from the folder `VENDETTA_PROVISION_FAKE_REGISTRY`; `VENDETTA_PROVISION_FAKE_NO_ROOT` one with no root, a disk per sandbox, and sizes, which refuses whatever the contract says such a one must be told.
- `provision-ssh` writes nothing to `~/.ssh`: it uses the owner's agent and known hosts, its master connection in the runtime folder.

## Mounts and images

- Every copy-in, clone-volume, and fetch path asks `Sandbox::mounts()` (false on an SSH host and for `no_binds` runtimes, the VMs); image copies and `save`/`load` ask `remote()`.
- A project keeps the `runtime` it was made with (`projects.json`), else `[sandboxes] runtime`.
- Three image families from one Dockerfile: `sandbox` (containers), `guest` (VM sandboxes), `host`, each with its own tags and registry suffix. Adding `guest`/`host` binaries must not change the sandbox image's files or tags.
- Image currency is the install's, not the running worker's: a pulled image is judged by the installed `vendetta`'s sources, a person's build by the installed file's hash.
- Where this host's home is the image's (`/home/agent`), clone and inbox land in the state volume; `make_mount_points` creates them as the image's user first, since the runtime would make them as root.
- `images.rs` alone says what a sandbox's runtime calls this install's image. A host that `pulls` gets it by push, never `save`/`load`, first of all: before the sandbox is held or reads `updating`, as a refused push changes nothing, and before anyone looks whether it runs and what its agents do, as that changes meanwhile (`pushed_since`). Docker and Podman are never asked for `pulls`: `describe` is `podman info`, minutes on a busy host. `tests/sandbox_calls.py` holds how many runtime calls each command may make. A clone without a container is read with what the host last pulled, never with an image nobody pushed. A failed push gets advice only for words that are sure to mean it. A `status` starts nothing there, so a stopped clone reads as not read.

## SSH hosts

- `clone.rs` alone makes a clone that is not mounted; its scripts look for `.git` themselves.
- What deleting a clone or a project's folder loses is `clone.rs`'s `READ`, said by `cli::Left`, for every caller. It asks each repository which commits nothing else has, never kind by kind; a failed read is said so, never "none".
- Whatever deletes a clone goes through `cli::Purge`, which reads it again once its sandbox stopped.
- What is sent in goes through `ssh_hosts::send`: a command inside takes a lost connection for its input's end, so it is told the length first.
- The core runs nothing as root but the copy-in, which asks for "whoever may write `copied`" (docs/plugin-authoring.md, "A runtime without root"). Volumes are the image's user's by `create`'s promise: on an SSH host `oci.rs` chowns them in a throwaway root run just before the container.
- A runtime that cannot chown says whose a volume is, and `volumes_ready` compares before a take-down.
- Whether a stopped sandbox on a host that `pulls` has its clone is read from its folder's `.cloned`, never by a run.
- The image is copied by `save`/`load`; `layers.rs` empties the layers the host holds.
- Read-only folders are copied in when their fingerprint changes. Each holds the fingerprint it was copied for in `.vendetta-copied`, written last; a new link asks inside for it, as a VM that rebooted under the same id has lost `/run`. Branches move as bundles. Sockets never cross: the link carries them.
- An SSH runtime is slow while making a sandbox: on a status timeout a sandbox whose link answers stays running, others keep their last state while one is recreated; only then is one `unavailable`.

## Attached sandboxes

A host running its own Vendetta (`vendetta = true`): only that Vendetta's own sandboxes, through its provisioner. Here an attached sandbox serves no sockets, copies nothing in, skips ownership labels, and never reaps (the host renames `VENDETTA_ATTACH` to `VENDETTA_ATTACHED` inside so its reaper leaves ours alone). Proxies, sharing, project files, and `update-all` leave it out; the CLI refuses what only its host does.

## Attach pane

- Never ends on its own, so a session it alone fills, and the owner's client, survive a stop. Its argv keeps the attach's arguments; `route.rs` finds it by them.
- Every 2 s it execs a replaced installed binary in place (same pid, pty, argv, child); a failed exec keeps the old image.

## Updates

- `vendetta sandbox update-all` is the one entry point for moving sandboxes onto this install's image. A failed job restarts only when it waited for CI's image (`NOT_PUBLISHED`).
- Stopped sandboxes are recreated at once; running ones one at a time once none of their agents is mid-turn, open conversations resumed after (`vendetta agent resume` inside, reading the sandbox's own history). Then unused images go, here and on SSH hosts.
- An agent with no transcript yet is not history: name it as not restored. Declared agents resume too; the reconciler starts nothing of a file the host does not trust.

## Link

- One link per sandbox: `vendetta sandbox-report` inside, through the runtime's Engine API socket (no CLI process per sandbox) or else `exec_command`; JSON lines on `crates/link`'s envelope, the host dialing.
- Each proxied connection is a pipe joined on the host to the socket of that name only, never a path the sandbox names.
- Each pipe direction holds its window unacked at most.
- Any change to the lines or to channel/pipe numbering bumps `LINK_PROTOCOL`.
- A relink's backoff resets only once its events are subscribed: a reporter that says hello and dies still backs off.
- Nothing spins on a refused pipe: the reporter takes 256 connections/s per socket at most; `vendetta mcp-bridge` drops a silently refused connection's token and backs off 1 s, doubling to 30 s, when asking the worker for a caller token.
