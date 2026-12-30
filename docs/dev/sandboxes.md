# Sandboxes

`people::sandboxes`, `crates/provision`, `plugins/provision-*`, `crates/link`. Rules: [people.md](people.md); tests: [people-tests.md](people-tests.md).

## Provisioners

- Only `people::sandboxes::provisioner` in the core names Docker or Podman. The contract is `crates/provision` (docs/plugins.md, "Writing a provisioner").
- `plugins/provision-fake` (`runtime = "fake"`) is tests only: bwrap namespaces over this host's read-only root. Only the `test-hooks` features take it, and only the itest build (`tests/fixtures/build.py`) enables them. Image, network, ownership, and limits are checked only on a real runtime.
- `provision-ssh` writes nothing to `~/.ssh`: it uses the owner's agent and known hosts, its master connection in the runtime folder, opened by `Ssh::open`, never by a client.

## Mounts and images

- Every copy-in, clone-volume, and fetch path asks `Sandbox::mounts()` (false on an SSH host and for `no_binds` runtimes, the VMs); image copies and `save`/`load` ask `remote()`.
- A project keeps the `runtime` it was made with (`projects.json`), else `[sandboxes] runtime`.
- Three image families from one Dockerfile: `sandbox` (containers), `guest` (VM sandboxes), `host`, each with its own tags and registry suffix. Adding `guest`/`host` binaries must not change the sandbox image's files or tags.
- Image currency is the install's, not the running worker's: a pulled image is judged by the installed `vendetta`'s sources, a person's build by the installed file's hash.
- Where this host's home is the image's (`/home/agent`), clone and inbox land in the state volume; `make_mount_points` creates them as the image's user first, since the runtime would make them as root.

## SSH hosts

- `clone.rs` alone makes a clone that is not mounted; its scripts look for `.git` themselves.
- What deleting a clone, `~/projects`, chats or a project's folder loses is `clone.rs`'s `READ`, said by `cli::Left`. It asks each which commits nothing else has, never kind by kind; a failed read is said so, never "none".
- Whatever deletes a clone goes through `cli::Purge`, which reads it again once its sandbox stopped.
- What is sent in goes through `ssh_hosts::send`: a command inside takes a lost connection for its input's end, so it is told the length first.
- Before each container is made, its volumes are chowned back to the image's user in a throwaway root run.
- The image is copied by `save`/`load`; `layers.rs` empties the layers the host holds.
- Read-only folders are copied in when their fingerprint changes; branches move as bundles. Sockets never cross: the link carries them.
- An SSH runtime is slow while making a sandbox: on a status timeout a sandbox whose link answers stays running, others keep their last state while one is recreated; only then is one `unavailable`.

## Attached sandboxes

A host running its own Vendetta (`vendetta = true`): only that Vendetta's own sandboxes, through its provisioner. Here an attached sandbox serves no sockets, copies nothing in, skips ownership labels, and never reaps (the host renames `VENDETTA_ATTACH` to `VENDETTA_ATTACHED` inside so its reaper leaves ours alone). Proxies, sharing, project files, and `update-all` leave it out; the CLI refuses what only its host does.

## Attach pane

- Never ends on its own, so a session it alone fills, and the owner's client, survive a stop. Its argv keeps the attach's arguments; `route.rs` finds it by them.
- Every 2 s it execs a replaced installed binary in place (same pid, pty, argv, child); a failed exec keeps the old image.

## Updates

- `vendetta sandbox update-all` is the one entry point for moving sandboxes onto this install's image. A failed job restarts only when this install's image could not be pulled (`NOT_PUBLISHED`).
- Stopped sandboxes are recreated at once; running ones one at a time once none of their agents is mid-turn, open conversations resumed after (`vendetta agent resume` inside, reading the sandbox's own history). Then unused images go, here and on SSH hosts.
- An agent with no transcript yet is not history: name it as not resumed. Declared agents resume too; the reconciler starts nothing of a file the host does not trust.

## Link

- One link per sandbox: `vendetta sandbox-report` inside, through the runtime's Engine API socket (no CLI process per sandbox) or else `exec_command`; JSON lines on `crates/link`'s envelope, the host dialing.
- Each proxied connection is a pipe joined on the host to the socket of that name only, never a path the sandbox names.
- Any change to the lines or to channel/pipe numbering bumps `LINK_PROTOCOL`.
- A relink's backoff resets only once its events are subscribed: a reporter that says hello and dies still backs off.
- Its chats' transcripts are copied out part by part (`sandboxes/chats.rs`), never while nothing changed, on a thread of their own: a sandbox that doesn't answer costs one bounded call, then a backoff. The store (`agents::message_log::sandboxes`) takes every byte as untrusted: no name or path from inside is used as one, each field and each total is bounded, and a transcript written anew begins another copy.
- The log files a sandbox's conversation by its whole wrapped key (`logged_identity`), so an id made inside never names another's chat. Its rows are written once: only a call without an end still gets one.
- Messages to a sandbox's Claude are rows of the host's log (`route/saved.rs`, `control::methods::conversation::inbox`): given over the link as `send_message`'s `given`, under the same id for each try. The Mod inside answers for an id it has; a Claude that ended can't, so such a message is settled by the copy of its transcript, whole or after a minute (`may have arrived`).
- A sandbox's process is asked of the link (`saved::runs`, `has_ended`), never of `/proc`: a link that is down says nothing, so nothing is started or given up for it.
- A sandbox its owner stopped (`cli::stopped_ms`, noted before its container stops) is started by no message sent before that; whatever starts or removes it drops the note.
- Nothing said through its link deletes a chat from the log; only the owner's or its manager's Delete does, by the name it was asked with.
- Nothing spins on a refused pipe: the reporter takes 256 connections/s per socket at most; `vendetta mcp-bridge` drops a silently refused connection's token and backs off 1 s, doubling to 30 s, when asking the worker for a caller token.
