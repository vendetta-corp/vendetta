# People, sharing, sandboxes, and providers: tests

The checks for `docs/dev/people.md`'s area, beyond `tests/map.toml`'s.

Sharing changes also run `python3 tests/sharing.py`, which has the admin's owned worker and two
people added by `vendetta people add` (`tests/people.py`) with an owned sandbox: shares, roles, the sender
line, revocation, a link's raw caller, the sharer's worker going away, `sharing_set` on each target and
its refusals, and the overview's shape against the shared fixture.
The store and resolver run in process: `world::sharing_store` (a scripted plugin's proxy report,
a registry-only person: writes, refusals, agents' rights, the resolver per target, the proxy's
targets, lock contention, a store written elsewhere) and `world::people_overview` (stand-in people
on their link sockets and a stand-in Tailscale report: every field of a live, a fix, an offline,
and a setting-up person, `outdated`, and `people_connect`); `tests/people_overview.py` runs
nightly for the CLI. `world::remote_services_people` runs a person's worker in the admin's
folders, linked to the admin's: `service_call` `at: {person}` and its refusals.
`world::secrets_people` shares the stand-in's vaults and items with ana (her worker running) and
bea: the admin's `admin_secret_*` link methods, a posing hello, unsharing, both audits;
`tests/secrets_people.py` runs nightly for `people add`/`remove` and its log scan.
Chooser changes for sharing also run `python3 tests/tmux_sharing.py`, the chooser on an
owned worker against a scripted sharer on its link socket: the received project's row, a
viewer's and a collaborator's actions, sender labels, and an unreachable sharer.
People changes also run `python3 tests/people_cli.py`, which drives every `vendetta people`
command with people's real workers under the test's account, against a stand-in `systemctl`
(`tests/stand_in_instances.py`; the units are the test's own XDG_CONFIG_HOME's), failing at
several steps and rerunning, a new person's three defaults in the store, the `people_*` methods
as jobs, and the settings the admin's GitHub plugin gives people; never
sudo, the owner's units, or the tailnet.
People's sandboxes also run `python3 tests/sandbox_people_logic.py`: two people (`test-*`) on the
fake provisioner (`VENDETTA_TEST_PEOPLE_RUNTIME=fake`), each with a Master and a chat in their Chats
and a sandbox of the same name, their names and labels, neither acting on the other's container,
their project files, Claude counted against its own target, Claude and Git per project from the
store, and removal. `python3 tests/sandboxes.py --runtime podman --people` keeps people's image,
their limits, nothing inside reaching another's or any link or control socket, and removal with
one's state kept.
Sandbox changes also run `python3 tests/sandbox_logic.py`, which has an owned worker on an owned
tmux server link an owned sandbox on the fake provisioner (`plugins/provision-fake`: the sandbox a
local process tree in its own namespaces, no image or container runtime) whose real Claude talks to
a synthetic loopback model through the Claude proxy, and checks launch, the attach pane, messages,
images, screen, focus, teams, schedules, project files, the proxies over the link, stop, resume,
deletion, fetch and update; it needs bwrap. The link's host side runs in seconds in `cargo nextest run -p vendetta-people link::scripted`, against a scripted sandbox in-process: running once its agents are read, refusals, events and the rereads they cause, activity under the sandbox's keys, a call whose link ends, and the event channel closing. Image and runtime changes run `python3
tests/sandboxes.py` (Docker or Podman): the image build and its proxy check, ownership, the memory
limit, no host loopback port, Ctrl+P, recreate, and refresh. SSH hosts' logic runs in `python3
tests/sandbox_ssh_logic.py` (the fake behind an owned sshd); `tests/sandboxes_ssh.py` keeps the image
copy, ownership, and the update onto a new image on Podman.
Changes to omp in sandboxes (the image's omp, its launch, its check) also run
`python3 tests/sandbox_omp.py`: an omp agent there answers through the owned worker's proxy.
It and the other sandbox checks (`sandbox_codex_agy`,
`tmux_sandboxes`, `secrets_sandboxes`, `remote_services`) run on the fake unless `--runtime` names
Docker or Podman. Sandboxes' logic with fixture agents runs in process on `world::sandbox`'s runtime
(`docs/dev/instances.md`): `world::sandbox_recreate` is `recreate --stop`'s, `world::sandbox_schedules`
a sandbox's own schedules (one that fires, one missed while stopped), `world::sandbox_project_file`
a sandbox project's trusted `vendetta.toml` running its team and schedules inside, `world::sandbox_declared_recreate`
its declared agents resumed on their own conversations after a quiet sandbox is recreated, `world::sandbox_agents`
the host's view of a sandbox's agents (listing, filed checkout, overview, schedules, history), `world::sandbox_stopped`
a stopped sandbox's conversations (exited, resumed by `resume_agent` and `agent send`, deleted by plan), `world::sandbox_link`
a frozen, paused, or ended reporter (`Boxes::{freeze,pause,end_reporters}`), `world::sandbox_host_agents`
a host agent's refused mutes and origins and its sandbox member.
Chooser changes for sandboxes also run `python3 tests/tmux_sandboxes.py`, the chooser in an owned
client against such a sandbox: the badge, the read-only preview, Enter to the attach pane, stop,
restore and delete from the history, an unreachable and a stopped sandbox, and refusals' sentences.

Providers layer changes also run `python3 tests/providers.py`, which has an owned worker supervise a
scripted provider plugin: a declaration of a git host alone, its connections and new project
contributions, a call with typed context reaching it, a timeout never resent, one call per node at a
time, the CLI driving a secret flow from stdin and listing a source, and the plugin's end taking its UI. GitHub provider changes also run `python3 tests/github.py`, which has an owned
worker supervise the real plugin against a loopback stand-in GitHub (device flow, API, `git http-backend`):
connect by device code through `vendetta providers`, clone and push github.com through the person's own
token, repositories with a search, a refused token, disconnect, and no token in any log;
`tests/sandbox_logic.py` pushes to it from inside a sandbox, and `tests/sharing.py` checks the admin sees a
person's providers' state.

Voice for people or narration changes also run `python3 tests/voice_people.py`,
which has the admin's owned worker and a person added through `tests/people.py`: an admin whose speech plugin has a stand-in transcription command
and a loopback stand-in voice service on a synthetic key, and a person with neither whom the store gives
Voice. A recording is transcribed and pieces are read through the admin, the person's app device
gets the voice features and a reading, limits refuse, and either side turning voice off gives none.
VM sandbox changes also run `python3 tests/vms_sandbox.py --kind vm|microvm` (`exclusive = "kvm"`):
a project in a VM from a local install (its guest image built here), its agent answering through the
Claude proxy over the link, the attach pane, recreate keeping the clone and Claude volume, a stopped
VM's unfetched branch refusing `--purge`, and nothing left: the VM folder empty, no process with the
test's folders. Its runtime folder links the user's systemd and libvirt sockets; it holds libvirt's
session open from the real folders and gives provision-vm a stand-in `systemctl` for its boot unit.
